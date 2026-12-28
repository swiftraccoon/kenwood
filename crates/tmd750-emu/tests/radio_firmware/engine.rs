//! Commands that something disturbs: a line of another program, what a stopped
//! program has left, a slow link, a dropped call, a scan, a transmission, and a
//! port that takes no commands.

use std::collections::VecDeque;
use std::io;
use std::num::NonZeroU32;
use std::time::Duration;

use kenwood_tmd750::error::{McpError, ProtocolError};
use kenwood_tmd750::memory::MenuFieldId;
use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind};
use kenwood_tmd750::protocol::cat::Response;
use kenwood_tmd750::protocol::line::CatLine;
use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::transport::{Endpoint, SerialCandidate};
use kenwood_tmd750::types::{
    Address, Band, BandControl, BandDisplay, BeaconMethod, CatChannelRecord,
    CatMemoryChannelRecord, CurrentMemorySelector, Frequency, MemoryChannelAddress, OperatingMode,
    PowerLevel, Profile, SelectableMode, ShiftDirection, SquelchLevel, StepCount, StepDirection,
    StepSize, Tuning, TuningMode, VolumeLevel,
};
use kenwood_tmd750::{Error, Radio, Setting, StatusEvent, TmD750, tm_d750};
use kenwood_transport::{Transport, TransportError};
use tmd750_emu::radio::{Connection, EmulatedRadio, Key, Port};
use tokio::time::Instant;

use crate::checks::lists::repeater;
use crate::checks::records::plain;
use crate::support::{
    Failure, Findings, TestResult, change_settings, connect, find_radio, read_memory, received,
    switch_on, write_memory,
};

/// Band A has both roles.
pub(crate) const ON_BAND_A: BandControl = BandControl {
    control: Band::A,
    ptt: Band::A,
};

/// A short transmission.
pub(crate) const SHORT: Duration = Duration::from_millis(250);

/// Tune band A up by one step.
pub(crate) async fn step_up<T: Transport>(radio: &mut Radio<T>) -> Result<Frequency, Error> {
    let at = radio
        .step(Band::A, StepDirection::Up, StepCount::ONE)
        .await?;
    Ok(at.frequency)
}

/// Whether the radio transmits. Then it refuses even the squelch level that it
/// has.
pub(crate) async fn transmits<T: Transport>(radio: &mut Radio<T>) -> Result<bool, Error> {
    let level = radio.get_squelch(Band::A).await?;
    match radio.set_squelch(Band::A, level).await {
        Ok(()) => Ok(false),
        Err(Error::Protocol(ProtocolError::NotAvailable { .. })) => Ok(true),
        Err(error) => Err(error),
    }
}

/// Let another program send a line that the radio does not know.
async fn send_nonsense(other: &mut Connection) -> TestResult {
    other.write(b"\0ID\r").await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    Ok(())
}

/// The `?` for a line that the radio does not know goes to the port that used a
/// known command last, where another program can take it for its own.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_line_of_another_program_changes_no_answer() -> TestResult {
    let emulated = switch_on()?;
    let mut other = emulated.connect(Port::PanelUsb).await?;
    let mut connection = emulated.connect(Port::Bluetooth).await?;
    connection.write(b"ID\r").await?;
    assert_eq!(received(&mut connection).await?, b"ID TM-D750\r");
    send_nonsense(&mut other).await?;
    assert_eq!(received(&mut other).await?, b"", "at the port of the line");
    assert_eq!(
        received(&mut connection).await?,
        b"?\r",
        "at the other port"
    );

    let mut radio = Radio::new(connection);
    let start = Frequency::new(145_000_000)?;
    radio.set_band_control(ON_BAND_A).await?;
    radio.set_frequency(Band::A, start).await?;
    let mut findings = Findings::default();

    send_nonsense(&mut other).await?;
    findings.equal("reading", radio.get_frequency(Band::A).await, &start);

    send_nonsense(&mut other).await?;
    let level = SquelchLevel::new(9)?;
    let _done = findings.value("setting", radio.set_squelch(Band::A, level).await);
    findings.equal("the setting", radio.get_squelch(Band::A).await, &level);

    let address = MemoryChannelAddress::regular(7)?;
    let record = CatMemoryChannelRecord::from_channel(plain(146_000_000)?, false);
    send_nonsense(&mut other).await?;
    let stored = radio.write_memory_channel(address, record.clone()).await;
    findings.equal("storing a channel", stored, &record);
    send_nonsense(&mut other).await?;
    let _done = findings.value("clearing it", radio.clear_memory_channel(address).await);
    let channel = radio.get_memory_channel(address).await;
    findings.equal("the channel", channel, &None);

    // It must not be sent again.
    send_nonsense(&mut other).await?;
    let above = Frequency::new(145_005_000)?;
    findings.equal("a step", step_up(&mut radio).await, &above);
    let frequency = radio.get_frequency(Band::A).await;
    findings.equal("the frequency after it", frequency, &above);

    send_nonsense(&mut other).await?;
    let sent = radio.transmit_for(Band::A, SHORT).await;
    let _done = findings.value("transmitting", sent);
    findings.equal("on the air after it", transmits(&mut radio).await, &false);
    findings.conclude()?;

    let mut live = radio.watch().await?;
    send_nonsense(&mut other).await?;
    let level = SquelchLevel::new(12)?;
    emulated.turn_squelch_knob(Band::A, level)?;
    let event = tokio::time::timeout(Duration::from_secs(2), live.next()).await?;
    let event = event.ok_or("it ended")??;
    assert!(
        matches!(event, StatusEvent::Squelch { band: Band::A, to, .. } if to == level),
        "{event:?}"
    );
    Ok(())
}

/// The radio keeps a part of a line, in front of the first line of the next
/// program. The `?` for the two goes to the port that used a known command
/// last, or nowhere if there is none.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn what_a_stopped_program_has_left_disturbs_nobody() -> TestResult {
    const LEFT: [&[u8]; 8] = [
        b"\0",
        b"\n",
        b"\xFF",
        b"\r",
        b"F",
        b"SQ 0,",
        b"FQ 0,01455",
        b"\x06",
    ];
    let mut findings = Findings::default();
    for left in LEFT {
        let emulated = switch_on()?;
        for last in ["nobody", "this port", "the other port"] {
            let mut other = emulated.connect(Port::Bluetooth).await?;
            if last == "the other port" {
                other.write(b"ID\r").await?;
                let _identity = received(&mut other).await?;
            }
            let mut stopped = emulated.connect(Port::PanelUsb).await?;
            stopped.write(left).await?;
            drop(stopped);
            tokio::time::sleep(Duration::from_secs(1)).await;

            let what = format!("{} after {last}", left.escape_ascii());
            let mut tm_d750 = TmD750::find_with(emulated.host())?;
            let started = Instant::now();
            let connected = findings.value(&what, tm_d750.connect().await);
            findings.holds(
                started.elapsed() < Duration::from_secs(2),
                format!("{what}: {:?} to connect", started.elapsed()),
            );
            if let Some(mut radio) = connected {
                let level = radio.get_squelch(Band::A).await;
                findings.equal(&what, level, &SquelchLevel::new(5)?);
            }
            let there = received(&mut other).await?;
            findings.holds(
                there.is_empty() || (last == "the other port" && there == b"?\r"),
                format!("{what}: {} there", there.escape_ascii()),
            );
        }
    }
    findings.conclude()
}

/// The radio keeps a part of a line without a time limit. A call that uses
/// programming mode begins with an `ID`, too.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_settings_are_read_after_a_stopped_program() -> TestResult {
    let emulated = switch_on()?;
    drop(connect(&emulated, Port::PanelUsb).await?);
    let mut stopped = emulated.connect(Port::PanelUsb).await?;
    stopped.write(b"FQ 0").await?;
    drop(stopped);
    tokio::time::sleep(Duration::from_secs(90)).await;
    let mut tm_d750 = find_radio(&emulated).await?;
    let _settings = tm_d750.read_settings().await?;
    Ok(())
}

/// A link that delivers the lines of the radio with a pause between them.
#[derive(Debug)]
struct SlowLink {
    connection: Connection,
    pause: Duration,
    received: VecDeque<u8>,
    next: Instant,
}

impl SlowLink {
    fn new(connection: Connection, pause: Duration) -> Self {
        Self {
            connection,
            pause,
            received: VecDeque::new(),
            next: Instant::now(),
        }
    }
}

impl Transport for SlowLink {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.connection.write(data).await
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        let end = loop {
            if let Some(end) = self.received.iter().position(|byte| *byte == b'\r') {
                break end;
            }
            let length = self.connection.read(buffer).await?;
            self.received.extend(buffer.iter().take(length));
        };
        tokio::time::sleep_until(self.next).await;
        self.next = Instant::now() + self.pause;
        let line = self.received.drain(..=end);
        Ok(buffer
            .iter_mut()
            .zip(line)
            .map(|(place, byte)| *place = byte)
            .count())
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        self.connection.close()
    }
}

/// After a change of the volume the radio answers the next command twice. When
/// every line is late, the answers to earlier commands are, too.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_volume_is_set_over_a_slow_link() -> TestResult {
    let emulated = switch_on()?;
    let mut connection = emulated.connect(Port::Bluetooth).await?;
    connection.write(b"AG 0,041\r").await?;
    assert_eq!(received(&mut connection).await?, b"AG 0,041\r");
    connection.write(b"SQ 0\r").await?;
    assert_eq!(received(&mut connection).await?, b"SQ 0,5\rSQ 0,5\r");
    drop(connection);

    let mut findings = Findings::default();
    for pause in [0, 5, 15, 25, 40, 100, 400] {
        let connection = emulated.connect(Port::Bluetooth).await?;
        let link = SlowLink::new(connection, Duration::from_millis(pause));
        let mut radio = Radio::new(link);
        for level in [50, 60, 70] {
            let what = format!("volume {level} with pauses of {pause} ms");
            let level = VolumeLevel::new(level)?;
            let _done = findings.value(&what, radio.set_volume(Band::A, level).await);
            findings.equal(&what, radio.get_volume(Band::A).await, &level);
        }
        let what = format!("pauses of {pause} ms");
        let level = radio.get_squelch(Band::A).await;
        findings.equal(&what, level, &SquelchLevel::new(5)?);
        let frequency = radio.get_frequency(Band::A).await?;
        let next = Frequency::new(frequency.as_hz() + 5_000)?;
        findings.equal(&what, step_up(&mut radio).await, &next);
    }
    findings.conclude()
}

/// After some of the lines that it refuses, too, the radio answers a later
/// command twice, once for each of them.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn refused_lines_shift_no_answers() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    let mut frequency = Frequency::new(145_000_000)?;
    radio.set_frequency(Band::A, frequency).await?;
    let mut findings = Findings::default();
    for count in 1..=8 {
        for line in ["AI", "GM", "PS 0"] {
            let line = CatLine::new(line)?;
            for _ in 0..count {
                let answer = radio.send_cat_line(&line).await;
                findings.equal(&line, answer, &Response::Rejected);
            }
            let what = format!("after {line} {count} times");
            let level = radio.get_squelch(Band::A).await;
            findings.equal(&what, level, &SquelchLevel::new(5)?);
            let level = radio.get_volume(Band::B).await;
            findings.equal(&what, level, &VolumeLevel::new(40)?);
            frequency = Frequency::new(frequency.as_hz() + 5_000)?;
            findings.equal(&what, step_up(&mut radio).await, &frequency);
            findings.equal(&what, radio.get_frequency(Band::A).await, &frequency);
        }
    }
    findings.conclude()
}

/// A dropped call loses its own answer and no other one, and what it has set is
/// set. One that is dropped at once has set nothing.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_dropped_call_loses_only_its_own_answer() -> TestResult {
    let mut radio = connect(&switch_on()?, Port::PanelUsb).await?;
    let frequency = radio.get_frequency(Band::A).await?;
    let before = radio.get_squelch(Band::A).await?;
    let mut findings = Findings::default();
    let mut dropped = 0;
    for (level, milliseconds) in (6..).zip([0, 1, 2, 3, 4, 5, 10]) {
        let limit = Duration::from_millis(milliseconds);
        let what = format!("dropped after {milliseconds} ms");
        let reading = tokio::time::timeout(limit, radio.get_smeter(Band::A)).await;
        findings.equal(&what, radio.get_frequency(Band::A).await, &frequency);
        let level = SquelchLevel::new(level)?;
        let setting = tokio::time::timeout(limit, radio.set_squelch(Band::A, level)).await;
        let kept = if limit.is_zero() { before } else { level };
        findings.equal(&what, radio.get_squelch(Band::A).await, &kept);
        dropped += usize::from(reading.is_err()) + usize::from(setting.is_err());
    }
    findings.holds(dropped >= 6, format!("only {dropped} calls were dropped"));
    findings.conclude()
}

/// An answer that comes too late ends its call with an error. Then `identify`
/// brings the connection back.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_connection_comes_back_after_a_late_answer() -> TestResult {
    let mut radio = connect(&switch_on()?, Port::PanelUsb).await?;
    let frequency = radio.get_frequency(Band::A).await?;
    radio.set_timeout(Duration::from_micros(10));
    let late = radio.get_smeter(Band::A).await;
    assert!(matches!(late, Err(Error::Timeout { .. })), "{late:?}");
    radio.set_timeout(Duration::from_secs(1));
    let refused = radio.get_frequency(Band::A).await;
    assert!(
        matches!(refused, Err(Error::Mcp(McpError::RecoveryRequired))),
        "{refused:?}"
    );
    let _identity = radio.identify().await?;
    assert_eq!(radio.get_frequency(Band::A).await?, frequency);
    Ok(())
}

/// Hold `[VFO]` until band A scans.
async fn start_scan(emulated: &EmulatedRadio) -> TestResult {
    emulated
        .hold_key(Key::Vfo, Duration::from_millis(1_500))
        .await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
}

/// Whether band A goes from one frequency to the next, or to the CALL channel
/// and back.
async fn scans(radio: &mut Radio<Connection>) -> Result<bool, Error> {
    let before = radio.get_frequency(Band::A).await?;
    for _ in 0..5 {
        tokio::time::sleep(Duration::from_millis(130)).await;
        if radio.get_frequency(Band::A).await? != before {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Hold a key until band A scans, and go on after this time. Returns whether it
/// scans.
async fn scan_with(
    emulated: &EmulatedRadio,
    radio: &mut Radio<Connection>,
    key: Key,
    wait: Duration,
) -> Result<bool, Failure> {
    emulated.hold_key(key, Duration::from_millis(1_500)).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let is_scanning = scans(radio).await?;
    tokio::time::sleep(wait).await;
    Ok(is_scanning)
}

/// Change something of band A or of the whole radio.
async fn change(radio: &mut Radio<Connection>, number: u8) -> Result<(), Error> {
    match number {
        0 => radio.set_power_level(Band::A, PowerLevel::Low).await,
        1 => radio.set_step_size(Band::A, StepSize::Hz12500).await,
        2 => radio.set_operating_mode(Band::A, SelectableMode::Nfm).await,
        3 => radio.set_attenuator(Band::A, true).await,
        4 => radio.set_beacon_method(BeaconMethod::Auto).await,
        _ => {
            let frequency = Frequency::new(146_000_000)?;
            radio.set_frequency(Band::A, frequency).await
        }
    }
}

/// During a scan the radio refuses the first change with `N` and ends the scan.
/// Then it takes the change.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_change_ends_a_scan() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    let mut findings = Findings::default();

    start_scan(&emulated).await?;
    findings.equal("a held key", scans(&mut radio).await, &true);
    radio.set_squelch(Band::A, SquelchLevel::new(8)?).await?;
    radio.set_volume(Band::A, VolumeLevel::new(50)?).await?;
    findings.equal("after the levels", scans(&mut radio).await, &true);

    for number in 0..=5 {
        start_scan(&emulated).await?;
        findings.equal(format!("scan {number}"), scans(&mut radio).await, &true);
        let changed = change(&mut radio, number).await;
        let _done = findings.value(format!("change {number}"), changed);
        let scans = scans(&mut radio).await;
        findings.equal(format!("after change {number}"), scans, &false);
    }

    // A step is not sent again, because the caller cannot tell where it begins.
    start_scan(&emulated).await?;
    let refused = step_up(&mut radio).await;
    assert!(is_refused(&refused), "{refused:?}");
    let before = radio.get_frequency(Band::A).await?;
    let after = step_up(&mut radio).await?;
    assert_eq!(after.as_hz(), before.as_hz() + 12_500, "one step");
    findings.conclude()
}

/// A scan of frequencies, of channels or of a CALL channel ends when the band
/// is tuned or goes to a channel, whenever this comes between two hops. A step
/// only ends the scan.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_band_is_tuned_during_every_scan() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    for (number, hz) in [(20, 145_000_000), (21, 145_100_000), (22, 145_200_000)] {
        let tuning = Tuning::new(Frequency::new(hz)?, SelectableMode::Fm);
        let address = MemoryChannelAddress::regular(number)?;
        let _kept = radio.write_memory_channel(address, tuning).await?;
    }
    let simplex = Tuning::new(Frequency::new(146_400_000)?, SelectableMode::Fm);
    let channel = MemoryChannelAddress::regular(21)?;
    let mut findings = Findings::default();
    for key in [Key::Vfo, Key::Memory, Key::Call] {
        for ms in [0, 11, 22, 33, 44] {
            let wait = Duration::from_millis(ms);
            let what = format!("a frequency {ms} ms into the scan of {key:?}");
            let is_scanning = scan_with(&emulated, &mut radio, key, wait).await;
            findings.equal(&what, is_scanning, &true);
            let tuned = radio.tune(Band::A, &simplex).await;
            let tuned = tuned.map(|record| record.receive_frequency);
            findings.equal(&what, tuned, &simplex.frequency);
            findings.equal(&what, scans(&mut radio).await, &false);

            let what = format!("a channel {ms} ms into the scan of {key:?}");
            let is_scanning = scan_with(&emulated, &mut radio, key, wait).await;
            findings.equal(&what, is_scanning, &true);
            let _done = findings.value(&what, radio.recall_channel(Band::A, channel).await);
            let present = radio.get_current_channel(Band::A).await;
            let expected = Some(CurrentMemorySelector::Address(channel));
            findings.equal(&what, present, &expected);
            findings.equal(&what, scans(&mut radio).await, &false);

            let what = format!("a step {ms} ms into the scan of {key:?}");
            let is_scanning = scan_with(&emulated, &mut radio, key, wait).await;
            findings.equal(&what, is_scanning, &true);
            let refused = step_up(&mut radio).await;
            findings.holds(is_refused(&refused), format!("{what}: {refused:?}"));
            let _done = findings.value(&what, step_up(&mut radio).await);
            findings.equal(&what, scans(&mut radio).await, &false);
        }
    }
    findings.conclude()
}

/// Check whether the radio transmits with this record. It receives after that.
async fn check_transmission(
    findings: &mut Findings,
    radio: &mut Radio<Connection>,
    record: &CatChannelRecord,
    is_allowed: bool,
) -> TestResult {
    let _tuned = radio.set_channel_record(Band::A, record).await?;
    let sent = radio.transmit_for(Band::A, SHORT).await;
    if is_allowed {
        let _done = findings.value(record, sent);
    } else {
        findings.holds(is_refused(&sent), format!("{record}: {sent:?}"));
    }
    findings.equal(record, transmits(radio).await, &false);
    Ok(())
}

/// Whether the radio has answered `N`.
const fn is_refused<T>(outcome: &Result<T, Error>) -> bool {
    matches!(
        outcome,
        Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
    )
}

/// The radio receives after every transmission that it has refused.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn refused_transmissions_leave_the_radio_receiving() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    let mut findings = Findings::default();
    for (hz, mode, is_allowed) in [
        (143_995_000, OperatingMode::Fm, false),
        (144_000_000, OperatingMode::Fm, true),
        (147_995_000, OperatingMode::Nfm, true),
        (148_000_000, OperatingMode::Fm, false),
        (162_550_000, OperatingMode::Fm, false),
        (221_995_000, OperatingMode::Fm, false),
        (222_000_000, OperatingMode::Fm, true),
        (224_995_000, OperatingMode::Fm, true),
        (225_000_000, OperatingMode::Fm, false),
        (429_995_000, OperatingMode::Fm, false),
        (430_000_000, OperatingMode::Fm, true),
        (449_995_000, OperatingMode::Fm, true),
        (450_000_000, OperatingMode::Fm, false),
        (145_000_000, OperatingMode::Am, false),
        // There is no callsign.
        (145_000_000, OperatingMode::Dv, false),
    ] {
        let record = CatChannelRecord { mode, ..plain(hz)? };
        check_transmission(&mut findings, &mut radio, &record, is_allowed).await?;
    }
    // The limits are those of the frequency on which it transmits, 0.6 MHz away.
    for (hz, shift, is_allowed) in [
        (144_200_000, ShiftDirection::Minus, false),
        (148_300_000, ShiftDirection::Minus, true),
        (147_600_000, ShiftDirection::Plus, false),
        (143_600_000, ShiftDirection::Plus, true),
    ] {
        let record = CatChannelRecord {
            shift,
            ..plain(hz)?
        };
        check_transmission(&mut findings, &mut radio, &record, is_allowed).await?;
    }

    let record = plain(145_000_000)?;
    let _tuned = radio.set_channel_record(Band::A, &record).await?;
    start_scan(&emulated).await?;
    let sent = radio.transmit_for(Band::A, SHORT).await;
    findings.refused("during a scan", sent);
    findings.equal("after the scan", transmits(&mut radio).await, &false);

    // The radio refuses this one because it transmits already.
    let _tuned = radio.set_channel_record(Band::A, &record).await?;
    radio.transmit(Band::A).await?;
    findings.equal("transmitting", transmits(&mut radio).await, &true);
    findings.refused("again", radio.transmit_for(Band::A, SHORT).await);
    findings.equal("after that", transmits(&mut radio).await, &false);
    findings.conclude()
}

/// Menu 110 keeps the radio from transmitting, whatever the command.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn tx_inhibit_refuses_every_transmission() -> TestResult {
    let emulated = switch_on()?;
    change_settings(&emulated, [Setting::TxInhibit.to("On")?]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    let mut findings = Findings::default();
    for hz in [145_000_000, 223_500_000, 440_000_000] {
        check_transmission(&mut findings, &mut radio, &plain(hz)?, false).await?;
    }
    findings.conclude()
}

/// The next call ends the transmission of a dropped one.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_dropped_transmission_ends_with_the_next_call() -> TestResult {
    let emulated = switch_on()?;
    let mut other = connect(&emulated, Port::Bluetooth).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    let frequency = Frequency::new(145_000_000)?;
    radio.set_frequency(Band::A, frequency).await?;
    let mut findings = Findings::default();
    let long = Duration::from_secs(60);
    for milliseconds in [1, 5, 10, 20, 50, 100, 2_000] {
        let what = format!("dropped after {milliseconds} ms");
        let limit = Duration::from_millis(milliseconds);
        let sent = tokio::time::timeout(limit, radio.transmit_for(Band::A, long)).await;
        findings.holds(sent.is_err(), format!("{what}: {sent:?}"));
        findings.equal(&what, radio.get_frequency(Band::A).await, &frequency);
        findings.equal(&what, transmits(&mut other).await, &false);
    }

    // A program that was stopped cannot do that. The next one can.
    let limit = Duration::from_millis(100);
    let sent = tokio::time::timeout(limit, radio.transmit_for(Band::A, long)).await;
    findings.holds(sent.is_err(), "it is still in progress");
    drop(radio);
    findings.equal("stopped", transmits(&mut other).await, &true);
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.receive().await?;
    findings.equal("the next one", transmits(&mut other).await, &false);
    findings.conclude()
}

/// With one band shown, the radio takes the hidden band as PTT band, and a `TX`
/// would end all answers. The library sends none.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn only_a_ptt_band_that_is_shown_transmits() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    for band in [Band::A, Band::B] {
        let frequency = Frequency::new(145_000_000)?;
        radio.set_frequency(band, frequency).await?;
    }
    let wrong = radio.transmit_for(Band::B, SHORT).await;
    assert!(
        matches!(
            wrong,
            Err(Error::NotPttBand {
                band: Band::B,
                ptt: Band::A
            })
        ),
        "{wrong:?}"
    );
    assert!(!transmits(&mut radio).await?, "band A is silent");

    radio.set_band_display(BandDisplay::Single).await?;
    let taken = radio.send_cat_line(&CatLine::new("BC 0,1")?).await?;
    let hidden = BandControl {
        control: Band::A,
        ptt: Band::B,
    };
    assert_eq!(taken, Response::BandControl(hidden), "the radio takes it");
    let refused = radio.transmit_for(Band::B, SHORT).await;
    assert!(
        matches!(refused, Err(Error::PttBandHidden { ptt: Band::B })),
        "{refused:?}"
    );
    let _identity = radio.identify().await?;

    radio.set_band_display(BandDisplay::Dual).await?;
    radio.set_band_control(hidden).await?;
    radio.transmit_for(Band::B, SHORT).await?;
    assert!(!transmits(&mut radio).await?, "it receives");
    Ok(())
}

/// Store a repeater, which DR needs.
pub(crate) async fn store_a_repeater(emulated: &EmulatedRadio) -> TestResult {
    let before = read_memory(emulated).await?;
    let mut after = before.clone();
    let repeaters = vec![repeater("Newington", "W1AW   C", 145_250_000)?];
    RepeaterList::from_records(RepeaterListKind::Repeater, repeaters)?.store(&mut after)?;
    let _memory = write_memory(emulated, &before.replacements(&after)?).await?;
    Ok(())
}

/// In DV and DR the radio transmits only with a callsign, and answers `RX` when
/// its signal processor has ended the call.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_transmission_in_dv_or_dr_ends() -> TestResult {
    let emulated = switch_on()?;
    store_a_repeater(&emulated).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    radio
        .set_operating_mode(Band::A, SelectableMode::Dv)
        .await?;
    let mut findings = Findings::default();
    for has_callsign in [false, true] {
        if has_callsign {
            for line in ["DC 1,N0CALL,", "DS 1"] {
                let answer = radio.send_cat_line(&CatLine::new(line)?).await?;
                assert!(!matches!(answer, Response::Rejected), "{line}: {answer:?}");
            }
        }
        for (tuning, mode) in [
            (TuningMode::Vfo, OperatingMode::Dv),
            (TuningMode::DStarRepeater, OperatingMode::Dr),
        ] {
            radio.set_tuning_mode(Band::A, tuning).await?;
            let what = format!("{mode:?}, with a callsign: {has_callsign}");
            findings.equal(&what, radio.get_operating_mode(Band::A).await, &mode);
            let started = Instant::now();
            let sent = radio.transmit_for(Band::A, SHORT).await;
            let took = started.elapsed();
            if has_callsign {
                let _done = findings.value(&what, sent);
                findings.holds(took < Duration::from_secs(1), format!("{what}: {took:?}"));
            } else {
                findings.holds(is_refused(&sent), format!("{what}: {sent:?}"));
            }
            findings.equal(&what, transmits(&mut radio).await, &false);
        }
    }
    findings.conclude()
}

/// Turn Terminal Mode on at the panel's USB port, in programming mode.
pub(crate) async fn terminal_mode() -> Result<EmulatedRadio, Failure> {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let before = session
        .read_regions(&regions::menu_regions(), |_progress| async {})
        .await?;
    let mut after = before.clone();
    for (id, choice) in [
        (MenuFieldId::RADIO_DV_GATEWAY_INTERFACE, "1"),
        (MenuFieldId::DV_DV_GATEWAY_MODE_DV_GATEWAY, "2"),
    ] {
        let field = id.field();
        let choice = field.parse_value(choice)?;
        after.set_field(
            &field.descriptor,
            Some(Profile::PmOff),
            choice.as_field_value(),
        )?;
    }
    let pages = before.replacements(&after)?;
    let _report = session
        .compare_exchange_pages(&pages, |_page| async { Ok(()) }, |_progress| async {})
        .await?;
    session.exit().await?;
    drop(radio);
    tokio::time::sleep(Duration::from_secs(1)).await;
    Ok(emulated)
}

/// A program that connects to the port of Terminal Mode learns that. The modem
/// goes on.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_port_of_a_modem_is_named() -> TestResult {
    let emulated = terminal_mode().await?;
    let mut tm_d750 = find_radio(&emulated).await?;
    for attempt in 1..=2 {
        let Err(error) = tm_d750.connect().await else {
            return Err("the port takes commands".into());
        };
        assert!(
            matches!(
                error.failure(),
                tm_d750::Failure::Radio(Error::ModemOnThisPort)
            ),
            "attempt {attempt}: {error}"
        );
        let mut modem = emulated.connect(Port::PanelUsb).await?;
        modem.write(&[0xE0, 0x03, 0x00]).await?;
        let version = received(&mut modem).await?;
        assert!(
            version.ends_with(b"TM-D750 RTM1.00"),
            "attempt {attempt}: {}",
            version.escape_ascii()
        );
    }
    let mut other = connect(&emulated, Port::Bluetooth).await?;
    let _status = other.read_status().await?;
    Ok(())
}

/// A computer with a port that was opened before.
#[derive(Debug)]
struct OpenPort {
    candidate: SerialCandidate,
    connection: Option<Connection>,
}

impl ControlHost for OpenPort {
    type Connection = Connection;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        Ok(vec![self.candidate.clone()])
    }

    fn open(
        &mut self,
        endpoint: &Endpoint,
        _baud: NonZeroU32,
    ) -> impl Future<Output = Result<Connection, TransportError>> + Send {
        let connection = self.connection.take();
        std::future::ready(connection.ok_or_else(|| TransportError::Open {
            path: endpoint.name().to_owned(),
            source: io::ErrorKind::NotFound.into(),
        }))
    }

    fn now(&self) -> Duration {
        Duration::ZERO
    }
}

/// While a program reads the memory at one port, the radio answers nothing at
/// the other one. What the library sends there to find out why does no harm.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_silent_port_is_explained_and_disturbs_no_session() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::Bluetooth).await?;
    let connection = emulated.connect(Port::PanelUsb).await?;
    let candidates = emulated.host().enumerate()?;
    let candidate = candidates.into_iter().next().ok_or("no port")?;
    let mut tm_d750 = TmD750::find_with(OpenPort {
        candidate,
        connection: Some(connection),
    })?;

    let page = regions::writable_page_for(Address::new(0x1_2000)?).ok_or("no such page")?;
    let mut session = radio.enter_mcp().await?;
    let before = session.read_page(page).await?;
    // The session lasts longer than the attempt to connect.
    let reading = async {
        for _ in 0..100 {
            assert_eq!(session.read_page(page).await?, before, "meanwhile");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok::<_, Failure>(Instant::now())
    };
    let connecting = async { (tm_d750.connect().await, Instant::now()) };
    let (read_until, (connected, connected_at)) = tokio::join!(reading, connecting);
    assert!(connected_at < read_until?, "it ended during the session");
    let Err(error) = connected else {
        return Err("the port takes commands".into());
    };
    assert!(
        matches!(error.failure(), tm_d750::Failure::Radio(Error::Silent)),
        "{error}"
    );
    session.exit().await?;
    Ok(())
}
