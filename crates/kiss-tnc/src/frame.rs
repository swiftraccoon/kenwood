//! A frame and its bytes.

use alloc::vec::Vec;

use crate::command::{FEND, FESC, KissCommand, KissPort, TFEND, TFESC};
use crate::error::KissError;

/// One message between a computer and a modem.
///
/// On the wire it is a [`FEND`], a byte with the port in the upper and the
/// command in the lower four bits, the data, and another [`FEND`]. Inside the
/// frame [`FEND`] is written as [`FESC`] [`TFEND`], and [`FESC`] as [`FESC`]
/// [`TFESC`].
///
/// ```
/// use kiss_tnc::KissFrame;
///
/// let frame = KissFrame::data(vec![0x41, 0xC0]);
/// let wire = frame.to_bytes();
/// assert_eq!(wire, [0xC0, 0x00, 0x41, 0xDB, 0xDC, 0xC0]);
/// assert_eq!(KissFrame::from_bytes(&wire)?, frame);
/// # Ok::<(), kiss_tnc::KissError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KissFrame {
    /// The port that the frame is for or comes from.
    pub port: KissPort,
    /// What the frame is for.
    pub command: KissCommand,
    /// The packet of a [`KissCommand::Data`] frame, or the value of a setting.
    ///
    /// These bytes are neither read nor checked.
    pub data: Vec<u8>,
}

impl KissFrame {
    /// A frame with a packet for port 0.
    #[must_use]
    pub const fn data(packet: Vec<u8>) -> Self {
        Self {
            port: KissPort::ZERO,
            command: KissCommand::Data,
            data: packet,
        }
    }

    /// The frame that ends KISS mode.
    ///
    /// ```
    /// use kiss_tnc::KissFrame;
    ///
    /// assert_eq!(KissFrame::return_command().to_bytes(), [0xC0, 0xFF, 0xC0]);
    /// ```
    #[must_use]
    pub const fn return_command() -> Self {
        Self {
            port: KissPort::ZERO,
            command: KissCommand::Return,
            data: Vec::new(),
        }
    }

    /// Write the frame as it goes over the wire to the end of `out`.
    ///
    /// The port and the data of a [`KissCommand::Return`] frame are left out.
    pub fn append_to(&self, out: &mut Vec<u8>) {
        if self.command == KissCommand::Return {
            out.extend([FEND, KissCommand::Return.as_byte(), FEND]);
            return;
        }
        // Commands other than Return have the numbers 0 to 6.
        let type_byte = (self.port.get() << 4) | self.command.as_byte();
        // Every byte between the delimiters can take two.
        out.reserve(2 + (1 + self.data.len()) * 2);
        out.push(FEND);
        // Port 12 with a data command gives 0xC0, so this byte needs its escape
        // sequence too.
        push_stuffed(out, type_byte);
        for &b in &self.data {
            push_stuffed(out, b);
        }
        out.push(FEND);
    }

    /// The frame as it goes over the wire.
    ///
    /// The port and the data of a [`KissCommand::Return`] frame are left out.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.append_to(&mut out);
        out
    }

    /// The frame in `wire`, which holds exactly one. More than one [`FEND`] may
    /// stand in front of it.
    ///
    /// Use a [`KissDecoder`](crate::KissDecoder) for bytes from a port.
    ///
    /// # Errors
    ///
    /// Returns the [`KissError`] that says what is wrong: a delimiter that is
    /// missing or stands inside the frame, no byte for port and command, an
    /// unknown command, or a wrong escape sequence.
    pub fn from_bytes(wire: &[u8]) -> Result<Self, KissError> {
        let [first, inner @ .., last] = wire else {
            return Err(KissError::FrameTooShort);
        };
        if *first != FEND {
            return Err(KissError::MissingStartDelimiter);
        }
        if *last != FEND {
            return Err(KissError::MissingEndDelimiter);
        }
        let mut bytes = inner.iter().copied().skip_while(|byte| *byte == FEND);
        let mut body = Vec::with_capacity(inner.len());
        while let Some(byte) = bytes.next() {
            body.push(match byte {
                FESC => match bytes.next() {
                    Some(TFEND) => FEND,
                    Some(TFESC) => FESC,
                    Some(_) => return Err(KissError::InvalidEscapeSequence),
                    None => return Err(KissError::TruncatedEscapeSequence),
                },
                FEND => return Err(KissError::UnexpectedFrameDelimiter),
                _ => byte,
            });
        }
        let Some(&type_byte) = body.first() else {
            return Err(KissError::EmptyFrame);
        };
        let (port, command) = if type_byte == KissCommand::Return.as_byte() {
            (KissPort::ZERO, KissCommand::Return)
        } else {
            let command = KissCommand::try_from(type_byte & 0x0F)?;
            (KissPort::of_type_byte(type_byte), command)
        };
        let _type_byte = body.remove(0);
        Ok(Self {
            port,
            command,
            data: body,
        })
    }
}

/// Write a byte between the delimiters, with an escape sequence where it needs
/// one.
fn push_stuffed(out: &mut Vec<u8>, byte: u8) {
    match byte {
        FEND => {
            out.push(FESC);
            out.push(TFEND);
        }
        FESC => {
            out.push(FESC);
            out.push(TFESC);
        }
        _ => out.push(byte),
    }
}
