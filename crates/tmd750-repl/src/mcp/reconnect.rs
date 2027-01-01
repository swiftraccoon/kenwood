//! Checks over USB, after programming mode, that the same radio answers CAT
//! again, and waits for the port of the operation panel before programming
//! mode.
//!
//! The library does both (`kenwood_tmd750::radio::readiness`). [`host`] writes
//! each enumeration, wait and open to the transcript, and [`readiness`] turns
//! the library's report into JSON.

pub(crate) use readiness::{ReadinessVerification, verify_readiness};

use std::fs::File;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kenwood_tmd750::Identity;
use kenwood_tmd750::radio::readiness::{
    ReadinessError, SETTLE, SETTLE_BUDGET, SETTLE_QUIET, SettleOutcome,
    await_continuous_enumeration,
};
use kenwood_tmd750::transport::reenumeration::OtherRadios;
use kenwood_tmd750::transport::{
    Endpoint, RadioPort, SerialCandidate, discover_serial, other_ports,
};
use kenwood_tmd750::types::DvGatewayMode;
use kenwood_transport::{Transport, TransportError};
use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

use self::host::SettleHost;
use super::IdentityEvidence;
use super::link::NativeVerification;
use crate::capture::{Failure, Recorder, TranscriptSummary};

#[cfg(test)]
#[path = "reconnect/gateway_tests.rs"]
mod gateway_tests;
mod host;
mod readiness;
#[cfg(test)]
#[path = "reconnect/readiness_tests.rs"]
mod readiness_tests;

/// Why the wait for the port failed.
#[derive(Debug)]
pub(super) enum SettleFailure {
    /// Cancelled.
    Cancelled,
    /// Within `SETTLE_BUDGET` the port was never there for `SETTLE_QUIET` without a
    /// gap.
    BudgetExhausted,
    /// The port is gone, and several others have its USB ids.
    EndpointRejected(ReadinessError),
    /// The ports could not be listed.
    Enumeration(TransportError),
    /// The transcript could not be written.
    Capture(std::io::Error),
    /// Another failure of the library.
    Readiness(ReadinessError),
}

impl std::fmt::Display for SettleFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("cancelled before the endpoint settled"),
            Self::BudgetExhausted => write!(
                formatter,
                "endpoint was not continuously present for {} s within the {} s settle budget",
                SETTLE_QUIET.as_secs(),
                SETTLE_BUDGET.as_secs()
            ),
            Self::EndpointRejected(error) => {
                write!(formatter, "endpoint selection failed: {error}")
            }
            Self::Enumeration(error) => write!(formatter, "port enumeration failed: {error}"),
            Self::Capture(error) => write!(formatter, "transcript capture failed: {error}"),
            Self::Readiness(error) => write!(formatter, "settle wait failed: {error}"),
        }
    }
}

impl std::error::Error for SettleFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::EndpointRejected(error) | Self::Readiness(error) => Some(error),
            Self::Enumeration(error) => Some(error),
            Self::Capture(error) => Some(error),
            Self::Cancelled | Self::BudgetExhausted => None,
        }
    }
}

/// Lists and opens ports, tells the time and waits. Tests have one without
/// ports.
///
/// `Send`, as the library needs for its futures.
pub(crate) trait Backend: Send {
    /// An open connection.
    type Connection: Transport + 'static;
    /// Open the port `endpoint`.
    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        baud: std::num::NonZeroU32,
    ) -> Result<Self::Connection, TransportError>;
    /// List the ports without opening one.
    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError>;
    /// The USB ports of the radio besides `endpoint`, as the library's
    /// [`other_ports`] finds them. A backend of a test has none unless it says so.
    fn other_ports(&mut self, _endpoint: &SerialCandidate) -> Vec<SerialCandidate> {
        Vec::new()
    }
    /// Time since the start of this backend.
    fn now(&self) -> Duration;
    /// Wait.
    fn wait(&mut self, duration: Duration) -> impl Future<Output = ()> + Send;
}

/// The ports and the clock of this computer.
#[derive(Debug)]
pub(crate) struct SystemBackend {
    started: Instant,
    others: OtherRadios,
}

impl SystemBackend {
    /// A backend for the radio at `endpoint`, whose time starts now. It does not
    /// list the ports of the other radios that are connected in the same way.
    pub(crate) fn new(endpoint: &SerialCandidate) -> Self {
        let ports = discover_serial().unwrap_or_default();
        Self {
            started: Instant::now(),
            others: OtherRadios::beside(endpoint, &ports),
        }
    }
}

impl Backend for SystemBackend {
    type Connection = RadioPort;

    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        baud: std::num::NonZeroU32,
    ) -> Result<Self::Connection, TransportError> {
        RadioPort::open(&endpoint.path, baud)
    }

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        Ok(self.others.leave_out(discover_serial()?))
    }

    fn other_ports(&mut self, endpoint: &SerialCandidate) -> Vec<SerialCandidate> {
        let ports = discover_serial().unwrap_or_default();
        let others = other_ports(&Endpoint::from(endpoint.clone()), &ports);
        others.into_iter().cloned().collect()
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    async fn wait(&mut self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

/// Why the check after programming mode was not made.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SkipReason {
    /// The radio could not be opened.
    OriginalOpenFailed,
    /// `mcp probe` did not read everything, or the radio did not acknowledge the
    /// exit.
    OriginalProbeIncomplete,
    /// `mcp backup` did not read every page, or the radio did not acknowledge the
    /// exit.
    OriginalBackupIncomplete,
    /// The radio did not acknowledge the exit after a write.
    OriginalUpdateIncomplete,
    /// The journal of the write could not be written.
    OriginalUpdateJournalIncomplete,
    /// The connection could not be closed.
    OriginalCloseFailed,
    /// The transcript could not be written.
    OriginalCaptureIncomplete,
    /// The time for which the connection stayed open after the exit was not
    /// recorded.
    PostExitHoldFailed,
    /// Nothing failed: with its new settings the radio takes no commands at this
    /// port.
    PortTaken,
    /// Cancelled.
    Cancelled,
}

/// The step at which the check after programming mode failed.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum VerificationStage {
    /// The ports could not be listed, or the port did not come back in time.
    Enumeration,
    /// The port is gone, and several others have its USB ids.
    EndpointSelection,
    /// The port could not be opened.
    Open,
    /// The replies to `ID`, `FV` and `TY` were not complete.
    Identity,
    /// They name another model, firmware or type than before.
    IdentityMismatch,
    /// The reply to `GW` was not complete.
    Gateway,
    /// It names another DV Gateway Mode than the one that is wanted.
    GatewayMismatch,
    /// The port could not be closed.
    Close,
    /// The transcript could not be written.
    Capture,
    /// The time was over.
    Readiness,
}

/// How the check after programming mode ended.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum VerificationOutcome {
    /// The same radio answered.
    Matched,
    /// It was not made.
    Skipped { reason: SkipReason },
    /// It was cancelled between two attempts.
    Cancelled,
    /// It failed. A later failure of the close is in the record of the attempt.
    Failed {
        stage: VerificationStage,
        error: Failure,
    },
}

impl std::fmt::Display for VerificationOutcome {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Matched => formatter.write_str("endpoint and CAT identity tuple matched"),
            Self::Cancelled => formatter.write_str("cancelled after completing current work"),
            Self::Skipped { reason } => formatter.write_str(match reason {
                SkipReason::OriginalOpenFailed => "original connection did not open",
                SkipReason::OriginalProbeIncomplete => "original MCP probe was incomplete",
                SkipReason::OriginalBackupIncomplete => "original MCP backup was incomplete",
                SkipReason::OriginalUpdateIncomplete => "original update was incomplete",
                SkipReason::OriginalUpdateJournalIncomplete => "update journal was incomplete",
                SkipReason::OriginalCloseFailed => "original connection close failed",
                SkipReason::OriginalCaptureIncomplete => "original capture was incomplete",
                SkipReason::PostExitHoldFailed => "post-exit hold failed to record",
                SkipReason::PortTaken => "the port takes no commands with the new settings",
                SkipReason::Cancelled => "cancelled before verification",
            }),
            Self::Failed { stage, error } => {
                let stage = match stage {
                    VerificationStage::Enumeration => "passive enumeration",
                    VerificationStage::EndpointSelection => "endpoint selection",
                    VerificationStage::Open => "fresh connection open",
                    VerificationStage::Identity => "fresh CAT identity read",
                    VerificationStage::IdentityMismatch => "identity comparison",
                    VerificationStage::Gateway => "fresh Gateway read",
                    VerificationStage::GatewayMismatch => "DV Gateway Mode comparison",
                    VerificationStage::Close => "fresh connection close",
                    VerificationStage::Capture => "required transcript capture",
                    VerificationStage::Readiness => "bounded CAT readiness",
                };
                write!(formatter, "{stage} failed: {error}")
            }
        }
    }
}

#[derive(Clone, Debug, Serialize)]
struct ObservedEndpoint {
    path: String,
    usb_vendor_id: Option<u16>,
    usb_product_id: Option<u16>,
}

impl From<&SerialCandidate> for ObservedEndpoint {
    fn from(endpoint: &SerialCandidate) -> Self {
        Self {
            path: endpoint.path.clone(),
            usb_vendor_id: endpoint.vid,
            usb_product_id: endpoint.pid,
        }
    }
}

impl From<&Endpoint> for ObservedEndpoint {
    fn from(endpoint: &Endpoint) -> Self {
        endpoint.serial().map_or_else(
            || Self {
                path: endpoint.name().to_owned(),
                usb_vendor_id: None,
                usb_product_id: None,
            },
            Self::from,
        )
    }
}

#[derive(Debug, Serialize)]
struct Enumeration {
    elapsed_milliseconds: u64,
    candidates: Vec<ObservedEndpoint>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum OperationOutcome {
    Succeeded,
    Failed { error: Failure },
}

/// An identity that reports show as model, firmware and type.
#[derive(Debug)]
struct ObservedIdentity(Identity);

impl Serialize for ObservedIdentity {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        IdentityEvidence::from(&self.0).serialize(serializer)
    }
}

/// A DV Gateway Mode that reports show as a word and the number of the reply.
///
/// The word is `off`, `direct`, `terminal` or, for a number without a name,
/// `unnamed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GatewayEvidence(pub(super) DvGatewayMode);

impl Serialize for GatewayEvidence {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let name = match self.0 {
            DvGatewayMode::Off => "off",
            DvGatewayMode::Direct => "direct",
            DvGatewayMode::Terminal => "terminal",
            DvGatewayMode::Unnamed(_) => "unnamed",
        };
        let mut state = serializer.serialize_struct("GatewayEvidence", 2)?;
        state.serialize_field("state", name)?;
        state.serialize_field("raw", &u8::from(self.0))?;
        state.end()
    }
}

#[derive(Debug, Serialize)]
struct ConnectionAttempt {
    endpoint: ObservedEndpoint,
    open: OperationOutcome,
    identity: Option<ObservedIdentity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gateway_mode: Option<GatewayEvidence>,
    close: Option<OperationOutcome>,
}

/// The check after programming mode, over the connection of the session.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(super) enum PostExit {
    /// Over USB.
    Readiness(Box<ReadinessVerification>),
    /// Over native Bluetooth.
    Native(Box<NativeVerification>),
}

impl PostExit {
    /// A check that was not made.
    pub(super) fn skipped(reason: SkipReason, transcript: TranscriptSummary) -> Self {
        Self::Readiness(Box::new(ReadinessVerification::skipped(reason, transcript)))
    }

    /// Whether the radio answered and the transcript is complete.
    pub(super) const fn succeeded(&self) -> bool {
        match self {
            Self::Readiness(verification) => verification.succeeded(),
            Self::Native(verification) => verification.succeeded(),
        }
    }

    /// Whether the check was not made because the radio takes no commands at
    /// this port with its new settings.
    pub(super) const fn is_port_taken(&self) -> bool {
        matches!(
            self.outcome(),
            VerificationOutcome::Skipped {
                reason: SkipReason::PortTaken
            }
        )
    }

    /// How the check ended.
    pub(super) const fn outcome(&self) -> &VerificationOutcome {
        match self {
            Self::Readiness(verification) => &verification.outcome,
            Self::Native(verification) => &verification.outcome,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum LifecycleEvent<'a> {
    WaitRequested {
        milliseconds: u64,
    },
    WaitCompleted,
    EnumerationRequested,
    EnumerationCompleted {
        candidates: &'a [ObservedEndpoint],
    },
    EnumerationFailed {
        error: Failure,
    },
    EndpointRejected {
        error: Failure,
    },
    OpenRequested {
        path: &'a str,
        baud: std::num::NonZeroU32,
    },
    OpenCompleted,
    OpenFailed {
        error: Failure,
    },
    EndpointSettled {
        quiet_milliseconds: u64,
    },
}

fn milliseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The ports of a TM-D750 and the port with the path of `original`.
fn observed_candidates(
    original: &SerialCandidate,
    candidates: &[SerialCandidate],
) -> Vec<ObservedEndpoint> {
    candidates
        .iter()
        .filter(|candidate| candidate.is_tmd750() || candidate.path == original.path)
        .map(ObservedEndpoint::from)
        .collect()
}

/// Before programming mode, wait until the port of the operation panel stays,
/// and return the port to open. Its path can be another one than before.
///
/// About ten seconds after the last exit, when it already answers `ID`, that
/// port goes away once more, and a command at that moment fails with `ENXIO`.
/// The port of the main unit does so before it answers, so there is no wait for
/// it.
pub(super) async fn settle_before_entry(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    recorder: &mut Recorder<File>,
    cancelled: &AtomicBool,
) -> Result<SerialCandidate, SettleFailure> {
    if endpoint.pid == Some(kenwood_tmd750::transport::TMD750_PANEL_PID) {
        await_settled_endpoint(backend, endpoint, recorder, cancelled).await
    } else {
        Ok(endpoint.clone())
    }
}

/// Wait until the port `endpoint` has been there for `SETTLE_QUIET` without a
/// gap, and return it. Its path can be another one than before.
///
/// This is [`await_continuous_enumeration`] of the library, with a record of
/// every list of ports and every wait in `recorder`.
pub(super) async fn await_settled_endpoint(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    recorder: &mut Recorder<File>,
    cancelled: &AtomicBool,
) -> Result<SerialCandidate, SettleFailure> {
    let (settled, outcome, capture_refused) = {
        let mut host = SettleHost::new(backend, endpoint, recorder);
        let report = await_continuous_enumeration(&mut host, endpoint, cancelled).await;
        (report.endpoint, report.outcome, host.capture_refused())
    };
    match outcome {
        SettleOutcome::Settled | SettleOutcome::NotRequired => {
            recorder.record(LifecycleEvent::EndpointSettled {
                quiet_milliseconds: milliseconds(SETTLE_QUIET),
            });
            recorder.ensure_complete().map_err(SettleFailure::Capture)?;
            Ok(settled)
        }
        SettleOutcome::Cancelled => Err(SettleFailure::Cancelled),
        SettleOutcome::Failed(_) if capture_refused => Err(SettleFailure::Capture(
            recorder
                .ensure_complete()
                .err()
                .unwrap_or_else(|| std::io::Error::other("the transcript refused an enumeration")),
        )),
        SettleOutcome::Failed(ReadinessError::Unsettled { .. }) => {
            Err(SettleFailure::BudgetExhausted)
        }
        SettleOutcome::Failed(ReadinessError::Enumeration(error)) => {
            Err(SettleFailure::Enumeration(error))
        }
        SettleOutcome::Failed(error @ ReadinessError::Ambiguous { .. }) => {
            recorder.record(LifecycleEvent::EndpointRejected {
                error: Failure::from_error(&error),
            });
            Err(SettleFailure::EndpointRejected(error))
        }
        SettleOutcome::Failed(error) => Err(SettleFailure::Readiness(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use kenwood_tmd750::transport::{KENWOOD_VID, TMD750_MAIN_PID};
    use kenwood_tmd750::types::{FirmwareIdentity, RadioModel, RadioType};
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    struct TestBackend<F> {
        on_open: F,
        opens: usize,
        enumerations: usize,
        elapsed: Duration,
        writes: Arc<AtomicUsize>,
        closes: Arc<AtomicUsize>,
    }

    impl<F> TestBackend<F> {
        fn new(on_open: F) -> Self {
            Self {
                on_open,
                opens: 0,
                enumerations: 0,
                elapsed: Duration::ZERO,
                writes: Arc::new(AtomicUsize::new(0)),
                closes: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    struct CountedConnection {
        mock: MockTransport,
        writes: Arc<AtomicUsize>,
        closes: Arc<AtomicUsize>,
    }

    impl Transport for CountedConnection {
        async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
            let _previous = self.writes.fetch_add(1, Ordering::Relaxed);
            self.mock.write(bytes).await
        }

        async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
            self.mock.read(bytes).await
        }

        async fn close(&mut self) -> Result<(), TransportError> {
            let _previous = self.closes.fetch_add(1, Ordering::Relaxed);
            self.mock.close().await
        }
    }

    impl<F: FnMut() + Send> Backend for TestBackend<F> {
        type Connection = CountedConnection;

        fn open(
            &mut self,
            _endpoint: &SerialCandidate,
            _baud: std::num::NonZeroU32,
        ) -> Result<Self::Connection, TransportError> {
            self.opens += 1;
            (self.on_open)();
            let mut mock = MockTransport::new();
            mock.expect(b"ID\r", b"ID TM-D750\r");
            mock.expect(b"FV\r", b"FV 1.02\r");
            mock.expect(b"TY\r", b"TY K,2,1\r");
            Ok(CountedConnection {
                mock,
                writes: Arc::clone(&self.writes),
                closes: Arc::clone(&self.closes),
            })
        }

        fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
            self.enumerations += 1;
            Ok(vec![endpoint()])
        }

        fn now(&self) -> Duration {
            self.elapsed
        }

        async fn wait(&mut self, duration: Duration) {
            self.elapsed += duration;
        }
    }

    fn endpoint() -> SerialCandidate {
        SerialCandidate {
            path: "/dev/cu.fresh-radio".to_owned(),
            vid: Some(KENWOOD_VID),
            pid: Some(TMD750_MAIN_PID),
        }
    }

    fn identity() -> Result<Identity, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Identity {
            model: RadioModel::TmD750,
            firmware: FirmwareIdentity::new("1.02")?,
            radio_type: RadioType::new("K,2,1")?,
        })
    }

    #[tokio::test]
    async fn the_main_unit_check_completes_one_captured_identity_and_close() -> TestResult {
        let root = tempfile::tempdir()?;
        let name = "fresh-cat.jsonl";
        let recorder = Recorder::create(root.path(), name, Arc::new(AtomicBool::new(false)))?;
        let mut backend = TestBackend::new(|| {});
        let result = verify_readiness(
            &mut backend,
            &endpoint(),
            kenwood_tmd750::transport::DEFAULT_BAUD,
            &identity()?,
            None,
            recorder,
            &AtomicBool::new(false),
        )
        .await;
        assert!(result.succeeded(), "{result:?}");
        assert_eq!(backend.opens, 1);
        assert_eq!(backend.writes.load(Ordering::Relaxed), 3);
        assert_eq!(backend.closes.load(Ordering::Relaxed), 1);
        let text = std::fs::read_to_string(root.path().join(name))?;
        assert!(text.contains("close_completed"));
        Ok(())
    }

    #[tokio::test]
    async fn a_transcript_that_cannot_be_written_prevents_every_enumeration_and_open() -> TestResult
    {
        let file = tempfile::NamedTempFile::new()?;
        let capture_failed = Arc::new(AtomicBool::new(false));
        let recorder = Recorder::named(
            File::open(file.path())?,
            Arc::clone(&capture_failed),
            "fresh-cat.jsonl",
        );
        let user_cancelled = AtomicBool::new(false);
        let mut backend = TestBackend::new(|| {});
        let result = verify_readiness(
            &mut backend,
            &endpoint(),
            kenwood_tmd750::transport::DEFAULT_BAUD,
            &identity()?,
            None,
            recorder,
            &user_cancelled,
        )
        .await;
        assert!(
            matches!(
                result.outcome,
                VerificationOutcome::Failed {
                    stage: VerificationStage::Capture,
                    ..
                }
            ),
            "{result:?}"
        );
        assert!(!result.transcript.complete);
        assert!(capture_failed.load(Ordering::Relaxed));
        assert!(!user_cancelled.load(Ordering::Relaxed));
        assert_eq!(backend.opens, 0);
        assert_eq!(backend.enumerations, 0);
        assert_eq!(backend.writes.load(Ordering::Relaxed), 0);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_capture_failure_after_open_prevents_cat_but_still_closes() -> TestResult {
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixStream;

        // A disconnected local socket supplies a deterministic recording failure
        // after open without filling a disk or changing another process's files.
        let (writer, reader) = UnixStream::pair()?;
        let mut sink = Some(reader);
        let recorder = Recorder::named(
            File::from(OwnedFd::from(writer)),
            Arc::new(AtomicBool::new(false)),
            "fresh-cat.jsonl",
        );
        let mut backend = TestBackend::new(|| drop(sink.take()));
        let result = verify_readiness(
            &mut backend,
            &endpoint(),
            kenwood_tmd750::transport::DEFAULT_BAUD,
            &identity()?,
            None,
            recorder,
            &AtomicBool::new(false),
        )
        .await;
        assert!(!result.succeeded());
        assert!(!result.transcript.complete);
        assert_eq!(backend.opens, 1);
        assert_eq!(backend.writes.load(Ordering::Relaxed), 0);
        assert_eq!(backend.closes.load(Ordering::Relaxed), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_sync_failure_after_complete_cat_and_close_fails_the_check() -> TestResult {
        // /dev/null takes the writes and refuses the sync.
        let capture_failed = Arc::new(AtomicBool::new(false));
        let recorder = Recorder::named(
            std::fs::OpenOptions::new().write(true).open("/dev/null")?,
            Arc::clone(&capture_failed),
            "fresh-cat.jsonl",
        );
        let mut backend = TestBackend::new(|| {});
        let result = verify_readiness(
            &mut backend,
            &endpoint(),
            kenwood_tmd750::transport::DEFAULT_BAUD,
            &identity()?,
            None,
            recorder,
            &AtomicBool::new(false),
        )
        .await;
        assert!(!result.succeeded(), "{result:?}");
        assert!(!result.transcript.complete);
        assert!(capture_failed.load(Ordering::Relaxed));
        assert_eq!(backend.writes.load(Ordering::Relaxed), 3);
        assert_eq!(backend.closes.load(Ordering::Relaxed), 1);
        Ok(())
    }
}
