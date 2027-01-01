//! The handshake with a reflector.

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use dstar_gateway_core::Driver;
use dstar_gateway_core::session::client::{
    ClientStateKind, Connected, Connecting, Protocol, Session,
};

use super::{BUFFER_BYTES, receive};
use crate::tokio_shell::{ConnectError, finish};

/// Sends the request of a session and waits until the reflector accepts it.
///
/// `timeout` is the limit for the whole handshake. The session repeats a
/// request without an answer after 1 s, then after 2 s and 4 s, and so on. The
/// socket is in blocking mode afterwards and has other timeouts than before.
///
/// # Errors
///
/// [`ConnectError`]. With [`ConnectError::DeadlineOverflow`] nothing was sent.
pub fn drive_connecting<P: Protocol>(
    mut session: Session<P, Connecting>,
    socket: &UdpSocket,
    timeout: Duration,
) -> Result<Session<P, Connected>, ConnectError> {
    let cutoff = Instant::now()
        .checked_add(timeout)
        .ok_or(ConnectError::DeadlineOverflow(timeout))?;
    let remaining = || {
        cutoff
            .checked_duration_since(Instant::now())
            .filter(|span| !span.is_zero())
            .ok_or(ConnectError::TimedOut(timeout))
    };
    socket.set_nonblocking(false)?;
    let mut buffer = [0; BUFFER_BYTES];
    loop {
        session.handle_timeout(Instant::now());
        if session.state_kind() != ClientStateKind::Connecting {
            return finish(session);
        }
        let _left = remaining()?;
        while let Some(transmit) = session.poll_transmit() {
            socket.set_write_timeout(Some(remaining()?))?;
            let _sent = socket.send_to(&transmit.payload, transmit.dst)?;
        }
        let wake = session
            .poll_timeout()
            .map_or(cutoff, |wake| wake.min(cutoff));
        if let Some((datagram, source)) = receive(socket, &mut buffer, wake)? {
            session.handle_input(Instant::now(), source, datagram)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::thread;

    use dstar_gateway_core::{DExtra, Module, ProtocolKind};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// What becomes of a link request that is as old as `asked` and gets this
    /// answer.
    fn connect(
        asked: Instant,
        answer: Option<&'static [u8]>,
        limit: Duration,
    ) -> Result<Result<Session<DExtra, Connected>, ConnectError>, Box<dyn std::error::Error>> {
        let reflector = UdpSocket::bind("127.0.0.1:0")?;
        reflector.set_read_timeout(Some(Duration::from_secs(5)))?;
        let session = Session::<DExtra, _>::builder()
            .callsign("W1AW".parse()?)
            .local_module(Module::B)
            .reflector_module(Module::C)
            .peer(reflector.local_addr()?)
            .build()
            .connect(asked)?;
        let answering = thread::spawn(move || -> io::Result<UdpSocket> {
            if let Some(answer) = answer {
                let mut request = [0; 32];
                let (_length, station) = reflector.recv_from(&mut request)?;
                let _sent = reflector.send_to(answer, station)?;
            }
            Ok(reflector)
        });
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let result = drive_connecting(session, &socket, limit);
        let _reflector = answering.join().map_err(|_| "the reflector panicked")??;
        Ok(result)
    }

    #[test]
    fn an_acknowledgement_links() -> TestResult {
        let answer = b"W1AW    BCACK\0";
        let session = connect(Instant::now(), Some(answer), Duration::from_secs(5))??;
        assert_eq!(session.state_kind(), ClientStateKind::Connected, "state");
        Ok(())
    }

    #[test]
    fn a_refusal_ends_the_handshake() -> TestResult {
        let answer = b"W1AW    BCNAK\0";
        let result = connect(Instant::now(), Some(answer), Duration::from_secs(5))?;
        assert!(matches!(result, Err(ConnectError::Rejected)), "{result:?}");
        Ok(())
    }

    #[test]
    fn a_reflector_that_is_silent_for_too_long_has_not_refused() -> TestResult {
        let silence = ProtocolKind::DExtra.inactivity_timeout();
        let asked = Instant::now()
            .checked_sub(silence)
            .ok_or("the clock of this computer began too recently")?;
        let result = connect(asked, None, 2 * silence)?;
        assert!(
            matches!(result, Err(ConnectError::TimedOut(waited)) if waited == silence),
            "{result:?}"
        );
        Ok(())
    }

    #[test]
    fn silence_ends_the_handshake_at_the_limit() -> TestResult {
        let limit = Duration::from_secs(1);
        let start = Instant::now();
        let result = connect(start, None, limit)?;
        assert!(
            matches!(result, Err(ConnectError::TimedOut(reported)) if reported == limit),
            "{result:?}"
        );
        let elapsed = start.elapsed();
        assert!(
            (limit..2 * limit).contains(&elapsed),
            "waited {elapsed:?} for a limit of {limit:?}"
        );
        Ok(())
    }
}
