//! The settings of Reflector Terminal Mode.

use std::fmt;

use checked_newtype::checked_integer_traits;

use super::{Configuration, FieldDescriptor, menu_field};
use crate::error::{SchemaError, SettingName, ValidationError};
use crate::types::{Profile, Region};
use kenwood_schema::{CodecSpec, DecodedFieldValue, FieldCodec, StringEncoding};

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;

/// The format of the memory. It is no setting, so the registry does not have
/// it.
const FORMAT: FieldDescriptor = FieldDescriptor::new(
    "format.Version",
    10,
    FieldCodec::constant(CodecSpec::Byte { min: 0, max: 0 }),
);

/// A USB port of the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalUsbRoute {
    /// The one of the main unit.
    MainUnit,
    /// The one of the panel.
    ControlPanel,
}

impl fmt::Display for TerminalUsbRoute {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MainUnit => "USB (Main Unit)",
            Self::ControlPanel => "USB (Panel)",
        })
    }
}

/// What the radio is to a computer on USB (Menu 980).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalUsbFunction {
    /// A serial port. The one of the main unit has audio, too.
    ComAndAudio,
    /// A drive with the files of the microSD card.
    MassStorage,
}

impl fmt::Display for TerminalUsbFunction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ComAndAudio => "COM+AF In/Out",
            Self::MassStorage => "Mass Storage",
        })
    }
}

/// The port that a computer uses in Terminal Mode (Menu 986).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalGatewayRoute {
    /// The USB port of the main unit.
    MainUnit,
    /// The USB port of the panel.
    ControlPanel,
    /// Bluetooth.
    Bluetooth,
}

impl TerminalGatewayRoute {
    const fn matches(self, desired: TerminalUsbRoute) -> bool {
        matches!(
            (self, desired),
            (Self::MainUnit, TerminalUsbRoute::MainUnit)
                | (Self::ControlPanel, TerminalUsbRoute::ControlPanel)
        )
    }
}

impl fmt::Display for TerminalGatewayRoute {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MainUnit => "USB (Main Unit)",
            Self::ControlPanel => "USB (Panel)",
            Self::Bluetooth => "Bluetooth",
        })
    }
}

/// Whether DV Gateway is on (Menu 650).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalGatewayMode {
    /// It is off.
    Off,
    /// Direct Mode is on.
    Direct,
    /// Terminal Mode is on.
    Terminal,
}

impl fmt::Display for TerminalGatewayMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Off => "Off",
            Self::Direct => "Direct Mode",
            Self::Terminal => "Terminal Mode",
        })
    }
}

/// What Terminal Mode works with (Menu 670).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalMode {
    /// A reflector.
    Reflector,
    /// A repeater.
    Repeater,
}

impl fmt::Display for TerminalMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Reflector => "Reflector TERM Mode",
            Self::Repeater => "Repeater TERM Mode",
        })
    }
}

/// Which of the six own callsigns for DV Gateway is selected (Menu 651),
/// counted from 0. It is displayed as the radio counts, from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TerminalMyCallsignIndex(u8);

checked_integer_traits!(TerminalMyCallsignIndex, u8, index, ValidationError);

impl TerminalMyCallsignIndex {
    /// The number of the last one.
    pub const MAX: u8 = 5;

    /// The callsign with this number, counted from 0.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        if index <= Self::MAX {
            Ok(Self(index))
        } else {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::TerminalMyCallsignIndex,
                value: index as u64,
                max: Self::MAX as u64,
            })
        }
    }

    /// The number, counted from 0.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }
}

impl fmt::Display for TerminalMyCallsignIndex {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0 + 1)
    }
}

/// A setting that stands in the way of Reflector Terminal Mode, or may do so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalFinding {
    /// The selected own callsign (Menu 651) is empty, or has only spaces.
    MissingMyCallsign,
    /// The selected own callsign does not have a letter other than G, I and S in
    /// the eighth place, as the radio's manual recommends.
    MyCallsignSuffixNeedsReview,
    /// The gateway callsign (Menu 660) is empty, or has only spaces.
    MissingGatewayCallsign,
    /// The gateway repeater server (Menu 661) is empty, or has only spaces.
    MissingGatewayRepeaterServer,
    /// The computer would have to use another port (Menu 986) than the one that
    /// was asked for.
    RouteMismatch,
    /// The radio is a drive on USB, not a serial port (Menu 980).
    MassStorage,
    /// Terminal Mode works with a repeater, not with a reflector (Menu 670).
    WrongTerminalMode,
    /// Another profile was in use.
    ProfileNotInUse,
    /// Direct Mode or Terminal Mode was on already (Menu 650).
    GatewayAlreadyActive,
}

impl fmt::Display for TerminalFinding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MissingMyCallsign => "selected Menu 651 MY callsign is empty",
            Self::MyCallsignSuffixNeedsReview => {
                "Menu 651 MY callsign suffix needs operator review"
            }
            Self::MissingGatewayCallsign => "Menu 660 Gateway callsign is empty",
            Self::MissingGatewayRepeaterServer => "Menu 661 Gateway repeater server is empty",
            Self::RouteMismatch => "Menu 986 differs from the requested USB connector",
            Self::MassStorage => "Menu 980 selects Mass Storage, not serial communication",
            Self::WrongTerminalMode => "Menu 670 selects Repeater, not Reflector Terminal",
            Self::ProfileNotInUse => "the requested profile was not the one in use",
            Self::GatewayAlreadyActive => {
                "Menu 650 was captured as active; current mode is unknown"
            }
        })
    }
}

/// The settings of Reflector Terminal Mode in a profile, and what stands in
/// the way of using it.
///
/// ```
/// use kenwood_tmd750::Profile;
/// use kenwood_tmd750::memory::{
///     Configuration, ReflectorTerminalPreflight, TerminalPreflightError, TerminalUsbRoute,
/// };
///
/// fn print_problems(memory: &Configuration) -> Result<(), TerminalPreflightError> {
///     let port = TerminalUsbRoute::MainUnit;
///     let settings = ReflectorTerminalPreflight::read(memory, Profile::PmOff, port)?;
///     for finding in &settings.findings {
///         println!("{finding}");
///     }
///     Ok(())
/// }
/// ```
///
/// [`TerminalLifecycle`](crate::TerminalLifecycle) turns the mode on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflectorTerminalPreflight {
    /// The profile whose settings these are.
    pub profile: Profile,
    /// The profile that was in use.
    pub active_profile: Profile,
    /// The USB port that was asked for.
    pub desired_route: TerminalUsbRoute,
    /// The format of the memory. It is 0, the only one that is known.
    pub format_version: u8,
    /// What the radio is to a computer on USB (Menu 980).
    pub usb_function: TerminalUsbFunction,
    /// The port that a computer uses (Menu 986).
    pub gateway_route: TerminalGatewayRoute,
    /// Whether DV Gateway was on (Menu 650).
    pub gateway_mode: TerminalGatewayMode,
    /// What Terminal Mode works with (Menu 670).
    pub terminal_mode: TerminalMode,
    /// Which of the six own callsigns is selected (Menu 651).
    pub selected_my_callsign: TerminalMyCallsignIndex,
    /// That callsign, with its spaces.
    pub my_callsign: String,
    /// The first repeater callsign (Menu 671), with its spaces.
    pub rpt1: String,
    /// The second repeater callsign (Menu 672), with its spaces.
    pub rpt2: String,
    /// The gateway callsign (Menu 660), with its spaces.
    pub gateway_callsign: String,
    /// The gateway repeater server (Menu 661).
    pub gateway_repeater_server: String,
    /// What stands in the way, in the order of [`TerminalFinding`].
    pub findings: Vec<TerminalFinding>,
}

impl ReflectorTerminalPreflight {
    /// Where the settings of `profile` are in the memory.
    #[must_use]
    pub fn regions(profile: Profile) -> Vec<Region> {
        let fields = Self::required_fields()
            .unwrap_or_else(|_| unreachable!("the registry holds each of the settings"));
        let regions = fields.iter().map(|field| field.region(Some(profile)));
        regions
            .map(|region| region.unwrap_or_else(|_| unreachable!("a field is in the memory")))
            .collect()
    }

    /// The fields that [`Self::read`] needs. All six own callsigns are among
    /// them, because any of them can be selected.
    ///
    /// # Errors
    ///
    /// Returns [`TerminalPreflightError::RegistryField`] if the registry does
    /// not have a field in the form that is expected.
    pub fn required_fields() -> Result<Vec<&'static FieldDescriptor>, TerminalPreflightError> {
        let mut result = vec![&FORMAT];
        for field in Field::SCALARS.into_iter().chain([
            Field::Rpt1,
            Field::Rpt2,
            Field::GatewayCallsign,
            Field::GatewayRepeaterServer,
        ]) {
            result.push(field.descriptor()?);
        }
        for index in 0..6 {
            result.push(Field::MyCallsign(index).descriptor()?);
        }
        Ok(result)
    }

    /// Read the settings of `profile`, and find what does not go with a computer
    /// at `desired_route`.
    ///
    /// # Errors
    ///
    /// Returns [`TerminalPreflightError::FieldDecode`] for a setting that was
    /// not read, [`TerminalPreflightError::UnsupportedFormatVersion`] for a
    /// memory of another format, [`TerminalPreflightError::UnknownScalar`] for a
    /// number that stands for no choice, and
    /// [`TerminalPreflightError::InvalidUtf8`] or
    /// [`TerminalPreflightError::UnsafeText`] for a text that the radio would
    /// not take.
    pub fn read(
        memory: &Configuration,
        profile: Profile,
        desired_route: TerminalUsbRoute,
    ) -> Result<Self, TerminalPreflightError> {
        let format_version = read_byte(&FORMAT, "the memory format", memory, profile)?;
        if format_version != 0 {
            return Err(TerminalPreflightError::UnsupportedFormatVersion {
                actual: format_version,
            });
        }
        let active = Field::ActivePm.byte(memory, profile)?;
        let active_profile =
            Profile::try_from(active).map_err(|_| Field::ActivePm.unknown(active))?;
        let usb_function = match Field::UsbFunction.byte(memory, profile)? {
            0 => TerminalUsbFunction::ComAndAudio,
            1 => TerminalUsbFunction::MassStorage,
            value => return Err(Field::UsbFunction.unknown(value)),
        };
        let gateway_route = match Field::GatewayRoute.byte(memory, profile)? {
            0 => TerminalGatewayRoute::MainUnit,
            1 => TerminalGatewayRoute::ControlPanel,
            2 => TerminalGatewayRoute::Bluetooth,
            value => return Err(Field::GatewayRoute.unknown(value)),
        };
        let gateway_mode = match Field::GatewayMode.byte(memory, profile)? {
            0 => TerminalGatewayMode::Off,
            1 => TerminalGatewayMode::Direct,
            2 => TerminalGatewayMode::Terminal,
            value => return Err(Field::GatewayMode.unknown(value)),
        };
        let terminal_mode = match Field::TerminalMode.byte(memory, profile)? {
            0 => TerminalMode::Reflector,
            1 => TerminalMode::Repeater,
            value => return Err(Field::TerminalMode.unknown(value)),
        };
        let index = Field::MySelection.byte(memory, profile)?;
        if index >= 6 {
            return Err(Field::MySelection.unknown(index));
        }
        let selected_my_callsign = TerminalMyCallsignIndex(index);
        let my_callsign = Field::MyCallsign(index).text(memory, profile)?;
        let rpt1 = Field::Rpt1.text(memory, profile)?;
        let rpt2 = Field::Rpt2.text(memory, profile)?;
        let gateway_callsign = Field::GatewayCallsign.text(memory, profile)?;
        let gateway_repeater_server = Field::GatewayRepeaterServer.text(memory, profile)?;
        let mut result = Self {
            profile,
            active_profile,
            desired_route,
            format_version,
            usb_function,
            gateway_route,
            gateway_mode,
            terminal_mode,
            selected_my_callsign,
            my_callsign,
            rpt1,
            rpt2,
            gateway_callsign,
            gateway_repeater_server,
            findings: Vec::new(),
        };
        result.findings = result.compare();
        Ok(result)
    }

    fn compare(&self) -> Vec<TerminalFinding> {
        let mut findings = Vec::new();
        if self.my_callsign.bytes().all(|byte| byte == b' ') {
            findings.push(TerminalFinding::MissingMyCallsign);
        } else if !self.my_callsign.as_bytes().get(7).is_some_and(|suffix| {
            suffix.is_ascii_uppercase() && !matches!(suffix, b'G' | b'I' | b'S')
        }) {
            findings.push(TerminalFinding::MyCallsignSuffixNeedsReview);
        }
        if self.gateway_callsign.bytes().all(|byte| byte == b' ') {
            findings.push(TerminalFinding::MissingGatewayCallsign);
        }
        if self
            .gateway_repeater_server
            .bytes()
            .all(|byte| byte == b' ')
        {
            findings.push(TerminalFinding::MissingGatewayRepeaterServer);
        }
        if !self.gateway_route.matches(self.desired_route) {
            findings.push(TerminalFinding::RouteMismatch);
        }
        if self.usb_function == TerminalUsbFunction::MassStorage {
            findings.push(TerminalFinding::MassStorage);
        }
        if self.terminal_mode != TerminalMode::Reflector {
            findings.push(TerminalFinding::WrongTerminalMode);
        }
        if self.profile != self.active_profile {
            findings.push(TerminalFinding::ProfileNotInUse);
        }
        if self.gateway_mode != TerminalGatewayMode::Off {
            findings.push(TerminalFinding::GatewayAlreadyActive);
        }
        findings
    }
}

/// Why the settings of Reflector Terminal Mode cannot be read.
///
/// `field` is the number and name of the menu. The name in the registry is in
/// the [source](std::error::Error::source).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TerminalPreflightError {
    /// The memory has a format that this crate does not know.
    #[error("the memory has the unknown format {actual}")]
    UnsupportedFormatVersion {
        /// The format.
        actual: u8,
    },
    /// The stored number stands for no choice of the menu.
    #[error("{field} has the unknown value {value}")]
    UnknownScalar {
        /// The setting.
        field: &'static str,
        /// The number.
        value: u8,
    },
    /// The registry does not have the field in the form that is expected.
    #[error("{field} does not have a supported registry descriptor")]
    RegistryField {
        /// The setting.
        field: &'static str,
    },
    /// The setting was not read.
    #[error("{field} could not be read")]
    FieldDecode {
        /// The setting.
        field: &'static str,
        /// Which bytes are missing.
        #[source]
        source: SchemaError,
    },
    /// The stored text is not UTF-8.
    #[error("{field} contains invalid UTF-8")]
    InvalidUtf8 {
        /// The setting.
        field: &'static str,
        /// What is wrong with the bytes.
        #[source]
        source: std::str::Utf8Error,
    },
    /// The stored text has a character that the setting does not take.
    #[error("{field} contains unsupported character {character:?}")]
    UnsafeText {
        /// The setting.
        field: &'static str,
        /// The character.
        character: char,
    },
}

#[derive(Debug, Clone, Copy)]
enum Field {
    ActivePm,
    UsbFunction,
    GatewayRoute,
    GatewayMode,
    MySelection,
    TerminalMode,
    MyCallsign(u8),
    Rpt1,
    Rpt2,
    GatewayCallsign,
    GatewayRepeaterServer,
}

impl Field {
    const SCALARS: [Self; 6] = [
        Self::ActivePm,
        Self::UsbFunction,
        Self::GatewayRoute,
        Self::GatewayMode,
        Self::MySelection,
        Self::TerminalMode,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::ActivePm => "the profile in use",
            Self::UsbFunction => "Menu 980 USB function",
            Self::GatewayRoute => "Menu 986 DV Gateway interface",
            Self::GatewayMode => "Menu 650 DV Gateway mode",
            Self::MySelection => "Menu 651 MY selection",
            Self::TerminalMode => "Menu 670 Terminal subtype",
            Self::MyCallsign(_) => "Menu 651 MY callsign",
            Self::Rpt1 => "Menu 671 RPT1",
            Self::Rpt2 => "Menu 672 RPT2",
            Self::GatewayCallsign => "Menu 660 Gateway callsign",
            Self::GatewayRepeaterServer => "Menu 661 Gateway repeater server",
        }
    }

    fn descriptor(self) -> Result<&'static FieldDescriptor, TerminalPreflightError> {
        let name = match self {
            Self::ActivePm => "pm.PmSelect",
            Self::UsbFunction => "radio.UsbFunction",
            Self::GatewayRoute => "radio.DvGatewayInterface",
            Self::GatewayMode => "dv.DvGatewayModeDvGateway",
            Self::MySelection => "dv.MyCallsignSelectDvGateway",
            Self::TerminalMode => "dv.SelectTerminalMode",
            Self::MyCallsign(0) => "dv.MyCallsignDvGatewayList[0].MyCallsignDvGateway",
            Self::MyCallsign(1) => "dv.MyCallsignDvGatewayList[1].MyCallsignDvGateway",
            Self::MyCallsign(2) => "dv.MyCallsignDvGatewayList[2].MyCallsignDvGateway",
            Self::MyCallsign(3) => "dv.MyCallsignDvGatewayList[3].MyCallsignDvGateway",
            Self::MyCallsign(4) => "dv.MyCallsignDvGatewayList[4].MyCallsignDvGateway",
            Self::MyCallsign(5) => "dv.MyCallsignDvGatewayList[5].MyCallsignDvGateway",
            Self::MyCallsign(value) => return Err(Self::MySelection.unknown(value)),
            Self::Rpt1 => "dv.RPT1DvGateway",
            Self::Rpt2 => "dv.RPT2DvGateway",
            Self::GatewayCallsign => "dv.GatewayCallsign",
            Self::GatewayRepeaterServer => "dv.GatewayRepeaterServer",
        };
        let field = menu_field(name).ok_or_else(|| self.registry_error())?;
        let descriptor = &field.descriptor;
        let expected_per_profile = !matches!(self, Self::ActivePm);
        let expected_codec = match self {
            Self::MyCallsign(_) | Self::Rpt1 | Self::Rpt2 | Self::GatewayCallsign => matches!(
                descriptor.codec.spec(),
                CodecSpec::FixedString {
                    len: 8,
                    encoding: StringEncoding::Utf8,
                    padding: 0,
                }
            ),
            Self::GatewayRepeaterServer => matches!(
                descriptor.codec.spec(),
                CodecSpec::FixedString {
                    len: 64,
                    encoding: StringEncoding::Utf8,
                    padding: 0,
                }
            ),
            _ => matches!(descriptor.codec.spec(), CodecSpec::Byte { .. }),
        };
        if field.is_blob || descriptor.is_per_profile() != expected_per_profile || !expected_codec {
            return Err(self.registry_error());
        }
        Ok(descriptor)
    }

    const fn registry_error(self) -> TerminalPreflightError {
        TerminalPreflightError::RegistryField {
            field: self.label(),
        }
    }

    const fn unknown(self, value: u8) -> TerminalPreflightError {
        TerminalPreflightError::UnknownScalar {
            field: self.label(),
            value,
        }
    }

    fn byte(self, memory: &Configuration, profile: Profile) -> Result<u8, TerminalPreflightError> {
        read_byte(self.descriptor()?, self.label(), memory, profile)
    }

    fn text(
        self,
        memory: &Configuration,
        profile: Profile,
    ) -> Result<String, TerminalPreflightError> {
        let descriptor = self.descriptor()?;
        let bytes = descriptor
            .region(Some(profile))
            .and_then(|region| {
                memory
                    .bytes(region)
                    .map_err(|source| descriptor.not_read(source))
            })
            .map_err(|source| TerminalPreflightError::FieldDecode {
                field: self.label(),
                source,
            })?;
        let end = bytes
            .iter()
            .rposition(|byte| *byte != 0)
            .map_or(0, |index| index + 1);
        let meaningful = bytes.get(..end).ok_or_else(|| self.registry_error())?;
        let text = std::str::from_utf8(meaningful).map_err(|source| {
            TerminalPreflightError::InvalidUtf8 {
                field: self.label(),
                source,
            }
        })?;
        if let Some(character) = text.chars().find(|character| !self.accepts(*character)) {
            return Err(TerminalPreflightError::UnsafeText {
                field: self.label(),
                character,
            });
        }
        Ok(text.to_owned())
    }

    const fn accepts(self, character: char) -> bool {
        match self {
            Self::GatewayRepeaterServer => character.is_ascii_graphic() || character == ' ',
            _ => character.is_ascii_uppercase() || character.is_ascii_digit() || character == ' ',
        }
    }
}

fn read_byte(
    descriptor: &FieldDescriptor,
    label: &'static str,
    memory: &Configuration,
    profile: Profile,
) -> Result<u8, TerminalPreflightError> {
    let value = memory.field(descriptor, Some(profile)).map_err(|source| {
        TerminalPreflightError::FieldDecode {
            field: label,
            source,
        }
    })?;
    let DecodedFieldValue::Unsigned(value) = value else {
        return Err(TerminalPreflightError::RegistryField { field: label });
    };
    u8::try_from(value).map_err(|_| TerminalPreflightError::RegistryField { field: label })
}
