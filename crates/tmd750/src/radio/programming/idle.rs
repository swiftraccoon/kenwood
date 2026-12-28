//! How long the radio waits in programming mode, and how to stay within that.

use std::pin::pin;
use std::time::Duration;

use super::McpSession;
use crate::error::Error;
use crate::protocol::mcp::regions;
use kenwood_transport::Transport;
use tokio::time::timeout_at;

#[cfg(test)]
mod tests;

/// The longest pause between two requests that the radio accepts in programming
/// mode.
///
/// After it, firmware 1.02 shows "An error occurred during communication" and
/// answers nothing, on either USB port, until it starts again: when it is
/// turned off and on, or by itself after [`SESSION_RESTART_TIME`]. The next
/// request then fails with [`McpError::SessionExpired`]. This was measured with
/// firmware 1.02 and 1.03 running in an emulator. A radio did not answer a
/// request that came 1.2 seconds after the last one.
///
/// [`McpError::SessionExpired`]: crate::error::McpError::SessionExpired
pub const SESSION_IDLE_LIMIT: Duration = Duration::from_secs(1);

/// How long after it gave up a session the radio starts again by itself.
///
/// A program at a radio that nobody can turn off and on waits this long and
/// opens a new connection. What it sends before that changes nothing. This was
/// measured with firmware 1.02 and 1.03 running in an emulator, not with a
/// radio.
pub const SESSION_RESTART_TIME: Duration = Duration::from_mins(15);

/// The pause that [`McpSession::keep_alive_while`] leaves between two requests,
/// and that a session leaves while the radio stores a write.
pub const KEEP_ALIVE_INTERVAL: Duration = Duration::from_millis(300);

/// How much shorter than [`SESSION_IDLE_LIMIT`] a pause can be and still have
/// ended the session. The radio counts from its answer, which gets here later.
const MARGIN: Duration = Duration::from_millis(100);

/// Whether the radio may have given up a session in which nothing was sent for
/// `silence`.
pub(in crate::radio) fn may_have_expired(silence: Duration) -> bool {
    silence + MARGIN >= SESSION_IDLE_LIMIT
}

impl<T: Transport> McpSession<'_, T> {
    /// Run `work` to its end and keep the session alive meanwhile.
    ///
    /// Use it for whatever can take long between two pages, such as saving a
    /// file: the radio gives up a session in which nothing is sent for
    /// [`SESSION_IDLE_LIMIT`]. While `work` runs, this reads a small page again
    /// and again, [`KEEP_ALIVE_INTERVAL`] after the last answer, and drops what
    /// it holds.
    ///
    /// `work` must not block the thread, or nothing can be sent. For files use
    /// `tokio::fs`, or give the work to a thread of its own:
    ///
    /// ```
    /// # async fn save<T: kenwood_transport::Transport>(
    /// #     session: &mut kenwood_tmd750::radio::programming::McpSession<'_, T>,
    /// #     bytes: Vec<u8>,
    /// # ) -> Result<(), Box<dyn std::error::Error>> {
    /// let save = tokio::task::spawn_blocking(move || std::fs::write("pages.bin", bytes));
    /// let (saved, alive) = session.keep_alive_while(save).await;
    /// saved??;
    /// alive?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Returns the output of `work` in any case, and whether the session can
    /// go on: the second value is the session-state error of a session that was
    /// not ready, or the error of the page read that failed.
    pub async fn keep_alive_while<F: Future>(&mut self, work: F) -> (F::Output, Result<(), Error>) {
        let mut work = pin!(work);
        let mut alive = self.radio.require_mcp_ready();
        while alive.is_ok() {
            let due = self.radio.last_mcp_exchange() + KEEP_ALIVE_INTERVAL;
            if let Ok(output) = timeout_at(due, work.as_mut()).await {
                return (output, alive);
            }
            alive = self.read_smallest_page().await;
        }
        (work.await, alive)
    }

    /// Find out whether the radio still listens after a long pause, before
    /// something is written that it would ignore.
    pub(in crate::radio) async fn confirm_alive(&mut self) -> Result<(), Error> {
        if may_have_expired(self.radio.last_mcp_exchange().elapsed()) {
            self.read_smallest_page().await?;
        }
        Ok(())
    }

    async fn read_smallest_page(&mut self) -> Result<(), Error> {
        self.read_page(regions::SMALLEST_PAGE).await.map(drop)
    }
}
