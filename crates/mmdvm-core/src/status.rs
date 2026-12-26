// Portions of this file are derived from MMDVMHost by Jonathan Naylor
// G4KLX, Copyright (C) 2015-2026, licensed under GPL-2.0-or-later.
// See LICENSE for full attribution.

//! The status reply, with the layouts of `MMDVMHost/Modem.cpp:818-946`.

use checked_newtype::forward_formats;

use crate::error::MmdvmError;
use crate::mode::ModemMode;

/// Bit 0 of the state byte: TX active.
const STATE_TX: u8 = 0x01;
/// Bit 1: ADC overflow.
const STATE_ADC_OVERFLOW: u8 = 0x02;
/// Bit 2: RX buffer overflow.
const STATE_RX_OVERFLOW: u8 = 0x04;
/// Bit 3: TX buffer overflow.
const STATE_TX_OVERFLOW: u8 = 0x08;
/// Bit 4: lockout.
const STATE_LOCKOUT: u8 = 0x10;
/// Bit 5: DAC overflow.
const STATE_DAC_OVERFLOW: u8 = 0x20;
/// Bit 6: carrier detect.
const STATE_CD: u8 = 0x40;

/// Shortest status in version 1: `MMDVMHost` reads bytes 0 to 6 in any case,
/// and 7 to 9 only if they are there.
const MIN_V1_LEN: usize = 7;

/// Shortest status in version 2: `MMDVMHost` reads bytes 0 to 11 in any case.
const MIN_V2_LEN: usize = 12;

/// The flags in the status of a modem.
///
/// | Bit | Flag |
/// | --- | --- |
/// | 0 | [`tx`](Self::tx) |
/// | 1 | [`adc_overflow`](Self::adc_overflow) |
/// | 2 | [`rx_overflow`](Self::rx_overflow) |
/// | 3 | [`tx_overflow`](Self::tx_overflow) |
/// | 4 | [`lockout`](Self::lockout) |
/// | 5 | [`dac_overflow`](Self::dac_overflow) |
/// | 6 | [`cd`](Self::cd) |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct StatusFlags(u8);

impl StatusFlags {
    /// Create flags of which none is set.
    #[must_use]
    pub const fn new() -> Self {
        Self(0)
    }

    /// Take the flags from a byte. Bit 7 has no meaning and is dropped.
    #[must_use]
    pub const fn from_bits_truncate(bits: u8) -> Self {
        Self(
            bits & (STATE_TX
                | STATE_ADC_OVERFLOW
                | STATE_RX_OVERFLOW
                | STATE_TX_OVERFLOW
                | STATE_LOCKOUT
                | STATE_DAC_OVERFLOW
                | STATE_CD),
        )
    }

    /// Return the flags as a byte.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Return whether the modem transmits.
    #[must_use]
    pub const fn tx(self) -> bool {
        (self.0 & STATE_TX) != 0
    }

    /// Return whether the received signal was too strong for the ADC.
    #[must_use]
    pub const fn adc_overflow(self) -> bool {
        (self.0 & STATE_ADC_OVERFLOW) != 0
    }

    /// Return whether the receive buffer overflowed.
    #[must_use]
    pub const fn rx_overflow(self) -> bool {
        (self.0 & STATE_RX_OVERFLOW) != 0
    }

    /// Return whether the transmit buffer overflowed.
    #[must_use]
    pub const fn tx_overflow(self) -> bool {
        (self.0 & STATE_TX_OVERFLOW) != 0
    }

    /// Return whether the carrier-sense lockout is active.
    #[must_use]
    pub const fn lockout(self) -> bool {
        (self.0 & STATE_LOCKOUT) != 0
    }

    /// Return whether the transmitted signal was too strong for the DAC.
    #[must_use]
    pub const fn dac_overflow(self) -> bool {
        (self.0 & STATE_DAC_OVERFLOW) != 0
    }

    /// Return whether the modem detects a carrier.
    #[must_use]
    pub const fn cd(self) -> bool {
        (self.0 & STATE_CD) != 0
    }
}

impl From<StatusFlags> for u8 {
    fn from(flags: StatusFlags) -> Self {
        flags.bits()
    }
}

forward_formats!(StatusFlags, bits: Binary, Octal, LowerHex, UpperHex);

/// What a modem answers to [`Command::GET_STATUS`](crate::Command::GET_STATUS).
///
/// The layout of the payload depends on the
/// [version of the protocol](crate::VersionResponse::protocol):
///
/// | Field | Byte in version 1 | Byte in version 2 |
/// | --- | --- | --- |
/// | `mode` | 1 | 0 |
/// | `flags` | 2 | 1 |
/// | `dstar_space` | 3 | 3 |
/// | `dmr_space1`, `dmr_space2` | 4, 5 | 4, 5 |
/// | `ysf_space` | 6 | 6 |
/// | `p25_space` | 7 | 7 |
/// | `nxdn_space` | 8 | 8 |
/// | `pocsag_space` | 9 | 11 |
/// | `fm_space` | none | 10 |
///
/// Byte 0 of version 1 is the version of the protocol. Bytes 2 and 9 of version
/// 2 are reserved.
///
/// ```
/// use mmdvm_core::{ModemMode, ModemStatus};
///
/// let status = ModemStatus::parse_v1(&[1, 1, 0x40, 9, 0, 0, 0])?;
/// assert_eq!(status.mode, ModemMode::Dstar);
/// assert!(status.flags.cd() && !status.flags.tx());
/// assert_eq!(status.dstar_space, 9);
/// # Ok::<(), mmdvm_core::MmdvmError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModemStatus {
    /// The mode. A byte that is no mode counts as [`ModemMode::Idle`]; to tell
    /// the two apart, pass the byte of the payload to [`ModemMode::try_from`].
    pub mode: ModemMode,
    /// The state of the transmitter, the receiver and their buffers.
    pub flags: StatusFlags,
    /// Free slots in the transmit buffer for D-STAR.
    pub dstar_space: u8,
    /// Free slots in the transmit buffer for DMR slot 1.
    pub dmr_space1: u8,
    /// Free slots in the transmit buffer for DMR slot 2.
    pub dmr_space2: u8,
    /// Free slots in the transmit buffer for YSF.
    pub ysf_space: u8,
    /// Free slots in the transmit buffer for P25.
    pub p25_space: u8,
    /// Free slots in the transmit buffer for NXDN.
    pub nxdn_space: u8,
    /// Free slots in the transmit buffer for POCSAG.
    pub pocsag_space: u8,
    /// Free slots in the transmit buffer for FM, 0 with version 1.
    pub fm_space: u8,
}

impl ModemStatus {
    /// Read the payload in the layout of version 1.
    ///
    /// Bytes 7 to 9 are not there in every firmware. A missing one counts as 0.
    /// Bytes behind them are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`MmdvmError::InvalidStatusLength`] for fewer than 7 bytes.
    pub fn parse_v1(payload: &[u8]) -> Result<Self, MmdvmError> {
        let &[
            _version,
            mode,
            state,
            dstar_space,
            dmr_space1,
            dmr_space2,
            ysf_space,
            ref rest @ ..,
        ] = payload
        else {
            return Err(MmdvmError::InvalidStatusLength {
                len: payload.len(),
                min: MIN_V1_LEN,
            });
        };
        let optional = |index| rest.get(index).copied().unwrap_or(0);
        Ok(Self {
            mode: ModemMode::from_byte(mode),
            flags: StatusFlags::from_bits_truncate(state),
            dstar_space,
            dmr_space1,
            dmr_space2,
            ysf_space,
            p25_space: optional(0),
            nxdn_space: optional(1),
            pocsag_space: optional(2),
            fm_space: 0,
        })
    }

    /// Read the payload in the layout of version 2.
    ///
    /// Bytes behind the twelfth are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`MmdvmError::InvalidStatusLength`] for fewer than 12 bytes.
    pub const fn parse_v2(payload: &[u8]) -> Result<Self, MmdvmError> {
        let &[
            mode,
            state,
            _reserved,
            dstar_space,
            dmr_space1,
            dmr_space2,
            ysf_space,
            p25_space,
            nxdn_space,
            _reserved_too,
            fm_space,
            pocsag_space,
            ..,
        ] = payload
        else {
            return Err(MmdvmError::InvalidStatusLength {
                len: payload.len(),
                min: MIN_V2_LEN,
            });
        };
        Ok(Self {
            mode: ModemMode::from_byte(mode),
            flags: StatusFlags::from_bits_truncate(state),
            dstar_space,
            dmr_space1,
            dmr_space2,
            ysf_space,
            p25_space,
            nxdn_space,
            pocsag_space,
            fm_space,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flag_has_its_bit() {
        let flags_by_bit: [fn(StatusFlags) -> bool; 7] = [
            StatusFlags::tx,
            StatusFlags::adc_overflow,
            StatusFlags::rx_overflow,
            StatusFlags::tx_overflow,
            StatusFlags::lockout,
            StatusFlags::dac_overflow,
            StatusFlags::cd,
        ];
        for bit in 0..8 {
            let flags = StatusFlags::from_bits_truncate(1 << bit);
            for (index, is_set) in flags_by_bit.iter().enumerate() {
                assert_eq!(is_set(flags), index == bit, "flag {index} with bit {bit}");
            }
        }
        let all = StatusFlags::from_bits_truncate(0xFF);
        assert_eq!(all.bits(), 0x7F, "the highest bit has no meaning");
    }
}
