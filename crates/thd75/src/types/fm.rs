//! The broadcast FM receiver, 76.0 to 108.0 MHz in steps of 50 or 100 kHz.
//!
//! There are two ways to hear a station:
//!
//! - Band B in the mode WFM, tuned to 76-108 MHz.
//! - FM radio mode (Menu 700). It runs beside the two bands, APRS and D-STAR,
//!   and is silent while a band receives and for the time in Menu 701 after
//!   that (1 to 10 seconds, default 3;
//!   [`AutoMuteReturnDelay`](crate::types::AutoMuteReturnDelay)).
//!
//! [`Radio::get_fm_radio`](crate::Radio::get_fm_radio) reads whether FM radio
//! mode is on and
//! [`Radio::set_fm_radio_via_mcp`](crate::Radio::set_fm_radio_via_mcp) switches
//! it: the radio answers `N` when the command `FR` tries to. No command changes
//! the ten station memories (Menu 710).
//!
//! FM radio mode cannot be switched on while Band B is in the range LF/MF, HF,
//! 50 or FMBC, or while priority scan, the weather alert or the IF or Detect
//! output is on. While it is on, Menus 105, 134, 200, 203, 204, 210 and 220 are
//! blocked, and the display shows `WFM`.
//!
//! At the radio, `[ENT]` and the number keys enter a frequency, `[MODE]`
//! changes between tuning and the station memories (if there are any), and
//! `[A/B]` searches for the next station and then shows `<<Tuned>>`. Menu 181
//! has a setting of its own for the LED.

use std::fmt;

use crate::error::ValidationError;

use super::Frequency;

/// Lowest frequency, 76.0 MHz.
pub const FM_RADIO_MIN: Frequency = Frequency::new(76_000_000);

/// Highest frequency, 108.0 MHz.
pub const FM_RADIO_MAX: Frequency = Frequency::new(108_000_000);

/// Number of station memories.
pub const FM_RADIO_CHANNEL_COUNT: u8 = 10;

/// One of the ten station memories, FM0 to FM9 (Menu 710).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FmRadioChannel {
    number: u8,
    frequency: Frequency,
    name: String,
}

impl FmRadioChannel {
    /// Checks number, frequency and name of a station.
    ///
    /// # Errors
    ///
    /// - [`ValidationError::FmRadioChannelOutOfRange`] for a number above 9.
    /// - [`ValidationError::FmRadioFrequencyOutOfRange`] outside 76.0 to 108.0 MHz.
    /// - [`ValidationError::FmRadioNameTooLong`] for a name above 8 bytes.
    pub fn new(number: u8, frequency: Frequency, name: String) -> Result<Self, ValidationError> {
        if number >= FM_RADIO_CHANNEL_COUNT {
            return Err(ValidationError::FmRadioChannelOutOfRange { channel: number });
        }
        if !(FM_RADIO_MIN..=FM_RADIO_MAX).contains(&frequency) {
            return Err(ValidationError::FmRadioFrequencyOutOfRange {
                frequency_hz: frequency.as_hz(),
            });
        }
        if name.len() > 8 {
            return Err(ValidationError::FmRadioNameTooLong { len: name.len() });
        }
        Ok(Self {
            number,
            frequency,
            name,
        })
    }

    /// Number of the memory, 0 to 9.
    #[must_use]
    pub const fn number(&self) -> u8 {
        self.number
    }

    /// Frequency of the station.
    #[must_use]
    pub const fn frequency(&self) -> Frequency {
        self.frequency
    }

    /// Name of the station, up to 8 bytes; may be empty.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Frequency of the station in MHz.
    #[must_use]
    pub fn frequency_mhz(&self) -> f64 {
        self.frequency.as_mhz()
    }
}

impl fmt::Display for FmRadioChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.name.is_empty() {
            write!(f, "FM{}: {}", self.number, self.frequency)
        } else {
            write!(f, "FM{}: {} ({})", self.number, self.frequency, self.name)
        }
    }
}

/// How FM radio mode chooses a station.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FmRadioMode {
    /// By its frequency.
    Tuning,
    /// From the ten memories FM0 to FM9.
    Memory,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fm_channel_valid() -> Result<(), Box<dyn std::error::Error>> {
        let ch = FmRadioChannel::new(0, Frequency::new(89_100_000), "NPR".to_owned())?;
        assert_eq!(ch.number(), 0);
        assert_eq!(ch.frequency(), Frequency::new(89_100_000));
        assert!((ch.frequency_mhz() - 89.1).abs() < 0.001);
        assert_eq!(ch.name(), "NPR");
        Ok(())
    }

    #[test]
    fn fm_channel_invalid_number() {
        assert!(matches!(
            FmRadioChannel::new(10, Frequency::new(89_100_000), String::new()),
            Err(ValidationError::FmRadioChannelOutOfRange { channel: 10 })
        ));
    }

    #[test]
    fn fm_channel_invalid_frequency_low() {
        assert!(matches!(
            FmRadioChannel::new(0, Frequency::new(75_000_000), String::new()),
            Err(ValidationError::FmRadioFrequencyOutOfRange {
                frequency_hz: 75_000_000
            })
        ));
    }

    #[test]
    fn fm_channel_invalid_frequency_high() {
        assert!(matches!(
            FmRadioChannel::new(0, Frequency::new(109_000_000), String::new()),
            Err(ValidationError::FmRadioFrequencyOutOfRange {
                frequency_hz: 109_000_000
            })
        ));
    }

    #[test]
    fn fm_channel_name_too_long() {
        assert!(matches!(
            FmRadioChannel::new(0, Frequency::new(89_100_000), "123456789".to_owned()),
            Err(ValidationError::FmRadioNameTooLong { len: 9 })
        ));
    }

    #[test]
    fn fm_channel_display_with_name() -> Result<(), Box<dyn std::error::Error>> {
        let ch = FmRadioChannel::new(3, Frequency::new(101_150_000), "KFLY".to_owned())?;
        assert_eq!(ch.to_string(), "FM3: 101.150 MHz (KFLY)");
        Ok(())
    }

    #[test]
    fn fm_channel_display_without_name() -> Result<(), Box<dyn std::error::Error>> {
        let ch = FmRadioChannel::new(0, Frequency::new(88_500_000), String::new())?;
        assert_eq!(ch.to_string(), "FM0: 88.500 MHz");
        Ok(())
    }

    #[test]
    fn fm_channel_boundary_frequencies() {
        let low = FmRadioChannel::new(0, FM_RADIO_MIN, String::new());
        assert!(low.is_ok());
        let high = FmRadioChannel::new(0, FM_RADIO_MAX, String::new());
        assert!(high.is_ok());
    }

    #[test]
    fn fm_radio_mode_debug() {
        assert_eq!(format!("{:?}", FmRadioMode::Tuning), "Tuning");
        assert_eq!(format!("{:?}", FmRadioMode::Memory), "Memory");
    }
}
