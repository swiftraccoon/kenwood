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
//! use kenwood_tmd750::transport::{DEFAULT_BAUD, Endpoint};
//!
//! async fn look(place: &Endpoint) {
//!     let mut host = SystemControlHost::new();
//!     let stop = AtomicBool::new(false);
//!     let any = Expectation::default();
//!     let report = observe_control(&mut host, place, DEFAULT_BAUD, any, &stop).await;
//!     match report.observed() {
//!         Some((radio, gateway)) => println!("{radio}, DV Gateway Mode: {gateway}"),
//!         None => println!("{:?}", report.outcome),
//!     }
//! }
//! ```
//!
//! A [`ControlHost`] opens and closes the connections.
//! [`TmD750`](crate::TmD750) does all of this by itself.
//!
//! # After a programming session
//!
//! On firmware 1.02 and 1.03 the radio answers commands over USB again 10 to 13
//! seconds after the end of the session, and 13 to 16 seconds after one that changed
//! DV Gateway Mode (Menu 650).
//!
//! - The main unit's USB port goes away and is back at about that time.
//! - The panel's USB port can be back within a few seconds. It then gives no
//!   answers until the radio is ready, and can go away once more a few seconds
//!   after the first answer. A programming session on a connection from before
//!   that fails with the error `ENXIO` of the operating system.
//! - Over Bluetooth, a connection can take until about 27 seconds after the end of
//!   the session, and the radio can hold the first answer back for some seconds
//!   more.
//!
//! The times of this module are chosen for this.

use std::num::NonZeroU32;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kenwood_transport::Transport;

use super::{Identity, Radio, bluetooth_first_reply_timeout_after_exit};
use crate::transport::reenumeration::{Reenumeration, select_pinned};
use crate::transport::{Endpoint, SerialCandidate};
use crate::types::DvGatewayMode;

pub use host::{CloseFailure, ControlHost, ControlStage, SystemControlHost, close_within};
pub use report::{
    ConnectionAttempt, Enumeration, ObservationReport, ReadinessAttempt, ReadinessEnding,
    ReadinessError, ReadinessOutcome, ReadinessReport, SettleOutcome, SettleReport,
};
pub use settle::{await_continuous_enumeration, await_settled};

mod host;
mod report;
mod settle;
#[cfg(test)]
mod tests;

/// How long [`verify_readiness`] waits before it looks for the port.
pub const SETTLE: Duration = Duration::from_secs(2);
/// How long [`verify_readiness`] waits before it connects over Bluetooth.
pub const BLUETOOTH_SETTLE: Duration = Duration::from_secs(5);
/// How often [`verify_readiness`] looks for the port while that is away.
pub const ENUMERATION_INTERVAL: Duration = Duration::from_millis(250);
/// How long [`verify_readiness`] tries after the first wait. Over Bluetooth, its last
/// attempt begins within this time and can end about 40 seconds later.
pub const READINESS_BUDGET: Duration = Duration::from_secs(60);
/// How long [`verify_readiness`] waits between closing a connection and opening the
/// next. An attempt without an answer over USB takes 3.5 seconds with this wait.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(2);
/// How long sending a command over USB may take, and then its reply.
pub const EXCHANGE_TIMEOUT: Duration = Duration::from_millis(1_500);
/// How long closing a connection may take.
pub const CLOSE_BUDGET: Duration = Duration::from_secs(2);
/// The longest time that one attempt of [`verify_readiness`] over USB can take:
/// `ID`, `FV` and `TY`, and closing the port. With less time left, no attempt begins.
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

/// How often a wait on a connection looks whether it was stopped.
const STOP_INTERVAL: Duration = Duration::from_millis(250);

/// How long to wait before the first attempt after a restart of the radio.
pub(crate) const fn settle_time(endpoint: &Endpoint) -> Duration {
    if endpoint.uses_bluetooth() {
        BLUETOOTH_SETTLE
    } else {
        SETTLE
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

/// Ask which radio is at `endpoint`, and for its DV Gateway Mode.
///
/// It connects once, without waiting for a port, sends `ID`, `FV`, `TY` and `GW`,
/// and closes the connection. Set `cancelled` to stop it. Do not drop the future: the
/// connection would not be closed properly.
pub async fn observe_control<C: ControlHost>(
    host: &mut C,
    endpoint: &Endpoint,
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
    let query = Query {
        expected,
        gateway: true,
        wait: None,
    };
    let (connection, outcome) = run_connection(host, endpoint, baud, query, cancelled).await;
    ObservationReport {
        endpoint: endpoint.clone(),
        connection: Some(connection),
        outcome,
    }
}

/// Wait until the radio answers after a programming session.
///
/// Call this when the radio has acknowledged the end of the session and the
/// connection is closed. It waits until the port at `endpoint` is back, opens it
/// and asks which radio it is; over Bluetooth it connects anew. With a `gateway`,
/// the radio also has to report that DV Gateway Mode.
/// [`ReadinessReport::endpoint`] is where the radio answered, because the path of a
/// port can be another one than before.
///
/// While the radio starts, the port can be there and not open, give no answer,
/// or go away again. After every such failure it closes the connection and tries
/// again for up to [`READINESS_BUDGET`]. The answer of another radio or another DV
/// Gateway Mode ends it at once, and so does a failure of the host to list the
/// ports or to finish its work on a connection. Set `cancelled` to stop it; the
/// connection is closed first.
///
/// It sends `ID`, `FV` and `TY`, and `GW` with a `gateway`, and changes
/// nothing.
pub async fn verify_readiness<C: ControlHost>(
    host: &mut C,
    endpoint: &Endpoint,
    baud: NonZeroU32,
    expected: &Identity,
    gateway: Option<DvGatewayMode>,
    cancelled: &AtomicBool,
) -> ReadinessReport {
    let answer = Answer {
        first_wait: settle_time(endpoint),
        budget: READINESS_BUDGET,
        expected: Expectation {
            identity: Some(expected),
            gateway,
        },
    };
    await_answer(host, endpoint, baud, answer, cancelled).await
}

/// The answer that [`await_answer`] waits for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Answer<'a> {
    /// How long it waits before it looks for the port.
    pub(crate) first_wait: Duration,
    /// How long it tries after that.
    pub(crate) budget: Duration,
    /// What the radio has to report.
    pub(crate) expected: Expectation<'a>,
}

/// [`verify_readiness`] with other times, for any radio when none is expected.
pub(crate) async fn await_answer<C: ControlHost>(
    host: &mut C,
    endpoint: &Endpoint,
    baud: NonZeroU32,
    answer: Answer<'_>,
    cancelled: &AtomicBool,
) -> ReadinessReport {
    let Answer {
        first_wait,
        budget,
        expected,
    } = answer;
    let mut report = ReadinessReport {
        attempts: Vec::new(),
        ending: ReadinessEnding::Cancelled,
        elapsed: Duration::ZERO,
    };
    if cancelled.load(Ordering::Relaxed) {
        return report;
    }
    let began = host.now();
    if !first_wait.is_zero() {
        host.wait(first_wait).await;
    }
    let started = host.now();
    let deadline = started.saturating_add(budget);
    let query = Query {
        expected,
        gateway: expected.gateway.is_some(),
        wait: Some(Wait { began, deadline }),
    };
    let allowance = query.allowance(endpoint);
    report.ending = loop {
        if cancelled.load(Ordering::Relaxed) {
            break ReadinessEnding::Cancelled;
        }
        let mut attempt = ReadinessAttempt::pending();
        let limits = (started, budget);
        if let Some(selected) =
            await_endpoint(host, endpoint, &mut attempt, cancelled, limits).await
        {
            if can_dispatch(host.now(), deadline, allowance) {
                let (connection, outcome) =
                    run_connection(host, &selected, baud, query, cancelled).await;
                attempt.connection = Some(connection);
                attempt.outcome = outcome;
            } else {
                attempt.outcome = ReadinessOutcome::Failed(ReadinessError::BudgetExhausted);
            }
        }
        let ending = match attempt.outcome {
            ReadinessOutcome::Matched => ReadinessEnding::Matched,
            ReadinessOutcome::Cancelled => ReadinessEnding::Cancelled,
            ReadinessOutcome::Failed(_) => ReadinessEnding::Failed,
        };
        let can_be_repeated = attempt.can_be_repeated();
        report.attempts.push(attempt);
        if !can_be_repeated {
            break ending;
        }
        if cancelled.load(Ordering::Relaxed) {
            break ReadinessEnding::Cancelled;
        }
        if deadline.saturating_sub(host.now()) < RETRY_INTERVAL.saturating_add(allowance) {
            break ReadinessEnding::BudgetExhausted;
        }
        host.wait(RETRY_INTERVAL).await;
    };
    report.elapsed = host.now().saturating_sub(started);
    report
}

/// Whether `allowance` is left between `now` and `deadline`.
const fn can_dispatch(now: Duration, deadline: Duration, allowance: Duration) -> bool {
    deadline.saturating_sub(now).as_nanos() >= allowance.as_nanos()
}

/// Wait until the port is back, from `started` for at most `budget`. `None` when
/// it is not; `attempt` then has the reason. A paired radio has no port to wait for.
async fn await_endpoint<C: ControlHost>(
    host: &mut C,
    endpoint: &Endpoint,
    attempt: &mut ReadinessAttempt,
    cancelled: &AtomicBool,
    (started, budget): (Duration, Duration),
) -> Option<Endpoint> {
    let Some(original) = endpoint.serial() else {
        return Some(endpoint.clone());
    };
    let mut several = None;
    loop {
        if cancelled.load(Ordering::Relaxed) {
            attempt.outcome = ReadinessOutcome::Cancelled;
            return None;
        }
        let elapsed = host.now().saturating_sub(started);
        if elapsed >= budget {
            let absent = ReadinessError::EndpointAbsent { budget };
            attempt.outcome = ReadinessOutcome::Failed(
                several.map_or(absent, |paths| ReadinessError::Ambiguous { paths }),
            );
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
        several = match select_pinned(original, &candidates) {
            Reenumeration::Ready(selected) => return Some(selected.into()),
            Reenumeration::Absent => None,
            Reenumeration::Ambiguous { paths } => Some(paths),
        };
        let remaining = budget.saturating_sub(host.now().saturating_sub(started));
        host.wait(ENUMERATION_INTERVAL.min(remaining)).await;
    }
}

/// The ports of a TM-D750 and the port with the path of `original`.
fn relevant_candidates(
    original: &SerialCandidate,
    candidates: &[SerialCandidate],
) -> Vec<SerialCandidate> {
    candidates
        .iter()
        .filter(|candidate| candidate.is_tmd750() || candidate.path == original.path)
        .cloned()
        .collect()
}

/// What to ask on one connection.
#[derive(Clone, Copy)]
struct Query<'a> {
    expected: Expectation<'a>,
    /// Whether to send `GW` when the radio is the right one.
    gateway: bool,
    /// The wait that this connection is a part of.
    wait: Option<Wait>,
}

/// When a wait for a radio that starts began, and when it ends.
#[derive(Clone, Copy)]
struct Wait {
    began: Duration,
    deadline: Duration,
}

impl Query<'_> {
    /// The time that has to be left before the end of the wait for asking and closing.
    /// Over Bluetooth, where the radio alone can take half a minute, this is none.
    const fn allowance(&self, endpoint: &Endpoint) -> Duration {
        if endpoint.uses_bluetooth() {
            Duration::ZERO
        } else if self.gateway {
            GATEWAY_ATTEMPT_ALLOWANCE
        } else {
            ATTEMPT_ALLOWANCE
        }
    }
}

/// Wait for `work`, or until `cancelled` is set, which drops it. `None` then.
pub(crate) async fn unless_cancelled<T>(
    work: impl Future<Output = T>,
    cancelled: &AtomicBool,
) -> Option<T> {
    let mut work = pin!(work);
    loop {
        match tokio::time::timeout(STOP_INTERVAL, &mut work).await {
            Ok(done) => return Some(done),
            Err(_elapsed) if cancelled.load(Ordering::Relaxed) => return None,
            Err(_elapsed) => {}
        }
    }
}

/// Open a connection, ask, and close it.
async fn run_connection<C: ControlHost>(
    host: &mut C,
    endpoint: &Endpoint,
    baud: NonZeroU32,
    query: Query<'_>,
    cancelled: &AtomicBool,
) -> (ConnectionAttempt, ReadinessOutcome) {
    let mut connection = ConnectionAttempt::unopened(endpoint);
    let transport = match unless_cancelled(host.open(endpoint, baud), cancelled).await {
        Some(Ok(transport)) => transport,
        Some(Err(error)) => {
            let outcome = ReadinessOutcome::Failed(ReadinessError::Open(error));
            return (connection, outcome);
        }
        None => return (connection, ReadinessOutcome::Cancelled),
    };
    connection.opened = true;
    let mut radio = Radio::new(transport);
    if !endpoint.uses_bluetooth() {
        radio.set_timeout(EXCHANGE_TIMEOUT);
    } else if let Some(wait) = query.wait {
        let since_exit = host.now().saturating_sub(wait.began);
        radio.set_next_reply_timeout(bluetooth_first_reply_timeout_after_exit(since_exit));
    }
    let allowance = query.allowance(endpoint);
    let outcome = if query
        .wait
        .is_some_and(|wait| !can_dispatch(host.now(), wait.deadline, allowance))
    {
        ReadinessOutcome::Failed(ReadinessError::BudgetExhausted)
    } else {
        let queries = run_queries(&mut radio, query, cancelled, &mut connection);
        let asked = unless_cancelled(queries, cancelled).await;
        asked.unwrap_or(ReadinessOutcome::Cancelled)
    };
    let close = host.close(radio.into_transport()).await;
    let closed = close.is_ok();
    connection.close = Some(close);
    let outcome = match outcome {
        ReadinessOutcome::Matched | ReadinessOutcome::Cancelled if !closed => {
            ReadinessOutcome::Failed(ReadinessError::Close)
        }
        ReadinessOutcome::Matched if cancelled.load(Ordering::Relaxed) => {
            ReadinessOutcome::Cancelled
        }
        outcome => outcome,
    };
    (connection, outcome)
}

/// Ask which radio it is, and for DV Gateway Mode if that is wanted.
async fn run_queries<T: Transport>(
    radio: &mut Radio<T>,
    query: Query<'_>,
    cancelled: &AtomicBool,
    connection: &mut ConnectionAttempt,
) -> ReadinessOutcome {
    if cancelled.load(Ordering::Relaxed) {
        return ReadinessOutcome::Cancelled;
    }
    let identity = match radio.identify().await {
        Ok(identity) => identity,
        Err(error) => return ReadinessOutcome::Failed(ReadinessError::Cat(error)),
    };
    connection.identity = Some(identity.clone());
    if let Some(expected) = query.expected.identity
        && *expected != identity
    {
        return ReadinessOutcome::Failed(ReadinessError::IdentityMismatch {
            expected: expected.clone(),
            actual: identity,
        });
    }
    if query.gateway {
        read_gateway(radio, query.expected.gateway, cancelled, connection).await
    } else {
        ReadinessOutcome::Matched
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
