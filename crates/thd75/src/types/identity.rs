//! What a radio says about itself.
//!
//! | Command | Answer | Type |
//! |---------|--------|------|
//! | `ID` | the model, `TH-D75` | [`RadioModel`] |
//! | `FV` | the firmware version, such as `1.03` | [`FirmwareIdentity`] |
//! | `AE` | serial number and model code, such as `SYN00001,K01` | [`SerialInformation`] |
//! | `TY` | region and hardware variant, such as `K,2` | [`RadioType`] |

use std::fmt;
use std::str::FromStr;

use checked_newtype::{checked_integer_traits, checked_string_traits};

use crate::error::ValidationError;

/// The model that answers the command `ID`. The library works with the TH-D75
/// only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RadioModel {
    /// TH-D75A or TH-D75E; the answer is the same for both. [`RadioRegion`] tells
    /// them apart.
    ThD75,
}

impl RadioModel {
    /// The answer of a TH-D75.
    pub const TH_D75_ID: &str = "TH-D75";

    /// The answer of the model, `TH-D75`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ThD75 => Self::TH_D75_ID,
        }
    }
}

impl TryFrom<&str> for RadioModel {
    type Error = ValidationError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            Self::TH_D75_ID => Ok(Self::ThD75),
            _ => Err(ValidationError::UnsupportedRadioModel {
                model: value.to_owned(),
            }),
        }
    }
}

impl TryFrom<String> for RadioModel {
    type Error = ValidationError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

impl FromStr for RadioModel {
    type Err = ValidationError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value)
    }
}

impl fmt::Display for RadioModel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl AsRef<str> for RadioModel {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Firmware version of the radio (Menu 991), as the command `FV` answers it: 1
/// to 8 visible ASCII characters.
///
/// `1.03` and `1.03.000` are versions of Kenwood. `1.03.AZM` is a patched 1.03
/// for remote operation, in which the commands `GM` and `GW` have another
/// meaning.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FirmwareIdentity(String);

impl FirmwareIdentity {
    /// Most characters of a version.
    pub const MAX_LEN: usize = 8;

    /// Checks a version.
    ///
    /// # Errors
    ///
    /// [`ValidationError::FirmwareIdentityLength`] unless `value` has 1 to 8 bytes,
    /// [`ValidationError::InvalidFirmwareIdentityByte`] for a space, a control
    /// character or a character outside ASCII.
    pub fn new(value: &str) -> Result<Self, ValidationError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), ValidationError> {
        if !(1..=Self::MAX_LEN).contains(&value.len()) {
            return Err(ValidationError::FirmwareIdentityLength {
                len: value.len(),
                max: Self::MAX_LEN,
            });
        }
        if let Some((offset, byte)) = value
            .bytes()
            .enumerate()
            .find(|(_, byte)| !byte.is_ascii_graphic())
        {
            return Err(ValidationError::InvalidFirmwareIdentityByte {
                offset,
                value: byte,
            });
        }
        Ok(())
    }

    /// The version.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Number of characters.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Always `false`: an empty version is refused.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        false
    }
}

checked_string_traits!(FirmwareIdentity, ValidationError);

/// Serial number of the radio: 8 printable ASCII characters without a comma.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SerialNumber(String);

impl SerialNumber {
    /// Characters of a serial number.
    pub const WIRE_LEN: usize = 8;

    /// Checks a serial number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IdentityFieldLength`] unless `value` has 8 bytes,
    /// [`ValidationError::InvalidIdentityFieldByte`] for a comma, a control
    /// character or a character outside ASCII.
    pub fn new(value: &str) -> Result<Self, ValidationError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), ValidationError> {
        validate_identity_field(value, "serial number", Self::WIRE_LEN)
    }

    /// The serial number.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(SerialNumber, ValidationError);

/// Code that stands behind the serial number: 3 printable ASCII characters
/// without a comma, such as `K01`. Its meaning is unknown.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModelCode(String);

impl ModelCode {
    /// Characters of a code.
    pub const WIRE_LEN: usize = 3;

    /// Checks a code.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IdentityFieldLength`] unless `value` has 3 bytes,
    /// [`ValidationError::InvalidIdentityFieldByte`] for a comma, a control
    /// character or a character outside ASCII.
    pub fn new(value: &str) -> Result<Self, ValidationError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), ValidationError> {
        validate_identity_field(value, "model code", Self::WIRE_LEN)
    }

    /// The code.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(ModelCode, ValidationError);

/// Serial number and model code: the answer to the command `AE`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SerialInformation {
    serial_number: SerialNumber,
    model_code: ModelCode,
}

impl SerialInformation {
    /// Puts the two parts together.
    #[must_use]
    pub const fn new(serial_number: SerialNumber, model_code: ModelCode) -> Self {
        Self {
            serial_number,
            model_code,
        }
    }

    /// The serial number.
    #[must_use]
    pub const fn serial_number(&self) -> &SerialNumber {
        &self.serial_number
    }

    /// The model code.
    #[must_use]
    pub const fn model_code(&self) -> &ModelCode {
        &self.model_code
    }

    /// The two parts.
    #[must_use]
    pub fn into_parts(self) -> (SerialNumber, ModelCode) {
        (self.serial_number, self.model_code)
    }
}

/// Market that the radio was made for, from the command `TY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RadioRegion {
    /// Another market. The radio answers `0`.
    Other,
    /// Europe (TH-D75E). The radio answers `E`.
    Europe,
    /// Japan. The radio answers `J`.
    Japan,
    /// United States (TH-D75A). The radio answers `K`.
    UnitedStates,
}

impl RadioRegion {
    /// The character that the radio answers.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Other => "0",
            Self::Europe => "E",
            Self::Japan => "J",
            Self::UnitedStates => "K",
        }
    }
}

impl TryFrom<&str> for RadioRegion {
    type Error = ValidationError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "0" => Ok(Self::Other),
            "E" => Ok(Self::Europe),
            "J" => Ok(Self::Japan),
            "K" => Ok(Self::UnitedStates),
            _ => Err(ValidationError::UnknownRadioRegion {
                code: value.to_owned(),
            }),
        }
    }
}

impl FromStr for RadioRegion {
    type Err = ValidationError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value)
    }
}

impl fmt::Display for RadioRegion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl AsRef<str> for RadioRegion {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Hardware variant from the command `TY`: 0 to 15, one hexadecimal digit. What
/// the numbers mean is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HardwareVariant(u8);

impl HardwareVariant {
    /// Highest number.
    pub const MAX: u8 = 0x0F;

    /// Checks a number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::HardwareVariantOutOfRange`] above 15.
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value <= Self::MAX {
            Ok(Self(value))
        } else {
            Err(ValidationError::HardwareVariantOutOfRange { value })
        }
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(HardwareVariant, u8, as_raw, ValidationError);

impl fmt::Display for HardwareVariant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:X}", self.0)
    }
}

/// Region and hardware variant: the answer to the command `TY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RadioType {
    region: RadioRegion,
    hardware_variant: HardwareVariant,
}

impl RadioType {
    /// Puts the two parts together.
    #[must_use]
    pub const fn new(region: RadioRegion, hardware_variant: HardwareVariant) -> Self {
        Self {
            region,
            hardware_variant,
        }
    }

    /// The region.
    #[must_use]
    pub const fn region(self) -> RadioRegion {
        self.region
    }

    /// The hardware variant.
    #[must_use]
    pub const fn hardware_variant(self) -> HardwareVariant {
        self.hardware_variant
    }

    /// The two parts.
    #[must_use]
    pub const fn into_parts(self) -> (RadioRegion, HardwareVariant) {
        (self.region, self.hardware_variant)
    }
}

fn validate_identity_field(
    value: &str,
    field: &'static str,
    expected: usize,
) -> Result<(), ValidationError> {
    if value.len() != expected {
        return Err(ValidationError::IdentityFieldLength {
            field,
            actual: value.len(),
            expected,
        });
    }

    if let Some((offset, value)) = value
        .bytes()
        .enumerate()
        .find(|(_, value)| !(b' '..=b'~').contains(value) || *value == b',')
    {
        return Err(ValidationError::InvalidIdentityFieldByte {
            field,
            offset,
            value,
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn model_accepts_only_the_exact_th_d75_identity() -> TestResult {
        assert_eq!(RadioModel::try_from("TH-D75")?, RadioModel::ThD75);
        assert_eq!(RadioModel::ThD75.to_string(), "TH-D75");

        for other in ["", "TH-D74", "TH-D75 ", "th-d75"] {
            let result = RadioModel::try_from(other).map_err(|error| error.to_string());
            assert_eq!(
                result,
                Err(format!("the radio is a {other:?}, not a TH-D75")),
                "{other:?} is another model"
            );
        }
        Ok(())
    }

    #[test]
    fn firmware_identity_preserves_known_and_unknown_tokens() -> TestResult {
        for value in ["1.03", "1.03.000", "1.03.AZM", "1.04"] {
            let identity = FirmwareIdentity::new(value)?;
            assert_eq!(identity.as_str(), value);
            assert_eq!(identity.len(), value.len());
            assert_eq!(identity.to_string(), value);
        }
        Ok(())
    }

    #[test]
    fn firmware_identity_rejects_malformed_wire_values() {
        for (version, fault) in [
            ("", "is 0 bytes long (must be 1-8)"),
            ("123456789", "is 9 bytes long (must be 1-8)"),
            (
                " 1.03",
                "has 0x20 at offset 0 (must be printable ASCII without a space)",
            ),
            (
                "1.03 ",
                "has 0x20 at offset 4 (must be printable ASCII without a space)",
            ),
            (
                "1\n03",
                "has 0x0A at offset 1 (must be printable ASCII without a space)",
            ),
            (
                "1.0é",
                "has 0xC3 at offset 3 (must be printable ASCII without a space)",
            ),
        ] {
            let result = FirmwareIdentity::new(version).map_err(|error| error.to_string());
            assert_eq!(
                result,
                Err(format!("the firmware version {fault}")),
                "{version:?} is refused"
            );
        }
    }

    #[test]
    fn serial_information_preserves_every_proven_field_value() -> TestResult {
        let information =
            SerialInformation::new(SerialNumber::new("SYN00001")?, ModelCode::new("K01")?);
        assert_eq!(information.serial_number().as_str(), "SYN00001");
        assert_eq!(information.model_code().as_str(), "K01");

        let opaque = SerialInformation::new(SerialNumber::new("A B!~123")?, ModelCode::new(" ?~")?);
        assert_eq!(opaque.into_parts().0.as_str(), "A B!~123");
        Ok(())
    }

    #[test]
    fn serial_information_rejects_wrong_width_and_cat_delimiters() {
        for value in [
            "",
            "1234567",
            "123456789",
            "1234,678",
            "1234\r678",
            "123456é",
        ] {
            assert!(
                SerialNumber::new(value).is_err(),
                "accepted malformed serial number {value:?}"
            );
        }
        for value in ["", "K0", "K001", "K,1", "K\r1", "é01"] {
            assert!(
                ModelCode::new(value).is_err(),
                "accepted malformed model code {value:?}"
            );
        }
    }

    #[test]
    fn radio_region_is_exact_and_exhaustive_over_firmware_outputs() -> TestResult {
        for (wire, expected) in [
            ("0", RadioRegion::Other),
            ("E", RadioRegion::Europe),
            ("J", RadioRegion::Japan),
            ("K", RadioRegion::UnitedStates),
        ] {
            let region = RadioRegion::try_from(wire)?;
            assert_eq!(region, expected);
            assert_eq!(region.as_str(), wire);
            assert_eq!(region.to_string(), wire);
        }

        for rejected in ["", "k", "X", "KK"] {
            assert!(
                RadioRegion::try_from(rejected).is_err(),
                "accepted impossible firmware region {rejected:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn hardware_variant_preserves_the_whole_hex_nibble_domain() -> TestResult {
        for value in 0..=HardwareVariant::MAX {
            let variant = HardwareVariant::new(value)?;
            assert_eq!(variant.as_raw(), value);
            assert_eq!(u8::from(variant), value);
            assert_eq!(variant.to_string(), format!("{value:X}"));
        }
        assert!(HardwareVariant::new(0x10).is_err());
        Ok(())
    }
}
