// Portions of this file are derived from MMDVMHost by Jonathan Naylor
// G4KLX, Copyright (C) 2015-2026, licensed under GPL-2.0-or-later.
// See LICENSE for full attribution.

//! The mode of a modem: `MODE_*` in `MMDVMHost/Defines.h` and the states in
//! `MMDVM/Globals.h`.

use std::fmt;

use crate::command::{
    MODE_DMR, MODE_DSTAR, MODE_FM, MODE_IDLE, MODE_NXDN, MODE_P25, MODE_POCSAG, MODE_YSF,
};
use crate::error::MmdvmError;

/// The mode in which a modem works.
///
/// The states of a modem that is being calibrated and the states that exist
/// only within `MMDVMHost` are no modes here. There are two ways to read a byte
/// that can be one of them:
///
/// ```
/// use mmdvm_core::ModemMode;
///
/// assert_eq!(ModemMode::from_byte(0xFF), ModemMode::Idle);
/// assert!(ModemMode::try_from(0xFF).is_err());
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModemMode {
    /// No mode.
    Idle,
    /// D-STAR.
    Dstar,
    /// DMR Tier II.
    Dmr,
    /// Yaesu System Fusion (C4FM).
    Ysf,
    /// APCO Project 25.
    P25,
    /// NXDN.
    Nxdn,
    /// POCSAG paging.
    Pocsag,
    /// Analog FM.
    Fm,
}

impl ModemMode {
    /// Return the byte of the mode.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Idle => MODE_IDLE,
            Self::Dstar => MODE_DSTAR,
            Self::Dmr => MODE_DMR,
            Self::Ysf => MODE_YSF,
            Self::P25 => MODE_P25,
            Self::Nxdn => MODE_NXDN,
            Self::Pocsag => MODE_POCSAG,
            Self::Fm => MODE_FM,
        }
    }

    /// Read a byte. One that is no mode becomes [`ModemMode::Idle`];
    /// [`Self::try_from`] refuses it.
    #[must_use]
    pub const fn from_byte(b: u8) -> Self {
        match b {
            MODE_DSTAR => Self::Dstar,
            MODE_DMR => Self::Dmr,
            MODE_YSF => Self::Ysf,
            MODE_P25 => Self::P25,
            MODE_NXDN => Self::Nxdn,
            MODE_POCSAG => Self::Pocsag,
            MODE_FM => Self::Fm,
            _ => Self::Idle,
        }
    }
}

/// Reads a byte.
///
/// # Errors
///
/// Returns [`MmdvmError::InvalidModemMode`] for a byte that is no mode.
impl TryFrom<u8> for ModemMode {
    type Error = MmdvmError;

    fn try_from(mode: u8) -> Result<Self, Self::Error> {
        match mode {
            MODE_IDLE | MODE_DSTAR | MODE_DMR | MODE_YSF | MODE_P25 | MODE_NXDN | MODE_POCSAG
            | MODE_FM => Ok(Self::from_byte(mode)),
            _ => Err(MmdvmError::InvalidModemMode { mode }),
        }
    }
}

impl From<ModemMode> for u8 {
    fn from(mode: ModemMode) -> Self {
        mode.as_byte()
    }
}

impl fmt::Display for ModemMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Idle => "idle",
            Self::Dstar => "D-STAR",
            Self::Dmr => "DMR",
            Self::Ysf => "YSF",
            Self::P25 => "P25",
            Self::Nxdn => "NXDN",
            Self::Pocsag => "POCSAG",
            Self::Fm => "FM",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn strict_conversion_rejects_every_unassigned_wire_value() -> TestResult {
        for byte in 0..=u8::MAX {
            let lenient = ModemMode::from_byte(byte);
            let strict = ModemMode::try_from(byte);
            if [0, 1, 2, 3, 4, 5, 6, 10].contains(&byte) {
                assert_eq!(u8::from(strict?), byte);
            } else {
                assert_eq!(lenient, ModemMode::Idle);
                assert!(
                    matches!(strict, Err(MmdvmError::InvalidModemMode { mode }) if mode == byte),
                    "{strict:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn roundtrip_all_known_modes() {
        let all = [
            ModemMode::Idle,
            ModemMode::Dstar,
            ModemMode::Dmr,
            ModemMode::Ysf,
            ModemMode::P25,
            ModemMode::Nxdn,
            ModemMode::Pocsag,
            ModemMode::Fm,
        ];
        for mode in all {
            let back = ModemMode::from_byte(mode.as_byte());
            assert_eq!(back, mode, "roundtrip failed for {mode:?}");
        }
    }

    #[test]
    fn unknown_byte_maps_to_idle() {
        assert_eq!(ModemMode::from_byte(0xFF), ModemMode::Idle);
        assert_eq!(ModemMode::from_byte(200), ModemMode::Idle);
        // 7 lies between POCSAG and FM.
        assert_eq!(ModemMode::from_byte(7), ModemMode::Idle);
    }

    #[test]
    fn mode_byte_values_match_command_constants() {
        assert_eq!(ModemMode::Dstar.as_byte(), MODE_DSTAR);
        assert_eq!(ModemMode::Fm.as_byte(), MODE_FM);
    }
}
