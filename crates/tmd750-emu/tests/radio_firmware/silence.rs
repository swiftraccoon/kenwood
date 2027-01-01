//! Commands after which the radio answers nothing more, at any port, until it
//! is switched off. The first tests show that with lines that a program sends
//! by itself. The others show that the library keeps the radio from it.

use std::time::Duration;

use kenwood_tmd750::types::{
    Band, BandControl, BandDisplay, Frequency, MemoryChannelAddress, SelectableTncMode, StepCount,
    StepDirection, TuningMode,
};
use kenwood_tmd750::{Error, Radio, Setting};
use kenwood_transport::Transport;
use tmd750_emu::radio::{Connection, EmulatedRadio, Key, Port};
use tokio::time::{Instant, sleep, timeout};

use super::engine::ON_BAND_A;
use super::settings::prepared_radio;
use super::support::{
    Failure, Findings, TestResult, change_settings, connect, received, switch_off_and_on, switch_on,
};
use crate::checks::tuning::fm;

/// The answer to `ID`.
const ALIVE: &[u8] = b"ID TM-D750\r";

/// What `ME` stores for a frequency of nine digits.
fn record(hz: u32) -> String {
    format!("0{hz},0000600000,0,0,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0")
}

/// Send a line, and return what the port sends within a fifth of a second.
async fn ask(connection: &mut Connection, line: &str) -> Result<Vec<u8>, Failure> {
    connection.write(format!("{line}\r").as_bytes()).await?;
    received(connection).await
}

/// Send a line, and return the one that the radio answers.
pub(crate) async fn answer(connection: &mut Connection, line: &str) -> Result<String, Failure> {
    connection.write(format!("{line}\r").as_bytes()).await?;
    let mut answer = Vec::new();
    let mut buffer = [0; 256];
    while !answer.ends_with(b"\r") {
        let read = timeout(Duration::from_secs(1), connection.read(&mut buffer));
        let length = read.await.map_err(|_late| format!("{line}: no answer"))??;
        answer.extend(buffer.iter().take(length));
    }
    Ok(String::from_utf8(answer)?.trim_end().to_owned())
}

/// Check that the radio takes each line.
pub(crate) async fn expect_echoes(connection: &mut Connection, lines: &[&str]) -> TestResult {
    for line in lines {
        let answer = ask(connection, line).await?.escape_ascii().to_string();
        assert_eq!(answer, format!("{line}\\r"), "the radio takes the line");
    }
    Ok(())
}

/// Band A is on channel 21 and hidden, and the channel is erased.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn to_erase_the_channel_of_a_hidden_band_ends_all_answers() -> TestResult {
    let emulated = switch_on()?;
    let mut usb = emulated.connect(Port::PanelUsb).await?;
    let mut bluetooth = emulated.connect(Port::Bluetooth).await?;
    let channel = format!("ME 021,{}", record(145_000_000));
    expect_echoes(
        &mut usb,
        &[&channel, "VM 0,1", "MR 0,021", "BC 1,1", "DL 1"],
    )
    .await?;
    assert_eq!(ask(&mut usb, "ME 021,").await?, b"");
    assert_eq!(ask(&mut usb, "ID").await?, b"");
    assert_eq!(ask(&mut bluetooth, "ID").await?, b"");
    drop((usb, bluetooth));

    let emulated = switch_off_and_on(emulated)?;
    let mut usb = emulated.connect(Port::PanelUsb).await?;
    assert_eq!(ask(&mut usb, "ID").await?, ALIVE);
    Ok(())
}

/// The PTT band is hidden, and the radio names the other one, on which it has
/// sent a beacon since.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn to_transmit_on_a_hidden_band_ends_all_answers() -> TestResult {
    for (shown, hidden) in [(0, 1), (1, 0)] {
        let emulated = switch_on()?;
        let changes = [
            Setting::AprsMyCallsign.to("N0CALL-7")?,
            Setting::MyPosition.to("My Position 1")?,
            Setting::AprsBeaconMethod.to("Manual")?,
        ];
        change_settings(&emulated, changes).await?;
        let mut usb = emulated.connect(Port::PanelUsb).await?;
        let mut bluetooth = emulated.connect(Port::Bluetooth).await?;
        let roles = [
            format!("BC {hidden},{hidden}"),
            format!("BC {shown},{hidden}"),
        ];
        let tnc = format!("TN 1,{shown}");
        expect_echoes(&mut usb, &[&roles[0], &roles[1], &tnc, "BE"]).await?;
        sleep(Duration::from_secs(3)).await;
        expect_echoes(&mut usb, &["DL 1"]).await?;
        let named = format!("BC {shown},{shown}\r");
        assert_eq!(ask(&mut usb, "BC").await?, named.as_bytes(), "it is wrong");

        assert_eq!(ask(&mut usb, "TX").await?, b"");
        assert_eq!(ask(&mut usb, "ID").await?, b"");
        assert_eq!(ask(&mut bluetooth, "ID").await?, b"");
        drop((usb, bluetooth));

        let emulated = switch_off_and_on(emulated)?;
        let mut usb = emulated.connect(Port::PanelUsb).await?;
        assert_eq!(ask(&mut usb, "ID").await?, ALIVE);
    }
    Ok(())
}

/// Band A is on channel 21, which gets a frequency that only band B receives.
/// The radio refuses that and keeps it all the same. The next change of another
/// channel ends the answers.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_channel_that_its_band_does_not_receive_ends_all_answers_later() -> TestResult {
    let emulated = switch_on()?;
    let mut usb = emulated.connect(Port::PanelUsb).await?;
    let good = record(145_000_000);
    let bad = format!("ME 021,{}", record(300_000_000));
    let channel = format!("ME 021,{good}");
    expect_echoes(&mut usb, &[&channel, "VM 0,1", "MR 0,021"]).await?;
    assert_eq!(ask(&mut usb, &bad).await?, b"N\r");
    assert_eq!(ask(&mut usb, "ID").await?, ALIVE);
    assert_eq!(ask(&mut usb, &format!("ME 030,{good}")).await?, b"");
    assert_eq!(ask(&mut usb, "ID").await?, b"");
    drop(usb);

    let emulated = switch_off_and_on(emulated)?;
    let mut usb = emulated.connect(Port::PanelUsb).await?;
    let kept = ask(&mut usb, "ME 021").await?;
    assert_eq!(
        kept.escape_ascii().to_string(),
        format!("{bad}\\r"),
        "it was stored"
    );
    Ok(())
}

/// A band that is on a channel takes the frequencies that it receives for the
/// library, and no other.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_channel_takes_what_its_band_receives() -> TestResult {
    let mut findings = Findings::default();
    let good = format!("ME 021,{}", record(145_000_000));
    for band in [Band::A, Band::B] {
        let emulated = switch_on()?;
        let mut usb = emulated.connect(Port::PanelUsb).await?;
        let number = u8::from(band);
        let mode = format!("VM {number},1");
        let recall = format!("MR {number},021");
        expect_echoes(&mut usb, &[&good, &mode, &recall]).await?;
        for hz in (108_000_000..524_000_000).step_by(2_000_000) {
            for hz in [hz, hz + 1_995_000] {
                let line = format!("ME 021,{}", record(hz));
                let reply = answer(&mut usb, &line).await?;
                let is_received = band.receives(Frequency::new(hz)?);
                let expected = if is_received { &line } else { "N" };
                findings.holds(reply == expected, format!("band {band}, {line}: {reply}"));
                if reply == "N" {
                    // What was refused is stored. This puts an end to that.
                    let reply = answer(&mut usb, &good).await?;
                    findings.holds(reply == good, format!("band {band}: {reply}"));
                }
            }
        }
    }
    findings.conclude()
}

/// A scan of the channels ends with the first change of one, and can end on
/// that very channel.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_channel_changes_during_a_scan_of_the_channels() -> TestResult {
    let (emulated, mut radio) = tuned().await?;
    let mut findings = Findings::default();
    let mut in_use = 0;
    let numbers = 20..24_u16;
    let hz = |number| 145_000_000 + 100_000 * u32::from(number);
    for ms in (0..200).step_by(10) {
        for number in numbers.clone() {
            let channel = MemoryChannelAddress::regular(number)?;
            let _kept = radio.write_memory_channel(channel, fm(hz(number))?).await?;
        }
        emulated
            .hold_key(Key::Memory, Duration::from_millis(1_500))
            .await?;
        sleep(Duration::from_millis(500 + ms)).await;
        let channel = MemoryChannelAddress::regular(21)?;
        let what = format!("{ms} ms");
        let write = radio.write_memory_channel(channel, fm(300_000_000)?);
        match write.await {
            Err(Error::ChannelInUse { .. }) => in_use += 1,
            changed => drop(findings.value(&what, changed)),
        }
        let _done = findings.value(&what, radio.clear_memory_channel(channel).await);
        let _identity = findings.value(&what, radio.identify().await);
        radio.set_tuning_mode(Band::A, TuningMode::Vfo).await?;
    }
    println!("the scan has ended on the channel {in_use} times");
    findings.conclude()
}

/// Each of these comes 10 ms after a click of the tuning dial.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_click_of_the_dial_before_a_command_ends_all_answers() -> TestResult {
    for line in ["TX", "TN 1,0", "ME 025,"] {
        let emulated = switch_on()?;
        let mut usb = emulated.connect(Port::PanelUsb).await?;
        assert_eq!(ask(&mut usb, "ID").await?, ALIVE);
        emulated.turn_dial(StepDirection::Up, StepCount::ONE)?;
        sleep(Duration::from_millis(10)).await;
        assert_eq!(ask(&mut usb, line).await?, b"", "{line}");
        assert_eq!(ask(&mut usb, "ID").await?, b"", "{line}");
    }
    Ok(())
}

/// In Direct Mode a call on band A goes to the network, to which this radio has
/// no connection.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_of_direct_mode_without_a_connection_ends_all_answers() -> TestResult {
    let emulated = switch_on()?;
    let changes = [
        Setting::DvGatewayMyCallsign1.to("K1ZZ")?,
        Setting::DvGatewayMode.to("Direct Mode")?,
    ];
    change_settings(&emulated, changes).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    let refused = radio.transmit(Band::A).await;
    assert!(
        matches!(refused, Err(Error::DirectModeNeedsPtt)),
        "{refused:?}"
    );
    let _identity = radio.identify().await?;
    drop(radio);

    let mut usb = emulated.connect(Port::PanelUsb).await?;
    let mut bluetooth = emulated.connect(Port::Bluetooth).await?;
    assert_eq!(ask(&mut bluetooth, "ID").await?, ALIVE);
    assert_eq!(ask(&mut usb, "TX").await?, b"");
    assert_eq!(ask(&mut usb, "ID").await?, b"");
    assert_eq!(ask(&mut bluetooth, "ID").await?, b"");
    drop((usb, bluetooth));

    let emulated = switch_off_and_on(emulated)?;
    let mut usb = emulated.connect(Port::PanelUsb).await?;
    assert_eq!(ask(&mut usb, "ID").await?, ALIVE);
    Ok(())
}

/// Send a line, and after each answer the one that undoes it, with a growing
/// pause between them. Returns how many times the radio has answered when it
/// stops, and `None` when it still does after `rounds`.
async fn rounds_until_silence(
    connection: &mut Connection,
    [line, undo]: [&str; 2],
    rounds: u64,
) -> Result<Option<u64>, Failure> {
    for round in 0..rounds {
        sleep(Duration::from_millis(round % 200)).await;
        if answer(connection, line).await.is_err() {
            return Ok(Some(round));
        }
        let _undone = answer(connection, undo).await?;
    }
    Ok(None)
}

/// With WX Alert on, the radio leaves the frequency of band B for a moment
/// again and again, to listen to a weather channel. No reply tells about that
/// moment. Each of these commands can end all answers then, when band B is the
/// control band. With band A as the control band none does, and band B can
/// still transmit.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_command_during_a_watch_of_band_b_can_end_all_answers() -> TestResult {
    let channel = format!("ME 025,{}", record(145_000_000));
    for lines in [["TX", "RX"], ["TN 1,0", "TN 0,0"], ["ME 025,", &channel]] {
        let [line, _undo] = lines;
        let emulated = switch_on()?;
        change_settings(&emulated, [Setting::WxAlert.to("On")?]).await?;
        let mut usb = emulated.connect(Port::PanelUsb).await?;
        expect_echoes(&mut usb, &[&channel, "BC 0,1"]).await?;
        let with_a = rounds_until_silence(&mut usb, lines, 200).await?;
        assert_eq!(with_a, None, "{line} with band A as the control band");

        expect_echoes(&mut usb, &["BC 1,1"]).await?;
        let with_b = rounds_until_silence(&mut usb, lines, 400).await?;
        let rounds = with_b.ok_or_else(|| format!("{line} is always answered"))?;
        println!("{line}: no answer after {rounds} rounds");
        assert_eq!(ask(&mut usb, "ID").await?, b"", "{line}");
        drop(usb);

        let emulated = switch_off_and_on(emulated)?;
        let mut usb = emulated.connect(Port::PanelUsb).await?;
        assert_eq!(ask(&mut usb, "ID").await?, ALIVE, "{line}");
    }
    Ok(())
}

/// The library makes band A the control band while the radio transmits. So it
/// goes on answering with WX Alert or Priority Scan on.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn no_transmission_ends_the_answers_during_a_watch() -> TestResult {
    let mut findings = Findings::default();
    for setting in [Setting::WxAlert, Setting::PriorityScan] {
        for display in [BandDisplay::Dual, BandDisplay::Single] {
            let (emulated, _settings) = prepared_radio().await?;
            change_settings(&emulated, [setting.to("On")?]).await?;
            let mut radio = connect(&emulated, Port::PanelUsb).await?;
            for (band, hz) in [(Band::A, 144_390_000), (Band::B, 440_500_000)] {
                radio.set_frequency(band, Frequency::new(hz)?).await?;
            }
            let roles = BandControl {
                control: Band::B,
                ptt: Band::B,
            };
            radio.set_band_control(roles).await?;
            radio.set_band_display(display).await?;
            for round in 0..60 {
                let is_dual = display == BandDisplay::Dual;
                let band = if is_dual && round % 2 == 1 {
                    Band::A
                } else {
                    Band::B
                };
                let what = format!("{setting}, {display}, round {round}, band {band}");
                sleep(Duration::from_millis(round * 37 % 211)).await;
                let time = Duration::from_millis(100);
                let sent = radio.transmit_for(band, time).await;
                if findings.value(&what, sent).is_none() {
                    break;
                }
                let bands = emulated.take_transmissions()?;
                let bands: Vec<_> = bands.iter().map(|sent| sent.band).collect();
                findings.holds(bands == [band], format!("{what}: {bands:?}"));
                let control = radio.get_band_control().await.map(|roles| roles.control);
                findings.equal(&what, control, &Band::B);
            }
            findings.equal(setting, radio.get_band_display().await, &display);
        }
    }
    findings.conclude()
}

/// A click up to 16 ms after a command does it as well, when it meets the radio
/// at the wrong moment.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_click_of_the_dial_after_a_command_can_end_all_answers() -> TestResult {
    let channel = format!("ME 025,{}", record(145_000_000));
    for line in ["TX", "TN 1,0", "RA 0,1", "ME 025,"] {
        let emulated = switch_on()?;
        let mut usb = emulated.connect(Port::PanelUsb).await?;
        let mut answers = true;
        for later in (0..=16_000).step_by(250).map(Duration::from_micros) {
            for prepared in ["RX", "TN 0,0", "RA 0,0", &channel] {
                let _answer = ask(&mut usb, prepared).await?;
            }
            usb.write(format!("{line}\r").as_bytes()).await?;
            sleep(later).await;
            emulated.turn_dial(StepDirection::Up, StepCount::ONE)?;
            let _answer = received(&mut usb).await?;
            answers = ask(&mut usb, "ID").await? == ALIVE;
            if !answers {
                println!("{line}: no answer after a click {later:?} later");
                break;
            }
        }
        assert!(!answers, "{line}");
    }
    Ok(())
}

/// What a program does while someone tunes the radio.
#[derive(Debug, Clone, Copy)]
enum Act {
    Transmit(Band),
    StartAprs,
    Attenuate,
    EraseChannel,
}

impl Act {
    const ALL: [Self; 5] = [
        Self::Transmit(Band::A),
        Self::Transmit(Band::B),
        Self::StartAprs,
        Self::Attenuate,
        Self::EraseChannel,
    ];

    async fn run(self, radio: &mut Radio<Connection>) -> TestResult {
        match self {
            Self::Transmit(band) => {
                let time = Duration::from_millis(100);
                radio.transmit_for(band, time).await?;
            }
            Self::StartAprs => {
                let mode = SelectableTncMode::Aprs;
                radio.set_tnc_mode(mode, Band::A).await?;
            }
            Self::Attenuate => {
                let is_on = radio.get_attenuator(Band::A).await?;
                radio.set_attenuator(Band::A, !is_on).await?;
            }
            Self::EraseChannel => {
                let channel = MemoryChannelAddress::regular(25)?;
                radio.clear_memory_channel(channel).await?;
            }
        }
        Ok(())
    }
}

/// A radio with band A on 145 MHz, and the same frequency in channel 0, to
/// which `[MR]` goes.
async fn tuned() -> Result<(EmulatedRadio, Radio<Connection>), Failure> {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_band_control(ON_BAND_A).await?;
    let tuning = fm(145_000_000)?;
    let first = MemoryChannelAddress::regular(0)?;
    let _kept = radio.write_memory_channel(first, tuning).await?;
    let _tuned = radio.tune(Band::A, &tuning).await?;
    Ok((emulated, radio))
}

/// Someone turns the dial, presses a key, or steps with another program just
/// before the call.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn someone_may_tune_the_radio_before_every_call() -> TestResult {
    let (emulated, mut radio) = tuned().await?;
    let mut other = emulated.connect(Port::Bluetooth).await?;
    let mut findings = Findings::default();
    for act in Act::ALL {
        for wait in (0..80).step_by(8) {
            for event in ["a click", "5 clicks", "[MR]", "UP 100"] {
                let what = format!("{act:?} {wait} ms after {event}");
                radio
                    .set_frequency(Band::A, Frequency::new(145_000_000)?)
                    .await?;
                sleep(Duration::from_millis(100)).await;
                match event {
                    "a click" => emulated.turn_dial(StepDirection::Up, StepCount::ONE)?,
                    "5 clicks" => emulated.turn_dial(StepDirection::Down, StepCount::new(5)?)?,
                    "[MR]" => {
                        let time = Duration::from_millis(5);
                        emulated.hold_key(Key::Memory, time).await?;
                    }
                    _ => other.write(b"UP 100\r").await?,
                }
                sleep(Duration::from_millis(wait)).await;
                let _done = findings.value(what, act.run(&mut radio).await);
            }
        }
    }
    findings.conclude()
}

/// Someone goes on turning the dial. The call waits for the end.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_waits_until_the_dial_is_at_rest() -> TestResult {
    let (emulated, mut radio) = tuned().await?;
    let mut findings = Findings::default();
    for act in Act::ALL {
        let started = Instant::now();
        let turned = async {
            for _ in 0..12 {
                emulated.turn_dial(StepDirection::Up, StepCount::ONE)?;
                sleep(Duration::from_millis(50)).await;
            }
            Ok::<_, Failure>(started.elapsed())
        };
        let (turned, done) = tokio::join!(turned, act.run(&mut radio));
        let _done = findings.value(format!("{act:?}"), done);
        let (turned, took) = (turned?, started.elapsed());
        findings.holds(took > turned, format!("{act:?}: {took:?}, {turned:?}"));
    }
    findings.conclude()
}
