//! A radio in programming mode that does what firmware 1.02 and 1.03 do in an
//! emulator, behind a connection that loses, cuts and delays messages. The
//! tests go through every pair of these faults.

use std::collections::VecDeque;
use std::future::ready;
use std::io;
use std::time::Duration;

use kenwood_transport::{Transport, TransportError};
use tokio::time::{Instant, sleep, sleep_until};

use super::{PageReplacement, SESSION_IDLE_LIMIT};
use crate::error::{Error, McpError, ProtocolError};
use crate::protocol::mcp::{ACK, ENTER, EXIT, FILL, HEADER_LEN, Header, HeaderCommand, NAK};
use crate::protocol::mcp::{READ, WRITE};
use crate::radio::{Progress, Radio};
use crate::types::Page;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The page that the tests change. The rest of the memory is empty.
const PAGE: Page = Page::const_new(512, 256);

/// How long the radio takes to answer.
const ANSWER: Duration = Duration::from_millis(3);

/// How long after the exit its port disappears.
const PORT_GONE: Duration = Duration::from_millis(75);

/// What happens to a message on its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// It does not arrive.
    Lost,
    /// Its last byte does not arrive.
    Cut,
    /// The radio misses a byte of it. It drops the message then, and the next
    /// ones too if this one had only one byte.
    Garbled,
    /// It takes this many milliseconds longer, and holds up those behind it.
    Late(u64),
}

/// The bytes that the panel puts around those of a message.
const FRAME: usize = 24;

/// One direction of the connection.
#[derive(Debug, Default)]
struct Way {
    /// What happens to the next messages.
    faults: VecDeque<Option<Fault>>,
    /// When the last message arrived.
    latest: Option<Instant>,
    /// How many bytes are still taken for the rest of a garbled message.
    dropping: usize,
}

impl Way {
    /// When a message that is sent `at` a time arrives, and what of it.
    fn pass(&mut self, mut message: Vec<u8>, at: Instant) -> Option<(Instant, Vec<u8>)> {
        let mut arrival = at;
        let fault = self.faults.pop_front().flatten();
        if self.dropping > 0 {
            self.dropping = self.dropping.saturating_sub(message.len() + FRAME);
            return None;
        }
        match fault {
            Some(Fault::Lost) => return None,
            Some(Fault::Garbled) => {
                self.dropping = if message.len() == 1 { 252 } else { 0 };
                return None;
            }
            Some(Fault::Cut) => drop(message.pop()),
            Some(Fault::Late(milliseconds)) => arrival += Duration::from_millis(milliseconds),
            None => {}
        }
        let arrival = self.latest.map_or(arrival, |latest| latest.max(arrival));
        self.latest = Some(arrival);
        (!message.is_empty()).then_some((arrival, message))
    }
}

/// What the radio waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Command,
    Request,
    /// The confirmation of a page that it has sent.
    Confirmation,
    /// Nothing: it has left programming mode, or given it up.
    Nothing,
}

#[derive(Debug)]
struct Model {
    memory: Vec<u8>,
    state: State,
    /// The beginning of a request.
    request: Vec<u8>,
    /// When the last request was complete.
    active: Instant,
    /// When its port disappears, because it left programming mode after an exit.
    ended: Option<Instant>,
    /// How long it takes to store the next write.
    storing: Duration,
    /// Whether it takes no request while it stores one.
    deaf: bool,
    /// When the last write is stored.
    stored: Instant,
    to_radio: Way,
    to_program: Way,
    /// The answers that it sends, by the time at which it does.
    answers: VecDeque<(Instant, Vec<u8>)>,
    /// The answers on their way, by the time at which they arrive.
    coming: VecDeque<(Instant, Vec<u8>)>,
    /// How many writes it has got.
    writes: usize,
}

impl Model {
    fn new(memory: &[u8]) -> Self {
        Self {
            memory: memory.to_vec(),
            state: State::Command,
            request: Vec::new(),
            active: Instant::now(),
            ended: None,
            storing: Duration::from_millis(9),
            deaf: false,
            stored: Instant::now(),
            to_radio: Way::default(),
            to_program: Way::default(),
            answers: VecDeque::new(),
            coming: VecDeque::new(),
            writes: 0,
        }
    }

    /// Send an answer `at` a time. The confirmation of a write that takes long
    /// comes after the answers to later requests.
    fn reply(&mut self, bytes: Vec<u8>, at: Instant) {
        let place = self.answers.partition_point(|(other, _)| *other <= at);
        self.answers.insert(place, (at, bytes));
    }

    /// Whether the port is gone.
    fn is_gone(&self) -> bool {
        self.ended.is_some_and(|ended| ended <= Instant::now())
    }

    fn command(&mut self, line: &[u8], at: Instant) {
        let reply = match line {
            b"ID\r" => &b"ID TM-D750\r"[..],
            b"FV\r" => b"FV 1.03\r",
            b"TY\r" => b"TY K,2,1\r",
            ENTER => {
                self.state = State::Request;
                self.active = at;
                b"0M\r"
            }
            _ => b"?\r",
        };
        self.reply(reply.to_vec(), at);
    }

    /// Send a message to the radio.
    fn message(&mut self, message: &[u8]) -> Result<(), TransportError> {
        if self.is_gone() {
            return Err(TransportError::Write(io::ErrorKind::BrokenPipe.into()));
        }
        let Some((mut at, message)) = self.to_radio.pass(message.to_vec(), Instant::now()) else {
            return Ok(());
        };
        if self.state == State::Command {
            self.command(&message, at);
            return Ok(());
        }
        if self.deaf && self.stored > at {
            at = self.stored;
            self.active = at;
        }
        if at - self.active > SESSION_IDLE_LIMIT {
            self.state = State::Nothing;
        }
        for byte in message {
            self.take(byte, at);
        }
        Ok(())
    }

    /// Take a byte in programming mode.
    fn take(&mut self, byte: u8, at: Instant) {
        if self.request.is_empty() {
            match (self.state, byte) {
                (State::Request | State::Confirmation, EXIT) => {
                    self.state = State::Nothing;
                    self.ended = Some(at + PORT_GONE);
                    self.reply(vec![ACK], at + ANSWER);
                }
                (State::Confirmation, ACK) => {
                    self.state = State::Request;
                    self.active = at;
                    self.reply(vec![ACK], at + ANSWER);
                }
                (State::Request, ACK | NAK) => {
                    self.active = at;
                    self.reply(vec![NAK], at + ANSWER);
                }
                (State::Request, READ | WRITE | FILL) => self.request.push(byte),
                _ => {}
            }
            return;
        }
        self.request.push(byte);
        let Some((header, data)) = self.request.split_first_chunk::<HEADER_LEN>() else {
            return;
        };
        let Ok(header) = Header::decode(header) else {
            self.request.clear();
            return;
        };
        let length = match header.command() {
            HeaderCommand::Read => 0,
            HeaderCommand::Write => header.page().len(),
            HeaderCommand::Fill => 1,
        };
        if data.len() == length {
            let data = data.to_vec();
            self.request.clear();
            self.active = at;
            self.execute(header, &data, at);
        }
    }

    fn execute(&mut self, header: Header, data: &[u8], at: Instant) {
        let page = header.page();
        let start = page.address().as_usize();
        let places = (start..start + page.len()).map(|address| {
            let place = address.checked_sub(PAGE.address().as_usize());
            place.unwrap_or(usize::MAX)
        });
        if header.command() == HeaderCommand::Read {
            let bytes = places.map(|place| self.memory.get(place).copied().unwrap_or_default());
            let answer = Header::write_request(page).into_iter().chain(bytes);
            let answer = answer.collect();
            self.state = State::Confirmation;
            self.reply(answer, at + ANSWER);
        } else {
            for (place, byte) in places.zip(data.iter().cycle()) {
                if let Some(old) = self.memory.get_mut(place) {
                    *old = *byte;
                }
            }
            self.writes += 1;
            self.stored = self.stored.max(at) + self.storing;
            self.reply(vec![ACK], self.stored);
        }
    }
}

/// Take the first message out of `queue`, if its time has come.
fn take_due(queue: &mut VecDeque<(Instant, Vec<u8>)>) -> Option<(Instant, Vec<u8>)> {
    let now = Instant::now();
    queue.pop_front_if(|(at, _)| *at <= now)
}

impl Transport for Model {
    fn write(&mut self, message: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
        ready(self.message(message))
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        let (due, mut bytes) = loop {
            while let Some((at, bytes)) = take_due(&mut self.answers) {
                self.coming.extend(self.to_program.pass(bytes, at));
            }
            if let Some(arrived) = take_due(&mut self.coming) {
                break arrived;
            }
            if self.is_gone() {
                return Err(TransportError::Read(io::ErrorKind::BrokenPipe.into()));
            }
            let first = |queue: &VecDeque<(Instant, Vec<u8>)>| queue.front().map(|(at, _)| *at);
            let next = [first(&self.answers), first(&self.coming), self.ended];
            match next.into_iter().flatten().min() {
                Some(next) => sleep_until(next).await,
                None => std::future::pending().await,
            }
        };
        let arrived = bytes.len().min(buffer.len());
        for (place, byte) in buffer.iter_mut().zip(bytes.drain(..arrived)) {
            *place = byte;
        }
        if !bytes.is_empty() {
            self.coming.push_front((due, bytes));
        }
        Ok(arrived)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        ready(Ok(()))
    }
}

fn old() -> Vec<u8> {
    (0..=u8::MAX).collect()
}

/// The first half becomes equal bytes, and the second half different ones.
fn new() -> Vec<u8> {
    let half = PAGE.len() / 2;
    let second = old().into_iter().skip(half).map(|byte| !byte);
    std::iter::repeat_n(7, half).chain(second).collect()
}

/// A radio in programming mode, whose next messages have these faults.
async fn entered(
    to_radio: &[Option<Fault>],
    to_program: &[Option<Fault>],
) -> Result<Radio<Model>, Error> {
    let mut radio = Radio::new(Model::new(&old()));
    let _session = radio.enter_mcp().await?;
    radio.transport.to_radio.faults = to_radio.iter().copied().collect();
    radio.transport.to_program.faults = to_program.iter().copied().collect();
    Ok(radio)
}

/// Change the page and end the session. Return what went wrong while the page
/// was changed.
///
/// Whatever that is, it has to be true: this compares each error, the journal
/// and the state of the session with what the radio has.
async fn change(radio: &mut Radio<Model>) -> Result<Option<Error>, Box<dyn std::error::Error>> {
    let change = PageReplacement::new(PAGE, &old(), &new())?;
    let mut session = radio.mcp_session()?;
    let result = session
        .compare_exchange_pages(&[change], |_| async { Ok(()) }, |_| async {})
        .await;
    let ready = session.is_ready();
    let journal = session.journal().clone();
    let memory = radio.transport.memory.clone();
    if journal.possibly_written.is_empty() {
        assert_eq!(memory, old(), "{result:?}");
    }
    if journal.verified == [PAGE] {
        assert_eq!(memory, new(), "{result:?}");
    }
    let error = match result {
        Ok(report) => {
            assert_eq!(report.verified_pages, [PAGE]);
            assert_eq!(journal.verified, [PAGE]);
            assert!(ready);
            None
        }
        Err(Error::Mcp(McpError::Interrupted { source, .. })) => Some(*source),
        Err(other) => return Err(other.into()),
    };
    match &error {
        Some(Error::Mcp(
            McpError::WriteNotTaken { address, len } | McpError::Refused { address, len },
        )) => {
            let start = usize::try_from(*address)? - PAGE.address().as_usize();
            let half = start..start + len;
            assert_eq!(memory.get(half.clone()), old().get(half), "{error:?}");
            assert!(ready, "{error:?}");
        }
        Some(Error::Mcp(McpError::VerifyMismatch { .. })) => {
            assert!(memory != old() && memory != new(), "{error:?}");
            assert!(ready, "{error:?}");
        }
        // A page that did not come properly twice.
        Some(Error::Protocol(ProtocolError::HeaderEcho { .. })) => assert!(ready, "{error:?}"),
        Some(Error::Timeout { .. } | Error::Mcp(McpError::SessionExpired { .. })) | None => {}
        Some(other) => return Err(format!("unexpected: {other:?}").into()),
    }
    if ready {
        let started = Instant::now();
        radio.mcp_session()?.exit().await?;
        // A radio that was silent for a second is taken to be starting.
        let was_silent = started.elapsed() >= SESSION_IDLE_LIMIT;
        if radio.transport.state != State::Nothing && !was_silent {
            return Err("the radio is still in programming mode".into());
        }
    }
    Ok(error)
}

/// A queue with one fault, for the message `place`.
fn at(place: usize, fault: Fault) -> Vec<Option<Fault>> {
    let mut faults = vec![None; place];
    faults.push(Some(fault));
    faults
}

const FAULTS: [Fault; 5] = [
    Fault::Lost,
    Fault::Cut,
    Fault::Garbled,
    Fault::Late(250),
    Fault::Late(600),
];

/// How many messages in each direction the tests go through. A change without a
/// fault has seven.
const MESSAGES: usize = 14;

#[tokio::test(start_paused = true)]
async fn a_change_without_faults_takes_seven_messages() -> TestResult {
    let mut radio = entered(&[None; 7], &[None; 7]).await?;
    let error = change(&mut radio).await?;
    assert!(error.is_none(), "{error:?}");
    let radio = radio.into_transport();
    assert!(radio.ended.is_some() && radio.writes == 2);
    assert!(radio.to_radio.faults.is_empty() && radio.to_program.faults.is_empty());
    Ok(())
}

/// Only a write that did not arrive stops a change, and the session always ends
/// in order.
#[tokio::test(start_paused = true)]
async fn one_fault_is_never_taken_for_something_else() -> TestResult {
    for fault in FAULTS {
        for place in 0..MESSAGES {
            for to_radio in [true, false] {
                if fault == Fault::Garbled && !to_radio {
                    continue;
                }
                let case = format!("{fault:?} of message {place}, to the radio: {to_radio}");
                let faults = at(place, fault);
                let mut radio = if to_radio {
                    entered(&faults, &[]).await?
                } else {
                    entered(&[], &faults).await?
                };
                let error = change(&mut radio)
                    .await
                    .map_err(|error| format!("{case}: {error}"))?;
                let radio = radio.into_transport();
                assert!(radio.ended.is_some(), "{case}");
                let is_write = to_radio && matches!(place, 2 | 3);
                let expected = if is_write && matches!(fault, Fault::Lost | Fault::Garbled) {
                    let not_taken =
                        matches!(error, Some(Error::Mcp(McpError::WriteNotTaken { .. })));
                    assert!(not_taken, "{case}: {error:?}");
                    // The second write is not sent when the first one is not taken.
                    place - 2
                } else {
                    assert!(error.is_none(), "{case}: {error:?}");
                    // A write without its last byte is sent once more.
                    2 + usize::from(is_write && fault == Fault::Cut)
                };
                assert_eq!(radio.writes, expected, "{case}");
            }
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn two_faults_are_never_taken_for_something_else() -> TestResult {
    let mut single = Vec::new();
    for fault in FAULTS {
        for place in 0..MESSAGES {
            single.push((at(place, fault), Vec::new()));
            if fault != Fault::Garbled {
                single.push((Vec::new(), at(place, fault)));
            }
        }
    }
    let both = |one: &[Option<Fault>], other: &[Option<Fault>]| -> Vec<Option<Fault>> {
        (0..one.len().max(other.len()))
            .map(|place| {
                let fault = |faults: &[Option<Fault>]| faults.get(place).copied().flatten();
                fault(one).or_else(|| fault(other))
            })
            .collect()
    };
    for (index, one) in single.iter().enumerate() {
        for other in single.iter().skip(index + 1) {
            let to_radio = both(&one.0, &other.0);
            let to_program = both(&one.1, &other.1);
            let mut radio = entered(&to_radio, &to_program).await?;
            let _error = change(&mut radio)
                .await
                .map_err(|error| format!("{to_radio:?}, {to_program:?}: {error}"))?;
        }
    }
    Ok(())
}

/// The second part of the page gets lost, so that the page has a part of each.
#[tokio::test(start_paused = true)]
async fn an_interrupted_change_can_be_finished_and_taken_back() -> TestResult {
    let change = PageReplacement::new(PAGE, &old(), &new())?;
    for (next, expected) in [(change.clone(), new()), (change.reversed(), old())] {
        let mut radio = entered(&at(3, Fault::Lost), &[]).await?;
        let mut session = radio.mcp_session()?;
        let interrupted = session
            .compare_exchange_pages(
                std::slice::from_ref(&change),
                |_| async { Ok(()) },
                |_| async {},
            )
            .await;
        assert!(interrupted.is_err(), "{interrupted:?}");
        let pages = std::slice::from_ref(&next);
        let report = session
            .compare_exchange_pages(pages, |_| async { Ok(()) }, |_| async {})
            .await?;
        assert_eq!(report.compared_pages, [PAGE]);
        assert_eq!(report.verified_pages, [PAGE]);

        let again = session
            .compare_exchange_pages(pages, |_| async { Ok(()) }, |_| async {})
            .await?;
        assert_eq!(again.already_written_pages, [PAGE]);
        assert_eq!(again.verified_pages, []);
        let radio = radio.into_transport();
        assert_eq!(radio.memory, expected);
        assert_eq!(radio.writes, 2, "each part was written once");
    }
    Ok(())
}

/// The radio tidies its memory. Its firmware answers other requests meanwhile;
/// this also holds for a radio that does not.
#[tokio::test(start_paused = true)]
async fn a_slow_write_is_waited_for() -> TestResult {
    for storing in [200, 355, 900, 1_400, 5_000] {
        for deaf in [false, true] {
            let mut radio = entered(&[], &[]).await?;
            radio.transport.storing = Duration::from_millis(storing);
            radio.transport.deaf = deaf;
            let error = change(&mut radio)
                .await
                .map_err(|error| format!("{storing} ms, deaf: {deaf}: {error}"))?;
            assert!(error.is_none(), "{storing} ms, deaf: {deaf}: {error:?}");
            let radio = radio.into_transport();
            assert!(radio.ended.is_some(), "{storing} ms, deaf: {deaf}");
            assert_eq!(radio.writes, 2, "{storing} ms, deaf: {deaf}");
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn slow_callbacks_leave_no_long_pause() -> TestResult {
    let mut radio = Radio::new(Model::new(&old()));
    let mut session = radio.enter_mcp().await?;
    let change = PageReplacement::new(PAGE, &old(), &new())?;
    let started = Instant::now();
    let slow = SESSION_IDLE_LIMIT * 4;
    let report = session
        .compare_exchange_pages(
            &[change],
            |_page| async move {
                sleep(slow).await;
                Ok(())
            },
            |_progress| sleep(slow),
        )
        .await?;
    assert_eq!(report.verified_pages, [PAGE]);
    let changed = started.elapsed();
    assert!(changed > slow * 2, "{changed:?}");
    let progress = |pages: Progress| async move {
        assert_eq!(pages, Progress { done: 1, total: 1 });
        sleep(slow).await;
    };
    let read = session.read_regions(&[PAGE.region()], progress).await?;
    assert_eq!(read.bytes(PAGE.region())?, new());
    assert!(started.elapsed() > changed + slow);
    session.exit().await?;
    assert!(radio.into_transport().ended.is_some());
    Ok(())
}
