//! What a wait for the radio has seen, and how it ended.

use std::time::Duration;

use kenwood_transport::TransportError;

use super::{CloseFailure, Identity};
use crate::error::Error;
use crate::transport::{Endpoint, SerialCandidate};
use crate::types::DvGatewayMode;

/// The ports at one moment of a wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enumeration {
    /// The time since the wait began. That of
    /// [`verify_readiness`](super::verify_readiness) begins after
    /// [`SETTLE`](super::SETTLE).
    pub elapsed: Duration,
    /// The ports of a TM-D750, and the port that is waited for.
    pub candidates: Vec<SerialCandidate>,
}

/// One connection, and what was read on it.
#[derive(Debug)]
pub struct ConnectionAttempt {
    /// Where it was opened.
    pub endpoint: Endpoint,
    /// Whether it was opened. If not, the outcome beside this has the reason.
    pub opened: bool,
    /// The radio that answered, whether or not it is the right one.
    pub identity: Option<Identity>,
    /// Its DV Gateway Mode, whether or not it is the right one.
    pub gateway: Option<DvGatewayMode>,
    /// Whether the connection was closed properly, if it was opened.
    pub close: Option<Result<(), CloseFailure>>,
}

impl ConnectionAttempt {
    pub(super) fn unopened(endpoint: &Endpoint) -> Self {
        Self {
            endpoint: endpoint.clone(),
            opened: false,
            identity: None,
            gateway: None,
            close: None,
        }
    }

    /// Whether the connection is not open any more.
    #[must_use]
    pub const fn released(&self) -> bool {
        matches!(
            (self.opened, &self.close),
            (false, None) | (true, Some(Ok(())))
        )
    }
}

/// Why the radio was not found ready.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReadinessError {
    /// The ports could not be listed.
    #[error("the ports of the computer were not listed: {0}")]
    Enumeration(#[source] TransportError),
    /// The port did not come back.
    #[error("the port did not come back within {budget:?}")]
    EndpointAbsent {
        /// How long it was waited for.
        budget: Duration,
    },
    /// The port did not come back under its old name, and several ports have its
    /// USB ids.
    #[error("the port did not come back, and it can be any of {}", paths.join(", "))]
    Ambiguous {
        /// The paths of these ports.
        paths: Vec<String>,
    },
    /// The connection could not be opened.
    #[error("the port was not opened: {0}")]
    Open(#[source] TransportError),
    /// A command was not answered, or not as it should be.
    #[error(transparent)]
    Cat(#[from] Error),
    /// Another radio answered, or its firmware is another one.
    #[error("{actual} answered, not {expected}")]
    IdentityMismatch {
        /// The radio that was expected.
        expected: Identity,
        /// The radio that answered.
        actual: Identity,
    },
    /// DV Gateway Mode is not what was expected.
    #[error("DV Gateway Mode is {actual}, not {required}")]
    GatewayMismatch {
        /// What was expected.
        required: DvGatewayMode,
        /// What the radio reports.
        actual: DvGatewayMode,
    },
    /// The connection was not closed properly. [`ConnectionAttempt::close`] has the
    /// reason.
    #[error("the port was not closed properly")]
    Close,
    /// Too little time was left for another attempt.
    #[error("no time was left to ask the radio")]
    BudgetExhausted,
    /// The port did not stay for as long as it has to.
    #[error("the port did not stay for {quiet:?} within {budget:?}")]
    Unsettled {
        /// How long it has to stay without a break.
        quiet: Duration,
        /// How long it was waited for.
        budget: Duration,
    },
}

/// How one connection ended.
#[derive(Debug)]
pub enum ReadinessOutcome {
    /// Everything was as expected, and the connection is closed.
    Matched,
    /// The caller stopped it, and the connection is closed.
    Cancelled,
    /// The first thing that failed.
    Failed(ReadinessError),
}

impl ReadinessOutcome {
    /// Whether everything was as expected.
    #[must_use]
    pub const fn is_matched(&self) -> bool {
        matches!(self, Self::Matched)
    }
}

/// One attempt of [`verify_readiness`](super::verify_readiness).
#[derive(Debug)]
pub struct ReadinessAttempt {
    /// What it saw while it looked for the port. Empty for a paired radio, which has
    /// none.
    pub enumerations: Vec<Enumeration>,
    /// The connection, if the port came back in time.
    pub connection: Option<ConnectionAttempt>,
    /// How it ended.
    pub outcome: ReadinessOutcome,
}

impl ReadinessAttempt {
    pub(super) const fn pending() -> Self {
        Self {
            enumerations: Vec::new(),
            connection: None,
            outcome: ReadinessOutcome::Cancelled,
        }
    }

    /// Whether the connection is not open any more.
    #[must_use]
    pub fn released(&self) -> bool {
        self.connection
            .as_ref()
            .is_none_or(ConnectionAttempt::released)
    }

    /// Whether another attempt can end differently.
    ///
    /// While the radio starts, its port can be there and not open, give no answer or
    /// a part of one, and go away again. An answer that says which radio is there and
    /// in which mode is final, and so is a failure of the host.
    pub(super) const fn can_be_repeated(&self) -> bool {
        match &self.outcome {
            ReadinessOutcome::Failed(error) => {
                let host_failed = matches!(
                    &self.connection,
                    Some(ConnectionAttempt {
                        close: Some(Err(CloseFailure::Host(_))),
                        ..
                    })
                );
                let is_final = matches!(
                    error,
                    ReadinessError::Enumeration(_)
                        | ReadinessError::EndpointAbsent { .. }
                        | ReadinessError::Ambiguous { .. }
                        | ReadinessError::Open(TransportError::BluetoothUnsupported)
                        | ReadinessError::IdentityMismatch { .. }
                        | ReadinessError::GatewayMismatch { .. }
                        | ReadinessError::BudgetExhausted
                );
                !host_failed && !is_final
            }
            ReadinessOutcome::Matched | ReadinessOutcome::Cancelled => false,
        }
    }
}

/// How [`verify_readiness`](super::verify_readiness) ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadinessEnding {
    /// The radio answered as expected.
    Matched,
    /// The caller stopped it.
    Cancelled,
    /// The last attempt failed, and trying again would not help. Its outcome has
    /// the reason.
    Failed,
    /// No attempt was answered as expected, and too little of
    /// [`READINESS_BUDGET`](super::READINESS_BUDGET) is left for another one.
    BudgetExhausted,
}

/// What [`verify_readiness`](super::verify_readiness) has done.
#[derive(Debug)]
pub struct ReadinessReport {
    /// Its attempts, in order.
    pub attempts: Vec<ReadinessAttempt>,
    /// How it ended.
    pub ending: ReadinessEnding,
    /// How long it took after the first wait, which is [`SETTLE`](super::SETTLE), or
    /// [`BLUETOOTH_SETTLE`](super::BLUETOOTH_SETTLE) over Bluetooth.
    pub elapsed: Duration,
}

impl ReadinessReport {
    /// Whether the radio answered as expected.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.ending == ReadinessEnding::Matched
    }

    /// Where the radio answered as expected. The path of a port can be another one
    /// than before.
    #[must_use]
    pub fn endpoint(&self) -> Option<&Endpoint> {
        if !self.succeeded() {
            return None;
        }
        let connection = self.attempts.last()?.connection.as_ref()?;
        Some(&connection.endpoint)
    }

    /// Why the last attempt failed.
    #[must_use]
    pub fn last_error(&self) -> Option<&ReadinessError> {
        match &self.attempts.last()?.outcome {
            ReadinessOutcome::Failed(error) => Some(error),
            ReadinessOutcome::Matched | ReadinessOutcome::Cancelled => None,
        }
    }

    /// Whether every connection that was opened is closed.
    #[must_use]
    pub fn released(&self) -> bool {
        self.attempts.iter().all(ReadinessAttempt::released)
    }
}

/// What [`observe_control`](super::observe_control) has read.
#[derive(Debug)]
pub struct ObservationReport {
    /// Where it looked.
    pub endpoint: Endpoint,
    /// The connection, unless the caller stopped it before that.
    pub connection: Option<ConnectionAttempt>,
    /// How it ended.
    pub outcome: ReadinessOutcome,
}

impl ObservationReport {
    /// Whether both were read and are as expected, and the connection is closed.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.outcome.is_matched()
            && self.connection.as_ref().is_some_and(|connection| {
                connection.released()
                    && connection.identity.is_some()
                    && connection.gateway.is_some()
            })
    }

    /// Whether the connection is not open any more.
    #[must_use]
    pub fn released(&self) -> bool {
        self.connection
            .as_ref()
            .is_none_or(ConnectionAttempt::released)
    }

    /// The radio and its DV Gateway Mode, if [`Self::succeeded`].
    #[must_use]
    pub fn observed(&self) -> Option<(&Identity, DvGatewayMode)> {
        if !self.succeeded() {
            return None;
        }
        let connection = self.connection.as_ref()?;
        Some((connection.identity.as_ref()?, connection.gateway?))
    }
}

/// How [`await_settled`](super::await_settled) ended.
#[derive(Debug)]
pub enum SettleOutcome {
    /// The port stayed for [`SETTLE_QUIET`](super::SETTLE_QUIET).
    Settled,
    /// The port is not the panel's. Only that one needs the wait.
    NotRequired,
    /// The caller stopped it.
    Cancelled,
    /// The port did not stay, or the ports could not be listed.
    Failed(ReadinessError),
}

/// What [`await_settled`](super::await_settled) has seen.
#[derive(Debug)]
pub struct SettleReport {
    /// The port. When it has settled, its path can be another one than before.
    pub endpoint: SerialCandidate,
    /// The ports, each time it looked.
    pub enumerations: Vec<Enumeration>,
    /// How it ended.
    pub outcome: SettleOutcome,
    /// How long it took.
    pub elapsed: Duration,
}

impl SettleReport {
    /// Whether a programming session can begin.
    #[must_use]
    pub const fn settled(&self) -> bool {
        matches!(
            self.outcome,
            SettleOutcome::Settled | SettleOutcome::NotRequired
        )
    }
}
