//! Connects again after the connection to the radio was lost.
//!
//! [`RadioLinkRecovery`] owns a [`Radio`](crate::Radio). When a command has
//! failed, it calls [`Radio::reconnect`](crate::Radio::reconnect) until that
//! succeeds, with longer and longer pauses, and reports each attempt as a
//! [`LinkEvent`].

pub use policy::{ReconnectPolicy, ReconnectPolicyError};
pub use recovery::{
    LinkEvent, RadioLinkRecovery, ReconnectAttemptLimit, ReconnectAttemptLimitError,
};

mod policy;
mod recovery;
