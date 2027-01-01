//! D-STAR calls with data in place of voice: what the radio does with the port
//! of Menu 985 while `DV Data Mode` is on, and [`TmD750::run_dstar_data`].

use std::path::Path;
use std::pin::pin;
use std::time::Duration;

use dstar_gateway_core::{Callsign, DstarHeader, HeaderFlag, HeaderFlags, Suffix};
use kenwood_tmd750::radio::dstar_data::{CHANNEL_LIMIT, DataSession, MAX_CALL_BYTES};
use kenwood_tmd750::types::SelectableMode::{Dv, Fm};
use kenwood_tmd750::types::{
    BandControl, BandDisplay, DstarCallsignEntry, DstarCallsignText, DvGatewayMode, Frequency,
    GpsSettings, SelectableTncMode, SquelchLevel, TncMode, TuningMode, UrCallsign,
};
use kenwood_tmd750::{Band, Change, Error, Radio, Setting, TmD750};
use kenwood_transport::Transport;
use tmd750_emu::radio::{DataCall, EmulatedRadio, Port, SentCall};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use super::aprs_settings::Vehicle;
use super::engine::{band_scans, is_refused, start_scan};
use super::one_call::BothPorts;
use super::ptt::State;
use super::silence::{answer, expect_echoes};
use super::support::{
    Failure, Findings, Numbered, PORTS_VANISH, TestResult, change_settings, connect, differences,
    find_radio, gps_receiver, packet, read_memory, received, switch_on,
};
use crate::checks::commands::BANDS;
use crate::checks::dstar;
use crate::checks::lists::set_repeaters;

/// What this radio sends begins with it.
const FROM_W1AW: DstarHeader = simplex(
    Callsign::from_wire_bytes(*b"W1AW    "),
    Suffix::from_wire_bytes(*b"D750"),
);
/// What another station sends begins with it.
const FROM_N0CALL: DstarHeader = simplex(
    Callsign::from_wire_bytes(*b"N0CALL  "),
    Suffix::from_wire_bytes(*b"TEST"),
);

/// The header of a call to everybody without a repeater.
const fn simplex(my_call: Callsign, my_suffix: Suffix) -> DstarHeader {
    DstarHeader {
        flags: HeaderFlags::NONE,
        rpt2: Callsign::from_wire_bytes(*b"DIRECT  "),
        rpt1: Callsign::from_wire_bytes(*b"DIRECT  "),
        ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
        my_call,
        my_suffix,
    }
}

/// Switch on a radio, change its settings, set both bands to DV and give it the
/// callsign `W1AW`. All of these commands go to the port `commands`.
pub(crate) async fn dv_radio(
    changes: impl IntoIterator<Item = Change>,
    commands: Port,
) -> Result<EmulatedRadio, Failure> {
    let emulated = switch_on()?;
    change_settings(&emulated, changes).await?;
    // The call has not waited if the port of the panel takes no commands now.
    sleep(PORTS_VANISH).await;
    let mut radio = connect(&emulated, commands).await?;
    let slot = radio.get_dstar_slot().await?;
    let callsign = DstarCallsignText {
        callsign: "W1AW".into(),
        memo: "D750".into(),
    };
    radio
        .set_dstar_callsign(&DstarCallsignEntry::new(slot, callsign)?)
        .await?;
    for band in BANDS {
        radio.set_operating_mode(band, Dv).await?;
    }
    Ok(emulated)
}

/// The changes that have a port of the radio carry the data.
pub(crate) fn data_at(port: &str) -> Result<[Change; 2], Failure> {
    let on = Setting::DvDataMode.to("On")?;
    Ok([
        Setting::DvInterface.to(port)?,
        on.allow_transmit().allow_disconnect(),
    ])
}

/// A call of this radio with these data.
fn call(data: &[u8]) -> SentCall {
    SentCall {
        header: FROM_W1AW,
        data: Some(data.to_vec()),
    }
}

/// Run a program in data mode, with the commands at the port of the main unit
/// and the data at that of the panel. Return the radio, and the calls that it
/// has sent from the beginning to the end.
async fn run(
    emulated: &EmulatedRadio,
    program: impl AsyncFnOnce(&mut DataSession<Numbered>) -> TestResult,
) -> Result<(TmD750<BothPorts>, Vec<SentCall>), Failure> {
    let files = tempfile::tempdir()?;
    let mut radio = BothPorts::main_unit_of(emulated).await?;
    let calls = run_with(&mut radio, emulated, files.path(), program).await?;
    Ok((radio, calls))
}

/// Do as [`run`] with a radio that a test has prepared. The files go into the
/// folder `files`.
async fn run_with(
    radio: &mut TmD750<BothPorts>,
    emulated: &EmulatedRadio,
    files: &Path,
    program: impl AsyncFnOnce(&mut DataSession<Numbered>) -> TestResult,
) -> Result<Vec<SentCall>, Failure> {
    let task = radio.run_dstar_data(files.join("before.d750"), program);
    let (ended, calls) = collect(|| emulated.take_sent_calls(), task).await?;
    ended?;
    Ok(calls)
}

/// Do something. Return what comes of it, and what `take` has given from the
/// beginning to the end. The radio forgets what it has sent when it starts
/// again, so this takes it every 50 ms.
async fn collect<R, S>(
    take: impl Fn() -> tmd750_emu::Result<Vec<S>>,
    task: impl Future<Output = R>,
) -> Result<(R, Vec<S>), Failure> {
    let mut sent = take()?;
    let mut task = pin!(task);
    loop {
        let ended = timeout(Duration::from_millis(50), &mut task).await;
        sent.extend(take()?);
        if let Ok(ended) = ended {
            return Ok((ended, sent));
        }
    }
}

/// What comes in from other stations, until nothing has come for a second.
async fn receive_all(data: &mut DataSession<Numbered>) -> Result<Vec<u8>, Failure> {
    let mut all = Vec::new();
    while let Ok(received) = timeout(Duration::from_secs(1), data.receive()).await {
        all.extend(received?);
    }
    Ok(all)
}

/// The radio sends what a computer writes in one call, byte for byte.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_from_a_computer_go_out_in_one_call() -> TestResult {
    let emulated = dv_radio(data_at("Bluetooth")?, Port::PanelUsb).await?;
    let mut port = emulated.connect(Port::Bluetooth).await?;
    for data in [
        b"Hello\r".to_vec(),
        (0..=u8::MAX).collect(),
        vec![b'x'; 3_000],
    ] {
        port.write(&data).await?;
        // 3,000 bytes take 334 frames of 20 ms.
        sleep(Duration::from_secs(10)).await;
        assert_eq!(emulated.take_sent_calls()?, [call(&data)], "one call");
        assert!(!emulated.is_transmitting()?, "it is over");
    }
    assert!(received(&mut port).await?.is_empty(), "no answer");
    Ok(())
}

/// The data of a received call come to the computer, byte for byte. While both
/// bands are in DV, the radio gives only those that the control band receives.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_of_a_received_call_come_to_the_computer() -> TestResult {
    let emulated = dv_radio(data_at("Bluetooth")?, Port::PanelUsb).await?;
    let mut port = emulated.connect(Port::Bluetooth).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let header = FROM_N0CALL;
    let data: Vec<u8> = (0..=u8::MAX).collect();
    let [a, b] = BANDS;
    for (modes, control, calls) in [
        ([Dv, Dv], a, vec![(a, true), (b, false)]),
        ([Dv, Dv], b, vec![(a, false), (b, true)]),
        ([Dv, Fm], b, vec![(a, true)]),
        ([Fm, Dv], a, vec![(b, true)]),
    ] {
        for (band, mode) in BANDS.into_iter().zip(modes) {
            radio.set_operating_mode(band, mode).await?;
        }
        let roles = BandControl {
            control,
            ptt: control,
        };
        radio.set_band_control(roles).await?;
        for (band, comes) in calls {
            let expected = if comes { data.clone() } else { Vec::new() };
            let data = data.clone();
            emulated.receive_data_call(band, DataCall { header, data })?;
            sleep(Duration::from_secs(2)).await;
            let output = received(&mut port).await?;
            assert_eq!(output, expected, "{modes:?}, {roles}: call on {band}");
        }
    }
    assert_eq!(emulated.take_sent_calls()?, [], "it only receives");
    Ok(())
}

/// Every byte arrives in both directions, and every byte of the memory is as
/// before then.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_program_exchanges_data() -> TestResult {
    let emulated = dv_radio([], Port::PanelUsb).await?;
    let before = read_memory(&emulated).await?;
    let every_byte: Vec<u8> = (0..=u8::MAX).collect();
    let long: Vec<u8> = every_byte.repeat(16);
    let mut received = Vec::new();
    let (radio, calls) = run(&emulated, async |data| {
        data.send(Band::A, &every_byte).await?;
        data.send(Band::A, &long).await?;
        let call = DataCall {
            header: FROM_N0CALL,
            data: long.clone(),
        };
        emulated.receive_data_call(Band::A, call)?;
        received = receive_all(data).await?;
        data.send(Band::A, b"Thank you").await?;
        Ok(())
    })
    .await?;
    assert_eq!(received, long, "what it received");
    let mut expected = vec![call(&every_byte)];
    expected.extend(long.chunks(MAX_CALL_BYTES).map(call));
    expected.push(call(b"Thank you"));
    assert_eq!(calls, expected, "what it sent, and nothing else");
    drop(radio);
    let after = read_memory(&emulated).await?;
    assert_eq!(differences(&before, &after)?, Vec::<String>::new());
    Ok(())
}

/// In DR mode the data goes to the repeater. Without a gateway for it, the
/// header names that twice.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_goes_out_through_a_repeater() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = dv_radio([], Port::PanelUsb).await?;
    let mut radio = find_radio(&emulated).await?;
    let _report = radio
        .change_memory(files.path().join("without.d750"), |memory| {
            set_repeaters(memory, &[145_250_000])
        })
        .await?;
    drop(radio);
    let (_radio, calls) = run(&emulated, async |data| {
        let radio = data.radio();
        radio
            .set_tuning_mode(Band::A, TuningMode::DStarRepeater)
            .await?;
        data.send(Band::A, b"Hello").await?;
        Ok(())
    })
    .await?;
    let repeater = Callsign::from_wire_bytes(*b"W0AW   C");
    let expected = SentCall {
        header: DstarHeader {
            flags: HeaderFlags::NONE.with(HeaderFlag::Repeater, true),
            rpt1: repeater,
            rpt2: repeater,
            ..FROM_W1AW
        },
        data: Some(b"Hello".to_vec()),
    };
    assert_eq!(calls, [expected]);
    Ok(())
}

/// The radio would drop this without a word. It does not get it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_that_the_radio_would_drop_is_refused() -> TestResult {
    let emulated = dv_radio([], Port::PanelUsb).await?;
    let (_radio, calls) = run(&emulated, async |data| {
        for band in BANDS {
            data.radio().set_operating_mode(band, Fm).await?;
            let refused = data.send(band, b"Hello").await;
            assert!(
                matches!(refused, Err(Error::DataNeedsDv { band: named }) if named == band),
                "{refused:?}"
            );
            data.radio().set_operating_mode(band, Dv).await?;
        }

        let [a, b] = BANDS;
        for (shown, hidden) in [(a, b), (b, a)] {
            let roles = BandControl {
                control: shown,
                ptt: shown,
            };
            data.radio().set_band_control(roles).await?;
            data.radio().set_band_display(BandDisplay::Single).await?;
            let refused = data.send(hidden, b"Hello").await;
            assert!(
                matches!(refused, Err(Error::BandHidden { band }) if band == hidden),
                "{refused:?}"
            );
            data.radio().set_band_display(BandDisplay::Dual).await?;
        }

        let slot = data.radio().get_dstar_slot().await?;
        let before = data.radio().get_dstar_callsign(slot).await?;
        let empty = DstarCallsignEntry::empty(slot);
        data.radio().set_dstar_callsign(&empty).await?;
        let refused = data.send(a, b"Hello").await;
        assert!(
            matches!(refused, Err(Error::NoDstarCallsign)),
            "{refused:?}"
        );
        data.radio().set_dstar_callsign(&before).await?;

        sleep(Duration::from_secs(5)).await;
        data.send(a, b"This goes out").await?;
        Ok(())
    })
    .await?;
    assert_eq!(calls, [call(b"This goes out")]);
    Ok(())
}

/// No command tells that the radio may not transmit. It gets the data and drops
/// it, and is not seen to transmit.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_that_the_radio_drops_is_an_error() -> TestResult {
    let inhibit = Setting::TxInhibit.to("On")?;
    for (what, changes, mhz) in [
        ("TX Inhibit", vec![inhibit], "144.39"),
        ("a frequency on which it only receives", vec![], "150"),
    ] {
        let emulated = dv_radio(changes, Port::PanelUsb).await?;
        let (_radio, calls) = run(&emulated, async |data| {
            let frequency = Frequency::from_mhz_str(mhz)?;
            data.radio().set_frequency(Band::A, frequency).await?;
            for _ in 0..2 {
                let dropped = data.send(Band::A, b"Hello").await;
                assert!(
                    matches!(dropped, Err(Error::DataNotTaken)),
                    "{what}: {dropped:?}"
                );
            }
            Ok(())
        })
        .await?;
        assert_eq!(calls, [], "{what}");
    }
    Ok(())
}

/// The check that a real radio also gets. It sends no data.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_mode_is_on_for_a_program() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    let mut findings = Findings::default();
    let check = dstar::data_mode_is_on_for_a_program(&mut radio, files.path(), &mut findings);
    let (checked, sent) = collect(|| emulated.take_transmissions(), check).await?;
    checked?;
    assert_eq!(sent, [], "on the air");
    findings.conclude()
}

/// The changes with which a radio can send beacons in APRS mode.
fn beacons(method: &str) -> Result<[Change; 3], Failure> {
    Ok([
        Setting::AprsMyCallsign.to("N0CALL-7")?,
        Setting::MyPosition.to("My Position 1")?,
        Setting::AprsBeaconMethod.to(method)?.allow_transmit(),
    ])
}

/// The radio drops data that comes while it sends a beacon. So the library
/// waits for the end of that.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_waits_for_the_end_of_a_beacon() -> TestResult {
    let emulated = dv_radio(beacons("Manual")?, Port::PanelUsb).await?;
    let mut packets = Vec::new();
    let (_radio, calls) = run(&emulated, async |data| {
        let radio = data.radio();
        radio.set_operating_mode(Band::B, Fm).await?;
        radio.set_tnc_mode(SelectableTncMode::Aprs, Band::B).await?;
        for _ in 0..2 {
            // For a second after a call, firmware 1.03 sends no packet.
            sleep(Duration::from_secs(2)).await;
            // The radio goes on with a beacon when the call for it is dropped.
            let beacon = data.radio().send_aprs_beacon();
            let beacon = timeout(Duration::from_millis(200), beacon).await;
            assert!(beacon.is_err(), "the beacon is not over: {beacon:?}");
            data.send(Band::A, b"Hello").await?;
        }
        packets = emulated.take_sent_packets()?;
        Ok(())
    })
    .await?;
    assert_eq!(packets.len(), 2, "the beacons");
    assert_eq!(calls, [call(b"Hello"), call(b"Hello")]);
    Ok(())
}

/// While the radio sends data or a packet, it refuses changes. From the first
/// refusal on it names the band of that. [`DataSession::send`] learns from it
/// whether its data went out or a packet.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_band_is_named_as_soon_as_changes_are_refused() -> TestResult {
    let changes = beacons("Manual")?
        .into_iter()
        .chain(data_at("USB (Panel)")?);
    let emulated = dv_radio(changes, Port::Bluetooth).await?;
    let mut data = emulated.connect(Port::PanelUsb).await?;
    let mut commands = emulated.connect(Port::Bluetooth).await?;
    // The beacons go out on band B, and the data on band A.
    let lines = ["MD 1,0", "TN 1,1", "BC 1,1", "BC 0,0"];
    expect_echoes(&mut commands, &lines).await?;
    let [a, b] = BANDS;
    for band in [a, b, a, b, b, a, a] {
        // For a second after a call, firmware 1.03 sends no packet.
        sleep(Duration::from_secs(2)).await;
        let _before = emulated.take_transmissions()?;
        if band == a {
            data.write(b"Hello").await?;
        } else {
            let _taken = answer(&mut commands, "BE").await?;
        }
        let begun = Instant::now();
        while answer(&mut commands, "SQ 0,10").await? != "N" {
            assert!(begun.elapsed() < Duration::from_secs(1), "band {band}");
        }
        let named = format!("BC 0,{}", u8::from(band));
        loop {
            assert_eq!(answer(&mut commands, "BC").await?, named);
            if answer(&mut commands, "SQ 0,10").await? != "N" {
                break;
            }
        }
        let sent = emulated.take_transmissions()?;
        let bands: Vec<Band> = sent.iter().map(|sent| sent.band).collect();
        assert_eq!(bands, [band], "on the air");
    }
    Ok(())
}

/// Wait until the radio begins to transmit, and return when that was.
async fn next_transmission(emulated: &EmulatedRadio) -> Result<Instant, Failure> {
    for is_on in [false, true] {
        while emulated.is_transmitting()? != is_on {
            sleep(Duration::from_millis(2)).await;
        }
    }
    Ok(Instant::now())
}

/// The radio drops data that comes right after the beginning of a beacon. Each
/// text goes out once all the same, whatever comes first.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_that_meets_a_beacon_goes_out_once() -> TestResult {
    let changes = beacons("Auto")?.into_iter().chain([
        Setting::AprsBeaconTx.to("On")?.allow_transmit(),
        Setting::AprsBeaconInterval.to("0.2 min")?,
        Setting::AprsBeaconDecay.to("Off")?,
    ]);
    let emulated = dv_radio(changes, Port::PanelUsb).await?;
    let mut expected = Vec::new();
    let mut after_a_beacon = 0;
    let (_radio, calls) = run(&emulated, async |data| {
        let radio = data.radio();
        radio.set_operating_mode(Band::B, Fm).await?;
        radio.set_tnc_mode(SelectableTncMode::Aprs, Band::B).await?;
        // The next beacon is due 12.1 to 12.4 seconds after the last one.
        for milliseconds in (12_100..12_350).step_by(10) {
            let next = timeout(Duration::from_secs(60), next_transmission(&emulated));
            let beacon = next.await??;
            sleep_until(beacon + Duration::from_millis(milliseconds)).await;
            let _before = emulated.take_transmissions()?;
            let text = format!("after {milliseconds} ms");
            data.send(Band::A, text.as_bytes()).await?;
            let sent = emulated.take_transmissions()?;
            let is_after_a_beacon = sent.first().is_some_and(|first| first.band == Band::B);
            after_a_beacon += usize::from(is_after_a_beacon);
            expected.push(call(text.as_bytes()));
        }
        Ok(())
    })
    .await?;
    assert_eq!(calls, expected);
    let is_mixed = (5..=20).contains(&after_a_beacon);
    assert!(is_mixed, "a beacon came first in {after_a_beacon} rounds");
    Ok(())
}

/// The radio has all data of the first call when the program is stopped. It
/// sends the rest, and gets its settings back after that.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_goes_on_after_a_stop() -> TestResult {
    let files = tempfile::tempdir()?;
    // The transmitter stays on for two seconds after the data.
    let changes = [Setting::DvDataTxEndTiming.to("2 sec")?];
    let emulated = dv_radio(changes, Port::PanelUsb).await?;
    let before = read_memory(&emulated).await?;
    let mut radio = BothPorts::main_unit_of(&emulated).await?;
    let whole = vec![b'x'; 2 * MAX_CALL_BYTES];
    for (milliseconds, number) in [(50, 0), (400, 1), (500, 1), (1_000, 1), (6_000, 1)] {
        let stop = radio.stop_handle();
        let files = files.path().join(milliseconds.to_string());
        std::fs::create_dir(&files)?;
        let program = async |data: &mut DataSession<Numbered>| {
            let stop_it = async {
                sleep(Duration::from_millis(milliseconds)).await;
                stop.stop();
            };
            let (sent, ()) = tokio::join!(data.send(Band::A, &whole), stop_it);
            Err(format!("it was not stopped: {sent:?}").into())
        };
        let calls = run_with(&mut radio, &emulated, &files, program).await?;
        let expected = vec![call(&vec![b'x'; MAX_CALL_BYTES]); number];
        assert_eq!(calls, expected, "a stop after {milliseconds} ms");
    }
    drop(radio);
    let after = read_memory(&emulated).await?;
    assert_eq!(differences(&before, &after)?, Vec::<String>::new());
    Ok(())
}

/// A program that was killed has left the data mode on. No command goes on the
/// air when the next one looks for the port, and the mode is off then.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_mode_that_was_left_on_is_turned_off() -> TestResult {
    let emulated = dv_radio(data_at("USB (Panel)")?, Port::Bluetooth).await?;
    let (mut radio, calls) = run(&emulated, async |data| {
        data.send(Band::A, b"Hello").await?;
        Ok(())
    })
    .await?;
    assert_eq!(calls, [call(b"Hello")], "and nothing else");
    for (setting, value) in [
        (Setting::DvDataMode, "Off"),
        (Setting::DvInterface, "USB (Panel)"),
    ] {
        assert_eq!(radio.read_setting(setting).await?, value, "{setting}");
    }
    drop(radio);
    // The port takes commands again.
    drop(connect(&emulated, Port::PanelUsb).await?);
    Ok(())
}

/// DV Gateway Mode is off meanwhile. After that the radio is a modem again, or
/// ready for a program over the network.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_dv_gateway_is_off_meanwhile() -> TestResult {
    let files = tempfile::tempdir()?;
    for (gateway, expected) in [
        ("Terminal Mode", DvGatewayMode::Terminal),
        ("Direct Mode", DvGatewayMode::Direct),
    ] {
        let emulated = dv_radio([], Port::PanelUsb).await?;
        let mut radio = BothPorts::main_unit_of(&emulated).await?;
        let changes = [
            Setting::DvGatewayInterface.to("USB (Panel)")?,
            Setting::DvGatewayMode.to(gateway)?.allow_disconnect(),
        ];
        let files = files.path().join(gateway);
        std::fs::create_dir(&files)?;
        let _report = radio
            .change_settings(files.join("off.d750"), changes)
            .await?;
        let calls = run_with(&mut radio, &emulated, &files, async |data| {
            let mode = data.radio().get_dv_gateway_mode().await?;
            assert_eq!(mode, DvGatewayMode::Off, "{gateway}");
            data.send(Band::A, b"Hello").await?;
            Ok(())
        })
        .await?;
        assert_eq!(calls, [call(b"Hello")], "{gateway}");
        let status = radio.read_status().await?;
        assert_eq!(status.gateway(), expected, "{gateway}");
    }
    Ok(())
}

/// Let the radio receive a packet, a D-STAR call with data, and what its GPS
/// receiver says in two seconds.
async fn receive_everything(emulated: &EmulatedRadio) -> TestResult {
    emulated.receive_packet(&packet(">a packet")?)?;
    let call = DataCall {
        header: FROM_N0CALL,
        data: b"Hello".to_vec(),
    };
    emulated.receive_data_call(Band::A, call)?;
    match timeout(Duration::from_secs(2), gps_receiver(emulated)).await {
        Ok(Err(error)) => Err(error),
        _two_seconds => Ok(()),
    }
}

/// The menus of the GPS data and of the packets can name the port of the data,
/// too. In data mode the radio sends neither there.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn nothing_else_comes_to_the_port_of_the_data() -> TestResult {
    let changes = [
        Setting::GpsOutputInterface.to("USB (Panel)")?,
        Setting::AprsOutputInterface.to("USB (Panel)")?,
        Setting::DvInterface.to("USB (Panel)")?,
        Setting::AprsPcOutput.to("Raw Packets")?,
    ];
    let emulated = dv_radio(changes, Port::PanelUsb).await?;
    let mut radio = connect(&emulated, Port::Bluetooth).await?;
    radio.set_operating_mode(Band::B, Fm).await?;
    radio.set_tnc_mode(SelectableTncMode::Aprs, Band::B).await?;
    let gps = GpsSettings {
        gps_enabled: true,
        pc_output: true,
    };
    radio.set_gps_settings(gps).await?;
    drop(radio);

    let mut port = emulated.connect(Port::PanelUsb).await?;
    receive_everything(&emulated).await?;
    let output = String::from_utf8(received(&mut port).await?)?;
    for part in ["$GN", ">a packet", "Hello"] {
        assert!(output.contains(part), "without data mode: {output}");
    }
    drop(port);

    let mut received = Vec::new();
    let _radio = run(&emulated, async |data| {
        assert_eq!(data.radio().get_gps_settings().await?, gps, "it goes on");
        let tnc = data.radio().get_tnc_mode().await?;
        assert_eq!((tnc.mode, tnc.data_band), (TncMode::Aprs, Band::B));
        receive_everything(&emulated).await?;
        received = receive_all(data).await?;
        Ok(())
    })
    .await?;
    assert_eq!(String::from_utf8(received)?, "Hello", "in data mode");
    Ok(())
}

/// When Menu 984 names the port of the data, KISS mode ends there, and begins
/// again when the data mode is over.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn kiss_mode_at_the_port_is_off_meanwhile() -> TestResult {
    let changes = [Setting::KissInterface.to("USB (Panel)")?];
    let emulated = dv_radio(changes, Port::PanelUsb).await?;
    let mut radio = connect(&emulated, Port::Bluetooth).await?;
    radio.set_operating_mode(Band::B, Fm).await?;
    radio.start_kiss_on_other_port(Band::B).await?;
    let before = radio.get_tnc_mode().await?;
    assert_eq!(before.mode, TncMode::Kiss);
    drop(radio);

    let (mut radio, calls) = run(&emulated, async |data| {
        let tnc = data.radio().get_tnc_mode().await?;
        assert_eq!(tnc.mode, TncMode::Off, "in data mode");
        receive_everything(&emulated).await?;
        assert_eq!(receive_all(data).await?, b"Hello", "what it received");
        data.send(Band::A, b"Hello").await?;
        Ok(())
    })
    .await?;
    assert_eq!(calls, [call(b"Hello")], "what it sent");
    let after = radio.connect().await?.get_tnc_mode().await?;
    assert_eq!(after, before, "after that");
    Ok(())
}

/// While a band scans, the radio would send its data on whatever frequency the
/// scan has reached. It does not get any. The data of the other band goes out
/// on the frequency of that band. The scan is over in either case.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_scan_ends_before_any_data_goes_out() -> TestResult {
    let emulated = dv_radio([], Port::PanelUsb).await?;
    let mut expected = Vec::new();
    let (_radio, calls) = run(&emulated, async |data| {
        for scanning in BANDS {
            for control in BANDS {
                for band in BANDS {
                    let what = format!("on {band} while {scanning} scans, control {control}");
                    let radio = data.radio();
                    let before = radio.get_frequency(scanning).await?;
                    let own = radio.get_frequency(band).await?;
                    let roles = |control| BandControl { control, ptt: band };
                    radio.set_band_control(roles(scanning)).await?;
                    start_scan(&emulated).await?;
                    if control != scanning {
                        radio.set_band_control(roles(control)).await?;
                    }
                    assert!(band_scans(radio, scanning).await?, "{what}");

                    let _before = emulated.take_transmissions()?;
                    let first = data.send(band, b"Hello").await;
                    if band == scanning {
                        assert!(is_refused(&first), "{what}: {first:?}");
                    } else {
                        assert!(first.is_ok(), "{what}: {first:?}");
                        expected.push(call(b"Hello"));
                    }
                    let radio = data.radio();
                    assert!(!band_scans(radio, scanning).await?, "{what}");
                    let after = radio.get_band_control().await?;
                    assert_eq!(after.control, control, "{what}");

                    radio.set_frequency(scanning, before).await?;
                    data.send(band, what.as_bytes()).await?;
                    expected.push(call(what.as_bytes()));
                    for sent in emulated.take_transmissions()? {
                        assert_eq!((sent.band, sent.frequency), (band, own), "{what}");
                    }
                }
            }
        }
        Ok(())
    })
    .await?;
    assert_eq!(calls, expected);
    Ok(())
}

/// The data goes out on the band that the program names, whatever the roles are
/// and whatever the radio names as PTT band after a beacon. It becomes the PTT
/// band, and nothing else is another one afterwards.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_goes_out_on_the_band_that_is_named() -> TestResult {
    // The destination tells the bands apart.
    let destinations = [(Band::A, "W0AW"), (Band::B, "W2AW")];
    let changes = [
        Setting::AprsMyCallsign.to("N0CALL-7")?,
        Setting::MyPosition.to("My Position 1")?,
        Setting::AprsBeaconMethod.to("Manual")?,
    ];
    let emulated = dv_radio(changes, Port::PanelUsb).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    for (band, destination) in destinations {
        let mut record = radio.get_channel_record(band).await?;
        record.ur_call = UrCallsign::new(destination)?;
        let _record = radio.set_channel_record(band, &record).await?;
    }
    drop(radio);

    let mut expected = Vec::new();
    let (_radio, calls) = run(&emulated, async |data| {
        let rounds = State::all().flat_map(|state| [false, true].map(|alone| (state, alone)));
        for (state, is_alone_in_dv) in rounds {
            for (band, destination) in destinations {
                if !state.shows(band) {
                    continue;
                }
                let what = format!("on {band} from {state:?}, alone in DV: {is_alone_in_dv}");
                let radio = data.radio();
                // A beacon needs FM, and a hidden band takes no mode.
                radio.set_band_display(BandDisplay::Dual).await?;
                for band in BANDS {
                    radio.set_operating_mode(band, Fm).await?;
                }
                state.set(&emulated, radio).await?;
                for in_dv in BANDS {
                    if in_dv == band || (state.shows(in_dv) && !is_alone_in_dv) {
                        radio.set_operating_mode(in_dv, Dv).await?;
                    }
                }
                data.send(band, what.as_bytes()).await?;
                let header = DstarHeader {
                    ur_call: destination.parse()?,
                    ..FROM_W1AW
                };
                expected.push(SentCall {
                    header,
                    data: Some(what.clone().into_bytes()),
                });
                let radio = data.radio();
                let roles = BandControl {
                    ptt: band,
                    ..state.roles
                };
                assert_eq!(radio.get_band_control().await?, roles, "{what}");
                assert_eq!(radio.get_band_display().await?, state.display, "{what}");
            }
        }
        Ok(())
    })
    .await?;
    assert_eq!(calls, expected);
    Ok(())
}

/// With WX Alert on, the radio takes no more data for band B after some calls,
/// and then no change either. So the alert is off meanwhile.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_watch_of_band_b_is_off_meanwhile() -> TestResult {
    let emulated = dv_radio([Setting::WxAlert.to("On")?], Port::PanelUsb).await?;
    let texts: Vec<_> = (0..60).map(|number| format!("number {number}")).collect();
    let (mut radio, calls) = run(&emulated, async |data| {
        for text in &texts {
            data.send(Band::B, text.as_bytes()).await?;
        }
        Ok(())
    })
    .await?;
    let expected: Vec<_> = texts.iter().map(|text| call(text.as_bytes())).collect();
    assert_eq!(calls, expected);
    assert_eq!(radio.read_setting(Setting::WxAlert).await?, "On");
    Ok(())
}

/// With WX Alert on, the radio leaves the frequency of band B for a moment
/// again and again. A call with data there can meet that. The radio then goes
/// on transmitting, takes no more data and no change, and answers nothing after
/// `RX`. All that ends when its time-out timer turns the transmitter off. On
/// band A it takes every call.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_during_a_watch_of_band_b_can_end_all_answers() -> TestResult {
    const CALLS: usize = 60;
    for (band, goes_on) in [(Band::A, true), (Band::B, false)] {
        let changes = data_at("USB (Panel)")?;
        let watch = [
            Setting::WxAlert.to("On")?,
            Setting::TimeOutTimer.to("0.5 min")?,
        ];
        let emulated = dv_radio(changes.into_iter().chain(watch), Port::Bluetooth).await?;
        let mut data = emulated.connect(Port::PanelUsb).await?;
        let mut commands = emulated.connect(Port::Bluetooth).await?;
        let roles = format!("BC {0},{0}", u8::from(band));
        expect_echoes(&mut commands, &[&roles]).await?;
        let mut taken = 0;
        while taken < CALLS {
            data.write(format!("number {taken}").as_bytes()).await?;
            sleep(Duration::from_millis(1_500)).await;
            if emulated.take_sent_calls()?.is_empty() {
                break;
            }
            taken += 1;
        }
        let what = format!("band {band}, {taken} calls");
        assert_eq!(taken == CALLS, goes_on, "{what}");
        assert_eq!(emulated.is_transmitting()?, !goes_on, "{what}: it goes on");
        let reply = if goes_on { "SQ 0,10" } else { "N" };
        assert_eq!(answer(&mut commands, "SQ 0,10").await?, reply, "{what}");
        for line in ["RX", "ID"] {
            let answered = answer(&mut commands, line).await;
            assert_eq!(answered.is_ok(), goes_on, "{what}, {line}: {answered:?}");
        }
        // The time-out timer is set to half a minute.
        sleep(Duration::from_secs(40)).await;
        assert!(!emulated.is_transmitting()?, "{what}: for 40 seconds");
        let late = String::from_utf8(received(&mut commands).await?)?;
        let expected = if goes_on { "" } else { "RX\rID TM-D750\r" };
        assert_eq!(late, expected, "{what}: the late answers");
        let _before = emulated.take_sent_calls()?;
        data.write(b"one more").await?;
        sleep(Duration::from_secs(5)).await;
        assert_eq!(emulated.take_sent_calls()?, [call(b"one more")], "{what}");
    }
    Ok(())
}

/// `RX` does not end a call with data. The radio answers it when all of the
/// call is out.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn rx_is_answered_after_a_call() -> TestResult {
    let emulated = dv_radio([], Port::PanelUsb).await?;
    let long = vec![b'x'; MAX_CALL_BYTES];
    let (_radio, calls) = run(&emulated, async |data| {
        for band in BANDS {
            // These are more than four seconds on the air.
            let sending = timeout(Duration::from_secs(1), data.send(band, &long)).await;
            assert!(sending.is_err(), "{sending:?}");
            assert!(emulated.is_transmitting()?, "on {band}, before `RX`");
            data.radio().receive().await?;
            assert!(!emulated.is_transmitting()?, "on {band}, after it");
        }
        Ok(())
    })
    .await?;
    assert_eq!(calls, [call(&long), call(&long)]);
    Ok(())
}

/// In data mode the radio refuses `TX` on a band in DV. On one in FM it
/// transmits, but no call. The data goes out on a band in DV as before.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn tx_needs_fm_in_data_mode() -> TestResult {
    let emulated = dv_radio(data_at("USB (Panel)")?, Port::Bluetooth).await?;
    let mut data = emulated.connect(Port::PanelUsb).await?;
    let mut radio = connect(&emulated, Port::Bluetooth).await?;
    let on_the_air = || -> Result<_, Failure> {
        let sent = emulated.take_transmissions()?;
        let bands: Vec<Band> = sent.iter().map(|sent| sent.band).collect();
        Ok((bands, emulated.take_sent_calls()?))
    };
    let [a, b] = BANDS;
    for (band, other) in [(a, b), (b, a)] {
        for (mode, other_mode) in [(Dv, Dv), (Dv, Fm), (Fm, Dv), (Fm, Fm)] {
            let what = format!("{band} in {mode:?}, {other} in {other_mode:?}");
            radio.set_operating_mode(band, mode).await?;
            radio.set_operating_mode(other, other_mode).await?;
            let transmitted = radio.transmit_for(band, Duration::from_millis(250)).await;
            let voice = if mode == Dv {
                assert!(is_refused(&transmitted), "{what}: {transmitted:?}");
                vec![]
            } else {
                transmitted?;
                vec![band]
            };
            assert_eq!(on_the_air()?, (voice, vec![]), "{what}: `TX`");

            // The radio loses what comes right after a transmission.
            sleep(Duration::from_secs(1)).await;
            data.write(b"Hello").await?;
            sleep(Duration::from_secs(3)).await;
            let in_dv = [(band, mode), (other, other_mode)]
                .into_iter()
                .find_map(|(band, mode)| (mode == Dv).then_some(band));
            let expected = (
                Vec::from_iter(in_dv),
                Vec::from_iter(in_dv.map(|_band| call(b"Hello"))),
            );
            assert_eq!(on_the_air()?, expected, "{what}: the data");
        }
    }
    Ok(())
}

/// A program can transmit voice on the band in FM and then send data on the one
/// in DV. The data go out whole, although the radio loses what comes right
/// after a transmission.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_after_voice_goes_out() -> TestResult {
    let emulated = dv_radio([], Port::PanelUsb).await?;
    let mut expected = Vec::new();
    let (_radio, calls) = run(&emulated, async |data| {
        let [a, b] = BANDS;
        for (voice, band) in [(a, b), (b, a)] {
            let radio = data.radio();
            radio.set_operating_mode(band, Dv).await?;
            radio.set_operating_mode(voice, Fm).await?;
            for milliseconds in [100, 250, 400, 1_000] {
                let what = format!("on {band}, {milliseconds} ms of voice");
                let time = Duration::from_millis(milliseconds);
                data.radio().transmit_for(voice, time).await?;
                data.send(band, what.as_bytes()).await?;
                expected.push(call(what.as_bytes()));
            }
        }
        Ok(())
    })
    .await?;
    assert_eq!(calls, expected);
    Ok(())
}

/// The radio loses data that comes right after the end of a transmission, and
/// sends a call without any in its place. It takes what comes 50 ms later.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_right_after_a_transmission_is_lost() -> TestResult {
    let emulated = dv_radio(data_at("USB (Panel)")?, Port::Bluetooth).await?;
    let mut data = emulated.connect(Port::PanelUsb).await?;
    let mut commands = emulated.connect(Port::Bluetooth).await?;
    // Band A transmits voice, and band B data.
    expect_echoes(&mut commands, &["MD 0,0", "BC 0,0"]).await?;
    for before in ["voice", "data"] {
        let mut lost = Vec::new();
        for milliseconds in (0..=100).step_by(10) {
            if before == "voice" {
                let _begun = answer(&mut commands, "TX").await?;
                sleep(Duration::from_millis(300)).await;
                let _ended = answer(&mut commands, "RX").await?;
            } else {
                data.write(b"the first call").await?;
                let _begun = next_transmission(&emulated).await?;
            }
            while emulated.is_transmitting()? {
                sleep(Duration::from_millis(1)).await;
            }
            let _before = emulated.take_sent_calls()?;
            sleep(Duration::from_millis(milliseconds)).await;
            let text = format!("{milliseconds} ms after {before}");
            data.write(text.as_bytes()).await?;
            sleep(Duration::from_secs(3)).await;
            let calls = emulated.take_sent_calls()?;
            if calls != [call(text.as_bytes())] {
                assert_eq!(calls, [call(b"")], "{text}");
                lost.push(milliseconds);
            }
        }
        let is_the_beginning = lost.first() == Some(&0) && lost.last() < Some(&50);
        assert!(is_the_beginning, "lost after {before}: {lost:?} ms");
    }
    Ok(())
}

/// A call of another station with so many bytes. One with 14 takes 0.22
/// seconds, and one with 450 takes 1.18.
fn heard(length: usize) -> DataCall {
    DataCall {
        header: FROM_N0CALL,
        data: vec![b'?'; length],
    }
}

/// The radio says that a band is busy from the beginning of a received call
/// until shortly after its end, in data mode, too.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_band_is_busy_while_it_receives_a_call() -> TestResult {
    let data_mode = data_at("USB (Panel)")?.to_vec();
    for (mode, changes) in [("voice", vec![]), ("data", data_mode)] {
        let emulated = dv_radio(changes, Port::Bluetooth).await?;
        let mut radio = connect(&emulated, Port::Bluetooth).await?;
        for band in BANDS {
            let begun = Instant::now();
            let what = format!("in {mode} mode, a call on {band}");
            assert!(!radio.get_busy(band).await?, "{what}: before it");
            emulated.receive_data_call(band, heard(450))?;
            sleep(Duration::from_millis(30)).await;
            while begun.elapsed() < Duration::from_millis(1_150) {
                let time = begun.elapsed();
                for of in BANDS {
                    let is_busy = radio.get_busy(of).await?;
                    assert_eq!(is_busy, of == band, "{what}: {of} after {time:?}");
                }
            }
            sleep(Duration::from_millis(150)).await;
            assert!(!radio.get_busy(band).await?, "{what}: after it");
        }
    }
    Ok(())
}

/// Data that comes about 35 ms after the beginning of a received call stops the
/// radio: it sends nothing any more and refuses every change, although it does
/// not transmit. Another call on that band ends that, and so does programming
/// mode.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_at_the_beginning_of_a_received_call_stops_the_radio() -> TestResult {
    for has_another_call in [true, false] {
        let emulated = dv_radio(data_at("USB (Panel)")?, Port::Bluetooth).await?;
        let mut data = emulated.connect(Port::PanelUsb).await?;
        let mut commands = emulated.connect(Port::Bluetooth).await?;
        let change = answer(&mut commands, "VD").await?;
        expect_echoes(&mut commands, &[&change]).await?;
        emulated.receive_data_call(Band::A, heard(14))?;
        sleep(Duration::from_millis(35)).await;
        data.write(b"lost").await?;
        for second in 1..=10 {
            sleep(Duration::from_secs(1)).await;
            let answered = answer(&mut commands, &change).await?;
            assert_eq!(answered, "N", "after {second} s");
        }
        assert_eq!(emulated.take_transmissions()?.len(), 0, "nothing goes out");

        if has_another_call {
            emulated.receive_data_call(Band::A, heard(14))?;
            sleep(Duration::from_secs(1)).await;
        } else {
            assert_eq!(answer(&mut commands, "0M PROGRAM").await?, "0M");
            sleep(Duration::from_millis(50)).await;
            commands.write(b"E").await?;
            // The radio starts again.
            sleep(Duration::from_secs(1)).await;
            commands.close().await?;
            data.close().await?;
            sleep(Duration::from_secs(20)).await;
            commands = emulated.connect(Port::Bluetooth).await?;
            data = emulated.connect(Port::PanelUsb).await?;
        }
        expect_echoes(&mut commands, &[&change]).await?;
        data.write(b"goes out").await?;
        sleep(Duration::from_secs(2)).await;
        let what = format!("after another call: {has_another_call}");
        assert_eq!(emulated.take_sent_calls()?, [call(b"goes out")], "{what}");
    }
    Ok(())
}

/// Three things keep data from going out, and two questions tell all of them
/// from a call that goes out. In the half second after the data, the band is
/// busy only when the radio drops the data or stops. After that, the radio
/// takes the output power of the other band only when it drops the data or
/// keeps it, whether it shows that band or not.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_shows_what_became_of_data() -> TestResult {
    let emulated = dv_radio(data_at("USB (Panel)")?, Port::Bluetooth).await?;
    let mut data = emulated.connect(Port::PanelUsb).await?;
    let mut commands = emulated.connect(Port::Bluetooth).await?;
    let change = answer(&mut commands, "PC 1").await?;
    let tuning_mode = answer(&mut commands, "VM 0").await?;
    // When another call begins and when the data comes, in milliseconds.
    let cases = [
        ("goes out", None, 0, false, false),
        ("is kept", Some(100), 0, false, true),
        ("is dropped", Some(0), 100, true, true),
        ("stops the radio", Some(0), 35, true, false),
    ];
    for (display, case) in ["DL 0", "DL 1"]
        .into_iter()
        .flat_map(|display| cases.map(|case| (display, case)))
    {
        let (what, heard_at, written_at, is_busy, takes_changes) = case;
        let what = format!("{display}: it {what}");
        // The tuning mode makes the radio drop what it has kept.
        expect_echoes(&mut commands, &[display, &tuning_mode]).await?;
        sleep(Duration::from_millis(500)).await;
        let begun = Instant::now();
        let at = |milliseconds| sleep_until(begun + Duration::from_millis(milliseconds));
        let hearing = async {
            if let Some(heard_at) = heard_at {
                at(heard_at).await;
                emulated.receive_data_call(Band::A, heard(14))?;
            }
            Ok::<_, Failure>(())
        };
        let writing = async {
            at(written_at).await;
            data.write(what.as_bytes()).await
        };
        let (received, written) = tokio::join!(hearing, writing);
        received?;
        written?;
        let mut was_busy = false;
        for later in (50..=500).step_by(50) {
            at(written_at + later).await;
            was_busy |= answer(&mut commands, "BY 0").await? == "BY 0,1";
        }
        assert_eq!(was_busy, is_busy, "{what}: busy");
        at(written_at + 580).await;
        let is_taken = answer(&mut commands, &change).await? == change;
        assert_eq!(is_taken, takes_changes, "{what}: a change");
        sleep(Duration::from_secs(2)).await;
        let expected = if is_busy || takes_changes {
            vec![]
        } else {
            vec![call(what.as_bytes())]
        };
        assert_eq!(emulated.take_sent_calls()?, expected, "{what}");
        if is_busy && !takes_changes {
            // Another call makes the radio go on.
            emulated.receive_data_call(Band::A, heard(14))?;
            sleep(Duration::from_secs(1)).await;
        }
    }
    Ok(())
}

/// The radio keeps data that comes shortly before it receives a call, and sends
/// it in front of the next. During that call it does not say that the band is
/// busy. It drops the data when either band gets the tuning mode that it has
/// already. If that is the band of the call, the radio says again that it is
/// busy, but the computer gets nothing more of the call. If it is the other
/// band, the computer gets everything, and the radio goes on not saying it. The
/// other band has to be shown for that, for a moment at least.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_that_the_radio_keeps_can_be_dropped() -> TestResult {
    let emulated = dv_radio(data_at("USB (Panel)")?, Port::Bluetooth).await?;
    let mut data = emulated.connect(Port::PanelUsb).await?;
    let mut commands = emulated.connect(Port::Bluetooth).await?;
    let this_band = answer(&mut commands, "VM 0").await?;
    let this_band = this_band.as_str();
    let other_band = answer(&mut commands, "VM 1").await?;
    let other_band = other_band.as_str();
    let nothing: &[&str] = &[];
    for (display, lines, sent, heard_bytes, busy) in [
        ("DL 0", nothing, "old new", 450, "BY 0,0"),
        ("DL 0", &[this_band], "new", 0, "BY 0,1"),
        ("DL 0", &[other_band], "new", 450, "BY 0,0"),
        ("DL 1", nothing, "old new", 450, "BY 0,0"),
        ("DL 1", &[this_band], "new", 0, "BY 0,1"),
        ("DL 1", &["DL 0", other_band, "DL 1"], "new", 450, "BY 0,0"),
    ] {
        let what = format!("{display}, then {lines:?}");
        expect_echoes(&mut commands, &[display]).await?;
        sleep(Duration::from_millis(500)).await;
        data.write(b"old ").await?;
        sleep(Duration::from_millis(100)).await;
        emulated.receive_data_call(Band::A, heard(450))?;
        sleep(Duration::from_millis(300)).await;
        assert_eq!(answer(&mut commands, "BY 0").await?, "BY 0,0", "{what}");
        expect_echoes(&mut commands, lines).await?;
        sleep(Duration::from_millis(200)).await;
        assert_eq!(answer(&mut commands, "BY 0").await?, busy, "{what}");
        sleep(Duration::from_secs(2)).await;
        let received = received(&mut data).await?;
        assert_eq!(received.len(), heard_bytes, "{what}");
        assert_eq!(emulated.take_sent_calls()?, [], "{what}: nothing goes out");

        data.write(b"new").await?;
        sleep(Duration::from_secs(2)).await;
        let calls = emulated.take_sent_calls()?;
        assert_eq!(calls, [call(sent.as_bytes())], "{what}");
    }
    let refused = answer(&mut commands, other_band).await?;
    assert_eq!(refused, "N", "the other band is hidden now");
    Ok(())
}

/// A squelch level that comes while the squelch closes behind a received call
/// makes the radio keep all later data, although the level stays the same. The
/// power of the other band does not. The tuning mode ends that, too.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_squelch_level_can_hold_data_back() -> TestResult {
    let emulated = dv_radio(data_at("USB (Panel)")?, Port::Bluetooth).await?;
    let mut data = emulated.connect(Port::PanelUsb).await?;
    let mut commands = emulated.connect(Port::Bluetooth).await?;
    let mode = answer(&mut commands, "VM 0").await?;
    for (question, is_kept) in [("PC 1", false), ("SQ 0", true), ("PC 1", false)] {
        let present = answer(&mut commands, question).await?;
        emulated.receive_data_call(Band::A, heard(14))?;
        sleep(Duration::from_millis(230)).await;
        expect_echoes(&mut commands, &[&present]).await?;
        sleep(Duration::from_secs(5)).await;
        data.write(b"first").await?;
        sleep(Duration::from_secs(2)).await;
        let calls = emulated.take_sent_calls()?;
        if is_kept {
            assert_eq!(calls, [], "after `{present}`");
            expect_echoes(&mut commands, &[&mode]).await?;
        } else {
            assert_eq!(calls, [call(b"first")], "after `{present}`");
        }
        data.write(b"second").await?;
        sleep(Duration::from_secs(2)).await;
        let calls = emulated.take_sent_calls()?;
        assert_eq!(calls, [call(b"second")], "after `{present}`");
    }
    Ok(())
}

/// Give band A both roles, and show both bands or band A alone.
async fn show(radio: &mut Radio<Numbered>, display: BandDisplay) -> TestResult {
    radio.set_band_display(BandDisplay::Dual).await?;
    let roles = BandControl {
        control: Band::A,
        ptt: Band::A,
    };
    radio.set_band_control(roles).await?;
    radio.set_band_display(display).await?;
    Ok(())
}

/// A program often sends something when another station calls. Whenever that
/// call begins, the data goes out once, in a call of its own and before `send`
/// returns `Ok`. After any error it does not go out later either. Data at some
/// moments stops the radio. `send` says so, and the next program finds a radio
/// that works.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_that_meets_a_received_call_goes_out_once() -> TestResult {
    /// When `send` is called, in milliseconds.
    const SENT_AT: u64 = 300;
    let emulated = dv_radio([], Port::PanelUsb).await?;
    let mut findings = Findings::default();
    let mut stopped = 0;
    for display in [BandDisplay::Dual, BandDisplay::Single] {
        // When the transmitter goes on without another call.
        let mut on_at = SENT_AT;
        let (_radio, _calls) = run(&emulated, async |data| {
            show(data.radio(), display).await?;
            let begun = Instant::now();
            let sending = data.send(Band::A, b"alone");
            let (on, sent) = tokio::join!(next_transmission(&emulated), sending);
            sent?;
            on_at += u64::try_from(on?.duration_since(begun).as_millis())?;
            Ok(())
        })
        .await?;
        // When the other call begins. It can stop the radio when it begins shortly
        // before the data arrives, which is half a second before the transmission.
        let arrives_at = on_at.saturating_sub(500);
        let near = arrives_at.saturating_sub(60)..arrives_at + 20;
        let mut moments = (0..near.start)
            .step_by(50)
            .chain(near.clone().step_by(2))
            .chain((near.end..on_at + 400).step_by(50))
            .peekable();
        let mut sent = 0;
        while moments.peek().is_some() {
            let mut expected = Vec::new();
            let (_radio, calls) = run(&emulated, async |data| {
                show(data.radio(), display).await?;
                for heard_at in moments.by_ref() {
                    let text = format!("{display:?}, {heard_at} ms");
                    let begun = Instant::now();
                    let at = |time| sleep_until(begun + Duration::from_millis(time));
                    let _before = emulated.take_transmissions()?;
                    let hearing = async {
                        at(heard_at).await;
                        emulated.receive_data_call(Band::A, heard(14))
                    };
                    let sending = async {
                        at(SENT_AT).await;
                        data.send(Band::A, text.as_bytes()).await
                    };
                    let (received, result) = tokio::join!(hearing, sending);
                    received?;
                    let count = emulated.take_transmissions()?.len();
                    let what = format!("{text}: {result:?}, {count} transmissions");
                    findings.holds(count == usize::from(result.is_ok()), &what);
                    match result {
                        Ok(()) => {
                            sent += 1;
                            expected.push(call(text.as_bytes()));
                        }
                        Err(Error::DataBlocked { band: Band::A }) => {
                            stopped += 1;
                            return Ok(());
                        }
                        Err(_) => findings.holds(false, what),
                    }
                    sleep(Duration::from_secs(2)).await;
                }
                Ok(())
            })
            .await?;
            let is_right = calls == expected;
            findings.holds(is_right, format!("{display:?}, on the air: {calls:?}"));
        }
        findings.holds(sent > 0, format!("{display:?}: {sent} sent"));
    }
    findings.holds(stopped > 0, "no call has stopped the radio");
    findings.conclude()
}

/// While the band receives a call, the library waits for its end, for half a
/// minute at most. With an open squelch the band is always busy, so it does not
/// wait then.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn data_waits_for_a_free_channel() -> TestResult {
    let emulated = dv_radio([], Port::PanelUsb).await?;
    let (_radio, calls) = run(&emulated, async |data| {
        emulated.receive_data_call(Band::A, heard(4_500))?;
        sleep(Duration::from_millis(500)).await;
        let begun = Instant::now();
        data.send(Band::A, b"after 10 s").await?;
        let waited = begun.elapsed();
        assert!(waited > Duration::from_secs(9), "sent after {waited:?}");

        emulated.receive_data_call(Band::A, heard(18_000))?;
        sleep(Duration::from_millis(500)).await;
        let begun = Instant::now();
        let busy = data.send(Band::A, b"never").await;
        assert!(
            matches!(busy, Err(Error::ChannelBusy { band: Band::A })),
            "{busy:?}"
        );
        let waited = begun.elapsed();
        let limits = CHANNEL_LIMIT..CHANNEL_LIMIT + Duration::from_secs(1);
        assert!(limits.contains(&waited), "given up after {waited:?}");
        sleep(Duration::from_secs(15)).await;

        let closed = data.radio().get_squelch(Band::A).await?;
        data.radio()
            .set_squelch(Band::A, SquelchLevel::OPEN)
            .await?;
        let begun = Instant::now();
        let busy = data.send(Band::A, b"never").await;
        assert!(
            matches!(busy, Err(Error::ChannelBusy { band: Band::A })),
            "{busy:?}"
        );
        let waited = begun.elapsed();
        assert!(waited < Duration::from_secs(1), "given up after {waited:?}");
        data.radio().set_squelch(Band::A, closed).await?;
        data.send(Band::A, b"with a closed squelch").await?;
        Ok(())
    })
    .await?;
    let expected = [call(b"after 10 s"), call(b"with a closed squelch")];
    assert_eq!(calls, expected);
    Ok(())
}

/// With these settings the radio answers a call to its callsign, and sends its
/// position every twelve seconds. In data mode it does neither. So the calls
/// there are those of the program.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn in_data_mode_only_the_program_begins_calls() -> TestResult {
    let changes = [
        Setting::DvAutoReply.to("On")?.allow_transmit(),
        Setting::DvAutoReplyTiming.to("Immediate")?,
        Setting::DvGpsInfoInFrame.to("On")?,
        Setting::DvGpsAutoTx.to("0.2 min")?.allow_transmit(),
    ];
    let emulated = dv_radio(changes, Port::PanelUsb).await?;
    let mut vehicle = Vehicle::of(emulated.clone());
    let question = DataCall {
        header: DstarHeader {
            ur_call: FROM_W1AW.my_call,
            ..FROM_N0CALL
        },
        data: b"Where are you?".to_vec(),
    };

    emulated.receive_data_call(Band::A, question.clone())?;
    let _packets = vehicle.drive(100, 30).await?;
    let calls = emulated.take_sent_calls()?;
    let answers = |call: &&SentCall| call.header.ur_call == FROM_N0CALL.my_call;
    assert_eq!(calls.iter().filter(answers).count(), 1, "{calls:?}");
    assert_eq!(calls.len(), 3, "and two positions: {calls:?}");

    // The answer would be due 0.3 seconds after the beginning of each question.
    let texts: Vec<_> = (0..6).map(|number| format!("number {number}")).collect();
    let (_radio, calls) = run(&emulated, async |data| {
        for text in &texts {
            let sending = async {
                emulated.receive_data_call(Band::A, question.clone())?;
                sleep(Duration::from_secs(3)).await;
                data.send(Band::A, text.as_bytes()).await?;
                Ok::<(), Failure>(())
            };
            let (driven, sent) = tokio::join!(vehicle.drive(100, 7), sending);
            let _packets = driven?;
            sent?;
        }
        let heard = receive_all(data).await?;
        assert_eq!(heard, question.data.repeat(texts.len()), "every question");
        Ok(())
    })
    .await?;
    let expected: Vec<_> = texts.iter().map(|text| call(text.as_bytes())).collect();
    assert_eq!(calls, expected);
    Ok(())
}
