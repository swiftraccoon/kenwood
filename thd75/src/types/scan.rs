//! Scan settings.
//!
//! | Menu | Setting |
//! |------|---------|
//! | 130 | how a scan resumes after a signal, see [`ScanResumeMethod`]; default time |
//! | 131 | the same for DV and DR; default seek |
//! | 132 | wait of the time method: 1 to 10 seconds, default 5 |
//! | 133 | wait of the carrier method: 1 to 10 seconds, default 2 |
//! | 134 | priority scan; default off |
//!
//! [`Radio::set_analog_scan_resume_via_mcp`](crate::Radio::set_analog_scan_resume_via_mcp)
//! writes Menu 130 and
//! [`Radio::set_digital_scan_resume_via_mcp`](crate::Radio::set_digital_scan_resume_via_mcp)
//! Menu 131. The library does not use the command `SR`, see
//! [`protocol`](crate::protocol).
//!
//! - Set the squelch first: if it is too low, a scan stops at noise.
//! - With CTCSS or DCS on, a scan stops at every signal and resumes at once if
//!   the tone does not match.
//! - `[PTT]`, pressed and held on a band that does not transmit, pauses a scan.
//! - The decimal point after the MHz blinks during a scan.

use super::Frequency;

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

/// The scans of the radio and the keys that start them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScanType {
    /// The range in Menu 100, in the present step. `[VFO]`, pressed and held in VFO
    /// mode.
    BandScan,
    /// All memory channels without scan lockout, at least two. `[MR]`, pressed and
    /// held.
    ///
    /// The limits of the program scans and the priority channel are left out. With
    /// `Current Band` in Menu 202, only channels of the present frequency range are
    /// scanned.
    MemoryScan,
    /// The range between two limits, one of the 50 pairs L0/U0 to L49/U49. `[VFO]`,
    /// pressed and held while the VFO frequency lies in such a range.
    ProgramScan,
    /// The 1 MHz around the present frequency: 145.000-145.995 MHz at 145.400 MHz.
    /// `[MHz]`, pressed and held.
    MhzScan,
    /// The channels of the groups that Menu 203 links, up to 30. `[MHz]`, pressed
    /// and held in memory mode.
    ///
    /// Without a linked group, the radio does a memory scan.
    GroupLinkScan,
    /// The priority channel, every 3 seconds; the radio changes to it when it is
    /// busy. Menu 134 switches the scan on.
    ///
    /// The channel must be on Band B. The scan does not work while the display
    /// shows only Band A or FM radio mode is on.
    PriorityScan,
    /// The present VFO frequency or memory channel and the call channel in turn,
    /// also if the channel has scan lockout. `[CALL]`, pressed and held.
    CallScan,
}

/// What a band scope shows: a range around a frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VisualScanRange {
    /// The frequency in the middle.
    pub center: Frequency,
    /// The width.
    pub range: VisualRange,
}

/// Width of a band scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VisualRange {
    /// 1 MHz to each side.
    Narrow,
    /// 2.5 MHz to each side.
    Medium,
    /// 5 MHz to each side.
    Wide,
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

    #[test]
    fn visual_scan_range_construction() {
        let range = VisualScanRange {
            center: Frequency::new(145_000_000),
            range: VisualRange::Medium,
        };
        assert_eq!(range.center.as_hz(), 145_000_000);
        assert_eq!(range.range, VisualRange::Medium);
    }

    #[test]
    fn scan_type_debug() {
        let types = [
            ScanType::BandScan,
            ScanType::MemoryScan,
            ScanType::ProgramScan,
            ScanType::MhzScan,
            ScanType::GroupLinkScan,
            ScanType::PriorityScan,
            ScanType::CallScan,
        ];
        for t in types {
            assert!(
                !format!("{t:?}").is_empty(),
                "Debug output for {t:?} must be non-empty"
            );
        }
    }
}
