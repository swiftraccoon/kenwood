//! The states of a client session, as types and as a value.

use std::fmt;

/// A state as a type, the second parameter of [`Session`](super::Session). No
/// other type can implement it.
pub trait ClientState: sealed::Sealed + 'static {}

mod sealed {
    pub trait Sealed {}
}

/// [`ClientStateKind::Configured`] as a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Configured;

/// [`ClientStateKind::Authenticated`] as a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Authenticated;

/// [`ClientStateKind::Connecting`] as a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Connecting;

/// [`ClientStateKind::Connected`] as a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Connected;

/// [`ClientStateKind::Disconnecting`] as a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Disconnecting;

/// [`ClientStateKind::Closed`] as a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Closed;

impl sealed::Sealed for Configured {}
impl ClientState for Configured {}
impl sealed::Sealed for Authenticated {}
impl ClientState for Authenticated {}
impl sealed::Sealed for Connecting {}
impl ClientState for Connecting {}
impl sealed::Sealed for Connected {}
impl ClientState for Connected {}
impl sealed::Sealed for Disconnecting {}
impl ClientState for Disconnecting {}
impl sealed::Sealed for Closed {}
impl ClientState for Closed {}

/// The state of a client session. It prints as one word in small letters.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientStateKind {
    /// Nothing was sent.
    Configured,
    /// `DPlus` only: the answer of the login server is there.
    Authenticated,
    /// The station has asked for the link.
    Connecting,
    /// The link stands.
    Connected,
    /// The station has asked to end the link.
    Disconnecting,
    /// The link has ended, or did not come about. Another one needs a new
    /// session.
    Closed,
}

impl fmt::Display for ClientStateKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(match self {
            Self::Configured => "configured",
            Self::Authenticated => "authenticated",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Disconnecting => "disconnecting",
            Self::Closed => "closed",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_are_distinct_zero_sized_types() {
        assert_eq!(size_of::<Configured>(), 0);
        assert_eq!(size_of::<Connected>(), 0);
        assert_eq!(size_of::<Closed>(), 0);
    }

    #[test]
    fn state_kind_variants_distinct() {
        assert_ne!(ClientStateKind::Configured, ClientStateKind::Connected);
    }
}
