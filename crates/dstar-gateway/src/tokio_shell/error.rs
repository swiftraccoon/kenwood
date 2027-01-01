//! The error of a running session, for both shells.

use std::io;
use std::sync::Arc;

use dstar_gateway_core::session::client::{DisconnectReason, StateError};

/// Why a session failed, or refused an operation.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ShellError {
    /// The session refused the operation. It is unchanged.
    #[error(transparent)]
    State(#[from] StateError),

    /// Receiving from the UDP socket failed.
    #[error("UDP receive failed: {0}")]
    Receive(#[source] io::Error),

    /// Sending over the UDP socket failed.
    #[error("UDP send failed: {0}")]
    Send(#[source] io::Error),

    /// The task of the session has ended. [`AsyncSession::join`] tells why.
    ///
    /// [`AsyncSession::join`]: super::AsyncSession::join
    #[error("the session has ended")]
    SessionClosed,

    /// The socket failed while the task of the session did an operation. The
    /// operation and [`AsyncSession::join`] both return this error.
    ///
    /// [`AsyncSession::join`]: super::AsyncSession::join
    #[error("session failed: {0}")]
    SessionFailed(#[source] Arc<Self>),

    /// The task of the session panicked, or its runtime was shut down.
    #[error("session task failed: {0}")]
    Task(#[from] tokio::task::JoinError),

    /// The UDP socket did not take a datagram within two seconds.
    #[error("UDP send took longer than two seconds")]
    SendStalled,

    /// The session was not over five seconds after the request to end it.
    #[error("the session did not end within five seconds")]
    DisconnectStalled,

    /// The link had ended for another reason than the request to end it.
    #[error("the link had ended already: {reason}")]
    DisconnectedBeforeUnlink {
        /// Why it ended.
        reason: DisconnectReason,
    },
}

/// The result of a request to disconnect, from the reason why the session
/// ended.
///
/// The link is over whether the reflector confirms that or not. In `DExtra`,
/// `ircDDBGateway` never does
/// (`ircDDBGateway/Common/DExtraHandler.cpp:778-791`).
pub(crate) const fn disconnect_result(reason: DisconnectReason) -> Result<(), ShellError> {
    match reason {
        DisconnectReason::UnlinkAcked | DisconnectReason::DisconnectTimeout => Ok(()),
        reason => Err(ShellError::DisconnectedBeforeUnlink { reason }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_that_had_ended_is_named_with_the_reason() {
        let reason = DisconnectReason::KeepaliveInactivity;
        let error = ShellError::DisconnectedBeforeUnlink { reason };
        assert_eq!(
            error.to_string(),
            format!("the link had ended already: {reason}"),
            "{error:?}"
        );
    }

    #[test]
    fn a_link_that_the_station_ends_ends_without_an_error() {
        for (reason, is_error) in [
            (DisconnectReason::UnlinkAcked, false),
            (DisconnectReason::DisconnectTimeout, false),
            (DisconnectReason::EndedByReflector, true),
            (DisconnectReason::Rejected, true),
            (DisconnectReason::KeepaliveInactivity, true),
            (DisconnectReason::ClockRange, true),
        ] {
            let result = disconnect_result(reason);
            assert_eq!(result.is_err(), is_error, "{reason:?}: {result:?}");
        }
    }
}
