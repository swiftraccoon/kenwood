//! Links to reflectors on the thread of the caller, without a tokio runtime.
//!
//! Nothing runs in the background. A program calls
//! [`BlockingSession::run_until_event`] in a loop, and each call also sends the
//! keepalives that are due, so a program that stops calling loses its link.
//!
//! The program looks up the address and opens the socket itself, prepares a
//! [`Session`](dstar_gateway_core::Session), and passes both to
//! [`drive_connecting`] and then to [`BlockingSession::new`]. The example
//! `blocking` does this. The login for `DPlus` needs tokio, see
//! [`auth`](crate::auth).

use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use dstar_gateway_core::is_datagram_error;

pub use connect::drive_connecting;
pub use session::BlockingSession;

mod connect;
mod session;

/// Room for a datagram. All D-STAR packets are shorter.
const BUFFER_BYTES: usize = 2048;

/// Waits for a datagram until `wake`, but at least a millisecond. `None` means
/// that none came. The loss of a datagram can end the wait, too.
fn receive<'a>(
    socket: &UdpSocket,
    buffer: &'a mut [u8; BUFFER_BYTES],
    wake: Instant,
) -> io::Result<Option<(&'a [u8], SocketAddr)>> {
    let wait = wake.saturating_duration_since(Instant::now());
    socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
    match socket.recv_from(buffer) {
        Ok((length, source)) => Ok(buffer.get(..length).map(|datagram| (datagram, source))),
        // The error for a passed timeout depends on the platform.
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            Ok(None)
        }
        Err(error) if is_datagram_error(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_passed_time_still_gives_the_datagram_that_is_there() -> TestResult {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let address = socket.local_addr()?;
        let mut buffer = [0; BUFFER_BYTES];
        let passed = Instant::now();
        let received = receive(&socket, &mut buffer, passed)?;
        assert_eq!(received, None, "nothing was sent");
        let _sent = socket.send_to(b"W1AW", address)?;
        let received = receive(&socket, &mut buffer, passed)?;
        assert_eq!(
            received,
            Some((b"W1AW".as_slice(), address)),
            "one datagram"
        );
        Ok(())
    }

    /// On Windows, the socket gets an error for the datagram.
    #[test]
    fn a_datagram_to_a_port_without_a_program_is_no_failure() -> TestResult {
        let gone = UdpSocket::bind("127.0.0.1:0")?.local_addr()?;
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let _sent = socket.send_to(b"W1AW", gone)?;
        let mut buffer = [0; BUFFER_BYTES];
        let wake = Instant::now() + Duration::from_millis(50);
        let received = receive(&socket, &mut buffer, wake)?;
        assert_eq!(received, None, "nobody answers");
        Ok(())
    }

    /// Unix tells only a connected socket that the port is closed.
    #[test]
    fn a_closed_port_is_no_failure_of_a_connected_socket() -> TestResult {
        let closed = UdpSocket::bind("127.0.0.1:0")?.local_addr()?;
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        socket.connect(closed)?;
        let _sent = socket.send(b"W1AW")?;
        let mut buffer = [0; BUFFER_BYTES];
        let wake = Instant::now() + Duration::from_millis(100);
        assert_eq!(receive(&socket, &mut buffer, wake)?, None, "no datagram");
        Ok(())
    }

    #[test]
    fn a_datagram_ends_the_wait() -> TestResult {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let address = socket.local_addr()?;
        let start = Instant::now();
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            UdpSocket::bind("127.0.0.1:0")?.send_to(b"W1AW", address)
        });
        let mut buffer = [0; BUFFER_BYTES];
        let received = receive(&socket, &mut buffer, start + Duration::from_secs(10))?;
        assert!(
            matches!(received, Some((b"W1AW", _))),
            "the wait ended before the datagram: {received:?}"
        );
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "the wait went on after the datagram"
        );
        let sent = sender.join().map_err(|_| "the sender panicked")??;
        assert_eq!(sent, 4, "sent bytes");
        Ok(())
    }
}
