//! The bytes around a frame, the commands and the ports.

use crate::error::KissError;

/// Stands at the start and at the end of a frame.
pub const FEND: u8 = 0xC0;

/// Begins an escape sequence inside a frame.
pub const FESC: u8 = 0xDB;

/// Means [`FEND`] when it follows a [`FESC`].
pub const TFEND: u8 = 0xDC;

/// Means [`FESC`] when it follows a [`FESC`].
pub const TFESC: u8 = 0xDD;

/// What a frame is for.
///
/// Every command but [`Data`](Self::Data) and [`Return`](Self::Return) sets the
/// modem with the first byte of the frame's data.
///
/// ```
/// use kiss_tnc::{KissCommand, KissFrame, KissPort};
///
/// let key_up = KissFrame {
///     port: KissPort::ZERO,
///     command: KissCommand::TxDelay,
///     data: vec![30], // 300 ms
/// };
/// assert_eq!(key_up.to_bytes(), [0xC0, 0x01, 30, 0xC0]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum KissCommand {
    /// A packet to send, or one that was received: an AX.25 frame without its
    /// checksum.
    Data = 0x00,
    /// The time between keying the transmitter and the first data, in units of
    /// 10 ms.
    TxDelay = 0x01,
    /// The chance to send in a slot with a clear channel. The byte `n` stands for
    /// `(n + 1) / 256`.
    Persistence = 0x02,
    /// The length of a slot, in units of 10 ms.
    SlotTime = 0x03,
    /// The time that the transmitter stays keyed after the data, in units of
    /// 10 ms. The specification calls this command obsolete.
    TxTail = 0x04,
    /// Whether to send without waiting for a clear channel: 0 is no (half
    /// duplex), any other value is yes (full duplex).
    FullDuplex = 0x05,
    /// A setting with a meaning of the modem's own.
    SetHardware = 0x06,
    /// Leave KISS mode. This command has neither port nor data.
    Return = 0xFF,
}

impl KissCommand {
    /// The command's number: the lower four bits of a frame's first byte, or the
    /// whole byte for [`Return`](Self::Return).
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        self as u8
    }
}

impl From<KissCommand> for u8 {
    fn from(command: KissCommand) -> Self {
        command.as_byte()
    }
}

impl TryFrom<u8> for KissCommand {
    type Error = KissError;

    /// The command with the number `byte`.
    ///
    /// # Errors
    ///
    /// Returns [`KissError::UnknownCommand`] for a byte that is neither 0 to 6
    /// nor `0xFF`.
    fn try_from(byte: u8) -> Result<Self, Self::Error> {
        match byte {
            0x00 => Ok(Self::Data),
            0x01 => Ok(Self::TxDelay),
            0x02 => Ok(Self::Persistence),
            0x03 => Ok(Self::SlotTime),
            0x04 => Ok(Self::TxTail),
            0x05 => Ok(Self::FullDuplex),
            0x06 => Ok(Self::SetHardware),
            0xFF => Ok(Self::Return),
            _ => Err(KissError::UnknownCommand(byte)),
        }
    }
}

/// One of the 16 ports of a modem. A modem with a single port has port 0, the
/// default.
///
/// ```
/// use kiss_tnc::KissPort;
///
/// assert_eq!(KissPort::new(3)?.get(), 3);
/// assert!(KissPort::new(16).is_err());
/// # Ok::<(), kiss_tnc::KissError>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KissPort(u8);

impl KissPort {
    /// Port 0.
    pub const ZERO: Self = Self(0);

    /// Port 15, the last one.
    pub const MAX: Self = Self(15);

    /// The port with this number.
    ///
    /// # Errors
    ///
    /// Returns [`KissError::InvalidPort`] for a number above 15.
    pub const fn new(number: u8) -> Result<Self, KissError> {
        if number <= Self::MAX.0 {
            Ok(Self(number))
        } else {
            Err(KissError::InvalidPort(number))
        }
    }

    /// The port in the first byte of a frame, its upper four bits.
    pub(crate) const fn of_type_byte(byte: u8) -> Self {
        Self(byte >> 4)
    }

    /// The port's number, 0 to 15.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl From<KissPort> for u8 {
    fn from(port: KissPort) -> Self {
        port.get()
    }
}

impl TryFrom<u8> for KissPort {
    type Error = KissError;

    fn try_from(number: u8) -> Result<Self, Self::Error> {
        Self::new(number)
    }
}
