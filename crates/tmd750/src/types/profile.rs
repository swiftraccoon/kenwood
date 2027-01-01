//! The radio's six sets of settings.

use std::fmt;
use std::str::FromStr;

use crate::error::{ValidationError, debug_is_message};

/// Bytes from the menu settings of one profile to those of the next.
pub const PROFILE_STRIDE: u32 = 8192;

/// One of the radio's six sets of settings: PM Off, or one of the five
/// programmable memory (PM) profiles.
///
/// Its `Display` writes `PM Off` or `PM1`, which [`str::parse`] reads back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[doc(alias = "PM Channel")]
#[repr(u8)]
pub enum Profile {
    /// The settings in use while no profile is recalled.
    PmOff,
    /// Profile PM1.
    Pm1,
    /// Profile PM2.
    Pm2,
    /// Profile PM3.
    Pm3,
    /// Profile PM4.
    Pm4,
    /// Profile PM5.
    Pm5,
}

impl Profile {
    /// Every profile, PM Off first.
    pub const ALL: [Self; 6] = [
        Self::PmOff,
        Self::Pm1,
        Self::Pm2,
        Self::Pm3,
        Self::Pm4,
        Self::Pm5,
    ];

    /// The number by which the radio's memory names the profile: 0 for PM Off,
    /// 1 to 5 for PM1 to PM5.
    #[must_use]
    pub const fn index(self) -> u8 {
        self as u8
    }

    /// Bytes from the menu settings of PM Off to those of this profile.
    #[must_use]
    pub const fn offset(self) -> u32 {
        PROFILE_STRIDE * self as u32
    }

    const fn name(self) -> &'static str {
        match self {
            Self::PmOff => "PM Off",
            Self::Pm1 => "PM1",
            Self::Pm2 => "PM2",
            Self::Pm3 => "PM3",
            Self::Pm4 => "PM4",
            Self::Pm5 => "PM5",
        }
    }
}

impl fmt::Display for Profile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(self.name())
    }
}

impl From<Profile> for u8 {
    fn from(profile: Profile) -> Self {
        profile.index()
    }
}

impl TryFrom<u8> for Profile {
    type Error = ValidationError;

    /// The profile with this [`index`](Self::index).
    fn try_from(index: u8) -> Result<Self, Self::Error> {
        Self::ALL
            .get(usize::from(index))
            .copied()
            .ok_or(ValidationError::ProfileOutOfRange { index })
    }
}

debug_is_message!(UnknownProfile);

/// Text that names no profile.
#[derive(Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the profiles are PM Off and PM1 to PM5")]
pub struct UnknownProfile(());

impl FromStr for Profile {
    type Err = UnknownProfile;

    /// Case, spaces and punctuation do not matter: `pm-off` is PM Off.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let key = |text: &str| {
            text.chars()
                .filter(char::is_ascii_alphanumeric)
                .collect::<String>()
                .to_ascii_lowercase()
        };
        let wanted = key(text);
        Self::ALL
            .into_iter()
            .find(|profile| key(profile.name()) == wanted)
            .ok_or(UnknownProfile(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_profile_is_read_as_it_is_shown() -> TestResult {
        for profile in Profile::ALL {
            assert_eq!(profile.to_string().parse(), Ok(profile));
        }
        assert_eq!("pm off".parse::<Profile>()?, Profile::PmOff);
        assert_eq!("pm-3".parse::<Profile>()?, Profile::Pm3);
        for unknown in ["", "PM6", "PM", "off"] {
            assert_eq!(unknown.parse::<Profile>(), Err(UnknownProfile(())));
        }
        Ok(())
    }

    #[test]
    fn a_profile_has_one_number_and_one_place() -> TestResult {
        for (index, profile) in (0_u8..).zip(Profile::ALL) {
            assert_eq!(profile.index(), index, "{profile}");
            assert_eq!(Profile::try_from(index)?, profile);
            assert_eq!(profile.offset(), 8192 * u32::from(index), "{profile}");
        }
        assert_eq!(
            Profile::try_from(6),
            Err(ValidationError::ProfileOutOfRange { index: 6 })
        );
        Ok(())
    }
}
