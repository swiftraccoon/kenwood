//! Which fields of the menu a [`MenuUpdatePlan`](crate::MenuUpdatePlan)
//! changes, and which values it gives them.

use super::{MenuField, My1Callsign};
use crate::error::SchemaError;
use kenwood_schema::{CodecSpec, FieldCodec, FieldValue, validate_choices};

/// Whether a [`MenuUpdatePlan`](crate::MenuUpdatePlan) changes a field of the
/// menu, or why it does not. [`MenuField::write_policy`] tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MenuWritePolicy {
    /// It changes the field, to a value that
    /// [`MenuField::validate_ordinary_value`] accepts.
    Ordinary,
    /// It is not known which values the menu offers.
    UnresolvedDomain,
    /// The field decides which profile is in use, what the radio transmits by
    /// itself, how it connects to other devices or when it turns itself off.
    /// Every value is refused, `Off` too.
    OperatingMode,
    /// The field holds a picture or a network address, neither a number nor a
    /// text.
    Binary,
}

/// Why a [`MenuUpdatePlan`](crate::MenuUpdatePlan) does not give a field this
/// value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MenuWritePolicyError {
    /// The field is not [`MenuWritePolicy::Ordinary`].
    #[error("{field} cannot use ordinary menu updates: {policy:?}")]
    NotOrdinary {
        /// The name of the field.
        field: &'static str,
        /// Why it is not changed.
        policy: MenuWritePolicy,
    },
    /// The text holds a NUL or the byte that fills the field. It would end
    /// there when it is read.
    #[error("{field} text contains a storage terminator")]
    EmbeddedTerminator {
        /// The name of the field.
        field: &'static str,
    },
    /// The text is no callsign that DV Gateway takes as the own one.
    #[error("{field} requires empty text or a supported MY callsign of at most eight ASCII bytes")]
    InvalidMyCallsign {
        /// The name of the field.
        field: &'static str,
    },
    /// The field cannot hold the value, or the menu does not offer it.
    #[error(transparent)]
    Schema(#[from] SchemaError),
}

impl MenuField {
    /// Whether a [`MenuUpdatePlan`](crate::MenuUpdatePlan) changes this field,
    /// or why it does not.
    #[must_use]
    pub fn write_policy(&self) -> MenuWritePolicy {
        if self.is_blob || matches!(self.descriptor.codec.spec(), CodecSpec::Bytes { .. }) {
            MenuWritePolicy::Binary
        } else if selects_an_operating_mode(self.descriptor.name) {
            MenuWritePolicy::OperatingMode
        } else if has_unresolved_domain(self) {
            MenuWritePolicy::UnresolvedDomain
        } else {
            MenuWritePolicy::Ordinary
        }
    }

    /// Check a stored value for a field that is [`MenuWritePolicy::Ordinary`].
    ///
    /// Some fields accept less than their bytes can hold and their entry in the
    /// registry says:
    ///
    /// | Field | Accepts |
    /// |---|---|
    /// | `radio.GroupLink0` to `radio.GroupLink29` | a group from 0 to 29, or 255 for no link |
    /// | `dv.MyCallsignSelectDvGateway` | 0 to 5 |
    /// | `dv.MyDvMessageSelect` | 0 for off, 1 to 5 for a message |
    /// | `NorthSouth` and `EastWest` of a stored position or an object | 0 or 1 |
    /// | the own callsigns for DV Gateway | nothing, or a callsign of one to six capital letters and digits |
    ///
    /// Such a callsign can have a letter other than G, I and S in the eighth
    /// place, with spaces before it. One of six characters can have a letter or
    /// digit in the seventh place, and then any of them in the eighth.
    ///
    /// # Errors
    ///
    /// Returns [`MenuWritePolicyError::NotOrdinary`] for any other field,
    /// [`MenuWritePolicyError::EmbeddedTerminator`] and
    /// [`MenuWritePolicyError::InvalidMyCallsign`] for a text, and
    /// [`MenuWritePolicyError::Schema`] for a number that is not accepted, a
    /// text that is too long and a value of another kind.
    pub fn validate_ordinary_value(
        &self,
        value: FieldValue<'_>,
    ) -> Result<(), MenuWritePolicyError> {
        let field = self.descriptor.name;
        let policy = self.write_policy();
        if policy != MenuWritePolicy::Ordinary {
            return Err(MenuWritePolicyError::NotOrdinary { field, policy });
        }
        if let Some(domain) = supplemental_domain(field) {
            validate_choices(value, domain.choices(), None::<u64>)
                .map_err(|source| SchemaError::Choice { field, source })?;
        }
        if let (CodecSpec::FixedString { padding, .. }, FieldValue::Text(text)) =
            (self.descriptor.codec.spec(), value)
            && text
                .as_bytes()
                .iter()
                .any(|byte| *byte == 0 || *byte == padding)
        {
            return Err(MenuWritePolicyError::EmbeddedTerminator { field });
        }
        if is_my_callsign(field)
            && let FieldValue::Text(text) = value
            && !text.is_empty()
            && !is_gateway_callsign_text(text)
        {
            return Err(MenuWritePolicyError::InvalidMyCallsign { field });
        }
        self.validate_patch_value(value)?;
        let _encoded = self.descriptor.encode(value)?;
        Ok(())
    }
}

fn is_my_callsign(name: &str) -> bool {
    matches!(
        name.strip_prefix("dv.MyCallsignDvGatewayList[")
            .and_then(|suffix| suffix.strip_suffix("].MyCallsignDvGateway")),
        Some("0" | "1" | "2" | "3" | "4" | "5")
    )
}

/// Whether DV Gateway takes `text` as the own callsign. An empty text, which
/// clears an entry, is none.
pub(crate) fn is_gateway_callsign_text(text: &str) -> bool {
    if My1Callsign::new(text).is_err() {
        return false;
    }
    let mut padded = [b' '; 8];
    for (padded, byte) in padded.iter_mut().zip(text.bytes()) {
        *padded = byte;
    }
    let prefix = padded
        .iter()
        .take(6)
        .take_while(|byte| **byte != b' ')
        .count();
    let valid_prefix = prefix == 6
        || (prefix != 0
            && padded
                .get(prefix..7)
                .is_some_and(|bytes| bytes.iter().all(|byte| *byte == b' ')));
    let reserved_module = matches!(
        padded.get(6..),
        Some([b' ', b'G' | b'I' | b'S' | b'0'..=b'9'])
    );
    valid_prefix && !reserved_module
}

/// Whether a field is a [`MenuWritePolicy::OperatingMode`].
fn selects_an_operating_mode(name: &str) -> bool {
    name.starts_with("ipnet.")
        || matches!(
            name,
            "pm.PmSelect"
                | "pm.PmAutoStore"
                | "radio.RepeaterMode"
                | "radio.RepeaterTxHold"
                | "radio.RepeaterIdTx"
                | "radio.RemoteAnswerBack"
                | "radio.BluetoothOnOff"
                | "radio.BluetoothDeviceName"
                | "radio.BluetoothAutoConnect"
                | "radio.PowerKey"
                | "radio.AutoPowerOff"
                | "radio.UsbFunction"
                | "radio.UsbAudioInOut"
                | "radio.PcOutputInterfaceGps"
                | "radio.PcOutputInterfaceAprs"
                | "radio.KissModeInterface"
                | "radio.DigitalModeInterface"
                | "radio.DvGatewayInterface"
                | "radio.ExternalDataBand"
                | "radio.ExternalDataSpeed"
                | "radio.TxInhibit"
                | "radio.Vox"
                | "radio.VoxTxOnBusy"
                | "radio.DigitalAutoReply"
                | "gps.PcOutput"
                | "gps.GpsPortBaudRate"
                | "gps.GpsPortInput"
                | "gps.GpsPortOutput"
                | "aprs.WeatherTx"
                | "aprs.WeatherTxInterval"
                | "aprs.TncDataSpeed"
                | "aprs.TncDataBand"
                | "aprs.AutoChSetting"
                | "aprs.Ptt"
                | "aprs.BeaconTxMethod"
                | "aprs.BeaconTxInterval"
                | "aprs.BeaconTxDecay"
                | "aprs.BeaconTxProportion"
                | "aprs.AutoReplyOnOff"
                | "aprs.AutoReplyDelayTime"
                | "aprs.DigipeatMyCallsign"
                | "aprs.UIdigipeat"
                | "aprs.UItrace"
                | "aprs.UIflood"
                | "aprs.PcOutput"
                | "dv.DirectReplyTxRx"
                | "dv.AutoReplyTimingTxRx"
                | "dv.AutoReply"
                | "dv.AutoTxGpsDataTx"
                | "dv.DvGatewayModeDvGateway"
                | "dv.SelectTerminalMode"
                | "dv.GatewayType"
        )
        || (name.starts_with("aprs.ObjectList[")
            && (name.ends_with(".ObjectTxFormat") || name.ends_with(".ObjectTxInterval")))
}

/// Whether nothing says which values the menu offers: neither the registry nor
/// [`supplemental_domain`].
fn has_unresolved_domain(field: &MenuField) -> bool {
    matches!(
        field.descriptor.name,
        "radio.TimeZone"
            | "gps.Distance"
            | "aprs.SlowRateTime"
            | "aprs.FastRateTime"
            | "aprs.TurnAngleDeg"
            | "aprs.TurnSlopeDegSpeed"
            | "aprs.TurnTimeTime"
            | "aprs.FilterPositionLimit"
            | "aprs.ObjectUsedNo"
            | "aprs.UIcheck"
            | "aprs.IconTableOverlay"
            | "aprs.IconSymbol"
            | "aprs.StatusTextSelect"
            | "dv.ReflectorHostsSelect"
            | "dv.AutoUpdateUrlSelect"
    ) || (field.options.is_empty()
        && field.allowed_values.is_empty()
        && supplemental_domain(field.descriptor.name).is_none()
        && (field.enum_type.is_some() || numeric_capacity_only(field.descriptor.codec)))
}

/// Whether the codec allows every number that its bytes can hold. The registry
/// then does not know which of them the menu offers.
fn numeric_capacity_only(codec: FieldCodec) -> bool {
    // 128 bits, because the limits of eight bytes do not fit into 64.
    match codec.spec() {
        CodecSpec::Byte { min, max } => min == 0 && max == u8::MAX,
        CodecSpec::BitField {
            mask,
            shift,
            min,
            max,
        } => min == 0 && max == (mask >> shift),
        CodecSpec::Unsigned {
            width, min, max, ..
        } => min == 0 && u128::from(max) == (1_u128 << (u32::from(width) * 8)) - 1,
        CodecSpec::Signed {
            width, min, max, ..
        } => {
            let magnitude = 1_i128 << (u32::from(width) * 8 - 1);
            i128::from(min) == -magnitude && i128::from(max) == magnitude - 1
        }
        CodecSpec::Bool
        | CodecSpec::BitBool { .. }
        | CodecSpec::FixedString { .. }
        | CodecSpec::Bytes { .. } => false,
    }
}

/// The values of a field that the registry does not know.
#[derive(Debug, Clone, Copy)]
enum SupplementalDomain {
    /// 0 to 29, or 255 for no link.
    GroupLink,
    /// 0 to 5.
    SixSelections,
    /// 0 or 1.
    Hemisphere,
}

impl SupplementalDomain {
    fn choices(self) -> impl Iterator<Item = u64> {
        let (first, last) = match self {
            Self::GroupLink => (0..=29, Some(255)),
            Self::SixSelections => (0..=5, None),
            Self::Hemisphere => (0..=1, None),
        };
        first.chain(last)
    }
}

fn supplemental_domain(name: &str) -> Option<SupplementalDomain> {
    if matches!(
        name,
        "dv.MyCallsignSelectDvGateway" | "dv.MyDvMessageSelect"
    ) {
        Some(SupplementalDomain::SixSelections)
    } else if name.strip_prefix("radio.GroupLink").is_some_and(|index| {
        matches!(
            index,
            "0" | "1"
                | "2"
                | "3"
                | "4"
                | "5"
                | "6"
                | "7"
                | "8"
                | "9"
                | "10"
                | "11"
                | "12"
                | "13"
                | "14"
                | "15"
                | "16"
                | "17"
                | "18"
                | "19"
                | "20"
                | "21"
                | "22"
                | "23"
                | "24"
                | "25"
                | "26"
                | "27"
                | "28"
                | "29"
        )
    }) {
        Some(SupplementalDomain::GroupLink)
    } else if name.rsplit_once('.').is_some_and(|(record, member)| {
        matches!(member, "NorthSouth" | "EastWest")
            && matches!(
                record,
                "gps.MyPositionList[0]"
                    | "gps.MyPositionList[1]"
                    | "gps.MyPositionList[2]"
                    | "gps.MyPositionList[3]"
                    | "gps.MyPositionList[4]"
                    | "aprs.ObjectList[0]"
                    | "aprs.ObjectList[1]"
                    | "aprs.ObjectList[2]"
            )
    }) {
        Some(SupplementalDomain::Hemisphere)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MCP_D750_MENU_FIELDS, menu_field};
    use kenwood_schema::{ChoiceError, CodecError, Endian, ValueKind};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const fn not_offered(selected: &MenuField, value: u64) -> MenuWritePolicyError {
        MenuWritePolicyError::Schema(SchemaError::Choice {
            field: selected.descriptor.name,
            source: ChoiceError::DisallowedValue { value },
        })
    }

    fn field(name: &str) -> Result<&'static MenuField, Box<dyn std::error::Error>> {
        menu_field(name).ok_or_else(|| format!("missing registry field {name}").into())
    }

    #[test]
    fn ordinary_text_boolean_and_enum_fields_remain_available() -> TestResult {
        for (name, value) in [
            ("pm.PmName2", FieldValue::Text("HOME")),
            ("radio.Beep", FieldValue::Bool(false)),
            ("radio.MeterType", FieldValue::Unsigned(1)),
            (
                "dv.MyCallsignDvGatewayList[0].MyCallsignDvGateway",
                FieldValue::Text("KQ4NIT"),
            ),
        ] {
            let selected = field(name)?;
            assert_eq!(
                selected.write_policy(),
                MenuWritePolicy::Ordinary,
                "ordinary field {name} must remain available"
            );
            selected.validate_ordinary_value(value)?;
        }
        Ok(())
    }

    #[test]
    fn operating_modes_are_refused_even_when_they_are_turned_off() -> TestResult {
        for name in [
            "pm.PmSelect",
            "pm.PmAutoStore",
            "radio.RepeaterMode",
            "radio.AutoPowerOff",
            "radio.UsbFunction",
            "radio.KissModeInterface",
            "radio.DvGatewayInterface",
            "radio.BluetoothOnOff",
            "radio.TxInhibit",
            "radio.Vox",
            "gps.GpsPortBaudRate",
            "aprs.BeaconTxMethod",
            "aprs.AutoReplyOnOff",
            "aprs.UItrace",
            "aprs.UIflood",
            "aprs.UIdigipeat",
            "aprs.ObjectList[2].ObjectTxInterval",
            "dv.AutoTxGpsDataTx",
            "dv.DvGatewayModeDvGateway",
            "dv.SelectTerminalMode",
            "ipnet.WirelessLan",
        ] {
            let selected = field(name)?;
            assert_eq!(
                selected.write_policy(),
                MenuWritePolicy::OperatingMode,
                "{name} selects an operating mode"
            );
            assert_eq!(
                selected.validate_ordinary_value(FieldValue::Bool(false)),
                Err(MenuWritePolicyError::NotOrdinary {
                    field: selected.descriptor.name,
                    policy: MenuWritePolicy::OperatingMode,
                }),
                "{name} must reject ordinary updates before value validation"
            );
        }
        Ok(())
    }

    #[test]
    fn missing_numeric_domains_and_binary_storage_are_not_admitted() -> TestResult {
        for name in [
            "radio.TimeZone",
            "gps.Distance",
            "aprs.SlowRateTime",
            "aprs.FilterPositionLimit",
            "aprs.ObjectUsedNo",
            "aprs.IconSymbol",
            "dv.ReflectorHostsSelect",
        ] {
            let selected = field(name)?;
            assert_eq!(
                selected.validate_ordinary_value(FieldValue::Unsigned(0)),
                Err(MenuWritePolicyError::NotOrdinary {
                    field: selected.descriptor.name,
                    policy: MenuWritePolicy::UnresolvedDomain,
                }),
                "{name} storage bounds must not replace its semantic domain"
            );
        }
        for name in ["radio.PoweronBitmap", "ipnet.IpAddress"] {
            let selected = field(name)?;
            assert_eq!(
                selected.validate_ordinary_value(FieldValue::Bytes(&[0; 4])),
                Err(MenuWritePolicyError::NotOrdinary {
                    field: selected.descriptor.name,
                    policy: MenuWritePolicy::Binary,
                }),
                "{name} binary storage must not become a scalar update"
            );
        }
        Ok(())
    }

    #[test]
    fn every_group_link_has_the_exact_noncontiguous_domain() -> TestResult {
        for index in 0..30 {
            let selected = field(&format!("radio.GroupLink{index}"))?;
            assert_eq!(
                selected.write_policy(),
                MenuWritePolicy::Ordinary,
                "group link {index} has a supported supplemental domain"
            );
            for raw in 0..=256 {
                let result = selected.validate_ordinary_value(FieldValue::Unsigned(raw));
                if raw <= 29 || raw == 255 {
                    result?;
                } else {
                    assert_eq!(
                        result,
                        Err(not_offered(selected, raw)),
                        "group link {index} must reject raw value {raw}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn my_and_message_selectors_reject_out_of_domain_values_and_types() -> TestResult {
        for name in ["dv.MyCallsignSelectDvGateway", "dv.MyDvMessageSelect"] {
            let selected = field(name)?;
            for raw in 0..=5 {
                selected.validate_ordinary_value(FieldValue::Unsigned(raw))?;
            }
            for raw in [6, 255, u64::MAX] {
                assert_eq!(
                    selected.validate_ordinary_value(FieldValue::Unsigned(raw)),
                    Err(not_offered(selected, raw)),
                    "{name} must reject out-of-domain selector {raw}"
                );
            }
            assert_eq!(
                selected.validate_ordinary_value(FieldValue::Bool(false)),
                Err(MenuWritePolicyError::Schema(SchemaError::Choice {
                    field: selected.descriptor.name,
                    source: ChoiceError::TypeMismatch {
                        actual: ValueKind::Boolean,
                    },
                })),
                "{name} requires an unsigned selector, not a boolean"
            );
        }
        Ok(())
    }

    #[test]
    fn ordinary_admission_still_validates_text_and_registry_codecs() -> TestResult {
        let name = field("pm.PmName1")?;
        assert_eq!(
            name.validate_ordinary_value(FieldValue::Text("A\0B")),
            Err(MenuWritePolicyError::EmbeddedTerminator {
                field: "pm.PmName1",
            }),
            "ordinary typed text must reject embedded storage terminators"
        );
        assert_eq!(
            name.validate_ordinary_value(FieldValue::Text("12345678901234567")),
            Err(MenuWritePolicyError::Schema(SchemaError::Codec {
                field: "pm.PmName1",
                source: CodecError::TextTooLong {
                    actual: 17,
                    max: 16
                },
            })),
            "ordinary text must retain its byte-length bound"
        );
        let meter = field("radio.MeterType")?;
        assert_eq!(
            meter.validate_ordinary_value(FieldValue::Unsigned(255)),
            Err(not_offered(meter, 255)),
            "ordinary admission must retain the registry enum domain"
        );
        Ok(())
    }

    #[test]
    fn full_numeric_storage_requires_a_domain_and_registry_counts_stay_reviewed() {
        let mut ordinary = 0;
        let mut unresolved = 0;
        let mut operating_modes = 0;
        let mut binary = 0;
        for selected in MCP_D750_MENU_FIELDS {
            match selected.write_policy() {
                MenuWritePolicy::Ordinary => ordinary += 1,
                MenuWritePolicy::UnresolvedDomain => unresolved += 1,
                MenuWritePolicy::OperatingMode => operating_modes += 1,
                MenuWritePolicy::Binary => binary += 1,
            }
            if selected.options.is_empty()
                && selected.allowed_values.is_empty()
                && numeric_capacity_only(selected.descriptor.codec)
                && selected.write_policy() == MenuWritePolicy::Ordinary
            {
                assert!(
                    supplemental_domain(selected.descriptor.name).is_some(),
                    "unresolved full-storage numeric domain admitted: {}",
                    selected.descriptor.name
                );
            }
        }
        assert_eq!(
            (ordinary, unresolved, operating_modes, binary),
            (350, 15, 60, 6),
            "registry or policy changes require reviewing every admission class"
        );
    }

    #[test]
    fn unlisted_numeric_fallbacks_fail_closed_but_explicit_domains_remain() -> TestResult {
        let mut selected = *field("radio.Beep")?;
        selected.descriptor.name = "radio.FutureNumericField";
        for codec in [
            CodecSpec::Byte {
                min: 0,
                max: u8::MAX,
            },
            CodecSpec::Unsigned {
                width: 2,
                endian: Endian::Little,
                min: 0,
                max: 65_535,
            },
            CodecSpec::Unsigned {
                width: 8,
                endian: Endian::Big,
                min: 0,
                max: u64::MAX,
            },
            CodecSpec::Signed {
                width: 2,
                endian: Endian::Little,
                min: -32_768,
                max: 32_767,
            },
            CodecSpec::Signed {
                width: 8,
                endian: Endian::Big,
                min: i64::MIN,
                max: i64::MAX,
            },
            CodecSpec::BitField {
                mask: 0x0C,
                shift: 2,
                min: 0,
                max: 3,
            },
            CodecSpec::BitField {
                mask: 0x04,
                shift: 2,
                min: 0,
                max: 1,
            },
        ] {
            let codec = FieldCodec::new(codec)?;
            selected.descriptor.codec = codec;
            assert_eq!(
                selected.write_policy(),
                MenuWritePolicy::UnresolvedDomain,
                "unlisted numeric fallback must fail closed: {codec:?}"
            );
            selected.allowed_values = &[0, 1];
            assert_eq!(
                selected.write_policy(),
                MenuWritePolicy::Ordinary,
                "explicit choices establish a domain for {codec:?}"
            );
            selected.allowed_values = &[];
        }
        for codec in [
            CodecSpec::Byte { min: 2, max: 12 },
            CodecSpec::Unsigned {
                width: 2,
                endian: Endian::Little,
                min: 2,
                max: 1800,
            },
            CodecSpec::Signed {
                width: 4,
                endian: Endian::Little,
                min: -500,
                max: 15_000,
            },
            CodecSpec::BitField {
                mask: 0x0C,
                shift: 2,
                min: 0,
                max: 2,
            },
        ] {
            let codec = FieldCodec::new(codec)?;
            selected.descriptor.codec = codec;
            assert_eq!(
                selected.write_policy(),
                MenuWritePolicy::Ordinary,
                "a semantic bound narrower than capacity remains supported: {codec:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn coordinate_hemisphere_bits_keep_their_exact_two_choice_domain() -> TestResult {
        for (list, count) in [("gps.MyPositionList", 5), ("aprs.ObjectList", 3)] {
            for index in 0..count {
                for member in ["NorthSouth", "EastWest"] {
                    let selected = field(&format!("{list}[{index}].{member}"))?;
                    for raw in [0, 1] {
                        selected.validate_ordinary_value(FieldValue::Unsigned(raw))?;
                    }
                    assert_eq!(
                        selected.validate_ordinary_value(FieldValue::Unsigned(2)),
                        Err(not_offered(selected, 2)),
                        "{} must reject values outside its two hemispheres",
                        selected.descriptor.name
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn every_my_callsign_entry_preserves_supported_text_and_rejects_invalid_input() -> TestResult {
        for index in 0..6 {
            let selected = field(&format!(
                "dv.MyCallsignDvGatewayList[{index}].MyCallsignDvGateway"
            ))?;
            for text in [
                "", "A", "ABCDE", "KQ4NIT", "ABCDEF  ", "A      C", "KQ4NIT C", "KQ4NITZ9",
            ] {
                selected.validate_ordinary_value(FieldValue::Text(text))?;
                let assignment = crate::MenuAssignment::new(
                    selected.descriptor.name,
                    Some(crate::Profile::PmOff),
                    text,
                )?;
                assert_eq!(
                    assignment.value(),
                    &kenwood_schema::DecodedFieldValue::Text(text.to_owned()),
                    "MY entry {index} must preserve exact valid text, including clearing and spaces"
                );
            }
            for text in [
                "kq4nit",
                "KQ4NIT/",
                "é",
                "        ",
                " KQ4NIT",
                "KQ 4NIT",
                "A     B",
                "123456789",
                "PRIVATE!",
            ] {
                let error = selected.validate_ordinary_value(FieldValue::Text(text));
                assert_eq!(
                    error,
                    Err(MenuWritePolicyError::InvalidMyCallsign {
                        field: selected.descriptor.name,
                    }),
                    "MY entry {index} must reject invalid characters, shape, or byte length"
                );
                let Err(error) = error else {
                    return Err("invalid MY text was accepted".into());
                };
                assert!(
                    !error.to_string().contains(text),
                    "MY validation diagnostics must not echo input"
                );
                assert!(
                    crate::MenuAssignment::new(
                        selected.descriptor.name,
                        Some(crate::Profile::PmOff),
                        text,
                    )
                    .is_err(),
                    "ordinary assignment construction must enforce MY entry {index} validation"
                );
            }
            for suffix in b"GIS0123456789" {
                let text = format!("KQ4NIT {}", char::from(*suffix));
                assert_eq!(
                    selected.validate_ordinary_value(FieldValue::Text(&text)),
                    Err(MenuWritePolicyError::InvalidMyCallsign {
                        field: selected.descriptor.name
                    }),
                    "MY entry {index} must reject each reserved final module after a space"
                );
            }
            assert_eq!(
                selected.validate_ordinary_value(FieldValue::Unsigned(0)),
                Err(MenuWritePolicyError::Schema(SchemaError::Codec {
                    field: selected.descriptor.name,
                    source: CodecError::TypeMismatch {
                        expected: ValueKind::Text,
                        actual: ValueKind::Unsigned,
                    },
                })),
                "MY entry {index} requires typed text"
            );
        }
        Ok(())
    }
}
