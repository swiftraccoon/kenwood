//! The echo: a call that is recorded, and sent back after its end.

use std::vec;

use dstar_gateway_core::{DstarHeader, VoiceFrame};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

use super::MAX_ECHO_RECORDING_FRAMES;

/// How many voice frames of an echo the modem task can hold.
///
/// It sends at most one every 10 ms. So for 640 ms, the voice goes on without
/// the program.
const QUEUE_FRAMES: usize = 64;

/// A call that is being recorded.
#[derive(Debug)]
pub(super) struct Recording {
    /// The header of the call.
    pub(super) header: DstarHeader,
    /// The voice that has come so far.
    pub(super) voice: Vec<VoiceFrame>,
}

impl Recording {
    /// Begin the recording of a call.
    pub(super) const fn new(header: DstarHeader) -> Self {
        Self {
            header,
            voice: Vec::new(),
        }
    }

    /// Add a frame. Returns `false` if the recording is full.
    pub(super) fn push(&mut self, frame: VoiceFrame) -> bool {
        let has_space = self.voice.len() < MAX_ECHO_RECORDING_FRAMES;
        if has_space {
            self.voice.push(frame);
        }
        has_space
    }
}

/// The voice of an echo that is being sent.
///
/// The modem task takes the frames out of a queue, and ends the echo when it
/// finds none. When this value is dropped, the frames in the queue are still
/// sent, and then the end.
#[derive(Debug)]
pub(super) struct Playback {
    queue: mpsc::Sender<[u8; 12]>,
    /// The frames that are not in the queue yet.
    rest: vec::IntoIter<VoiceFrame>,
}

impl Playback {
    /// Take the voice, and return the end of the queue for the modem task.
    pub(super) fn new(voice: Vec<VoiceFrame>) -> (Self, mpsc::Receiver<[u8; 12]>) {
        let (queue, receiver) = mpsc::channel(QUEUE_FRAMES);
        let rest = voice.into_iter();
        (Self { queue, rest }, receiver)
    }

    /// Hand over as many frames as the queue takes.
    ///
    /// Returns `false` when that was the last one, or when the modem task has
    /// ended the echo.
    pub(super) fn feed(&mut self) -> bool {
        while let Some(frame) = self.rest.as_slice().first() {
            match self.queue.try_send(frame.to_bytes()) {
                Ok(()) => {
                    let _sent = self.rest.next();
                }
                Err(TrySendError::Full(_)) => return true,
                Err(TrySendError::Closed(_)) => {
                    tracing::debug!(
                        target: "mmdvm::dstar",
                        frames = self.rest.len(),
                        "D-STAR echo cut short"
                    );
                    return false;
                }
            }
        }
        false
    }

    /// Wait until the queue takes a frame, or the modem task has ended the echo.
    ///
    /// Nothing is lost when the future is dropped.
    pub(super) async fn wait_for_space(&self) {
        drop(self.queue.reserve().await);
    }
}
