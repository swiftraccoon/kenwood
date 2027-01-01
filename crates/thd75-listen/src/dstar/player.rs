//! The way of the sound from a live source to the player.

use std::io::{self, Write};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

use super::{Audio, Failure};

#[cfg(test)]
mod tests;

/// Frames that can wait for the player: half a second of sound.
const QUEUE: usize = 25;

/// How long the player may take for the last frames.
pub(super) const LAST_FRAMES: Duration = Duration::from_secs(2);

const STALLED: &str = "Audio output stalled. Check the player.";

/// Writes frames to a player that reads them from a pipe.
///
/// A thread does that, because a write waits for as long as the player takes no
/// sound, which can be forever. So nobody joins the thread: it ends with the
/// process.
pub(super) struct Player {
    frames: SyncSender<Audio>,
    /// Gets the result of the thread, before that lets go of the frames.
    ended: Receiver<io::Result<()>>,
    /// Whether `play` has returned an error.
    reported: bool,
}

impl Player {
    /// Start the thread.
    ///
    /// # Errors
    ///
    /// Returns the error of the system if it starts no thread.
    pub(super) fn start(mut output: impl Write + Send + 'static) -> io::Result<Self> {
        let (frames, waiting) = sync_channel::<Audio>(QUEUE);
        let (end, ended) = sync_channel(1);
        let _thread = std::thread::Builder::new()
            .name("dstar-audio".into())
            .spawn(move || {
                let written = waiting.iter().try_for_each(|audio| {
                    output.write_all(&audio)?;
                    output.flush()
                });
                // Nobody reads this if the program has given up the player.
                let _sent = end.send(written);
            })?;
        Ok(Self {
            frames,
            ended,
            reported: false,
        })
    }

    /// Put a frame into the queue. This never waits.
    ///
    /// # Errors
    ///
    /// Returns an error if the queue is full, or if the player has ended.
    pub(super) fn play(&mut self, frame: &Audio) -> Result<(), Failure> {
        if self.frames.try_send(*frame).is_ok() {
            return Ok(());
        }
        self.reported = true;
        Err(match self.ended.try_recv() {
            Ok(Err(error)) => failed(&error),
            _ => STALLED.into(),
        })
    }

    /// Wait until the player has taken all frames, but no longer than `limit`.
    ///
    /// # Errors
    ///
    /// Returns an error if the player takes no more sound or has ended. One that
    /// [`play`](Self::play) has returned does not come again.
    pub(super) fn finish(self, limit: Duration) -> Result<(), Failure> {
        if self.reported {
            return Ok(());
        }
        drop(self.frames);
        let written = self.ended.recv_timeout(limit).map_err(|_| STALLED)?;
        written.map_err(|error| failed(&error))
    }
}

/// Message for a write that failed.
fn failed(error: &io::Error) -> Failure {
    format!("Audio output failed: {error}. Check the player.").into()
}
