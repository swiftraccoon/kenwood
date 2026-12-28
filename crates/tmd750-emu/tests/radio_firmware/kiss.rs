//! KISS mode, in which a program has the packets of the radio.

use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_tmd750::error::ProtocolError;
use kenwood_tmd750::types::{
    Frequency, PacketDataRate, SelectableMode, SelectableTncMode, TncMode, TncState, TuningMode,
};
use kenwood_tmd750::{Band, Error, KissSession, Radio, Setting, tm_d750};
use kenwood_transport::{Transport, TransportError};
use kiss_link::{
    DataRate, Duplex, KissLink, KissLinkError, KissSettings, Persistence, Received, SlotTime,
    TxDelay, TxTail,
};
use kiss_tnc::{FEND, FESC};
use tmd750_emu::radio::{Connection, EmulatedRadio, Port};

use crate::engine::store_a_repeater;
use crate::support::{
    Failure, Findings, TestResult, change_settings, connect, find_radio, packet, switch_off_and_on,
    switch_on,
};

/// A line that takes some milliseconds for a frame, so that a call can be
/// dropped in the middle of one. The radio gets it in pieces of 30 bytes.
#[derive(Debug)]
pub(crate) struct SlowLine(pub(crate) Connection);

impl Transport for SlowLine {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        for piece in data.chunks(30) {
            self.0.write(piece).await?;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        Ok(())
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        self.0.read(buffer).await
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        self.0.close()
    }
}

/// Repeat a call that is dropped wherever it waits, until it is complete. Gives
/// its result and how often it was dropped.
macro_rules! drop_until_done {
    ($call:expr) => {{
        let mut dropped = 0;
        loop {
            match tokio::time::timeout(Duration::ZERO, $call).await {
                Ok(result) => break (result, dropped),
                Err(_elapsed) => dropped += 1,
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }};
}

/// A radio that has its packets on this port in KISS mode.
async fn radio_with(kiss_port: &str) -> Result<EmulatedRadio, Failure> {
    let emulated = switch_on()?;
    change_settings(&emulated, [Setting::KissInterface.to(kiss_port)?]).await?;
    Ok(emulated)
}

/// A packet that has every byte that KISS escapes. Thirty of them fill the
/// rings of the radio more than once.
fn packet_number(number: u8) -> Result<Ax25Packet, Failure> {
    let information: Vec<u8> = [FEND, FESC, 0x00, number]
        .into_iter()
        .chain(std::iter::repeat_n(number, 200 + usize::from(number)))
        .collect();
    Ok(Ax25Packet::from_bytes(&packet(information)?)?)
}

/// The error of a session that did not begin, with the radio.
async fn refused(
    radio: Radio<Connection>,
    band: Band,
) -> Result<(Radio<Connection>, Error), Failure> {
    match radio.enter_kiss(band).await {
        Ok(_session) => Err("KISS mode began".into()),
        Err(failed) => Ok(failed.into_parts()),
    }
}

/// Whether the radio sends a packet for this session.
async fn sends(
    emulated: &EmulatedRadio,
    kiss: &mut KissSession<Connection>,
) -> Result<bool, Failure> {
    let packet = packet_number(1)?;
    kiss.send_packet(&packet).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let sent = emulated.take_sent_packets()?;
    assert!(
        sent.iter().all(|sent| *sent == packet.to_bytes()),
        "this packet or none"
    );
    Ok(!sent.is_empty())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn listening_at_both_packet_rates_leaves_the_transmitter_idle() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let before = radio.get_tnc_mode().await?;
    for rate in [PacketDataRate::Bps1200, PacketDataRate::Bps9600] {
        radio.set_packet_data_rate(rate).await?;
        let mut kiss = radio.enter_kiss(Band::B).await?;
        for number in 0..12 {
            let heard = packet_number(number)?;
            emulated.receive_packet(&heard.to_bytes())?;
            let received = tokio::time::timeout(Duration::from_secs(3), kiss.receive()).await??;
            assert_eq!(
                received,
                Received::Packet(heard),
                "{rate:?} packet {number}"
            );
        }
        let quiet = tokio::time::timeout(Duration::from_secs(1), kiss.receive()).await;
        assert!(
            quiet.is_err(),
            "unexpected trailing frame at {rate:?}: {quiet:?}"
        );
        radio = kiss.exit().await?;
        assert_eq!(radio.get_tnc_mode().await?, before, "data band restored");
        assert_eq!(
            radio.get_packet_data_rate().await?,
            rate,
            "Menu 505 unchanged"
        );
        assert!(
            radio.identify().await?.is_write_target(),
            "CAT works after exit"
        );
        assert!(
            emulated.take_sent_packets()?.is_empty(),
            "receive only at {rate:?}"
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_packet_arrives_once_while_calls_are_dropped() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let radio = Radio::new(SlowLine(emulated.connect(Port::PanelUsb).await?));
    let mut kiss = radio.enter_kiss(Band::A).await?;

    let mut dropped = 0;
    for number in 0..30 {
        let heard = packet_number(number)?;
        emulated.receive_packet(&heard.to_bytes())?;
        let (received, times) = drop_until_done!(kiss.receive());
        assert_eq!(received?, Received::Packet(heard), "packet {number}");
        dropped += times;
    }
    assert!(dropped >= 30, "receiving was dropped {dropped} times");

    dropped = 0;
    for first in (0..30).step_by(5) {
        let packets: Vec<_> = (first..first + 5)
            .map(packet_number)
            .collect::<Result<_, _>>()?;
        for packet in &packets {
            kiss.queue_packet(packet)?;
        }
        let (sent, times) = drop_until_done!(kiss.flush());
        sent?;
        dropped += times;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let sent = emulated.take_sent_packets()?;
        assert!(sent.is_empty(), "the first one is on the air");
        // Five times 260 bytes are 10,400 bits at 1,200 bit/s.
        tokio::time::sleep(Duration::from_secs(10)).await;
        let expected: Vec<_> = packets.iter().map(Ax25Packet::to_bytes).collect();
        assert_eq!(emulated.take_sent_packets()?, expected, "from {first} on");
    }
    assert!(dropped > 30, "sending was dropped {dropped} times");

    let mut radio = kiss.exit().await?;
    let off = TncState {
        mode: TncMode::Off,
        data_band: Band::A,
    };
    assert_eq!(radio.get_tnc_mode().await?, off, "commands again");
    Ok(())
}

/// The radio loses what is too much at once, and a packet that comes while it
/// turns its transmitter on. After that packet it transmits nothing more until
/// KISS mode ends.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn packets_that_come_close_together_can_be_lost() -> TestResult {
    // Longer than all packets of a step are on the air.
    const ALL_SENT: Duration = Duration::from_secs(30);
    let emulated = radio_with("USB (Panel)").await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    for (count, length, fits) in [(10, 230, true), (4, 1_000, false)] {
        let mut kiss = radio.enter_kiss(Band::A).await?;
        let packet = Ax25Packet::from_bytes(&packet(vec![0x55; length])?)?;
        for _ in 0..count {
            kiss.queue_packet(&packet)?;
        }
        kiss.flush().await?;
        tokio::time::sleep(ALL_SENT).await;
        let sent = emulated.take_sent_packets()?;
        let whole = sent.iter().filter(|sent| **sent == packet.to_bytes());
        assert_eq!(whole.count() == count, fits, "{count} times {length} bytes");
        radio = kiss.exit().await?;
        // The radio may have a part of a packet, and transmits it now.
        tokio::time::sleep(ALL_SENT).await;
        let _part = emulated.take_sent_packets()?;
    }

    // The first packet goes on the air after about 100 ms.
    let first = packet_number(0)?;
    let short = Ax25Packet::from_bytes(&packet("one of ten")?)?;
    for (wait, what, fits) in [
        (90, "while the transmitter goes on", false),
        (200, "while it is on", true),
    ] {
        let mut kiss = radio.enter_kiss(Band::A).await?;
        kiss.send_packet(&first).await?;
        tokio::time::sleep(Duration::from_millis(wait)).await;
        for _ in 0..10 {
            kiss.send_packet(&short).await?;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(ALL_SENT).await;
        let sent = emulated.take_sent_packets()?;
        assert_eq!(sent.len() == 11, fits, "ten packets {what}");
        assert_eq!(sends(&emulated, &mut kiss).await?, fits, "{what}: one more");
        radio = kiss.exit().await?;
    }
    Ok(())
}

/// After KISS mode the radio transmits the packets that its transmitter has
/// got, and refuses to change the TNC meanwhile.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_transmits_after_the_end_of_kiss_mode() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let packets: Vec<_> = (0..5).map(packet_number).collect::<Result<_, _>>()?;
    for (wait, all) in [(0, false), (200, true)] {
        let mut kiss = radio.enter_kiss(Band::B).await?;
        for packet in &packets {
            kiss.queue_packet(packet)?;
        }
        kiss.flush().await?;
        tokio::time::sleep(Duration::from_millis(wait)).await;
        let mut after = kiss.exit().await?;
        let off = TncState {
            mode: TncMode::Off,
            data_band: Band::B,
        };
        assert_eq!(after.get_tnc_mode().await?, off, "band A is refused");
        let (returned, error) = refused(after, Band::A).await?;
        assert!(
            matches!(error, Error::Protocol(ProtocolError::NotAvailable { .. })),
            "{error:?}"
        );
        radio = returned;

        tokio::time::sleep(Duration::from_secs(10)).await;
        let sent = emulated.take_sent_packets()?;
        let expected: Vec<_> = packets.iter().map(Ax25Packet::to_bytes).collect();
        assert!(expected.starts_with(&sent), "after {wait} ms: in order");
        assert_eq!(sent.len() == 5, all, "after {wait} ms: {}", sent.len());
        let mut kiss = radio.enter_kiss(Band::A).await?;
        assert!(sends(&emulated, &mut kiss).await?, "KISS mode again");
        radio = kiss.exit().await?;
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn kiss_mode_begins_and_ends_on_either_band() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let settings = KissSettings {
        tx_delay: Some(TxDelay::from_milliseconds(TxDelay::MAX_MILLISECONDS)?),
        persistence: Some(Persistence::new(u8::MAX)),
        slot_time: Some(SlotTime::from_milliseconds(SlotTime::MAX_MILLISECONDS)?),
        tx_tail: Some(TxTail::from_milliseconds(TxTail::MAX_MILLISECONDS)?),
        duplex: Some(Duplex::Full),
        data_rate: Some(DataRate::Bps9600),
    };
    for (band, before, band_before) in [
        (Band::A, SelectableTncMode::Aprs, Band::B),
        (Band::B, SelectableTncMode::Off, Band::A),
        (Band::B, SelectableTncMode::Off, Band::B),
    ] {
        radio.set_tnc_mode(before, band_before).await?;
        let mut kiss = radio.enter_kiss(band).await?;
        let expected = TncState {
            mode: before.into(),
            data_band: band_before,
        };
        assert_eq!(kiss.tnc_before(), expected, "before");
        kiss.configure(&settings).await?;
        assert!(
            sends(&emulated, &mut kiss).await?,
            "a packet on band {band}"
        );
        radio = kiss.exit().await?;
        let off = TncState {
            mode: TncMode::Off,
            data_band: band_before,
        };
        assert_eq!(radio.get_tnc_mode().await?, off, "after");
    }
    Ok(())
}

/// The radio keeps the band of `TN` as Menu 506, and refuses a band in DV mode.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_menu_names_the_data_band_of_before() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let mut tm_d750 = find_radio(&emulated).await?;
    let menu = tm_d750.read_setting(Setting::AprsDataBand).await?;
    assert_eq!(menu, "A Band", "a new radio");

    let kiss = tm_d750.enter_kiss(Band::B).await?;
    drop(kiss.exit().await?);
    let menu = tm_d750.read_setting(Setting::AprsDataBand).await?;
    assert_eq!(menu, "A Band", "after a session on band B");

    // The program does not end KISS mode.
    drop(tm_d750.enter_kiss(Band::B).await?);
    let menu = tm_d750.read_setting(Setting::AprsDataBand).await?;
    assert_eq!(menu, "B Band", "after a program was stopped");

    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio
        .set_operating_mode(Band::B, SelectableMode::Dv)
        .await?;
    let mut radio = radio.enter_kiss(Band::A).await?.exit().await?;
    let off = TncState {
        mode: TncMode::Off,
        data_band: Band::A,
    };
    assert_eq!(radio.get_tnc_mode().await?, off, "band B is in DV mode");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn only_the_port_of_menu_984_gets_the_packets() -> TestResult {
    let emulated = radio_with("USB (Main Unit)").await?;
    for port in [Port::PanelUsb, Port::Bluetooth] {
        let mut radio = connect(&emulated, port).await?;
        for before in [SelectableTncMode::Aprs, SelectableTncMode::Off] {
            radio.set_tnc_mode(before, Band::B).await?;
            let (returned, error) = refused(radio, Band::A).await?;
            assert!(matches!(error, Error::KissOnOtherPort), "{error:?}");
            radio = returned;
            let expected = TncState {
                mode: before.into(),
                data_band: Band::B,
            };
            assert_eq!(radio.get_tnc_mode().await?, expected, "as before");
        }
    }

    let emulated = radio_with("Bluetooth").await?;
    let kiss = connect(&emulated, Port::Bluetooth).await?;
    let mut kiss = kiss.enter_kiss(Band::A).await?;
    let mut panel = connect(&emulated, Port::PanelUsb).await?;
    let on = TncState {
        mode: TncMode::Kiss,
        data_band: Band::A,
    };
    assert_eq!(panel.get_tnc_mode().await?, on, "seen at the other port");
    let beacons = panel.toggle_aprs_beacons().await;
    assert!(beacons.is_err(), "the radio sends no beacons: {beacons:?}");
    let (returned, error) = refused(panel, Band::A).await?;
    assert!(matches!(error, Error::KissOnOtherPort), "{error:?}");
    assert!(sends(&emulated, &mut kiss).await?, "it goes on");

    // Another port can end it, but only with the command.
    panel = returned;
    panel.end_kiss().await?;
    assert_eq!(panel.get_tnc_mode().await?, on, "still on");
    assert!(sends(&emulated, &mut kiss).await?, "it goes on");
    panel.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    let mut radio = Radio::new(kiss.into_transport());
    let identity = radio.identify().await?;
    assert!(identity.is_write_target(), "commands at the first port");
    Ok(())
}

/// The panel has the commands, and another program the packets over Bluetooth.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn another_program_has_the_packets_while_this_one_sends_commands() -> TestResult {
    let emulated = radio_with("Bluetooth").await?;
    let mut panel = connect(&emulated, Port::PanelUsb).await?;
    let mut other = KissLink::new(emulated.connect(Port::Bluetooth).await?);
    for band in [Band::A, Band::A, Band::B, Band::A] {
        panel.start_kiss_on_other_port(band).await?;
        let on = TncState {
            mode: TncMode::Kiss,
            data_band: band,
        };
        assert_eq!(panel.get_tnc_mode().await?, on, "commands at the panel");

        let packet = packet_number(1)?;
        other.send_packet(&packet).await?;
        tokio::time::sleep(Duration::from_secs(3)).await;
        let sent = emulated.take_sent_packets()?;
        assert_eq!(sent, [packet.to_bytes()], "a packet of the other program");
        emulated.receive_packet(&packet.to_bytes())?;
        let received = other.receive().await?;
        assert_eq!(received, Received::Packet(packet), "a packet for it");
    }

    panel.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    let mut bluetooth = Radio::new(other.into_transport());
    let identity = bluetooth.identify().await?;
    assert!(identity.is_write_target(), "commands over Bluetooth");

    // Menu 984 names the port of this connection.
    for before in [SelectableTncMode::Aprs, SelectableTncMode::Off] {
        bluetooth.set_tnc_mode(before, Band::B).await?;
        let refused = bluetooth.start_kiss_on_other_port(Band::A).await;
        assert!(matches!(refused, Err(Error::KissOnThisPort)), "{refused:?}");
        let expected = TncState {
            mode: before.into(),
            data_band: Band::B,
        };
        assert_eq!(bluetooth.get_tnc_mode().await?, expected, "as before");
    }
    Ok(())
}

/// After calls that were dropped, `end_kiss` makes this port take commands,
/// whichever port has the packets.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn commands_go_on_after_dropped_calls() -> TestResult {
    let mut findings = Findings::default();
    for kiss_port in ["USB (Panel)", "Bluetooth"] {
        let emulated = radio_with(kiss_port).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        for ms in (0..=60).step_by(2).chain((64..=240).step_by(16)) {
            let what = format!("{kiss_port}, dropped after {ms} ms");
            let limit = Duration::from_millis(ms);
            let start = radio.start_kiss_on_other_port(Band::A);
            let _dropped = tokio::time::timeout(limit, start).await;
            let _dropped = tokio::time::timeout(limit, radio.end_kiss()).await;
            let _ended = findings.value(&what, radio.end_kiss().await);
            let set = radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await;
            let _done = findings.value(&what, set);
            let off = TncState {
                mode: TncMode::Off,
                data_band: Band::A,
            };
            findings.equal(&what, radio.get_tnc_mode().await, &off);
        }
    }
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn kiss_mode_needs_fm() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    for mode in [SelectableMode::Dv, SelectableMode::Am] {
        radio.set_operating_mode(Band::A, mode).await?;
        let (returned, error) = refused(radio, Band::A).await?;
        assert!(
            matches!(error, Error::KissNeedsFm { band: Band::A }),
            "{mode:?}: {error:?}"
        );
        radio = returned;
    }
    for mode in [SelectableMode::Fm, SelectableMode::Nfm] {
        radio.set_operating_mode(Band::A, mode).await?;
        radio = radio.enter_kiss(Band::A).await?.exit().await?;
    }
    Ok(())
}

/// Send a part of the first packet, as a program that is stopped does. Gives
/// the packet that the radio makes of this part.
async fn begin_packet(connection: &mut Connection) -> Result<Vec<u8>, Failure> {
    const PART: &[u8] = b"a part of a packet";
    let begun = [&[FEND, 0x00], PART].concat();
    connection.write(&begun).await?;
    Ok(PART.to_vec())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn kiss_mode_is_ended_from_every_state() -> TestResult {
    let mut emulated = radio_with("USB (Panel)").await?;
    // KISS mode is off.
    let mut radio = Radio::new(emulated.connect(Port::PanelUsb).await?);
    radio.end_kiss().await?;
    let mut kiss = radio.enter_kiss(Band::A).await?;
    assert!(sends(&emulated, &mut kiss).await?, "it was off");

    // Between two frames.
    let mut radio = Radio::new(kiss.into_transport());
    let silent = radio.identify().await;
    assert!(matches!(silent, Err(Error::Timeout { .. })), "{silent:?}");
    radio.end_kiss().await?;
    kiss = radio.enter_kiss(Band::A).await?;
    assert!(sends(&emulated, &mut kiss).await?, "between two frames");

    // In the middle of a frame.
    let mut connection = kiss.into_transport();
    let part = begin_packet(&mut connection).await?;
    let mut radio = Radio::new(connection);
    radio.end_kiss().await?;
    assert_eq!(emulated.take_sent_packets()?, [part], "the radio sends it");
    kiss = radio.enter_kiss(Band::A).await?;
    assert!(sends(&emulated, &mut kiss).await?, "in a frame");

    // After the radio was switched off and on, and packets came in.
    drop(kiss);
    emulated = switch_off_and_on(emulated)?;
    let connection = emulated.connect(Port::PanelUsb).await?;
    for number in 0..5 {
        emulated.receive_packet(&packet_number(number)?.to_bytes())?;
    }
    let mut radio = Radio::new(connection);
    radio.end_kiss().await?;
    kiss = radio.enter_kiss(Band::A).await?;
    assert!(sends(&emulated, &mut kiss).await?, "after a start");
    let mut radio = kiss.exit().await?;
    assert!(radio.identify().await?.is_write_target(), "a command");
    Ok(())
}

/// When another port has used a command last, the `?` for the bytes that end
/// KISS mode goes there, and the first question at this port has no answer.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn kiss_mode_is_ended_while_another_port_has_the_commands() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let mut other = connect(&emulated, Port::Bluetooth).await?;
    let level = other.get_squelch(Band::A).await?;
    let mut radio = Radio::new(emulated.connect(Port::PanelUsb).await?);
    radio.end_kiss().await?;
    assert_eq!(other.get_squelch(Band::A).await?, level, "it was off");

    for is_in_a_frame in [false, true] {
        let mut connection = radio.enter_kiss(Band::A).await?.into_transport();
        if is_in_a_frame {
            let _part = begin_packet(&mut connection).await?;
        }
        drop(connection);
        assert_eq!(other.get_squelch(Band::A).await?, level, "meanwhile");
        radio = find_radio(&emulated).await?.connect().await?;
        let tnc = radio.get_tnc_mode().await?;
        assert_eq!(tnc.mode, TncMode::Off, "in a frame: {is_in_a_frame}");
        assert_eq!(other.get_squelch(Band::A).await?, level, "after that");
    }
    Ok(())
}

/// DV, DR and AM on the data band turn the TNC off, APRS and KISS mode alike,
/// and the radio does not turn it on there. FM does not turn it on again.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn other_modes_of_the_data_band_turn_the_tnc_off() -> TestResult {
    let emulated = radio_with("Bluetooth").await?;
    store_a_repeater(&emulated).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let start = radio.get_frequency(Band::A).await?;
    let mut findings = Findings::default();
    for is_kiss in [false, true] {
        for change in ["DV", "DR", "AM", "the air band"] {
            if is_kiss {
                radio.start_kiss_on_other_port(Band::A).await?;
            } else {
                radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;
            }
            match change {
                "DV" => radio.set_operating_mode(Band::A, SelectableMode::Dv).await,
                "DR" => {
                    let tuning = TuningMode::DStarRepeater;
                    radio.set_tuning_mode(Band::A, tuning).await
                }
                "AM" => radio.set_operating_mode(Band::A, SelectableMode::Am).await,
                _ => {
                    let frequency = Frequency::new(121_500_000)?;
                    radio.set_frequency(Band::A, frequency).await
                }
            }?;
            let off = TncState {
                mode: TncMode::Off,
                data_band: Band::A,
            };
            let what = format!("KISS mode {is_kiss}, then {change}");
            findings.equal(&what, radio.get_tnc_mode().await, &off);
            let again = radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await;
            findings.refused(&what, again);
            radio.set_tuning_mode(Band::A, TuningMode::Vfo).await?;
            radio.set_frequency(Band::A, start).await?;
            radio
                .set_operating_mode(Band::A, SelectableMode::Fm)
                .await?;
            let what = format!("{what}, then FM");
            findings.equal(what, radio.get_tnc_mode().await, &off);
        }
    }
    findings.conclude()
}

/// In APRS mode the radio acknowledges a message for its callsign that has a
/// number, also when it sends beacons only on command. TX Inhibit prevents
/// that.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_message_is_acknowledged_in_aprs_mode() -> TestResult {
    let mut findings = Findings::default();
    for inhibit in ["Off", "On"] {
        let emulated = switch_on()?;
        let changes = [
            Setting::AprsMyCallsign.to("N0CALL-7")?,
            Setting::AprsBeaconMethod.to("Manual")?,
            Setting::TxInhibit.to(inhibit)?.allow_transmit(),
        ];
        change_settings(&emulated, changes).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;
        for (message, acknowledgement) in [
            (":N0CALL-7 :without a number", None),
            (":N0CALL-8 :for another station{11", None),
            (":N0CALL-7 :with a number{12", Some(":W1AW-7   :ack12\r")),
        ] {
            emulated.receive_packet(&packet(message)?)?;
            tokio::time::sleep(Duration::from_secs(20)).await;
            let mut sent = Vec::new();
            for packet in emulated.take_sent_packets()? {
                let packet = Ax25Packet::from_bytes(&packet)?;
                sent.push(String::from_utf8_lossy(packet.information()).into_owned());
            }
            let expected = acknowledgement.filter(|_| inhibit == "Off");
            findings.holds(
                sent.iter().map(String::as_str).eq(expected),
                format!("TX Inhibit {inhibit}, {message}: {sent:?}"),
            );
        }
    }
    findings.conclude()
}

/// One call opens the port and begins KISS mode. A program that is stopped
/// leaves KISS mode on, and the next call works all the same.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn one_call_begins_kiss_mode_and_ends_one_that_was_left_on() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let Err(error) = radio.enter_kiss(Band::A).await else {
        return Err("a new radio has the packets at the main unit".into());
    };
    assert!(
        matches!(
            error.failure(),
            tm_d750::Failure::Radio(Error::KissOnOtherPort)
        ),
        "{error}"
    );
    let to_panel = Setting::KissInterface.to("USB (Panel)")?;
    let _report = radio
        .change_settings(files.path().join("before.d750"), [to_panel])
        .await?;

    let mut kiss = radio.enter_kiss(Band::A).await?;
    assert!(sends(&emulated, &mut kiss).await?, "the first program");
    drop(kiss);
    let mut kiss = radio.enter_kiss(Band::B).await?;
    assert!(sends(&emulated, &mut kiss).await?, "the second program");
    drop(kiss);
    for number in 0..3 {
        emulated.receive_packet(&packet_number(number)?.to_bytes())?;
    }
    let interface = radio.read_setting(Setting::KissInterface).await?;
    assert_eq!(interface, "USB (Panel)", "in programming mode");

    let mut connection = radio.enter_kiss(Band::A).await?.into_transport();
    let _part = begin_packet(&mut connection).await?;
    drop(connection);
    let status = radio.read_status().await?;
    assert_eq!(status.tnc().mode, TncMode::Off, "after a part of a packet");
    let mut kiss = radio.enter_kiss(Band::A).await?;
    let _part = emulated.take_sent_packets()?;
    assert!(sends(&emulated, &mut kiss).await?, "the last program");
    Ok(())
}

/// The radio keeps a part of a frame when KISS mode is turned off at another
/// port, and goes on with it in the next KISS mode. A session begins with whole
/// frames all the same.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_is_in_step_after_another_program_was_stopped() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let mut other = connect(&emulated, Port::Bluetooth).await?;
    let radio = connect(&emulated, Port::PanelUsb).await?;
    let mut connection = radio.enter_kiss(Band::A).await?.into_transport();
    let part = begin_packet(&mut connection).await?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    other.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    assert!(emulated.take_sent_packets()?.is_empty(), "not sent yet");

    let mut kiss = Radio::new(connection).enter_kiss(Band::A).await?;
    assert_eq!(emulated.take_sent_packets()?, [part], "the radio sends it");
    assert!(sends(&emulated, &mut kiss).await?, "a whole packet");
    let mut radio = kiss.exit().await?;
    assert!(radio.identify().await?.is_write_target(), "a command");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_radio_that_is_switched_off_ends_the_session() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let radio = connect(&emulated, Port::PanelUsb).await?;
    let mut kiss = radio.enter_kiss(Band::A).await?;
    let _storage = emulated.power_off()?;
    let ended = kiss.receive().await;
    assert!(
        matches!(ended, Err(KissLinkError::Transport(_))),
        "{ended:?}"
    );
    let error = match kiss.exit().await {
        Ok(_radio) => return Err("the radio is back".into()),
        Err(failed) => Error::from(failed),
    };
    assert!(matches!(error, Error::Kiss(_)), "{error:?}");
    Ok(())
}
