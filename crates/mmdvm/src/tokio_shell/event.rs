//! What a modem task reports.

use mmdvm_core::{Command, ModemStatus, NakReason, VersionResponse};

/// What [`AsyncModem::next_event`](super::AsyncModem::next_event) returns.
///
/// When the task ends by itself, its last event says why:
/// [`Self::TransportClosed`] or [`Self::Fatal`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// The modem reported its version.
    Version(VersionResponse),
    /// The modem reported its status.
    ///
    /// Before the first valid version, a status is a [`Self::ProtocolViolation`],
    /// because its layout depends on the version.
    Status(ModemStatus),
    /// The modem carried out a command.
    Ack {
        /// The command.
        command: Command,
    },
    /// The modem refused a command.
    Nak {
        /// The command.
        command: Command,
        /// The reason that the modem gives.
        reason: NakReason,
    },
    /// A D-STAR header was received.
    DstarHeaderRx {
        /// The header with its checksum, which is not checked.
        bytes: [u8; 41],
    },
    /// A D-STAR voice frame was received, 20 ms of voice.
    DstarDataRx {
        /// 9 bytes of AMBE and 3 bytes of slow data.
        bytes: [u8; 12],
    },
    /// The D-STAR signal was lost during a transmission.
    DstarLost,
    /// The D-STAR transmission has ended.
    DstarEot,
    /// The modem sent a debug message.
    Debug {
        /// `DEBUG1` for a text, `DEBUG2` to `DEBUG5` for a text with one to four
        /// numbers behind it, or `DEBUG_DUMP` for bytes.
        command: Command,
        /// The message as it arrived.
        payload: Vec<u8>,
    },
    /// Bytes from the serial port of the modem.
    SerialData(Vec<u8>),
    /// Transparent data.
    TransparentData(Vec<u8>),
    /// Any other frame, for example one of DMR or FM.
    UnhandledResponse {
        /// The command of the frame.
        command: Command,
        /// The payload as it arrived.
        payload: Vec<u8>,
    },
    /// The other end closed the stream, and the task has ended.
    TransportClosed,
    /// The stream failed. The task has ended, and the stream is lost.
    Fatal {
        /// The text of the error.
        message: String,
    },
    /// The task has ended while frames were in its queue. They were not sent.
    ///
    /// Only the reason for the end can follow. A frame whose write failed is not
    /// counted; a part of it may have arrived.
    TxDropped {
        /// The number of frames.
        frames: usize,
    },
    /// More than 256 events were not read, and the oldest are lost.
    ///
    /// The next event is the oldest one that is left.
    EventsDropped {
        /// The number of lost events.
        count: u64,
    },
    /// A frame does not fit its command, for example a header with 40 bytes. It was
    /// dropped, and the task goes on.
    ProtocolViolation {
        /// The command of the frame.
        command: Command,
        /// What is wrong.
        detail: String,
    },
}
