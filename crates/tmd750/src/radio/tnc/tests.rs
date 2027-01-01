//! Packets, beacons and a person who presses the PTT key at any moment, while
//! the display changes or the TNC goes on.
//!
//! The radio here does the worst that firmware 1.02 and 1.03 did in an
//! emulator.

use tokio::time::{sleep_until, timeout};

use super::*;
use crate::radio::fixture::{Model, Modeled, Wire};
use crate::types::{BandControl, Frequency, TuningMode};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The TNC refuses another mode from this long before its transmitter goes on.
const REFUSES_BEFORE: Duration = Duration::from_millis(116);
/// A change of the display silences the radio from this long before that. It
/// did so up to 101 ms before, and a new frequency or tuning mode 141 ms
/// before. The rest is left out, because nothing rules out that the band
/// becomes free between the last look and the change or right after that.
const SILENCES_BEFORE: Duration = Duration::from_millis(97);
/// How long it is on the air.
const LASTS: Duration = Duration::from_millis(320);
/// When the TNC goes on this soon after a transmission on the other band, its
/// packets go out on a wrong frequency.
const TOO_SOON: Duration = Duration::from_millis(28);
/// The transmitter goes on for a packet that waits this long after the channel
/// has become free, or later.
const SHORTEST_WAIT: Duration = Duration::from_millis(105);
/// The first and the last such moment of firmware 1.02 and of 1.03.
const WAITS: [Duration; 4] = [
    SHORTEST_WAIT,
    Duration::from_millis(500),
    Duration::from_millis(900),
    Duration::from_millis(1300),
];

const OFF: u8 = 0;
const APRS: u8 = 1;
const KISS: u8 = 2;

/// A radio with both bands in FM. The bands are 0 and 1 here, as in the
/// commands.
#[derive(Debug, Clone)]
struct Machine {
    /// What the TNC does, and on which band. It keeps that while the band is
    /// hidden.
    mode: u8,
    data_band: u8,
    control: u8,
    ptt: u8,
    /// The PTT band that it names: the band of the last transmission.
    named: u8,
    /// Whether the control band is shown alone.
    is_single: bool,
    /// The first packet comes this long after the TNC has gone on: a beacon by
    /// timer, or one of a program in KISS mode.
    first_packet: Option<Duration>,
    /// Until when the band of the TNC receives something.
    busy_until: Option<Instant>,
    /// From when on its squelch opens and closes again and again, and for how long
    /// each time.
    flutters: Option<(Instant, Duration)>,
    /// When the transmitter goes on for the next packet.
    goes_out: Option<Instant>,
    /// Whether it was told to transmit.
    transmits: bool,
    /// From when until when someone presses the PTT key.
    pressed: Option<(Instant, Instant)>,
    /// The band and the end of the last transmission.
    ended: Option<(u8, Instant)>,
    latency: Duration,
    /// A change came just as a packet began.
    is_silent: bool,
    /// The line that came last.
    last: String,
    packets: u32,
    transmissions: u32,
    /// The lines after which the radio does something wrong.
    mistakes: Vec<String>,
}

impl Machine {
    fn new(mode: u8, data_band: u8) -> Self {
        Self {
            mode,
            data_band,
            control: 0,
            ptt: 0,
            named: 0,
            is_single: false,
            first_packet: None,
            busy_until: None,
            flutters: None,
            goes_out: None,
            transmits: false,
            pressed: None,
            ended: None,
            latency: Duration::from_millis(8),
            is_silent: false,
            last: String::new(),
            packets: 0,
            transmissions: 0,
            mistakes: Vec::new(),
        }
    }

    /// The same radio with only this band shown.
    fn showing(self, band: u8) -> Self {
        Self {
            control: band,
            ptt: band,
            named: band,
            is_single: true,
            ..self
        }
    }

    fn is_hidden(&self, band: u8) -> bool {
        self.is_single && self.control != band
    }

    /// Whether the TNC is on, on a band that is shown.
    fn is_on(&self) -> bool {
        self.mode != OFF && !self.is_hidden(self.data_band)
    }

    /// Note what has ended since the last line.
    fn settle(&mut self) {
        let now = Instant::now();
        if let Some((_, until)) = self.pressed
            && until <= now
        {
            self.pressed = None;
            self.named = self.ptt;
            self.ended = Some((self.ptt, until));
        }
        if let Some(goes_out) = self.goes_out
            && !self.transmits
            && goes_out + LASTS <= now
        {
            self.goes_out = None;
            self.packets += 1;
            self.named = self.data_band;
            self.ended = Some((self.data_band, goes_out + LASTS));
        }
    }

    /// Whether the transmitter goes on for a packet within this time.
    fn begins_within(&self, time: Duration) -> bool {
        let now = Instant::now();
        let goes_out = self.goes_out.filter(|_| !self.transmits);
        goes_out.is_some_and(|goes_out| (now..now + time).contains(&goes_out))
    }

    /// Whether the squelch of `band` is open.
    fn is_busy(&self, band: u8) -> bool {
        let is_open = self.flutters.is_some_and(|(since, time)| {
            let changes = since.elapsed().as_millis() / time.as_millis();
            changes.is_multiple_of(2)
        });
        let receives = self.busy_until.is_some_and(|until| Instant::now() < until);
        band == self.data_band && (is_open || receives)
    }

    fn is_on_the_air(&self) -> bool {
        let now = Instant::now();
        let packet = self.goes_out.map(|goes_out| (goes_out, goes_out + LASTS));
        let sends = [self.pressed, packet]
            .iter()
            .flatten()
            .any(|(from, until)| (*from..*until).contains(&now));
        self.transmits || sends
    }

    /// Make the change of `line`, which came after the line `before`.
    fn change(&mut self, line: &str, before: &str) -> Option<String> {
        let (name, values) = line.split_once(' ').unwrap_or((line, ""));
        let mut values = values.split(',').map(|value| value.parse().unwrap_or(0));
        let [first, second] = [(); 2].map(|()| values.next().unwrap_or(0));
        let was_on = self.is_on();
        let can_silence = match name {
            "DL" => true,
            "BC" => self.is_single && first != self.control,
            "FQ" | "VM" => first == self.data_band,
            _ => false,
        };
        if can_silence && self.begins_within(SILENCES_BEFORE) {
            self.mistakes.push(format!("{line} came as a packet began"));
            self.is_silent = true;
            return None;
        }
        if name == "TN" && (self.is_hidden(second) || self.begins_within(REFUSES_BEFORE)) {
            return Some("N".to_owned());
        }
        // The radio takes the PTT band along when it names the other one.
        let hides_ptt_band = first == 1 && self.named == self.control && self.ptt != self.control;
        let mistake = match (name, first) {
            ("TN", APRS) if !before.starts_with("FQ ") => "came while someone can tune the band",
            ("TN", KISS) if before != "TN" => "can come after a change of the volume",
            ("DL", _) if hides_ptt_band => "leaves the PTT band hidden",
            _ => "",
        };
        if !mistake.is_empty() {
            self.mistakes.push(format!("{line} {mistake}"));
        }
        match name {
            "TN" => (self.mode, self.data_band) = (first, second),
            // It changes nothing when it gets the roles that it names.
            "BC" if (first, second) != (self.control, self.named) => {
                (self.control, self.ptt, self.named) = (first, second, second);
            }
            "DL" => {
                self.is_single = first == 1;
                if self.is_single {
                    (self.ptt, self.named) = (self.control, self.control);
                }
            }
            _ => {}
        }
        if !self.is_on() {
            self.goes_out = None;
        } else if !was_on {
            let now = Instant::now();
            let is_too_soon = self
                .ended
                .is_some_and(|(band, ended)| band != self.data_band && now < ended + TOO_SOON);
            if is_too_soon {
                let what = "came too soon after a transmission on the other band";
                self.mistakes.push(format!("{line} {what}"));
            }
            self.goes_out = self.first_packet.map(|time| now + time);
        }
        Some(line.to_owned())
    }

    /// End the transmission. A packet that was due meanwhile follows.
    fn receive(&mut self) {
        let now = Instant::now();
        if std::mem::take(&mut self.transmits) {
            self.named = self.ptt;
            self.ended = Some((self.ptt, now));
            self.goes_out = self.goes_out.map(|due| due.max(now + SHORTEST_WAIT));
        }
    }
}

impl Model for Machine {
    fn answer(&mut self, line: &str) -> Option<String> {
        self.settle();
        let before = std::mem::replace(&mut self.last, line.to_owned());
        if self.is_silent {
            return None;
        }
        let transmits = self.is_on_the_air();
        let answer = match line {
            "ID" => "ID TM-D750",
            "FV" => "FV 1.03",
            "TY" => "TY K,2,1",
            "GW" => "GW 0",
            "PT" => "PT 2",
            "VD" => "VD 4",
            "SQ 0" => "SQ 0,7",
            "FQ 0" => "FQ 0,0145000000",
            "FQ 1" => "FQ 1,0440500000",
            "MD 0" => "MD 0,0",
            "MD 1" => "MD 1,0",
            "BY 0" => return Some(format!("BY 0,{}", u8::from(self.is_busy(0)))),
            "BY 1" => return Some(format!("BY 1,{}", u8::from(self.is_busy(1)))),
            "BC" => return Some(format!("BC {},{}", self.control, self.named)),
            "DL" => return Some(format!("DL {}", u8::from(self.is_single))),
            "TN" => {
                let mode = if self.is_on() { self.mode } else { OFF };
                return Some(format!("TN {mode},{}", self.data_band));
            }
            "RX" => {
                self.receive();
                "RX"
            }
            _ if transmits => "N",
            "TX" => {
                self.transmits = true;
                self.transmissions += 1;
                "TX 0"
            }
            _ => return self.change(line, &before),
        };
        Some(answer.to_owned())
    }

    fn latency(&self) -> Duration {
        self.latency
    }
}

async fn connected(machine: Machine) -> Result<(Modeled<Machine>, Radio<Wire<Machine>>), Error> {
    let modeled = Modeled::new(machine);
    let mut radio = Radio::new(modeled.connect());
    let _identity = radio.identify().await?;
    Ok((modeled, radio))
}

/// The same radio with fast and with usual answers.
fn with_latencies(machine: &Machine) -> [Machine; 2] {
    [1, 8].map(|latency| Machine {
        latency: Duration::from_millis(latency),
        ..machine.clone()
    })
}

/// In APRS mode a packet waits for a band that receives something. It begins
/// some time after the end of that, which can be before the call or during it.
#[tokio::test(start_paused = true)]
async fn the_display_changes_when_no_packet_waits_in_aprs_mode() -> TestResult {
    const CALLED: Duration = Duration::from_millis(400);
    let mut packets = 0;
    // The last ones are free only after the wait, or during its last look.
    let moments = (0..2100)
        .step_by(37)
        .flat_map(|free| WAITS.map(|waits| (free, waits)));
    for (count, (free, waits)) in moments.enumerate() {
        for (data_band, ptt, is_single) in
            [(0, 0, false), (0, 1, false), (1, 0, false), (0, 0, true)]
        {
            let started = Instant::now();
            let free = started + Duration::from_millis(free);
            let latency = if count.is_multiple_of(2) { 1 } else { 8 };
            let machine = Machine {
                ptt,
                named: ptt,
                is_single,
                busy_until: Some(free),
                goes_out: Some(free + waits),
                latency: Duration::from_millis(latency),
                ..Machine::new(APRS, data_band)
            };
            let case = format!("free after {:?}, {machine:?}", free - started);
            let (modeled, mut radio) = connected(machine).await?;
            sleep_until(started + CALLED).await;
            let display = if is_single {
                BandDisplay::Dual
            } else {
                BandDisplay::Single
            };
            let changed = radio.set_band_display(display).await;
            changed.map_err(|error| format!("{case}: {error}"))?;
            let after = modeled.lock().clone();
            assert_eq!(after.mistakes, [""; 0], "{case}");
            assert_eq!(after.is_single, !is_single, "{case}");
            assert_eq!(after.mode, APRS, "{case}");
            packets += after.packets;
        }
    }
    assert!(packets > 300, "only {packets} packets went out");
    Ok(())
}

/// A new frequency and a tuning mode for the band of the TNC wait in the same
/// way. They are refused when the packet begins meanwhile, and made when the
/// band is busy all the time.
#[tokio::test(start_paused = true)]
async fn a_band_is_tuned_when_no_packet_waits_in_aprs_mode() -> TestResult {
    let band = Band::B;
    let changes = [
        Command::SetFrequency {
            band,
            frequency: Frequency::new(440_500_000)?,
        },
        Command::SetTuningMode {
            band,
            mode: TuningMode::Memory,
        },
    ];
    let moments = (0..2400)
        .step_by(37)
        .flat_map(|free| WAITS.map(|waits| (free, waits)));
    let (mut made, mut refused) = (0, 0);
    for (free, waits) in moments {
        for change in &changes {
            let started = Instant::now();
            let free = started + Duration::from_millis(free);
            let machine = Machine {
                busy_until: Some(free),
                goes_out: Some(free + waits),
                ..Machine::new(APRS, 1)
            };
            let case = format!("free after {:?}, {machine:?}", free - started);
            let (modeled, mut radio) = connected(machine).await?;
            sleep_until(started + Duration::from_millis(400)).await;
            let tuned = radio.retune(change, |_reply| Some(())).await;
            assert_eq!(modeled.lock().mistakes, [""; 0], "{change:?}, {case}");
            if is_refused(&tuned) {
                refused += 1;
            } else {
                tuned?;
                made += 1;
            }
        }
    }
    assert!(made > 50 && refused > 100, "{made} and {refused}");
    Ok(())
}

/// The change waits no longer when the squelch stays open than when it stays
/// closed. When it opens and closes all the time, the change is made in the
/// end.
#[tokio::test(start_paused = true)]
async fn a_busy_band_delays_the_display_for_some_seconds_at_most() -> TestResult {
    let now = Instant::now();
    let open = Some(now + Duration::from_secs(60));
    let flutters = Some((now, Duration::from_millis(700)));
    for (busy_until, flutters, time) in [
        (None, None, PACKET_FOLLOWS),
        (open, None, PACKET_FOLLOWS),
        (None, flutters, PACKET_PATIENCE),
    ] {
        let machine = Machine {
            busy_until,
            flutters,
            ..Machine::new(APRS, 0)
        };
        let (modeled, mut radio) = connected(machine).await?;
        let started = Instant::now();
        let change = radio.set_band_display(BandDisplay::Single);
        timeout(Duration::from_secs(30), change).await??;
        let took = started.elapsed();
        let expected = time..time + Duration::from_millis(400);
        assert!(expected.contains(&took), "{took:?} instead of {time:?}");
        assert!(modeled.lock().is_single);
    }
    Ok(())
}

/// The first beacon by timer comes a second after APRS mode has begun, and
/// after its band is shown again.
#[tokio::test(start_paused = true)]
async fn the_display_changes_after_the_first_beacon() -> TestResult {
    for first_packet in [1100, 1500] {
        for (is_shown, data_band) in [(false, 1), (true, 0), (true, 1)] {
            for later in (0..2500).step_by(35) {
                let case = format!("{later} ms later, {is_shown}, band {data_band}");
                let machine = Machine {
                    first_packet: Some(Duration::from_millis(first_packet)),
                    ..Machine::new(if is_shown { OFF } else { APRS }, data_band)
                };
                let machine = if is_shown {
                    machine
                } else {
                    machine.showing(0)
                };
                let (modeled, mut radio) = connected(machine).await?;
                if is_shown {
                    let band = Band::try_from(data_band)?;
                    radio.set_tnc_mode(SelectableTncMode::Aprs, band).await?;
                } else {
                    radio.set_band_display(BandDisplay::Dual).await?;
                }
                sleep(Duration::from_millis(later)).await;
                let hidden = radio.set_band_display(BandDisplay::Single).await;
                hidden.map_err(|error| format!("{case}: {error}"))?;
                let after = modeled.lock().clone();
                assert_eq!(after.mistakes, [""; 0], "{case}");
                assert!(after.is_single, "{case}");
                assert_eq!(after.packets, 1, "{case}");
            }
        }
    }
    Ok(())
}

/// APRS mode on the hidden band sends nothing, however long the other band
/// transmits. After that everything is as before.
#[tokio::test(start_paused = true)]
async fn a_hidden_band_sends_nothing_while_the_other_one_transmits() -> TestResult {
    for shown in [0, 1] {
        for time in (0..2400).step_by(40) {
            let machine = Machine {
                first_packet: Some(Duration::from_millis(1100)),
                ..Machine::new(APRS, 1 - shown).showing(shown)
            };
            for machine in with_latencies(&machine) {
                let case = format!("for {time} ms, {machine:?}");
                let (modeled, mut radio) = connected(machine).await?;
                let band = Band::try_from(shown)?;
                let sent = radio.transmit_for(band, Duration::from_millis(time)).await;
                sent.map_err(|error| format!("{case}: {error}"))?;
                let after = modeled.lock().clone();
                assert_eq!(after.mistakes, [""; 0], "{case}");
                assert_eq!((after.transmissions, after.packets), (1, 0), "{case}");
                assert_eq!((after.is_single, after.mode), (true, APRS), "{case}");
            }
        }
    }
    Ok(())
}

/// The next method ends the transmission and puts everything back.
#[tokio::test(start_paused = true)]
async fn a_dropped_call_leaves_neither_both_bands_nor_the_tnc_off() -> TestResult {
    let mut was_off = 0;
    for shown in [0, 1] {
        for dropped in (0..1300).step_by(3) {
            let machine = Machine {
                first_packet: Some(Duration::from_millis(1100)),
                ..Machine::new(APRS, 1 - shown).showing(shown)
            };
            let (modeled, mut radio) = connected(machine).await?;
            let band = Band::try_from(shown)?;
            let transmits = radio.transmit_for(band, Duration::from_millis(500));
            let _sent = timeout(Duration::from_millis(dropped), transmits).await;
            was_off += u32::from(modeled.lock().mode == OFF);
            let case = format!("band {shown}, dropped after {dropped} ms");
            radio
                .finish()
                .await
                .map_err(|error| format!("{case}: {error}"))?;
            let after = modeled.lock().clone();
            assert_eq!(after.mistakes, [""; 0], "{case}");
            assert_eq!((after.is_single, after.mode), (true, APRS), "{case}");
            assert!(!after.transmits, "{case}");
        }
    }
    assert!(was_off > 200, "the TNC was off only {was_off} times");
    Ok(())
}

/// How long the radio transmits next to KISS mode.
const SOME_TIME: Duration = Duration::from_millis(100);

/// A program can send a packet at any time in KISS mode. So a band in that mode
/// is neither hidden nor shown with the other one.
#[tokio::test(start_paused = true)]
async fn kiss_mode_keeps_the_display() -> TestResult {
    let on_band_b = BandControl {
        control: Band::B,
        ptt: Band::B,
    };
    for data_band in [0, 1] {
        let machine = Machine::new(KISS, data_band);
        let (modeled, mut radio) = connected(machine).await?;
        let hidden = radio.set_band_display(BandDisplay::Single).await;
        assert!(matches!(hidden, Err(Error::KissModeOn)), "{hidden:?}");
        assert!(!modeled.lock().is_single, "band {data_band}");
        radio.transmit_for(Band::A, SOME_TIME).await?;
        assert_eq!(modeled.lock().transmissions, 1, "band {data_band}");

        // The radio says that the TNC of a hidden band is off. The caller wants to have
        // it on.
        let machine = Machine::new(KISS, data_band).showing(0);
        let is_hidden = data_band == 1;
        for display in [None, Some(BandDisplay::Dual)] {
            let (modeled, mut radio) = connected(machine.clone()).await?;
            let shown = match display {
                Some(display) => radio.set_band_display(display).await,
                None => radio.set_band_control(on_band_b).await,
            };
            let is_refused = matches!(shown, Err(Error::KissModeOn));
            assert_eq!((shown.is_ok(), is_refused), (is_hidden, !is_hidden));
            let after = modeled.lock().clone();
            assert!(after.is_on(), "KISS mode goes on: {after:?}");
            assert_eq!(after.is_single, display.is_none() || !is_hidden);
            assert_eq!(after.mistakes, [""; 0], "band {data_band}");
        }
    }

    let (modeled, mut radio) = connected(Machine::new(KISS, 0).showing(0)).await?;
    let sent = radio.transmit_for(Band::A, SOME_TIME).await;
    assert!(matches!(sent, Err(Error::KissModeOn)), "{sent:?}");
    let after = modeled.lock().clone();
    assert_eq!((after.is_single, after.transmissions), (true, 0));
    Ok(())
}

/// A transmission needs the hidden band for a moment. When that is in KISS
/// mode, its program can send a packet just then, so both bands stay shown.
#[tokio::test(start_paused = true)]
async fn a_hidden_band_in_kiss_mode_stays_shown() -> TestResult {
    let mut transmissions = 0;
    let mut packets = 0;
    for first_packet in (100..1_000).step_by(3) {
        let machine = Machine {
            first_packet: Some(Duration::from_millis(first_packet)),
            ..Machine::new(KISS, 1).showing(0)
        };
        for machine in with_latencies(&machine) {
            let (modeled, mut radio) = connected(machine).await?;
            let sent = radio.transmit_for(Band::A, SOME_TIME).await;
            transmissions += u32::from(sent.is_ok());
            sleep(Duration::from_secs(1)).await;
            let display = radio.get_band_display().await?;
            let after = modeled.lock().clone();
            let case = format!("a packet {first_packet} ms later, {sent:?}, {after:?}");
            assert_eq!(after.mistakes, [""; 0], "{case}");
            assert_eq!((display, after.mode), (BandDisplay::Dual, KISS), "{case}");
            assert!(!after.transmits, "{case}");
            packets += after.packets;
        }
    }
    assert!(transmissions > 100, "only {transmissions} transmissions");
    assert!(packets > 100, "only {packets} packets");
    Ok(())
}

/// APRS mode is paused while band B transmits. Another program can begin KISS
/// mode then, and that stays on.
#[tokio::test(start_paused = true)]
async fn kiss_mode_that_begins_during_a_transmission_goes_on() -> TestResult {
    for machine in with_latencies(&Machine::new(APRS, 0).showing(1)) {
        let (modeled, mut radio) = connected(machine).await?;
        let begins = async {
            sleep(Duration::from_secs(1)).await;
            let before = modeled.lock().clone();
            modeled.lock().mode = KISS;
            before
        };
        let transmits = radio.transmit_for(Band::B, Duration::from_secs(2));
        let (sent, before) = tokio::join!(transmits, begins);
        sent?;
        assert_eq!((before.transmits, before.mode), (true, OFF), "{before:?}");
        let after = modeled.lock().clone();
        assert_eq!((after.is_single, after.mode), (false, KISS), "{after:?}");
        assert_eq!(after.mistakes, [""; 0]);
    }
    Ok(())
}

/// Someone else presses the PTT key on the other band and lets it go again just
/// before the TNC goes on, whatever turns it on. When the key is pressed for
/// only some 60 ms, all of that can come after the last look.
#[tokio::test(start_paused = true)]
async fn the_tnc_goes_on_some_time_after_a_transmission() -> TestResult {
    let mut has_gone_on = [0_u32; 4];
    for pressed in (0..700).step_by(4) {
        for time in [80, 120, 200] {
            for (way, count) in has_gone_on.iter_mut().enumerate() {
                let started = Instant::now();
                let from = started + Duration::from_millis(pressed);
                let machine = Machine {
                    pressed: Some((from, from + Duration::from_millis(time))),
                    ..Machine::new(if way < 2 { OFF } else { APRS }, 1)
                };
                let machine = if way < 2 { machine } else { machine.showing(0) };
                let case = format!("way {way}, pressed after {pressed} ms for {time} ms");
                let (modeled, mut radio) = connected(machine).await?;
                sleep_until(started + Duration::from_millis(250)).await;
                let done = match way {
                    0 => radio.set_tnc_mode(SelectableTncMode::Aprs, Band::B).await,
                    1 => radio.start_kiss_on_other_port(Band::B).await,
                    2 => radio.set_band_display(BandDisplay::Dual).await,
                    _ => {
                        let roles = BandControl {
                            control: Band::B,
                            ptt: Band::B,
                        };
                        radio.set_band_control(roles).await
                    }
                };
                let after = modeled.lock().clone();
                assert_eq!(after.mistakes, [""; 0], "{case}: {done:?}");
                *count += u32::from(after.is_on());
            }
        }
    }
    assert!(
        has_gone_on.iter().all(|count| *count > 300),
        "{has_gone_on:?}"
    );
    Ok(())
}
