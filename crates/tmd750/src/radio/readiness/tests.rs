//! Tests of waiting for the radio: after which attempts the port is opened
//! again, and that every connection is closed.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};

use kenwood_transport::{MockTransport, TransportError};

use super::*;
use crate::error::Error;
use crate::transport::{DEFAULT_BAUD, Interface, KENWOOD_VID, TMD750_MAIN_PID, TMD750_PANEL_PID};
use crate::types::{FirmwareIdentity, RadioModel, RadioType};

mod bluetooth;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Enumerate,
    Open(usize),
    Write(usize, Vec<u8>),
    Close(usize),
    Drop(usize),
    Wait(Duration),
}

#[derive(Debug, Default)]
struct Shared {
    seen: Mutex<Vec<Seen>>,
    elapsed: Mutex<Duration>,
}

impl Shared {
    fn record(&self, event: Seen) -> io::Result<()> {
        self.seen
            .lock()
            .map_err(|_| io::Error::other("event log poisoned"))?
            .push(event);
        Ok(())
    }

    fn advance(&self, duration: Duration) -> io::Result<()> {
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
    cancel_on_write: Option<(Vec<u8>, Arc<AtomicBool>)>,
    cancel_on_close: Option<Arc<AtomicBool>>,
    close_cost: Duration,
    is_bluetooth: bool,
}

impl Transport for Connection {
    fn uses_bluetooth(&self) -> bool {
        self.is_bluetooth
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        self.shared
            .record(Seen::Write(self.ordinal, bytes.to_vec()))
            .map_err(TransportError::Write)?;
        match self.fault {
            Fault::Write => return Err(TransportError::Write(io::Error::other("write failed"))),
            Fault::WriteTimeout => return std::future::pending().await,
            _ => {}
        }
        self.script.write(bytes).await?;
        if let Some((trigger, cancelled)) = &self.cancel_on_write
            && (trigger.is_empty() || bytes == trigger.as_slice())
        {
            cancelled.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        match self.fault {
            Fault::Read => Err(TransportError::Read(io::Error::other("read failed"))),
            Fault::InvalidReadCount => Ok(bytes.len().saturating_add(1)),
            _ => self.script.read(bytes).await,
        }
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.shared
            .record(Seen::Close(self.ordinal))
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
        let _result = self.shared.record(Seen::Drop(self.ordinal));
    }
}

struct FakeHost {
    connections: VecDeque<Connection>,
    shared: Arc<Shared>,
    snapshots: VecDeque<Vec<SerialCandidate>>,
    snapshot: Vec<SerialCandidate>,
    opens: usize,
    /// The path of the port that was opened last.
    opened: Option<String>,
    enumerations: usize,
    enumeration_cost: Duration,
    open_cost: Duration,
    /// Why the next opens fail.
    open_errors: VecDeque<io::ErrorKind>,
    /// Whether opening goes on without end.
    never_opens: bool,
    /// Whether closing fails in the host, not in the connection.
    fail_host: bool,
    waits: usize,
    cancel_on_wait: Option<(usize, Arc<AtomicBool>)>,
    /// The number of the wait that goes on without end.
    endless_wait: Option<usize>,
}

impl FakeHost {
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
                is_bluetooth: false,
            })
            .collect();
        Self {
            connections,
            shared,
            snapshots: VecDeque::new(),
            snapshot: vec![endpoint()],
            opens: 0,
            opened: None,
            enumerations: 0,
            enumeration_cost: Duration::ZERO,
            open_cost: Duration::ZERO,
            open_errors: VecDeque::new(),
            never_opens: false,
            fail_host: false,
            waits: 0,
            cancel_on_wait: None,
            endless_wait: None,
        }
    }

    fn first(&mut self) -> Result<&mut Connection, io::Error> {
        self.connections
            .front_mut()
            .ok_or_else(|| io::Error::other("no pending connection"))
    }

    fn seen(&self) -> Result<Vec<String>, io::Error> {
        Ok(self
            .shared
            .seen
            .lock()
            .map_err(|_| io::Error::other("event log poisoned"))?
            .iter()
            .map(|event| format!("{event:?}"))
            .collect())
    }

    /// Check what was written on each connection, that each was closed before it
    /// was dropped, and that before each further one the ports were listed and
    /// the pause was made.
    fn assert_wire(&self, expected: &[&[&[u8]]]) -> TestResult {
        let observed = self.shared.seen.lock().map_err(|_| "event log poisoned")?;
        assert_eq!(self.opens, expected.len(), "exact fresh-open count");
        for (ordinal, writes) in expected.iter().enumerate() {
            let actual: Vec<&[u8]> = observed
                .iter()
                .filter_map(|event| match event {
                    Seen::Write(connection, bytes) if *connection == ordinal => {
                        Some(bytes.as_slice())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(actual, *writes, "exact command scope for handle {ordinal}");
            let close = observed
                .iter()
                .position(|event| *event == Seen::Close(ordinal))
                .ok_or("missing close")?;
            let dropped = observed
                .iter()
                .position(|event| *event == Seen::Drop(ordinal))
                .ok_or("missing drop")?;
            assert!(close < dropped, "close precedes handle drop");
            if let Some(next) = observed
                .iter()
                .position(|event| *event == Seen::Open(ordinal + 1))
            {
                assert!(dropped < next, "old handle drops before the next open");
                let between = observed.get(dropped + 1..next).ok_or("event interval")?;
                assert!(
                    between.contains(&Seen::Enumerate),
                    "each later open requires a new enumeration"
                );
                assert!(
                    between.contains(&Seen::Wait(RETRY_INTERVAL)),
                    "each retry is paced after release"
                );
            }
        }
        drop(observed);
        Ok(())
    }
}

fn not_opened(endpoint: &Endpoint, source: io::Error) -> TransportError {
    TransportError::Open {
        path: endpoint.name().to_owned(),
        source,
    }
}

impl ControlHost for FakeHost {
    type Connection = Connection;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        self.shared
            .record(Seen::Enumerate)
            .and_then(|()| self.shared.advance(self.enumeration_cost))
            .map_err(TransportError::Read)?;
        self.enumerations += 1;
        if let Some(snapshot) = self.snapshots.pop_front() {
            self.snapshot = snapshot;
        }
        Ok(self.snapshot.clone())
    }

    async fn open(
        &mut self,
        selected: &Endpoint,
        baud: NonZeroU32,
    ) -> Result<Self::Connection, TransportError> {
        let is_panel = selected.interface() == Some(Interface::PanelUsb);
        assert!(
            is_panel || selected.uses_bluetooth(),
            "{selected} is neither the panel nor the paired radio"
        );
        assert_eq!(baud.get(), 9600, "preserve the selected CAT baud");
        self.shared
            .record(Seen::Open(self.opens))
            .and_then(|()| self.shared.advance(self.open_cost))
            .map_err(TransportError::Disconnected)?;
        self.opened = Some(selected.name().to_owned());
        if let Some(kind) = self.open_errors.pop_front() {
            return Err(not_opened(selected, io::Error::new(kind, "open failed")));
        }
        if self.never_opens {
            return std::future::pending().await;
        }
        self.opens += 1;
        let next = self.connections.pop_front();
        let mut connection = next
            .ok_or_else(|| not_opened(selected, io::Error::other("unexpected additional open")))?;
        connection.is_bluetooth = selected.uses_bluetooth();
        Ok(connection)
    }

    fn now(&self) -> Duration {
        self.shared
            .elapsed
            .lock()
            .map_or(Duration::ZERO, |elapsed| *elapsed)
    }

    async fn wait(&mut self, duration: Duration) {
        let result = self
            .shared
            .record(Seen::Wait(duration))
            .and_then(|()| self.shared.advance(duration));
        assert!(result.is_ok(), "record simulated wait: {result:?}");
        self.waits += 1;
        if let Some((ordinal, cancelled)) = &self.cancel_on_wait
            && *ordinal == self.waits
        {
            cancelled.store(true, Ordering::Relaxed);
        }
        if self.endless_wait == Some(self.waits) {
            std::future::pending::<()>().await;
        }
    }

    async fn close(&mut self, connection: Connection) -> Result<(), CloseFailure> {
        close_within(connection, CLOSE_BUDGET).await?;
        if self.fail_host {
            return Err(CloseFailure::Host("the record was not written".into()));
        }
        Ok(())
    }
}

fn endpoint() -> SerialCandidate {
    SerialCandidate {
        path: "/dev/cu.readiness-panel".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_PANEL_PID),
    }
}

/// Where [`FakeHost`] has the radio.
fn place() -> Endpoint {
    endpoint().into()
}

/// The panel's port of this or another radio under another path.
fn panel_at(path: &str) -> SerialCandidate {
    SerialCandidate {
        path: path.to_owned(),
        ..endpoint()
    }
}

/// The main unit's port, which has the path of [`endpoint`].
fn main_unit() -> SerialCandidate {
    SerialCandidate {
        pid: Some(TMD750_MAIN_PID),
        ..endpoint()
    }
}

fn identity() -> Result<Identity, Box<dyn std::error::Error>> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.02")?,
        radio_type: RadioType::new("K,2,1")?,
    })
}

fn identity_script(firmware: &[u8], radio_type: &[u8]) -> MockTransport {
    let mut script = MockTransport::new();
    script.expect(b"ID\r", b"ID TM-D750\r");
    script.expect(b"FV\r", firmware);
    script.expect(b"TY\r", radio_type);
    script
}

fn ready_script() -> MockTransport {
    identity_script(b"FV 1.02\r", b"TY K,2,1\r")
}

fn gateway_script(reply: &[u8]) -> MockTransport {
    let mut script = ready_script();
    script.expect(b"GW\r", reply);
    script
}

fn silent_script() -> MockTransport {
    let mut script = MockTransport::new();
    script.expect_hang(b"ID\r");
    script
}

/// Answer neither `command` nor the `ID`s that follow it.
fn fall_silent_at(command: &[u8], script: &mut MockTransport) {
    script.expect_hang(command);
    for _ in 0..3 {
        script.expect_hang(b"ID\r");
    }
}

async fn readiness(
    host: &mut FakeHost,
    cancelled: &AtomicBool,
) -> Result<ReadinessReport, Box<dyn std::error::Error>> {
    let expected = identity()?;
    Ok(verify_readiness(host, &place(), DEFAULT_BAUD, &expected, None, cancelled).await)
}

/// The same, for a radio with DV Gateway Mode Off.
async fn gateway_readiness(
    host: &mut FakeHost,
    cancelled: &AtomicBool,
) -> Result<ReadinessReport, Box<dyn std::error::Error>> {
    let expected = identity()?;
    let off = Some(DvGatewayMode::Off);
    Ok(verify_readiness(host, &place(), DEFAULT_BAUD, &expected, off, cancelled).await)
}

const IDENTITY_WRITES: &[&[u8]] = &[b"ID\r", b"FV\r", b"TY\r"];
const GATEWAY_WRITES: &[&[u8]] = &[b"ID\r", b"FV\r", b"TY\r", b"GW\r"];

#[tokio::test]
async fn silent_id_then_matching_identity_retries_only_after_release_and_reselection() -> TestResult
{
    let mut host = FakeHost::new([silent_script(), ready_script()]);
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert!(report.succeeded(), "{report:?}");
    assert!(report.released());
    host.assert_wire(&[&[b"ID\r"], IDENTITY_WRITES])?;
    assert_eq!(report.attempts.len(), 2, "both attempts stay in the report");
    let first = report.attempts.first().ok_or("first attempt")?;
    assert_ne!(first.enumerations, []);
    assert!(matches!(
        first.outcome,
        ReadinessOutcome::Failed(ReadinessError::Cat(Error::Timeout { .. }))
    ));
    assert!(
        first
            .connection
            .as_ref()
            .is_some_and(|connection| connection.identity.is_none() && connection.released())
    );
    let last = report.attempts.last().ok_or("last attempt")?;
    assert!(last.outcome.is_matched());
    assert_eq!(
        last.connection
            .as_ref()
            .and_then(|connection| connection.identity.as_ref()),
        Some(&identity()?)
    );
    assert_eq!(report.endpoint(), Some(&place()));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn repeated_silence_ends_with_the_budget() -> TestResult {
    // The clock of the host moves only in its waits, so that this many attempts
    // fit.
    let usable = READINESS_BUDGET.saturating_sub(ATTEMPT_ALLOWANCE);
    let attempts = usize::try_from(usable.as_secs() / RETRY_INTERVAL.as_secs())? + 1;
    let mut host = FakeHost::new((0..=attempts).map(|_| silent_script()));
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.ending, ReadinessEnding::BudgetExhausted);
    assert!(!report.succeeded());
    assert_eq!(report.endpoint(), None);
    let identity_only: &[&[u8]] = &[b"ID\r"];
    host.assert_wire(&vec![identity_only; attempts])?;
    assert_eq!(report.attempts.len(), attempts);
    assert!(matches!(
        report.last_error(),
        Some(ReadinessError::Cat(Error::Timeout { .. }))
    ));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_incomplete_or_strange_answer_is_asked_for_again() -> TestResult {
    let mut partial = MockTransport::new();
    partial.expect_partial_then_hang(b"ID\r", b"ID TM-");
    let mut firmware = MockTransport::new();
    firmware.expect(b"ID\r", b"ID TM-D750\r");
    fall_silent_at(b"FV\r", &mut firmware);
    let mut radio_type = MockTransport::new();
    radio_type.expect(b"ID\r", b"ID TM-D750\r");
    radio_type.expect(b"FV\r", b"FV 1.02\r");
    fall_silent_at(b"TY\r", &mut radio_type);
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
        let mut host = FakeHost::new([script, ready_script()]);
        let report = readiness(&mut host, &AtomicBool::new(false)).await?;
        assert!(report.succeeded(), "{report:?}");
        host.assert_wire(&[commands, IDENTITY_WRITES])?;
    }
    Ok(())
}

#[tokio::test]
async fn complete_but_different_firmware_never_retries() -> TestResult {
    let mut host = FakeHost::new([identity_script(b"FV 1.03\r", b"TY K,2,1\r"), ready_script()]);
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.ending, ReadinessEnding::Failed);
    assert!(matches!(
        report.attempts.first().map(|attempt| &attempt.outcome),
        Some(ReadinessOutcome::Failed(
            ReadinessError::IdentityMismatch { .. }
        ))
    ));
    host.assert_wire(&[IDENTITY_WRITES])?;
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
        let mut host = FakeHost::new([silent_script(), ready_script()]);
        host.first()?.fault = fault;
        let report = readiness(&mut host, &AtomicBool::new(false)).await?;
        assert!(report.succeeded(), "{fault:?}: {report:?}");
        host.assert_wire(&[&[b"ID\r"], IDENTITY_WRITES])?;
        assert_eq!(
            report.released(),
            !matches!(fault, Fault::Close | Fault::CloseTimeout),
            "{fault:?}"
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_match_whose_port_was_not_closed_is_asked_for_again() -> TestResult {
    let mut host = FakeHost::new([ready_script(), ready_script()]);
    host.first()?.fault = Fault::Close;
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert!(report.succeeded(), "{report:?}");
    host.assert_wire(&[IDENTITY_WRITES, IDENTITY_WRITES])?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_failure_of_the_host_is_final() -> TestResult {
    for script in [ready_script(), silent_script()] {
        let mut host = FakeHost::new([script, ready_script()]);
        host.fail_host = true;
        let report = readiness(&mut host, &AtomicBool::new(false)).await?;
        assert_eq!(report.ending, ReadinessEnding::Failed);
        assert_eq!(host.opens, 1);
    }
    Ok(())
}

#[tokio::test]
async fn a_port_that_does_not_open_yet_is_tried_again() -> TestResult {
    let mut host = FakeHost::new([ready_script()]);
    host.open_errors = VecDeque::from([
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::ResourceBusy,
        io::ErrorKind::NotFound,
    ]);
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert!(report.succeeded(), "{report:?}");
    assert!(report.released(), "a failed open holds nothing");
    assert_eq!(report.attempts.len(), 4);
    for attempt in report.attempts.iter().take(3) {
        assert!(
            matches!(
                attempt.outcome,
                ReadinessOutcome::Failed(ReadinessError::Open(_))
            ),
            "{attempt:?}"
        );
    }
    host.assert_wire(&[IDENTITY_WRITES])?;

    let mut busy = FakeHost::new([]);
    busy.open_errors = std::iter::repeat_n(io::ErrorKind::ResourceBusy, 100).collect();
    let report = readiness(&mut busy, &AtomicBool::new(false)).await?;
    assert_eq!(report.ending, ReadinessEnding::BudgetExhausted);
    assert!(matches!(report.last_error(), Some(ReadinessError::Open(_))));
    busy.assert_wire(&[])?;
    Ok(())
}

#[tokio::test]
async fn cancellation_during_silent_id_or_close_prevents_another_attempt() -> TestResult {
    for during_write in [true, false] {
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut host = FakeHost::new([silent_script(), ready_script()]);
        if during_write {
            host.first()?.cancel_on_write = Some((Vec::new(), Arc::clone(&cancelled)));
        } else {
            host.first()?.cancel_on_close = Some(Arc::clone(&cancelled));
        }
        let report = readiness(&mut host, &cancelled).await?;
        assert!(!report.succeeded());
        host.assert_wire(&[&[b"ID\r"]])?;
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_during_identity_finishes_the_tuple_and_close() -> TestResult {
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut host = FakeHost::new([ready_script(), ready_script()]);
    host.first()?.cancel_on_write = Some((Vec::new(), Arc::clone(&cancelled)));
    let report = readiness(&mut host, &cancelled).await?;
    assert_eq!(report.ending, ReadinessEnding::Cancelled);
    host.assert_wire(&[IDENTITY_WRITES])?;
    Ok(())
}

#[tokio::test]
async fn cancellation_before_work_or_during_settle_prevents_open() -> TestResult {
    for initially_cancelled in [true, false] {
        let cancelled = Arc::new(AtomicBool::new(initially_cancelled));
        let mut host = FakeHost::new([ready_script()]);
        host.cancel_on_wait = Some((1, Arc::clone(&cancelled)));
        let report = readiness(&mut host, &cancelled).await?;
        assert_eq!(report.ending, ReadinessEnding::Cancelled);
        host.assert_wire(&[])?;
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_during_retry_wait_prevents_another_open() -> TestResult {
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut host = FakeHost::new([silent_script(), ready_script()]);
    host.cancel_on_wait = Some((2, Arc::clone(&cancelled)));
    let report = readiness(&mut host, &cancelled).await?;
    assert_eq!(report.ending, ReadinessEnding::Cancelled);
    host.assert_wire(&[&[b"ID\r"]])?;
    Ok(())
}

#[tokio::test]
async fn a_port_is_followed_to_its_new_path() -> TestResult {
    // The main unit's port comes back first and takes the path of the panel's.
    let moved = panel_at("/dev/cu.moved");
    let mut host = FakeHost::new([ready_script()]);
    host.snapshots = VecDeque::from([
        Vec::new(),
        vec![main_unit()],
        vec![main_unit(), moved.clone()],
    ]);
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert!(report.succeeded(), "{report:?}");
    assert_eq!(host.opened.as_ref(), Some(&moved.path));
    assert_eq!(report.endpoint(), Some(&moved.into()));
    host.assert_wire(&[IDENTITY_WRITES])?;
    Ok(())
}

#[tokio::test]
async fn absent_endpoint_is_polled_then_reported_after_the_budget() -> TestResult {
    let mut host = FakeHost::new([ready_script()]);
    host.snapshots = VecDeque::from([Vec::new(), Vec::new(), vec![endpoint()]]);
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert!(report.succeeded());
    let attempt = report.attempts.first().ok_or("attempt")?;
    let polled: Vec<Duration> = attempt
        .enumerations
        .iter()
        .take(3)
        .map(|enumeration| enumeration.elapsed)
        .collect();
    let expected = [0, 1, 2].map(|times| ENUMERATION_INTERVAL.saturating_mul(times));
    assert_eq!(polled, expected, "the port is looked for until it is back");

    let mut host = FakeHost::new([ready_script()]);
    host.snapshot = Vec::new();
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.ending, ReadinessEnding::Failed);
    assert!(matches!(
        report.attempts.first().map(|attempt| &attempt.outcome),
        Some(ReadinessOutcome::Failed(
            ReadinessError::EndpointAbsent { .. }
        ))
    ));
    host.assert_wire(&[])?;
    Ok(())
}

/// While the panel starts, its port is there and nobody reads it.
#[tokio::test]
async fn the_panel_is_left_alone_while_it_starts() -> TestResult {
    let (here, away) = (vec![endpoint()], Vec::new());
    let last_moment = READINESS_BUDGET.saturating_sub(ATTEMPT_ALLOWANCE);
    // It is looked for every quarter of a second while it is away.
    let away_for = |time: Duration| {
        let looks = time.as_millis() / ENUMERATION_INTERVAL.as_millis();
        let mut snapshots: VecDeque<_> = (0..looks).map(|_| away.clone()).collect();
        snapshots.push_back(here.clone());
        snapshots
    };
    let second = Duration::from_secs(1);
    let mut twice = away_for(second);
    twice.extend(away_for(second));
    for (snapshots, answered_after, case) in [
        (VecDeque::from([here.clone()]), Duration::ZERO, "never away"),
        (away_for(second), second.saturating_add(PANEL_START), "once"),
        (
            twice,
            // The look that finds it there for the first time is a second before
            // the next one.
            second.saturating_mul(3).saturating_add(PANEL_START),
            "twice",
        ),
        (
            away_for(last_moment.saturating_sub(second)),
            last_moment,
            "back when the time is nearly over",
        ),
    ] {
        let mut host = FakeHost::new([ready_script()]);
        host.snapshots = snapshots;
        let report = readiness(&mut host, &AtomicBool::new(false)).await?;
        assert!(report.succeeded(), "{case}: {report:?}");
        assert_eq!(report.elapsed, answered_after, "{case}");
        host.assert_wire(&[IDENTITY_WRITES])?;
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_while_the_panel_starts_prevents_open() -> TestResult {
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut host = FakeHost::new([ready_script()]);
    host.snapshots = VecDeque::from([Vec::new(), vec![endpoint()]]);
    // The first wait is before the search, the second while the port is away.
    host.cancel_on_wait = Some((3, Arc::clone(&cancelled)));
    let report = readiness(&mut host, &cancelled).await?;
    assert_eq!(report.ending, ReadinessEnding::Cancelled);
    host.assert_wire(&[])?;
    Ok(())
}

/// The main unit's port comes back when the radio is ready.
#[tokio::test]
async fn the_main_units_port_is_used_as_soon_as_it_is_back() -> TestResult {
    let mut host = FakeHost::new(Vec::new());
    host.snapshots = VecDeque::from([Vec::new(), vec![main_unit()]]);
    let mut attempt = ReadinessAttempt::pending();
    let limits = Limits {
        started: Duration::ZERO,
        budget: READINESS_BUDGET,
        allowance: ATTEMPT_ALLOWANCE,
    };
    let place = main_unit().into();
    let stop = AtomicBool::new(false);
    let found = await_endpoint(&mut host, &place, &mut attempt, &stop, limits).await;
    assert_eq!(found, Some(place));
    assert_eq!(host.now(), ENUMERATION_INTERVAL, "no other wait");
    Ok(())
}

#[tokio::test]
async fn insufficient_identity_and_close_budget_prevents_open() -> TestResult {
    let mut host = FakeHost::new([ready_script()]);
    host.enumeration_cost = Duration::from_secs(50);
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.ending, ReadinessEnding::Failed);
    assert!(matches!(
        report.attempts.first().map(|attempt| &attempt.outcome),
        Some(ReadinessOutcome::Failed(ReadinessError::BudgetExhausted))
    ));
    host.assert_wire(&[])?;
    Ok(())
}

#[tokio::test]
async fn deadline_expiry_during_open_still_closes_without_cat() -> TestResult {
    let mut host = FakeHost::new([ready_script()]);
    host.open_cost = Duration::from_secs(61);
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.ending, ReadinessEnding::Failed);
    host.assert_wire(&[&[]])?;
    Ok(())
}

#[tokio::test]
async fn attempt_and_cleanup_time_consume_the_shared_retry_budget() -> TestResult {
    let mut host = FakeHost::new([silent_script(), ready_script()]);
    host.first()?.close_cost = Duration::from_secs(49);
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.ending, ReadinessEnding::BudgetExhausted);
    host.assert_wire(&[&[b"ID\r"]])?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_strange_or_missing_gateway_reply_is_asked_for_again() -> TestResult {
    let and = |ids: usize| [GATEWAY_WRITES, &vec![&b"ID\r"[..]; ids]].concat();
    let mut silent = ready_script();
    fall_silent_at(b"GW\r", &mut silent);
    let mut refused = gateway_script(b"N\r");
    refused.expect(b"ID\r", b"ID TM-D750\r");
    for (script, writes) in [
        (silent, and(3).as_slice()),
        (refused, &and(1)),
        (gateway_script(b"GW invalid\r"), GATEWAY_WRITES),
        (gateway_script(b"MD 0,0\r"), GATEWAY_WRITES),
    ] {
        let mut host = FakeHost::new([script, gateway_script(b"GW 0\r")]);
        let report = gateway_readiness(&mut host, &AtomicBool::new(false)).await?;
        assert!(report.succeeded(), "{report:?}");
        let failed = report.attempts.first().ok_or("no first attempt")?;
        let failed = failed.connection.as_ref().ok_or("no first connection")?;
        assert_eq!(failed.gateway, None);
        assert!(failed.released(), "{failed:?}");
        host.assert_wire(&[writes, GATEWAY_WRITES])?;
    }
    Ok(())
}

#[tokio::test]
async fn another_radio_is_not_asked_for_its_gateway() -> TestResult {
    for (firmware, radio_type) in [
        (b"FV 1.03\r".as_slice(), b"TY K,2,1\r".as_slice()),
        (b"FV 1.02\r", b"TY J,2,1\r"),
    ] {
        let mut host = FakeHost::new([identity_script(firmware, radio_type)]);
        let report = gateway_readiness(&mut host, &AtomicBool::new(false)).await?;
        let error = report.last_error();
        assert!(
            matches!(error, Some(ReadinessError::IdentityMismatch { .. })),
            "{error:?}"
        );
        host.assert_wire(&[IDENTITY_WRITES])?;
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_before_or_during_the_gateway_query_still_closes() -> TestResult {
    for (trigger, writes) in [
        (b"TY\r".as_slice(), IDENTITY_WRITES),
        (b"GW\r", GATEWAY_WRITES),
    ] {
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut host = FakeHost::new([gateway_script(b"GW 0\r")]);
        host.first()?.cancel_on_write = Some((trigger.to_vec(), Arc::clone(&cancelled)));
        let report = gateway_readiness(&mut host, &cancelled).await?;
        assert_eq!(report.ending, ReadinessEnding::Cancelled, "{trigger:?}");
        assert!(report.released(), "{report:?}");
        host.assert_wire(&[writes])?;
    }
    Ok(())
}

#[tokio::test]
async fn a_failed_close_does_not_hide_an_earlier_failure() -> TestResult {
    let mut host = FakeHost::new([gateway_script(b"GW 2\r")]);
    host.first()?.fault = Fault::Close;
    let report = gateway_readiness(&mut host, &AtomicBool::new(false)).await?;
    let error = report.last_error();
    assert!(
        matches!(error, Some(ReadinessError::GatewayMismatch { .. })),
        "{error:?}"
    );
    assert!(!report.released(), "{report:?}");
    host.assert_wire(&[GATEWAY_WRITES])?;
    Ok(())
}

#[tokio::test]
async fn one_of_several_ports_is_not_guessed() -> TestResult {
    let others = vec![panel_at("/dev/cu.first"), panel_at("/dev/cu.second")];
    let mut host = FakeHost::new([ready_script()]);
    host.snapshot = others.clone();
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.ending, ReadinessEnding::Failed);
    let error = report.last_error().ok_or("no error")?;
    assert_eq!(
        error.to_string(),
        "the port did not come back, and it can be any of /dev/cu.first, /dev/cu.second"
    );
    host.assert_wire(&[])?;

    // What is there at the end is the reason.
    let mut host = FakeHost::new([ready_script()]);
    host.snapshots = VecDeque::from([others.clone(), Vec::new()]);
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    let error = report.last_error();
    assert!(
        matches!(error, Some(ReadinessError::EndpointAbsent { .. })),
        "{error:?}"
    );

    // The port from before is found among them as soon as it is back.
    let mut host = FakeHost::new([ready_script()]);
    host.snapshots = VecDeque::from([others.clone(), [others, vec![endpoint()]].concat()]);
    let report = readiness(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.endpoint(), Some(&place()));
    host.assert_wire(&[IDENTITY_WRITES])?;
    Ok(())
}

#[tokio::test]
async fn the_bounded_close_helper_reports_a_timeout_and_drops_the_connection() -> TestResult {
    let shared = Arc::new(Shared::default());
    let connection = Connection {
        ordinal: 7,
        script: MockTransport::new(),
        shared: Arc::clone(&shared),
        fault: Fault::CloseTimeout,
        cancel_on_write: None,
        cancel_on_close: None,
        close_cost: Duration::ZERO,
        is_bluetooth: false,
    };
    let result = close_within(connection, Duration::from_millis(20)).await;
    assert!(
        matches!(result, Err(CloseFailure::Timeout { budget }) if budget == Duration::from_millis(20))
    );
    let seen = shared
        .seen
        .lock()
        .map_err(|_| "event log poisoned")?
        .iter()
        .map(|event| format!("{event:?}"))
        .collect::<Vec<_>>();
    assert_eq!(seen, ["Close(7)", "Drop(7)"]);
    Ok(())
}

#[test]
fn the_attempt_allowances_cover_their_exchanges_and_the_close() {
    assert_eq!(
        ATTEMPT_ALLOWANCE,
        Duration::from_secs(9) + Duration::from_secs(2)
    );
    assert_eq!(
        GATEWAY_ATTEMPT_ALLOWANCE,
        Duration::from_secs(12) + Duration::from_secs(2)
    );
    for allowance in [ATTEMPT_ALLOWANCE, GATEWAY_ATTEMPT_ALLOWANCE] {
        assert!(can_dispatch(Duration::ZERO, allowance, allowance));
        assert!(!can_dispatch(
            Duration::from_millis(1),
            allowance,
            allowance
        ));
    }
}

#[tokio::test]
async fn a_required_gateway_is_read_on_the_connection_whose_identity_matched() -> TestResult {
    let mut host = FakeHost::new([silent_script(), gateway_script(b"GW 0\r")]);
    let report = gateway_readiness(&mut host, &AtomicBool::new(false)).await?;
    assert!(report.succeeded(), "{report:?}");
    host.assert_wire(&[&[b"ID\r"], GATEWAY_WRITES])?;
    let matched = report
        .attempts
        .last()
        .and_then(|attempt| attempt.connection.as_ref())
        .ok_or("matched connection missing")?;
    assert_eq!(matched.gateway, Some(DvGatewayMode::Off));
    Ok(())
}

#[tokio::test]
async fn a_required_gateway_mismatch_ends_readiness_without_another_open() -> TestResult {
    let mut host = FakeHost::new([gateway_script(b"GW 2\r")]);
    let report = gateway_readiness(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.ending, ReadinessEnding::Failed);
    assert!(
        matches!(
            report.attempts.last().map(|attempt| &attempt.outcome),
            Some(ReadinessOutcome::Failed(ReadinessError::GatewayMismatch {
                required: DvGatewayMode::Off,
                actual: DvGatewayMode::Terminal,
            }))
        ),
        "{report:?}"
    );
    host.assert_wire(&[GATEWAY_WRITES])?;
    Ok(())
}

#[tokio::test]
async fn a_required_gateway_reserves_its_larger_attempt_allowance() -> TestResult {
    let cost = READINESS_BUDGET
        .saturating_sub(GATEWAY_ATTEMPT_ALLOWANCE)
        .saturating_add(Duration::from_millis(1));
    assert!(
        READINESS_BUDGET.saturating_sub(cost) >= ATTEMPT_ALLOWANCE,
        "the remaining budget still covers an identity-only attempt"
    );
    let mut host = FakeHost::new([gateway_script(b"GW 0\r")]);
    host.enumeration_cost = cost;
    let report = gateway_readiness(&mut host, &AtomicBool::new(false)).await?;
    assert!(
        matches!(
            report.attempts.first().map(|attempt| &attempt.outcome),
            Some(ReadinessOutcome::Failed(ReadinessError::BudgetExhausted))
        ),
        "{report:?}"
    );
    host.assert_wire(&[])?;
    let mut identity_only = FakeHost::new([ready_script()]);
    identity_only.enumeration_cost = cost;
    let report = readiness(&mut identity_only, &AtomicBool::new(false)).await?;
    assert!(report.succeeded(), "{report:?}");
    identity_only.assert_wire(&[IDENTITY_WRITES])?;
    Ok(())
}

#[tokio::test]
async fn endpoints_other_than_the_operation_panel_need_no_settle_wait() -> TestResult {
    for pid in [Some(TMD750_MAIN_PID), Some(0x1234), None] {
        let mut host = FakeHost::new(Vec::new());
        let other = SerialCandidate { pid, ..endpoint() };
        let report = await_settled(&mut host, &other, &AtomicBool::new(false)).await;
        assert!(
            matches!(report.outcome, SettleOutcome::NotRequired),
            "{report:?}"
        );
        assert!(report.settled());
        assert!(host.seen()?.is_empty(), "no enumeration, wait or open");
    }
    Ok(())
}

#[tokio::test]
async fn a_continuous_enumeration_wait_applies_to_every_usb_role() -> TestResult {
    let main_unit = SerialCandidate {
        pid: Some(TMD750_MAIN_PID),
        ..endpoint()
    };
    let mut host = FakeHost::new(Vec::new());
    host.snapshot = vec![main_unit.clone()];
    let report = await_continuous_enumeration(&mut host, &main_unit, &AtomicBool::new(false)).await;
    assert!(
        matches!(report.outcome, SettleOutcome::Settled),
        "{report:?}"
    );
    assert_eq!(report.elapsed, SETTLE_QUIET);
    assert_eq!(
        report.enumerations.len(),
        usize::try_from(SETTLE_QUIET.as_secs())? + 1,
        "one enumeration per poll interval"
    );
    assert_eq!(host.opens, 0, "the wait opens nothing");
    Ok(())
}

#[tokio::test]
async fn the_operation_panel_settles_after_continuous_enumeration() -> TestResult {
    let mut host = FakeHost::new(Vec::new());
    let report = await_settled(&mut host, &endpoint(), &AtomicBool::new(false)).await;
    assert!(
        matches!(report.outcome, SettleOutcome::Settled),
        "{report:?}"
    );
    assert_eq!(report.elapsed, SETTLE_QUIET);
    let times: Vec<Duration> = report
        .enumerations
        .iter()
        .map(|enumeration| enumeration.elapsed)
        .collect();
    let expected: Vec<Duration> = (0..=SETTLE_QUIET.as_secs())
        .map(Duration::from_secs)
        .collect();
    assert_eq!(times, expected, "one enumeration per poll interval");
    assert_eq!(host.opens, 0, "the settle wait opens nothing");
    Ok(())
}

#[tokio::test]
async fn an_absence_restarts_the_quiet_period() -> TestResult {
    let mut host = FakeHost::new(Vec::new());
    host.snapshots = VecDeque::from([
        vec![endpoint()],
        vec![endpoint()],
        Vec::new(),
        vec![endpoint()],
    ]);
    let report = await_settled(&mut host, &endpoint(), &AtomicBool::new(false)).await;
    assert!(
        matches!(report.outcome, SettleOutcome::Settled),
        "{report:?}"
    );
    assert_eq!(
        report.elapsed,
        SETTLE_QUIET.saturating_add(SETTLE_POLL_INTERVAL.saturating_mul(3)),
        "the quiet period restarts at the first enumeration after the absence"
    );
    Ok(())
}

#[tokio::test]
async fn an_endpoint_that_never_stays_enumerated_is_unsettled_at_the_budget() -> TestResult {
    let mut host = FakeHost::new(Vec::new());
    host.snapshot = Vec::new();
    let report = await_settled(&mut host, &endpoint(), &AtomicBool::new(false)).await;
    assert!(
        matches!(
            report.outcome,
            SettleOutcome::Failed(ReadinessError::Unsettled { quiet, budget })
                if quiet == SETTLE_QUIET && budget == SETTLE_BUDGET
        ),
        "{report:?}"
    );
    assert!(!report.settled());
    assert_eq!(report.elapsed, SETTLE_BUDGET);
    assert_eq!(host.opens, 0);
    Ok(())
}

#[tokio::test]
async fn a_new_path_restarts_the_quiet_period() -> TestResult {
    let moved = panel_at("/dev/cu.moved");
    let mut host = FakeHost::new(Vec::new());
    host.snapshots = VecDeque::from([
        vec![endpoint()],
        vec![endpoint()],
        vec![main_unit(), moved.clone()],
    ]);
    let report = await_settled(&mut host, &endpoint(), &AtomicBool::new(false)).await;
    assert!(report.settled(), "{report:?}");
    assert_eq!(report.endpoint, moved);
    assert_eq!(
        report.elapsed,
        SETTLE_QUIET.saturating_add(SETTLE_POLL_INTERVAL.saturating_mul(2))
    );
    Ok(())
}

#[tokio::test]
async fn the_settle_wait_does_not_guess_among_several_ports() -> TestResult {
    let others = vec![panel_at("/dev/cu.first"), panel_at("/dev/cu.second")];
    let mut host = FakeHost::new(Vec::new());
    host.snapshot = others.clone();
    let report = await_settled(&mut host, &endpoint(), &AtomicBool::new(false)).await;
    assert!(
        matches!(
            &report.outcome,
            SettleOutcome::Failed(ReadinessError::Ambiguous { paths }) if paths.len() == 2
        ),
        "{report:?}"
    );
    assert_eq!(report.elapsed, SETTLE_BUDGET);

    // What is there at the end is the reason.
    let mut host = FakeHost::new(Vec::new());
    host.snapshots = VecDeque::from([others, Vec::new()]);
    let report = await_settled(&mut host, &endpoint(), &AtomicBool::new(false)).await;
    assert!(
        matches!(
            report.outcome,
            SettleOutcome::Failed(ReadinessError::Unsettled { .. })
        ),
        "{report:?}"
    );
    Ok(())
}

#[tokio::test]
async fn cancellation_stops_the_settle_wait_before_the_next_enumeration() -> TestResult {
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut host = FakeHost::new(Vec::new());
    host.cancel_on_wait = Some((3, Arc::clone(&cancelled)));
    let report = await_settled(&mut host, &endpoint(), &cancelled).await;
    assert!(
        matches!(report.outcome, SettleOutcome::Cancelled),
        "{report:?}"
    );
    assert_eq!(report.enumerations.len(), 3);
    Ok(())
}
