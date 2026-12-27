//! The check over USB that the same radio answers after programming mode, and
//! its JSON.
//!
//! [`readiness::verify_readiness`] waits, finds the port again, opens it and
//! reads the identity, and DV Gateway Mode where the caller wants it. While the
//! radio starts, its port may not open, may give no answer and may go away
//! again, so it is tried again over a new connection until the time is over.
//! The answer of another radio or another DV Gateway Mode ends the check, and
//! so does a transcript that cannot be written.

use super::host::RecordingHost;
use super::{
    AtomicBool, Backend, ConnectionAttempt, DvGatewayMode, Enumeration, Failure, File,
    GatewayEvidence, Identity, ObservedIdentity, OperationOutcome, Ordering, Recorder, SETTLE,
    SerialCandidate, Serialize, SkipReason, TranscriptSummary, VerificationOutcome,
    VerificationStage, milliseconds,
};
use kenwood_tmd750::radio::readiness::{
    self, ATTEMPT_ALLOWANCE, CloseFailure, EXCHANGE_TIMEOUT, GATEWAY_ATTEMPT_ALLOWANCE,
    READINESS_BUDGET, RETRY_INTERVAL, ReadinessEnding, ReadinessError, ReadinessOutcome,
    ReadinessReport,
};

/// More attempts than this never fit into [`READINESS_BUDGET`], because
/// [`RETRY_INTERVAL`] is between two of them.
pub(in crate::mcp) const MAXIMUM_OPEN_ATTEMPTS: u64 =
    READINESS_BUDGET.as_secs() / RETRY_INTERVAL.as_secs();

/// Whether another attempt followed.
#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum RetryAdmission {
    /// Yes: the radio was not ready.
    NotReady,
    /// No.
    Terminal,
}

/// One attempt: the lists of ports, the connection, how it ended, and whether
/// another followed.
#[derive(Debug, Serialize)]
struct ReadinessAttempt {
    enumerations: Vec<Enumeration>,
    connection: Option<ConnectionAttempt>,
    outcome: VerificationOutcome,
    retry_admission: RetryAdmission,
}

impl ReadinessAttempt {
    /// Convert `attempt`. With `capture_refused` the failure is one of the
    /// transcript.
    fn from_library(
        attempt: readiness::ReadinessAttempt,
        capture_refused: bool,
        retry_admission: RetryAdmission,
    ) -> Self {
        let identity_read = attempt
            .connection
            .as_ref()
            .is_some_and(|connection| connection.identity.is_some());
        // The host fails so only when the transcript cannot be written.
        let unsynchronized = attempt
            .connection
            .as_ref()
            .is_some_and(|connection| matches!(connection.close, Some(Err(CloseFailure::Host(_)))));
        let capture_refused = capture_refused
            || (unsynchronized
                && matches!(
                    attempt.outcome,
                    ReadinessOutcome::Failed(ReadinessError::Close)
                ));
        let open_error = match &attempt.outcome {
            ReadinessOutcome::Failed(ReadinessError::Open(error)) => {
                Some(Failure::from_error(error))
            }
            _ => None,
        };
        Self {
            enumerations: attempt
                .enumerations
                .into_iter()
                .map(|enumeration| Enumeration {
                    elapsed_milliseconds: milliseconds(enumeration.elapsed),
                    candidates: enumeration.candidates.iter().map(Into::into).collect(),
                })
                .collect(),
            connection: attempt
                .connection
                .map(|connection| connection_evidence(connection, open_error)),
            outcome: verification_outcome(&attempt.outcome, identity_read, capture_refused),
            retry_admission,
        }
    }
}

/// Convert `connection`. `open_error` says why it did not open.
fn connection_evidence(
    connection: readiness::ConnectionAttempt,
    open_error: Option<Failure>,
) -> ConnectionAttempt {
    ConnectionAttempt {
        endpoint: (&connection.endpoint).into(),
        open: match (connection.opened, open_error) {
            (true, _) => OperationOutcome::Succeeded,
            (false, Some(error)) => OperationOutcome::Failed { error },
            (false, None) => OperationOutcome::Failed {
                error: Failure::from_error(&std::io::Error::other("the open failed")),
            },
        },
        identity: connection.identity.map(ObservedIdentity),
        gateway_mode: connection.gateway.map(GatewayEvidence),
        close: connection.close.map(|close| match close {
            Ok(()) => OperationOutcome::Succeeded,
            Err(error) => OperationOutcome::Failed {
                error: Failure::from_error(&error),
            },
        }),
    }
}

/// Convert the outcome of an attempt.
fn verification_outcome(
    outcome: &ReadinessOutcome,
    identity_read: bool,
    capture_refused: bool,
) -> VerificationOutcome {
    match outcome {
        ReadinessOutcome::Matched => VerificationOutcome::Matched,
        ReadinessOutcome::Cancelled => VerificationOutcome::Cancelled,
        ReadinessOutcome::Failed(error) => VerificationOutcome::Failed {
            stage: if capture_refused {
                VerificationStage::Capture
            } else {
                failure_stage(error, identity_read)
            },
            error: Failure::from_error(error),
        },
    }
}

/// The step of a failure. After a complete identity, a CAT failure is one of
/// `GW`.
const fn failure_stage(error: &ReadinessError, identity_read: bool) -> VerificationStage {
    match error {
        ReadinessError::Enumeration(_)
        | ReadinessError::EndpointAbsent { .. }
        | ReadinessError::Unsettled { .. } => VerificationStage::Enumeration,
        ReadinessError::Ambiguous { .. } => VerificationStage::EndpointSelection,
        ReadinessError::Open(_) => VerificationStage::Open,
        ReadinessError::Cat(_) if identity_read => VerificationStage::Gateway,
        ReadinessError::Cat(_) => VerificationStage::Identity,
        ReadinessError::IdentityMismatch { .. } => VerificationStage::IdentityMismatch,
        ReadinessError::GatewayMismatch { .. } => VerificationStage::GatewayMismatch,
        ReadinessError::Close => VerificationStage::Close,
        _ => VerificationStage::Readiness,
    }
}

/// The check in a report: its times and limits, its attempts and its outcome.
#[derive(Debug, Serialize)]
pub(crate) struct ReadinessVerification {
    identity_assurance: &'static str,
    settle_milliseconds: u64,
    readiness_budget_milliseconds: u64,
    retry_interval_milliseconds: u64,
    exchange_timeout_milliseconds: u64,
    attempt_allowance_milliseconds: u64,
    maximum_open_attempts: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    required_gateway_mode: Option<GatewayEvidence>,
    elapsed_milliseconds: u64,
    attempts: Vec<ReadinessAttempt>,
    /// The transcript of all attempts.
    pub(in crate::mcp) transcript: TranscriptSummary,
    /// How the check ended.
    pub(in crate::mcp) outcome: VerificationOutcome,
}

impl ReadinessVerification {
    /// A check that was not made.
    pub(in crate::mcp) fn skipped(reason: SkipReason, transcript: TranscriptSummary) -> Self {
        Self {
            identity_assurance: "endpoint_and_cat_tuple_only",
            settle_milliseconds: milliseconds(SETTLE),
            readiness_budget_milliseconds: milliseconds(READINESS_BUDGET),
            retry_interval_milliseconds: milliseconds(RETRY_INTERVAL),
            exchange_timeout_milliseconds: milliseconds(EXCHANGE_TIMEOUT),
            attempt_allowance_milliseconds: milliseconds(ATTEMPT_ALLOWANCE),
            maximum_open_attempts: MAXIMUM_OPEN_ATTEMPTS,
            required_gateway_mode: None,
            elapsed_milliseconds: 0,
            attempts: Vec::new(),
            transcript,
            outcome: VerificationOutcome::Skipped { reason },
        }
    }

    /// Whether the radio answered and the transcript is complete.
    pub(crate) const fn succeeded(&self) -> bool {
        self.transcript.complete && matches!(self.outcome, VerificationOutcome::Matched)
    }

    /// What was read, if the check asked for DV Gateway Mode and it is Off.
    pub(in crate::mcp) fn gateway_off_evidence(&self) -> Option<(&Identity, DvGatewayMode)> {
        if !self.succeeded()
            || self.required_gateway_mode != Some(GatewayEvidence(DvGatewayMode::Off))
        {
            return None;
        }
        let connection = self.attempts.last()?.connection.as_ref()?;
        let mode = connection.gateway_mode?.0;
        if mode != DvGatewayMode::Off {
            return None;
        }
        Some((&connection.identity.as_ref()?.0, mode))
    }

    fn fail(&mut self, stage: VerificationStage, message: &str) {
        self.outcome = VerificationOutcome::Failed {
            stage,
            error: Failure::from_error(&std::io::Error::other(message)),
        };
    }

    /// Take the attempts, the time and the outcome from `report`.
    ///
    /// With `capture_refused` the failure of the last attempt is one of the
    /// transcript.
    fn absorb(&mut self, report: ReadinessReport, capture_refused: bool) {
        let last = report.attempts.len().saturating_sub(1);
        let last_failure = report.last_error().map(|error| Failure::from_error(error));
        self.elapsed_milliseconds = milliseconds(report.elapsed);
        self.attempts = report
            .attempts
            .into_iter()
            .enumerate()
            .map(|(index, attempt)| {
                if index == last {
                    ReadinessAttempt::from_library(
                        attempt,
                        capture_refused,
                        RetryAdmission::Terminal,
                    )
                } else {
                    ReadinessAttempt::from_library(attempt, false, RetryAdmission::NotReady)
                }
            })
            .collect();
        match report.ending {
            ReadinessEnding::Matched => self.outcome = VerificationOutcome::Matched,
            ReadinessEnding::Cancelled => self.outcome = VerificationOutcome::Cancelled,
            ReadinessEnding::Failed => {
                self.outcome = self
                    .attempts
                    .last()
                    .map_or(VerificationOutcome::Cancelled, |attempt| {
                        attempt.outcome.clone()
                    });
            }
            ReadinessEnding::BudgetExhausted => {
                let budget = READINESS_BUDGET.as_secs();
                let mut causes = Vec::new();
                if let Some(failure) = last_failure {
                    causes.push(failure.message);
                    causes.extend(failure.causes);
                }
                self.outcome = VerificationOutcome::Failed {
                    stage: VerificationStage::Readiness,
                    error: Failure {
                        message: format!("the radio did not answer within {budget} s"),
                        causes,
                    },
                };
            }
        }
    }

    fn finalize(&mut self, recorder: &mut Recorder<File>) {
        if let Err(error) = recorder.synchronize()
            && !matches!(self.outcome, VerificationOutcome::Failed { .. })
        {
            self.outcome = VerificationOutcome::Failed {
                stage: VerificationStage::Capture,
                error: Failure::from_error(&error),
            };
        }
        self.transcript = recorder.summary();
    }
}

/// Check that the radio at `endpoint` answers with `original_identity`.
///
/// The connection of the session must be closed. A cancellation takes effect
/// between two attempts.
pub(crate) async fn verify_readiness(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    original_identity: &Identity,
    recorder: Recorder<File>,
    cancelled: &AtomicBool,
) -> ReadinessVerification {
    verify_readiness_with(
        backend,
        endpoint,
        baud,
        original_identity,
        recorder,
        cancelled,
        None,
    )
    .await
}

/// [`verify_readiness`] that also wants DV Gateway Mode to be Off.
pub(crate) async fn verify_readiness_gateway_off(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    original_identity: &Identity,
    recorder: Recorder<File>,
    cancelled: &AtomicBool,
) -> ReadinessVerification {
    verify_readiness_with(
        backend,
        endpoint,
        baud,
        original_identity,
        recorder,
        cancelled,
        Some(DvGatewayMode::Off),
    )
    .await
}

async fn verify_readiness_with(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    original_identity: &Identity,
    mut recorder: Recorder<File>,
    cancelled: &AtomicBool,
    gateway: Option<DvGatewayMode>,
) -> ReadinessVerification {
    let mut result = ReadinessVerification::skipped(SkipReason::Cancelled, recorder.summary());
    if gateway.is_some() {
        result.attempt_allowance_milliseconds = milliseconds(GATEWAY_ATTEMPT_ALLOWANCE);
    }
    result.required_gateway_mode = gateway.map(GatewayEvidence);
    if cancelled.load(Ordering::Relaxed) || recorder.ensure_complete().is_err() {
        result.finalize(&mut recorder);
        return result;
    }
    let mut host = RecordingHost::new(backend, endpoint, recorder);
    let report = Box::pin(readiness::verify_readiness(
        &mut host,
        &endpoint.clone().into(),
        baud,
        original_identity,
        gateway,
        cancelled,
    ))
    .await;
    let capture_refused = host.capture_refused();
    result.absorb(report, capture_refused);
    if let Some(mut recorder) = host.into_recorder() {
        result.finalize(&mut recorder);
    } else {
        result.fail(
            VerificationStage::Capture,
            "the readiness check did not return the transcript",
        );
        result.transcript.complete = false;
    }
    result
}
