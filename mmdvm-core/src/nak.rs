// Portions of this file are derived from MMDVMHost by Jonathan Naylor
// G4KLX, Copyright (C) 2015-2026, licensed under GPL-2.0-or-later.
// See LICENSE for full attribution.

//! Why a modem refuses a command: the codes of `processMessage` in
//! `MMDVM/SerialPort.cpp`, and of `writeHeader` and `writeData` in
//! `MMDVM/DStarTX.cpp`.

use std::fmt;

/// Why a modem refused a command: the second byte in the payload of
/// [`Command::NAK`](crate::Command::NAK), after the command.
///
/// What a code means depends on the firmware and on the command. These are the
/// meanings in the firmware of the MMDVM project.
///
/// ```
/// use mmdvm_core::NakReason;
///
/// let payload = [0x11, 5]; // refuses `Command::DSTAR_DATA`
/// let reason = NakReason::from(payload[1]);
/// assert_eq!(reason, NakReason::QueueOrStateRejected);
/// assert_eq!(NakReason::from(9), NakReason::Unknown { code: 9 });
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NakReason {
    /// 1: the modem does not know the command.
    InvalidCommand,
    /// 2: the mode is switched off, or the modem refuses the command in its
    /// present state.
    CommandUnavailable,
    /// 4: the payload is wrong.
    DataIncorrect,
    /// 5: the transmit buffer is full, or the modem refuses the command in its
    /// present state.
    ///
    /// Only the first of the two passes by itself, so this code alone does not
    /// tell whether to send the command again.
    QueueOrStateRejected,
    /// Any other code.
    Unknown {
        /// The code.
        code: u8,
    },
}

impl NakReason {
    /// Return the code.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::InvalidCommand => 1,
            Self::CommandUnavailable => 2,
            Self::DataIncorrect => 4,
            Self::QueueOrStateRejected => 5,
            Self::Unknown { code } => code,
        }
    }
}

impl From<u8> for NakReason {
    fn from(code: u8) -> Self {
        match code {
            1 => Self::InvalidCommand,
            2 => Self::CommandUnavailable,
            4 => Self::DataIncorrect,
            5 => Self::QueueOrStateRejected,
            _ => Self::Unknown { code },
        }
    }
}

impl From<NakReason> for u8 {
    fn from(reason: NakReason) -> Self {
        reason.as_byte()
    }
}

impl fmt::Display for NakReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCommand => formatter.write_str("invalid command"),
            Self::CommandUnavailable => {
                formatter.write_str("command unavailable in the active mode")
            }
            Self::DataIncorrect => formatter.write_str("incorrect command data"),
            Self::QueueOrStateRejected => {
                formatter.write_str("TX queue or modem state refused the command")
            }
            Self::Unknown { code } => write!(formatter, "unknown reason 0x{code:02X}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_codes_have_a_name() {
        assert_eq!(NakReason::from(1), NakReason::InvalidCommand, "code 1");
        assert_eq!(NakReason::from(2), NakReason::CommandUnavailable, "code 2");
        assert_eq!(NakReason::from(4), NakReason::DataIncorrect, "code 4");
        assert_eq!(
            NakReason::from(5),
            NakReason::QueueOrStateRejected,
            "code 5"
        );
        for code in (0..=u8::MAX).filter(|code| ![1, 2, 4, 5].contains(code)) {
            assert_eq!(
                NakReason::from(code),
                NakReason::Unknown { code },
                "code {code}"
            );
        }
    }

    #[test]
    fn a_reason_gives_back_its_code() {
        for code in 0..=u8::MAX {
            assert_eq!(u8::from(NakReason::from(code)), code, "code {code}");
        }
    }
}
