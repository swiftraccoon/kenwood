//! The model, the type and the firmware version that the radio reports.
//!
//! [`Identity`](crate::Identity) has all three, and
//! [`Radio::identify`](crate::Radio::identify) reads them.

use std::fmt;

use checked_newtype::checked_string_traits;

use crate::error::ValidationError;

/// The model that the radio reports (`ID`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RadioModel {
    /// The TM-D750.
    TmD750,
}

impl RadioModel {
    /// What a TM-D750 answers to `ID`.
    pub const TM_D750_ID: &str = "TM-D750";

    /// The name as the radio reports it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TmD750 => Self::TM_D750_ID,
        }
    }
}

impl TryFrom<&str> for RadioModel {
    type Error = ValidationError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        if value == Self::TM_D750_ID {
            Ok(Self::TmD750)
        } else {
            Err(ValidationError::UnsupportedRadioModel {
                model: value.to_owned(),
            })
        }
    }
}

impl fmt::Display for RadioModel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// What the radio reports as its type (`TY`), such as `K,2,1` on a radio for
/// North America.
///
/// The meaning of the parts is not known. Other radios may report a text of
/// another form.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RadioType(String);

checked_string_traits!(RadioType, ValidationError);

impl RadioType {
    /// Check a text: at least one character, all printable ASCII without spaces.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidRadioTypePayload`] for any other text.
    pub fn new(payload: &str) -> Result<Self, ValidationError> {
        Self::validate(payload)?;
        Ok(Self(payload.to_owned()))
    }

    fn validate(text: &str) -> Result<(), ValidationError> {
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_graphic()) {
            Err(ValidationError::InvalidRadioTypePayload {
                payload: text.to_owned(),
            })
        } else {
            Ok(())
        }
    }

    /// The text as the radio reports it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The version of the firmware that the radio reports (`FV`), such as `1.02`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FirmwareIdentity(String);

checked_string_traits!(FirmwareIdentity, ValidationError);

impl FirmwareIdentity {
    /// The greatest length.
    pub const MAX_LEN: usize = 8;

    /// Check a text: 1 to 8 printable ASCII characters without spaces.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::FirmwareIdentityLength`] for another length, and
    /// [`ValidationError::InvalidFirmwareIdentityByte`] for another character.
    pub fn new(value: &str) -> Result<Self, ValidationError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(text: &str) -> Result<(), ValidationError> {
        if !(1..=Self::MAX_LEN).contains(&text.len()) {
            return Err(ValidationError::FirmwareIdentityLength {
                len: text.len(),
                max: Self::MAX_LEN,
            });
        }
        if let Some((offset, byte)) = text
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

    /// The text as the radio reports it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn assert_owned_transfer<T>(text: &str) -> TestResult
    where
        T: TryFrom<String> + AsRef<str> + Into<String>,
        T::Error: std::error::Error + 'static,
    {
        let input = text.to_owned();
        let allocation = input.as_ptr();
        let checked = T::try_from(input)?;
        assert_eq!(checked.as_ref(), text);
        let output: String = checked.into();
        assert_eq!(
            output.as_ptr(),
            allocation,
            "checked conversions transfer owned text"
        );
        Ok(())
    }

    #[test]
    fn checked_text_conversions_transfer_the_callers_allocation() -> TestResult {
        use crate::memory::{ChannelNameText, My1Callsign, Pm1Name};
        use crate::types::{AprsCallsign, UrCallsign};

        assert_owned_transfer::<RadioType>("K,2,1")?;
        assert_owned_transfer::<FirmwareIdentity>("1.02")?;
        assert_owned_transfer::<AprsCallsign>("N0CALL-7")?;
        assert_owned_transfer::<UrCallsign>("CQCQCQ")?;
        assert_owned_transfer::<Pm1Name>("TRAVEL")?;
        assert_owned_transfer::<ChannelNameText>("LOCAL")?;
        assert_owned_transfer::<My1Callsign>("N0CALL A")?;
        Ok(())
    }

    #[test]
    fn model_accepts_only_the_exact_string() {
        assert_eq!(RadioModel::try_from("TM-D750"), Ok(RadioModel::TmD750));
        let rejected = RadioModel::try_from("TH-D75");
        assert!(
            matches!(rejected, Err(ValidationError::UnsupportedRadioModel { .. })),
            "{rejected:?}"
        );
    }

    #[test]
    fn radio_type_preserves_the_exact_printable_payload() -> TestResult {
        let observed = RadioType::new("K,2,1")?;
        assert_eq!(observed.as_str(), "K,2,1");
        assert_eq!(observed.to_string(), "K,2,1");
        assert_eq!(RadioType::new("J")?.as_str(), "J");
        let rejected = RadioType::new("");
        assert!(
            matches!(
                rejected,
                Err(ValidationError::InvalidRadioTypePayload { .. })
            ),
            "{rejected:?}"
        );
        assert!(RadioType::new("K,\r,1").is_err());
        Ok(())
    }

    #[test]
    fn firmware_identity_bounds_and_bytes() -> TestResult {
        assert_eq!(FirmwareIdentity::new("1.00")?.as_str(), "1.00");
        let long = FirmwareIdentity::new("123456789");
        assert!(
            matches!(
                long,
                Err(ValidationError::FirmwareIdentityLength { len: 9, max: 8 })
            ),
            "{long:?}"
        );
        let space = FirmwareIdentity::new("1 0");
        assert!(
            matches!(
                space,
                Err(ValidationError::InvalidFirmwareIdentityByte { offset: 1, .. })
            ),
            "{space:?}"
        );
        Ok(())
    }
}
