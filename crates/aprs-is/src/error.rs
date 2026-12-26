//! What can go wrong with APRS-IS.

use crate::uplink::AprsIsUplinkLineError;

/// A setting of an [`AprsIsConfig`](crate::AprsIsConfig) that is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoginField {
    /// The name of the login.
    Callsign,
    /// The server.
    Server,
    /// The name of the program.
    SoftwareName,
    /// The version of the program.
    SoftwareVersion,
    /// The filter.
    Filter,
}

impl std::fmt::Display for LoginField {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Callsign => "callsign",
            Self::Server => "server",
            Self::SoftwareName => "software_name",
            Self::SoftwareVersion => "software_version",
            Self::Filter => "filter",
        })
    }
}

/// What is wrong with a setting of a login.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum LoginFieldError {
    /// A character is not ASCII.
    #[error("must contain only ASCII characters")]
    NonAscii,
    /// The name has more than nine characters.
    #[error("must not exceed 9 ASCII characters including SSID")]
    IdentityTooLong,
    /// The name has more than one hyphen.
    #[error("may contain only one SSID separator")]
    MultipleSsidSeparators,
    /// The callsign has less than three characters.
    #[error("base callsign must contain at least 3 alphanumeric characters")]
    BaseTooShort,
    /// The callsign has a character that is no letter or digit.
    #[error("base callsign must contain only ASCII alphanumeric characters")]
    InvalidBase,
    /// The SSID does not have one or two characters.
    #[error("SSID must contain 1 or 2 characters")]
    InvalidSsidLength,
    /// The SSID has a character that is no letter or digit.
    #[error("SSID must contain only ASCII alphanumeric characters")]
    InvalidSsid,
    /// The SSID is `0`, which is not written.
    #[error("SSID zero must be omitted")]
    ExplicitZeroSsid,
    /// The name is eight hexadecimal digits, as the names of servers are.
    #[error("eight hexadecimal characters are reserved for server identities")]
    ReservedServerIdentity,
    /// The word is empty.
    #[error("must not be empty")]
    Empty,
    /// The value is more than one word.
    #[error("must be one word without whitespace or control characters")]
    NotSingleWord,
    /// The filter has a control character, for example a line end.
    #[error("must not contain control characters")]
    ControlCharacter,
    /// The server is neither a host name nor an IP address.
    #[error("must be a DNS hostname or IP address")]
    InvalidEndpoint,
}

/// An error of an [`AprsIsClient`](crate::AprsIsClient) or its
/// [configuration](crate::AprsIsConfig).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AprsIsError {
    /// The clauses of a filter do not go together.
    #[error("invalid APRS-IS filter: {0}")]
    InvalidFilter(#[from] crate::FilterError),
    /// The server cannot be reached.
    #[error("APRS-IS connect failed: {0}")]
    Connect(#[source] std::io::Error),

    /// The connection failed while receiving.
    #[error("APRS-IS read failed: {0}")]
    Read(#[source] std::io::Error),

    /// The connection failed while sending, or that took longer than
    /// [`SEND_TIMEOUT`](crate::SEND_TIMEOUT).
    #[error("APRS-IS write failed: {0}")]
    Write(#[source] std::io::Error),

    /// An earlier line was not sent to its end, so no other can follow.
    /// [`AprsIsClient::reconnect`](crate::AprsIsClient::reconnect) makes a new
    /// connection.
    #[error("APRS-IS outgoing stream is retired; reconnect before sending")]
    ConnectionRetired,

    /// A packet cannot be sent, as the server has not verified the login.
    #[error("APRS-IS packet upload requires a verified login; current state is {state}")]
    UnverifiedConnection {
        /// What the server has said about the login.
        state: crate::LoginState,
    },

    /// The login line was not sent within
    /// [`CONNECT_TIMEOUT`](crate::CONNECT_TIMEOUT).
    #[error("APRS-IS login timed out")]
    LoginTimeout,

    /// A line cannot be sent.
    #[error("invalid APRS-IS uplink line: {0}")]
    InvalidUplinkLine(#[from] AprsIsUplinkLineError),

    /// The server sent a line above
    /// [`MAX_IS_READ_LINE_BYTES`](crate::MAX_IS_READ_LINE_BYTES). It is dropped,
    /// and the next one can be read.
    #[error("APRS-IS inbound line exceeded {max} bytes")]
    ReadLineTooLong {
        /// The most bytes that a line can have.
        max: usize,
    },

    /// A setting of the login is wrong. A space or a line end in it would change
    /// the login line.
    #[error("APRS-IS login field {field} is invalid: {reason}")]
    InvalidLoginField {
        /// Which setting it is.
        field: LoginField,
        /// What is wrong with it.
        reason: LoginFieldError,
    },
}
