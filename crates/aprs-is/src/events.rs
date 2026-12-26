//! What comes from a server.

use std::borrow::Cow;

/// What a server has said about the login of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoginState {
    /// Nothing yet.
    Pending,
    /// The passcode is that of the callsign, and packets can be sent.
    Verified,
    /// The login is accepted, and only receives.
    ReceiveOnly,
    /// The passcode is not that of the callsign.
    Rejected,
}

impl std::fmt::Display for LoginState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Pending => "pending",
            Self::Verified => "verified",
            Self::ReceiveOnly => "receive-only",
            Self::Rejected => "rejected",
        })
    }
}

/// The line of a packet from a server, without its line end.
/// [`AprsIsLine::parse`](crate::AprsIsLine::parse) reads its parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsIsPacket {
    raw: Vec<u8>,
}

impl AprsIsPacket {
    pub(crate) const fn from_received(raw: Vec<u8>) -> Self {
        Self { raw }
    }

    /// Return the bytes as they came.
    #[must_use]
    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// Return the line as text to show, with U+FFFD in the place of bytes that
    /// are not UTF-8.
    #[must_use]
    pub fn line(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.raw)
    }

    /// Return the bytes as they came, without copying them.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.raw
    }
}

impl AsRef<[u8]> for AprsIsPacket {
    fn as_ref(&self) -> &[u8] {
        self.raw()
    }
}

/// Why a server has rejected a login.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LoginRejection {
    /// The passcode is not that of the callsign.
    #[error("server returned unverified: {response}")]
    Unverified {
        /// The answer of the server.
        response: String,
    },
}

impl LoginRejection {
    /// Return the answer of the server.
    #[must_use]
    pub fn response(&self) -> &str {
        match self {
            Self::Unverified { response } => response,
        }
    }
}

/// What [`AprsIsClient::next_event`](crate::AprsIsClient::next_event) returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AprsIsEvent {
    /// A packet.
    Packet(AprsIsPacket),

    /// A line that begins with `#`, or an empty one: what the server says about
    /// itself, often only to show that it is there.
    Comment(String),

    /// The server has accepted the login. Packets can be sent now, except on a
    /// login that only receives.
    LoggedIn {
        /// The name of the server, if it gives one.
        server: Option<String>,
    },

    /// The passcode is not that of the callsign. The connection stays, and no
    /// packets can be sent.
    LoginRejected {
        /// What the server says.
        reason: LoginRejection,
    },

    /// The server has closed the connection.
    Disconnected,
}
