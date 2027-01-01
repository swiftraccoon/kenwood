//! Tests for the probe and backup workflows over mock connections that record
//! every open, write, close and drop.

use super::*;
use std::collections::VecDeque;
use std::error::Error as StdError;
use std::sync::Mutex;

use kenwood_tmd750::protocol::mcp::{ACK, Header};
use kenwood_tmd750::radio::backup::{McpBackupOutcome, McpBackupReport};
use kenwood_tmd750::transport::{DEFAULT_BAUD, KENWOOD_VID, TMD750_MAIN_PID, TMD750_PANEL_PID};
use kenwood_tmd750::types::{Address, Page, Region};
use kenwood_tmd750::{MemoryPart, Profile};
use kenwood_transport::{MockTransport, TransportError};
use other_ports::fixture::{COMPLETE, COMPLETED_AT_THE_PANEL, ENDED_AT_THE_PANEL, WithPanel};
use reconnect::{VerificationOutcome, VerificationStage};
use serde_json::json;
use wlan::fixture::looks_for_wlan;

type TestResult = Result<(), Box<dyn StdError + Send + Sync>>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Observation {
    Open(usize, String, u32),
    Write(usize, Vec<u8>),
    Close(usize),
    Dropped(usize),
    Enumerate,
    Wait(Duration),
}

type Observations = Arc<Mutex<Vec<Observation>>>;

#[derive(Debug)]
struct ObservedConnection {
    id: usize,
    mock: MockTransport,
    observations: Observations,
    close_failure: Option<io::ErrorKind>,
    cancel_on_write: Option<(Vec<u8>, Arc<AtomicBool>)>,
    cancel_on_close: Option<Arc<AtomicBool>>,
}

impl ObservedConnection {
    fn new(id: usize, mock: MockTransport, observations: Observations) -> Self {
        Self {
            id,
            mock,
            observations,
            close_failure: None,
            cancel_on_write: None,
            cancel_on_close: None,
        }
    }

    fn record(&self, observation: Observation) -> Result<(), TransportError> {
        self.observations
            .lock()
            .map_err(|_| TransportError::Read(io::Error::other("test observation log poisoned")))?
            .push(observation);
        Ok(())
    }
}

impl Transport for ObservedConnection {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.record(Observation::Write(self.id, data.to_vec()))?;
        self.mock.write(data).await?;
        if let Some((trigger, cancelled)) = &self.cancel_on_write
            && data == trigger
        {
            cancelled.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        self.mock.read(buffer).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.record(Observation::Close(self.id))?;
        if let Some(cancelled) = &self.cancel_on_close {
            cancelled.store(true, Ordering::Relaxed);
        }
        if let Some(kind) = self.close_failure {
            return Err(TransportError::Disconnected(io::Error::new(
                kind,
                "scripted close failure",
            )));
        }
        self.mock.close().await
    }
}

impl Drop for ObservedConnection {
    fn drop(&mut self) {
        if let Ok(mut observations) = self.observations.lock() {
            observations.push(Observation::Dropped(self.id));
        }
    }
}

#[derive(Debug)]
struct FakeBackend {
    connections: VecDeque<Result<ObservedConnection, TransportError>>,
    snapshots: VecDeque<Vec<SerialCandidate>>,
    /// The lists that follow once a connection was opened.
    after_open: VecDeque<Vec<SerialCandidate>>,
    last_snapshot: Vec<SerialCandidate>,
    observations: Observations,
    elapsed: Duration,
    opens: usize,
    cancel_on_wait: Option<Arc<AtomicBool>>,
}

impl FakeBackend {
    fn new(original: MockTransport, fresh: MockTransport, observations: Observations) -> Self {
        Self {
            connections: VecDeque::from([
                Ok(ObservedConnection::new(
                    0,
                    original,
                    Arc::clone(&observations),
                )),
                Ok(ObservedConnection::new(1, fresh, Arc::clone(&observations))),
            ]),
            snapshots: VecDeque::new(),
            after_open: VecDeque::new(),
            last_snapshot: vec![endpoint()],
            observations,
            elapsed: Duration::ZERO,
            opens: 0,
            cancel_on_wait: None,
        }
    }

    fn record(&self, observation: Observation) {
        if let Ok(mut observations) = self.observations.lock() {
            observations.push(observation);
        }
    }
}

impl Backend for FakeBackend {
    type Connection = ObservedConnection;

    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        baud: std::num::NonZeroU32,
    ) -> Result<Self::Connection, TransportError> {
        self.record(Observation::Open(
            self.opens,
            endpoint.path.clone(),
            baud.get(),
        ));
        self.opens += 1;
        self.snapshots.append(&mut self.after_open);
        self.connections
            .pop_front()
            .ok_or_else(|| TransportError::Open {
                path: endpoint.path.clone(),
                source: io::Error::other("unexpected extra open attempt"),
            })?
    }

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        self.record(Observation::Enumerate);
        if let Some(snapshot) = self.snapshots.pop_front() {
            self.last_snapshot = snapshot;
        }
        Ok(self.last_snapshot.clone())
    }

    fn now(&self) -> Duration {
        self.elapsed
    }

    fn wait(&mut self, duration: Duration) -> impl Future<Output = ()> {
        std::future::poll_fn(move |_| {
            self.record(Observation::Wait(duration));
            self.elapsed = self.elapsed.saturating_add(duration);
            if let Some(cancelled) = &self.cancel_on_wait {
                cancelled.store(true, Ordering::Relaxed);
            }
            std::task::Poll::Ready(())
        })
    }
}

fn endpoint() -> SerialCandidate {
    SerialCandidate {
        path: "/dev/cu.selected-radio".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_MAIN_PID),
    }
}

fn panel_endpoint() -> SerialCandidate {
    SerialCandidate {
        path: "/dev/cu.selected-panel".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_PANEL_PID),
    }
}

fn identity(mock: &mut MockTransport, firmware: &[u8]) {
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", firmware);
    mock.expect(b"TY\r", b"TY K,2,1\r");
}

fn read(mock: &mut MockTransport, page: Page) {
    let mut reply = Header::write_request(page).to_vec();
    reply.extend(vec![0x42; page.len()]);
    mock.expect(&Header::read_request(page), &reply);
    mock.expect(&[ACK], &[ACK]);
}

/// A radio that does not transmit, and enters programming mode.
fn entered_script() -> MockTransport {
    let mut mock = MockTransport::new();
    identity(&mut mock, b"FV 1.02\r");
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
    mock.expect(b"0M PROGRAM\r", b"0M\r");
    mock
}

/// The script of a probe up to its end.
fn probed_script() -> Result<MockTransport, Box<dyn StdError + Send + Sync>> {
    let mut mock = entered_script();
    read(&mut mock, Page::new(Address::new(8)?, 40)?);
    read(&mut mock, Page::new(Address::new(327_681)?, 255)?);
    Ok(mock)
}

fn original_script() -> Result<MockTransport, Box<dyn StdError + Send + Sync>> {
    let mut mock = probed_script()?;
    mock.expect(b"E", &[ACK]);
    Ok(mock)
}

fn fresh_script(firmware: &[u8]) -> MockTransport {
    let mut mock = MockTransport::new();
    identity(&mut mock, firmware);
    mock
}

fn observations(log: &Observations) -> Result<Vec<Observation>, Box<dyn StdError + Send + Sync>> {
    Ok(log
        .lock()
        .map_err(|_| "test observation log poisoned")?
        .clone())
}

fn writes(observed: &[Observation], id: usize) -> Vec<Vec<u8>> {
    observed
        .iter()
        .filter_map(|observation| match observation {
            Observation::Write(connection, bytes) if *connection == id => Some(bytes.clone()),
            _ => None,
        })
        .collect()
}

fn expected_original_writes() -> Vec<Vec<u8>> {
    [
        b"ID\r".as_slice(),
        b"FV\r",
        b"TY\r",
        b"SQ 0\r",
        b"SQ 0,7\r",
        b"0M PROGRAM\r",
        &[b'R', 0, 0, 8, 40],
        &[ACK],
        &[b'R', 5, 0, 1, 255],
        &[ACK],
        b"E",
    ]
    .into_iter()
    .map(<[u8]>::to_vec)
    .collect()
}

fn expected_identity_writes() -> Vec<Vec<u8>> {
    [b"ID\r", b"FV\r", b"TY\r"]
        .map(|bytes| bytes.to_vec())
        .to_vec()
}

fn position(
    observed: &[Observation],
    needle: &Observation,
) -> Result<usize, Box<dyn StdError + Send + Sync>> {
    observed
        .iter()
        .position(|observation| observation == needle)
        .ok_or_else(|| format!("required observation missing: {needle:?}").into())
}

fn assert_no_fresh_open(observed: &[Observation]) {
    assert_eq!(
        observed
            .iter()
            .filter(|event| matches!(event, Observation::Open(..)))
            .count(),
        1,
        "ineligible verification must not open a second handle"
    );
    assert!(
        writes(observed, 1).is_empty(),
        "ineligible verification must not send fresh CAT"
    );
}

#[derive(Debug)]
struct Harness {
    _directory: tempfile::TempDir,
    backend: FakeBackend,
    captures: Option<WorkflowCaptures>,
    cancelled: Arc<AtomicBool>,
    log: Observations,
}

impl Harness {
    async fn run_backup(
        &mut self,
    ) -> Result<backup::WorkflowResult, Box<dyn StdError + Send + Sync>> {
        self.run_backup_on(&endpoint(), backup::Scope::STANDARD)
            .await
    }

    async fn run_backup_on(
        &mut self,
        selected: &SerialCandidate,
        scope: backup::Scope,
    ) -> Result<backup::WorkflowResult, Box<dyn StdError + Send + Sync>> {
        let captures = self
            .captures
            .take()
            .ok_or("workflow capture already consumed")?;
        Ok(backup::run_workflow(
            &mut self.backend,
            selected,
            DEFAULT_BAUD,
            scope,
            captures.original,
            captures.post_exit,
            &self.cancelled,
        )
        .await)
    }

    fn new(
        original: MockTransport,
        fresh: MockTransport,
    ) -> Result<Self, Box<dyn StdError + Send + Sync>> {
        let directory = tempfile::tempdir()?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let artifacts = Artifacts::create(
            CaptureKind::Mcp,
            Some(&directory.path().join("capture")),
            Arc::clone(&cancelled),
        )?;
        let post_exit = artifacts.reserve_post_exit(Arc::clone(&cancelled))?;
        let log = Arc::new(Mutex::new(Vec::new()));
        Ok(Self {
            _directory: directory,
            backend: FakeBackend::new(original, fresh, Arc::clone(&log)),
            captures: Some(WorkflowCaptures {
                original: artifacts.transcript,
                post_exit,
            }),
            cancelled,
            log,
        })
    }

    fn connection(
        &mut self,
        id: usize,
    ) -> Result<&mut ObservedConnection, Box<dyn StdError + Send + Sync>> {
        self.backend
            .connections
            .get_mut(id)
            .and_then(|connection| connection.as_mut().ok())
            .ok_or_else(|| format!("scripted connection {id} missing").into())
    }

    /// Add a connection for the next open after those that are there.
    fn add_connection(&mut self, script: MockTransport) {
        let id = self.backend.connections.len();
        let connection = ObservedConnection::new(id, script, Arc::clone(&self.log));
        self.backend.connections.push_back(Ok(connection));
    }

    async fn run(&mut self) -> Result<WorkflowResult, Box<dyn StdError + Send + Sync>> {
        self.run_on(&endpoint()).await
    }

    async fn run_on(
        &mut self,
        selected: &SerialCandidate,
    ) -> Result<WorkflowResult, Box<dyn StdError + Send + Sync>> {
        let captures = self
            .captures
            .take()
            .ok_or("workflow capture already consumed")?;
        Ok(run_workflow(
            &mut self.backend,
            selected,
            DEFAULT_BAUD,
            captures,
            &self.cancelled,
        )
        .await)
    }
}

fn backup_script() -> MockTransport {
    backup_script_with(&[])
}

/// The script of a backup that reads the pages of `parts` too.
fn backup_script_with(parts: &[MemoryPart]) -> MockTransport {
    let mut mock = backed_up_script(parts);
    mock.expect(b"E", &[ACK]);
    mock
}

/// The same up to its end.
fn backed_up_script(parts: &[MemoryPart]) -> MockTransport {
    let mut mock = entered_script();
    let is_picture = |part: &MemoryPart| matches!(part, MemoryPart::StartupPicture(_));
    if parts.iter().any(is_picture) {
        looks_for_wlan(&mut mock, false);
    }
    read_configuration(&mut mock, parts);
    mock
}

/// The script of a backup at the port of the panel, where WLAN has to be off.
fn panel_backup_script() -> MockTransport {
    let mut mock = entered_script();
    looks_for_wlan(&mut mock, false);
    read_configuration(&mut mock, &[]);
    mock.expect(b"E", &[ACK]);
    mock
}

fn read_configuration(mock: &mut MockTransport, parts: &[MemoryPart]) {
    let standard = kenwood_tmd750::protocol::mcp::regions::menu_regions();
    let standard = standard.into_iter().flat_map(Region::pages);
    for page in standard.chain(parts.iter().flat_map(|part| part.pages())) {
        read(mock, page);
    }
}

#[tokio::test(start_paused = true)]
async fn backup_reads_complete_scope_then_retires_handle_before_fresh_cat() -> TestResult {
    let mut harness = Harness::new(backup_script(), fresh_script(b"FV 1.02\r"))?;
    let result = harness.run_backup().await?;
    assert!(
        result.succeeded(),
        "full configuration workflow must succeed"
    );
    let backup = result.backup.as_ref().ok_or("backup evidence missing")?;
    assert!(
        backup.has_complete_configuration(),
        "every configured page is required"
    );
    let observed = observations(&harness.log)?;
    assert_eq!(writes(&observed, 1), expected_identity_writes());
    assert!(
        position(&observed, &Observation::Dropped(0))?
            < position(&observed, &Observation::Enumerate)?,
        "old handle must be retired before enumeration"
    );
    let original = writes(&observed, 0);
    assert_eq!(
        original.last(),
        Some(&b"E".to_vec()),
        "no old-handle CAT after exit"
    );
    assert!(
        original
            .iter()
            .all(|bytes| !matches!(bytes.first(), Some(b'W' | b'Z'))),
        "backup must never write or fill memory"
    );
    assert_eq!(
        position(&observed, &Observation::Open(0, endpoint().path, 9_600))?,
        0,
        "the main-unit endpoint opens without a settle wait"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn panel_endpoint_backup_enters_only_after_the_endpoint_settled() -> TestResult {
    let mut harness = Harness::new(panel_backup_script(), fresh_script(b"FV 1.02\r"))?;
    harness.backend.last_snapshot = vec![panel_endpoint()];
    let result = harness
        .run_backup_on(&panel_endpoint(), backup::Scope::STANDARD)
        .await?;
    assert!(result.succeeded(), "{result:?}");
    let observed = observations(&harness.log)?;
    let opened = position(
        &observed,
        &Observation::Open(0, panel_endpoint().path, 9_600),
    )?;
    let before = observed.get(..opened).ok_or("open position")?;
    assert_eq!(
        before
            .iter()
            .filter(|observation| **observation == Observation::Wait(Duration::from_secs(1)))
            .count(),
        10,
        "the entry waits ten one-second polls of continuous enumeration"
    );
    assert!(
        before
            .iter()
            .filter(|observation| **observation == Observation::Enumerate)
            .count()
            > 10,
        "every poll enumerates the endpoint"
    );
    assert!(
        result.transcript.complete,
        "the settle wait is recorded in the session transcript"
    );
    Ok(())
}

/// The radio is in PM1. The panel keeps the pictures, so a backup with them
/// asks at the main unit's port, too. No other one does there: the scripts of
/// the other tests would refuse it.
#[tokio::test(start_paused = true)]
async fn a_backup_that_needs_the_panel_reads_nothing_with_wlan_on() -> TestResult {
    for (endpoint, scope) in [
        (panel_endpoint(), backup::Scope::STANDARD),
        (endpoint(), scope(&["--startup-pictures"])?),
    ] {
        let mut script = entered_script();
        looks_for_wlan(&mut script, true);
        script.expect(b"E", &[ACK]);
        let mut harness = Harness::new(script, fresh_script(b"FV 1.02\r"))?;
        harness.backend.last_snapshot = vec![endpoint.clone()];
        let result = harness.run_backup_on(&endpoint, scope).await?;
        assert!(!result.succeeded(), "{result:?}");
        let observed = observations(&harness.log)?;
        assert_no_fresh_open(&observed);
        assert_eq!(writes(&observed, 0).last(), Some(&b"E".to_vec()));

        let directory = tempfile::tempdir()?;
        let report = std::fs::read(saved(directory.path(), &endpoint, result)?)?;
        let report: serde_json::Value = serde_json::from_slice(&report)?;
        assert_eq!(report.pointer("/backup/exit"), Some(&"acknowledged".into()));
        assert_eq!(report.pointer("/backup/segments"), Some(&json!([])));
        assert_eq!(
            report.pointer("/backup/outcome"),
            Some(&json!({
                "status": "wlan_on",
                "slot": 1,
                "error": {
                    "message": "WLAN (Menu 710) is on in PM1, and the operation panel can crash \
                        before this is done; turn it off first, with mcp wlan off over USB or at \
                        the radio, or make a backup without --startup-pictures at the USB port \
                        of the main unit",
                    "causes": [],
                },
            }))
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn backup_partial_page_failure_retains_prior_page_without_exit_or_reconnect() -> TestResult {
    let mut original = entered_script();
    read(&mut original, Page::new(Address::new(8)?, 40)?);
    original.expect(&[b'R', 0, 0, 56, 200], &[b'W', 0, 0, 57, 200]);
    let mut harness = Harness::new(original, fresh_script(b"FV 1.02\r"))?;
    let result = harness.run_backup().await?;
    let backup = result.backup.as_ref().ok_or("backup evidence missing")?;
    assert_eq!(backup.segments.len(), 1);
    assert_eq!(backup.exit, SessionExit::RecoveryRequired);
    let observed = observations(&harness.log)?;
    assert_no_fresh_open(&observed);
    assert!(
        !writes(&observed, 0).contains(&b"E".to_vec()),
        "incomplete framing prohibits exit"
    );
    assert!(!result.succeeded(), "partial backup cannot succeed");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn backup_close_failure_keeps_complete_pages_but_prevents_reconnect() -> TestResult {
    let mut harness = Harness::new(backup_script(), fresh_script(b"FV 1.02\r"))?;
    harness.connection(0)?.close_failure = Some(io::ErrorKind::NotConnected);
    let result = harness.run_backup().await?;
    assert!(
        result
            .backup
            .as_ref()
            .is_some_and(McpBackupReport::has_complete_configuration),
        "close failure must not discard completed pages"
    );
    assert_no_fresh_open(&observations(&harness.log)?);
    assert!(
        matches!(
            result.post_exit.outcome,
            VerificationOutcome::Skipped {
                reason: SkipReason::OriginalCloseFailed
            }
        ),
        "close failure blocks fresh traffic"
    );
    assert!(
        !result.succeeded(),
        "failed cleanup prevents overall success"
    );
    Ok(())
}

/// A radio that transmits refuses every change. Ctrl-C ends the wait for the
/// end of the transmission.
#[tokio::test(start_paused = true)]
async fn backup_cancel_while_the_radio_transmits_never_enters() -> TestResult {
    let mut original = MockTransport::new();
    identity(&mut original, b"FV 1.02\r");
    for (reading, change) in [
        (b"SQ 0\r".as_slice(), b"SQ 0,7\r".as_slice()),
        (b"VD\r", b"VD 1\r"),
        (b"GP\r", b"GP 1,0\r"),
    ] {
        original.expect(reading, change);
        for _ in 0..2 {
            original.expect(change, b"N\r");
            original.expect(b"ID\r", b"ID TM-D750\r");
        }
    }
    let mut harness = Harness::new(original, MockTransport::new())?;
    harness.connection(0)?.cancel_on_write =
        Some((b"GP 1,0\r".to_vec(), Arc::clone(&harness.cancelled)));
    let result = harness.run_backup().await?;
    let backup = result.backup.as_ref().ok_or("backup evidence missing")?;
    assert!(
        matches!(backup.outcome, McpBackupOutcome::Cancelled),
        "{backup:?}"
    );
    assert_eq!(backup.exit, SessionExit::NotEntered);
    assert!(
        matches!(
            result.post_exit.outcome,
            VerificationOutcome::Skipped {
                reason: SkipReason::Cancelled
            }
        ),
        "{result:?}"
    );
    assert_no_fresh_open(&observations(&harness.log)?);
    assert!(!result.succeeded(), "a stopped backup cannot succeed");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn backup_cancel_during_old_close_prevents_reconnect() -> TestResult {
    let mut harness = Harness::new(backup_script(), fresh_script(b"FV 1.02\r"))?;
    harness.connection(0)?.cancel_on_close = Some(Arc::clone(&harness.cancelled));
    let result = harness.run_backup().await?;
    assert_no_fresh_open(&observations(&harness.log)?);
    assert!(
        matches!(
            result.post_exit.outcome,
            VerificationOutcome::Skipped {
                reason: SkipReason::Cancelled
            }
        ),
        "late cancellation remains observable"
    );
    assert!(!result.succeeded(), "cancellation prevents overall success");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn backup_fresh_identity_mismatch_retains_backup_and_never_retries() -> TestResult {
    let mut harness = Harness::new(backup_script(), fresh_script(b"FV 1.03\r"))?;
    let result = harness.run_backup().await?;
    assert!(
        result
            .backup
            .as_ref()
            .is_some_and(McpBackupReport::has_complete_configuration),
        "fresh mismatch must preserve captured bytes"
    );
    assert_eq!(
        harness.backend.opens, 2,
        "one original and one fresh attempt only"
    );
    assert!(
        matches!(
            result.post_exit.outcome,
            VerificationOutcome::Failed {
                stage: VerificationStage::IdentityMismatch,
                ..
            }
        ),
        "firmware changes must reject identity match"
    );
    assert!(!result.succeeded(), "identity mismatch prevents success");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn backup_silent_id_recovery_preserves_pages_and_roundtrips_the_production_report()
-> TestResult {
    let mut silent = MockTransport::new();
    silent.expect_hang(b"ID\r");
    let mut harness = Harness::new(backup_script(), silent)?;
    harness
        .backend
        .connections
        .push_back(Ok(ObservedConnection::new(
            2,
            fresh_script(b"FV 1.02\r"),
            Arc::clone(&harness.log),
        )));
    let result = harness.run_backup().await?;
    assert!(
        result.succeeded(),
        "silent ID alone permits CAT reacquisition"
    );
    let observed = observations(&harness.log)?;
    assert_eq!(harness.backend.opens, 3);
    assert_eq!(writes(&observed, 1), vec![b"ID\r".to_vec()]);
    assert_eq!(writes(&observed, 2), expected_identity_writes());
    let dropped = position(&observed, &Observation::Dropped(1))?;
    let reopened = position(&observed, &Observation::Open(2, endpoint().path, 9_600))?;
    let between = observed.get(dropped + 1..reopened).ok_or("retry order")?;
    assert!(between.contains(&Observation::Wait(Duration::from_secs(2))));
    assert!(between.contains(&Observation::Enumerate));
    let original = writes(&observed, 0);
    assert_eq!(
        original
            .iter()
            .filter(|bytes| **bytes == b"0M PROGRAM\r")
            .count(),
        1
    );
    assert_eq!(original.iter().filter(|bytes| **bytes == b"E").count(), 1);
    assert!(
        original
            .iter()
            .all(|bytes| !matches!(bytes.first(), Some(b'W' | b'Z')))
    );

    let directory = tempfile::tempdir()?;
    let path = saved(directory.path(), &endpoint(), result)?;
    let original_bytes = std::fs::read(&path)?;
    let document: serde_json::Value = serde_json::from_slice(&original_bytes)?;
    assert_eq!(document.get("format_version"), Some(&serde_json::json!(5)));
    assert_eq!(
        document.pointer("/post_exit_verification/attempts/0/outcome/status"),
        Some(&serde_json::json!("failed")),
    );
    let snapshot = snapshot::Snapshot::load(&path)?;
    assert_eq!(snapshot.identity().firmware.as_str(), "1.02");
    for region in kenwood_tmd750::protocol::mcp::regions::menu_regions() {
        for page in region.pages() {
            assert_eq!(
                snapshot.configuration().bytes(page.region())?,
                vec![0x42; page.len()]
            );
        }
    }
    assert_eq!(std::fs::read(&path)?, original_bytes);
    Ok(())
}

/// Save the report of a backup at `port` as `mcp backup` does, in `directory`.
fn saved(
    directory: &std::path::Path,
    port: &SerialCandidate,
    result: backup::WorkflowResult,
) -> Result<PathBuf, Box<dyn StdError + Send + Sync>> {
    let report = backup::ArtifactReport::new(
        port,
        DEFAULT_BAUD,
        "2026-12-22T00:00:00Z".to_owned(),
        "2026-12-22T00:01:00Z".to_owned(),
        result,
        None,
    );
    let path = directory.join("report.json");
    save_report(&path, &report)?;
    Ok(path)
}

/// The program takes its own report again in whatever way the port and the
/// radio came back after the session.
#[tokio::test(start_paused = true)]
async fn a_saved_backup_loads_exactly_if_its_run_succeeded() -> TestResult {
    let answers = || fresh_script(b"FV 1.02\r");
    let mut silent = MockTransport::new();
    silent.expect_hang(b"ID\r");
    let here = || vec![panel_endpoint()];
    let moved = SerialCandidate {
        path: "/dev/cu.moved-panel".to_owned(),
        ..panel_endpoint()
    };
    for (way, lists, first, second, succeeds) in [
        ("never away", vec![], answers(), None, true),
        ("away", vec![vec![], here()], answers(), None, true),
        (
            "away twice",
            vec![vec![], here(), here(), vec![], here()],
            answers(),
            None,
            true,
        ),
        (
            "back under another path",
            vec![vec![], vec![moved]],
            answers(),
            None,
            true,
        ),
        (
            "silent at first",
            vec![vec![], here()],
            silent,
            Some(answers()),
            true,
        ),
        (
            "back with another firmware",
            vec![vec![], here()],
            fresh_script(b"FV 1.03\r"),
            None,
            false,
        ),
        ("not back", vec![vec![]], answers(), None, false),
    ] {
        let mut harness = Harness::new(panel_backup_script(), first)?;
        if let Some(script) = second {
            harness.add_connection(script);
        }
        harness.backend.last_snapshot = here();
        harness.backend.after_open = lists.into();
        let port = panel_endpoint();
        let result = harness
            .run_backup_on(&port, backup::Scope::STANDARD)
            .await?;
        assert_eq!(
            result.succeeded(),
            succeeds,
            "{way}: {:?}",
            result.post_exit
        );
        let directory = tempfile::tempdir()?;
        let loaded = snapshot::Snapshot::load(&saved(directory.path(), &port, result)?);
        assert_eq!(loaded.is_ok(), succeeds, "{way}: {:?}", loaded.err());
    }
    Ok(())
}

/// The scope of `mcp backup` with `flags`.
fn scope(flags: &[&str]) -> Result<backup::Scope, Box<dyn StdError + Send + Sync>> {
    let words = ["mcp", "backup"].iter().chain(flags);
    let words: Vec<String> = words.map(|word| (*word).to_owned()).collect();
    match parse(&words)? {
        McpCommand::Backup(request) => Ok(request.scope()),
        other => Err(format!("{other:?}").into()),
    }
}

#[tokio::test(start_paused = true)]
async fn a_backup_reads_and_reports_what_its_flags_ask_for() -> TestResult {
    let positions = [MemoryPart::PositionMemory];
    let pictures = Profile::ALL.map(MemoryPart::StartupPicture);
    let both = [positions.as_slice(), &pictures].concat();
    for (flags, parts, label) in [
        (
            &["--position-memory"][..],
            positions.as_slice(),
            "standard_configuration_and_position_memory_without_startup_screen",
        ),
        (
            &["--startup-pictures"],
            &pictures,
            "standard_configuration_and_startup_pictures",
        ),
        (
            &["--startup-pictures", "--position-memory"],
            &both,
            "standard_configuration_position_memory_and_startup_pictures",
        ),
    ] {
        let script = backup_script_with(parts);
        let mut harness = Harness::new(script, fresh_script(b"FV 1.02\r"))?;
        let result = harness.run_backup_on(&endpoint(), scope(flags)?).await?;
        assert!(result.succeeded(), "{flags:?}");
        let directory = tempfile::tempdir()?;
        let path = saved(directory.path(), &endpoint(), result)?;
        let document: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert_eq!(
            (document.get("format_version"), document.get("scope")),
            (
                Some(&serde_json::json!(5)),
                Some(&serde_json::json!(format!(
                    "{label}; unread gaps are absent, not zero-filled"
                )))
            )
        );
        let snapshot = snapshot::Snapshot::load(&path)?;
        let places = pictures.map(|picture| (picture, "/backup/startup_pictures"));
        for (part, key) in places.into_iter().chain([
            (MemoryPart::PositionMemory, "/backup/position_memory"),
            (MemoryPart::AccessPoints, "/backup/access_points"),
        ]) {
            let asked_for = parts.contains(&part);
            assert_eq!(document.pointer(key).is_some(), asked_for, "{key}");
            for page in part.pages() {
                let covered = snapshot.configuration().covers(page.region());
                assert_eq!(covered, asked_for, "{page:?}");
            }
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn wifi_backup_uses_a_separate_report_with_all_four_pages() -> TestResult {
    let script = backup_script_with(&[MemoryPart::AccessPoints]);
    let mut harness = Harness::new(script, fresh_script(b"FV 1.02\r"))?;
    let result = harness
        .run_backup_on(&endpoint(), scope(&["--access-points"])?)
        .await?;
    assert!(result.succeeded(), "Wi-Fi backup complete");
    let directory = tempfile::tempdir()?;
    let path = saved(directory.path(), &endpoint(), result)?;
    assert!(
        snapshot::Snapshot::load(&path).is_err(),
        "no standard exports"
    );
    let snapshot = snapshot::Snapshot::load_wifi(&path)?;
    assert!(
        snapshot
            .configuration()
            .covers(kenwood_tmd750::protocol::mcp::regions::ACCESS_POINT_LIST),
        "whole list"
    );
    assert!(
        scope(&["--access-points", "--startup-pictures"]).is_err(),
        "one private scope"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_backup_without_the_pages_its_flags_ask_for_has_not_succeeded() -> TestResult {
    let mut harness = Harness::new(backup_script(), fresh_script(b"FV 1.02\r"))?;
    let mut result = harness.run_backup().await?;
    assert!(result.succeeded(), "the standard configuration is complete");
    for flag in ["--position-memory", "--startup-pictures", "--access-points"] {
        result.scope = scope(&[flag])?;
        assert!(!result.succeeded(), "{flag}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn backup_silent_id_exhaustion_retains_complete_reads_without_reentering_mcp() -> TestResult {
    let silent = || {
        let mut script = MockTransport::new();
        script.expect_hang(b"ID\r");
        script
    };
    let mut harness = Harness::new(backup_script(), silent())?;
    for _ in 0..40 {
        harness.add_connection(silent());
    }
    let result = harness.run_backup().await?;
    assert!(!result.succeeded());
    assert!(
        result
            .backup
            .as_ref()
            .is_some_and(McpBackupReport::has_complete_configuration)
    );
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Failed {
            stage: VerificationStage::Readiness,
            ..
        }
    ));
    let opens = harness.backend.opens;
    assert!((20..=26).contains(&opens), "{opens}");
    let observed = observations(&harness.log)?;
    for id in 1..opens {
        assert_eq!(writes(&observed, id), vec![b"ID\r".to_vec()]);
        assert!(
            position(&observed, &Observation::Close(id))?
                < position(&observed, &Observation::Dropped(id))?
        );
    }
    let original = writes(&observed, 0);
    assert_eq!(
        original
            .iter()
            .filter(|bytes| **bytes == b"0M PROGRAM\r")
            .count(),
        1
    );
    assert_eq!(original.iter().filter(|bytes| **bytes == b"E").count(), 1);
    assert!(
        original
            .iter()
            .all(|bytes| !matches!(bytes.first(), Some(b'W' | b'Z')))
    );
    Ok(())
}

fn succeeded(result: WorkflowResult) -> bool {
    ArtifactReport {
        format_version: 3,
        software_version: env!("CARGO_PKG_VERSION"),
        started_at_utc: "2026-09-07T00:00:00Z".to_owned(),
        finished_at_utc: "2026-09-07T00:00:01Z".to_owned(),
        endpoint: Endpoint {
            path: endpoint().path,
            usb_vendor_id: Some(KENWOOD_VID),
            usb_product_id: Some(TMD750_MAIN_PID),
            cat_baud: DEFAULT_BAUD,
        },
        transcript: result.transcript,
        probe: result.probe.as_ref().map(ProbeEvidence::from),
        open_error: result.open_error,
        signal_error: None,
        close_error: result.close_error,
        post_exit_verification: result.post_exit,
    }
    .succeeded()
}

#[tokio::test]
async fn success_retires_original_before_one_fresh_identity_and_close() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    let result = harness.run().await?;
    let probe = result
        .probe
        .as_ref()
        .ok_or("original probe evidence missing")?;
    assert!(matches!(
        probe.outcome,
        McpProbeOutcome::AwaitingCatVerification
    ));
    assert_eq!(probe.exit, SessionExit::Acknowledged);
    assert!(
        result.post_exit.succeeded(),
        "a separate fresh identity proof is required"
    );
    let observed = observations(&harness.log)?;
    assert_eq!(writes(&observed, 0), expected_original_writes());
    assert_eq!(writes(&observed, 1), expected_identity_writes());
    assert_eq!(harness.backend.opens, 2);
    let close = position(&observed, &Observation::Close(0))?;
    let drop = position(&observed, &Observation::Dropped(0))?;
    let settle = position(&observed, &Observation::Wait(Duration::from_secs(2)))?;
    let enumerate = position(&observed, &Observation::Enumerate)?;
    let fresh = position(&observed, &Observation::Open(1, endpoint().path, 9_600))?;
    assert!(close < drop && drop < settle && settle < enumerate && enumerate < fresh);
    assert!(
        position(&observed, &Observation::Close(1))?
            < position(&observed, &Observation::Dropped(1))?
    );
    assert!(succeeded(result));
    Ok(())
}

#[tokio::test]
async fn panel_endpoint_probe_enters_only_after_the_endpoint_settled() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.backend.last_snapshot = vec![panel_endpoint()];
    let result = harness.run_on(&panel_endpoint()).await?;
    assert!(
        result.post_exit.succeeded(),
        "the probe and its fresh identity check complete after the settle wait"
    );
    let observed = observations(&harness.log)?;
    let opened = position(
        &observed,
        &Observation::Open(0, panel_endpoint().path, 9_600),
    )?;
    let before = observed.get(..opened).ok_or("open position")?;
    assert_eq!(
        before
            .iter()
            .filter(|observation| **observation == Observation::Wait(Duration::from_secs(1)))
            .count(),
        10,
        "the entry waits ten one-second polls of continuous enumeration"
    );
    assert_eq!(writes(&observed, 0), expected_original_writes());
    assert!(
        result.transcript.complete,
        "the settle wait is recorded in the session transcript"
    );
    Ok(())
}

#[tokio::test]
async fn original_close_failure_prevents_fresh_open() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.connection(0)?.close_failure = Some(io::ErrorKind::NotConnected);
    let result = harness.run().await?;
    assert!(result.close_error.is_some());
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Skipped {
            reason: SkipReason::OriginalCloseFailed
        }
    ));
    let observed = observations(&harness.log)?;
    assert_eq!(writes(&observed, 0), expected_original_writes());
    assert_no_fresh_open(&observed);
    assert!(!observed.contains(&Observation::Enumerate));
    assert!(observed.contains(&Observation::Dropped(0)));
    assert!(!succeeded(result));
    Ok(())
}

#[tokio::test]
async fn original_open_failure_has_no_active_retry() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    *harness
        .backend
        .connections
        .get_mut(0)
        .ok_or("original connection missing")? = Err(TransportError::Open {
        path: endpoint().path,
        source: io::Error::other("original open failed"),
    });
    let result = harness.run().await?;
    assert!(result.open_error.is_some());
    assert!(result.probe.is_none());
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Skipped {
            reason: SkipReason::OriginalOpenFailed
        }
    ));
    let observed = observations(&harness.log)?;
    assert_no_fresh_open(&observed);
    assert_eq!(writes(&observed, 0), Vec::<Vec<u8>>::new());
    assert!(!succeeded(result));
    Ok(())
}

/// A session with the panel's port: whether that is free, the log, and how the
/// session ended.
type PanelCase = (
    MockTransport,
    bool,
    &'static [&'static str],
    Option<SessionExit>,
);

/// A complete session, one whose connection fails after its end was sent, one
/// in which the end cannot be sent, one whose connection fails in the first
/// page, and one while another program uses the panel's port. The first three
/// are `scripts` that have read everything.
fn panel_cases(scripts: [MockTransport; 3]) -> [PanelCase; 5] {
    // The end cannot be written when the script is over.
    let [mut complete, mut after_the_end, before_the_end] = scripts;
    complete.expect(b"E", &[ACK]);
    after_the_end.expect_eof(b"E");
    let mut in_the_first_page = entered_script();
    in_the_first_page.expect_eof(&[b'R', 0, 0, 8, 40]);
    let ended = Some(SessionExit::Acknowledged);
    [
        (complete, true, &COMPLETE, ended),
        (after_the_end, true, &COMPLETED_AT_THE_PANEL, ended),
        (before_the_end, true, &COMPLETED_AT_THE_PANEL, ended),
        (in_the_first_page, true, &ENDED_AT_THE_PANEL, ended),
        (MockTransport::new(), false, &[], None),
    ]
}

#[tokio::test(start_paused = true)]
async fn a_probe_holds_the_port_of_the_panel() -> TestResult {
    let scripts = [probed_script()?, probed_script()?, probed_script()?];
    for (script, is_free, log, exit) in panel_cases(scripts) {
        let mut harness = Harness::new(script, fresh_script(b"FV 1.02\r"))?;
        let captures = harness.captures.take().ok_or("no captures")?;
        let mut computer = WithPanel::new(&mut harness.backend, is_free);
        let result = run_workflow(
            &mut computer,
            &endpoint(),
            DEFAULT_BAUD,
            captures,
            &harness.cancelled,
        )
        .await;
        assert_eq!(computer.log(), log);
        assert_eq!(result.open_error.is_none(), is_free);
        assert_eq!(result.probe.map(|probe| probe.exit), exit);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_backup_holds_the_port_of_the_panel() -> TestResult {
    let scripts = std::array::from_fn(|_| backed_up_script(&[]));
    for (script, is_free, log, exit) in panel_cases(scripts) {
        let mut harness = Harness::new(script, fresh_script(b"FV 1.02\r"))?;
        let captures = harness.captures.take().ok_or("no captures")?;
        let mut computer = WithPanel::new(&mut harness.backend, is_free);
        let result = backup::run_workflow(
            &mut computer,
            &endpoint(),
            DEFAULT_BAUD,
            backup::Scope::STANDARD,
            captures.original,
            captures.post_exit,
            &harness.cancelled,
        )
        .await;
        assert_eq!(computer.log(), log);
        assert_eq!(result.open_error.is_none(), is_free);
        assert_eq!(result.backup.map(|backup| backup.exit), exit);
    }
    Ok(())
}

/// The radio answers with another page and then nothing more. It gets the exit
/// at last.
#[tokio::test(start_paused = true)]
async fn malformed_second_fragment_preserves_first_and_never_reconnects() -> TestResult {
    let mut original = entered_script();
    read(&mut original, Page::new(Address::new(8)?, 40)?);
    original.expect_partial_then_hang(&[b'R', 5, 0, 1, 255], &[b'W', 5, 0, 2, 255]);
    original.expect_hang(b"E");
    original.expect_any_write();
    original.pend_when_empty();
    let mut harness = Harness::new(original, fresh_script(b"FV 1.02\r"))?;
    let result = harness.run().await?;
    let probe = result
        .probe
        .as_ref()
        .ok_or("original probe evidence missing")?;
    assert!(matches!(
        probe.outcome,
        McpProbeOutcome::Failed {
            stage: McpProbeStage::ProfileRead,
            ..
        }
    ));
    assert_eq!(probe.exit, SessionExit::RecoveryRequired);
    assert_eq!(probe.segments.len(), 1);
    assert_eq!(
        probe
            .segments
            .first()
            .ok_or("global fragment missing")?
            .data,
        vec![0x42; 40]
    );
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Skipped {
            reason: SkipReason::OriginalProbeIncomplete
        }
    ));
    let observed = observations(&harness.log)?;
    let mut requests = writes(&observed, 0);
    requests.retain(|written| written.last() != Some(&ACK));
    let mut expected = expected_original_writes();
    expected.retain(|written| *written != [ACK]);
    assert_eq!(requests, expected);
    assert_no_fresh_open(&observed);
    assert!(!succeeded(result));
    Ok(())
}

#[tokio::test]
async fn cancellation_during_original_read_finishes_page_and_exit_without_reconnect() -> TestResult
{
    let mut original = entered_script();
    read(&mut original, Page::new(Address::new(8)?, 40)?);
    original.expect(b"E", &[ACK]);
    let mut harness = Harness::new(original, fresh_script(b"FV 1.02\r"))?;
    harness.connection(0)?.cancel_on_write =
        Some((vec![b'R', 0, 0, 8, 40], Arc::clone(&harness.cancelled)));
    let result = harness.run().await?;
    let probe = result
        .probe
        .as_ref()
        .ok_or("original probe evidence missing")?;
    assert!(matches!(probe.outcome, McpProbeOutcome::Cancelled));
    assert_eq!(probe.exit, SessionExit::Acknowledged);
    assert_eq!(probe.segments.len(), 1);
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Skipped {
            reason: SkipReason::Cancelled
        }
    ));
    let observed = observations(&harness.log)?;
    let mut expected = expected_original_writes()
        .into_iter()
        .take(8)
        .collect::<Vec<_>>();
    expected.push(b"E".to_vec());
    assert_eq!(writes(&observed, 0), expected);
    assert_no_fresh_open(&observed);
    assert!(observed.contains(&Observation::Close(0)));
    assert!(!succeeded(result));
    Ok(())
}

#[tokio::test]
async fn cancellation_during_original_close_prevents_fresh_open_and_success() -> TestResult {
    let mut harness = Harness::new(original_script()?, MockTransport::new())?;
    harness.connection(0)?.cancel_on_close = Some(Arc::clone(&harness.cancelled));
    let result = harness.run().await?;
    let probe = result
        .probe
        .as_ref()
        .ok_or("original probe evidence missing")?;
    assert!(
        matches!(probe.outcome, McpProbeOutcome::AwaitingCatVerification),
        "late cancellation must preserve the completed read and exit observations"
    );
    assert_eq!(probe.exit, SessionExit::Acknowledged);
    assert!(
        matches!(
            result.post_exit.outcome,
            VerificationOutcome::Skipped {
                reason: SkipReason::Cancelled
            }
        ),
        "required verification must explicitly record why it was skipped"
    );
    let observed = observations(&harness.log)?;
    assert_eq!(
        writes(&observed, 0),
        expected_original_writes(),
        "the original handle must receive no post-exit CAT even on late cancellation"
    );
    assert_no_fresh_open(&observed);
    assert!(!succeeded(result));
    Ok(())
}

#[tokio::test]
async fn cancellation_before_workflow_does_not_open_original() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.cancelled.store(true, Ordering::Relaxed);
    let result = harness.run().await?;
    assert_eq!(harness.backend.opens, 0);
    assert_eq!(observations(&harness.log)?, Vec::<Observation>::new());
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Skipped {
            reason: SkipReason::Cancelled
        }
    ));
    assert!(!succeeded(result));
    Ok(())
}

#[tokio::test]
async fn cancellation_during_settle_never_opens_fresh_connection() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.backend.cancel_on_wait = Some(Arc::clone(&harness.cancelled));
    let result = harness.run().await?;
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Cancelled
    ));
    let observed = observations(&harness.log)?;
    assert_eq!(writes(&observed, 0), expected_original_writes());
    assert_no_fresh_open(&observed);
    assert!(!observed.contains(&Observation::Enumerate));
    assert!(!succeeded(result));
    Ok(())
}

#[tokio::test]
async fn a_port_that_never_opens_again_ends_the_check_with_its_budget() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    *harness
        .backend
        .connections
        .get_mut(1)
        .ok_or("fresh connection missing")? = Err(TransportError::Open {
        path: endpoint().path,
        source: io::Error::other("fresh open failed"),
    });
    let result = harness.run().await?;
    let VerificationOutcome::Failed { stage, error } = &result.post_exit.outcome else {
        return Err(format!("{:?}", result.post_exit).into());
    };
    assert!(matches!(stage, VerificationStage::Readiness), "{stage:?}");
    // The backend has no connection for the later attempts.
    assert!(
        error.to_string().contains("unexpected extra open attempt"),
        "{error}"
    );
    assert!(harness.backend.opens > 2, "{}", harness.backend.opens);
    assert_eq!(
        writes(&observations(&harness.log)?, 1),
        Vec::<Vec<u8>>::new()
    );
    assert!(!succeeded(result));
    Ok(())
}

#[tokio::test]
async fn a_strange_identity_reply_is_followed_by_another_connection() -> TestResult {
    let mut fresh = MockTransport::new();
    fresh.expect(b"ID\r", b"ID OTHER\r");
    let mut harness = Harness::new(original_script()?, fresh)?;
    harness.add_connection(fresh_script(b"FV 1.02\r"));
    let result = harness.run().await?;
    assert_eq!(harness.backend.opens, 3);
    let observed = observations(&harness.log)?;
    assert_eq!(writes(&observed, 1), vec![b"ID\r".to_vec()]);
    assert!(
        position(&observed, &Observation::Dropped(1))?
            < position(&observed, &Observation::Write(2, b"ID\r".to_vec()))?
    );
    assert_eq!(writes(&observed, 2), expected_identity_writes());
    assert!(succeeded(result));
    Ok(())
}

#[tokio::test]
async fn fresh_firmware_or_type_mismatch_closes_without_retry_or_success() -> TestResult {
    for (firmware, radio_type) in [
        (b"FV 1.03\r".as_slice(), b"TY K,2,1\r".as_slice()),
        (b"FV 1.02\r", b"TY E,2,1\r"),
    ] {
        let mut fresh = MockTransport::new();
        fresh.expect(b"ID\r", b"ID TM-D750\r");
        fresh.expect(b"FV\r", firmware);
        fresh.expect(b"TY\r", radio_type);
        let mut harness = Harness::new(original_script()?, fresh)?;
        let result = harness.run().await?;
        assert!(matches!(
            result.post_exit.outcome,
            VerificationOutcome::Failed {
                stage: VerificationStage::IdentityMismatch,
                ..
            }
        ));
        assert_eq!(harness.backend.opens, 2);
        let observed = observations(&harness.log)?;
        assert_eq!(writes(&observed, 1), expected_identity_writes());
        assert!(observed.contains(&Observation::Close(1)));
        assert!(observed.contains(&Observation::Dropped(1)));
        assert!(!succeeded(result));
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_during_fresh_identity_finishes_tuple_and_closes() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.connection(1)?.cancel_on_write =
        Some((b"ID\r".to_vec(), Arc::clone(&harness.cancelled)));
    let result = harness.run().await?;
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Cancelled
    ));
    assert_eq!(harness.backend.opens, 2);
    let observed = observations(&harness.log)?;
    assert_eq!(writes(&observed, 1), expected_identity_writes());
    assert!(
        position(&observed, &Observation::Write(1, b"TY\r".to_vec()))?
            < position(&observed, &Observation::Close(1))?
    );
    assert!(observed.contains(&Observation::Dropped(1)));
    assert!(!succeeded(result));
    Ok(())
}

#[tokio::test]
async fn an_identity_whose_port_was_not_closed_is_read_again() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.connection(1)?.close_failure = Some(io::ErrorKind::BrokenPipe);
    harness.add_connection(fresh_script(b"FV 1.02\r"));
    let result = harness.run().await?;
    let observed = observations(&harness.log)?;
    assert_eq!(harness.backend.opens, 3);
    for id in [1, 2] {
        assert_eq!(writes(&observed, id), expected_identity_writes());
        assert!(observed.contains(&Observation::Dropped(id)));
    }
    assert!(succeeded(result));
    Ok(())
}

#[tokio::test]
async fn ambiguous_metadata_never_opens_a_fresh_connection() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.backend.last_snapshot = ["/dev/cu.first-radio", "/dev/cu.second-radio"]
        .map(|path| SerialCandidate {
            path: path.to_owned(),
            ..endpoint()
        })
        .to_vec();
    let result = harness.run().await?;
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Failed {
            stage: VerificationStage::EndpointSelection,
            ..
        }
    ));
    assert_no_fresh_open(&observations(&harness.log)?);
    assert!(!succeeded(result));
    Ok(())
}

#[tokio::test]
async fn temporary_absence_waits_passively_before_one_fresh_open() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.backend.snapshots = VecDeque::from([vec![], vec![endpoint()]]);
    let result = harness.run().await?;
    let observed = observations(&harness.log)?;
    assert!(observed.contains(&Observation::Wait(Duration::from_millis(250))));
    assert_eq!(harness.backend.elapsed, Duration::from_millis(2_250));
    assert_eq!(harness.backend.opens, 2);
    assert_eq!(writes(&observed, 0), expected_original_writes());
    assert_eq!(writes(&observed, 1), expected_identity_writes());
    assert!(succeeded(result));
    Ok(())
}

#[tokio::test]
async fn delayed_return_beyond_old_budget_opens_once_with_only_fresh_identity() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.backend.snapshots = std::iter::repeat_with(Vec::new).take(80).collect();
    harness.backend.snapshots.push_back(vec![endpoint()]);
    let result = harness.run().await?;
    let observed = observations(&harness.log)?;
    assert_eq!(harness.backend.elapsed, Duration::from_secs(22));
    assert_eq!(
        observed
            .iter()
            .filter(|event| matches!(event, Observation::Enumerate))
            .count(),
        81
    );
    assert_eq!(harness.backend.opens, 2);
    assert_eq!(writes(&observed, 0), expected_original_writes());
    assert_eq!(writes(&observed, 1), expected_identity_writes());
    assert!(observed.contains(&Observation::Close(1)));
    assert!(observed.contains(&Observation::Dropped(1)));
    assert!(succeeded(result));
    Ok(())
}

#[tokio::test]
async fn sustained_absence_exhausts_only_passive_enumeration_budget() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.backend.last_snapshot.clear();
    let result = harness.run().await?;
    assert_eq!(harness.backend.elapsed, Duration::from_secs(62));
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Failed {
            stage: VerificationStage::Enumeration,
            ..
        }
    ));
    assert_no_fresh_open(&observations(&harness.log)?);
    assert!(!succeeded(result));
    Ok(())
}

#[tokio::test]
async fn endpoint_at_deadline_is_not_enumerated_or_opened() -> TestResult {
    let mut harness = Harness::new(original_script()?, fresh_script(b"FV 1.02\r"))?;
    harness.backend.snapshots = std::iter::repeat_with(Vec::new).take(240).collect();
    harness.backend.snapshots.push_back(vec![endpoint()]);
    let result = harness.run().await?;
    let observed = observations(&harness.log)?;
    assert_eq!(harness.backend.elapsed, Duration::from_secs(62));
    assert_eq!(harness.backend.snapshots.len(), 1);
    assert_eq!(
        observed
            .iter()
            .filter(|event| matches!(event, Observation::Enumerate))
            .count(),
        240
    );
    assert!(matches!(
        result.post_exit.outcome,
        VerificationOutcome::Failed {
            stage: VerificationStage::Enumeration,
            ..
        }
    ));
    assert_eq!(writes(&observed, 0), expected_original_writes());
    assert_no_fresh_open(&observed);
    assert!(!succeeded(result));
    Ok(())
}
