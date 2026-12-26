//! The echo, with a simulated modem that has a small buffer and sends 50 frames
//! a second.

use std::time::Duration;

use dstar_gateway_core::{Callsign, DstarHeader, HeaderFlags, Suffix, VoiceFrame};
use mmdvm::dstar::{DstarEvent, DstarModem, DstarModemConfig, MAX_ECHO_RECORDING_FRAMES};
use mmdvm::{
    AsyncModem, ConfigurationProfile, DstarConfiguration, Event, SignalLevel, SignalLevels, TxDelay,
};
use mmdvm_core::{Command, MmdvmFrame};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Instant, interval, sleep, timeout};

use checked_newtype as _;
use kenwood_transport as _;
use thiserror as _;
use tracing as _;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: Command = Command::DSTAR_HEADER;
const VOICE: Command = Command::DSTAR_DATA;
const END: Command = Command::DSTAR_EOT;

const TO_THE_ECHO: [u8; 8] = *b"       E";
const TO_ALL: [u8; 8] = *b"CQCQCQ  ";

/// The time that a voice frame takes on the air.
const FRAME_TIME: Duration = Duration::from_millis(20);

/// The buffer of the simulated modem, in slots.
const SLOTS: u8 = 20;

/// A D-STAR frame that the simulated modem got from the program.
#[derive(Debug)]
struct Sent {
    at: Instant,
    command: Command,
    payload: Vec<u8>,
    /// The free slots that it left.
    space: u8,
}

/// How the simulated modem empties its buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pace {
    /// One slot every 20 ms.
    Steady,
    /// The same, but nothing in every other second.
    Hesitant,
    /// Everything at once. It also reports its status only once a second, and not
    /// every 250 ms.
    Eager,
}

/// A modem with a buffer, and a radio that calls it.
struct SimulatedModem {
    stream: DuplexStream,
    /// What the radio transmits, one frame every 20 ms.
    radio: mpsc::UnboundedReceiver<MmdvmFrame>,
    /// Gets each D-STAR frame of the program.
    sent: mpsc::UnboundedSender<Sent>,
    pace: Pace,
    /// How often the program has asked for the status.
    questions: usize,
    /// The slots that are taken.
    used: u8,
    /// Whether it has got a header and no end yet.
    transmits: bool,
}

impl SimulatedModem {
    /// Run until the program closes the stream. Returns how often the voice broke
    /// off within a transmission.
    async fn run(mut self) -> TestResult<usize> {
        let start = Instant::now();
        let mut gaps = 0;
        let mut received = Vec::new();
        let mut chunk = [0_u8; 512];
        let mut tick = interval(FRAME_TIME);
        loop {
            tokio::select! {
                length = self.stream.read(&mut chunk) => {
                    let bytes = chunk.get(..length?).ok_or("more bytes than space")?;
                    if bytes.is_empty() {
                        return Ok(gaps);
                    }
                    received.extend_from_slice(bytes);
                    while let Some((frame, length)) = MmdvmFrame::from_bytes(&received)? {
                        drop(received.drain(..length));
                        self.take(frame).await?;
                    }
                }
                _ = tick.tick() => {
                    if self.used == 0 && self.transmits {
                        gaps += 1;
                    }
                    let odd_second = start.elapsed().as_secs() % 2 == 1;
                    if self.pace == Pace::Steady || !odd_second {
                        self.used = self.used.saturating_sub(1);
                    }
                    if let Ok(frame) = self.radio.try_recv() {
                        self.stream.write_all(&frame.to_bytes()).await?;
                    }
                }
            }
        }
    }

    /// Take a frame of the program, or answer it.
    async fn take(&mut self, frame: MmdvmFrame) -> TestResult {
        let command = frame.command();
        let answer = match command {
            HEADER | VOICE | END => {
                self.used += match (self.pace, command) {
                    (Pace::Eager, _) => 0,
                    (_, HEADER) => 4,
                    _ => 1,
                };
                let space = SLOTS
                    .checked_sub(self.used)
                    .ok_or("the program sent more than the modem had space for")?;
                self.transmits = command != END;
                self.sent.send(Sent {
                    at: Instant::now(),
                    command,
                    payload: frame.into_payload(),
                    space,
                })?;
                return Ok(());
            }
            Command::GET_VERSION => {
                let mut version = vec![2];
                version.resize(20, 0);
                version.extend_from_slice(b"TEST");
                MmdvmFrame::with_payload(command, version)?
            }
            Command::GET_STATUS => {
                self.questions += 1;
                if self.pace == Pace::Eager && !self.questions.is_multiple_of(4) {
                    return Ok(());
                }
                let transmitter = u8::from(self.used > 0);
                let space = if self.pace == Pace::Eager {
                    127
                } else {
                    SLOTS - self.used
                };
                let mut status = vec![1, transmitter, 0, space];
                status.resize(12, 0);
                MmdvmFrame::with_payload(command, status)?
            }
            other => MmdvmFrame::with_payload(Command::ACK, vec![other.into()])?,
        };
        self.stream.write_all(&answer.to_bytes()).await?;
        Ok(())
    }
}

/// A program with its [`SimulatedModem`].
struct Station {
    modem: DstarModem<DuplexStream>,
    radio: mpsc::UnboundedSender<MmdvmFrame>,
    sent: mpsc::UnboundedReceiver<Sent>,
    simulation: JoinHandle<TestResult<usize>>,
}

impl Station {
    async fn start(config: DstarModemConfig, pace: Pace) -> TestResult<Self> {
        let (stream, far_end) = tokio::io::duplex(4096);
        let (radio, frames_of_the_radio) = mpsc::unbounded_channel();
        let (frames_of_the_program, sent) = mpsc::unbounded_channel();
        let simulation = tokio::spawn(
            SimulatedModem {
                stream: far_end,
                radio: frames_of_the_radio,
                sent: frames_of_the_program,
                pace,
                questions: 0,
                used: 0,
                transmits: false,
            }
            .run(),
        );
        let setup = DstarConfiguration::new(
            ConfigurationProfile::MmdvmV2,
            TxDelay::try_from(10)?,
            SignalLevels {
                receive: SignalLevel::new(128),
                transmit: SignalLevel::new(128),
            },
        )?;
        let modem = DstarModem::initialize(AsyncModem::spawn(stream), config, setup)
            .await
            .map_err(|(_modem, error)| error)?;
        Ok(Self {
            modem,
            radio,
            sent,
            simulation,
        })
    }

    /// Let the radio make a call of this many voice frames.
    fn radio_calls(&self, ur_call: [u8; 8], frames: u16) -> TestResult {
        for (command, payload) in transmission(&call(ur_call), 0, frames) {
            self.radio
                .send(MmdvmFrame::with_payload(command, payload)?)?;
        }
        Ok(())
    }

    /// Read events for this time.
    async fn listen(&mut self, time: Duration) -> TestResult<Vec<(Instant, DstarEvent)>> {
        let end = Instant::now() + time;
        let mut events = Vec::new();
        while Instant::now() < end {
            if let Some(event) = self.modem.next_event().await? {
                events.push((Instant::now(), event));
            }
        }
        Ok(events)
    }

    /// Return what the program has sent since the last call.
    fn sent(&mut self) -> Vec<Sent> {
        std::iter::from_fn(|| self.sent.try_recv().ok()).collect()
    }

    /// End the program, and return what it still sent and how often the voice
    /// broke off.
    async fn finish(mut self) -> TestResult<(Vec<Sent>, usize)> {
        let closed = self.modem.into_modem().shutdown().await?;
        assert_eq!(
            closed.summary().dropped_frames(),
            Some(0),
            "nothing is left behind"
        );
        drop(closed);
        let gaps = self.simulation.await??;
        let rest = std::iter::from_fn(|| self.sent.try_recv().ok()).collect();
        Ok((rest, gaps))
    }
}

fn with_echo() -> TestResult<DstarModemConfig> {
    Ok(DstarModemConfig::new("N0CALL")?.with_echo())
}

/// The header of a call from W1AW.
const fn call(ur_call: [u8; 8]) -> DstarHeader {
    DstarHeader {
        flags: HeaderFlags::NONE,
        rpt2: Callsign::from_wire_bytes(*b"DIRECT  "),
        rpt1: Callsign::from_wire_bytes(*b"N0CALL B"),
        ur_call: Callsign::from_wire_bytes(ur_call),
        my_call: Callsign::from_wire_bytes(*b"W1AW    "),
        my_suffix: Suffix::EMPTY,
    }
}

/// The header with which the call comes back.
const fn echo_header() -> DstarHeader {
    DstarHeader {
        rpt2: Callsign::from_wire_bytes(*b"N0CALL G"),
        ur_call: Callsign::from_wire_bytes(*b"W1AW    "),
        my_call: Callsign::from_wire_bytes(*b"N0CALL  "),
        ..call(TO_THE_ECHO)
    }
}

/// A voice frame that has its number in it.
const fn voice(number: u16) -> VoiceFrame {
    let [high, low] = number.to_be_bytes();
    VoiceFrame {
        ambe: [high, low, 0, 0, 0, 0, 0, 0, 0],
        slow_data: [0x16, 0x29, 0xF5],
    }
}

/// A header, this many voice frames from the number `first` on, and the end.
fn transmission(header: &DstarHeader, first: u16, frames: u16) -> Vec<(Command, Vec<u8>)> {
    std::iter::once((HEADER, header.encode().to_vec()))
        .chain((first..first + frames).map(|number| (VOICE, voice(number).to_bytes().to_vec())))
        .chain([(END, Vec::new())])
        .collect()
}

fn frames(sent: Vec<Sent>) -> Vec<(Command, Vec<u8>)> {
    sent.into_iter()
        .map(|frame| (frame.command, frame.payload))
        .collect()
}

/// Check that the program has sent the beginning of a call and its end, and
/// return the number of its voice frames.
fn cut_short(sent: Vec<Sent>, call: u16) -> TestResult<u16> {
    let count = u16::try_from(sent.iter().filter(|frame| frame.command == VOICE).count())?;
    assert_eq!(
        frames(sent),
        transmission(&echo_header(), 0, count),
        "the beginning of the call and one end"
    );
    assert!(
        (1..call).contains(&count),
        "{count} of {call} voice frames came back"
    );
    Ok(count)
}

#[tokio::test(start_paused = true)]
async fn a_call_of_a_minute_comes_back_whole_and_without_a_gap() -> TestResult {
    let length = u16::try_from(MAX_ECHO_RECORDING_FRAMES)?;
    let mut station = Station::start(with_echo()?, Pace::Steady).await?;
    station.radio_calls(TO_THE_ECHO, length)?;
    // From the end of the call on, the modem reports something every 20 ms.
    for _ in 0..500 {
        let message = MmdvmFrame::with_payload(Command::DEBUG1, b"I send".to_vec())?;
        station.radio.send(message)?;
    }
    let events = station.listen(Duration::from_secs(130)).await?;
    let sent = station.sent();
    let end = sent.last().ok_or("nothing came back")?.at;
    let reports = events.iter().filter(|(at, event)| {
        *at < end && matches!(event, DstarEvent::ModemEvent(Event::Debug { .. }))
    });
    assert_eq!(reports.count(), 500, "events come out during the echo");
    assert!(
        frames(sent) == transmission(&echo_header(), 0, length),
        "every frame comes back once and in its place, with one header and one end"
    );
    let (rest, gaps) = station.finish().await?;
    assert!(rest.is_empty(), "nothing follows the end: {rest:?}");
    assert_eq!(gaps, 0, "the voice does not break off");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_voice_goes_on_without_an_event() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Eager).await?;
    // The voice that waits in the modem task is sent in 640 ms.
    station.modem.set_event_timeout(Duration::from_secs(10));
    station.radio_calls(TO_THE_ECHO, 500)?;
    let _events = station.listen(Duration::from_secs(30)).await?;
    assert_eq!(
        frames(station.sent()),
        transmission(&echo_header(), 0, 500),
        "a single call of next_event hands all of it over"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_echo_waits_while_the_modem_has_no_space() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Hesitant).await?;
    station.radio_calls(TO_THE_ECHO, 500)?;
    let _events = station.listen(Duration::from_secs(40)).await?;
    let sent = station.sent();
    let space = sent.iter().skip(100).map(|frame| frame.space);
    assert_eq!(space.clone().min(), Some(1), "one slot always stays free");
    assert!(
        space.max().is_some_and(|slots| slots > 5),
        "the free space rises again"
    );
    assert_eq!(
        frames(sent),
        transmission(&echo_header(), 0, 500),
        "no frame is lost"
    );
    // This also returns the error of a modem that got too much.
    let (rest, _gaps) = station.finish().await?;
    assert!(rest.is_empty(), "nothing follows the end: {rest:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn calls_that_are_given_up_lose_no_frame_and_repeat_none() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Steady).await?;
    station.radio_calls(TO_THE_ECHO, 500)?;
    let end = Instant::now() + Duration::from_secs(30);
    let mut given_up = 0;
    while Instant::now() < end {
        match timeout(Duration::from_millis(3), station.modem.next_event()).await {
            Ok(event) => drop(event?),
            Err(_elapsed) => given_up += 1,
        }
    }
    assert!(given_up > 5000, "only {given_up} calls were given up");
    assert_eq!(
        frames(station.sent()),
        transmission(&echo_header(), 0, 500),
        "every frame comes back once and in its place"
    );
    let (_rest, gaps) = station.finish().await?;
    assert_eq!(gaps, 0, "the voice does not break off");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn poll_status_sends_the_echo_too() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Steady).await?;
    station.radio_calls(TO_THE_ECHO, 200)?;
    let _events = station.listen(Duration::from_secs(5)).await?;
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        let _status = station.modem.poll_status().await?;
        sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        frames(station.sent()),
        transmission(&echo_header(), 0, 200),
        "without a call of next_event"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_back_unless_the_echo_is_switched_on() -> TestResult {
    let config = DstarModemConfig::new("N0CALL")?;
    let mut station = Station::start(config, Pace::Steady).await?;
    station.radio_calls(TO_THE_ECHO, 50)?;
    let events = station.listen(Duration::from_secs(5)).await?;
    let voice = events
        .iter()
        .filter(|(_, event)| matches!(event, DstarEvent::VoiceData(_)));
    assert_eq!(voice.count(), 50, "the call is received as any other");
    let sent = station.sent();
    assert!(sent.is_empty(), "the program has sent nothing: {sent:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_new_transmission_of_the_radio_ends_the_echo() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Steady).await?;
    station.radio_calls(TO_THE_ECHO, 300)?;
    let _events = station.listen(Duration::from_secs(8)).await?;
    station.radio_calls(TO_ALL, 100)?;
    let begin = Instant::now();
    let _events = station.listen(Duration::from_secs(10)).await?;
    let sent = station.sent();
    // The end needs a free slot, which the modem reports every 250 ms.
    let end = sent.last().ok_or("nothing came back")?.at;
    assert!(
        end - begin < Duration::from_millis(300),
        "the echo went on for {:?}",
        end - begin
    );
    let _count = cut_short(sent, 300)?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_echo_that_comes_too_late_is_not_begun() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Steady).await?;
    station.radio_calls(TO_THE_ECHO, 10)?;
    station.radio_calls(TO_ALL, 200)?;
    // The program reads the first call when the second one has begun.
    sleep(Duration::from_secs(1)).await;
    let _events = station.listen(Duration::from_secs(10)).await?;
    let sent = station.sent();
    assert!(sent.is_empty(), "sent into the second call: {sent:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_header_of_the_program_ends_the_echo() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Steady).await?;
    station.radio_calls(TO_THE_ECHO, 300)?;
    let _events = station.listen(Duration::from_secs(8)).await?;

    // As many frames as fit into the queue of the program: the echo takes no place.
    station.modem.send_header(&call(TO_ALL)).await?;
    for number in 1000..1062 {
        station.modem.send_voice(&voice(number)).await?;
    }
    station.modem.send_eot().await?;

    let _events = station.listen(Duration::from_secs(10)).await?;
    let mut sent = station.sent();
    let end = sent.iter().position(|frame| frame.command == END);
    let own = sent.split_off(end.ok_or("the echo has no end")? + 1);
    let _count = cut_short(sent, 300)?;
    assert_eq!(
        frames(own),
        transmission(&call(TO_ALL), 1000, 62),
        "the transmission of the program follows the end of the echo"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn no_echo_begins_while_the_program_transmits() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Steady).await?;
    station.modem.send_header(&call(TO_ALL)).await?;
    station.radio_calls(TO_THE_ECHO, 20)?;
    let _events = station.listen(Duration::from_secs(2)).await?;
    station.modem.send_voice(&voice(0)).await?;
    station.modem.send_eot().await?;
    let _events = station.listen(Duration::from_secs(2)).await?;
    assert_eq!(
        frames(station.sent()),
        transmission(&call(TO_ALL), 0, 1),
        "only the transmission of the program"
    );

    // A header that names the reflector has no end, and is no transmission.
    station.modem.send_status_header(None).await?;
    station.radio_calls(TO_THE_ECHO, 20)?;
    let _events = station.listen(Duration::from_secs(2)).await?;
    let sent = frames(station.sent());
    assert_eq!(
        sent.get(1..),
        Some(&transmission(&echo_header(), 0, 20)[..]),
        "the next call comes back"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_echo_has_an_end_when_the_program_does_something_else() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Steady).await?;
    station.radio_calls(TO_THE_ECHO, 300)?;
    let _events = station.listen(Duration::from_secs(7)).await?;
    sleep(Duration::from_millis(500)).await;
    let before = station.sent().len();
    let _events = station.listen(Duration::from_secs(1)).await?;
    let sent = station.sent();
    assert!(
        before > 0 && sent.iter().all(|frame| frame.command == VOICE),
        "the voice goes on for half a second: {sent:?}"
    );
    sleep(Duration::from_secs(5)).await;
    let last = station.sent().pop().ok_or("the echo stopped too soon")?;
    assert_eq!(last.command, END, "the end came without the program");
    let _events = station.listen(Duration::from_secs(5)).await?;
    let sent = station.sent();
    assert!(sent.is_empty(), "nothing follows the end: {sent:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_echo_has_an_end_when_the_program_stops() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Steady).await?;
    station.radio_calls(TO_THE_ECHO, 300)?;
    let _events = station.listen(Duration::from_secs(8)).await?;
    let mut sent = station.sent();
    let (rest, _gaps) = station.finish().await?;
    assert_eq!(rest.len(), 1, "only the end is still sent: {rest:?}");
    sent.extend(rest);
    let _count = cut_short(sent, 300)?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_echo_has_an_end_when_the_modem_is_dropped() -> TestResult {
    let mut station = Station::start(with_echo()?, Pace::Steady).await?;
    station.radio_calls(TO_THE_ECHO, 300)?;
    let _events = station.listen(Duration::from_secs(8)).await?;
    let mut sent = station.sent();
    let Station {
        modem,
        sent: mut later,
        simulation,
        ..
    } = station;
    drop(modem);
    let _gaps = simulation.await??;
    let rest: Vec<_> = std::iter::from_fn(|| later.try_recv().ok()).collect();
    assert_eq!(rest.len(), 1, "only the end is still sent: {rest:?}");
    sent.extend(rest);
    let _count = cut_short(sent, 300)?;
    Ok(())
}
