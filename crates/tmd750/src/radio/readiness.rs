//! Waiting until the radio answers.
//!
//! After a programming session the radio starts again. [`verify_readiness`]
//! waits for it, and [`await_settled`] waits before the next session until the
//! panel's USB port is steady. [`observe_control`] asks once which radio is
//! there:
//!
//! ```rust,no_run
//! use std::sync::atomic::AtomicBool;
//!
//! use kenwood_tmd750::radio::readiness::{Expectation, SystemControlHost, observe_control};
//! use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate};
//!
//! async fn look(port: &SerialCandidate) {
//!     let mut host = SystemControlHost::new();
//!     let stop = AtomicBool::new(false);
//!     let any = Expectation::default();
//!     let report = observe_control(&mut host, port, DEFAULT_BAUD, any, &stop).await;
//!     match report.observed() {
//!         Some((radio, gateway)) => println!("{radio}, DV Gateway Mode: {gateway}"),
//!         None => println!("{:?}", report.outcome),
//!     }
//! }
//! ```
//!
//! A [`ControlHost`] opens and closes the ports. [`UsbRadio`](crate::UsbRadio)
//! does all of this by itself.
//!
//! # After a programming session
//!
//! On firmware 1.02 the radio answers commands again 10 to 13 seconds after the
//! end of the session.
//!
//! - The main unit's USB port goes away and is back at about that time.
//! - The panel's USB port can be back within a few seconds. It then gives no
//!   answers until the radio is ready, and can go away once more a few seconds
//!   after the first answer. A programming session on a connection from before
//!   that fails with the error `ENXIO` of the operating system.
//!
//! The times and attempts of this module are chosen for this.

use std::future::Future;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kenwood_transport::{Transport, TransportError};

use super::{Identity, Radio};
use crate::error::Error;
use crate::transport::reenumeration::{
    Reenumeration, ReenumerationRejection, are_aliases, select_pinned,
};
use crate::transport::{SerialCandidate, SerialTransport, UsbRole, discover_serial, open_serial};
use crate::types::DvGatewayMode;

#[cfg(test)]
mod tests;

/// How long [`verify_readiness`] waits before it looks for the port.
pub const SETTLE: Duration = Duration::from_secs(2);
/// How often [`verify_readiness`] looks for the port while that is away.
pub const ENUMERATION_INTERVAL: Duration = Duration::from_millis(250);
/// How long [`verify_readiness`] tries after [`SETTLE`].
pub const READINESS_BUDGET: Duration = Duration::from_secs(60);
/// How long [`verify_readiness`] waits between closing the port and opening it
/// again.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(2);
/// How many times [`verify_readiness`] opens the port at most.
///
/// An attempt without an answer takes 3.5 seconds with the wait after it. On
/// firmware 1.02 the panel's USB port has answered at the third or fourth
/// attempt after a programming session, and the main unit's at the first after
/// it came back.
pub const MAXIMUM_OPEN_ATTEMPTS: usize = 6;
/// How long sending a command may take, and then its reply.
pub const EXCHANGE_TIMEOUT: Duration = Duration::from_millis(1_500);
/// How long closing a connection may take.
pub const CLOSE_BUDGET: Duration = Duration::from_secs(2);
/// The longest time that one attempt of [`verify_readiness`] can take: `ID`,
/// `FV` and `TY`, and closing the port. With less time left, no attempt begins.
pub const ATTEMPT_ALLOWANCE: Duration = EXCHANGE_TIMEOUT
    .saturating_mul(6)
    .saturating_add(CLOSE_BUDGET);
/// [`ATTEMPT_ALLOWANCE`] for an attempt that also sends `GW`.
pub const GATEWAY_ATTEMPT_ALLOWANCE: Duration = EXCHANGE_TIMEOUT
    .saturating_mul(8)
    .saturating_add(CLOSE_BUDGET);
/// How long the panel's USB port has to stay without a break before
/// [`await_settled`] returns.
pub const SETTLE_QUIET: Duration = Duration::from_secs(10);
/// How often [`await_settled`] looks for the port.
pub const SETTLE_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// How long [`await_settled`] waits at most.
pub const SETTLE_BUDGET: Duration = Duration::from_secs(60);

/// What the next connection is for. [`ControlHost::stage`] gets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControlStage {
    /// Commands in normal operation, as
    /// [`UsbRadio::connect`](crate::UsbRadio::connect) sends them.
    Commands,
    /// A programming session, with the wait for a steady port before it.
    Programming,
    /// Waiting until the radio answers after that session.
    ReadinessAfterProgramming,
    /// Reading the identity and DV Gateway Mode before Reflector Terminal is
    /// entered.
    Preflight,
    /// Writing the settings of Reflector Terminal while Terminal Mode is on
    /// already.
    ActiveEntry,
    /// Waiting until the radio answers and the port is steady, before the old
    /// settings are put back.
    ReadinessBeforeRestore,
    /// Putting the old settings back.
    Restore,
    /// Waiting until the radio answers with the old DV Gateway Mode.
    ReadinessAfterRestore,
}

/// Why a connection was not closed properly.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CloseFailure {
    /// Closing took too long. The connection was dropped.
    #[error("connection close exceeded its {budget:?} budget")]
    Timeout {
        /// How long it was allowed to take.
        budget: Duration,
    },
    /// Closing failed.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// The connection is closed, but the host could not finish its own work on it,
    /// such as writing a file.
    #[error("host release failed: {0}")]
    Host(#[source] Box<dyn std::error::Error + Send + Sync>),
}

/// Finds, opens and closes the port for commands, and keeps the time.
///
/// The functions of this module, of [`session`](super::session) and of
/// [`terminal`](super::terminal) send the commands. A host gives them the port.
/// Each connection from [`Self::open`] comes back through [`Self::close`].
///
/// [`SystemControlHost`] uses the ports of this computer. Write your own to
/// record what goes over a port, or for tests.
pub trait ControlHost {
    /// The connection. It is not opened again after it has ended; a new one is.
    type Connection: Transport;

    /// List the serial ports without opening one.
    ///
    /// # Errors
    ///
    /// Return why they could not be listed. The wait for the port ends then.
    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError>;

    /// Open the port `endpoint` at `baud`. Send nothing.
    ///
    /// # Errors
    ///
    /// Return why it could not be opened. It is not tried again.
    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        baud: NonZeroU32,
    ) -> Result<Self::Connection, TransportError>;

    /// The time since a fixed moment, from a clock that is never set back.
    fn now(&self) -> Duration;

    /// Wait for `duration`. Send nothing meanwhile.
    fn wait(&mut self, duration: Duration) -> impl Future<Output = ()> + Send {
        tokio::time::sleep(duration)
    }

    /// Close and drop `connection`, and finish the host's own work on it.
    ///
    /// This closes it within [`CLOSE_BUDGET`], unless the host does something else.
    ///
    /// # Errors
    ///
    /// Return why it was not closed, or what else failed. It has to be dropped in
    /// every case.
    fn close(
        &mut self,
        connection: Self::Connection,
    ) -> impl Future<Output = Result<(), CloseFailure>> + Send {
        close_within(connection, CLOSE_BUDGET)
    }

    /// Learn what the next connection is for. This comes before anything is done
    /// for it.
    ///
    /// It does nothing unless the host does, for example to begin a new record.
    fn stage(&mut self, _stage: ControlStage) {}
}

/// Close `connection` within `budget`, and drop it in every case.
///
/// # Errors
///
/// Returns [`CloseFailure::Timeout`] when it took longer, and
/// [`CloseFailure::Transport`] when it failed.
pub async fn close_within<T: Transport>(
    mut connection: T,
    budget: Duration,
) -> Result<(), CloseFailure> {
    let result = tokio::time::timeout(budget, connection.close())
        .await
        .map_err(|_elapsed| CloseFailure::Timeout { budget })?
        .map_err(CloseFailure::Transport);
    drop(connection);
    result
}

/// A [`ControlHost`] with the serial ports of this computer.
#[derive(Debug)]
pub struct SystemControlHost {
    started: Instant,
}

impl SystemControlHost {
    /// A host whose clock starts now.
    #[must_use]
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Default for SystemControlHost {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlHost for SystemControlHost {
    type Connection = SerialTransport;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        discover_serial()
    }

    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        baud: NonZeroU32,
    ) -> Result<Self::Connection, TransportError> {
        open_serial(&endpoint.path, baud)
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }
}

/// What [`observe_control`] has to find.
#[derive(Debug, Clone, Copy, Default)]
pub struct Expectation<'a> {
    /// The radio. With `None`, any is right.
    pub identity: Option<&'a Identity>,
    /// DV Gateway Mode. With `None`, any is right.
    pub gateway: Option<DvGatewayMode>,
}

/// The ports at one moment of a wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enumeration {
    /// The time since the wait began, for [`verify_readiness`] without [`SETTLE`].
    pub elapsed: Duration,
    /// The ports of a TM-D750, and the port that is waited for, under all their
    /// names.
    pub candidates: Vec<SerialCandidate>,
}

/// One connection, and what was read on it.
#[derive(Debug)]
pub struct ConnectionAttempt {
    /// The port.
    pub endpoint: SerialCandidate,
    /// Whether it was opened. If not, the outcome beside this has the reason.
    pub opened: bool,
    /// The radio that answered, whether or not it is the right one.
    pub identity: Option<Identity>,
    /// Its DV Gateway Mode, whether or not it is the right one.
    pub gateway: Option<DvGatewayMode>,
    /// Whether the port was closed properly, if it was opened.
    pub close: Option<Result<(), CloseFailure>>,
}

impl ConnectionAttempt {
    fn unopened(endpoint: &SerialCandidate) -> Self {
        Self {
            endpoint: endpoint.clone(),
            opened: false,
            identity: None,
            gateway: None,
            close: None,
        }
    }

    /// Whether the port is not open any more.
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
    #[error("serial enumeration failed: {0}")]
    Enumeration(#[source] TransportError),
    /// The port did not come back.
    #[error("the pinned endpoint did not return within {budget:?}")]
    EndpointAbsent {
        /// How long it was waited for.
        budget: Duration,
    },
    /// The port has changed, or it is not clear which one it is.
    #[error(transparent)]
    Reenumeration(#[from] ReenumerationRejection),
    /// The port could not be opened.
    #[error("open failed: {0}")]
    Open(#[source] TransportError),
    /// A command was not answered, or not as it should be.
    #[error(transparent)]
    Cat(#[from] Error),
    /// Another radio answered, or its firmware is another one.
    #[error("fresh identity {actual} differs from the required {expected}")]
    IdentityMismatch {
        /// The radio that was expected.
        expected: Identity,
        /// The radio that answered.
        actual: Identity,
    },
    /// DV Gateway Mode is not what was expected.
    #[error("fresh Gateway state is {actual}; required {required}")]
    GatewayMismatch {
        /// What was expected.
        required: DvGatewayMode,
        /// What the radio reports.
        actual: DvGatewayMode,
    },
    /// The port was not closed properly. [`ConnectionAttempt::close`] has the
    /// reason.
    #[error("the connection was not confirmed closed")]
    Close,
    /// Too little time was left for another attempt.
    #[error("the readiness budget cannot cover another identity attempt and close")]
    BudgetExhausted,
    /// The port did not stay for as long as it has to.
    #[error("the pinned endpoint was not enumerated continuously for {quiet:?} within {budget:?}")]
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
    /// Everything was as expected, and the port is closed.
    Matched,
    /// The caller stopped it, and the port is closed.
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

/// Whether another attempt may follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryAdmission {
    /// Yes: the radio sent nothing at all, and the port is closed.
    SilentIdentityTimeout,
    /// No.
    Terminal,
}

/// One attempt of [`verify_readiness`].
#[derive(Debug)]
pub struct ReadinessAttempt {
    /// What it saw while it looked for the port.
    pub enumerations: Vec<Enumeration>,
    /// The connection, if the port came back in time.
    pub connection: Option<ConnectionAttempt>,
    /// How it ended.
    pub outcome: ReadinessOutcome,
    /// Whether another attempt could follow.
    pub retry: RetryAdmission,
}

impl ReadinessAttempt {
    const fn pending() -> Self {
        Self {
            enumerations: Vec::new(),
            connection: None,
            outcome: ReadinessOutcome::Cancelled,
            retry: RetryAdmission::Terminal,
        }
    }

    /// Whether the port is not open any more.
    #[must_use]
    pub fn released(&self) -> bool {
        self.connection
            .as_ref()
            .is_none_or(ConnectionAttempt::released)
    }
}

/// How [`verify_readiness`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadinessEnding {
    /// The radio answered as expected.
    Matched,
    /// The caller stopped it.
    Cancelled,
    /// The last attempt failed, and trying again would not help. Its outcome has
    /// the reason.
    Failed,
    /// The radio did not answer in [`MAXIMUM_OPEN_ATTEMPTS`] attempts.
    AttemptCapExhausted,
    /// The radio did not answer, and too little of [`READINESS_BUDGET`] is left for
    /// another attempt.
    BudgetExhausted,
}

/// What [`verify_readiness`] has done.
#[derive(Debug)]
pub struct ReadinessReport {
    /// Its attempts, in order.
    pub attempts: Vec<ReadinessAttempt>,
    /// How it ended.
    pub ending: ReadinessEnding,
    /// How long it took after [`SETTLE`].
    pub elapsed: Duration,
}

impl ReadinessReport {
    /// Whether the radio answered as expected.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.ending == ReadinessEnding::Matched
    }

    /// Whether every port that was opened is closed.
    #[must_use]
    pub fn released(&self) -> bool {
        self.attempts.iter().all(ReadinessAttempt::released)
    }
}

/// What [`observe_control`] has read.
#[derive(Debug)]
pub struct ObservationReport {
    /// The port.
    pub endpoint: SerialCandidate,
    /// The connection, unless the caller stopped it before that.
    pub connection: Option<ConnectionAttempt>,
    /// How it ended.
    pub outcome: ReadinessOutcome,
}

impl ObservationReport {
    /// Whether both were read and are as expected, and the port is closed.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.outcome.is_matched()
            && self.connection.as_ref().is_some_and(|connection| {
                connection.released()
                    && connection.identity.is_some()
                    && connection.gateway.is_some()
            })
    }

    /// Whether the port is not open any more.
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

/// How [`await_settled`] ended.
#[derive(Debug)]
pub enum SettleOutcome {
    /// The port stayed for [`SETTLE_QUIET`].
    Settled,
    /// The port is not the panel's. Only that one needs the wait.
    NotRequired,
    /// The caller stopped it.
    Cancelled,
    /// The port did not stay, has changed, or the ports could not be listed.
    Failed(ReadinessError),
}

/// What [`await_settled`] has seen.
#[derive(Debug)]
pub struct SettleReport {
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

/// Wait until the panel's USB port has stayed for [`SETTLE_QUIET`].
///
/// Do this before a programming session on that port. For every other port it
/// returns [`SettleOutcome::NotRequired`] at once.
pub async fn await_settled<C: ControlHost>(
    host: &mut C,
    endpoint: &SerialCandidate,
    cancelled: &AtomicBool,
) -> SettleReport {
    if endpoint.usb_role() == Some(UsbRole::OperationPanel) {
        await_continuous_enumeration(host, endpoint, cancelled).await
    } else {
        SettleReport {
            enumerations: Vec::new(),
            outcome: SettleOutcome::NotRequired,
            elapsed: Duration::ZERO,
        }
    }
}

/// Wait until `endpoint`, whichever port of the radio it is, has stayed for
/// [`SETTLE_QUIET`].
///
/// It looks for the port every [`SETTLE_POLL_INTERVAL`] for at most
/// [`SETTLE_BUDGET`], and opens nothing. When the port is away, the time begins
/// anew. `cancelled` is read each time before it looks.
pub async fn await_continuous_enumeration<C: ControlHost>(
    host: &mut C,
    endpoint: &SerialCandidate,
    cancelled: &AtomicBool,
) -> SettleReport {
    let mut report = SettleReport {
        enumerations: Vec::new(),
        outcome: SettleOutcome::Cancelled,
        elapsed: Duration::ZERO,
    };
    let started = host.now();
    let mut present_since = None;
    report.outcome = loop {
        if cancelled.load(Ordering::Relaxed) {
            break SettleOutcome::Cancelled;
        }
        let now = host.now();
        let elapsed = now.saturating_sub(started);
        if elapsed >= SETTLE_BUDGET {
            break SettleOutcome::Failed(ReadinessError::Unsettled {
                quiet: SETTLE_QUIET,
                budget: SETTLE_BUDGET,
            });
        }
        let candidates = match host.enumerate() {
            Ok(candidates) => candidates,
            Err(error) => break SettleOutcome::Failed(ReadinessError::Enumeration(error)),
        };
        report.enumerations.push(Enumeration {
            elapsed,
            candidates: relevant_candidates(endpoint, &candidates),
        });
        match select_pinned(endpoint, &candidates) {
            Reenumeration::Ready(_) => {
                let since = *present_since.get_or_insert(now);
                if now.saturating_sub(since) >= SETTLE_QUIET {
                    break SettleOutcome::Settled;
                }
            }
            Reenumeration::Absent => present_since = None,
            Reenumeration::Rejected(rejection) => break SettleOutcome::Failed(rejection.into()),
        }
        host.wait(SETTLE_POLL_INTERVAL).await;
    };
    report.elapsed = host.now().saturating_sub(started);
    report
}

/// Ask which radio is on the port `endpoint`, and for its DV Gateway Mode.
///
/// It opens the port once, without waiting for it, sends `ID`, `FV`, `TY` and
/// `GW`, and closes the port. Set `cancelled` to stop it between these steps.
/// Do not drop the future: the port would not be closed properly.
pub async fn observe_control<C: ControlHost>(
    host: &mut C,
    endpoint: &SerialCandidate,
    baud: NonZeroU32,
    expected: Expectation<'_>,
    cancelled: &AtomicBool,
) -> ObservationReport {
    if cancelled.load(Ordering::Relaxed) {
        return ObservationReport {
            endpoint: endpoint.clone(),
            connection: None,
            outcome: ReadinessOutcome::Cancelled,
        };
    }
    let observed = run_connection(
        host,
        endpoint,
        baud,
        Query {
            expected,
            gateway: true,
            dispatch_deadline: None,
        },
        cancelled,
    )
    .await;
    ObservationReport {
        endpoint: endpoint.clone(),
        connection: Some(observed.connection),
        outcome: observed.outcome,
    }
}

/// Wait until the radio answers after a programming session.
///
/// Call this when the radio has acknowledged the end of the session and the
/// connection is closed. It waits until the port `endpoint` is back, opens it
/// and asks which radio it is. With a `gateway`, the radio also has to report
/// that DV Gateway Mode.
///
/// If the radio sends nothing at all, it closes the port and tries again, up to
/// [`MAXIMUM_OPEN_ATTEMPTS`] times within [`READINESS_BUDGET`]. Every other
/// failure ends it at once, such as a wrong answer or a port that cannot be
/// opened. Set `cancelled` to stop it; the port is closed first.
///
/// It sends `ID`, `FV` and `TY`, and `GW` with a `gateway`, and changes
/// nothing.
pub async fn verify_readiness<C: ControlHost>(
    host: &mut C,
    endpoint: &SerialCandidate,
    baud: NonZeroU32,
    expected: &Identity,
    gateway: Option<DvGatewayMode>,
    cancelled: &AtomicBool,
) -> ReadinessReport {
    let mut report = ReadinessReport {
        attempts: Vec::new(),
        ending: ReadinessEnding::Cancelled,
        elapsed: Duration::ZERO,
    };
    if cancelled.load(Ordering::Relaxed) {
        return report;
    }
    host.wait(SETTLE).await;
    let started = host.now();
    let deadline = started.saturating_add(READINESS_BUDGET);
    let query = Query {
        expected: Expectation {
            identity: Some(expected),
            gateway,
        },
        gateway: gateway.is_some(),
        dispatch_deadline: Some(deadline),
    };
    let allowance = query.allowance();
    loop {
        if cancelled.load(Ordering::Relaxed) {
            report.ending = ReadinessEnding::Cancelled;
            break;
        }
        let mut attempt = ReadinessAttempt::pending();
        if let Some(selected) =
            await_endpoint(host, endpoint, &mut attempt, cancelled, started).await
        {
            if can_dispatch(host.now(), deadline, allowance) {
                let observed = run_connection(host, &selected, baud, query, cancelled).await;
                if observed.silent_identity_timeout && observed.connection.released() {
                    attempt.retry = RetryAdmission::SilentIdentityTimeout;
                }
                attempt.connection = Some(observed.connection);
                attempt.outcome = observed.outcome;
            } else {
                attempt.outcome = ReadinessOutcome::Failed(ReadinessError::BudgetExhausted);
            }
        }
        let retry = attempt.retry == RetryAdmission::SilentIdentityTimeout;
        let ending = match attempt.outcome {
            ReadinessOutcome::Matched => ReadinessEnding::Matched,
            ReadinessOutcome::Cancelled => ReadinessEnding::Cancelled,
            ReadinessOutcome::Failed(_) => ReadinessEnding::Failed,
        };
        report.attempts.push(attempt);
        if !retry {
            report.ending = ending;
            break;
        }
        if cancelled.load(Ordering::Relaxed) {
            report.ending = ReadinessEnding::Cancelled;
            break;
        }
        if report.attempts.len() >= MAXIMUM_OPEN_ATTEMPTS {
            report.ending = ReadinessEnding::AttemptCapExhausted;
            break;
        }
        if deadline.saturating_sub(host.now()) < RETRY_INTERVAL.saturating_add(allowance) {
            report.ending = ReadinessEnding::BudgetExhausted;
            break;
        }
        host.wait(RETRY_INTERVAL).await;
    }
    report.elapsed = host.now().saturating_sub(started);
    report
}

/// Whether `allowance` is left between `now` and `deadline`.
const fn can_dispatch(now: Duration, deadline: Duration, allowance: Duration) -> bool {
    deadline.saturating_sub(now).as_nanos() >= allowance.as_nanos()
}

/// Wait until the port is back. `None` when it is not; `attempt` then has the
/// reason.
async fn await_endpoint<C: ControlHost>(
    host: &mut C,
    original: &SerialCandidate,
    attempt: &mut ReadinessAttempt,
    cancelled: &AtomicBool,
    started: Duration,
) -> Option<SerialCandidate> {
    loop {
        if cancelled.load(Ordering::Relaxed) {
            attempt.outcome = ReadinessOutcome::Cancelled;
            return None;
        }
        let elapsed = host.now().saturating_sub(started);
        if elapsed >= READINESS_BUDGET {
            attempt.outcome = ReadinessOutcome::Failed(ReadinessError::EndpointAbsent {
                budget: READINESS_BUDGET,
            });
            return None;
        }
        let candidates = match host.enumerate() {
            Ok(candidates) => candidates,
            Err(error) => {
                attempt.outcome = ReadinessOutcome::Failed(ReadinessError::Enumeration(error));
                return None;
            }
        };
        attempt.enumerations.push(Enumeration {
            elapsed,
            candidates: relevant_candidates(original, &candidates),
        });
        match select_pinned(original, &candidates) {
            Reenumeration::Ready(selected) => return Some(selected),
            Reenumeration::Absent => {
                let remaining = READINESS_BUDGET.saturating_sub(host.now().saturating_sub(started));
                host.wait(ENUMERATION_INTERVAL.min(remaining)).await;
            }
            Reenumeration::Rejected(rejection) => {
                attempt.outcome = ReadinessOutcome::Failed(rejection.into());
                return None;
            }
        }
    }
}

/// The ports of a TM-D750 and the port `original`, under all their names.
fn relevant_candidates(
    original: &SerialCandidate,
    candidates: &[SerialCandidate],
) -> Vec<SerialCandidate> {
    candidates
        .iter()
        .filter(|candidate| {
            candidate.is_tmd750()
                || are_aliases(candidate, original)
                || candidates
                    .iter()
                    .any(|known| known.is_tmd750() && are_aliases(candidate, known))
        })
        .cloned()
        .collect()
}

/// What to ask on one connection.
#[derive(Clone, Copy)]
struct Query<'a> {
    expected: Expectation<'a>,
    /// Whether to send `GW` when the radio is the right one.
    gateway: bool,
    /// When everything has to be done, if there is such a time.
    dispatch_deadline: Option<Duration>,
}

impl Query<'_> {
    /// The longest time that asking and closing can take.
    const fn allowance(&self) -> Duration {
        if self.gateway {
            GATEWAY_ATTEMPT_ALLOWANCE
        } else {
            ATTEMPT_ALLOWANCE
        }
    }
}

/// A connection that was used and closed.
struct Observed {
    connection: ConnectionAttempt,
    outcome: ReadinessOutcome,
    /// Whether `ID` was sent and not a single byte came back.
    silent_identity_timeout: bool,
}

/// Open the port, ask, and close it.
async fn run_connection<C: ControlHost>(
    host: &mut C,
    endpoint: &SerialCandidate,
    baud: NonZeroU32,
    query: Query<'_>,
    cancelled: &AtomicBool,
) -> Observed {
    let mut connection = ConnectionAttempt::unopened(endpoint);
    let transport = match host.open(endpoint, baud) {
        Ok(transport) => transport,
        Err(error) => {
            return Observed {
                connection,
                outcome: ReadinessOutcome::Failed(ReadinessError::Open(error)),
                silent_identity_timeout: false,
            };
        }
    };
    connection.opened = true;
    let mut radio = Radio::new(Counted::new(transport));
    radio.set_timeout(EXCHANGE_TIMEOUT);
    let queried = if query
        .dispatch_deadline
        .is_some_and(|deadline| !can_dispatch(host.now(), deadline, query.allowance()))
    {
        Queried {
            outcome: ReadinessOutcome::Failed(ReadinessError::BudgetExhausted),
            identity_timed_out: false,
        }
    } else {
        run_queries(&mut radio, query, cancelled, &mut connection).await
    };
    let counted = radio.into_transport();
    let silent = queried.identity_timed_out && counted.silent_first_exchange();
    let close = host.close(counted.into_inner()).await;
    let closed = close.is_ok();
    connection.close = Some(close);
    let outcome = match queried.outcome {
        ReadinessOutcome::Matched | ReadinessOutcome::Cancelled if !closed => {
            ReadinessOutcome::Failed(ReadinessError::Close)
        }
        ReadinessOutcome::Matched if cancelled.load(Ordering::Relaxed) => {
            ReadinessOutcome::Cancelled
        }
        outcome => outcome,
    };
    Observed {
        connection,
        outcome,
        silent_identity_timeout: silent && closed,
    }
}

/// What came of asking, before the port is closed.
struct Queried {
    outcome: ReadinessOutcome,
    identity_timed_out: bool,
}

/// Ask which radio it is, and for DV Gateway Mode if that is wanted.
async fn run_queries<T: Transport>(
    radio: &mut Radio<T>,
    query: Query<'_>,
    cancelled: &AtomicBool,
    connection: &mut ConnectionAttempt,
) -> Queried {
    if cancelled.load(Ordering::Relaxed) {
        return Queried {
            outcome: ReadinessOutcome::Cancelled,
            identity_timed_out: false,
        };
    }
    let identity = match radio.identify().await {
        Ok(identity) => identity,
        Err(error) => {
            let identity_timed_out = matches!(error, Error::Timeout { .. });
            return Queried {
                outcome: ReadinessOutcome::Failed(ReadinessError::Cat(error)),
                identity_timed_out,
            };
        }
    };
    connection.identity = Some(identity.clone());
    let mut outcome = ReadinessOutcome::Matched;
    if let Some(expected) = query.expected.identity
        && *expected != identity
    {
        outcome = ReadinessOutcome::Failed(ReadinessError::IdentityMismatch {
            expected: expected.clone(),
            actual: identity,
        });
    } else if query.gateway {
        outcome = read_gateway(radio, query.expected.gateway, cancelled, connection).await;
    }
    Queried {
        outcome,
        identity_timed_out: false,
    }
}

/// Send `GW` and compare the answer with `required`.
async fn read_gateway<T: Transport>(
    radio: &mut Radio<T>,
    required: Option<DvGatewayMode>,
    cancelled: &AtomicBool,
    connection: &mut ConnectionAttempt,
) -> ReadinessOutcome {
    if cancelled.load(Ordering::Relaxed) {
        return ReadinessOutcome::Cancelled;
    }
    match radio.get_dv_gateway_mode().await {
        Ok(actual) => {
            connection.gateway = Some(actual);
            match required {
                Some(required) if required != actual => {
                    ReadinessOutcome::Failed(ReadinessError::GatewayMismatch { required, actual })
                }
                _ => ReadinessOutcome::Matched,
            }
        }
        Err(error) => ReadinessOutcome::Failed(ReadinessError::Cat(error)),
    }
}

/// A connection that counts its writes and the bytes that it receives.
#[derive(Debug)]
struct Counted<T> {
    inner: T,
    writes_started: u64,
    writes_completed: u64,
    received_bytes: u64,
}

impl<T> Counted<T> {
    const fn new(inner: T) -> Self {
        Self {
            inner,
            writes_started: 0,
            writes_completed: 0,
            received_bytes: 0,
        }
    }

    /// Whether one command was sent and not a single byte came back.
    const fn silent_first_exchange(&self) -> bool {
        self.writes_started == 1 && self.writes_completed == 1 && self.received_bytes == 0
    }

    fn into_inner(self) -> T {
        self.inner
    }
}

impl<T: Transport> Transport for Counted<T> {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.writes_started = self.writes_started.saturating_add(1);
        self.inner.write(data).await?;
        self.writes_completed = self.writes_completed.saturating_add(1);
        Ok(())
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        let count = self.inner.read(buffer).await?;
        self.received_bytes = self
            .received_bytes
            .saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
        Ok(count)
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.inner.close().await
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        self.inner.set_baud_rate(baud)
    }
}
