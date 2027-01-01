//! Native workflow wire schedules over a mock transport: the exact CAT, fixed
//! and backup traffic, the close performed in each path, and how failures are
//! reported.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use kenwood_tmd750::protocol::mcp::{ACK, Header, NAK};
use kenwood_tmd750::radio::backup::{McpBackupOutcome, McpBackupReport, McpBackupStage};
use kenwood_tmd750::radio::probe::{McpProbeOutcome, McpProbeReport, McpProbeStage};
use kenwood_tmd750::radio::programming::SessionExit;
use kenwood_tmd750::types::{Address, Page, Region};
use kenwood_transport::{MockTransport, Transport, TransportError};

use super::*;
use crate::mcp::wlan::fixture::looks_for_wlan;
use crate::native::{OpenFailure, Opened};

type TestResult = AppResult<()>;

fn failure(message: &str) -> Failure {
    Failure::from_error(&io::Error::other(message.to_owned()))
}

fn failed_transcript() -> TranscriptSummary {
    let mut storage = [];
    let mut recorder = Recorder::named(
        io::Cursor::new(storage.as_mut_slice()),
        Arc::new(AtomicBool::new(false)),
        "transcript.jsonl",
    );
    recorder.record("cannot fit in the fixed empty buffer");
    recorder.summary()
}

fn failed_cat() -> cat::Observation {
    cat::Observation {
        scope: CatScope::Gateway,
        identity: None,
        gateway: None,
        band_a: None,
        band_b: None,
        status: None,
        operation_error: Some(failure("ID timed out after 1500ms")),
        close_error: Some(failure("close detail")),
        capture_error: Some(failure("capture detail")),
        cancelled: false,
        transcript: failed_transcript(),
    }
}

fn failed_fixed_probe() -> crate::mcp::ProbeEvidence {
    (&McpProbeReport {
        identity: None,
        entry_reply: None,
        segments: Vec::new(),
        exit: SessionExit::NotEntered,
        outcome: McpProbeOutcome::Failed {
            stage: McpProbeStage::Identity,
            error: TransportError::Read(io::Error::other("probe detail")).into(),
        },
    })
        .into()
}

fn failed_backup() -> BackupEvidence {
    (&McpBackupReport {
        identity: None,
        entry_reply: None,
        segments: Vec::new(),
        parts: Vec::new(),
        exit: SessionExit::NotEntered,
        outcome: McpBackupOutcome::Failed {
            stage: McpBackupStage::Identity,
            error: TransportError::Read(io::Error::other("backup detail")).into(),
        },
    })
        .into()
}

#[test]
fn failure_presentation_covers_cat_fixed_and_backup_without_changing_evidence() -> TestResult {
    let selected = endpoint()?;
    for (operation, original, expected) in [
        (
            Operation::Cat(CatScope::Status),
            Observation::Cat {
                evidence: failed_cat(),
            },
            "Original CAT failed: ID timed out after 1500ms.",
        ),
        (
            Operation::FixedMcp,
            Observation::FixedMcp {
                probe: Some(failed_fixed_probe()),
                close_error: Some(failure("close detail")),
                transcript: failed_transcript(),
            },
            "Fixed MCP read failed: transport read failed: probe detail.",
        ),
        (
            Operation::ConfigurationBackup,
            Observation::ConfigurationBackup {
                backup: Some(failed_backup()),
                close_error: Some(failure("close detail")),
                transcript: failed_transcript(),
            },
            "Configuration read failed: transport read failed: backup detail.",
        ),
    ] {
        let report = Report::new(
            &selected,
            operation,
            String::new(),
            String::new(),
            WorkflowResult {
                original: Some(original),
                fresh_cat: Some(failed_cat()),
                settle_error: Some(failure("settle detail")),
                settle_transcript: Some(failed_transcript()),
                ..WorkflowResult::default()
            },
            Some(failure("signal detail")),
            false,
        );
        let before = serde_json::to_vec(&report)?;
        let lines = report.failure_lines();
        assert!(
            lines.iter().any(|line| line == expected),
            "{operation:?}: {lines:?}"
        );
        for expected in [
            "Original close failed: close detail.",
            "Original capture failed:",
            "Fresh CAT failed: ID timed out after 1500ms.",
            "Fresh close failed: close detail.",
            "Fresh capture failed: capture detail.",
            "Post-exit settle failed: settle detail.",
            "Post-exit settle capture failed:",
            "Signal listener failed: signal detail.",
        ] {
            assert!(
                lines.iter().any(|line| line.starts_with(expected)),
                "{operation:?} omitted {expected:?}: {lines:?}"
            );
        }
        assert_eq!(serde_json::to_vec(&report)?, before);
    }
    Ok(())
}

#[test]
fn failure_presentation_keeps_signal_failure_before_any_observation() -> TestResult {
    let selected = endpoint()?;
    let report = Report::new(
        &selected,
        Operation::Cat(CatScope::Identity),
        String::new(),
        String::new(),
        WorkflowResult::default(),
        Some(failure("listener unavailable")),
        true,
    );
    assert_eq!(
        report.failure_lines(),
        ["Signal listener failed: listener unavailable."]
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Seen {
    Open(usize, String),
    Service(usize, BluetoothService),
    Write(usize, Vec<u8>),
    Read(usize, Vec<u8>),
    Close(usize),
    Drop(usize),
    Wait(Duration),
}

type Log = Arc<Mutex<Vec<Seen>>>;

fn record(log: &Log, event: Seen) -> Result<(), TransportError> {
    log.lock()
        .map_err(|_| TransportError::Read(io::Error::other("test log poisoned")))?
        .push(event);
    Ok(())
}

struct Fixture {
    script: MockTransport,
    close_fails: bool,
    cancel_on_close: bool,
    /// With how many further ACKs of the radio the operator cancels.
    cancel_on_ack: Option<usize>,
    address: Option<String>,
    channel: u8,
    open_error: Option<TransportError>,
}

impl Fixture {
    fn new(script: MockTransport) -> Self {
        Self {
            script,
            close_fails: false,
            cancel_on_close: false,
            cancel_on_ack: None,
            address: None,
            channel: 27,
            open_error: None,
        }
    }

    fn failed(error: TransportError) -> Self {
        Self {
            open_error: Some(error),
            ..Self::new(MockTransport::new())
        }
    }
}

struct Connection {
    id: usize,
    fixture: Fixture,
    log: Log,
    cancelled: Arc<AtomicBool>,
}

impl Transport for Connection {
    fn uses_bluetooth(&self) -> bool {
        true
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        record(&self.log, Seen::Write(self.id, bytes.to_vec()))?;
        self.fixture.script.write(bytes).await
    }

    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        let count = self.fixture.script.read(bytes).await?;
        record(
            &self.log,
            Seen::Read(self.id, bytes.get(..count).unwrap_or_default().to_vec()),
        )?;
        if bytes.get(..count) == Some([ACK].as_slice())
            && let Some(left) = &mut self.fixture.cancel_on_ack
        {
            *left = left.saturating_sub(1);
            if *left == 0 {
                self.cancelled.store(true, Ordering::Relaxed);
            }
        }
        Ok(count)
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        record(&self.log, Seen::Close(self.id))?;
        self.fixture.script.assert_complete();
        if self.fixture.cancel_on_close {
            self.cancelled.store(true, Ordering::Relaxed);
        }
        if self.fixture.close_fails {
            Err(TransportError::Disconnected(io::Error::other(
                "scripted close failure",
            )))
        } else {
            self.fixture.script.close().await
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Ok(mut log) = self.log.lock() {
            log.push(Seen::Drop(self.id));
        }
    }
}

/// How long a wait has gone on when Ctrl-C comes.
const STOPPED_AFTER: Duration = Duration::from_secs(1);

struct FakeBackend {
    fixtures: VecDeque<Fixture>,
    log: Log,
    cancelled: Arc<AtomicBool>,
    opens: usize,
    /// Stop [`STOPPED_AFTER`] the start of each wait, which then goes on.
    cancel_during_wait: bool,
    /// Sleep through each wait, so a paused-clock test sees the settle pass.
    wait_advances_clock: bool,
}

impl Backend for FakeBackend {
    type Connection = Connection;

    fn open(
        &mut self,
        endpoint: &Endpoint,
        service: BluetoothService,
        _cancelled: &AtomicBool,
    ) -> impl Future<Output = Result<Opened<Connection>, Box<OpenFailure>>> {
        std::future::poll_fn(move |_| {
            let id = self.opens;
            self.opens += 1;
            if let Err(error) = record(&self.log, Seen::Open(id, endpoint.address.to_string()))
                .and_then(|()| record(&self.log, Seen::Service(id, service)))
            {
                return std::task::Poll::Ready(Err(Box::new(OpenFailure::from_error(error))));
            }
            let Some(mut fixture) = self.fixtures.pop_front() else {
                return std::task::Poll::Ready(Err(Box::new(OpenFailure::from_error(
                    io::Error::other("scripted open failure"),
                ))));
            };
            if let Some(error) = fixture.open_error.take() {
                return std::task::Poll::Ready(Err(Box::new(OpenFailure::from_error(error))));
            }
            let resolved = Resolved {
                address: fixture
                    .address
                    .clone()
                    .unwrap_or_else(|| endpoint.address.to_string()),
                rfcomm_channel: fixture.channel,
            };
            std::task::Poll::Ready(Ok(Opened {
                connection: Connection {
                    id,
                    fixture,
                    log: Arc::clone(&self.log),
                    cancelled: Arc::clone(&self.cancelled),
                },
                resolved,
            }))
        })
    }

    async fn wait(&mut self, duration: Duration) {
        if let Ok(mut log) = self.log.lock() {
            log.push(Seen::Wait(duration));
        }
        if self.cancel_during_wait {
            tokio::time::sleep(STOPPED_AFTER).await;
            self.cancelled.store(true, Ordering::Relaxed);
        }
        if self.cancel_during_wait || self.wait_advances_clock {
            tokio::time::sleep(duration).await;
        }
    }
}

fn identity(firmware: &[u8]) -> MockTransport {
    let mut script = MockTransport::new();
    script.expect(b"ID\r", b"ID TM-D750\r");
    script.expect(b"FV\r", firmware);
    script.expect(b"TY\r", b"TY K,2,1\r");
    script
}

/// What the radio does when programming mode is ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Exit {
    Taken,
    /// It goes on waiting for a request, however often the end is sent.
    NotTaken,
}

impl Exit {
    fn script(self, script: &mut MockTransport) {
        match self {
            Self::Taken => script.expect(b"E", &[ACK]),
            Self::NotTaken => {
                for _ in 0..3 {
                    script.expect_hang(b"E");
                    script.expect(&[ACK], &[NAK]);
                }
            }
        }
    }
}

/// A radio that does not transmit, and enters programming mode.
fn entered() -> MockTransport {
    let mut script = identity(b"FV 1.02\r");
    script.expect(b"SQ 0\r", b"SQ 0,7\r");
    script.expect(b"SQ 0,7\r", b"SQ 0,7\r");
    script.expect(b"0M PROGRAM\r", b"0M\r");
    script
}

fn fixed(exit: Exit) -> AppResult<MockTransport> {
    let mut script = entered();
    for page in [
        Page::new(Address::new(8)?, 40)?,
        Page::new(Address::new(327_681)?, 255)?,
    ] {
        page_read(&mut script, page);
    }
    exit.script(&mut script);
    Ok(script)
}

fn page_read(script: &mut MockTransport, page: Page) {
    let mut response = Header::write_request(page).to_vec();
    response.extend(vec![0x42; page.len()]);
    script.expect(&Header::read_request(page), &response);
    script.expect(&[ACK], &[ACK]);
}

fn configuration_pages() -> Vec<Page> {
    kenwood_tmd750::protocol::mcp::regions::menu_regions()
        .into_iter()
        .flat_map(Region::pages)
        .collect()
}

/// The same for a backup, which wants WLAN to be off.
fn entered_for_a_backup() -> MockTransport {
    let mut script = entered();
    looks_for_wlan(&mut script, false);
    script
}

fn configuration(exit: Exit) -> MockTransport {
    let mut script = entered_for_a_backup();
    for page in configuration_pages() {
        page_read(&mut script, page);
    }
    exit.script(&mut script);
    script
}

fn fresh_gateway(reply: &[u8]) -> MockTransport {
    let mut script = identity(b"FV 1.02\r");
    script.expect(b"GW\r", reply);
    script
}

/// A fresh connection whose radio holds the `ID` reply for `hold` after the
/// read for it begins, as it does until 20 to 24 s after a programming exit.
fn held_identity(hold: Duration) -> MockTransport {
    let mut script = MockTransport::new();
    script.queue_read_delayed(b"ID TM-D750\r", hold);
    script.expect_reads(b"ID\r", []);
    script
}

/// [`held_identity`] followed by the rest of the fresh check.
fn held_fresh_gateway(hold: Duration) -> MockTransport {
    let mut script = held_identity(hold);
    script.expect(b"FV\r", b"FV 1.02\r");
    script.expect(b"TY\r", b"TY K,2,1\r");
    script.expect(b"GW\r", b"GW 0\r");
    script
}

fn endpoint() -> AppResult<Endpoint> {
    Ok(Endpoint {
        address: "01:23:45:67:89:AB".parse()?,
        helper: None,
    })
}

async fn execute(
    fixtures: impl IntoIterator<Item = Fixture>,
    operation: Operation,
) -> AppResult<(WorkflowResult, Vec<Seen>)> {
    execute_with_faults(fixtures, operation, Faults::default()).await
}

#[derive(Default)]
struct Faults {
    cancel_during_wait: bool,
    readonly_settle: bool,
    settle_advances_clock: bool,
}

async fn execute_with_faults(
    fixtures: impl IntoIterator<Item = Fixture>,
    operation: Operation,
    faults: Faults,
) -> AppResult<(WorkflowResult, Vec<Seen>)> {
    let temporary = tempfile::tempdir()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let log = Arc::new(Mutex::new(Vec::new()));
    let artifacts = Artifacts::create(
        CaptureKind::NativeBluetooth,
        Some(&temporary.path().join("native capture")),
        Arc::clone(&cancelled),
    )?;
    let fresh = artifacts.reserve_post_exit(Arc::clone(&cancelled))?;
    let fresh = if faults.readonly_settle {
        let name = "post-exit-transcript.jsonl";
        let readonly = File::open(artifacts.directory.join(name))?;
        Recorder::named(readonly, Arc::clone(&cancelled), name)
    } else {
        fresh
    };
    let mut backend = FakeBackend {
        fixtures: fixtures.into_iter().collect(),
        log: Arc::clone(&log),
        cancelled: Arc::clone(&cancelled),
        opens: 0,
        cancel_during_wait: faults.cancel_during_wait,
        wait_advances_clock: faults.settle_advances_clock,
    };
    let result = run_workflow(
        &mut backend,
        &endpoint()?,
        operation,
        artifacts.transcript,
        fresh,
        &cancelled,
    )
    .await;
    assert!(
        backend.fixtures.is_empty(),
        "not all expected opens occurred"
    );
    let events = log.lock().map_err(|_| "test log poisoned")?.clone();
    Ok((result, events))
}

fn writes(events: &[Seen], id: usize) -> Vec<Vec<u8>> {
    events
        .iter()
        .filter_map(|event| match event {
            Seen::Write(owner, bytes) if *owner == id => Some(bytes.clone()),
            _ => None,
        })
        .collect()
}

fn opens(events: &[Seen]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, Seen::Open(..)))
        .count()
}

fn position(events: &[Seen], expected: &Seen) -> AppResult<usize> {
    events
        .iter()
        .position(|event| event == expected)
        .ok_or_else(|| format!("missing observation {expected:?}").into())
}

#[tokio::test]
async fn status_has_exact_read_only_schedule_and_retires_its_owner() -> TestResult {
    let mut script = identity(b"FV 1.02\r");
    crate::watch::bench::expect_status(&mut script);
    let (result, events) =
        execute([Fixture::new(script)], Operation::Cat(CatScope::Status)).await?;
    assert!(result.succeeded(), "{result:?}");
    assert_eq!(opens(&events), 1);
    assert_eq!(
        writes(&events, 0).len(),
        29,
        "the script has every command in order, and nothing else was sent"
    );
    assert!(position(&events, &Seen::Close(0))? < position(&events, &Seen::Drop(0))?);
    assert!(result.fresh_endpoint.is_none());

    let Some(Observation::Cat { evidence }) = &result.original else {
        return Err(format!("no status was recorded: {result:?}").into());
    };
    let status = evidence.status.as_ref().ok_or("nothing to print")?;
    assert_eq!(
        status
            .band(kenwood_tmd750::Band::B)
            .to_string()
            .lines()
            .count(),
        3
    );
    let report = serde_json::to_value(evidence)?;
    for (field, expected) in [
        ("band_a", serde_json::json!("FM")),
        ("band_b", serde_json::json!("DV")),
        ("gateway", serde_json::json!(0)),
    ] {
        assert_eq!(report.get(field), Some(&expected), "{field}");
    }
    assert!(
        report.get("status").is_none(),
        "the report keeps the fields it has"
    );
    Ok(())
}

#[tokio::test]
async fn fixed_probe_retains_owner_during_settle_before_fresh_gateway_check() -> TestResult {
    let (mut result, events) = execute(
        [
            Fixture::new(fixed(Exit::Taken)?),
            Fixture::new(fresh_gateway(b"GW 0\r")),
        ],
        Operation::FixedMcp,
    )
    .await?;
    assert!(result.succeeded(), "{result:?}");
    assert_eq!(opens(&events), 2);
    assert_eq!(
        writes(&events, 0),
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
            b"E"
        ]
    );
    assert_eq!(
        writes(&events, 1),
        [b"ID\r".as_slice(), b"FV\r", b"TY\r", b"GW\r"]
    );
    let exit = position(&events, &Seen::Write(0, b"E".to_vec()))?;
    assert_eq!(events.get(exit + 1), Some(&Seen::Read(0, vec![ACK])));
    let close = position(&events, &Seen::Close(0))?;
    let drop = position(&events, &Seen::Drop(0))?;
    let settle = position(&events, &Seen::Wait(BLUETOOTH_SETTLE))?;
    let fresh = position(&events, &Seen::Open(1, endpoint()?.address.to_string()))?;
    assert!(exit < settle && settle < close && close < drop && drop < fresh);
    assert!(position(&events, &Seen::Close(1))? < position(&events, &Seen::Drop(1))?);
    if let Some(Observation::FixedMcp { transcript, .. }) = &mut result.original {
        transcript.complete = false;
    } else {
        return Err("fixed evidence absent".into());
    }
    assert!(
        !result.succeeded(),
        "fresh CAT must not hide an incomplete original capture"
    );
    Ok(())
}

/// What is left for the first reply when the wait after the exit is over and
/// the connection opens at once.
fn left_for_the_first_reply() -> Duration {
    BLUETOOTH_EXIT_REPLY_BOUND.saturating_sub(BLUETOOTH_SETTLE)
}

#[tokio::test(start_paused = true)]
async fn fresh_check_waits_for_a_reply_until_the_exit_reply_bound() -> TestResult {
    let held = left_for_the_first_reply().saturating_sub(Duration::from_secs(1));
    assert!(
        held > BLUETOOTH_FIRST_REPLY_TIMEOUT,
        "the time for the first reply of another connection would be over"
    );
    let (result, events) = execute_with_faults(
        [
            Fixture::new(fixed(Exit::Taken)?),
            Fixture::new(held_fresh_gateway(held)),
        ],
        Operation::FixedMcp,
        Faults {
            settle_advances_clock: true,
            ..Faults::default()
        },
    )
    .await?;
    assert!(result.succeeded(), "{result:?}");
    assert_eq!(
        writes(&events, 1),
        [b"ID\r".as_slice(), b"FV\r", b"TY\r", b"GW\r"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn fresh_check_gives_up_at_the_exit_reply_bound() -> TestResult {
    let left = left_for_the_first_reply();
    let (result, events) = execute_with_faults(
        [
            Fixture::new(fixed(Exit::Taken)?),
            Fixture::new(held_identity(left + Duration::from_secs(1))),
        ],
        Operation::FixedMcp,
        Faults {
            settle_advances_clock: true,
            ..Faults::default()
        },
    )
    .await?;
    assert!(!result.succeeded(), "{result:?}");
    let error = result
        .fresh_cat
        .as_ref()
        .and_then(|fresh| fresh.operation_error.as_ref())
        .ok_or("fresh check recorded no error")?
        .to_string();
    assert!(error.contains(&format!("after {left:?}")), "{error}");
    assert_eq!(writes(&events, 1), [b"ID\r".as_slice()]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn failed_exit_never_opens_a_fresh_connection() -> TestResult {
    let script = fixed(Exit::NotTaken)?;
    let (result, events) = execute([Fixture::new(script)], Operation::FixedMcp).await?;
    assert!(!result.succeeded());
    assert_eq!(opens(&events), 1);
    assert!(result.fresh_cat.is_none());
    assert!(position(&events, &Seen::Close(0))? < position(&events, &Seen::Drop(0))?);
    Ok(())
}

#[tokio::test]
async fn failed_original_close_blocks_fresh_traffic() -> TestResult {
    let mut fixture = Fixture::new(fixed(Exit::Taken)?);
    fixture.close_fails = true;
    let (result, events) = execute([fixture], Operation::FixedMcp).await?;
    assert!(!result.succeeded());
    assert_eq!(opens(&events), 1);
    assert!(matches!(
        result.original,
        Some(Observation::FixedMcp {
            close_error: Some(_),
            ..
        })
    ));
    assert!(result.fresh_cat.is_none());
    Ok(())
}

#[tokio::test]
async fn cancellation_during_original_close_blocks_fresh_traffic() -> TestResult {
    let mut fixture = Fixture::new(fixed(Exit::Taken)?);
    fixture.cancel_on_close = true;
    let (result, events) = execute([fixture], Operation::FixedMcp).await?;
    assert!(!result.succeeded());
    assert_eq!(opens(&events), 1);
    assert!(result.fresh_cat.is_none());
    Ok(())
}

#[tokio::test]
async fn wrong_resolved_address_is_closed_without_cat() -> TestResult {
    let mut fixture = Fixture::new(MockTransport::new());
    fixture.address = Some("01-23-45-67-89-AC".to_owned());
    let (result, events) = execute([fixture], Operation::Cat(CatScope::Identity)).await?;
    assert!(!result.succeeded());
    assert!(
        result
            .original_opening
            .is_some_and(|history| !history.succeeded())
    );
    assert_eq!(writes(&events, 0), Vec::<Vec<u8>>::new());
    assert_eq!(opens(&events), 1);
    assert!(position(&events, &Seen::Close(0))? < position(&events, &Seen::Drop(0))?);
    Ok(())
}

#[tokio::test]
async fn changed_fresh_identity_is_retained_as_failure_without_retry() -> TestResult {
    let (result, events) = execute(
        [
            Fixture::new(fixed(Exit::Taken)?),
            Fixture::new(identity(b"FV 1.03\r")),
        ],
        Operation::FixedMcp,
    )
    .await?;
    assert!(!result.succeeded());
    assert_eq!(opens(&events), 2);
    let fresh = result.fresh_cat.ok_or("fresh CAT evidence absent")?;
    assert!(fresh.operation_error.is_some());
    assert_eq!(
        fresh
            .identity
            .ok_or("fresh tuple absent")?
            .0
            .firmware
            .as_str(),
        "1.03"
    );
    assert!(position(&events, &Seen::Close(1))? < position(&events, &Seen::Drop(1))?);
    Ok(())
}

#[tokio::test]
async fn failed_fresh_open_is_not_retried_and_preserves_original_evidence() -> TestResult {
    let (result, events) =
        execute([Fixture::new(fixed(Exit::Taken)?)], Operation::FixedMcp).await?;
    assert!(!result.succeeded());
    assert_eq!(opens(&events), 2);
    assert!(
        result
            .fresh_opening
            .is_some_and(|history| !history.succeeded())
    );
    assert!(result.original.is_some());
    assert!(result.fresh_cat.is_none());
    Ok(())
}

#[tokio::test]
async fn reading_works_in_every_gateway_mode() -> TestResult {
    for (reply, mode) in [(b"GW 1\r", 1), (b"GW 2\r", 2)] {
        let (result, events) = execute(
            [
                Fixture::new(fixed(Exit::Taken)?),
                Fixture::new(fresh_gateway(reply)),
            ],
            Operation::FixedMcp,
        )
        .await?;
        assert!(result.succeeded(), "{result:?}");
        assert_eq!(opens(&events), 2);
        let fresh = result.fresh_cat.ok_or("fresh CAT evidence absent")?;
        assert_eq!(fresh.gateway, Some(mode));
        assert!(position(&events, &Seen::Close(1))? < position(&events, &Seen::Drop(1))?);
    }
    Ok(())
}

#[tokio::test]
async fn unsynchronized_open_intent_prevents_backend_access() -> TestResult {
    let temporary = tempfile::tempdir()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let log = Arc::new(Mutex::new(Vec::new()));
    let artifacts = Artifacts::create(
        CaptureKind::NativeBluetooth,
        Some(&temporary.path().join("unwritable")),
        Arc::clone(&cancelled),
    )?;
    let readonly = File::open(artifacts.directory.join("transcript.jsonl"))?;
    let fresh = artifacts.reserve_post_exit(Arc::clone(&cancelled))?;
    let recorder = Recorder::named(readonly, Arc::clone(&cancelled), "transcript.jsonl");
    let mut backend = FakeBackend {
        fixtures: VecDeque::new(),
        log,
        cancelled: Arc::clone(&cancelled),
        opens: 0,
        cancel_during_wait: false,
        wait_advances_clock: false,
    };
    let result = run_workflow(
        &mut backend,
        &endpoint()?,
        Operation::FixedMcp,
        recorder,
        fresh,
        &cancelled,
    )
    .await;
    assert!(!result.succeeded());
    assert_eq!(backend.opens, 0);
    assert!(
        result
            .original_opening
            .is_some_and(|history| !history.succeeded())
    );
    Ok(())
}

#[tokio::test]
async fn recovery_pins_the_channel_from_the_original_successful_open() -> TestResult {
    let mut original = Fixture::new(fixed(Exit::Taken)?);
    original.channel = 19;
    let mut fresh = Fixture::new(fresh_gateway(b"GW 0\r"));
    fresh.channel = 19;
    let (result, events) = execute([original, fresh], Operation::FixedMcp).await?;
    assert!(result.succeeded(), "{result:?}");
    assert!(events.contains(&Seen::Service(0, BluetoothService::SerialPort)));
    assert!(events.contains(&Seen::Service(
        1,
        BluetoothService::FixedChannel(kenwood_transport::bluetooth::RfcommChannel::new(19)?)
    )));
    Ok(())
}

#[tokio::test]
async fn eligible_open_retry_never_repeats_mcp_or_forgets_the_first_failure() -> TestResult {
    use kenwood_transport::error::{BluetoothCloseFailure, BluetoothOpenStage};

    let (result, events) = execute(
        [
            Fixture::new(fixed(Exit::Taken)?),
            Fixture::failed(TransportError::BluetoothOpenWithCleanup {
                stage: BluetoothOpenStage::RfcommDeadline,
                cleanup: BluetoothCloseFailure::ChannelUnconfirmed,
            }),
            Fixture::new(fresh_gateway(b"GW 0\r")),
        ],
        Operation::FixedMcp,
    )
    .await?;
    assert!(result.succeeded(), "{result:?}");
    assert_eq!(opens(&events), 3);
    assert_eq!(writes(&events, 0).len(), 11);
    assert_eq!(writes(&events, 1), Vec::<Vec<u8>>::new());
    assert_eq!(
        writes(&events, 2),
        [b"ID\r".as_slice(), b"FV\r", b"TY\r", b"GW\r"]
    );
    let retry_wait = position(&events, &Seen::Wait(Duration::from_secs(1)))?;
    assert!(position(&events, &Seen::Open(1, endpoint()?.address.to_string()))? < retry_wait);
    assert!(retry_wait < position(&events, &Seen::Open(2, endpoint()?.address.to_string()))?);
    let history = result.fresh_opening.ok_or("missing opening history")?;
    assert_eq!(history.attempts.len(), 2);
    let first_error = history
        .attempts
        .first()
        .ok_or("missing first attempt")?
        .error
        .as_ref()
        .ok_or("lost first failure")?;
    assert!(first_error.error.message.contains("RFCOMM"));
    assert!(first_error.error.message.contains("ChannelUnconfirmed"));
    assert!(
        history
            .attempts
            .get(1)
            .ok_or("missing second attempt")?
            .error
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn exhausted_open_retries_leave_the_completed_mcp_evidence_intact() -> TestResult {
    let (result, events) = execute(
        [
            Fixture::new(fixed(Exit::Taken)?),
            Fixture::failed(TransportError::NotFound),
            Fixture::failed(TransportError::NotFound),
        ],
        Operation::FixedMcp,
    )
    .await?;
    assert!(!result.succeeded());
    assert_eq!(opens(&events), 3);
    assert_eq!(writes(&events, 0).len(), 11);
    assert!(result.fresh_cat.is_none());
    let history = result.fresh_opening.ok_or("missing failed attempts")?;
    assert_eq!(history.attempts.len(), 2);
    assert!(
        history
            .attempts
            .iter()
            .all(|attempt| attempt.error.is_some())
    );
    assert!(matches!(
        result.original,
        Some(Observation::FixedMcp {
            close_error: None,
            ..
        })
    ));
    Ok(())
}

/// Ctrl-C ends the wait at once and not only when it would be over.
#[tokio::test(start_paused = true)]
async fn cancellation_during_settle_still_retires_the_original_owner() -> TestResult {
    let started = tokio::time::Instant::now();
    let (result, events) = execute_with_faults(
        [Fixture::new(fixed(Exit::Taken)?)],
        Operation::FixedMcp,
        Faults {
            cancel_during_wait: true,
            ..Faults::default()
        },
    )
    .await?;
    let took = started.elapsed();
    assert!(took < STOPPED_AFTER * 2, "{took:?}");
    assert!(!result.succeeded());
    assert!(result.settle_error.is_some());
    assert_eq!(opens(&events), 1);
    assert!(
        position(&events, &Seen::Wait(BLUETOOTH_SETTLE))? < position(&events, &Seen::Close(0))?
    );
    assert!(position(&events, &Seen::Close(0))? < position(&events, &Seen::Drop(0))?);
    Ok(())
}

#[tokio::test]
async fn failed_settle_capture_still_retires_the_original_owner_without_reopening() -> TestResult {
    let (result, events) = execute_with_faults(
        [Fixture::new(fixed(Exit::Taken)?)],
        Operation::FixedMcp,
        Faults {
            readonly_settle: true,
            ..Faults::default()
        },
    )
    .await?;
    assert!(!result.succeeded());
    assert!(result.settle_error.is_some());
    assert!(
        result
            .settle_transcript
            .is_some_and(|summary| !summary.complete)
    );
    assert_eq!(opens(&events), 1);
    assert!(!events.iter().any(|event| matches!(event, Seen::Wait(_))));
    assert!(position(&events, &Seen::Close(0))? < position(&events, &Seen::Drop(0))?);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn configuration_backup_recovers_on_the_discovered_channel_and_loads_offline() -> TestResult {
    let mut original = Fixture::new(configuration(Exit::Taken));
    original.channel = 19;
    let mut fresh = Fixture::new(fresh_gateway(b"GW 0\r"));
    fresh.channel = 19;
    let (result, events) = execute(
        [original, Fixture::failed(TransportError::NotFound), fresh],
        Operation::ConfigurationBackup,
    )
    .await?;
    assert!(result.succeeded(), "{result:?}");
    assert_eq!(opens(&events), 3);
    let pages = configuration_pages();
    assert_eq!(pages.len(), 1138);
    assert_eq!(pages.iter().map(|page| page.len()).sum::<usize>(), 289_968);
    let original_writes = writes(&events, 0);
    assert_eq!(
        original_writes.len(),
        7 + (8 + pages.len()) * 2,
        "eight pages say whether WLAN is on"
    );
    assert_eq!(
        original_writes.last().map(Vec::as_slice),
        Some(b"E".as_slice())
    );
    assert!(
        original_writes
            .iter()
            .all(|write| !matches!(write.first(), Some(b'W' | b'Z')))
    );
    assert_eq!(
        original_writes
            .iter()
            .filter(|write| write.as_slice() == b"ID\r")
            .count(),
        1
    );
    assert_eq!(writes(&events, 1), Vec::<Vec<u8>>::new());
    assert_eq!(
        writes(&events, 2),
        [b"ID\r".as_slice(), b"FV\r", b"TY\r", b"GW\r"]
    );
    let exit = position(&events, &Seen::Write(0, b"E".to_vec()))?;
    let settle = position(&events, &Seen::Wait(BLUETOOTH_SETTLE))?;
    let close = position(&events, &Seen::Close(0))?;
    let drop = position(&events, &Seen::Drop(0))?;
    let retry = position(&events, &Seen::Open(1, endpoint()?.address.to_string()))?;
    assert!(exit < settle && settle < close && close < drop && drop < retry);
    let channel = kenwood_transport::bluetooth::RfcommChannel::new(19)?;
    for index in [1, 2] {
        assert!(events.contains(&Seen::Service(
            index,
            BluetoothService::FixedChannel(channel)
        )));
    }

    let temporary = tempfile::tempdir()?;
    let path = temporary.path().join("report.json");
    let selected = endpoint()?;
    let report = Report::new(
        &selected,
        Operation::ConfigurationBackup,
        "2026-09-13T20:00:00Z".to_owned(),
        "2026-09-13T20:01:00Z".to_owned(),
        result,
        None,
        false,
    );
    save_report(&path, &report)?;
    let snapshot = crate::mcp::snapshot::Snapshot::load(&path)?;
    assert_eq!(snapshot.identity().firmware.as_str(), "1.02");
    let memory = snapshot.configuration();
    assert_eq!(memory.pages().len(), 1138);
    let other = memory
        .pages()
        .find(|(_, bytes)| bytes.iter().any(|byte| *byte != 0x42));
    assert_eq!(other, None, "every page holds what the radio sent");
    assert!(crate::mcp::snapshot::Snapshot::load_for_usb_write(&path).is_err());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn configuration_failure_keeps_prior_pages_and_cleanup_without_exit_or_recovery() -> TestResult
{
    let pages = configuration_pages();
    let mut script = entered_for_a_backup();
    page_read(&mut script, *pages.first().ok_or("first page")?);
    script.expect(
        &Header::read_request(*pages.get(1).ok_or("second page")?),
        &[b'W', 0, 0, 0, 0],
    );
    let mut fixture = Fixture::new(script);
    fixture.close_fails = true;
    let (result, events) = execute([fixture], Operation::ConfigurationBackup).await?;
    assert!(!result.succeeded());
    assert_eq!(opens(&events), 1);
    assert!(!writes(&events, 0).iter().any(|write| write == b"E"));
    assert!(result.fresh_opening.is_none());
    assert!(result.settle_transcript.is_none());
    let Some(Observation::ConfigurationBackup {
        backup,
        close_error,
        transcript,
        ..
    }) = result.original
    else {
        return Err("missing configuration evidence".into());
    };
    assert!(close_error.is_some());
    assert!(transcript.complete);
    let evidence = serde_json::to_value(backup.ok_or("missing backup")?)?;
    assert_eq!(
        evidence
            .pointer("/segments")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(
        evidence
            .pointer("/outcome/stage/kind")
            .and_then(serde_json::Value::as_str),
        Some("read")
    );
    assert_eq!(
        evidence.get("exit").and_then(serde_json::Value::as_str),
        Some("recovery_required")
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn configuration_cancellation_after_a_page_ack_exits_once_without_reopening() -> TestResult {
    // In the first of the eight pages that tell about WLAN, and after them in the
    // first one of the configuration.
    for (ack, pages) in [(1, 0), (9, 1)] {
        let mut script = entered_for_a_backup();
        for page in configuration_pages().into_iter().take(pages) {
            page_read(&mut script, page);
        }
        script.expect(b"E", &[ACK]);
        let mut fixture = Fixture::new(script);
        fixture.cancel_on_ack = Some(ack);
        let (result, events) = execute([fixture], Operation::ConfigurationBackup).await?;
        assert!(!result.succeeded());
        assert_eq!(opens(&events), 1);
        assert_eq!(
            writes(&events, 0).last().map(Vec::as_slice),
            Some(b"E".as_slice())
        );
        assert!(!events.iter().any(|event| matches!(event, Seen::Wait(_))));
        let Some(Observation::ConfigurationBackup {
            backup,
            close_error,
            ..
        }) = result.original
        else {
            return Err("missing configuration evidence".into());
        };
        assert!(close_error.is_none());
        let evidence = serde_json::to_value(backup.ok_or("missing backup")?)?;
        assert_eq!(
            evidence
                .pointer("/outcome/status")
                .and_then(serde_json::Value::as_str),
            Some("cancelled")
        );
        assert_eq!(
            evidence.get("exit").and_then(serde_json::Value::as_str),
            Some("acknowledged")
        );
        let segments = evidence
            .get("segments")
            .and_then(serde_json::Value::as_array);
        assert_eq!(segments.map(Vec::len), Some(pages));
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_configuration_is_not_read_with_wlan_on() -> TestResult {
    let mut script = entered();
    looks_for_wlan(&mut script, true);
    script.expect(b"E", &[ACK]);
    let (result, events) = execute([Fixture::new(script)], Operation::ConfigurationBackup).await?;
    assert!(!result.succeeded());
    assert_eq!(opens(&events), 1);
    let mut lines = Vec::new();
    let original = result.original.ok_or("missing configuration evidence")?;
    original.append_failures(&mut lines);
    assert_eq!(
        lines,
        [
            "Configuration read failed: WLAN (Menu 710) is on in PM1, and the operation panel \
             can crash before this is done; turn it off first, with mcp wlan off over USB or at \
             the radio, or make a backup without --startup-pictures at the USB port of the main \
             unit."
        ]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn configuration_cannot_recover_after_failed_exit_close_or_settle_capture() -> TestResult {
    enum FailurePoint {
        Exit,
        OriginalClose,
        SettleCapture,
    }

    for failure in [
        FailurePoint::Exit,
        FailurePoint::OriginalClose,
        FailurePoint::SettleCapture,
    ] {
        let mut fixture = Fixture::new(configuration(if matches!(failure, FailurePoint::Exit) {
            Exit::NotTaken
        } else {
            Exit::Taken
        }));
        fixture.close_fails = matches!(failure, FailurePoint::OriginalClose);
        let (result, events) = execute_with_faults(
            [fixture],
            Operation::ConfigurationBackup,
            Faults {
                readonly_settle: matches!(failure, FailurePoint::SettleCapture),
                ..Faults::default()
            },
        )
        .await?;
        assert!(!result.succeeded());
        assert_eq!(opens(&events), 1);
        assert!(result.fresh_opening.is_none());
        assert!(position(&events, &Seen::Close(0))? < position(&events, &Seen::Drop(0))?);
        if matches!(failure, FailurePoint::SettleCapture) {
            assert!(result.settle_error.is_some());
            assert!(
                result
                    .settle_transcript
                    .is_some_and(|transcript| !transcript.complete)
            );
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn configuration_preserves_failed_fresh_gateway_and_does_not_repeat_programming() -> TestResult
{
    let (result, events) = execute(
        [
            Fixture::new(configuration(Exit::Taken)),
            Fixture::new(fresh_gateway(b"GW X\r")),
        ],
        Operation::ConfigurationBackup,
    )
    .await?;
    assert!(!result.succeeded());
    assert_eq!(opens(&events), 2);
    assert_eq!(
        writes(&events, 0)
            .iter()
            .filter(|write| write.as_slice() == b"0M PROGRAM\r")
            .count(),
        1
    );
    let fresh = result.fresh_cat.ok_or("missing fresh CAT")?;
    assert_eq!(fresh.gateway, None);
    assert!(fresh.operation_error.is_some());
    assert!(fresh.close_error.is_none());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn configuration_pages_cannot_override_a_failed_fresh_owner_retirement() -> TestResult {
    let mut fresh = Fixture::new(fresh_gateway(b"GW 0\r"));
    fresh.close_fails = true;
    let (result, events) = execute(
        [Fixture::new(configuration(Exit::Taken)), fresh],
        Operation::ConfigurationBackup,
    )
    .await?;
    assert!(!result.succeeded());
    assert_eq!(opens(&events), 2);
    let fresh = result.fresh_cat.as_ref().ok_or("fresh observation")?;
    assert!(fresh.operation_error.is_none());
    assert!(fresh.close_error.is_some());
    assert!(fresh.transcript.complete);
    let temporary = tempfile::tempdir()?;
    let path = temporary.path().join("report.json");
    let selected = endpoint()?;
    let report = Report::new(
        &selected,
        Operation::ConfigurationBackup,
        "2026-09-13T20:00:00Z".to_owned(),
        "2026-09-13T20:01:00Z".to_owned(),
        result,
        None,
        false,
    );
    save_report(&path, &report)?;
    assert!(crate::mcp::snapshot::Snapshot::load(&path).is_err());
    Ok(())
}
