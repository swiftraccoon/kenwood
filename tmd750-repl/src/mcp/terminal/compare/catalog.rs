//! Where the settings that Terminal Mode uses are in memory, so that a changed
//! byte gets the name of its setting.

use kenwood_schema::{CodecSpec, StringEncoding};
use kenwood_tmd750::memory::{
    FieldDescriptor, ReflectorTerminalPreflight, TextSetting, menu_field,
};
use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::types::PROFILE_STRIDE;
use kenwood_tmd750::{Address, Profile, Region};
use serde::Serialize;

use crate::{AppResult, CommandError};

const CALLSIGNS: [TextSetting; 6] = [
    TextSetting::DvGatewayMyCallsign1,
    TextSetting::DvGatewayMyCallsign2,
    TextSetting::DvGatewayMyCallsign3,
    TextSetting::DvGatewayMyCallsign4,
    TextSetting::DvGatewayMyCallsign5,
    TextSetting::DvGatewayMyCallsign6,
];

const MEMOS: [TextSetting; 6] = [
    TextSetting::DvGatewayMemo1,
    TextSetting::DvGatewayMemo2,
    TextSetting::DvGatewayMemo3,
    TextSetting::DvGatewayMemo4,
    TextSetting::DvGatewayMemo5,
    TextSetting::DvGatewayMemo6,
];

/// Where a setting is.
#[derive(Debug, Clone, Serialize)]
pub(super) struct FieldLocation {
    /// Its key, as `mcp menu` and `mcp text` name it.
    pub(super) key: &'static str,
    /// Number of the profile that holds the field: 0 for PM Off, 1 to 5 for
    /// PM1 to PM5, `None` for a field of the whole radio.
    pub(super) slot: Option<u8>,
    /// Its first address.
    pub(super) start: u32,
    /// Its size in bytes; that of a text includes the padding.
    pub(super) length: usize,
}

impl FieldLocation {
    /// The profile that holds the field, `None` for a field of the whole radio.
    pub(super) fn profile(&self) -> Option<Profile> {
        self.slot
            .and_then(|slot| Profile::ALL.get(usize::from(slot)).copied())
    }

    fn end(&self) -> AppResult<u32> {
        self.start
            .checked_add(u32::try_from(self.length)?)
            .ok_or_else(|| {
                CommandError(format!("Terminal catalog range overflows for {}", self.key)).into()
            })
    }

    fn contains(&self, address: Address) -> bool {
        address
            .as_u32()
            .checked_sub(self.start)
            .and_then(|offset| usize::try_from(offset).ok())
            .is_some_and(|offset| offset < self.length)
    }
}

/// The settings of all profiles in the order of their addresses.
#[derive(Debug)]
pub(super) struct Catalog {
    fields: Vec<FieldLocation>,
}

#[derive(Debug, Clone, Copy)]
enum Shape {
    Byte,
    Text(usize),
}

#[derive(Debug, Clone, Copy)]
struct Specification {
    key: &'static str,
    shape: Shape,
    per_profile: bool,
}

impl Catalog {
    /// Look the settings up in the library, and check that no two overlap.
    pub(super) fn new() -> AppResult<Self> {
        let mut catalog = Self { fields: Vec::new() };
        for descriptor in ReflectorTerminalPreflight::required_fields()? {
            catalog.append(preflight_specification(descriptor)?, descriptor)?;
        }
        for setting in MEMOS {
            let metadata = setting.metadata()?;
            let field = menu_field(metadata.field_name).ok_or_else(|| {
                CommandError(format!("Terminal catalog descriptor missing for {setting}"))
            })?;
            catalog.append(
                Specification {
                    key: setting.key(),
                    shape: Shape::Text(4),
                    per_profile: true,
                },
                &field.descriptor,
            )?;
        }
        catalog.validate()
    }

    /// The setting that `address` belongs to.
    pub(super) fn classify(&self, address: Address) -> Option<&FieldLocation> {
        self.fields.iter().find(|field| field.contains(address))
    }

    fn append(
        &mut self,
        specification: Specification,
        descriptor: &FieldDescriptor,
    ) -> AppResult<()> {
        let scope_matches =
            descriptor.stride == specification.per_profile.then_some(PROFILE_STRIDE);
        let shape_matches = match (specification.shape, descriptor.codec.spec()) {
            (Shape::Byte, CodecSpec::Byte { .. }) => true,
            (
                Shape::Text(expected),
                CodecSpec::FixedString {
                    len,
                    encoding: StringEncoding::Utf8,
                    padding: 0,
                },
            ) => len == expected,
            _ => false,
        };
        if !scope_matches || !shape_matches {
            return Err(Box::new(CommandError(format!(
                "Terminal catalog descriptor shape changed for {}",
                specification.key
            ))));
        }
        if specification.per_profile {
            for profile in Profile::ALL {
                self.append_location(specification.key, descriptor, Some(profile))?;
            }
        } else {
            self.append_location(specification.key, descriptor, None)?;
        }
        Ok(())
    }

    fn append_location(
        &mut self,
        key: &'static str,
        descriptor: &FieldDescriptor,
        profile: Option<Profile>,
    ) -> AppResult<()> {
        self.fields.push(FieldLocation {
            key,
            slot: profile.map(Profile::index),
            start: descriptor.address(profile)?.as_u32(),
            length: descriptor.codec.encoded_len(),
        });
        Ok(())
    }

    fn validate(mut self) -> AppResult<Self> {
        self.fields.sort_by_key(|field| field.start);
        let coverage = regions::menu_regions();
        for field in &self.fields {
            let range = Region::new(field.start, field.end()?)?;
            if !coverage.iter().any(|region| region.contains_region(range)) {
                return Err(Box::new(CommandError(format!(
                    "Terminal catalog field {} is outside standard configuration coverage",
                    field.key
                ))));
            }
        }
        for (left, right) in self.fields.iter().zip(self.fields.iter().skip(1)) {
            if left.end()? > right.start {
                return Err(Box::new(CommandError(format!(
                    "Terminal catalog fields {} and {} overlap",
                    left.key, right.key
                ))));
            }
        }
        Ok(self)
    }
}

fn preflight_specification(descriptor: &FieldDescriptor) -> AppResult<Specification> {
    let (key, shape, per_profile) = match descriptor.name {
        "format.Version" => ("image-format", Shape::Byte, false),
        "pm.PmSelect" => ("active-pm", Shape::Byte, false),
        "radio.UsbFunction" => ("menu-980-usb-function", Shape::Byte, true),
        "radio.DvGatewayInterface" => ("menu-986-gateway-interface", Shape::Byte, true),
        "dv.DvGatewayModeDvGateway" => ("menu-650-gateway-mode", Shape::Byte, true),
        "dv.MyCallsignSelectDvGateway" => ("menu-651-my-selection", Shape::Byte, true),
        "dv.SelectTerminalMode" => ("menu-670-terminal-type", Shape::Byte, true),
        "dv.RPT1DvGateway" => ("menu-671-rpt1", Shape::Text(8), true),
        "dv.RPT2DvGateway" => ("menu-672-rpt2", Shape::Text(8), true),
        "dv.GatewayCallsign" => ("menu-660-gateway-callsign", Shape::Text(8), true),
        "dv.GatewayRepeaterServer" => ("menu-661-gateway-repeater-server", Shape::Text(64), true),
        _ => {
            for setting in CALLSIGNS {
                if setting.metadata()?.field_name == descriptor.name {
                    return Ok(Specification {
                        key: setting.key(),
                        shape: Shape::Text(8),
                        per_profile: true,
                    });
                }
            }
            return Err(Box::new(CommandError(
                "Terminal preflight exposed an unsupported catalog field".to_owned(),
            )));
        }
    };
    Ok(Specification {
        key,
        shape,
        per_profile,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_schema::FieldCodec;

    type TestResult = AppResult<()>;

    #[test]
    fn catalog_has_two_globals_and_twenty_one_fields_in_each_pm_slot() -> TestResult {
        let catalog = Catalog::new()?;
        assert_eq!(catalog.fields.len(), 128, "finite field count changed");
        assert_eq!(
            catalog
                .fields
                .iter()
                .map(|field| field.length)
                .sum::<usize>(),
            992,
            "candidate ranges must cover complete fields, including padding"
        );
        assert_eq!(
            catalog
                .fields
                .iter()
                .filter(|field| field.slot.is_none())
                .count(),
            2,
            "global format and active PM must not be duplicated for every slot"
        );
        for profile in Profile::ALL {
            assert_eq!(
                catalog
                    .fields
                    .iter()
                    .filter(|field| field.slot == Some(profile.index()))
                    .count(),
                21,
                "every slot must include all Terminal fields and six memo pairs"
            );
        }
        Ok(())
    }

    #[test]
    fn every_field_is_half_open_and_ordered_without_overlap() -> TestResult {
        let catalog = Catalog::new()?;
        for field in &catalog.fields {
            for offset in 0..field.length {
                let address = Address::new(field.start)?.checked_add(u32::try_from(offset)?)?;
                let found = catalog
                    .classify(address)
                    .ok_or("field byte was unclassified")?;
                assert_eq!((found.key, found.slot), (field.key, field.slot));
            }
            for address in [field.start - 1, field.end()?] {
                assert!(
                    catalog
                        .classify(Address::new(address)?)
                        .is_none_or(|found| { (found.key, found.slot) != (field.key, field.slot) }),
                    "field {} must exclude adjacent byte {address}",
                    field.key
                );
            }
        }
        assert!(
            catalog
                .fields
                .iter()
                .zip(catalog.fields.iter().skip(1))
                .all(|(a, b)| a.start < b.start),
            "catalog order must be deterministic by absolute address"
        );
        Ok(())
    }

    #[test]
    fn scalar_text_and_memo_locations_match_independently_pinned_boundaries() -> TestResult {
        let catalog = Catalog::new()?;
        for (address, key, slot, length) in [
            (10, "image-format", None, 1),
            (323_593, "active-pm", None, 1),
            (329_037, "menu-986-gateway-interface", Some(0), 1),
            (331_784, "dv-gateway-my-callsign-1", Some(0), 8),
            (331_792, "dv-gateway-memo-1", Some(0), 4),
            (331_852 + 5 * 8192, "dv-gateway-memo-6", Some(5), 4),
            (331_864 + 5 * 8192, "menu-672-rpt2", Some(5), 8),
            (333_889, "menu-660-gateway-callsign", Some(0), 8),
            (333_897, "menu-661-gateway-repeater-server", Some(0), 64),
            (333_889 + 5 * 8192, "menu-660-gateway-callsign", Some(5), 8),
            (
                333_897 + 5 * 8192,
                "menu-661-gateway-repeater-server",
                Some(5),
                64,
            ),
        ] {
            let field = catalog
                .classify(Address::new(address)?)
                .ok_or("pinned field missing")?;
            assert_eq!(
                (field.key, field.slot, field.start, field.length),
                (key, slot, address, length)
            );
        }
        Ok(())
    }

    #[test]
    fn descriptor_addresses_and_lengths_agree_in_every_slot() -> TestResult {
        let catalog = Catalog::new()?;
        let mut descriptors = ReflectorTerminalPreflight::required_fields()?;
        for setting in MEMOS {
            let metadata = setting.metadata()?;
            descriptors.push(
                &menu_field(metadata.field_name)
                    .ok_or("memo missing")?
                    .descriptor,
            );
        }
        for descriptor in descriptors {
            for profile in Profile::ALL {
                let address = descriptor.address(Some(profile))?;
                let field = catalog.classify(address).ok_or("descriptor unclassified")?;
                assert_eq!(field.start, address.as_u32());
                assert_eq!(field.length, descriptor.codec.encoded_len());
                assert_eq!(
                    field.slot,
                    descriptor.is_per_profile().then_some(profile.index())
                );
            }
        }
        Ok(())
    }

    #[test]
    fn omitted_image_bytes_and_other_settings_remain_unclassified() -> TestResult {
        let catalog = Catalog::new()?;
        for address in [0, 8, 48, 323_594, 329_038, 331_779, 393_216] {
            assert!(
                catalog.classify(Address::new(address)?).is_none(),
                "address {address} is not a candidate Terminal field"
            );
        }
        Ok(())
    }

    #[test]
    fn serialized_locations_expose_public_keys_and_no_schema_member_names() -> TestResult {
        let json = serde_json::to_string(&Catalog::new()?.fields)?;
        for internal in ["format.Version", "pm.PmSelect", "DvGateway", "pm_slot"] {
            assert!(
                !json.contains(internal),
                "internal member {internal} leaked into output"
            );
        }
        assert!(
            json.contains("dv-gateway-memo-6"),
            "memo identity must remain explicit"
        );
        Ok(())
    }

    #[test]
    fn masked_wrong_width_wrong_padding_and_wrong_scope_descriptors_are_rejected() -> TestResult {
        let mut catalog = Catalog { fields: Vec::new() };
        let byte = Specification {
            key: "test-scalar",
            shape: Shape::Byte,
            per_profile: false,
        };
        for codec in [
            FieldCodec::new(CodecSpec::BitBool { mask: 1 })?,
            FieldCodec::BOOL,
        ] {
            let descriptor = FieldDescriptor::new("fixture", 10, codec);
            assert!(
                catalog.append(byte, &descriptor).is_err(),
                "masked or non-byte shape must fail"
            );
        }
        let text = Specification {
            key: "test-text",
            shape: Shape::Text(4),
            per_profile: false,
        };
        for (len, encoding, padding) in [
            (8, StringEncoding::Utf8, 0),
            (4, StringEncoding::MemoryMap, 0),
            (4, StringEncoding::Utf8, 32),
        ] {
            let descriptor = FieldDescriptor::new(
                "fixture",
                10,
                FieldCodec::new(CodecSpec::FixedString {
                    len,
                    encoding,
                    padding,
                })?,
            );
            assert!(
                catalog.append(text, &descriptor).is_err(),
                "text storage shape must match exactly"
            );
        }
        let codec = FieldCodec::new(CodecSpec::Byte { min: 0, max: 255 })?;
        let of_each_profile = Specification {
            per_profile: true,
            ..byte
        };
        for descriptor in [
            FieldDescriptor::new("fixture", 10, codec),
            FieldDescriptor::per_profile("fixture", 10, 4096, codec),
        ] {
            assert!(
                catalog.append(of_each_profile, &descriptor).is_err(),
                "a value of each profile stands one menu block further for each"
            );
        }
        let descriptor = FieldDescriptor::per_profile("fixture", 10, PROFILE_STRIDE, codec);
        assert!(
            catalog.append(byte, &descriptor).is_err(),
            "a value of the whole radio has one address"
        );
        assert!(
            catalog.fields.is_empty(),
            "rejected shapes must add no locations"
        );
        Ok(())
    }

    #[test]
    fn overlapping_unread_empty_and_overflowing_ranges_are_rejected() {
        let field = FieldLocation {
            key: "fixture",
            slot: None,
            start: 10,
            length: 1,
        };
        assert!(
            (Catalog {
                fields: vec![field.clone(), field.clone()]
            })
            .validate()
            .is_err(),
            "overlapping candidate fields must never use first-match attribution"
        );
        for (start, length) in [(0, 1), (8, 41), (10, 0), (u32::MAX, 1)] {
            let invalid = FieldLocation {
                start,
                length,
                ..field.clone()
            };
            assert!(
                (Catalog {
                    fields: vec![invalid]
                })
                .validate()
                .is_err(),
                "invalid or uncaptured range {start}+{length} must fail"
            );
        }
    }
}
