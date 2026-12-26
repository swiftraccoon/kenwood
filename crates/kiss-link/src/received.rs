//! What comes from the modem.

use ax25_codec::{Ax25Error, Ax25Packet};
use kiss_tnc::{KissCommand, KissError, KissFrame, KissPort};
use thiserror::Error;

/// One frame from the modem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    /// A packet that the modem has received.
    Packet(Ax25Packet),
    /// Something else. It is no reason to stop: the frames after it come as
    /// before.
    NoPacket(NoPacket),
}

impl Received {
    pub(crate) fn from_frame(frame: KissFrame) -> Self {
        if frame.command != KissCommand::Data || frame.port != KissPort::ZERO {
            return Self::NoPacket(NoPacket::Frame(frame));
        }
        match Ax25Packet::from_bytes(&frame.data) {
            Ok(packet) => Self::Packet(packet),
            Err(error) => Self::NoPacket(NoPacket::Unreadable {
                data: frame.data,
                error,
            }),
        }
    }
}

/// A frame from the modem that is no packet. As text, it says what is wrong.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NoPacket {
    /// A frame for data whose bytes are no AX.25 packet.
    #[error("the modem sent data that is no packet: {error}")]
    Unreadable {
        /// The bytes.
        data: Vec<u8>,
        /// What is wrong with them.
        #[source]
        error: Ax25Error,
    },
    /// A frame that was damaged on its way from the modem. Its bytes are lost.
    #[error("a frame from the modem was damaged: {0}")]
    Damaged(#[source] KissError),
    /// A frame that is not for data, or one for data from another port than 0.
    #[error("the modem sent a frame that is not for data of port 0: {0:?}")]
    Frame(KissFrame),
}
