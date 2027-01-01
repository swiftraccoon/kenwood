//! A program that sets the volume at one port, while another one uses the radio
//! at the other port. The radio then carries out a command twice, puts it aside
//! until the next one comes, or loses it.
//!
//! When the program sets the volume again before the radio has answered, about
//! one of 700 changes from the other port silences the radio at every port. No
//! reading does that, nor `RX`, nor a change after a single one of the volume.

use std::time::Duration;

use kenwood_tmd750::protocol::mcp::{ENTER, regions};
use kenwood_tmd750::types::{
    Address, AprsCallsign, Band, BeaconMethod, CurrentMemorySelector, Frequency,
    MemoryChannelAddress, SelectableMode, SelectableTncMode, SquelchLevel, TuningMode, VolumeLevel,
};
use kenwood_tmd750::{Error, Radio, Setting};
use kenwood_transport::{Transport, TransportError};
use tmd750_emu::radio::{Connection, Direction, EmulatedRadio, Fault, Port};
use tokio::time::sleep;

use super::engine::{ON_BAND_A, SHORT, step_up, transmits};
use super::support::{
    Failure, Findings, TestResult, change_settings, connect, received, switch_on,
};
use crate::checks::tuning::fm;

/// Let the other program set the volume of band A so often, a millisecond
/// apart. Return after this time.
async fn set_volume(other: &mut Connection, times: usize, wait: Duration) -> TestResult {
    for time in 0..times {
        if time > 0 {
            sleep(Duration::from_millis(1)).await;
        }
        other.write(b"AG 0,050\r").await?;
    }
    sleep(wait).await;
    Ok(())
}

/// A radio with a program at each of two ports.
struct TwoPrograms {
    radio: Radio<Connection>,
    other: Connection,
    channel: MemoryChannelAddress,
    _emulated: EmulatedRadio,
}

impl TwoPrograms {
    async fn start() -> Result<Self, Failure> {
        let emulated = switch_on()?;
        let other = emulated.connect(Port::Bluetooth).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        radio.set_band_control(ON_BAND_A).await?;
        let channel = MemoryChannelAddress::regular(21)?;
        let _kept = radio
            .write_memory_channel(channel, fm(145_100_000)?)
            .await?;
        Ok(Self {
            radio,
            other,
            channel,
            _emulated: emulated,
        })
    }

    /// Whether the radio does not answer the other program any more.
    async fn is_silent(&mut self) -> Result<bool, Failure> {
        let _volumes = received(&mut self.other).await?;
        // The radio can put one line aside until the next one comes.
        for _ in 0..2 {
            self.other.write(b"ID\r").await?;
            if !received(&mut self.other).await?.is_empty() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Send some commands, each so long after the other program has set the volume
    /// so often. Returns the frequency after a step from this one, the channel
    /// after its recall, and the squelch level.
    async fn change_after_the_volume(
        &mut self,
        (times, wait): (usize, Duration),
        level: SquelchLevel,
        frequency: Frequency,
    ) -> Result<(Frequency, Option<CurrentMemorySelector>, SquelchLevel), Failure> {
        let Self { radio, other, .. } = self;
        set_volume(other, times, wait).await?;
        radio.set_squelch(Band::A, level).await?;
        set_volume(other, times, wait).await?;
        radio.set_frequency(Band::A, frequency).await?;
        set_volume(other, times, wait).await?;
        let stepped = step_up(radio).await?;
        set_volume(other, times, wait).await?;
        radio
            .set_operating_mode(Band::A, SelectableMode::Nfm)
            .await?;
        set_volume(other, times, wait).await?;
        radio.recall_channel(Band::A, self.channel).await?;
        set_volume(other, times, wait).await?;
        let current = radio.get_current_channel(Band::A).await?;
        set_volume(other, times, wait).await?;
        radio.set_tuning_mode(Band::A, TuningMode::Vfo).await?;
        set_volume(other, times, wait).await?;
        Ok((stepped, current, radio.get_squelch(Band::A).await?))
    }
}

/// Each change is made once, whenever it comes. Only after several changes of
/// the volume at once, the radio can fall silent for good, for the other
/// program too.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_change_is_made_once_while_another_program_sets_the_volume() -> TestResult {
    let mut findings = Findings::default();
    let mut programs = TwoPrograms::start().await?;
    let recalled = Some(CurrentMemorySelector::Address(programs.channel));
    let mut silenced = 0;
    for (times, ms) in [1, 2]
        .into_iter()
        .flat_map(|n| (0..=18_u8).map(move |ms| (n, ms)))
    {
        let volumes = (times, Duration::from_millis(ms.into()));
        let level = SquelchLevel::new(ms % 10)?;
        let hz = 145_000_000 + 100_000 * u32::from(ms % 2);
        let left = programs
            .change_after_the_volume(volumes, level, Frequency::new(hz)?)
            .await;
        let has_failed = left.is_err();
        if has_failed && times > 1 && programs.is_silent().await? {
            silenced += 1;
        } else {
            let what = format!("{ms} ms after {times} changes of the volume");
            let right = (Frequency::new(hz + 5_000)?, recalled, level);
            findings.equal(what, left, &right);
        }
        if has_failed {
            programs = TwoPrograms::start().await?;
        }
    }
    findings.holds(silenced < 3, format!("{silenced} radios fell silent"));
    findings.conclude()
}

/// Between two commands of the other program the radio can lose the `ID` that
/// the library sends after the volume.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_volume_is_set_while_another_program_sends_commands() -> TestResult {
    let emulated = switch_on()?;
    let mut other = emulated.connect(Port::Bluetooth).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
    for first in (0..=12).step_by(2) {
        for second in (2..=20).step_by(2) {
            let disturb = async {
                sleep(Duration::from_millis(first)).await;
                other.write(b"FQ 1,0440000000\r").await?;
                sleep(Duration::from_millis(second)).await;
                other.write(b"ID\r").await
            };
            let level = VolumeLevel::new(if second % 4 == 0 { 20 } else { 40 })?;
            let (set, disturbed) = tokio::join!(radio.set_volume(Band::B, level), disturb);
            disturbed?;
            let what = format!("commands {first} ms after the volume and {second} ms later");
            let _done = findings.value(what, set);
        }
    }
    findings.conclude()
}

/// Whichever command of a transmission the volume disturbs, the radio does not
/// go on transmitting.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_transmission_ends_while_another_program_sets_the_volume() -> TestResult {
    let emulated = switch_on()?;
    let mut other = emulated.connect(Port::Bluetooth).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    radio
        .set_frequency(Band::A, Frequency::new(146_520_000)?)
        .await?;
    let mut findings = Findings::default();
    for times in [1, 2] {
        for ms in 0..=18 {
            let what = format!("RX {ms} ms after {times} changes of the volume");
            let stop = async {
                sleep(SHORT).await;
                let _set = set_volume(&mut other, times, Duration::from_millis(ms)).await;
            };
            let _done = findings.value(&what, radio.transmit_until(Band::A, stop).await);
            findings.equal(&what, transmits(&mut radio).await, &false);
        }
        for ms in (0..80).step_by(2) {
            let what = format!("{times} changes of the volume {ms} ms after the call");
            let disturb = async {
                sleep(Duration::from_millis(ms)).await;
                set_volume(&mut other, times, Duration::ZERO).await
            };
            let (sent, disturbed) = tokio::join!(radio.transmit_for(Band::A, SHORT), disturb);
            disturbed?;
            // The answer to `TX` can come out at the other port.
            let is_ended = matches!(sent, Ok(()) | Err(Error::Timeout { .. }));
            findings.holds(is_ended, format!("{what}: {sent:?}"));
            findings.equal(&what, transmits(&mut radio).await, &false);
        }
    }
    findings.conclude()
}

/// The radio would transmit the beacon twice. After several changes at once it
/// can lose the command, and then the library does not say that it took it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn one_beacon_goes_out_after_another_program_set_the_volume() -> TestResult {
    let emulated = switch_on()?;
    change_settings(&emulated, [Setting::MyPosition.to("My Position 1")?]).await?;
    let mut other = emulated.connect(Port::Bluetooth).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio
        .set_aprs_callsign(&AprsCallsign::new("N0CALL-7")?)
        .await?;
    radio.set_beacon_method(BeaconMethod::Manual).await?;
    radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;
    let mut findings = Findings::default();
    for times in [1, 2] {
        for ms in [0, 1, 2, 5, 12, 50] {
            set_volume(&mut other, times, Duration::from_millis(ms)).await?;
            let result = radio.send_aprs_beacon().await;
            sleep(Duration::from_secs(8)).await;
            let sent = emulated.take_sent_packets()?.len();
            let is_right = match &result {
                Ok(()) => sent == 1,
                Err(Error::Timeout { .. }) => times > 1 && sent <= 1,
                Err(_) => false,
            };
            let what = format!("{ms} ms after {times} changes of the volume");
            findings.holds(is_right, format!("{what}: {result:?}, {sent} beacons"));
        }
    }
    findings.conclude()
}

/// After two changes at once the radio enters programming mode only when the
/// next command comes, and answers that first.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_begins_after_another_program_set_the_volume() -> TestResult {
    let page = regions::writable_page_for(Address::new(0x1_2000)?).ok_or("no such page")?;
    let mut findings = Findings::default();
    for ms in (0..10).step_by(2) {
        let wait = Duration::from_millis(ms);
        for (times, before, after) in [(1, Duration::ZERO, wait), (2, wait, Duration::ZERO)] {
            let emulated = switch_on()?;
            let mut other = emulated.connect(Port::Bluetooth).await?;
            let mut radio = connect(&emulated, Port::PanelUsb).await?;
            sleep(before).await;
            set_volume(&mut other, times, after).await?;
            let what = format!("{before:?}, {times} changes of the volume, {after:?}");
            if let Some(mut session) = findings.value(&what, radio.enter_mcp().await) {
                let _page = findings.value(&what, session.read_page(page).await);
                let _ended = findings.value(&what, session.exit().await);
            }
        }
    }
    findings.conclude()
}

/// The radio can send its answer to the line of the other program to this port,
/// before it enters programming mode, and the reply to the entry to the other
/// port. When that line comes after the entry, the entry is late, because a
/// real radio takes longer for it than the emulated one.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_begins_while_another_program_sends_a_line() -> TestResult {
    const LATE: Duration = Duration::from_millis(600);

    let page = regions::writable_page_for(Address::new(0x1_2000)?).ok_or("no such page")?;
    let mut findings = Findings::default();
    // The first one is not understood, and the second one not available.
    for line in [&b"\0ID\r"[..], b"AI\r"] {
        for ms in 0..=12 {
            let wait = Duration::from_millis(ms);
            for is_first in [true, false] {
                let emulated = switch_on()?;
                let mut other = emulated.connect(Port::Bluetooth).await?;
                let mut radio = connect(&emulated, Port::PanelUsb).await?;
                if is_first {
                    other.write(line).await?;
                    sleep(wait).await;
                } else {
                    let entry = Fault::late(Direction::ToRadio, LATE).starting_with(ENTER);
                    emulated.add_fault(entry)?;
                }
                let send_later = async {
                    if !is_first {
                        sleep(LATE + wait).await;
                        other.write(line).await?;
                    }
                    Ok::<(), TransportError>(())
                };
                let (entered, sent) = tokio::join!(radio.enter_mcp(), send_later);
                sent?;
                let order = if is_first { "before" } else { "after" };
                let what = format!("{} {ms} ms {order} the entry", line.escape_ascii());
                if let Some(mut session) = findings.value(&what, entered) {
                    let _page = findings.value(&what, session.read_page(page).await);
                    let _ended = findings.value(&what, session.exit().await);
                }
            }
        }
    }
    findings.conclude()
}
