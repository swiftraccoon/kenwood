//! CW settings.
//!
//! | Menu | Setting |
//! |------|---------|
//! | 121 | width of the receive filter, see [`CwFilterWidth`](crate::types::CwFilterWidth) |
//! | 170 | pitch, see [`CwPitch`] |
//! | 171 | `Reverse` receives CW as lower sideband, `Normal` (default) as upper sideband |

use crate::error::ValidationError;

/// CW settings as one value. Of its fields, only the pitch has a menu in the
/// TH-D75.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CwSettings {
    /// Whether the radio receives between the elements that it sends.
    pub break_in: bool,
    /// How long the radio goes on transmitting after the last element.
    pub delay_time: CwDelay,
    /// Pitch of the CW tone.
    pub pitch_frequency: CwPitch,
    /// Whether CW is sent as a tone in FM.
    pub cw_on_fm: bool,
}

impl CwSettings {
    /// No break-in, a delay of 300 ms, a pitch of 800 Hz and no CW in FM.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self {
            break_in: false,
            delay_time: CwDelay::Ms300,
            pitch_frequency: CwPitch::factory_default(),
            cw_on_fm: false,
        }
    }
}

/// How long the radio goes on transmitting after the last CW element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CwDelay {
    /// No delay: it receives between all elements (full break-in, QSK).
    Full,
    /// 50 ms.
    Ms50,
    /// 100 ms.
    Ms100,
    /// 150 ms.
    Ms150,
    /// 200 ms.
    Ms200,
    /// 250 ms.
    Ms250,
    /// 300 ms.
    Ms300,
}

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
    fn cw_settings_factory_default() {
        let settings = CwSettings::factory_default();
        assert!(!settings.break_in);
        assert_eq!(settings.delay_time, CwDelay::Ms300);
        assert_eq!(settings.pitch_frequency.as_hz(), 800);
        assert!(!settings.cw_on_fm);
    }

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
