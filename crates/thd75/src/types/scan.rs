//! Scan settings.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 130 | how a scan resumes after a signal, [`ScanResumeMethod`] | `radio.ScanResumeAnalog` | time |
//! | 131 | the same for DV and DR | `radio.ScanResumeDigital` | seek |
//! | 132 | wait of the time method, [`ScanRestartDelay`](crate::types::ScanRestartDelay) | `radio.TimeRestart` | 5 seconds |
//! | 133 | wait of the carrier method | `radio.CarrierRestart` | 2 seconds |
//! | 134 | priority scan | `radio.PriorityScan` | off |
//! | 135 | scan auto backlight | `radio.ScanAutoBacklight` | off |
//!
//! [`Radio::apply_menu_patches`](crate::Radio::apply_menu_patches) writes them.
//! The library does not use the command `SR`, see
//! [`protocol`](crate::protocol).
//!
//! # Kinds of scans
//!
//! The keys are pressed and held.
//!
//! | Scan | What it scans | Keys |
//! |------|---------------|------|
//! | Band | the range in Menu 100, in the present step | `[VFO]` in VFO mode |
//! | Program | the range between two limits, one of the 50 pairs L0/U0 to L49/U49 | `[VFO]` while the VFO frequency lies in such a range |
//! | MHz | the 1 MHz around the present frequency: 145.000-145.995 MHz at 145.400 MHz | `[MHz]` |
//! | Memory | all memory channels without scan lockout, at least two | `[MR]` |
//! | Group link | the channels of the groups that Menu 203 links, up to 30; without one, a memory scan | `[MHz]` in memory mode |
//! | Call | the present frequency or channel and the call channel in turn, also with scan lockout | `[CALL]` |
//! | Priority | the priority channel, every 3 seconds; the radio changes to it when it is busy | none, see Menu 134 |
//!
//! - A memory scan leaves out the limits of the program scans and the priority
//!   channel. With `Current Band` in Menu 202, it scans only channels of the
//!   present frequency range.
//! - The priority channel must be on Band B. Priority scan does not work while
//!   the display shows only Band A or FM radio mode is on.
//! - A band scope shows 1, 2.5 or 5 MHz to each side of a frequency.
//!
//! # Hints
//!
//! - Set the squelch first: if it is too low, a scan stops at noise.
//! - With CTCSS or DCS on, a scan stops at every signal and resumes at once if
//!   the tone does not match.
//! - `[PTT]`, pressed and held on a band that does not transmit, pauses a scan.
//! - The decimal point after the MHz blinks during a scan.

/// How a scan goes on after it stopped at a signal: Menu 130 for analog modes
/// (default time), Menu 131 for DV and DR (default seek).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScanResumeMethod {
    /// It resumes after the time in Menu 132, even if the signal is still there.
    /// Stored number 0.
    TimeOperated,
    /// It resumes when the signal has been gone for the time in Menu 133. Stored
    /// number 1.
    CarrierOperated,
    /// It stays at the first signal until the user resumes it. Stored number 2.
    Seek,
}

impl ScanResumeMethod {
    /// Number of methods.
    pub const COUNT: u8 = 3;

    /// All methods, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::TimeOperated, Self::CarrierOperated, Self::Seek];

    /// The method for a stored number, `None` above 2.
    #[must_use]
    pub const fn from_raw(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::TimeOperated),
            1 => Some(Self::CarrierOperated),
            2 => Some(Self::Seek),
            _ => None,
        }
    }

    /// The stored number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::TimeOperated => 0,
            Self::CarrierOperated => 1,
            Self::Seek => 2,
        }
    }
}

impl TryFrom<u8> for ScanResumeMethod {
    type Error = crate::error::ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_raw(value).ok_or(crate::error::ValidationError::SettingOutOfRange {
            name: "scan resume method",
            value,
            detail: "must be 0-2",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_resume_roundtrip() -> Result<(), Box<dyn std::error::Error>> {
        for (raw, expected) in (0..ScanResumeMethod::COUNT).zip(ScanResumeMethod::ALL) {
            let method = ScanResumeMethod::from_raw(raw).ok_or("valid resume method rejected")?;
            assert_eq!(method.as_raw(), raw);
            assert_eq!(method, expected);
        }
        Ok(())
    }

    #[test]
    fn scan_resume_invalid() {
        assert!(ScanResumeMethod::from_raw(3).is_none());
        assert!(ScanResumeMethod::from_raw(255).is_none());
    }

    #[test]
    fn scan_resume_values() {
        assert_eq!(ScanResumeMethod::TimeOperated.as_raw(), 0);
        assert_eq!(ScanResumeMethod::CarrierOperated.as_raw(), 1);
        assert_eq!(ScanResumeMethod::Seek.as_raw(), 2);
    }
}
