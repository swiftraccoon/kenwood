//! The handshake with a reflector.

use std::time::Duration;

use dstar_gateway_core::session::client::{
    ClientStateKind, Connected, Connecting, DisconnectReason, Protocol, Session, StateError,
};
use dstar_gateway_core::session::{Driver as _, is_datagram_error};
use tokio::net::UdpSocket;

use super::now;

/// Why a handshake did not end with a link.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConnectError {
    /// The reflector refused the link.
    #[error("the reflector refused the link")]
    Rejected,

    /// The reflector did not accept the link within this time: that of the
    /// caller, or [`ProtocolKind::inactivity_timeout`] if that is shorter.
    ///
    /// [`ProtocolKind::inactivity_timeout`]: dstar_gateway_core::ProtocolKind::inactivity_timeout
    #[error("the reflector did not answer within {0:?}")]
    TimedOut(Duration),

    /// The clock cannot represent the end of this time.
    #[error("a limit of {0:?} for the handshake is too long")]
    DeadlineOverflow(Duration),

    /// The UDP socket failed.
    #[error("UDP failed during the handshake: {0}")]
    Io(#[from] std::io::Error),

    /// The session refused a step.
    #[error("handshake failed: {0}")]
    State(#[from] StateError),
}

/// Sends the request of a session and waits until the reflector accepts it.
///
/// `deadline` is the limit for the whole handshake. The session repeats a
/// request without an answer after 1 s, then after 2 s and 4 s, and so on. Pass
/// the result to [`AsyncSession::spawn`](super::AsyncSession::spawn), which has
/// an example.
///
/// # Errors
///
/// [`ConnectError`]. With [`ConnectError::DeadlineOverflow`] nothing was sent.
///
/// # Cancellation
///
/// Dropping the future drops the session and sends no unlink packet. A
/// reflector that has accepted the link then waits for keepalives until its own
/// timeout.
pub async fn drive_connecting<P: Protocol>(
    mut session: Session<P, Connecting>,
    socket: &UdpSocket,
    deadline: Duration,
) -> Result<Session<P, Connected>, ConnectError> {
    let cutoff = tokio::time::Instant::now()
        .checked_add(deadline)
        .ok_or(ConnectError::DeadlineOverflow(deadline))?;
    let mut buf = [0_u8; 2048];

    loop {
        session.handle_timeout(now());
        if session.state_kind() != ClientStateKind::Connecting {
            return finish(session);
        }

        if tokio::time::Instant::now() >= cutoff {
            return Err(ConnectError::TimedOut(deadline));
        }

        while let Some(tx) = session.poll_transmit() {
            let _sent = tokio::time::timeout_at(cutoff, socket.send_to(&tx.payload, tx.dst))
                .await
                .map_err(|_| ConnectError::TimedOut(deadline))??;
        }

        let wake = session.poll_timeout().map_or(cutoff, |wake| {
            tokio::time::Instant::from_std(wake).min(cutoff)
        });
        match tokio::time::timeout_at(wake, socket.recv_from(&mut buf)).await {
            Ok(Ok((n, src))) => {
                let Some(bytes) = buf.get(..n) else {
                    continue;
                };
                session.handle_input(now(), src, bytes)?;
            }
            // The reflector can still open its port.
            Ok(Err(error)) if is_datagram_error(&error) => {}
            Ok(Err(error)) => return Err(ConnectError::Io(error)),
            Err(_elapsed) => {}
        }
    }
}

/// The result of a handshake that is over, for both shells.
pub(crate) fn finish<P: Protocol>(
    session: Session<P, Connecting>,
) -> Result<Session<P, Connected>, ConnectError> {
    match session.disconnect_reason() {
        Some(DisconnectReason::Rejected) => Err(ConnectError::Rejected),
        Some(DisconnectReason::KeepaliveInactivity) => {
            Err(ConnectError::TimedOut(P::KIND.inactivity_timeout()))
        }
        Some(DisconnectReason::ClockRange) => Err(StateError::DeadlineOverflow.into()),
        _ => session.promote().map_err(|failed| failed.error.into()),
    }
}
