//! CW settings.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 121 | width of the receive filter, [`CwFilterWidth`](crate::types::CwFilterWidth) | `radio.CwWidth` | 1.0 kHz |
//! | 170 | pitch, [`CwPitch`] | `radio.CwPitchFreq` | 800 Hz |
//! | 171 | `Reverse` receives CW as lower sideband, `Normal` as upper sideband | `radio.CwReverse` | Normal |

use crate::error::ValidationError;

/// Pitch of the CW tone: 400 to 1000 Hz in steps of 100 Hz (Menu 170, default
/// 800 Hz).
///
/// The operator hears this tone while sending. It is also the center of the
/// receive filter that Menu 121 sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CwPitch(u16);

impl CwPitch {
    /// Lowest pitch in Hz.
    pub const MIN_HZ: u16 = 400;

    /// Highest pitch in Hz.
    pub const MAX_HZ: u16 = 1000;

    /// Step in Hz.
    pub const STEP_HZ: u16 = 100;

    /// 800 Hz.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(800)
    }

    /// Checks a pitch in Hz.
    ///
    /// # Errors
    ///
    /// [`ValidationError::CwPitchOutOfRange`] unless `hz` is 400, 500, 600, 700,
    /// 800, 900 or 1000.
    pub const fn new(hz: u16) -> Result<Self, ValidationError> {
        if hz >= Self::MIN_HZ && hz <= Self::MAX_HZ && hz.is_multiple_of(Self::STEP_HZ) {
            Ok(Self(hz))
        } else {
            Err(ValidationError::CwPitchOutOfRange { hz })
        }
    }

    /// The pitch in Hz.
    #[must_use]
    pub const fn as_hz(self) -> u16 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cw_pitch_valid_range() {
        let mut count = 0;
        let mut hz = CwPitch::MIN_HZ;
        while hz <= CwPitch::MAX_HZ {
            assert!(CwPitch::new(hz).is_ok(), "valid pitch {hz} rejected");
            count += 1;
            hz += CwPitch::STEP_HZ;
        }
        // 400, 500, 600, 700, 800, 900, 1000 = 7 valid values.
        assert_eq!(count, 7);
    }

    #[test]
    fn cw_pitch_invalid_below_min() {
        assert!(matches!(
            CwPitch::new(350),
            Err(ValidationError::CwPitchOutOfRange { hz: 350 })
        ));
    }

    #[test]
    fn cw_pitch_invalid_above_max() {
        assert!(matches!(
            CwPitch::new(1050),
            Err(ValidationError::CwPitchOutOfRange { hz: 1050 })
        ));
    }

    #[test]
    fn cw_pitch_invalid_not_step() {
        assert!(matches!(
            CwPitch::new(425),
            Err(ValidationError::CwPitchOutOfRange { hz: 425 })
        ));
        assert!(matches!(
            CwPitch::new(801),
            Err(ValidationError::CwPitchOutOfRange { hz: 801 })
        ));
    }

    #[test]
    fn cw_pitch_boundary_values() {
        assert!(CwPitch::new(400).is_ok());
        assert!(CwPitch::new(1000).is_ok());
    }

    #[test]
    fn cw_pitch_default() {
        let pitch = CwPitch::factory_default();
        assert_eq!(pitch.as_hz(), 800);
    }
}
