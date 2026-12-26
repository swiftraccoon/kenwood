//! Waiting until the radio answers as a modem.
//!
//! After the settings of [`terminal`](super) are written, the radio starts
//! again, which can end the connection. [`acquire_modem`] opens it again and
//! asks for the version of the modem until the radio answers. It sends nothing
//! else.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kenwood_transport::Transport;
use mmdvm::core::VersionResponse;
use mmdvm::probe::ProbeError;
use tokio::time::Instant;

use crate::radio::readiness::{CLOSE_BUDGET, CloseFailure, close_within};

#[cfg(test)]
mod tests;

/// How long [`acquire_modem`] tries to reach the modem.
pub const WINDOW: Duration = Duration::from_secs(90);
/// How long it waits before each question.
pub const POLL_INTERVAL: Duration = Duration::from_secs(3);
/// How long one question and its answer may take.
pub const VERSION_BUDGET: Duration = Duration::from_secs(2);

/// Opens and closes the modem connection.
///
/// [`Self::open`] chooses the port or the Bluetooth device, and
/// [`Self::reopen`] opens the same one again. Every connection comes back
/// through [`Self::retire`].
pub trait ModemHost {
    /// The connection. While DV Gateway Mode is off, commands and programming mode
    /// run on it, and afterwards the protocol of the modem.
    type Connection: Transport;

    /// Open the connection. Send nothing on it.
    ///
    /// # Errors
    ///
    /// Return a [`ModemOpenFailure`] that says whether the connection is closed.
    fn open(
        &mut self,
        cancelled: &AtomicBool,
    ) -> impl Future<Output = Result<Self::Connection, ModemOpenFailure>> + Send;

    /// Open the same connection again, before `deadline`.
    ///
    /// Do not return while an attempt is still under way, also when `cancelled` is
    /// set. Close a connection that is ready only after `deadline`, and return an
    /// error for it.
    ///
    /// # Errors
    ///
    /// Return a [`ModemOpenFailure`] that says whether another attempt makes sense.
    fn reopen(
        &mut self,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> impl Future<Output = Result<Self::Connection, ModemOpenFailure>> + Send;

    /// Wait for `duration`. Send nothing meanwhile.
    fn wait(&mut self, duration: Duration) -> impl Future<Output = ()> + Send {
        tokio::time::sleep(duration)
    }

    /// Close `connection`, and release what the host keeps for it.
    ///
    /// This closes it within [`CLOSE_BUDGET`] and drops it, unless the host does
    /// something else. It is always awaited to its end.
    ///
    /// # Errors
    ///
    /// After an error the connection is not opened again.
    fn retire(
        &mut self,
        connection: Self::Connection,
    ) -> impl Future<Output = Result<(), CloseFailure>> + Send {
        close_within(connection, CLOSE_BUDGET)
    }
}

/// Why the modem connection could not be opened.
#[derive(Debug, thiserror::Error)]
#[error("{source}")]
pub struct ModemOpenFailure {
    /// The cause.
    #[source]
    pub source: Box<dyn std::error::Error + Send + Sync>,
    /// Whether another attempt makes sense. Not after a stop by the user, and not
    /// when the connection could not be closed.
    pub retry_allowed: bool,
    /// Whether nothing is open any more, also no connection that came too late.
    pub released: bool,
}

/// A connection on which the radio has answered as an MMDVM modem.
#[derive(Debug)]
pub struct ProvenModem<T> {
    transport: T,
    version: VersionResponse,
}

/// A connection on which the radio did not answer as a modem.
#[derive(Debug)]
pub struct ModemProbeFailure<T> {
    transport: T,
    error: ProbeError,
}

impl<T> ModemProbeFailure<T> {
    /// What went wrong.
    #[must_use]
    pub const fn error(&self) -> &ProbeError {
        &self.error
    }

    /// Take back the connection, to close it.
    #[must_use]
    pub fn into_parts(self) -> (T, ProbeError) {
        (self.transport, self.error)
    }
}

impl<T> std::fmt::Display for ModemProbeFailure<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(formatter)
    }
}

impl<T: std::fmt::Debug> std::error::Error for ModemProbeFailure<T> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

impl<T: Transport> ProvenModem<T> {
    /// Ask for the version of the modem (`GET_VERSION`) and wait for the answer up
    /// to `budget`.
    ///
    /// # Errors
    ///
    /// Returns a [`ModemProbeFailure`] with the connection when no complete answer
    /// comes in time or the connection fails.
    pub async fn probe(mut transport: T, budget: Duration) -> Result<Self, ModemProbeFailure<T>> {
        match mmdvm::probe::probe_version(&mut transport, budget).await {
            Ok(version) => Ok(Self { transport, version }),
            Err(error) => Err(ModemProbeFailure { transport, error }),
        }
    }

    /// Take the connection, to run the modem on it with [`mmdvm`] or to close it.
    #[must_use]
    pub fn into_transport(self) -> T {
        self.transport
    }

    /// The connection.
    #[must_use]
    pub const fn transport(&self) -> &T {
        &self.transport
    }

    /// What the modem answered.
    #[must_use]
    pub const fn version(&self) -> &VersionResponse {
        &self.version
    }
}

/// How an attempt began.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TransitionStep {
    /// With a question on an open connection.
    #[default]
    Probe,
    /// With opening the connection again.
    Reopen,
}

/// One attempt to reach the modem.
#[derive(Debug, Default)]
pub struct TransitionAttempt {
    /// Its number, from 1.
    pub number: usize,
    /// How it began.
    pub step: TransitionStep,
    /// Why the question was not answered.
    pub probe_error: Option<ProbeError>,
    /// Why the connection could not be closed after that.
    pub retirement_error: Option<CloseFailure>,
    /// Why the connection could not be opened again.
    pub reopen_error: Option<ModemOpenFailure>,
    /// Whether the radio answered as a modem.
    pub version_proved: bool,
}

impl TransitionAttempt {
    const fn numbered(number: usize, step: TransitionStep) -> Self {
        Self {
            number,
            step,
            probe_error: None,
            retirement_error: None,
            reopen_error: None,
            version_proved: false,
        }
    }

    /// Whether no further attempt makes sense.
    #[must_use]
    pub fn reopen_refused(&self) -> bool {
        self.reopen_error
            .as_ref()
            .is_some_and(|error| !error.retry_allowed || !error.released)
    }
}

/// Why the modem was not reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TransitionError {
    /// The time to try is too long for the clock of this computer.
    #[error("MMDVM transition window cannot be represented as an absolute deadline")]
    UnrepresentableWindow,
    /// The caller stopped it.
    #[error("MMDVM transition cancelled")]
    Cancelled,
    /// The time is over.
    #[error("MMDVM transition window expired")]
    WindowExpired,
    /// A connection could not be closed, so it was not opened again.
    #[error("MMDVM transition stopped because the previous connection did not close cleanly")]
    RetirementFailed,
    /// The host says that no further attempt makes sense. The last attempt has the
    /// reason.
    #[error("the modem host refused another reopen")]
    ReopenRefused,
}

/// What [`acquire_modem`] has done.
#[derive(Debug)]
pub struct TransitionReport<T> {
    /// The modem connection.
    pub proof: Option<ProvenModem<T>>,
    /// Every attempt, in order.
    pub attempts: Vec<TransitionAttempt>,
    /// Why there is no modem connection.
    pub error: Option<TransitionError>,
    /// Why the last connection could not be closed.
    pub cleanup_error: Option<CloseFailure>,
}

impl<T> TransitionReport<T> {
    const fn pending() -> Self {
        Self {
            proof: None,
            attempts: Vec::new(),
            error: None,
            cleanup_error: None,
        }
    }

    /// Whether every connection other than `proof` is closed.
    #[must_use]
    pub fn released(&self) -> bool {
        self.cleanup_error.is_none()
            && self.attempts.iter().all(|attempt| {
                attempt.retirement_error.is_none()
                    && attempt
                        .reopen_error
                        .as_ref()
                        .is_none_or(|error| error.released)
            })
    }
}

/// Wait until the radio answers as a modem, for at most [`WINDOW`].
///
/// `initial` is the connection over which the settings were written, if it is
/// still open. Each attempt waits for [`POLL_INTERVAL`] and asks for the
/// version of the modem. When no answer comes, it closes the connection with
/// [`ModemHost::retire`] and opens it again.
///
/// After [`WINDOW`] nothing new is begun, but this returns only when an attempt
/// that is under way has ended and the connection is closed.
pub async fn acquire_modem<M: ModemHost>(
    host: &mut M,
    initial: Option<M::Connection>,
    cancelled: &AtomicBool,
) -> TransitionReport<M::Connection> {
    acquire_modem_within(host, initial, cancelled, WINDOW).await
}

/// [`acquire_modem`] with another time than [`WINDOW`].
pub async fn acquire_modem_within<M: ModemHost>(
    host: &mut M,
    initial: Option<M::Connection>,
    cancelled: &AtomicBool,
    window: Duration,
) -> TransitionReport<M::Connection> {
    let mut report = TransitionReport::pending();
    let Some(deadline) = Instant::now().checked_add(window) else {
        report.error = Some(TransitionError::UnrepresentableWindow);
        if let Some(connection) = initial {
            report.cleanup_error = host.retire(connection).await.err();
        }
        return report;
    };
    let mut owner = initial;
    loop {
        if let Some(error) = stop_reason(deadline, cancelled) {
            report.error = Some(error);
            break;
        }
        if let Err(error) = wait(host, deadline, cancelled).await {
            report.error = Some(error);
            break;
        }
        if owner.is_none() {
            let mut attempt =
                TransitionAttempt::numbered(report.attempts.len() + 1, TransitionStep::Reopen);
            owner = reopen(host, deadline, cancelled, &mut attempt).await;
            let refused = attempt.reopen_refused();
            report.attempts.push(attempt);
            if refused {
                report.error = Some(TransitionError::ReopenRefused);
                break;
            }
            if owner.is_none() {
                continue;
            }
        }
        if let Some(error) = stop_reason(deadline, cancelled) {
            report.error = Some(error);
            break;
        }
        let Some(transport) = owner.take() else {
            unreachable!("the reopen path either supplied a connection or continued");
        };
        match probe_step(host, transport, deadline, cancelled, &mut report).await {
            ProbeStep::Proved(proof) => {
                if let Some(error) = stop_reason(deadline, cancelled) {
                    report.error = Some(error);
                    owner = Some(proof.into_transport());
                } else {
                    report.proof = Some(proof);
                }
                break;
            }
            ProbeStep::Continue(next) => owner = next,
            ProbeStep::Stopped(error) => {
                report.error = Some(error);
                break;
            }
        }
    }
    if let Some(transport) = owner {
        report.cleanup_error = host.retire(transport).await.err();
    }
    report
}

/// What came of one question.
enum ProbeStep<T> {
    /// The radio answered as a modem.
    Proved(ProvenModem<T>),
    /// It did not. This is the connection that was opened again, if there is one.
    Continue(Option<T>),
    /// It did not, and no further attempt makes sense.
    Stopped(TransitionError),
}

/// Ask once. Without an answer, close the connection and open it again.
async fn probe_step<M: ModemHost>(
    host: &mut M,
    transport: M::Connection,
    deadline: Instant,
    cancelled: &AtomicBool,
    report: &mut TransitionReport<M::Connection>,
) -> ProbeStep<M::Connection> {
    let mut attempt = TransitionAttempt::numbered(report.attempts.len() + 1, TransitionStep::Probe);
    let budget = VERSION_BUDGET.min(deadline.saturating_duration_since(Instant::now()));
    match ProvenModem::probe(transport, budget).await {
        Ok(proof) => {
            attempt.version_proved = true;
            report.attempts.push(attempt);
            ProbeStep::Proved(proof)
        }
        Err(failure) => {
            let (transport, error) = failure.into_parts();
            attempt.probe_error = Some(error);
            attempt.retirement_error = host.retire(transport).await.err();
            let mut next = None;
            if attempt.retirement_error.is_none() && stop_reason(deadline, cancelled).is_none() {
                next = reopen(host, deadline, cancelled, &mut attempt).await;
            }
            let retirement_failed = attempt.retirement_error.is_some();
            let refused = attempt.reopen_refused();
            report.attempts.push(attempt);
            if retirement_failed {
                ProbeStep::Stopped(TransitionError::RetirementFailed)
            } else if refused {
                ProbeStep::Stopped(TransitionError::ReopenRefused)
            } else {
                ProbeStep::Continue(next)
            }
        }
    }
}

async fn reopen<M: ModemHost>(
    host: &mut M,
    deadline: Instant,
    cancelled: &AtomicBool,
    attempt: &mut TransitionAttempt,
) -> Option<M::Connection> {
    match host.reopen(deadline, cancelled).await {
        Ok(connection) => Some(connection),
        Err(error) => {
            attempt.reopen_error = Some(error);
            None
        }
    }
}

/// Wait for [`POLL_INTERVAL`], but not beyond `deadline` or a stop.
async fn wait<M: ModemHost>(
    host: &mut M,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<(), TransitionError> {
    let duration = POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now()));
    tokio::select! {
        biased;
        () = cancellation(cancelled) => return Err(TransitionError::Cancelled),
        result = tokio::time::timeout_at(deadline, host.wait(duration)) => {
            result.map_err(|_elapsed| TransitionError::WindowExpired)?;
        }
    }
    stop_reason(deadline, cancelled).map_or(Ok(()), Err)
}

/// Return when `cancelled` is set, which is looked at every 10 ms.
async fn cancellation(cancelled: &AtomicBool) {
    while !cancelled.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn stop_reason(deadline: Instant, cancelled: &AtomicBool) -> Option<TransitionError> {
    if cancelled.load(Ordering::Acquire) {
        Some(TransitionError::Cancelled)
    } else if Instant::now() >= deadline {
        Some(TransitionError::WindowExpired)
    } else {
        None
    }
}
