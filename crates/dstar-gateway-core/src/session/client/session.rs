//! Client session with its protocol and state in the type.

use std::marker::PhantomData;
use std::net::SocketAddr;
use std::time::Instant;

use crate::header::DstarHeader;
use crate::hosts::HostDirectory;
use crate::session::driver::{Driver, Transmit};
use crate::types::{Callsign, FrameSequence, StreamId};
use crate::voice::VoiceFrame;

use super::core::SessionCore;
use super::error::{StateError, StateOperation};
use super::event::{DisconnectReason, Event};
use super::failed::Failed;
use super::protocol::{DPlus, NoAuthRequired, Protocol};
use super::state::{
    Authenticated, ClientState, ClientStateKind, Closed, Configured, Connected, Connecting,
    Disconnecting,
};

/// Link of a station to a reflector.
///
/// `P` is the protocol ([`DPlus`], [`DExtra`](super::DExtra) or
/// [`Dcs`](super::Dcs)) and `S` the state. Each state has only the methods that
/// make sense in it, so that voice cannot be sent before the link stands.
/// [`Session::builder`] makes a session, and the [`Driver`] methods run it in
/// every state.
///
/// A datagram or a timeout can end the link behind the type. Methods that need
/// the link return [`StateError::WrongState`] then, and [`Self::state_kind`]
/// tells the state.
///
/// A linked session sends voice. This stream has one frame; a longer one has a
/// frame every 20 ms:
///
/// ```
/// use dstar_gateway_core::{
///     Connected, DstarHeader, FrameSequence, Protocol, Session, StateError, StreamId, VoiceFrame,
/// };
///
/// fn send_one_frame<P: Protocol>(
///     session: &mut Session<P, Connected>,
///     header: &DstarHeader,
///     stream: StreamId,
/// ) -> Result<(), StateError> {
///     session.send_header(header, stream)?;
///     session.send_voice(stream, FrameSequence::ZERO, &VoiceFrame::silence())?;
///     session.send_eot(stream, FrameSequence::ZERO.next())
/// }
/// ```
#[derive(Debug)]
pub struct Session<P, S> {
    /// In a box, so that a step from state to state moves only a pointer.
    inner: Box<SessionCore>,
    marker: PhantomData<(P, S)>,
}

impl<P: Protocol> Session<P, Configured> {
    /// `core` has the protocol `P` and has not been used.
    pub(super) fn from_core(core: SessionCore) -> Self {
        Self {
            inner: Box::new(core),
            marker: PhantomData,
        }
    }
}

impl<P: Protocol, S: ClientState> Session<P, S> {
    /// State of the session, which may be ahead of the type.
    #[must_use]
    pub const fn state_kind(&self) -> ClientStateKind {
        self.inner.state_kind()
    }

    /// Why the session has ended. `None` until it has.
    #[must_use]
    pub const fn disconnect_reason(&self) -> Option<DisconnectReason> {
        self.inner.disconnect_reason()
    }

    /// Address of the reflector.
    #[must_use]
    pub const fn peer(&self) -> SocketAddr {
        self.inner.peer()
    }

    /// Callsign of the station.
    #[must_use]
    pub fn callsign(&self) -> Callsign {
        self.inner.callsign()
    }

    /// The session in the state `T`, if the step that leads there succeeded.
    fn step<T>(self, result: Result<(), StateError>) -> Result<Session<P, T>, Failed<Self>> {
        match result {
            Ok(()) => Ok(Session {
                inner: self.inner,
                marker: PhantomData,
            }),
            Err(error) => Err(Failed {
                session: self,
                error,
            }),
        }
    }

    /// The session in the state `T`, if a datagram or a timeout has led there.
    fn promoted<T>(self, state: ClientStateKind) -> Result<Session<P, T>, Failed<Self>> {
        let result = if self.state_kind() == state {
            Ok(())
        } else {
            Err(StateError::WrongState {
                operation: StateOperation::Promote,
                state: self.state_kind(),
                protocol: P::KIND,
            })
        };
        self.step(result)
    }
}

impl<P: Protocol, S: ClientState> Driver for Session<P, S> {
    type Event = Event;
    type Error = StateError;

    fn handle_input(
        &mut self,
        now: Instant,
        peer: SocketAddr,
        datagram: &[u8],
    ) -> Result<(), Self::Error> {
        self.inner.handle_input(now, peer, datagram)
    }

    fn handle_timeout(&mut self, now: Instant) {
        self.inner.handle_timeout(now);
    }

    fn poll_transmit(&mut self) -> Option<Transmit> {
        self.inner.pop_transmit()
    }

    fn poll_event(&mut self) -> Option<Self::Event> {
        self.inner.pop_event()
    }

    fn poll_timeout(&self) -> Option<Instant> {
        self.inner.next_deadline()
    }
}

impl<P: NoAuthRequired> Session<P, Configured> {
    /// Asks the reflector for the link.
    ///
    /// The shell sends the request and waits for [`Event::Connected`]; then
    /// [`Session::<P, Connecting>::promote`] succeeds.
    ///
    /// # Errors
    ///
    /// The unchanged session with [`StateError::DeadlineOverflow`] if the clock
    /// ends before the wait for the answer.
    pub fn connect(mut self, now: Instant) -> Result<Session<P, Connecting>, Failed<Self>> {
        let result = self.inner.enqueue_connect(now);
        self.step(result)
    }
}

impl Session<DPlus, Configured> {
    /// Takes the answer of the login server.
    ///
    /// The shell logs in over TCP and passes the reflectors that the server
    /// listed. An empty directory stands for a login that failed or was left
    /// out.
    ///
    /// # Errors
    ///
    /// None in this state; the signature is that of the other steps.
    pub fn authenticate(
        mut self,
        hosts: HostDirectory,
    ) -> Result<Session<DPlus, Authenticated>, Failed<Self>> {
        let result = self.inner.attach_host_list(hosts);
        self.step(result)
    }
}

impl Session<DPlus, Authenticated> {
    /// Asks the reflector for the link.
    ///
    /// The shell sends the request and waits for [`Event::Connected`]; then
    /// [`Session::<P, Connecting>::promote`] succeeds.
    ///
    /// # Errors
    ///
    /// The unchanged session with [`StateError::DeadlineOverflow`] if the clock
    /// ends before the wait for the answer.
    pub fn connect(mut self, now: Instant) -> Result<Session<DPlus, Connecting>, Failed<Self>> {
        let result = self.inner.enqueue_connect(now);
        self.step(result)
    }

    /// Reflectors that the login server listed.
    #[must_use]
    pub fn host_list(&self) -> &HostDirectory {
        self.inner.host_list().unwrap_or_else(|| unreachable!())
    }
}

impl<P: Protocol> Session<P, Connecting> {
    /// Takes the link after [`Event::Connected`].
    ///
    /// # Errors
    ///
    /// The unchanged session with [`StateError::WrongState`] before that event.
    /// After [`Event::Disconnected`], [`Self::state_kind`] is
    /// [`ClientStateKind::Closed`], and the link has failed.
    pub fn promote(self) -> Result<Session<P, Connected>, Failed<Self>> {
        self.promoted(ClientStateKind::Connected)
    }
}

impl<P: Protocol> Session<P, Connected> {
    /// Asks the reflector to end the link.
    ///
    /// The shell keeps driving the session until [`Event::Disconnected`], which
    /// comes with the answer or after two seconds.
    ///
    /// # Errors
    ///
    /// The unchanged session with [`StateError::WrongState`] if the link has
    /// ended, or [`StateError::DeadlineOverflow`] if the clock ends before the
    /// wait.
    pub fn disconnect(mut self, now: Instant) -> Result<Session<P, Disconnecting>, Failed<Self>> {
        let result = self.inner.enqueue_disconnect(now);
        self.step(result)
    }

    /// The same as [`Self::disconnect`] for a caller who cannot give the session
    /// away. Its type stays behind its state.
    ///
    /// # Errors
    ///
    /// [`StateError::WrongState`] if the link has ended, or
    /// [`StateError::DeadlineOverflow`] if the clock ends before the wait.
    pub fn disconnect_in_place(&mut self, now: Instant) -> Result<(), StateError> {
        self.inner.enqueue_disconnect(now)
    }

    /// Starts a voice stream.
    ///
    /// `DPlus` and `DExtra` send the header five times, in case datagrams get
    /// lost. `DCS` sends it with every frame and has no packet for it alone, so
    /// nothing is sent before the first frame. A stream that was running is
    /// over, without an end for the reflector.
    ///
    /// # Errors
    ///
    /// [`StateError::WrongState`] if the link has ended.
    pub fn send_header(
        &mut self,
        header: &DstarHeader,
        stream_id: StreamId,
    ) -> Result<(), StateError> {
        self.inner.enqueue_send_header(header, stream_id)
    }

    /// Sends a frame of the voice stream.
    ///
    /// # Errors
    ///
    /// - [`StateError::WrongState`] if the link has ended.
    /// - [`StateError::StreamNotStarted`] if `stream_id` is not the stream of
    ///   the last header, or has ended.
    pub fn send_voice(
        &mut self,
        stream_id: StreamId,
        sequence: FrameSequence,
        frame: &VoiceFrame,
    ) -> Result<(), StateError> {
        self.inner.enqueue_send_voice(stream_id, sequence, frame)
    }

    /// Ends the voice stream. `sequence` is the number that its next frame
    /// would have had.
    ///
    /// # Errors
    ///
    /// The same as [`Self::send_voice`].
    pub fn send_eot(
        &mut self,
        stream_id: StreamId,
        sequence: FrameSequence,
    ) -> Result<(), StateError> {
        self.inner.enqueue_send_eot(stream_id, sequence)
    }
}

impl<P: Protocol> Session<P, Disconnecting> {
    /// Takes the closed session after [`Event::Disconnected`].
    ///
    /// # Errors
    ///
    /// The unchanged session with [`StateError::WrongState`] before that event.
    pub fn promote(self) -> Result<Session<P, Closed>, Failed<Self>> {
        self.promoted(ClientStateKind::Closed)
    }
}
