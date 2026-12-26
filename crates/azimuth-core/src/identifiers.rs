//! Numbers that the core gives out and that a later call has to give back.

use std::num::NonZeroU64;

use checked_newtype::{checked_integer_traits, forward_formats};

/// Zero, which no picture and no set of values has as its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("operation identifier must be nonzero")]
pub struct IdentifierError;

/// The number of a picture of the screen, `UInt64` in Swift.
///
/// [`AutomationController::guarded_tap`](crate::AutomationController::guarded_tap)
/// takes the number of the latest picture. It is good for one tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScreenLeaseId(NonZeroU64);

impl ScreenLeaseId {
    /// Make a number. Only the one of the latest picture can be used.
    ///
    /// # Errors
    ///
    /// Returns [`IdentifierError`] for zero.
    pub const fn new(value: u64) -> Result<Self, IdentifierError> {
        match NonZeroU64::new(value) {
            Some(value) => Ok(Self(value)),
            None => Err(IdentifierError),
        }
    }

    pub(crate) const fn from_nonzero(value: NonZeroU64) -> Self {
        Self(value)
    }

    /// Return the number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

checked_integer_traits!(ScreenLeaseId, u64, get, IdentifierError);
forward_formats!(ScreenLeaseId, get: Display);

/// The number of a set of setting values that was read, `UInt64` in Swift.
///
/// A [`SettingChange`](crate::SettingChange) names the latest set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SettingSnapshotId(NonZeroU64);

impl SettingSnapshotId {
    /// Make a number. Only the one of the latest set can be used.
    ///
    /// # Errors
    ///
    /// Returns [`IdentifierError`] for zero.
    pub const fn new(value: u64) -> Result<Self, IdentifierError> {
        match NonZeroU64::new(value) {
            Some(value) => Ok(Self(value)),
            None => Err(IdentifierError),
        }
    }

    pub(crate) const fn from_nonzero(value: NonZeroU64) -> Self {
        Self(value)
    }

    /// Return the number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

checked_integer_traits!(SettingSnapshotId, u64, get, IdentifierError);
forward_formats!(SettingSnapshotId, get: Display);

uniffi::custom_type!(ScreenLeaseId, u64);
uniffi::custom_type!(SettingSnapshotId, u64);

#[cfg(test)]
mod tests {
    use super::{ScreenLeaseId, SettingSnapshotId};

    #[test]
    fn zero_from_swift_is_refused() -> Result<(), Box<dyn std::error::Error>> {
        let screen = <ScreenLeaseId as uniffi::Lift<crate::UniFfiTag>>::try_lift(0);
        let settings = <SettingSnapshotId as uniffi::Lift<crate::UniFfiTag>>::try_lift(0);
        assert!(screen.is_err(), "zero screen lease crossed FFI validation");
        assert!(
            settings.is_err(),
            "zero setting snapshot crossed FFI validation"
        );
        assert_eq!(
            <ScreenLeaseId as uniffi::Lift<crate::UniFfiTag>>::try_lift(1)?.get(),
            1
        );
        assert_eq!(
            <SettingSnapshotId as uniffi::Lift<crate::UniFfiTag>>::try_lift(u64::MAX)?.get(),
            u64::MAX
        );
        Ok(())
    }
}
