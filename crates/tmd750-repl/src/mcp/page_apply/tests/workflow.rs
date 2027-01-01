//! A write from the first connection to the check over the second, with
//! simulated connections: the comparison, the journal, the readback, and what
//! follows programming mode.
//!
//! The tests of the order read the files of the run.

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kenwood_tmd750::Identity;
use kenwood_tmd750::protocol::mcp::{ACK, Header, NAK};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::radio::readiness::BLUETOOTH_SETTLE;
use kenwood_tmd750::transport::{
    DEFAULT_BAUD, KENWOOD_VID, SerialCandidate, TMD750_MAIN_PID, TMD750_PANEL_PID,
};
use kenwood_tmd750::types::{
    Address, DvGatewayMode, FirmwareIdentity, Page, RadioModel, RadioType,
};
use kenwood_transport::bluetooth::{BluetoothService, RfcommChannel};
use kenwood_transport::{MockTransport, Transport, TransportError};
use serde_json::{Map, Value};

use crate::capture::Recorder;
use crate::mcp::ExitDisposition;
use crate::mcp::link::{NativeLink, UsbLink};
use crate::mcp::other_ports::fixture::{
    COMPLETE, COMPLETED_AT_THE_PANEL, END_AT_THE_PANEL, ENDED_AT_THE_PANEL, WithPanel,
};
use crate::mcp::page_apply::{
    Afterwards, Captures, PagePlan, PlanKind, WorkflowResult, run_workflow,
};
use crate::mcp::reconnect::{Backend, PostExit, VerificationOutcome, VerificationStage};
use crate::mcp::wlan::fixture::looks_for_wlan;
use crate::native;

mod afterwards;
mod clock;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Open(usize),
    Write(usize, Vec<u8>),
    Baud(usize, u32),
    Close(usize),
    Dropped(usize),
    Enumerate,
    /// A native backend wait, such as the hold after an exit.
    Wait(Duration),
}

type Log = Arc<Mutex<Vec<Event>>>;

fn append(log: &Log, event: Event) -> Result<(), TransportError> {
    log.lock()
        .map_err(|_| TransportError::Write(io::Error::other("test log poisoned")))?
        .push(event);
    Ok(())
}

fn records(path: &Path) -> Result<Vec<Value>, TestError> {
    let text = std::fs::read_to_string(path)?;
    assert!(
        text.is_empty() || text.ends_with('\n'),
        "capture records must retain complete lines"
    );
    let records = text
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<Value>, _>>()?;
    for (index, record) in records.iter().enumerate() {
        assert_eq!(
            record.get("sequence"),
            Some(&serde_json::json!(index)),
            "record sequence must be contiguous"
        );
        let timestamp = record
            .get("utc_unix_nanoseconds")
            .and_then(Value::as_str)
            .ok_or("record timestamp missing")?
            .parse::<i128>()?;
        assert!(
            timestamp > 0,
            "capture timestamps must be actual UTC observations"
        );
    }
    Ok(records)
}

fn kind(record: &Value) -> Option<&str> {
    record.pointer("/event/kind").and_then(Value::as_str)
}

#[derive(Debug, PartialEq, Eq, serde::Deserialize)]
struct RecordedPage {
    address: u32,
    length: usize,
    expected: Vec<u8>,
    replacement: Vec<u8>,
}

impl From<&PageReplacement> for RecordedPage {
    fn from(replacement: &PageReplacement) -> Self {
        Self {
            address: replacement.page().address().as_u32(),
            length: replacement.page().len(),
            expected: replacement.expected().to_vec(),
            replacement: replacement.replacement().to_vec(),
        }
    }
}

#[derive(Debug)]
struct Proof {
    directory: PathBuf,
    pages: Pages,
    endpoint: SerialCandidate,
}

impl Proof {
    fn transcript(&self, id: usize) -> PathBuf {
        self.directory.join(if id == 0 {
            "transcript.jsonl"
        } else {
            "post-exit-transcript.jsonl"
        })
    }

    fn journal(&self) -> PathBuf {
        self.directory.join("settings-journal.jsonl")
    }

    fn before_open(&self, id: usize, log: &Log) -> TestResult {
        let captured = records(&self.transcript(id))?;
        let request = captured.last().ok_or("opening request not recorded")?;
        assert_eq!(
            kind(request),
            Some("open_requested"),
            "record the request before acquiring a handle"
        );
        assert_eq!(
            request.pointer("/event/path"),
            Some(&serde_json::json!(self.endpoint.path)),
            "opening evidence must bind the selected endpoint"
        );
        assert_eq!(
            request.pointer("/event/baud"),
            Some(&serde_json::json!(9600)),
            "opening evidence must bind the fixed baud"
        );
        let journal = records(&self.journal())?;
        let prepared = journal.first().ok_or("prepared plan missing before open")?;
        assert_eq!(
            kind(prepared),
            Some("prepared"),
            "the immutable plan must precede radio access"
        );
        let recorded: Vec<RecordedPage> = serde_json::from_value(
            prepared
                .pointer("/event/pages")
                .ok_or("prepared pages missing")?
                .clone(),
        )?;
        assert_eq!(
            recorded,
            self.pages
                .replacements
                .iter()
                .map(RecordedPage::from)
                .collect::<Vec<_>>(),
            "preparation must retain every complete target and guard image"
        );
        if id == 1 {
            let events = log.lock().map_err(|_| "test log poisoned")?;
            assert!(
                events.contains(&Event::Close(0)),
                "original close must precede fresh opening"
            );
            assert!(
                events.contains(&Event::Dropped(0)),
                "original drop must precede fresh opening"
            );
            drop(events);
            let finished = journal
                .last()
                .ok_or("original evidence missing before fresh open")?;
            assert_eq!(
                kind(finished),
                Some("original_finished"),
                "original lifecycle evidence must precede fresh opening"
            );
            assert_eq!(
                finished.pointer("/event/evidence/exit"),
                Some(&serde_json::json!("acknowledged")),
                "fresh opening requires acknowledged detached exit"
            );
        }
        Ok(())
    }

    fn before_protocol(&self, id: usize, bytes: &[u8]) -> TestResult {
        let captured = records(&self.transcript(id))?;
        assert!(
            captured.iter().any(|record| matches!(
                kind(record),
                Some("open_completed" | "native_open_completed")
            )),
            "opening completion must be captured before protocol dispatch"
        );
        let request = captured.last().ok_or("protocol request not captured")?;
        assert_eq!(
            kind(request),
            Some("write_requested"),
            "required capture must precede actual dispatch"
        );
        assert_eq!(
            request.pointer("/event/bytes"),
            Some(&serde_json::json!(bytes)),
            "capture must retain exact dispatched bytes"
        );
        if matches!(bytes.first(), Some(b'W' | b'Z')) {
            assert_eq!(
                id, 0,
                "the fresh CAT handle must never issue a memory write"
            );
            self.before_write(bytes)?;
        }
        Ok(())
    }

    fn before_write(&self, bytes: &[u8]) -> TestResult {
        let journal = records(&self.journal())?;
        let intent = journal.last().ok_or("write intent missing")?;
        assert_eq!(
            kind(intent),
            Some("before_write"),
            "the durable intent must immediately precede its write"
        );
        let recorded: RecordedPage = serde_json::from_value(
            intent
                .pointer("/event/page")
                .ok_or("complete intended page missing")?
                .clone(),
        )?;
        let replacement = self
            .pages
            .replacements
            .iter()
            .find(|replacement| replacement.page().address().as_u32() == recorded.address)
            .ok_or("intent page is outside the immutable plan")?;
        assert!(
            !replacement.is_noop(),
            "unchanged guards must not create write intents"
        );
        assert_eq!(
            recorded,
            RecordedPage::from(replacement),
            "intent must retain the exact complete before and after images"
        );
        assert!(
            replacement
                .requests()
                .iter()
                .any(|request| request == bytes),
            "each request must write a part of the page whose intent is recorded"
        );
        Ok(())
    }
}

#[derive(Debug)]
struct Connection {
    id: usize,
    mock: MockTransport,
    proof: Arc<Proof>,
    log: Log,
    is_bluetooth: bool,
    fail_close: bool,
    error_after: Option<Vec<u8>>,
    cancellation: Option<(Vec<u8>, Arc<AtomicBool>)>,
}

impl Transport for Connection {
    fn uses_bluetooth(&self) -> bool {
        self.is_bluetooth
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        self.proof
            .before_protocol(self.id, bytes)
            .map_err(|error| TransportError::Write(io::Error::other(error)))?;
        append(&self.log, Event::Write(self.id, bytes.to_vec()))?;
        self.mock.write(bytes).await?;
        if let Some((trigger, flag)) = &self.cancellation
            && bytes == trigger
        {
            flag.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        if self
            .error_after
            .as_ref()
            .is_some_and(|trigger| self.mock.writes().last() == Some(trigger))
        {
            let _consumed = self.error_after.take();
            return Err(TransportError::Read(io::Error::from_raw_os_error(6)));
        }
        self.mock.read(bytes).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        append(&self.log, Event::Close(self.id))?;
        self.mock.assert_complete();
        if self.fail_close {
            return Err(TransportError::Disconnected(io::Error::other(
                "scripted close failure",
            )));
        }
        self.mock.close().await
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        append(&self.log, Event::Baud(self.id, baud.get()))?;
        self.mock.set_baud_rate(baud)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Ok(mut log) = self.log.lock() {
            log.push(Event::Dropped(self.id));
        }
    }
}

#[derive(Debug)]
struct TestBackend {
    connections: VecDeque<Connection>,
    proof: Arc<Proof>,
    log: Log,
    opens: usize,
    elapsed: Duration,
    endpoint: SerialCandidate,
}

impl Backend for TestBackend {
    type Connection = Connection;

    fn open(
        &mut self,
        selected: &SerialCandidate,
        baud: NonZeroU32,
    ) -> Result<Connection, TransportError> {
        assert_eq!(
            selected, &self.endpoint,
            "only the selected endpoint may open"
        );
        assert_eq!(
            baud.get(),
            9600,
            "the ordinary workflow has one fixed CAT baud"
        );
        self.proof
            .before_open(self.opens, &self.log)
            .map_err(|error| TransportError::Open {
                path: selected.path.clone(),
                source: io::Error::other(error),
            })?;
        append(&self.log, Event::Open(self.opens))?;
        self.opens += 1;
        self.connections
            .pop_front()
            .ok_or_else(|| TransportError::Open {
                path: selected.path.clone(),
                source: io::Error::other("unexpected additional handle"),
            })
    }

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        append(&self.log, Event::Enumerate)?;
        Ok(vec![self.endpoint.clone()])
    }

    fn now(&self) -> Duration {
        self.elapsed
    }

    async fn wait(&mut self, duration: Duration) {
        self.elapsed = self.elapsed.saturating_add(duration);
    }
}

fn endpoint() -> SerialCandidate {
    SerialCandidate {
        path: "/dev/cu.page-apply-test".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_MAIN_PID),
    }
}

fn panel_endpoint() -> SerialCandidate {
    SerialCandidate {
        path: "/dev/cu.page-apply-panel".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_PANEL_PID),
    }
}

/// The pages of a command, and the radio of its backup.
#[derive(Clone, Debug)]
struct Pages {
    identity: Identity,
    replacements: Vec<PageReplacement>,
}

impl Pages {
    fn plan(&self, afterwards: Afterwards) -> PagePlan<'_> {
        PagePlan::pages(
            PlanKind::Settings,
            &self.identity,
            &self.replacements,
            Map::new(),
        )
        .with_afterwards(afterwards)
    }
}

/// Four pages, of which the last three change unless `noop` is set.
fn pages(noop: bool) -> Result<Pages, TestError> {
    let mut replacements = Vec::new();
    for (address, length, filler, changed) in [
        (8, 40, 0x11, &[][..]),
        // In the first half of the page, in the second, and in both.
        (0x04_F000, 256, 0xA5, &[26, 27]),
        (0x05_1000, 256, 0x5A, &[200]),
        (0x05_A500, 256, 0xA5, &[3, 130]),
    ] {
        let expected = vec![filler; length];
        let mut replacement = expected.clone();
        for index in changed.iter().filter(|_| !noop) {
            *replacement.get_mut(*index).ok_or("no such byte")? ^= 1;
        }
        let page = Page::new(Address::new(address)?, length)?;
        replacements.push(PageReplacement::new(page, &expected, &replacement)?);
    }
    Ok(Pages {
        identity: identity()?,
        replacements,
    })
}

/// That of [`fresh_script`] with firmware 1.02.
fn identity() -> Result<Identity, TestError> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.02")?,
        radio_type: RadioType::new("K,2,1")?,
    })
}

fn fresh_script(firmware: &[u8], gateway: &[u8]) -> MockTransport {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", firmware);
    mock.expect(b"TY\r", b"TY K,2,1\r");
    mock.expect(b"GW\r", gateway);
    mock
}

/// The radio refuses a change to the value that it has, and is asked after each
/// `N` whether that was its answer.
fn refuse(mock: &mut MockTransport, reading: &[u8], change: &[u8]) {
    mock.expect(reading, change);
    for _ in 0..2 {
        mock.expect(change, b"N\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
    }
}

/// A radio that does not transmit, and is asked to enter programming mode next.
/// In DV Gateway Mode it refuses the squelch level all the time.
fn receiving_script(gateway: &[u8]) -> MockTransport {
    let mut mock = fresh_script(b"FV 1.02\r", gateway);
    if gateway == b"GW 0\r" {
        mock.expect(b"SQ 0\r", b"SQ 0,7\r");
        mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
    } else {
        refuse(&mut mock, b"SQ 0\r", b"SQ 0,7\r");
        mock.expect(b"VD\r", b"VD 1\r");
        mock.expect(b"VD 1\r", b"VD 1\r");
    }
    mock
}

/// A radio that enters programming mode and has WLAN off.
fn entry_script(gateway: &[u8]) -> MockTransport {
    let mut mock = receiving_script(gateway);
    mock.expect(b"0M PROGRAM\r", b"0M\r");
    looks_for_wlan(&mut mock, false);
    mock
}

fn frame(page: Page, bytes: &[u8]) -> Vec<u8> {
    let mut frame = Header::write_request(page).to_vec();
    frame.extend_from_slice(bytes);
    frame
}

fn read(mock: &mut MockTransport, page: Page, bytes: &[u8]) {
    mock.expect(&Header::read_request(page), frame(page, bytes));
    mock.expect(&[ACK], &[ACK]);
}

fn compared_script(pages: &Pages, gateway: &[u8]) -> MockTransport {
    let mut mock = entry_script(gateway);
    for replacement in &pages.replacements {
        read(&mut mock, replacement.page(), replacement.expected());
    }
    mock
}

/// The parts of the page that change are written, and the page is read back.
fn write(mock: &mut MockTransport, replacement: &PageReplacement) {
    for request in replacement.requests() {
        mock.expect(request, &[ACK]);
    }
    read(mock, replacement.page(), replacement.replacement());
}

/// The request that writes the first part of the page that changes.
fn first_request(replacement: &PageReplacement) -> Result<Vec<u8>, TestError> {
    replacement
        .requests()
        .into_iter()
        .next()
        .ok_or_else(|| "the page does not change".into())
}

/// The script of a change up to its end.
fn written_script(pages: &Pages, gateway: &[u8]) -> MockTransport {
    let mut mock = compared_script(pages, gateway);
    for replacement in pages
        .replacements
        .iter()
        .filter(|replacement| !replacement.is_noop())
    {
        write(&mut mock, replacement);
    }
    mock
}

fn complete_script(pages: &Pages, gateway: &[u8]) -> MockTransport {
    let mut mock = written_script(pages, gateway);
    mock.expect(b"E", &[ACK]);
    mock
}

struct Harness {
    _directory: tempfile::TempDir,
    pages: Pages,
    afterwards: Afterwards,
    backend: TestBackend,
    captures: Option<Captures>,
    journal: Recorder<File>,
    cancelled: Arc<AtomicBool>,
    capture_failed: Arc<AtomicBool>,
}

impl Harness {
    /// The main-unit endpoint with one fresh connection answering the identity
    /// tuple and Gateway Off.
    fn new(noop: bool) -> Result<Self, TestError> {
        Self::build(
            noop,
            endpoint(),
            vec![fresh_script(b"FV 1.02\r", b"GW 0\r")],
        )
    }

    /// `endpoint` with the complete apply script first, then `fresh` in order.
    fn build(
        noop: bool,
        endpoint: SerialCandidate,
        fresh: Vec<MockTransport>,
    ) -> Result<Self, TestError> {
        Self::with_pages(pages(noop)?, endpoint, fresh)
    }

    fn with_pages(
        pages: Pages,
        endpoint: SerialCandidate,
        fresh: Vec<MockTransport>,
    ) -> Result<Self, TestError> {
        let directory = tempfile::tempdir()?;
        let capture_failed = Arc::new(AtomicBool::new(false));
        let reserve = |name| Recorder::create(directory.path(), name, Arc::clone(&capture_failed));
        let captures = Captures {
            original: reserve("transcript.jsonl")?,
            post_exit: reserve("post-exit-transcript.jsonl")?,
        };
        let journal = reserve("settings-journal.jsonl")?;
        let proof = Arc::new(Proof {
            directory: directory.path().to_owned(),
            pages: pages.clone(),
            endpoint: endpoint.clone(),
        });
        let log = Arc::new(Mutex::new(Vec::new()));
        let connections = std::iter::once(complete_script(&pages, b"GW 0\r"))
            .chain(fresh)
            .enumerate()
            .map(|(id, mock)| Connection {
                id,
                mock,
                proof: Arc::clone(&proof),
                log: Arc::clone(&log),
                is_bluetooth: false,
                fail_close: false,
                error_after: None,
                cancellation: None,
            })
            .collect();
        Ok(Self {
            _directory: directory,
            pages,
            afterwards: Afterwards::SameMode,
            backend: TestBackend {
                connections,
                proof,
                log,
                opens: 0,
                elapsed: Duration::ZERO,
                endpoint,
            },
            captures: Some(captures),
            journal,
            cancelled: Arc::new(AtomicBool::new(false)),
            capture_failed,
        })
    }

    async fn run(&mut self) -> Result<WorkflowResult, TestError> {
        let endpoint = self.backend.endpoint.clone();
        Ok(run_workflow(
            &mut UsbLink::new(&mut self.backend, &endpoint, DEFAULT_BAUD),
            &self.pages.plan(self.afterwards),
            self.captures
                .take()
                .ok_or("workflow captures already consumed")?,
            &mut self.journal,
            &self.cancelled,
        )
        .await)
    }

    /// The same over native Bluetooth, with the services that were opened.
    async fn run_native(&mut self) -> Result<(WorkflowResult, Vec<BluetoothService>), TestError> {
        let mut backend = NativeBackend {
            connections: std::mem::take(&mut self.backend.connections),
            log: Arc::clone(&self.backend.log),
            opens: 0,
            services: Vec::new(),
        };
        let endpoint = native::Endpoint {
            address: "01:23:45:67:89:AB".parse()?,
            helper: None,
        };
        let result = run_workflow(
            &mut NativeLink::new(&mut backend, &endpoint),
            &self.pages.plan(self.afterwards),
            self.captures
                .take()
                .ok_or("workflow captures already consumed")?,
            &mut self.journal,
            &self.cancelled,
        )
        .await;
        Ok((result, backend.services))
    }

    fn connection(&mut self, id: usize) -> Result<&mut Connection, TestError> {
        self.backend
            .connections
            .iter_mut()
            .find(|connection| connection.id == id)
            .ok_or_else(|| "requested fixture handle missing".into())
    }

    fn events(&self) -> Result<Vec<Event>, TestError> {
        Ok(self
            .backend
            .log
            .lock()
            .map_err(|_| "test log poisoned")?
            .clone())
    }
}

fn writes(events: &[Event], id: usize) -> Vec<&[u8]> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Write(actual, bytes) if *actual == id => Some(bytes.as_slice()),
            _ => None,
        })
        .collect()
}

fn assert_released(events: &[Event], count: usize) {
    for id in 0..count {
        assert_eq!(
            events
                .iter()
                .filter(|event| **event == Event::Close(id))
                .count(),
            1,
            "each opened handle must close exactly once"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| **event == Event::Dropped(id))
                .count(),
            1,
            "each opened handle must be dropped exactly once"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn mixed_update_uses_two_handles_and_complete_page_intents() -> TestResult {
    let mut harness = Harness::new(false)?;
    let result = harness.run().await?;
    assert!(
        result.succeeded(),
        "the complete two-handle workflow must succeed: {result:?}"
    );
    assert_eq!(
        result.compared_pages.len(),
        harness.pages.replacements.len(),
        "every complete guard and target must be compared"
    );
    assert_eq!(
        result.verified_pages.len(),
        3,
        "only the three changed pages may be written"
    );
    assert_eq!(
        result.possible_pages, result.verified_pages,
        "acknowledged verified writes remain in the conservative dispatch journal"
    );
    assert_eq!(
        harness.backend.opens, 2,
        "ordinary updates must not add an MCP re-entry verification handle"
    );
    let events = harness.events()?;
    assert_released(&events, 2);
    assert_eq!(
        writes(&events, 1),
        [b"ID\r".as_slice(), b"FV\r", b"TY\r", b"GW\r"],
        "fresh verification must only read CAT state"
    );
    let journal = records(&harness.backend.proof.journal())?;
    assert_eq!(
        kind(journal.last().ok_or("final journal missing")?),
        Some("finished"),
        "final lifecycle evidence must be retained"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn no_op_compares_every_guard_but_writes_no_pages() -> TestResult {
    let mut harness = Harness::new(true)?;
    let result = harness.run().await?;
    assert!(
        result.succeeded(),
        "a fresh all-no-op comparison still requires clean exit and CAT: {result:?}"
    );
    assert!(
        result.possible_pages.is_empty() && result.verified_pages.is_empty(),
        "equal pages must not produce a write disposition"
    );
    let events = harness.events()?;
    assert!(
        !writes(&events, 0)
            .iter()
            .any(|bytes| matches!(bytes.first(), Some(b'W' | b'Z'))),
        "equal pages must never be dispatched"
    );
    assert!(
        !records(&harness.backend.proof.journal())?
            .iter()
            .any(|record| kind(record) == Some("before_write")),
        "no-op comparisons must not record write intent"
    );
    assert_released(&events, 2);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn stale_later_before_image_prevents_every_write_and_fresh_open() -> TestResult {
    let mut harness = Harness::new(false)?;
    let mut script = entry_script(b"GW 0\r");
    for (index, replacement) in harness.pages.replacements.iter().enumerate() {
        let mut actual = replacement.expected().to_vec();
        if index + 1 == harness.pages.replacements.len() {
            *actual.last_mut().ok_or("page empty")? ^= 1;
        }
        read(&mut script, replacement.page(), &actual);
    }
    script.expect(b"E", &[ACK]);
    harness.connection(0)?.mock = script;
    let result = harness.run().await?;
    assert!(
        !result.succeeded() && result.operation_error.is_some(),
        "stale complete images must fail the update"
    );
    assert!(
        result.possible_pages.is_empty(),
        "all before-images must match before the first write"
    );
    assert!(
        matches!(result.exit, ExitDisposition::Acknowledged),
        "a complete comparison mismatch remains safe to exit"
    );
    assert_eq!(
        result.closing(PlanKind::Settings, Path::new("run")),
        "settings update stopped; the radio no longer matches the backup and nothing was written. \
         Take a new backup and repeat the command. Captures are in run"
    );
    assert_eq!(
        harness.backend.opens, 1,
        "a refused update must not open another handle"
    );
    assert_released(&harness.events()?, 1);
    Ok(())
}

/// At the main unit's port, too: the radio does not start again after a write
/// there when its panel has crashed. Turning WLAN off changes a page that one
/// of the plans compares with the backup.
#[tokio::test(start_paused = true)]
async fn nothing_is_written_with_wlan_on() -> TestResult {
    let same_backup = "and repeat the command";
    let new_backup = "make a new backup, and repeat the command with that";
    for (port, compares_wlan, next) in [
        (Some(endpoint()), false, same_backup),
        (Some(panel_endpoint()), true, new_backup),
        (None, false, same_backup),
    ] {
        let is_bluetooth = port.is_none();
        let mut pages = pages(false)?;
        if compares_wlan {
            let page = Page::new(Address::new(0x05_1400)?, 128)?;
            let replacement = PageReplacement::new(page, &[0; 128], &[1; 128])?;
            pages.replacements.push(replacement);
        }
        let mut harness = Harness::with_pages(pages, port.unwrap_or_else(endpoint), Vec::new())?;
        let mut script = receiving_script(b"GW 0\r");
        script.expect(b"0M PROGRAM\r", b"0M\r");
        looks_for_wlan(&mut script, true);
        script.expect(b"E", &[ACK]);
        harness.connection(0)?.mock = script;
        let result = if is_bluetooth {
            harness.run_native().await?.0
        } else {
            harness.run().await?
        };
        assert!(!result.succeeded(), "{result:?}");
        assert!(matches!(result.exit, ExitDisposition::Acknowledged));
        assert!(result.possible_pages.is_empty(), "{result:?}");
        assert_eq!(
            result.closing(PlanKind::Settings, Path::new("run")),
            format!(
                "settings update stopped; WLAN is on and nothing was written. Turn it off with \
                 mcp wlan off, {next}. Captures are in run"
            )
        );
        assert_eq!(
            result.operation_error.map(|error| error.to_string()),
            Some(
                "WLAN (Menu 710) is on in PM1, and the operation panel can crash before this is \
                 done; turn it off first, with mcp wlan off over USB or at the radio"
                    .to_owned()
            )
        );
        assert_released(&harness.events()?, 1);
    }
    Ok(())
}

/// The first request for a page became a fill on its way, so nothing was
/// written and the page is not as it was. It is the first one that is compared,
/// or the first one that says whether the change has to wait.
#[tokio::test(start_paused = true)]
async fn a_page_that_was_damaged_is_put_back_from_the_backup() -> TestResult {
    for (pages, address, length) in [
        (pages(false)?, 8, 40),
        (clock::turned_off()?, 0x4_F000, 256),
    ] {
        let page = Page::new(Address::new(address)?, length)?;
        let mut script = entry_script(b"GW 0\r");
        script.pend_when_empty();
        script.expect_hang(&Header::read_request(page));
        script.expect(&[ACK], &[ACK]);
        script.expect(&[ACK], &[NAK]);
        read(&mut script, page, &vec![ACK; page.len()]);
        script.expect(b"E", &[ACK]);
        let mut harness = Harness::with_pages(pages, endpoint(), vec![])?;
        harness.connection(0)?.mock = script;
        let result = harness.run().await?;
        assert!(
            matches!(result.exit, ExitDisposition::Acknowledged)
                && result.possible_pages.is_empty(),
            "{result:?}"
        );
        assert_eq!(
            result.closing(PlanKind::Settings, Path::new("run")),
            "settings update incomplete. The radio may have changed its memory in the wrong place. \
             Make a new backup, and put the old one back with mcp restore apply. Inspect run"
        );
        assert_released(&harness.events()?, 1);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_unconfirmed_exit_without_a_write_warns_against_a_retry() -> TestResult {
    for entered in [false, true] {
        let mut harness = Harness::new(false)?;
        let script = if entered {
            let mut script = entry_script(b"GW 0\r");
            for (index, replacement) in harness.pages.replacements.iter().enumerate() {
                let mut actual = replacement.expected().to_vec();
                if index + 1 == harness.pages.replacements.len() {
                    *actual.last_mut().ok_or("page empty")? ^= 1;
                }
                read(&mut script, replacement.page(), &actual);
            }
            // The radio goes on waiting for a request, however often the end is sent.
            for _ in 0..3 {
                script.expect_hang(b"E");
                script.expect(&[ACK], &[NAK]);
            }
            script
        } else {
            // The radio does not answer, not even in the end.
            let mut script = receiving_script(b"GW 0\r");
            script.expect_hang(b"0M PROGRAM\r");
            script.expect_hang(b"E");
            script.expect_any_write();
            script.pend_when_empty();
            script
        };
        harness.connection(0)?.mock = script;
        let result = harness.run().await?;
        assert!(
            if entered {
                matches!(result.exit, ExitDisposition::NotAcknowledged)
            } else {
                matches!(result.exit, ExitDisposition::RecoveryRequired)
            },
            "{:?}",
            result.exit
        );
        assert_eq!(result.outdated_backup, entered);
        assert_eq!(
            result.closing(PlanKind::Settings, Path::new("run")),
            "settings update incomplete; nothing was written, but the radio may still be in \
             programming mode: turn it off and on before the next command. Inspect run"
        );
        assert_released(&harness.events()?, 1);
    }
    Ok(())
}

/// The backup is from a radio with firmware 1.02 of type `K,2,1`.
#[tokio::test]
async fn another_identity_refuses_programming_entry() -> TestResult {
    for (firmware, radio_type) in [(b"FV 1.03\r", b"TY K,2,1\r"), (b"FV 1.02\r", b"TY K,3,1\r")] {
        let mut harness = Harness::new(false)?;
        let mut script = MockTransport::new();
        script.expect(b"ID\r", b"ID TM-D750\r");
        script.expect(b"FV\r", firmware);
        script.expect(b"TY\r", radio_type);
        harness.connection(0)?.mock = script;
        let result = harness.run().await?;
        assert!(
            matches!(result.exit, ExitDisposition::NotEntered),
            "failed CAT guards must never enter or exit MCP"
        );
        assert_eq!(
            result.closing(PlanKind::Settings, Path::new("run")),
            "settings update incomplete; nothing was written. Inspect run"
        );
        assert_eq!(
            result.operation_error.map(|error| error.to_string()),
            Some("current radio identity does not match the source backup".to_owned())
        );
        assert_eq!(
            harness.backend.opens, 1,
            "failed original guards must not open a verifier"
        );
        let events = harness.events()?;
        assert_eq!(
            writes(&events, 0),
            [b"ID\r", b"FV\r", b"TY\r"],
            "the radio is asked for nothing else"
        );
        assert_released(&events, 1);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_missing_first_ack_names_the_page_and_stops_the_connection() -> TestResult {
    let mut harness = Harness::new(false)?;
    let first = harness
        .pages
        .replacements
        .iter()
        .find(|page| !page.is_noop())
        .ok_or("first changed page missing")?;
    let address = first.page().address().as_u32();
    let trigger = first_request(first)?;
    let mut script = compared_script(&harness.pages, b"GW 0\r");
    script.expect_hang(trigger.clone());
    // The radio is asked for a sign of life for ten seconds, and then for the exit.
    script.expect_hang(b"E");
    script.expect_any_write();
    script.pend_when_empty();
    harness.connection(0)?.mock = script;
    let result = harness.run().await?;
    assert!(
        matches!(result.exit, ExitDisposition::RecoveryRequired),
        "nobody knows whether the radio has got the exit"
    );
    assert_eq!(result.possible_pages.len(), 1, "one uncertain page");
    assert!(result.verified_pages.is_empty(), "no readback");
    assert_eq!(
        result.closing(PlanKind::Settings, Path::new("run")),
        format!(
            "settings update incomplete. Page {address:#07X} possibly written. The radio may still be in \
            programming mode: turn it off and on. Then the same command with the same backup \
            finishes the change. Inspect run"
        ),
        "show both the address and the recovery instruction"
    );
    let events = harness.events()?;
    let sent = writes(&events, 0);
    assert_eq!(
        sent.iter().rfind(|bytes| bytes.first() == Some(&b'W')),
        Some(&trigger.as_slice()),
        "the write is not sent again"
    );
    assert_eq!(sent.last(), Some(&b"E".as_slice()), "nothing follows it");
    assert_eq!(harness.backend.opens, 1, "no automatic reopen");
    assert_released(&events, 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn uncertain_write_retains_previous_verification_and_does_not_exit_or_retry() -> TestResult {
    let mut harness = Harness::new(false)?;
    let changed = harness
        .pages
        .replacements
        .iter()
        .filter(|page| !page.is_noop())
        .collect::<Vec<_>>();
    let first = changed.first().ok_or("first changed page missing")?;
    let second = changed.get(1).ok_or("second changed page missing")?;
    let trigger = first_request(second)?;
    let mut script = compared_script(&harness.pages, b"GW 0\r");
    write(&mut script, first);
    script.expect(&trigger, b"");
    harness.connection(0)?.mock = script;
    harness.connection(0)?.error_after = Some(trigger);
    let result = harness.run().await?;
    assert!(
        !result.succeeded(),
        "an uncertain second write must fail the workflow"
    );
    assert_eq!(
        result.possible_pages.len(),
        2,
        "both the earlier verified and uncertain writes must remain recorded"
    );
    assert_eq!(
        result.verified_pages.len(),
        1,
        "the completed earlier readback must remain independently visible"
    );
    assert!(
        matches!(result.exit, ExitDisposition::RecoveryRequired),
        "incomplete ACK exchange must prohibit speculative exit"
    );
    assert_eq!(
        result.closing(PlanKind::Settings, Path::new("run")),
        "settings update incomplete. 2 pages possibly written. The radio may still be in \
         programming mode: turn it off and on. Then the same command with the same backup \
         finishes the change. Inspect run"
    );
    assert_eq!(
        harness.backend.opens, 1,
        "uncertain protocol state must not trigger reconnection"
    );
    assert_released(&harness.events()?, 1);
    Ok(())
}

/// When the connection fails, the radio confirms the end at the panel, so
/// nobody has to turn it off.
#[tokio::test(start_paused = true)]
async fn an_update_holds_the_port_of_the_panel() -> TestResult {
    let cut_off = "settings update incomplete. Page 0x4F000 possibly written. The same command \
                   with the same backup finishes the change. Inspect run";
    let not_begun = "settings update incomplete; nothing was written. Inspect run";

    let pages = Harness::new(false)?.pages;
    let first = pages.replacements.iter().find(|page| !page.is_noop());
    let mut in_the_first_write = compared_script(&pages, b"GW 0\r");
    in_the_first_write.expect_eof(first_request(first.ok_or("no changed page")?)?);
    let mut after_the_end = written_script(&pages, b"GW 0\r");
    after_the_end.expect_eof(b"E");
    // The end cannot be written, because the script is over.
    let before_the_end = written_script(&pages, b"GW 0\r");
    for (script, is_free, log, closing) in [
        (
            complete_script(&pages, b"GW 0\r"),
            true,
            &COMPLETE[..],
            None,
        ),
        (after_the_end, true, &COMPLETED_AT_THE_PANEL, None),
        (before_the_end, true, &COMPLETED_AT_THE_PANEL, None),
        (in_the_first_write, true, &ENDED_AT_THE_PANEL, Some(cut_off)),
        (MockTransport::new(), false, &[], Some(not_begun)),
    ] {
        let mut harness = Harness::new(false)?;
        harness.connection(0)?.mock = script;
        let endpoint = harness.backend.endpoint.clone();
        let mut computer = WithPanel::new(&mut harness.backend, is_free);
        let result = run_workflow(
            &mut UsbLink::new(&mut computer, &endpoint, DEFAULT_BAUD),
            &harness.pages.plan(harness.afterwards),
            harness.captures.take().ok_or("no captures")?,
            &mut harness.journal,
            &harness.cancelled,
        )
        .await;
        assert_eq!(computer.log(), log);
        assert_eq!(result.succeeded(), closing.is_none(), "{result:?}");
        if let Some(closing) = closing {
            assert_eq!(
                result.closing(PlanKind::Settings, Path::new("run")),
                closing
            );
        }
    }
    Ok(())
}

/// The radio waits for the end for a second, and a disk can take longer. Here
/// the only thread that syncs files is busy until the panel has got the end.
#[test]
fn a_slow_disk_does_not_delay_the_end_at_the_panel() -> TestResult {
    let one_thread = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .max_blocking_threads(1)
        .build()?;
    one_thread.block_on(async {
        let mut harness = Harness::new(false)?;
        // The script is over before the first write. So the connection fails while
        // the transcript is synced for that and the session is kept alive.
        let script = compared_script(&harness.pages, b"GW 0\r");
        harness.connection(0)?.mock = script;
        let endpoint = harness.backend.endpoint.clone();
        let mut computer = WithPanel::new(&mut harness.backend, true);
        let log = computer.shared_log();
        let disk = tokio::task::spawn_blocking(move || {
            let begun = Instant::now();
            loop {
                let has_ended = log
                    .lock()
                    .is_ok_and(|log| log.iter().any(|event| event == END_AT_THE_PANEL));
                if has_ended || begun.elapsed() > Duration::from_secs(10) {
                    return has_ended;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let result = run_workflow(
            &mut UsbLink::new(&mut computer, &endpoint, DEFAULT_BAUD),
            &harness.pages.plan(harness.afterwards),
            harness.captures.take().ok_or("no captures")?,
            &mut harness.journal,
            &harness.cancelled,
        )
        .await;
        assert!(disk.await?, "the end waited for the disk: {result:?}");
        assert_eq!(computer.log(), ENDED_AT_THE_PANEL);
        assert_eq!(
            result.closing(PlanKind::Settings, Path::new("run")),
            "settings update incomplete; nothing was written. Inspect run"
        );
        Ok(())
    })
}

/// An earlier run has written the first of the three pages, or all of them.
#[tokio::test(start_paused = true)]
async fn the_same_command_finishes_an_interrupted_change() -> TestResult {
    for written in [1, 3] {
        let mut harness = Harness::new(false)?;
        let mut script = entry_script(b"GW 0\r");
        let mut missing = Vec::new();
        let mut changed = 0;
        for replacement in &harness.pages.replacements {
            changed += usize::from(!replacement.is_noop());
            if replacement.is_noop() || changed > written {
                read(&mut script, replacement.page(), replacement.expected());
                missing.extend((!replacement.is_noop()).then_some(replacement));
            } else {
                read(&mut script, replacement.page(), replacement.replacement());
            }
        }
        for replacement in missing {
            write(&mut script, replacement);
        }
        script.expect(b"E", &[ACK]);
        harness.connection(0)?.mock = script;
        let result = harness.run().await?;
        assert!(result.succeeded(), "{result:?}");
        assert_eq!(result.already_written_pages.len(), written);
        assert_eq!(result.verified_pages.len(), 3 - written);
        assert_eq!(
            result.compared_pages.len(),
            harness.pages.replacements.len()
        );
        assert_released(&harness.events()?, 2);
    }
    Ok(())
}

/// The radio answers `ID`, but does not take the request for programming mode.
#[tokio::test(start_paused = true)]
async fn an_entry_that_is_ignored_leaves_the_radio_in_normal_operation() -> TestResult {
    let mut harness = Harness::new(false)?;
    let mut script = receiving_script(b"GW 0\r");
    script.expect_hang(b"0M PROGRAM\r");
    script.expect(b"ID\r", b"ID TM-D750\r");
    script.pend_when_empty();
    harness.connection(0)?.mock = script;
    let result = harness.run().await?;
    assert!(!result.succeeded(), "{result:?}");
    assert!(
        matches!(result.exit, ExitDisposition::NotEntered),
        "{result:?}"
    );
    assert_eq!(
        result.closing(PlanKind::Settings, Path::new("run")),
        "settings update incomplete; nothing was written. Inspect run"
    );
    assert_released(&harness.events()?, 1);
    Ok(())
}

#[tokio::test]
async fn cancellation_before_open_performs_no_radio_operations() -> TestResult {
    let mut harness = Harness::new(false)?;
    harness.cancelled.store(true, Ordering::Relaxed);
    let result = harness.run().await?;
    assert!(
        !result.succeeded() && result.possible_pages.is_empty(),
        "pre-intent cancellation must not apply anything"
    );
    assert!(
        harness.events()?.is_empty(),
        "pre-open cancellation must not enumerate or obtain a handle"
    );
    Ok(())
}

/// The run waits for the end of a transmission. Ctrl-C ends it then, and also
/// just before the radio is asked to enter programming mode.
#[tokio::test(start_paused = true)]
async fn cancellation_before_programming_mode_leaves_the_radio_in_operation() -> TestResult {
    let mut transmitting = fresh_script(b"FV 1.02\r", b"GW 0\r");
    refuse(&mut transmitting, b"SQ 0\r", b"SQ 0,7\r");
    refuse(&mut transmitting, b"VD\r", b"VD 1\r");
    refuse(&mut transmitting, b"GP\r", b"GP 1,0\r");
    for (script, trigger) in [
        (transmitting, b"GP 1,0\r"),
        (receiving_script(b"GW 0\r"), b"SQ 0,7\r"),
    ] {
        let mut harness = Harness::new(false)?;
        let cancellation = (trigger.to_vec(), Arc::clone(&harness.cancelled));
        let connection = harness.connection(0)?;
        connection.mock = script;
        connection.cancellation = Some(cancellation);
        let result = harness.run().await?;
        assert!(
            matches!(result.exit, ExitDisposition::NotEntered),
            "{result:?}"
        );
        assert_eq!(
            result.closing(PlanKind::Settings, Path::new("run")),
            "settings update incomplete; nothing was written. Inspect run"
        );
        assert_eq!(
            result.operation_error.map(|error| error.to_string()),
            Some("settings update cancelled before write intent".to_owned())
        );
        assert_released(&harness.events()?, 1);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn cancellation_after_the_comparison_exits_without_a_write() -> TestResult {
    let mut harness = Harness::new(false)?;
    let mut script = compared_script(&harness.pages, b"GW 0\r");
    script.expect(b"E", &[ACK]);
    let last = harness.pages.replacements.last().ok_or("page missing")?;
    let cancellation = (
        Header::read_request(last.page()).to_vec(),
        Arc::clone(&harness.cancelled),
    );
    let connection = harness.connection(0)?;
    connection.mock = script;
    connection.cancellation = Some(cancellation);
    let result = harness.run().await?;
    assert!(
        matches!(result.exit, ExitDisposition::Acknowledged) && result.possible_pages.is_empty(),
        "{result:?}"
    );
    assert_eq!(
        result.closing(PlanKind::Settings, Path::new("run")),
        "settings update incomplete; nothing was written. Inspect run"
    );
    assert_released(&harness.events()?, 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn cancellation_after_first_intent_finishes_the_approved_batch_and_cat() -> TestResult {
    let mut harness = Harness::new(false)?;
    let first = harness
        .pages
        .replacements
        .iter()
        .find(|page| !page.is_noop())
        .ok_or("changed page missing")?;
    let cancellation = (first_request(first)?, Arc::clone(&harness.cancelled));
    harness.connection(0)?.cancellation = Some(cancellation);
    let result = harness.run().await?;
    assert!(
        harness.cancelled.load(Ordering::Relaxed),
        "the fixture must actually request cancellation after dispatch"
    );
    assert!(
        result.succeeded(),
        "accepted intent owes full batch completion and required verification: {result:?}"
    );
    assert_eq!(
        result.verified_pages.len(),
        3,
        "later approved changes must not be silently abandoned"
    );
    assert_released(&harness.events()?, 2);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn original_close_failure_prevents_fresh_open_without_hiding_readback() -> TestResult {
    let mut harness = Harness::new(false)?;
    harness.connection(0)?.fail_close = true;
    let result = harness.run().await?;
    assert!(
        !result.succeeded() && result.close_error.is_some(),
        "release failure must make the workflow incomplete"
    );
    assert_eq!(
        result.verified_pages.len(),
        3,
        "host cleanup failure must not discard actual readback evidence"
    );
    assert_eq!(
        harness.backend.opens, 1,
        "unreleased original ownership must prohibit fresh opening"
    );
    assert_released(&harness.events()?, 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn fresh_gateway_mismatch_prevents_success_without_rollback() -> TestResult {
    let mut harness = Harness::new(false)?;
    harness.connection(1)?.mock = fresh_script(b"FV 1.02\r", b"GW 2\r");
    let result = harness.run().await?;
    assert!(
        !result.succeeded(),
        "fresh Gateway disagreement must not be reported as success"
    );
    assert!(
        matches!(
            result.post_exit.outcome(),
            VerificationOutcome::Failed {
                stage: VerificationStage::GatewayMismatch,
                ..
            }
        ),
        "fresh failure must retain its actual stage"
    );
    assert_eq!(
        result.verified_pages.len(),
        3,
        "Gateway mismatch does not imply written pages were restored"
    );
    assert_released(&harness.events()?, 2);
    Ok(())
}

#[tokio::test]
async fn failed_journal_blocks_the_first_open_independently_of_user_cancellation() -> TestResult {
    let mut harness = Harness::new(false)?;
    harness.journal = Recorder::named(
        File::open(harness.backend.proof.journal())?,
        Arc::clone(&harness.capture_failed),
        "settings-journal.jsonl",
    );
    let result = harness.run().await?;
    assert!(
        !result.succeeded() && result.journal_error.is_some(),
        "failed preparation evidence must block radio access"
    );
    assert!(
        !harness.cancelled.load(Ordering::Relaxed),
        "the test must not rely on the user cancellation flag to block opening"
    );
    assert!(
        harness.events()?.is_empty(),
        "journal failure must precede every hardware operation"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn panel_endpoint_retries_a_silent_identity_then_requires_gateway_off() -> TestResult {
    let mut silent = MockTransport::new();
    silent.expect_hang(b"ID\r");
    let mut harness = Harness::build(
        false,
        panel_endpoint(),
        vec![silent, fresh_script(b"FV 1.02\r", b"GW 0\r")],
    )?;
    let result = harness.run().await?;
    assert!(
        result.succeeded(),
        "the panel endpoint's bounded readiness check must succeed: {result:?}"
    );
    let PostExit::Readiness(check) = &result.post_exit else {
        return Err("the panel endpoint must use the bounded readiness check".into());
    };
    assert_eq!(
        check.gateway_off_evidence(),
        Some((&harness.pages.identity, DvGatewayMode::Off)),
        "the check read the identity and Gateway Off"
    );
    assert_eq!(
        harness.backend.opens, 3,
        "one apply handle plus two readiness attempts"
    );
    let events = harness.events()?;
    assert_released(&events, 3);
    assert_eq!(
        writes(&events, 1),
        [b"ID\r".as_slice()],
        "the silent attempt sends ID only"
    );
    assert_eq!(
        writes(&events, 2),
        [b"ID\r".as_slice(), b"FV\r", b"TY\r", b"GW\r"],
        "the matching attempt reads the tuple, then Gateway"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn panel_endpoint_gateway_mismatch_is_terminal_after_a_matched_tuple() -> TestResult {
    let mut harness = Harness::build(
        false,
        panel_endpoint(),
        vec![
            fresh_script(b"FV 1.02\r", b"GW 2\r"),
            fresh_script(b"FV 1.02\r", b"GW 0\r"),
        ],
    )?;
    let result = harness.run().await?;
    assert!(
        !result.succeeded(),
        "a Terminal Gateway after the write must not be reported as success"
    );
    assert!(
        matches!(
            result.post_exit.outcome(),
            VerificationOutcome::Failed {
                stage: VerificationStage::GatewayMismatch,
                ..
            }
        ),
        "the readiness check retains the Gateway stage: {:?}",
        result.post_exit.outcome()
    );
    assert_eq!(
        harness.backend.opens, 2,
        "a Gateway mismatch admits no further open"
    );
    assert_eq!(
        result.verified_pages.len(),
        3,
        "Gateway mismatch does not imply written pages were restored"
    );
    assert_released(&harness.events()?, 2);
    Ok(())
}

/// A native Bluetooth backend over the harness's scripted connections: every
/// open is logged with its service, each reports RFCOMM channel 27, and every
/// wait is logged.
struct NativeBackend {
    connections: VecDeque<Connection>,
    log: Log,
    opens: usize,
    services: Vec<BluetoothService>,
}

impl native::Backend for NativeBackend {
    type Connection = Connection;

    fn open(
        &mut self,
        endpoint: &native::Endpoint,
        service: BluetoothService,
        _cancelled: &AtomicBool,
    ) -> impl Future<Output = Result<native::Opened<Connection>, Box<native::OpenFailure>>> {
        std::future::poll_fn(move |_| {
            self.services.push(service);
            let mut connection = self.connections.pop_front().ok_or_else(|| {
                native::OpenFailure::from_error(io::Error::other("no scripted native connection"))
            })?;
            connection.is_bluetooth = true;
            append(&self.log, Event::Open(self.opens)).map_err(native::OpenFailure::from_error)?;
            self.opens += 1;
            std::task::Poll::Ready(Ok(native::Opened {
                connection,
                resolved: native::Resolved {
                    address: endpoint.address.to_string(),
                    rfcomm_channel: 27,
                },
            }))
        })
    }

    async fn wait(&mut self, duration: Duration) {
        let _logged = append(&self.log, Event::Wait(duration));
    }
}

#[tokio::test(start_paused = true)]
async fn native_update_holds_after_the_exit_and_reopens_the_pinned_channel() -> TestResult {
    let mut harness = Harness::new(false)?;
    let (result, services) = harness.run_native().await?;
    assert!(result.succeeded(), "{result:?}");
    let channel = RfcommChannel::new(27)?;
    assert_eq!(
        services,
        [
            BluetoothService::SerialPort,
            BluetoothService::FixedChannel(channel),
        ]
    );
    let events = harness.events()?;
    let exit = events
        .iter()
        .position(|event| *event == Event::Write(0, b"E".to_vec()))
        .ok_or("exit missing")?;
    let hold = events
        .iter()
        .position(|event| *event == Event::Wait(BLUETOOTH_SETTLE))
        .ok_or("hold missing")?;
    let closed = events
        .iter()
        .position(|event| *event == Event::Close(0))
        .ok_or("close missing")?;
    assert!(
        exit < hold && hold < closed,
        "the connection is held after the exit and before the close"
    );
    assert_eq!(
        writes(&events, 1),
        [b"ID\r".as_slice(), b"FV\r", b"TY\r", b"GW\r"]
    );
    let evidence = serde_json::to_value(&result)?;
    assert!(
        evidence
            .pointer("/opening/attempts")
            .is_some_and(Value::is_array),
        "{evidence}"
    );
    assert_eq!(
        evidence.pointer("/post_exit/service"),
        Some(&Value::from("fixed_previously_opened_channel")),
        "{evidence}"
    );
    assert_eq!(
        evidence.pointer("/post_exit/outcome/status"),
        Some(&Value::from("matched")),
        "{evidence}"
    );
    assert_eq!(
        evidence.pointer("/post_exit/required_gateway_mode"),
        Some(&serde_json::json!({"state": "off", "raw": 0})),
        "{evidence}"
    );
    assert_released(&events, 2);
    Ok(())
}
