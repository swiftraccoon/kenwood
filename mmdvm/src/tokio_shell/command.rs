//! What the handle asks the modem task to do.

use mmdvm_core::{MmdvmFrame, ModemMode};
#[cfg(feature = "dstar")]
use tokio::sync::mpsc;
use tokio::sync::oneshot;

use crate::error::ShellError;

use super::DstarConfiguration;

/// Where the modem task answers a request.
pub(crate) type Reply = oneshot::Sender<Result<(), ShellError>>;

/// What an [`AsyncModem`](super::AsyncModem) asks its modem task to do.
#[derive(Debug)]
pub(crate) enum Request {
    /// Write a configuration as soon as the version of the modem fits.
    ConfigureDstar {
        /// The configuration.
        configuration: DstarConfiguration,
        /// The task writes nothing after it.
        deadline: tokio::time::Instant,
        /// Gets the answer of the modem, or why nothing was written.
        reply: Reply,
    },
    /// Ask for the version.
    GetVersion {
        /// Gets `Ok` when the question is written.
        reply: Reply,
    },
    /// Ask for the status.
    GetStatus {
        /// Gets `Ok` when the question is written.
        reply: Reply,
    },
    /// Switch to another mode.
    SetMode {
        /// The mode.
        mode: ModemMode,
        /// The task writes nothing after it.
        deadline: tokio::time::Instant,
        /// Gets the answer of the modem, or why nothing was written.
        reply: Reply,
    },
    /// Queue a D-STAR header.
    SendDStarHeader {
        /// The header with its checksum.
        bytes: [u8; 41],
        /// Gets `Ok` when the frame is queued.
        reply: Reply,
    },
    /// Queue a D-STAR voice frame.
    SendDStarData {
        /// 9 bytes of AMBE and 3 bytes of slow data.
        bytes: [u8; 12],
        /// Gets `Ok` when the frame is queued.
        reply: Reply,
    },
    /// Queue the end of a D-STAR transmission.
    SendDStarEot {
        /// Gets `Ok` when the frame is queued.
        reply: Reply,
    },
    /// Send an echo, unless the radio transmits.
    #[cfg(feature = "dstar")]
    PlayEcho {
        /// The header with its checksum.
        header: [u8; 41],
        /// Its voice. The echo ends when the task finds none.
        voice: mpsc::Receiver<[u8; 12]>,
    },
    /// Write a frame that does not go through the queue.
    SendRaw {
        /// The frame.
        frame: MmdvmFrame,
        /// Gets `Ok` when the frame is written.
        reply: Reply,
    },
    /// Cut an echo short, send the queued frames and end the task.
    Shutdown {
        /// Gets an answer when the task has read the request.
        reply: oneshot::Sender<()>,
    },
}
