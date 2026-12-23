//! Why a client session refuses an operation.

use std::fmt;

use crate::types::{ProtocolKind, StreamId};

use super::state::ClientStateKind;

/// What a client session does in some of its states only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateOperation {
    /// Taking the answer of the `DPlus` login server.
    AttachHostList,
    /// Asking for the link.
    Connect,
    /// Asking to end the link.
    Disconnect,
    /// Sending the header of a voice stream.
    SendHeader,
    /// Sending a frame of a voice stream.
    SendVoice,
    /// Sending the end of a voice stream.
    SendEot,
    /// Taking the type of the next state, as
    /// [`Session::promote`](super::Session::promote) does.
    Promote,
}

impl fmt::Display for StateOperation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::AttachHostList => "take the answer of the login server",
            Self::Connect => "ask for the link",
            Self::Disconnect => "end the link",
            Self::SendHeader => "start a voice stream",
            Self::SendVoice => "send voice",
            Self::SendEot => "end a voice stream",
            Self::Promote => "be promoted",
        })
    }
}

/// A client session refused an operation. It is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum StateError {
    /// The clock cannot represent a deadline that follows from the passed time.
    #[error("the passed time is too close to the end of the clock")]
    DeadlineOverflow,

    /// The session is not in a state that allows the operation.
    #[error("a {protocol} session cannot {operation} while it is {state}")]
    WrongState {
        /// The operation.
        operation: StateOperation,
        /// State of the session.
        state: ClientStateKind,
        /// Protocol of the session.
        protocol: ProtocolKind,
    },

    /// Voice, or the end, of a stream whose header was not sent or that has
    /// ended.
    #[error("no header was sent for voice stream {stream_id}")]
    StreamNotStarted {
        /// The stream.
        stream_id: StreamId,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_operation_is_named_with_its_state_and_protocol() {
        for (operation, name) in [
            (
                StateOperation::AttachHostList,
                "take the answer of the login server",
            ),
            (StateOperation::Connect, "ask for the link"),
            (StateOperation::Disconnect, "end the link"),
            (StateOperation::SendHeader, "start a voice stream"),
            (StateOperation::SendVoice, "send voice"),
            (StateOperation::SendEot, "end a voice stream"),
            (StateOperation::Promote, "be promoted"),
        ] {
            let error = StateError::WrongState {
                operation,
                state: ClientStateKind::Closed,
                protocol: ProtocolKind::Dcs,
            };
            assert_eq!(
                error.to_string(),
                format!("a DCS session cannot {name} while it is closed"),
                "text for {operation:?}"
            );
        }
    }
}
