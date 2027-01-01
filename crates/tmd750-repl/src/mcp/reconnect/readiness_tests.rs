//! Tests for the bounded reacquisition loop over mock connections: which
//! attempts are followed by another open, and how each connection is closed.

use super::*;
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};

use kenwood_tmd750::radio::readiness::{ATTEMPT_ALLOWANCE, GATEWAY_ATTEMPT_ALLOWANCE};
use kenwood_tmd750::transport::{KENWOOD_VID, TMD750_MAIN_PID, TMD750_PANEL_PID};
use kenwood_tmd750::types::{FirmwareIdentity, RadioModel, RadioType};
use kenwood_transport::MockTransport;
use serde_json::Value;

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

#[derive(Debug, PartialEq, Eq)]
enum Observation {
    Enumerate,
    Open(usize),
    Write(usize, Vec<u8>),
    Close(usize),
    Drop(usize),
    Wait(Duration),
}

#[derive(Debug, Default)]
struct Shared {
    observations: Mutex<Vec<Observation>>,
    elapsed: Mutex<Duration>,
}

impl Shared {
    fn record(&self, observation: Observation) -> Result<(), io::Error> {
        self.observations
            .lock()
            .map_err(|_| io::Error::other("observation log poisoned"))?
            .push(observation);
        Ok(())
    }

    fn advance(&self, duration: Duration) -> Result<(), io::Error> {
        *self
            .elapsed
            .lock()
            .map_err(|_| io::Error::other("clock poisoned"))? += duration;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default)]
enum Fault {
    #[default]
    None,
    Read,
    Write,
    WriteTimeout,
    InvalidReadCount,
    Close,
    CloseTimeout,
}

#[derive(Debug)]
struct Connection {
    ordinal: usize,
    script: MockTransport,
    shared: Arc<Shared>,
    fault: Fault,
    cancel_on_write: Option<Arc<AtomicBool>>,
    cancel_on_close: Option<Arc<AtomicBool>>,
    close_cost: Duration,
}

impl Transport for Connection {
    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        self.shared
            .record(Observation::Write(self.ordinal, bytes.to_vec()))
            .map_err(TransportError::Write)?;
        match self.fault {
            Fault::Write => return Err(TransportError::Write(io::Error::other("write failed"))),
            Fault::WriteTimeout => return std::future::pending().await,
            _ => {}
        }
        self.script.write(bytes).await?;
        if let Some(cancelled) = &self.cancel_on_write {
            cancelled.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        if matches!(self.fault, Fault::Read) {
            return Err(TransportError::Read(io::Error::other("read failed")));
        }
        if matches!(self.fault, Fault::InvalidReadCount) {
            return Ok(bytes.len().saturating_add(1));
        }
        self.script.read(bytes).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.shared
            .record(Observation::Close(self.ordinal))
            .and_then(|()| self.shared.advance(self.close_cost))
            .map_err(TransportError::Disconnected)?;
        if let Some(cancelled) = &self.cancel_on_close {
            cancelled.store(true, Ordering::Relaxed);
        }
        match self.fault {
            Fault::Close => Err(TransportError::Disconnected(io::Error::other(
                "close failed",
            ))),
            Fault::CloseTimeout => std::future::pending().await,
            _ => self.script.close().await,
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _result = self.shared.record(Observation::Drop(self.ordinal));
    }
}

struct ReadinessBackend {
    connections: VecDeque<Connection>,
    shared: Arc<Shared>,
    snapshots: VecDeque<Vec<SerialCandidate>>,
    snapshot: Vec<SerialCandidate>,
    opens: usize,
    started: Instant,
    enumeration_cost: Duration,
    open_cost: Duration,
    /// Why the next opens fail.
    open_errors: VecDeque<io::ErrorKind>,
    waits: usize,
    cancel_on_wait: Option<(usize, Arc<AtomicBool>)>,
}

impl ReadinessBackend {
    fn new(scripts: impl IntoIterator<Item = MockTransport>) -> Self {
        let shared = Arc::new(Shared::default());
        let connections = scripts
            .into_iter()
            .enumerate()
            .map(|(ordinal, script)| Connection {
                ordinal,
                script,
                shared: Arc::clone(&shared),
                fault: Fault::None,
                cancel_on_write: None,
                cancel_on_close: None,
                close_cost: Duration::ZERO,
            })
            .collect();
        Self {
            connections,
            shared,
            snapshots: VecDeque::new(),
            snapshot: vec![endpoint()],
            opens: 0,
            started: Instant::now(),
            enumeration_cost: Duration::ZERO,
            open_cost: Duration::ZERO,
            open_errors: VecDeque::new(),
            waits: 0,
            cancel_on_wait: None,
        }
    }

    fn first(&mut self) -> Result<&mut Connection, io::Error> {
        self.connections
            .front_mut()
            .ok_or_else(|| io::Error::other("no pending connection"))
    }

    fn assert_wire(&self, expected: &[&[&[u8]]]) -> TestResult {
        let observed = self
            .shared
            .observations
            .lock()
            .map_err(|_| "observation log poisoned")?;
        assert_eq!(self.opens, expected.len(), "exact fresh-open count");
        for (ordinal, writes) in expected.iter().enumerate() {
            let actual: Vec<&[u8]> = observed
                .iter()
                .filter_map(|event| match event {
                    Observation::Write(connection, bytes) if *connection == ordinal => {
                        Some(bytes.as_slice())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(actual, *writes, "exact command scope for handle {ordinal}");
            let close = observed
                .iter()
                .position(|event| *event == Observation::Close(ordinal))
                .ok_or("missing close")?;
            let dropped = observed
                .iter()
                .position(|event| *event == Observation::Drop(ordinal))
                .ok_or("missing drop")?;
            assert!(close < dropped, "close precedes handle drop");
            if let Some(next) = observed
                .iter()
                .position(|event| *event == Observation::Open(ordinal + 1))
            {
                assert!(dropped < next, "old handle drops before subsequent open");
                let between = observed.get(dropped + 1..next).ok_or("event interval")?;
                assert!(
                    between.contains(&Observation::Enumerate),
                    "each later open requires a new endpoint observation"
                );
                assert!(
                    between.contains(&Observation::Wait(Duration::from_secs(2))),
                    "each retry is paced after release"
                );
            }
        }
        drop(observed);
        Ok(())
    }
}

impl Backend for ReadinessBackend {
    type Connection = Connection;

    fn open(
        &mut self,
        selected: &SerialCandidate,
        baud: std::num::NonZeroU32,
    ) -> Result<Self::Connection, TransportError> {
        assert_eq!(selected, &endpoint(), "only the selected endpoint may open");
        assert_eq!(baud.get(), 9600, "preserve the selected CAT baud");
        self.shared
            .record(Observation::Open(self.opens))
            .and_then(|()| self.shared.advance(self.open_cost))
            .map_err(TransportError::Disconnected)?;
        if let Some(kind) = self.open_errors.pop_front() {
            return Err(TransportError::Open {
                path: selected.path.clone(),
                source: io::Error::new(kind, "open failed"),
            });
        }
        self.opens += 1;
        self.connections
            .pop_front()
            .ok_or_else(|| TransportError::Open {
                path: selected.path.clone(),
                source: io::Error::other("unexpected additional open"),
            })
    }

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        self.shared
            .record(Observation::Enumerate)
            .and_then(|()| self.shared.advance(self.enumeration_cost))
            .map_err(TransportError::Read)?;
        if let Some(snapshot) = self.snapshots.pop_front() {
            self.snapshot = snapshot;
        }
        Ok(self.snapshot.clone())
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
            + self
                .shared
                .elapsed
                .lock()
                .map_or(Duration::ZERO, |elapsed| *elapsed)
    }

    fn wait(&mut self, duration: Duration) -> impl Future<Output = ()> {
        std::future::poll_fn(move |_| {
            let result = self
                .shared
                .record(Observation::Wait(duration))
                .and_then(|()| self.shared.advance(duration));
            assert!(result.is_ok(), "record simulated wait: {result:?}");
            self.waits += 1;
            if let Some((ordinal, cancelled)) = &self.cancel_on_wait
                && *ordinal == self.waits
            {
                cancelled.store(true, Ordering::Relaxed);
            }
            std::task::Poll::Ready(())
        })
    }
}

fn endpoint() -> SerialCandidate {
    SerialCandidate {
        path: "/dev/cu.readiness-panel".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_PANEL_PID),
    }
}

fn identity() -> Result<Identity, Box<dyn std::error::Error + Send + Sync>> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.02")?,
        radio_type: RadioType::new("K,2,1")?,
    })
}

fn ready_script() -> MockTransport {
    let mut script = MockTransport::new();
    script.expect(b"ID\r", b"ID TM-D750\r");
    script.expect(b"FV\r", b"FV 1.02\r");
    script.expect(b"TY\r", b"TY K,2,1\r");
    script
}

fn silent_script() -> MockTransport {
    let mut script = MockTransport::new();
    script.expect_hang(b"ID\r");
    script
}

async fn run(
    backend: &mut ReadinessBackend,
    cancelled: &AtomicBool,
) -> Result<ReadinessVerification, Box<dyn std::error::Error + Send + Sync>> {
    run_with_file(backend, tempfile::tempfile()?, cancelled).await
}

async fn run_with_file(
    backend: &mut ReadinessBackend,
    file: File,
    cancelled: &AtomicBool,
) -> Result<ReadinessVerification, Box<dyn std::error::Error + Send + Sync>> {
    let recorder = Recorder::named(
        file,
        Arc::new(AtomicBool::new(false)),
        "post-exit-transcript.jsonl",
    );
    Ok(verify_readiness(
        backend,
        &endpoint(),
        kenwood_tmd750::transport::DEFAULT_BAUD,
        &identity()?,
        None,
        recorder,
        cancelled,
    )
    .await)
}

fn attempts(report: &ReadinessVerification) -> Result<Vec<Value>, serde_json::Error> {
    let value = serde_json::to_value(report)?;
    Ok(value
        .get("attempts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

#[tokio::test]
async fn silent_id_then_matching_identity_retries_only_after_release_and_reselection() -> TestResult
{
    let mut backend = ReadinessBackend::new([silent_script(), ready_script()]);
    let report = run(&mut backend, &AtomicBool::new(false)).await?;
    assert!(
        report.succeeded(),
        "later complete identity qualifies: {report:?}"
    );
    backend.assert_wire(&[&[b"ID\r"], &[b"ID\r", b"FV\r", b"TY\r"]])?;
    let attempts = attempts(&report)?;
    assert_eq!(attempts.len(), 2, "retain both attempts in the report");
    for attempt in &attempts {
        assert!(
            attempt.get("outcome").is_some(),
            "each attempt has its own outcome"
        );
        assert!(
            attempt
                .get("enumerations")
                .and_then(Value::as_array)
                .is_some_and(|rows| !rows.is_empty()),
            "each attempt retains its endpoint observations"
        );
    }
    assert!(
        attempts
            .first()
            .and_then(|attempt| attempt.pointer("/connection/identity"))
            .is_some_and(Value::is_null),
        "a later success does not fabricate identity for the silent attempt"
    );
    assert_eq!(
        attempts
            .first()
            .and_then(|attempt| attempt.pointer("/outcome/status"))
            .and_then(Value::as_str),
        Some("failed"),
        "retain the failed readiness observation even after eventual success"
    );
    assert_eq!(
        attempts
            .first()
            .and_then(|attempt| attempt.pointer("/outcome/stage"))
            .and_then(Value::as_str),
        Some("identity"),
        "the prior identity timeout retains its original failure stage"
    );
    assert_eq!(
        attempts
            .first()
            .and_then(|attempt| attempt.get("retry_admission"))
            .and_then(Value::as_str),
        Some("not_ready"),
        "the report says that another attempt followed"
    );
    assert_eq!(
        attempts
            .last()
            .and_then(|attempt| attempt.pointer("/outcome/status"))
            .and_then(Value::as_str),
        Some("matched"),
        "the successful tuple belongs to its own attempt"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn repeated_silence_ends_with_the_budget() -> TestResult {
    let mut backend = ReadinessBackend::new((0..40).map(|_| silent_script()));
    let report = run(&mut backend, &AtomicBool::new(false)).await?;
    assert!(!report.succeeded(), "silence cannot qualify identity");
    assert!(
        matches!(
            report.outcome,
            VerificationOutcome::Failed {
                stage: VerificationStage::Readiness,
                ..
            }
        ),
        "the final outcome names the exhausted budget, not the last CAT attempt"
    );
    let attempts = attempts(&report)?;
    assert_eq!(
        attempts.len(),
        backend.opens,
        "every attempt is in the report"
    );
    // The host's clock moves by two seconds from one attempt to the next.
    assert!((20..=25).contains(&attempts.len()), "{}", attempts.len());
    assert!(u64::try_from(attempts.len())? <= readiness::MAXIMUM_OPEN_ATTEMPTS);
    let identity_only: &[&[u8]] = &[b"ID\r"];
    backend.assert_wire(&vec![identity_only; attempts.len()])?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_incomplete_or_strange_answer_is_asked_for_again() -> TestResult {
    let mut partial = MockTransport::new();
    partial.expect_partial_then_hang(b"ID\r", b"ID TM-");
    let mut firmware = MockTransport::new();
    firmware.expect(b"ID\r", b"ID TM-D750\r");
    firmware.expect_hang(b"FV\r");
    let mut radio_type = MockTransport::new();
    radio_type.expect(b"ID\r", b"ID TM-D750\r");
    radio_type.expect(b"FV\r", b"FV 1.02\r");
    radio_type.expect_hang(b"TY\r");
    // An `ID` follows what a radio that has answered before does not answer.
    for _ in 0..3 {
        firmware.expect_hang(b"ID\r");
        radio_type.expect_hang(b"ID\r");
    }
    let mut ended = MockTransport::new();
    ended.expect_eof(b"ID\r");
    let mut cases: Vec<(MockTransport, &[&[u8]])> = vec![
        (partial, &[b"ID\r"]),
        (firmware, &[b"ID\r", b"FV\r", b"ID\r", b"ID\r", b"ID\r"]),
        (
            radio_type,
            &[b"ID\r", b"FV\r", b"TY\r", b"ID\r", b"ID\r", b"ID\r"],
        ),
        (ended, &[b"ID\r"]),
    ];
    // Only a refused `ID` is sent once more, on the same connection.
    let strange: [(&[u8], &[&[u8]]); 3] = [
        (b"ID unknown\r", &[b"ID\r"]),
        (b"?\r", &[b"ID\r", b"ID\r"]),
        (b"\r", &[b"ID\r"]),
    ];
    for (response, commands) in strange {
        let mut script = MockTransport::new();
        script.expect(b"ID\r", response);
        cases.push((script, commands));
    }
    for (script, commands) in cases {
        let mut backend = ReadinessBackend::new([script, ready_script()]);
        let report = run(&mut backend, &AtomicBool::new(false)).await?;
        assert!(report.succeeded(), "{report:?}");
        backend.assert_wire(&[commands, &[b"ID\r", b"FV\r", b"TY\r"]])?;
    }
    Ok(())
}

#[tokio::test]
async fn complete_but_different_firmware_never_retries() -> TestResult {
    let mut script = MockTransport::new();
    script.expect(b"ID\r", b"ID TM-D750\r");
    script.expect(b"FV\r", b"FV 1.03\r");
    script.expect(b"TY\r", b"TY K,2,1\r");
    let mut backend = ReadinessBackend::new([script, ready_script()]);
    let report = run(&mut backend, &AtomicBool::new(false)).await?;
    assert!(
        matches!(
            report.outcome,
            VerificationOutcome::Failed {
                stage: VerificationStage::IdentityMismatch,
                ..
            }
        ),
        "the full identity tuple must match: {report:?}"
    );
    backend.assert_wire(&[&[b"ID\r", b"FV\r", b"TY\r"]])?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_breaks_is_opened_again() -> TestResult {
    for fault in [
        Fault::Read,
        Fault::Write,
        Fault::WriteTimeout,
        Fault::InvalidReadCount,
        Fault::Close,
        Fault::CloseTimeout,
    ] {
        let mut backend = ReadinessBackend::new([silent_script(), ready_script()]);
        backend.first()?.fault = fault;
        let report = run(&mut backend, &AtomicBool::new(false)).await?;
        assert!(report.succeeded(), "{fault:?}: {report:?}");
        backend.assert_wire(&[&[b"ID\r"], &[b"ID\r", b"FV\r", b"TY\r"]])?;
    }
    Ok(())
}

#[tokio::test]
async fn a_port_that_does_not_open_yet_is_tried_again() -> TestResult {
    let mut backend = ReadinessBackend::new([ready_script()]);
    backend.open_errors =
        VecDeque::from([io::ErrorKind::PermissionDenied, io::ErrorKind::ResourceBusy]);
    let report = run(&mut backend, &AtomicBool::new(false)).await?;
    assert!(report.succeeded(), "{report:?}");
    backend.assert_wire(&[&[b"ID\r", b"FV\r", b"TY\r"]])?;
    let attempts = attempts(&report)?;
    assert_eq!(attempts.len(), 3);
    for attempt in attempts.iter().take(2) {
        for (pointer, expected) in [
            ("/connection/open/status", "failed"),
            ("/outcome/stage", "open"),
            ("/retry_admission", "not_ready"),
        ] {
            assert_eq!(
                attempt.pointer(pointer).and_then(Value::as_str),
                Some(expected),
                "{pointer}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_during_silent_id_or_close_prevents_another_attempt() -> TestResult {
    for during_write in [true, false] {
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut backend = ReadinessBackend::new([silent_script(), ready_script()]);
        if during_write {
            backend.first()?.cancel_on_write = Some(Arc::clone(&cancelled));
        } else {
            backend.first()?.cancel_on_close = Some(Arc::clone(&cancelled));
        }
        let report = run(&mut backend, &cancelled).await?;
        assert!(!report.succeeded(), "cancelled readiness cannot succeed");
        backend.assert_wire(&[&[b"ID\r"]])?;
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_during_identity_finishes_tuple_and_close() -> TestResult {
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut backend = ReadinessBackend::new([ready_script(), ready_script()]);
    backend.first()?.cancel_on_write = Some(Arc::clone(&cancelled));
    let report = run(&mut backend, &cancelled).await?;
    assert!(
        !report.succeeded(),
        "cancellation remains visible after a complete tuple"
    );
    backend.assert_wire(&[&[b"ID\r", b"FV\r", b"TY\r"]])?;
    Ok(())
}

#[tokio::test]
async fn cancellation_before_work_or_during_settle_prevents_open() -> TestResult {
    for initially_cancelled in [true, false] {
        let cancelled = Arc::new(AtomicBool::new(initially_cancelled));
        let mut backend = ReadinessBackend::new([ready_script()]);
        backend.cancel_on_wait = Some((1, Arc::clone(&cancelled)));
        let report = run(&mut backend, &cancelled).await?;
        assert!(
            !report.succeeded(),
            "cancelled workflow cannot qualify identity"
        );
        backend.assert_wire(&[])?;
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_during_retry_wait_prevents_another_open() -> TestResult {
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut backend = ReadinessBackend::new([silent_script(), ready_script()]);
    backend.cancel_on_wait = Some((2, Arc::clone(&cancelled)));
    let report = run(&mut backend, &cancelled).await?;
    assert!(
        matches!(report.outcome, VerificationOutcome::Cancelled),
        "cancellation at the retry boundary remains explicit"
    );
    backend.assert_wire(&[&[b"ID\r"]])?;
    Ok(())
}

#[tokio::test]
async fn another_port_with_the_old_path_is_never_opened() -> TestResult {
    let mut changed = endpoint();
    changed.pid = Some(TMD750_MAIN_PID);
    let mut backend = ReadinessBackend::new([silent_script(), ready_script()]);
    backend.snapshots = VecDeque::from([vec![endpoint()], vec![changed]]);
    let report = run(&mut backend, &AtomicBool::new(false)).await?;
    assert!(
        matches!(
            report.outcome,
            VerificationOutcome::Failed {
                stage: VerificationStage::Enumeration,
                ..
            }
        ),
        "{report:?}"
    );
    backend.assert_wire(&[&[b"ID\r"]])?;
    Ok(())
}

#[tokio::test]
async fn insufficient_identity_and_close_budget_prevents_open() -> TestResult {
    let mut backend = ReadinessBackend::new([ready_script()]);
    backend.enumeration_cost = Duration::from_secs(50);
    let report = run(&mut backend, &AtomicBool::new(false)).await?;
    assert!(
        !report.succeeded(),
        "reserve complete identity and cleanup before open"
    );
    backend.assert_wire(&[])?;
    Ok(())
}

#[tokio::test]
async fn deadline_expiry_during_open_still_closes_without_cat() -> TestResult {
    let mut backend = ReadinessBackend::new([ready_script()]);
    backend.open_cost = Duration::from_secs(61);
    let report = run(&mut backend, &AtomicBool::new(false)).await?;
    assert!(
        !report.succeeded(),
        "an expired dispatch deadline forbids CAT"
    );
    backend.assert_wire(&[&[]])?;
    Ok(())
}

#[tokio::test]
async fn attempt_and_cleanup_time_consume_the_shared_retry_budget() -> TestResult {
    let mut backend = ReadinessBackend::new([silent_script(), ready_script()]);
    backend.first()?.close_cost = Duration::from_secs(49);
    let report = run(&mut backend, &AtomicBool::new(false)).await?;
    assert!(!report.succeeded(), "a new retry cannot reset the deadline");
    backend.assert_wire(&[&[b"ID\r"]])?;
    Ok(())
}

#[tokio::test]
async fn capture_failure_before_open_blocks_dispatch_with_independent_cancel_flags() -> TestResult {
    let file = tempfile::NamedTempFile::new()?;
    let mut backend = ReadinessBackend::new([ready_script()]);
    let cancelled = AtomicBool::new(false);
    let report = run_with_file(&mut backend, File::open(file.path())?, &cancelled).await?;
    assert!(
        !report.succeeded(),
        "capture failure prevents qualification"
    );
    assert!(
        !report.transcript.complete,
        "failed recording remains visible"
    );
    assert!(
        !cancelled.load(Ordering::Relaxed),
        "the user flag is independent"
    );
    backend.assert_wire(&[])?;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn synchronization_failure_after_silent_identity_prevents_retry() -> TestResult {
    let mut backend = ReadinessBackend::new([silent_script(), ready_script()]);
    let file = std::fs::OpenOptions::new().write(true).open("/dev/null")?;
    let report = run_with_file(&mut backend, file, &AtomicBool::new(false)).await?;
    assert!(!report.succeeded(), "retry requires synchronized evidence");
    assert!(
        !report.transcript.complete,
        "synchronization failure is capture failure"
    );
    backend.assert_wire(&[&[b"ID\r"]])?;
    Ok(())
}

async fn run_gateway_off(
    backend: &mut ReadinessBackend,
    cancelled: &AtomicBool,
) -> Result<ReadinessVerification, Box<dyn std::error::Error + Send + Sync>> {
    let recorder = Recorder::named(
        tempfile::tempfile()?,
        Arc::new(AtomicBool::new(false)),
        "post-exit-transcript.jsonl",
    );
    Ok(verify_readiness(
        backend,
        &endpoint(),
        kenwood_tmd750::transport::DEFAULT_BAUD,
        &identity()?,
        Some(DvGatewayMode::Off),
        recorder,
        cancelled,
    )
    .await)
}

fn gateway_script(gateway: &[u8]) -> MockTransport {
    let mut script = ready_script();
    script.expect(b"GW\r", gateway);
    script
}

#[tokio::test]
async fn gateway_off_goal_queries_gw_after_a_silent_retry_and_reports_evidence() -> TestResult {
    let mut backend = ReadinessBackend::new([silent_script(), gateway_script(b"GW 0\r")]);
    let report = run_gateway_off(&mut backend, &AtomicBool::new(false)).await?;
    assert!(
        report.succeeded(),
        "matched tuple then Gateway Off qualifies: {report:?}"
    );
    backend.assert_wire(&[&[b"ID\r"], &[b"ID\r", b"FV\r", b"TY\r", b"GW\r"]])?;
    let (observed, mode) = report
        .gateway_off_evidence()
        .ok_or("Gateway Off evidence missing")?;
    assert_eq!(observed, &identity()?, "evidence carries the fresh tuple");
    assert_eq!(mode, DvGatewayMode::Off, "evidence carries Gateway Off");
    let value = serde_json::to_value(&report)?;
    assert_eq!(
        value
            .pointer("/required_gateway_mode/state")
            .and_then(Value::as_str),
        Some("off"),
        "the report names the required Gateway state"
    );
    assert_eq!(
        value
            .get("attempt_allowance_milliseconds")
            .and_then(Value::as_u64),
        Some(milliseconds(GATEWAY_ATTEMPT_ALLOWANCE)),
        "the allowance covers the GW exchange"
    );
    assert!(
        GATEWAY_ATTEMPT_ALLOWANCE > ATTEMPT_ALLOWANCE,
        "the GW exchange extends the per-attempt allowance"
    );
    let attempts = attempts(&report)?;
    assert_eq!(
        attempts
            .last()
            .and_then(|attempt| attempt.pointer("/connection/gateway_mode/state"))
            .and_then(Value::as_str),
        Some("off"),
        "the matching attempt records the Gateway read"
    );
    assert!(
        attempts
            .first()
            .and_then(|attempt| attempt.pointer("/connection/gateway_mode"))
            .is_none(),
        "the silent attempt sends no GW"
    );
    Ok(())
}

#[tokio::test]
async fn gateway_mismatch_after_a_matched_tuple_never_retries() -> TestResult {
    let mut backend = ReadinessBackend::new([gateway_script(b"GW 2\r"), gateway_script(b"GW 0\r")]);
    let report = run_gateway_off(&mut backend, &AtomicBool::new(false)).await?;
    assert!(!report.succeeded(), "Terminal after exit must not qualify");
    assert!(
        matches!(
            report.outcome,
            VerificationOutcome::Failed {
                stage: VerificationStage::GatewayMismatch,
                ..
            }
        ),
        "{:?}",
        report.outcome
    );
    assert!(
        report.gateway_off_evidence().is_none(),
        "a mismatch yields no evidence"
    );
    backend.assert_wire(&[&[b"ID\r", b"FV\r", b"TY\r", b"GW\r"]])?;
    Ok(())
}

#[tokio::test]
async fn identity_only_reacquisition_reports_no_gateway_requirement() -> TestResult {
    let mut backend = ReadinessBackend::new([ready_script()]);
    let report = run(&mut backend, &AtomicBool::new(false)).await?;
    assert!(report.succeeded(), "{report:?}");
    assert!(
        report.gateway_off_evidence().is_none(),
        "identity-only checks carry no Gateway evidence"
    );
    assert!(
        serde_json::to_value(&report)?
            .get("required_gateway_mode")
            .is_none(),
        "identity-only reports omit the Gateway requirement"
    );
    Ok(())
}
