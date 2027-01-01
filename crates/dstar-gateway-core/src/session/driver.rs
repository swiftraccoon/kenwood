//! The interface between a session and the shell that moves its datagrams.

use std::io;
use std::net::SocketAddr;
use std::time::Instant;

/// A datagram to send.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Transmit {
    /// Address of the receiver.
    pub dst: SocketAddr,
    /// Content of the datagram.
    pub payload: Vec<u8>,
}

/// A session that does no I/O and reads no clock.
///
/// A shell owns the socket and the clock, and calls the session in a loop:
///
/// 1. send what [`poll_transmit`](Self::poll_transmit) returns, until it
///    returns `None`;
/// 2. take the events of [`poll_event`](Self::poll_event) in the same way;
/// 3. wait for a datagram, but no longer than
///    [`poll_timeout`](Self::poll_timeout) says;
/// 4. pass on the datagram with [`handle_input`](Self::handle_input), or the
///    time with [`handle_timeout`](Self::handle_timeout).
///
/// The time that a call passes must not lie before that of an earlier call. A
/// session holds any number of datagrams and events until they are taken.
///
/// This shell uses a socket of the standard library:
///
/// ```
/// use std::error::Error;
/// use std::io::ErrorKind;
/// use std::net::UdpSocket;
/// use std::time::{Duration, Instant};
///
/// use dstar_gateway_core::{Driver, Event, StateError, is_datagram_error};
///
/// /// Runs a session until its link ends.
/// fn run<D>(session: &mut D, socket: &UdpSocket) -> Result<(), Box<dyn Error>>
/// where
///     D: Driver<Event = Event, Error = StateError>,
/// {
///     let mut buffer = [0; 2048];
///     loop {
///         while let Some(datagram) = session.poll_transmit() {
///             socket.send_to(&datagram.payload, datagram.dst)?;
///         }
///         while let Some(event) = session.poll_event() {
///             println!("{event:?}");
///             if let Event::Disconnected { .. } = event {
///                 return Ok(());
///             }
///         }
///         let wait = session.poll_timeout().map(|due| {
///             let left = due.saturating_duration_since(Instant::now());
///             left.max(Duration::from_millis(1)) // a socket refuses zero
///         });
///         socket.set_read_timeout(wait)?;
///         match socket.recv_from(&mut buffer) {
///             Ok((length, peer)) => {
///                 session.handle_input(Instant::now(), peer, &buffer[..length])?;
///             }
///             Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
///             Err(error) if is_datagram_error(&error) => {}
///             Err(error) => return Err(error.into()),
///         }
///         session.handle_timeout(Instant::now());
///     }
/// }
/// ```
pub trait Driver {
    /// What the session reports.
    type Event;
    /// Why the session could not take a datagram.
    type Error;

    /// Takes a datagram that arrived from `peer`.
    ///
    /// Datagrams of other senders and those that cannot be read are ignored.
    ///
    /// # Errors
    ///
    /// The implementation tells which ones. The session goes on after an error.
    fn handle_input(
        &mut self,
        now: Instant,
        peer: SocketAddr,
        datagram: &[u8],
    ) -> Result<(), Self::Error>;

    /// Does what is due at `now`. Calling it early does nothing.
    fn handle_timeout(&mut self, now: Instant);

    /// Next datagram to send, in the order in which they have to leave.
    fn poll_transmit(&mut self) -> Option<Transmit>;

    /// Next event.
    fn poll_event(&mut self) -> Option<Self::Event>;

    /// Time of the next [`handle_timeout`](Self::handle_timeout).
    ///
    /// `None` as long as nothing but a call can change the session.
    fn poll_timeout(&self) -> Option<Instant>;
}

/// Whether the error of a UDP socket is about one datagram, so that the socket
/// still works.
///
/// With such an error a shell goes on as if nothing had come. A session finds
/// out by itself when nobody answers. A program that receives can get these:
///
/// | Error | What happened |
/// |---|---|
/// | [`ConnectionRefused`](io::ErrorKind::ConnectionRefused) | a sent datagram found no program at its port, on a socket that is connected to it |
/// | 10040 on Windows | a datagram was longer than the buffer |
/// | 10052 on Windows | the time to live of a sent datagram ran out |
/// | 10054 on Windows | a sent datagram found no program at its port |
///
/// Other systems have no errors with these numbers.
#[must_use]
pub fn is_datagram_error(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::ConnectionRefused
        || matches!(error.raw_os_error(), Some(10_040 | 10_052 | 10_054))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_about_a_datagram_is_told_from_one_of_the_socket() {
        for error in [
            io::Error::from_raw_os_error(10_040),
            io::Error::from_raw_os_error(10_052),
            io::Error::from_raw_os_error(10_054),
            io::ErrorKind::ConnectionRefused.into(),
        ] {
            assert!(is_datagram_error(&error), "{error:?}");
        }
        // WSAENETDOWN, WSAECONNABORTED and one without a number.
        for error in [
            io::Error::from_raw_os_error(10_050),
            io::Error::from_raw_os_error(10_053),
            io::ErrorKind::ConnectionReset.into(),
        ] {
            assert!(!is_datagram_error(&error), "{error:?}");
        }
    }
}
