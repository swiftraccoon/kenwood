//! What an [`AsyncSession`](super::AsyncSession) asks its task to do.

use dstar_gateway_core::header::DstarHeader;
use dstar_gateway_core::types::{FrameSequence, StreamId};
use dstar_gateway_core::voice::VoiceFrame;
use tokio::sync::oneshot;

use super::ShellError;

/// Where the task answers a command.
pub(crate) type Reply = oneshot::Sender<Result<(), ShellError>>;

/// An operation of the handle. Each is answered through its `reply`.
#[derive(Debug)]
pub(crate) enum Command {
    /// Start a voice stream.
    SendHeader {
        header: Box<DstarHeader>,
        stream_id: StreamId,
        reply: Reply,
    },

    /// Send a frame of the stream.
    SendVoice {
        stream_id: StreamId,
        seq: FrameSequence,
        frame: Box<VoiceFrame>,
        reply: Reply,
    },

    /// End the stream.
    SendEot {
        stream_id: StreamId,
        seq: FrameSequence,
        reply: Reply,
    },

    /// Ask the reflector to end the link. The answer says that the request went
    /// out; `Event::Disconnected` follows when the link is over.
    Disconnect { reply: Reply },
}
