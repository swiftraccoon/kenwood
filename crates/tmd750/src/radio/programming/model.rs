//! A radio in programming mode that does what firmware 1.02 and 1.03 do in an
//! emulator, behind a connection that loses, cuts and delays messages. The
//! tests go through every pair of these faults.

use std::collections::{BTreeMap, VecDeque};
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
    /// It arrives twice. Nothing on the way is known to do this.
    Doubled,
    /// Bits of its byte `at` are changed.
    Changed { at: usize, bits: u8 },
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
            Some(Fault::Doubled) => message = message.repeat(2),
            Some(Fault::Changed { at, bits }) => {
                if let Some(byte) = message.get_mut(at) {
                    *byte ^= bits;
                }
            }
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
    /// What [`PAGE`] holds.
    memory: Vec<u8>,
    /// What the rest holds, by the address. A byte that is not in here is zero.
    elsewhere: BTreeMap<usize, u8>,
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
            elsewhere: BTreeMap::new(),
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
            b"SQ 0\r" | b"SQ 0,7\r" => b"SQ 0,7\r",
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
            self.request.clear();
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

    /// The byte at `address`.
    fn byte_mut(&mut self, address: usize) -> &mut u8 {
        address
            .checked_sub(PAGE.address().as_usize())
            .and_then(|place| self.memory.get_mut(place))
            .unwrap_or_else(|| self.elsewhere.entry(address).or_default())
    }

    /// Whether anything outside [`PAGE`] has changed.
    fn is_changed_elsewhere(&self) -> bool {
        self.elsewhere.values().any(|byte| *byte != 0)
    }

    fn execute(&mut self, header: Header, data: &[u8], at: Instant) {
        let page = header.page();
        let start = page.address().as_usize();
        let places = start..start + page.len();
        if header.command() == HeaderCommand::Read {
            let bytes = places.map(|address| *self.byte_mut(address));
            let answer = Header::write_request(page).into_iter().chain(bytes);
            let answer = answer.collect();
            self.state = State::Confirmation;
            self.reply(answer, at + ANSWER);
        } else {
            for (address, byte) in places.zip(data.iter().cycle()) {
                *self.byte_mut(address) = *byte;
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

/// Another byte in every place. None of them is a request, so that the radio
/// does nothing when it takes one for that.
fn new() -> Vec<u8> {
    let bytes = old().into_iter();
    bytes.map(|byte| byte.wrapping_add(1) | 0x80).collect()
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
    if journal.verified == [PAGE] {
        assert_eq!(memory, new(), "{result:?}");
    }
    let error = match result {
        Ok(report) => {
            assert_eq!(report.verified_pages, [PAGE]);
            assert_eq!(journal.verified, [PAGE]);
            assert!(!radio.transport.is_changed_elsewhere());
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
        // The memory can have changed in the wrong place, which the journal does not
        // have.
        Some(Error::Mcp(McpError::DamagedRequest { .. })) => {
            assert!(ready, "{error:?}");
            radio.mcp_session()?.exit().await?;
            return Ok(error);
        }
        Some(Error::Timeout { .. } | Error::Mcp(McpError::SessionExpired { .. })) | None => {}
        Some(other) => return Err(format!("unexpected: {other:?}").into()),
    }
    if journal.possibly_written.is_empty() {
        assert_eq!(memory, old(), "{error:?}");
    }
    if ready {
        let started = Instant::now();
        radio.mcp_session()?.exit().await?;
        // A radio that was silent for a second is taken to be starting.
        let was_silent = started.elapsed() >= SESSION_IDLE_LIMIT;
        if radio.transport.state != State::Nothing && !was_silent {
            return Err("the radio is still in programming mode".into());
        }
    } else if radio.transport.state != State::Nothing {
        return Err("the radio was left in programming mode".into());
    }
    Ok(error)
}

/// A queue with one fault, for the message `place`.
fn at(place: usize, fault: Fault) -> Vec<Option<Fault>> {
    let mut faults = vec![None; place];
    faults.push(Some(fault));
    faults
}

/// The faults of `one` queue and of the `other`.
fn both(one: &[Option<Fault>], other: &[Option<Fault>]) -> Vec<Option<Fault>> {
    let fault = |faults: &[Option<Fault>], place| faults.get(place).copied().flatten();
    (0..one.len().max(other.len()))
        .map(|place| fault(one, place).or_else(|| fault(other, place)))
        .collect()
}

/// A radio in programming mode, with a `fault` of the message `place` in one
/// direction.
async fn entered_with(fault: Fault, place: usize, to_radio: bool) -> Result<Radio<Model>, Error> {
    let faults = at(place, fault);
    if to_radio {
        entered(&faults, &[]).await
    } else {
        entered(&[], &faults).await
    }
}

const FAULTS: [Fault; 6] = [
    Fault::Lost,
    Fault::Cut,
    Fault::Garbled,
    Fault::Late(250),
    Fault::Late(600),
    Fault::Doubled,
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

/// One fault stops no change, and the session always ends in order.
#[tokio::test(start_paused = true)]
async fn one_fault_is_never_taken_for_something_else() -> TestResult {
    for fault in FAULTS {
        for place in 0..MESSAGES {
            for to_radio in [true, false] {
                if fault == Fault::Garbled && !to_radio {
                    continue;
                }
                let case = format!("{fault:?} of message {place}, to the radio: {to_radio}");
                let mut radio = entered_with(fault, place, to_radio).await?;
                let error = change(&mut radio)
                    .await
                    .map_err(|error| format!("{case}: {error}"))?;
                assert!(error.is_none(), "{case}: {error:?}");
                let radio = radio.into_transport();
                assert!(radio.ended.is_some(), "{case}");
                // The radio gets a write without its last byte once more.
                let is_write = to_radio && matches!(place, 2 | 3);
                let is_third = is_write && matches!(fault, Fault::Cut | Fault::Doubled);
                assert_eq!(radio.writes, 2 + usize::from(is_third), "{case}");
            }
        }
    }
    Ok(())
}

/// The connection can hold a message back, for example under load. The radio
/// waits for a request for one second, and the session for an answer for ten.
#[tokio::test(start_paused = true)]
async fn a_late_message_ends_no_session() -> TestResult {
    let to_the_radio = [850, 950].map(|late| (true, late));
    let to_the_program = [850, 950, 1_500, 4_000, 9_000].map(|late| (false, late));
    for (to_radio, late) in to_the_radio.into_iter().chain(to_the_program) {
        for place in 0..7 {
            let case = format!("message {place} by {late} ms, to the radio: {to_radio}");
            let mut radio = entered_with(Fault::Late(late), place, to_radio).await?;
            let error = change(&mut radio)
                .await
                .map_err(|error| format!("{case}: {error}"))?;
            assert!(error.is_none(), "{case}: {error:?}");
            let radio = radio.into_transport();
            assert!(radio.ended.is_some(), "{case}");
            assert_eq!(radio.writes, 2, "{case}");
        }
    }
    Ok(())
}

/// The line inside the radio has no check value. Here one bit of each header is
/// changed.
#[tokio::test(start_paused = true)]
async fn a_request_that_changes_the_wrong_place_is_told() -> TestResult {
    for (place, byte, bit) in (0..7).flat_map(|place| {
        let bits = (0..HEADER_LEN).flat_map(|byte| (0..8).map(move |bit| (byte, bit)));
        bits.map(move |(byte, bit)| (place, byte, bit))
    }) {
        for to_radio in [true, false] {
            let case = format!("bit {bit} of byte {byte} of message {place}, {to_radio}");
            let fault = Fault::Changed {
                at: byte,
                bits: 1 << bit,
            };
            let mut radio = entered_with(fault, place, to_radio).await?;
            // This fails when the page is said to be written and another one has changed.
            let error = change(&mut radio)
                .await
                .map_err(|error| format!("{case}: {error}"))?;
            let is_told = matches!(error, Some(Error::Mcp(McpError::DamagedRequest { .. })));
            assert!(error.is_none() || is_told, "{case}: {error:?}");
            assert!(radio.into_transport().ended.is_some(), "{case}");
        }
    }
    Ok(())
}

/// The request that reads the page back arrives as one to fill it, and the
/// bytes that were just written are lost. They are written once more.
#[tokio::test(start_paused = true)]
async fn a_page_that_is_lost_when_it_is_read_back_is_put_right() -> TestResult {
    // The page is read, confirmed and written in two parts before that.
    const READING_BACK: usize = 4;

    let fault = Fault::Changed {
        at: 0,
        bits: READ ^ FILL,
    };
    let mut radio = entered_with(fault, READING_BACK, true).await?;
    let error = change(&mut radio).await?;
    assert!(error.is_none(), "{error:?}");
    let radio = radio.into_transport();
    assert_eq!(radio.memory, new());
    assert!(radio.ended.is_some());
    Ok(())
}

/// With another first byte the request for a page is one to write or to fill
/// it, and its answer is one byte for the whole page. Here each byte of the two
/// headers has each other value.
#[tokio::test(start_paused = true)]
async fn a_page_is_what_the_radio_holds() -> TestResult {
    let held = old();
    for len in [32, 128, PAGE.len()] {
        let page = Page::new(PAGE.address(), len)?;
        for (byte, bits) in
            (0..HEADER_LEN).flat_map(|byte| (1..=u8::MAX).map(move |bits| (byte, bits)))
        {
            for to_radio in [true, false] {
                let fault = Fault::Changed { at: byte, bits };
                let mut radio = entered_with(fault, 0, to_radio).await?;
                let read = radio.mcp_session()?.read_page(page).await;
                let is_kept = radio.transport.memory == held;
                let is_right = match &read {
                    Ok(read) => is_kept && Some(read.as_slice()) == held.get(..len),
                    // The bytes are lost, and the session can be ended.
                    Err(Error::Mcp(McpError::DamagedRequest { .. })) => {
                        !is_kept && radio.mcp_ready()
                    }
                    // The radio waited for the rest of a write, or left programming mode.
                    Err(_) => is_kept,
                };
                let case = format!("{len} bytes, {fault:?}, to the radio: {to_radio}");
                assert!(is_right, "{case}: {read:?}");
            }
        }
    }
    Ok(())
}

/// Without [`Fault::Doubled`]: the second [`ACK`] of a write can be taken for
/// the one of an exit that is lost, and that of a page for a byte that is
/// missing.
#[tokio::test(start_paused = true)]
async fn two_faults_are_never_taken_for_something_else() -> TestResult {
    let mut single = Vec::new();
    for fault in FAULTS.into_iter().filter(|fault| *fault != Fault::Doubled) {
        for place in 0..MESSAGES {
            single.push((at(place, fault), Vec::new()));
            if fault != Fault::Garbled {
                single.push((Vec::new(), at(place, fault)));
            }
        }
    }
    let mut failures = Vec::new();
    for (index, one) in single.iter().enumerate() {
        for other in single.iter().skip(index + 1) {
            let to_radio = both(&one.0, &other.0);
            let to_program = both(&one.1, &other.1);
            let mut radio = entered(&to_radio, &to_program).await?;
            if let Err(error) = change(&mut radio).await {
                failures.push(format!("{to_radio:?}, {to_program:?}: {error}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    Ok(())
}

/// The second part of the page gets lost twice, so that the page has a part of
/// each.
#[tokio::test(start_paused = true)]
async fn an_interrupted_change_can_be_finished_and_taken_back() -> TestResult {
    let change = PageReplacement::new(PAGE, &old(), &new())?;
    for (next, expected) in [(change.clone(), new()), (change.reversed(), old())] {
        // Three messages between them find out that the first one was lost.
        let lost = both(&at(3, Fault::Lost), &at(7, Fault::Lost));
        let mut radio = entered(&lost, &[]).await?;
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
