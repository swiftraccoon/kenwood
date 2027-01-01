//! KISS mode, in which a program has the packets of the radio.

use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_tmd750::types::{
    BandControl, BandDisplay, Frequency, PacketDataRate, SelectableMode, SelectableTncMode,
    TncMode, TncState, TuningMode,
};
use kenwood_tmd750::{Band, Error, KissSession, Radio, Setting, tm_d750};
use kenwood_transport::{Transport, TransportError};
use kiss_link::{
    DataRate, Duplex, KissLink, KissLinkError, KissSettings, PacketPort, Persistence, Received,
    SlotTime, TxDelay, TxTail,
};
use kiss_tnc::{FEND, FESC, KissFrame};
use tmd750_emu::radio::{Connection, EmulatedRadio, Port, Transmission};
use tmd750_fw::release::FirmwareVersion;
use tokio::time::Instant;

use super::engine::{is_refused, store_a_repeater};
use super::silence::{answer, expect_echoes};
use super::support::{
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

/// With these values the radio transmits as soon as the channel is free, and a
/// session waits less between two packets.
fn soon() -> Result<KissSettings, Failure> {
    Ok(KissSettings {
        tx_delay: Some(TxDelay::from_milliseconds(0)?),
        persistence: Some(Persistence::new(u8::MAX)),
        ..KissSettings::default()
    })
}

/// The connection of a session without its pace. The radio then gets all
/// packets at once.
fn without_pace(kiss: KissSession<Connection>) -> KissLink<Connection> {
    KissLink::new(kiss.into_transport())
}

/// End the KISS mode of such a connection.
async fn end(kiss: KissLink<Connection>) -> Result<Radio<Connection>, Failure> {
    let mut radio = Radio::new(kiss.into_transport());
    radio.end_kiss().await?;
    Ok(radio)
}

/// Whether the radio sends a packet that comes from here.
async fn sends(emulated: &EmulatedRadio, kiss: &mut impl PacketPort) -> Result<bool, Failure> {
    let packet = packet_number(1)?;
    kiss.queue_packet(&packet)?;
    kiss.flush().await?;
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
    kiss.configure(&soon()?).await?;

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
        let mut sent = emulated.take_sent_packets()?;
        assert_eq!(sent.len(), packets.len() - 1, "the last one is not over");
        // It has 260 bytes, which are 2,080 bits at 1,200 bit/s.
        tokio::time::sleep(Duration::from_secs(3)).await;
        sent.extend(emulated.take_sent_packets()?);
        let expected: Vec<_> = packets.iter().map(Ax25Packet::to_bytes).collect();
        assert_eq!(sent, expected, "from {first} on");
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

/// A packet with this number and this many bytes of information.
fn numbered(number: usize, length: usize) -> Result<Ax25Packet, Failure> {
    let mut information = format!(">{number:03}").into_bytes();
    information.resize(length, b'x');
    Ok(Ax25Packet::from_bytes(&packet(information)?)?)
}

/// The packets that go out until the transmitter has been off for two seconds.
///
/// With firmware 1.02 it can stay on after any packet. In the emulator that was
/// about one packet in 2,000. A test that meets it fails here.
async fn all_sent(emulated: &EmulatedRadio) -> Result<Vec<Vec<u8>>, Failure> {
    let begun = Instant::now();
    let mut last = begun;
    while last.elapsed() < Duration::from_secs(2) {
        if emulated.is_transmitting()? {
            last = Instant::now();
        }
        if begun.elapsed() > Duration::from_secs(120) {
            return Err("the transmitter stays on".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(emulated.take_sent_packets()?)
}

/// Send packets at once.
async fn send_at_once(kiss: &mut KissLink<Connection>, packets: &[Ax25Packet]) -> TestResult {
    for packet in packets {
        kiss.queue_packet(packet)?;
    }
    kiss.flush().await?;
    Ok(())
}

/// How many of these packets go out. They have to be the first ones, whole and
/// in order, and nothing else goes out.
async fn count_sent(emulated: &EmulatedRadio, packets: &[Ax25Packet]) -> Result<usize, Failure> {
    let sent = all_sent(emulated).await?;
    let count = sent.len();
    let first = packets.iter().take(count).map(Ax25Packet::to_bytes);
    if sent.into_iter().eq(first) {
        Ok(count)
    } else {
        Err(format!("{count} packets went out, and not the first ones").into())
    }
}

/// While the radio transmits, its packets have room for 4,096 bytes in all,
/// with the one that is on the air. The radio loses the first one that does not
/// fit, and sends no other one after that until KISS mode ends.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_radio_that_transmits_has_room_for_4096_bytes() -> TestResult {
    const ROOM: usize = 4_096;
    let emulated = radio_with("USB (Panel)").await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let first = numbered(0, 1_000)?;
    for length in [1_000, 230, 20] {
        let room = ROOM - first.to_bytes().len();
        let fits = room / numbered(1, length)?.to_bytes().len();
        for count in [fits, fits + 1] {
            let what = format!("{count} packets with {length} bytes");
            let more = (1..=count).map(|number| numbered(number, length));
            let more = more.collect::<Result<Vec<_>, _>>()?;
            let mut kiss = without_pace(radio.enter_kiss(Band::A).await?);
            kiss.send_packet(&first).await?;
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert!(emulated.is_transmitting()?, "{what}: before them");
            send_at_once(&mut kiss, &more).await?;
            let all = [vec![first.clone()], more].concat();
            assert_eq!(count_sent(&emulated, &all).await?, 1 + fits, "{what}");
            let goes_on = sends(&emulated, &mut kiss).await?;
            assert_eq!(goes_on, count == fits, "{what}: one more");
            radio = end(kiss).await?;
        }
    }
    Ok(())
}

/// Of packets that come at once, only a few are certain to go out. The radio
/// takes one after the other, and turns its transmitter on for the first one
/// meanwhile, here after about 110 ms. Of those that come then and later it
/// loses some, whole ones. In a new KISS mode it sends all packets again.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn only_a_few_packets_at_once_go_out() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    for (count, length, is_all) in [
        (2, 1_000, true),
        // These have more than 4,096 bytes.
        (4, 1_000, false),
        (6, 230, true),
        // These have less.
        (15, 230, false),
        (8, 20, true),
        (30, 20, false),
        (8, 20, true),
    ] {
        let what = format!("{count} packets with {length} bytes");
        let packets = (0..count).map(|number| numbered(number, length));
        let packets = packets.collect::<Result<Vec<_>, _>>()?;
        let mut kiss = without_pace(radio.enter_kiss(Band::A).await?);
        send_at_once(&mut kiss, &packets).await?;
        let sent = all_sent(&emulated).await?;
        assert_eq!(sent.len() == count, is_all, "{what}: {} go out", sent.len());
        let mut packets = packets.iter().map(Ax25Packet::to_bytes);
        let in_order = sent
            .iter()
            .all(|sent| packets.any(|packet| packet == *sent));
        assert!(in_order, "{what}: whole and in order");
        radio = end(kiss).await?;
    }
    Ok(())
}

/// A session gives the radio one packet after the other, each when the one
/// before it must be over. So all of them go out, however many there are.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn every_packet_of_a_session_goes_out() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let radio = connect(&emulated, Port::PanelUsb).await?;
    let mut kiss = radio.enter_kiss(Band::A).await?;
    for (count, settings) in [(8, KissSettings::default()), (30, soon()?)] {
        kiss.configure(&settings).await?;
        let packets = (0..count).map(|number| numbered(number, 20));
        let packets = packets.collect::<Result<Vec<_>, _>>()?;
        for packet in &packets {
            kiss.queue_packet(packet)?;
        }
        kiss.flush().await?;
        let sent = count_sent(&emulated, &packets).await?;
        assert_eq!(sent, count, "with {settings:?}");
    }
    let _radio = kiss.exit().await?;
    Ok(())
}

/// When the transmitter goes on from now on, and when it goes off again.
async fn switched(emulated: &EmulatedRadio) -> Result<[Duration; 2], Failure> {
    let begun = Instant::now();
    let mut moments = [Duration::ZERO; 2];
    for (moment, is_on) in moments.iter_mut().zip([true, false]) {
        while emulated.is_transmitting()? != is_on {
            if begun.elapsed() > Duration::from_secs(5) {
                return Err(format!("the transmitter is not on: {is_on}").into());
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        *moment = begun.elapsed();
    }
    Ok(moments)
}

/// A single short packet can be lost, too, when it comes while the radio turns
/// its transmitter on for another one, and with firmware 1.02 right before the
/// transmitter goes off. The radio sends no other one after that either.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_packet_can_be_lost_while_the_transmitter_is_switched() -> TestResult {
    let packets = [numbered(0, 20)?, numbered(1, 20)?];
    let [first, second] = &packets;
    let emulated = radio_with("USB (Panel)").await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut kiss = without_pace(radio.enter_kiss(Band::A).await?);
    kiss.send_packet(first).await?;
    let usual = switched(&emulated).await?;
    assert_eq!(count_sent(&emulated, &packets).await?, 1, "the first one");
    radio = end(kiss).await?;

    for (switch, usual) in usual.into_iter().enumerate() {
        let start = usual.saturating_sub(Duration::from_millis(40));
        // When the lost ones came, and when the transmitter was switched.
        let mut lost = Vec::new();
        for later in (0..=64).step_by(2) {
            let moment = start + Duration::from_millis(later);
            let mut kiss = without_pace(radio.enter_kiss(Band::A).await?);
            kiss.send_packet(first).await?;
            let send = async {
                tokio::time::sleep(moment).await;
                kiss.send_packet(second).await
            };
            let (moments, written) = tokio::join!(switched(&emulated), send);
            written?;
            let is_lost = count_sent(&emulated, &packets).await? < packets.len();
            if is_lost {
                let switched = moments?.into_iter().nth(switch).unwrap_or_default();
                lost.push((moment, switched));
            }
            let goes_on = sends(&emulated, &mut kiss).await?;
            assert_eq!(
                goes_on, !is_lost,
                "{moment:?} after the first one: one more"
            );
            radio = end(kiss).await?;
        }
        let what = ["on", "off"].get(switch).copied().unwrap_or_default();
        let is_safe = what == "off" && crate::VERSION != FirmwareVersion::V102;
        assert_eq!(lost.is_empty(), is_safe, "{what}: {lost:?}");
        let is_near = lost.iter().all(|&(moment, switched)| {
            let before = switched.saturating_sub(Duration::from_millis(32));
            (before..=switched + Duration::from_millis(16)).contains(&moment)
        });
        assert!(is_near, "{what}: {lost:?}");
    }
    Ok(())
}

/// Band A on 2 m and band B on 70 cm.
fn two_places() -> Result<[Transmission; 2], Failure> {
    Ok([
        Transmission {
            band: Band::A,
            frequency: Frequency::new(144_390_000)?,
        },
        Transmission {
            band: Band::B,
            frequency: Frequency::new(440_500_000)?,
        },
    ])
}

/// When KISS mode begins on one band right after the end of a transmission on
/// the other one, the radio sends the packets of the first on the frequency of
/// the second, and does not turn its transmitter off after them. A moment later
/// all is well. No answer tells the difference.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn kiss_mode_right_after_rx_has_the_other_frequency() -> TestResult {
    let packet = KissFrame::data(packet(">Hello")?).to_bytes();
    let [a, b] = two_places()?;
    for (pause, sent) in [(100, a), (0, Transmission { band: a.band, ..b })] {
        let emulated = radio_with("Bluetooth").await?;
        let mut commands = emulated.connect(Port::PanelUsb).await?;
        let mut kiss = emulated.connect(Port::Bluetooth).await?;
        let tuned = [a, b].map(|place| {
            let band = u8::from(place.band);
            format!("FQ {band},{}", place.frequency.to_wire_string())
        });
        let [on_a, on_b] = &tuned;
        expect_echoes(&mut commands, &[on_a, on_b, "TN 0,0", "BC 1,0", "BC 0,1"]).await?;
        assert_eq!(answer(&mut commands, "TX").await?, "TX 0");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(answer(&mut commands, "RX").await?, "RX");
        tokio::time::sleep(Duration::from_millis(pause)).await;
        expect_echoes(&mut commands, &["TN 2,0"]).await?;

        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(answer(&mut commands, "FQ 0").await?, *on_a, "{pause} ms");
        let _before = emulated.take_transmissions()?;
        kiss.write(&packet).await?;
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(emulated.take_transmissions()?, [sent], "{pause} ms");
        assert_eq!(emulated.is_transmitting()?, sent != a, "{pause} ms");
    }
    Ok(())
}

/// Transmit voice on a band while the TNC is off, or send a beacon there. This
/// returns right after the end of that.
async fn transmit_first(
    radio: &mut Radio<Connection>,
    is_voice: bool,
    band: Band,
) -> Result<(), Error> {
    if is_voice {
        radio.set_tnc_mode(SelectableTncMode::Off, band).await?;
        radio.transmit_for(band, Duration::from_millis(300)).await
    } else {
        radio.set_tnc_mode(SelectableTncMode::Aprs, band).await?;
        radio.send_aprs_beacon().await
    }
}

/// Begin KISS mode for another port, or APRS mode, as soon as the radio takes
/// that, which is within a second.
async fn turn_tnc_on(radio: &mut Radio<Connection>, is_kiss: bool, band: Band) -> TestResult {
    let begun = Instant::now();
    loop {
        let turned_on = if is_kiss {
            radio.start_kiss_on_other_port(band).await
        } else {
            radio.set_tnc_mode(SelectableTncMode::Aprs, band).await
        };
        if !is_refused(&turned_on) || begun.elapsed() > Duration::from_secs(1) {
            return Ok(turned_on?);
        }
    }
}

/// The library can turn the TNC on as soon as a transmission on the other band
/// has ended, one of its own or a beacon. The next packet then goes out on the
/// frequency of the data band.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_tnc_can_be_turned_on_right_after_a_transmission() -> TestResult {
    let packet = Ax25Packet::from_bytes(&packet(">Hello")?)?;
    let [a, b] = two_places()?;
    for [data, other] in [[a, b], [b, a]] {
        let emulated = switch_on()?;
        let changes = [
            Setting::KissInterface.to("Bluetooth")?,
            Setting::AprsMyCallsign.to("N0CALL-7")?,
            Setting::MyPosition.to("My Position 1")?,
            Setting::AprsBeaconMethod.to("Manual")?,
        ];
        change_settings(&emulated, changes).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let mut kiss = KissLink::new(emulated.connect(Port::Bluetooth).await?);
        for place in [a, b] {
            radio.set_frequency(place.band, place.frequency).await?;
        }
        for (is_voice, is_kiss) in [(true, true), (true, false), (false, true), (false, false)] {
            for milliseconds in (0..=40).step_by(4) {
                transmit_first(&mut radio, is_voice, other.band).await?;
                tokio::time::sleep(Duration::from_millis(milliseconds)).await;
                turn_tnc_on(&mut radio, is_kiss, data.band).await?;
                let _before = emulated.take_transmissions()?;
                if is_kiss {
                    kiss.send_packet(&packet).await?;
                } else {
                    radio.send_aprs_beacon().await?;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
                let what = format!(
                    "band {}, voice before: {is_voice}, {milliseconds} ms, KISS mode: {is_kiss}",
                    data.band
                );
                assert_eq!(emulated.take_transmissions()?, [data], "{what}");
                assert!(!emulated.is_transmitting()?, "{what}: it ends");
            }
        }
    }
    Ok(())
}

/// All transmissions since the last question were on band B.
fn expect_only_band_b(emulated: &EmulatedRadio) -> TestResult {
    let sent = emulated.take_transmissions()?;
    let is_there = !sent.is_empty() && sent.iter().all(|sent| sent.band == Band::B);
    assert!(is_there, "{sent:?}");
    Ok(())
}

/// After KISS mode the radio transmits all packets that it has got, on the band
/// of KISS mode. It refuses to change the TNC meanwhile.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_transmits_after_the_end_of_kiss_mode() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let radio = connect(&emulated, Port::PanelUsb).await?;
    let packets: Vec<_> = (0..5).map(packet_number).collect::<Result<_, _>>()?;
    let mut kiss = without_pace(radio.enter_kiss(Band::B).await?);
    let _before = emulated.take_transmissions()?;
    send_at_once(&mut kiss, &packets).await?;
    // The radio takes one after the other. When KISS mode ends, it loses those
    // that it has not taken yet.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(emulated.is_transmitting()?, "the first one");
    let mut radio = end(kiss).await?;
    assert!(emulated.take_sent_packets()?.is_empty(), "none is over");
    let changed = radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await;
    assert!(is_refused(&changed), "{changed:?}");

    let sent = count_sent(&emulated, &packets).await?;
    assert_eq!(sent, packets.len(), "after KISS mode");
    expect_only_band_b(&emulated)?;
    radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    let mut kiss = radio.enter_kiss(Band::A).await?;
    assert!(sends(&emulated, &mut kiss).await?, "KISS mode again");
    Ok(())
}

/// A session sends its queue before it ends KISS mode. On a free channel the
/// radio has transmitted all of it then, and takes the band from before.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_ends_when_its_packets_are_out() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let radio = connect(&emulated, Port::PanelUsb).await?;
    let packets: Vec<_> = (0..5).map(packet_number).collect::<Result<_, _>>()?;
    let expected: Vec<_> = packets.iter().map(Ax25Packet::to_bytes).collect();
    let mut kiss = radio.enter_kiss(Band::B).await?;
    let _before = emulated.take_transmissions()?;
    for packet in &packets {
        kiss.queue_packet(packet)?;
    }
    let mut radio = kiss.exit().await?;
    assert!(!emulated.is_transmitting()?, "the last one is over");
    assert_eq!(emulated.take_sent_packets()?, expected, "all of them");
    expect_only_band_b(&emulated)?;
    let off = TncState {
        mode: TncMode::Off,
        data_band: Band::A,
    };
    assert_eq!(radio.get_tnc_mode().await?, off, "the band of before");
    let mut kiss = radio.enter_kiss(Band::A).await?;
    assert!(sends(&emulated, &mut kiss).await?, "KISS mode again");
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
async fn kiss_mode_needs_a_band_that_is_shown_and_in_fm() -> TestResult {
    let emulated = radio_with("USB (Panel)").await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    for mode in [SelectableMode::Dv, SelectableMode::Am] {
        radio.set_operating_mode(Band::A, mode).await?;
        let (returned, error) = refused(radio, Band::A).await?;
        assert!(
            matches!(error, Error::TncNeedsFm { band: Band::A }),
            "{mode:?}: {error:?}"
        );
        radio = returned;
    }
    for mode in [SelectableMode::Fm, SelectableMode::Nfm] {
        radio.set_operating_mode(Band::A, mode).await?;
        radio = radio.enter_kiss(Band::A).await?.exit().await?;
    }
    for (shown, hidden) in [(Band::B, Band::A), (Band::A, Band::B)] {
        radio.set_band_display(BandDisplay::Dual).await?;
        let roles = BandControl {
            control: shown,
            ptt: shown,
        };
        radio.set_band_control(roles).await?;
        radio.set_band_display(BandDisplay::Single).await?;
        let (returned, error) = refused(radio, hidden).await?;
        assert!(
            matches!(error, Error::BandHidden { band } if band == hidden),
            "{hidden} is hidden: {error:?}"
        );
        radio = returned.enter_kiss(shown).await?.exit().await?;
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
            findings.holds(
                matches!(again, Err(Error::TncNeedsFm { band: Band::A })),
                format!("{what}, and again APRS mode: {again:?}"),
            );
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
