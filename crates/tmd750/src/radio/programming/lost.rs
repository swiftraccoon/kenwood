//! The end of a session whose own connection has failed.

use std::collections::VecDeque;
use std::slice;

use kenwood_transport::Transport;
use tokio::time::{Instant, timeout};

use super::{LONE_ACK_ANSWER_TIME, SESSION_IDLE_LIMIT};
use crate::error::{AckStage, Error, TimeoutOperation};
use crate::protocol::mcp::{ACK, EXIT};
use crate::radio::{ProtocolState, Radio};

#[cfg(test)]
mod tests;

/// The [`EXIT`] as a line. A radio that takes commands answers `?` to it, and
/// has no beginning of a command left that would spoil the next one.
const EXIT_LINE: &[u8] = &[EXIT, b'\r'];

impl<T: Transport> Radio<T> {
    /// Whether this connection has failed in programming mode, for example because
    /// its cable was pulled. The radio waits for the next request then, and
    /// [`Self::end_lost_session`] ends that at another port.
    ///
    /// It is also `true` when the connection failed after
    /// [`McpSession::exit`](super::McpSession::exit) had sent the end, and before
    /// the radio confirmed that. Nothing shows then whether the radio has got it.
    ///
    /// It is `false` when the connection failed before the radio had confirmed
    /// programming mode: the radio can take commands then.
    #[must_use]
    pub const fn has_lost_a_session(&self) -> bool {
        self.has_failed && self.mcp_entry_reply.is_some()
    }

    /// End the programming mode of another connection that
    /// [has failed](Self::has_lost_a_session).
    ///
    /// The radio takes the end of a session at each of its ports, also at one that
    /// takes no commands. This is a connection to another port than that of the
    /// session, such as one of [`other_ports`](crate::transport::other_ports) that
    /// has been open since before the session.
    ///
    /// Call this at once: the radio waits for the next request for
    /// [`SESSION_IDLE_LIMIT`], and then answers nothing until it is turned off and
    /// on. Within that time, this sends the end again until the radio confirms it.
    /// Only a port that takes no bytes can hold this up [for
    /// longer](Self#time-limits). Over Bluetooth, the computer can notice the
    /// failure too late: when a radio starts again, macOS takes the old connection
    /// for one that still stands for about five seconds.
    ///
    /// ```no_run
    /// use kenwood_tmd750::types::Page;
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn read<T: Transport>(
    ///     radio: &mut Radio<T>,
    ///     at_other_port: &mut Radio<T>,
    ///     page: Page,
    /// ) -> Result<Vec<u8>, Error> {
    ///     let mut session = radio.enter_mcp().await?;
    ///     let read = session.read_page(page).await;
    ///     let mut ended = session.exit().await;
    ///     if radio.has_lost_a_session() {
    ///         let elsewhere = at_other_port.end_lost_session().await;
    ///         ended = ended.or(elsewhere);
    ///     }
    ///     ended?;
    ///     read
    /// }
    /// ```
    ///
    /// The radio drops a request of which only a part has come, and stores a write
    /// that has come whole. Then it starts again, and this connection has ended,
    /// too.
    ///
    /// Call this only for a session that has begun. A radio that takes commands
    /// answers `?` and goes on. But in [D-STAR data mode](crate#limits) it
    /// transmits the line, as it does with every command at that port.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Timeout`] when the radio does not confirm the end:
    ///
    /// - It takes commands, which [`Self::identify`] shows.
    /// - It has got the end over the connection of the session, and starts again.
    /// - It has given up the session, and has to be turned off and on.
    ///
    /// Returns [`Error::Transport`] when this connection fails, too.
    ///
    /// Nothing is sent when this connection has a session of its own
    /// ([`McpError::SessionActive`], or [`McpError::RecoveryRequired`] if its last
    /// exchange was not completed) or has had one
    /// ([`McpError::ConnectionRetired`]).
    ///
    /// [`McpError::ConnectionRetired`]: crate::error::McpError::ConnectionRetired
    /// [`McpError::RecoveryRequired`]: crate::error::McpError::RecoveryRequired
    /// [`McpError::SessionActive`]: crate::error::McpError::SessionActive
    pub async fn end_lost_session(&mut self) -> Result<(), Error> {
        end_lost_session_at(slice::from_mut(self)).await
    }

    /// Get ready to end the session of another connection. Nothing that has come
    /// before is taken for the answer.
    async fn ready_to_end_another(&mut self) -> Result<(), Error> {
        self.require_normal_operation()?;
        self.protocol_state = ProtocolState::CatUncertain;
        self.take_arrived().await;
        self.receive_buffer.clear();
        Ok(())
    }

    /// Send the end once, and return whether the radio confirms it within
    /// [`LONE_ACK_ANSWER_TIME`].
    async fn ends_another(&mut self) -> Result<bool, Error> {
        let confirmed = timeout(LONE_ACK_ANSWER_TIME, async {
            self.write_all(EXIT_LINE).await?;
            while !self.receive_buffer.contains(&ACK) {
                self.receive_more().await?;
            }
            Ok::<_, Error>(())
        });
        let Ok(confirmed) = confirmed.await else {
            return Ok(false);
        };
        confirmed?;
        self.receive_buffer.clear();
        self.mark_retired();
        Ok(true)
    }
}

/// [`Radio::end_lost_session`] at one of these ports of the radio. This tries
/// them in turn, because the radio does not wait until one of them is given up.
pub(crate) async fn end_lost_session_at<T: Transport>(ports: &mut [Radio<T>]) -> Result<(), Error> {
    let begun = Instant::now();
    let mut failure = None;
    let mut usable = VecDeque::new();
    for port in ports {
        match port.ready_to_end_another().await {
            Ok(()) => usable.push_back(port),
            Err(error) => failure = Some(error),
        }
    }
    while let Some(port) = usable.pop_front() {
        match port.ends_another().await {
            Ok(true) => return Ok(()),
            Ok(false) if begun.elapsed() < SESSION_IDLE_LIMIT => usable.push_back(port),
            Ok(false) => port.receive_buffer.clear(),
            Err(error) => failure = Some(error),
        }
    }
    Err(failure.unwrap_or(Error::Timeout {
        operation: TimeoutOperation::Acknowledgement(AckStage::Exit),
        timeout: SESSION_IDLE_LIMIT,
    }))
}
