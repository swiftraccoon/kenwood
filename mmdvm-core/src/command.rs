// Portions of this file are derived from MMDVMHost by Jonathan Naylor
// G4KLX, Copyright (C) 2015-2026, licensed under GPL-2.0-or-later.
// See LICENSE for full attribution.

//! Numbers of the protocol: commands, modes and capability bits.
//!
//! They follow `MMDVMHost/Modem.cpp:42-126`, and the modes `MMDVM/Globals.h`.

use checked_newtype::{forward_formats, full_range_integer_traits};

/// The byte of a frame that says what the frame is: a command to the modem, or
/// a reply or data from it.
///
/// Every byte is accepted. One that has no name here keeps its value.
///
/// ```
/// use mmdvm_core::Command;
///
/// assert_eq!(Command::from(0x01), Command::GET_STATUS);
/// assert_eq!(Command::from(0xFE).get(), 0xFE);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Command(u8);

impl Command {
    /// Ask for the version, which [`VersionResponse`](crate::VersionResponse)
    /// reads.
    pub const GET_VERSION: Self = Self(0x00);
    /// Ask for the status, which [`ModemStatus`](crate::ModemStatus) reads.
    pub const GET_STATUS: Self = Self(0x01);
    /// Set the configuration.
    pub const SET_CONFIG: Self = Self(0x02);
    /// Set the mode, a [`ModemMode`](crate::ModemMode).
    pub const SET_MODE: Self = Self(0x03);
    /// Set the frequencies for reception and transmission.
    pub const SET_FREQ: Self = Self(0x04);
    /// Transmit an identification in Morse code.
    pub const SEND_CWID: Self = Self(0x0A);
    /// D-STAR radio header.
    pub const DSTAR_HEADER: Self = Self(0x10);
    /// D-STAR voice and slow data.
    pub const DSTAR_DATA: Self = Self(0x11);
    /// The D-STAR signal was lost.
    pub const DSTAR_LOST: Self = Self(0x12);
    /// D-STAR end of transmission.
    pub const DSTAR_EOT: Self = Self(0x13);
    /// DMR data in slot 1.
    pub const DMR_DATA1: Self = Self(0x18);
    /// The DMR signal in slot 1 was lost.
    pub const DMR_LOST1: Self = Self(0x19);
    /// DMR data in slot 2.
    pub const DMR_DATA2: Self = Self(0x1A);
    /// The DMR signal in slot 2 was lost.
    pub const DMR_LOST2: Self = Self(0x1B);
    /// DMR short link control.
    pub const DMR_SHORTLC: Self = Self(0x1C);
    /// DMR start of transmission.
    pub const DMR_START: Self = Self(0x1D);
    /// Abort of a DMR transmission.
    pub const DMR_ABORT: Self = Self(0x1E);
    /// Yaesu System Fusion data.
    pub const YSF_DATA: Self = Self(0x20);
    /// The Yaesu System Fusion signal was lost.
    pub const YSF_LOST: Self = Self(0x21);
    /// P25 header.
    pub const P25_HDR: Self = Self(0x30);
    /// P25 logical data unit.
    pub const P25_LDU: Self = Self(0x31);
    /// The P25 signal was lost.
    pub const P25_LOST: Self = Self(0x32);
    /// NXDN data.
    pub const NXDN_DATA: Self = Self(0x40);
    /// The NXDN signal was lost.
    pub const NXDN_LOST: Self = Self(0x41);
    /// POCSAG paging data.
    pub const POCSAG_DATA: Self = Self(0x50);
    /// FM parameter set 1.
    pub const FM_PARAMS1: Self = Self(0x60);
    /// FM parameter set 2.
    pub const FM_PARAMS2: Self = Self(0x61);
    /// FM parameter set 3.
    pub const FM_PARAMS3: Self = Self(0x62);
    /// FM parameter set 4.
    pub const FM_PARAMS4: Self = Self(0x63);
    /// FM audio data.
    pub const FM_DATA: Self = Self(0x65);
    /// FM status.
    pub const FM_STATUS: Self = Self(0x66);
    /// FM end of transmission.
    pub const FM_EOT: Self = Self(0x67);
    /// FM received signal strength.
    pub const FM_RSSI: Self = Self(0x68);
    /// The modem accepted a command. The payload is that command.
    pub const ACK: Self = Self(0x70);
    /// The modem refused a command. The payload is that command and a
    /// [`NakReason`](crate::NakReason).
    pub const NAK: Self = Self(0x7F);
    /// Data for or from the serial port of the modem.
    pub const SERIAL_DATA: Self = Self(0x80);
    /// Transparent data.
    pub const TRANSPARENT: Self = Self(0x90);
    /// Contact information.
    pub const QSO_INFO: Self = Self(0x91);
    /// Debug text without a number.
    pub const DEBUG1: Self = Self(0xF1);
    /// Debug text with one number after it.
    pub const DEBUG2: Self = Self(0xF2);
    /// Debug text with two numbers after it.
    pub const DEBUG3: Self = Self(0xF3);
    /// Debug text with three numbers after it.
    pub const DEBUG4: Self = Self(0xF4);
    /// Debug text with four numbers after it.
    pub const DEBUG5: Self = Self(0xF5);
    /// Debug memory dump.
    pub const DEBUG_DUMP: Self = Self(0xFA);

    /// Return the byte.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

full_range_integer_traits!(Command, u8, get);
forward_formats!(Command, get: Display);

/// The first byte of every frame.
pub const MMDVM_FRAME_START: u8 = 0xE0;

/// Bit for D-STAR in the first byte of [`Capabilities`](crate::Capabilities).
pub const CAP1_DSTAR: u8 = 0x01;
/// Bit for DMR in the first byte of [`Capabilities`](crate::Capabilities).
pub const CAP1_DMR: u8 = 0x02;
/// Bit for Yaesu System Fusion in the first byte of
/// [`Capabilities`](crate::Capabilities).
pub const CAP1_YSF: u8 = 0x04;
/// Bit for P25 in the first byte of [`Capabilities`](crate::Capabilities).
pub const CAP1_P25: u8 = 0x08;
/// Bit for NXDN in the first byte of [`Capabilities`](crate::Capabilities).
pub const CAP1_NXDN: u8 = 0x10;
/// Bit for FM in the first byte of [`Capabilities`](crate::Capabilities).
pub const CAP1_FM: u8 = 0x40;
/// Bit for POCSAG in the second byte of [`Capabilities`](crate::Capabilities).
pub const CAP2_POCSAG: u8 = 0x01;

/// Byte of [`ModemMode::Idle`](crate::ModemMode::Idle).
pub const MODE_IDLE: u8 = 0;
/// Byte of [`ModemMode::Dstar`](crate::ModemMode::Dstar).
pub const MODE_DSTAR: u8 = 1;
/// Byte of [`ModemMode::Dmr`](crate::ModemMode::Dmr).
pub const MODE_DMR: u8 = 2;
/// Byte of [`ModemMode::Ysf`](crate::ModemMode::Ysf).
pub const MODE_YSF: u8 = 3;
/// Byte of [`ModemMode::P25`](crate::ModemMode::P25).
pub const MODE_P25: u8 = 4;
/// Byte of [`ModemMode::Nxdn`](crate::ModemMode::Nxdn).
pub const MODE_NXDN: u8 = 5;
/// Byte of [`ModemMode::Pocsag`](crate::ModemMode::Pocsag).
pub const MODE_POCSAG: u8 = 6;
/// Byte of [`ModemMode::Fm`](crate::ModemMode::Fm).
pub const MODE_FM: u8 = 10;

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn unknown_identifiers_and_numeric_formats_preserve_the_wire_byte() -> TestResult {
        for byte in 0..=u8::MAX {
            let command = Command::from(byte);
            assert_eq!(u8::from(command), byte);
            assert_eq!(command.to_string().parse::<u8>()?, byte);
            assert_eq!(u8::from_str_radix(&format!("{command:x}"), 16)?, byte);
            assert_eq!(u8::from_str_radix(&format!("{command:X}"), 16)?, byte);
            assert_eq!(u8::from_str_radix(&format!("{command:o}"), 8)?, byte);
            assert_eq!(u8::from_str_radix(&format!("{command:b}"), 2)?, byte);
        }
        assert_eq!(format!("{:#04X}", Command::NAK), "0x7F");
        Ok(())
    }
}
