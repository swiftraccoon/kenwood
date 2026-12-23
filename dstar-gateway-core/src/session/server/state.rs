//! The states of a server session.

/// The state of a [`ServerSessionCore`](super::ServerSessionCore).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServerStateKind {
    /// The station has no link. A `DPlus` station can have sent the first of its
    /// two requests.
    Unknown,
    /// The station is linked.
    Linked,
    /// The station is linked, and its voice stream runs or fell silent without
    /// an end.
    Streaming,
    /// The link has ended. The session ignores everything.
    Closed,
}
