//! A session on the thread of the caller.

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use dstar_gateway_core::session::Driver;
use dstar_gateway_core::session::client::{
    ClientStateKind, Connected, DisconnectReason, Event, Protocol, Session,
};
use dstar_gateway_core::{DstarHeader, FrameSequence, StreamId, VoiceFrame};

use super::{BUFFER_BYTES, receive};
use crate::tokio_shell::{ShellError, disconnect_result};

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;

const IDLE_WAIT: Duration = Duration::from_millis(100);
const SEND_WAIT: Duration = Duration::from_secs(2);
const DISCONNECT_WAIT: Duration = Duration::from_secs(5);

/// A link to a reflector that works while one of its methods runs.
///
/// ```no_run
/// use std::net::UdpSocket;
/// use std::time::{Duration, Instant};
///
/// use dstar_gateway::blocking_shell::{BlockingSession, drive_connecting};
/// use dstar_gateway_core::{Configured, DExtra, Module, Session};
///
/// # fn run() -> Result<(), Box<dyn std::error::Error>> {
/// let socket = UdpSocket::bind("0.0.0.0:0")?;
/// let connecting = Session::<DExtra, Configured>::builder()
///     .callsign("N0CALL".parse()?)
///     .local_module(Module::B)
///     .reflector_module(Module::A)
///     .peer("192.0.2.1:30001".parse()?)
///     .build()
///     .connect(Instant::now())?;
/// let connected = drive_connecting(connecting, &socket, Duration::from_secs(5))?;
///
/// let mut session = BlockingSession::new(connected, socket)?;
/// while !session.is_closed() {
///     if let Some(event) = session.run_until_event()? {
///         println!("{event:?}");
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct BlockingSession<P> {
    session: Session<P, Connected>,
    socket: UdpSocket,
    disconnect_reason: Option<DisconnectReason>,
}

impl<P: Protocol> BlockingSession<P> {
    /// Takes a session that is linked, and its socket.
    ///
    /// Sets the socket to blocking mode and its write timeout to two seconds.
    ///
    /// # Errors
    ///
    /// [`ShellError::Receive`] or [`ShellError::Send`] if the socket refuses
    /// that.
    pub fn new(session: Session<P, Connected>, socket: UdpSocket) -> Result<Self, ShellError> {
        socket.set_nonblocking(false).map_err(ShellError::Receive)?;
        socket
            .set_write_timeout(Some(SEND_WAIT))
            .map_err(ShellError::Send)?;
        Ok(Self {
            session,
            socket,
            disconnect_reason: None,
        })
    }

    /// Whether the link is over.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.session.state_kind() == ClientStateKind::Closed
    }

    /// Why the link ended. `None` until [`Self::run_until_event`] or
    /// [`Self::disconnect`] has seen its end.
    #[must_use]
    pub const fn disconnect_reason(&self) -> Option<DisconnectReason> {
        self.disconnect_reason
    }

    /// Returns the session and the socket.
    ///
    /// Nothing is sent. A link that stands goes on with whoever uses them next;
    /// [`Self::disconnect`] ends it.
    #[must_use]
    pub fn into_parts(self) -> (Session<P, Connected>, UdpSocket) {
        (self.session, self.socket)
    }

    /// Starts a voice stream.
    ///
    /// The number tells the stream from the one before;
    /// [`fresh_stream_id`](crate::tokio_shell::fresh_stream_id) makes one. A
    /// stream that was running is over. `Ok` means that the UDP socket took the
    /// packet: reflectors do not confirm voice.
    ///
    /// # Errors
    ///
    /// [`ShellError::State`] if the link has ended, and [`ShellError::Send`].
    pub fn send_header(
        &mut self,
        header: &DstarHeader,
        stream: StreamId,
    ) -> Result<(), ShellError> {
        self.session.send_header(header, stream)?;
        self.flush_transmit()
    }

    /// Sends a frame of the stream, which is due every 20 ms.
    ///
    /// [`Self::run_until_event`] can wait five times as long, so a program that
    /// receives while it sends voice uses [`tokio_shell`](crate::tokio_shell).
    ///
    /// # Errors
    ///
    /// Those of [`Self::send_header`], and [`ShellError::State`] also if the
    /// stream has no header or has ended.
    pub fn send_voice(
        &mut self,
        stream: StreamId,
        sequence: FrameSequence,
        frame: &VoiceFrame,
    ) -> Result<(), ShellError> {
        self.session.send_voice(stream, sequence, frame)?;
        self.flush_transmit()
    }

    /// Ends the stream. `sequence` is the number that its next frame would have
    /// had.
    ///
    /// # Errors
    ///
    /// Those of [`Self::send_voice`].
    pub fn send_eot(
        &mut self,
        stream: StreamId,
        sequence: FrameSequence,
    ) -> Result<(), ShellError> {
        self.session.send_eot(stream, sequence)?;
        self.flush_transmit()
    }

    /// Waits up to 100 ms for the next event.
    ///
    /// `None` means that none came, or that the link is over, which
    /// [`Self::is_closed`] tells. The call sends the keepalives that are due and
    /// sets the read timeout of the socket.
    ///
    /// # Errors
    ///
    /// [`ShellError::Receive`] and [`ShellError::Send`] if the socket fails.
    pub fn run_until_event(&mut self) -> Result<Option<Event>, ShellError> {
        let cutoff = Instant::now()
            .checked_add(IDLE_WAIT)
            .ok_or(ShellError::DisconnectStalled)?;
        let mut buffer = [0; BUFFER_BYTES];
        loop {
            if let Some(event) = self.next_event() {
                return Ok(Some(event));
            }
            let now = Instant::now();
            self.session.handle_timeout(now);
            self.flush_transmit()?;
            if let Some(event) = self.next_event() {
                return Ok(Some(event));
            }
            if self.is_closed() || now >= cutoff {
                return Ok(None);
            }
            let wake = self
                .session
                .poll_timeout()
                .map_or(cutoff, |wake| wake.min(cutoff));
            let received = receive(&self.socket, &mut buffer, wake).map_err(ShellError::Receive)?;
            if let Some((datagram, source)) = received {
                self.session
                    .handle_input(Instant::now(), source, datagram)?;
            }
        }
    }

    /// The next event. Keeps the reason when it is the end of the link.
    fn next_event(&mut self) -> Option<Event> {
        let event = self.session.poll_event()?;
        if let Event::Disconnected { reason } = event {
            self.disconnect_reason = Some(reason);
        }
        Some(event)
    }

    /// Ends the link.
    ///
    /// Asks the reflector to end it, drops the queued events and waits until
    /// the session is over: the reflector has two seconds to confirm. Many
    /// `DExtra` reflectors never do, so a missing answer is no error;
    /// [`Self::disconnect_reason`] tells the two cases apart.
    ///
    /// # Errors
    ///
    /// - [`ShellError::DisconnectedBeforeUnlink`] if the link had ended for
    ///   another reason.
    /// - [`ShellError::State`] if the link ended and nobody has read that event
    ///   yet. [`Self::run_until_event`] has the reason.
    /// - [`ShellError::DisconnectStalled`] if the session is not over after
    ///   five seconds.
    /// - [`ShellError::Receive`] and [`ShellError::Send`] if the socket fails.
    pub fn disconnect(&mut self) -> Result<(), ShellError> {
        if let Some(reason) = self.disconnect_reason {
            return disconnect_result(reason);
        }
        if self.session.state_kind() != ClientStateKind::Disconnecting {
            self.session.disconnect_in_place(Instant::now())?;
        }
        let cutoff = Instant::now()
            .checked_add(DISCONNECT_WAIT)
            .ok_or(ShellError::DisconnectStalled)?;
        loop {
            if Instant::now() >= cutoff {
                return Err(ShellError::DisconnectStalled);
            }
            let _event = self.run_until_event()?;
            if let Some(reason) = self.disconnect_reason {
                return disconnect_result(reason);
            }
        }
    }

    fn flush_transmit(&mut self) -> Result<(), ShellError> {
        while let Some(transmit) = self.session.poll_transmit() {
            let _sent = self
                .socket
                .send_to(&transmit.payload, transmit.dst)
                .map_err(ShellError::Send)?;
        }
        Ok(())
    }
}
