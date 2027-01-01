//! D-STAR calls that the radio receives while it is the modem of a station
//! (Terminal Mode), and the beginning and the end of D-STAR data mode. Nothing
//! goes on the air.

use std::path::Path;
use std::time::Duration;

use dstar_gateway_core::{
    AMBE_SILENCE, Callsign, DSTAR_SYNC_BYTES, DstarHeader, GpsLine, HeaderFlags, SlowDataBlock,
    SlowDataTextMessage, Suffix, VoiceFrame,
};
use kenwood_tmd750::memory::position::PositionSymbol;
use kenwood_tmd750::memory::rx_history::{ReceivedCall, RxHistory};
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::types::DvGatewayMode;
use kenwood_tmd750::{Band, Error, Radio, TmD750};
use kenwood_transport::{StreamAdapter, Transport};
use mmdvm::dstar::{DstarModem, DstarModemConfig};
use mmdvm::{AsyncModem, DstarConfiguration};
use nmea_codec::RawSentence;
use tokio::time::{interval, sleep, timeout};

use super::commands::BANDS;
use super::tasks::prepare;
use super::{Failure, Findings, TestResult};

/// How long one voice frame lasts.
const FRAME: Duration = Duration::from_millis(20);

/// How many blocks of slow data a superframe has, each in two frames.
const BLOCKS: usize = 10;

/// How long the radio may take to play the rest of a call.
const PATIENCE: Duration = Duration::from_secs(10);

/// A call of another station: silence, a message and GPS data.
struct Call {
    station: [u8; 8],
    message: SlowDataTextMessage,
    lines: Vec<GpsLine>,
}

impl Call {
    const fn header(&self) -> DstarHeader {
        let direct = Callsign::from_wire_bytes(*b"DIRECT  ");
        DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: direct,
            rpt1: direct,
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: Callsign::from_wire_bytes(self.station),
            my_suffix: Suffix::from_wire_bytes(*b"TEST"),
        }
    }

    /// The voice frames. The first of 21 has the synchronization in place of
    /// slow data. The message has the first superframe to itself, because the
    /// radio would skip GPS data that follow it there.
    fn frames(&self) -> Vec<VoiceFrame> {
        let filler = SlowDataBlock::new(0x66, [0x66; SlowDataBlock::PAYLOAD_LEN]);
        let message = self.message.blocks().into_iter();
        let message = message.chain(std::iter::repeat(filler)).take(BLOCKS);
        let blocks = message.chain(self.lines.iter().flat_map(GpsLine::blocks));
        let parts: Vec<_> = blocks.flat_map(SlowDataBlock::fragments).collect();
        let frames = parts.chunks(2 * BLOCKS).flat_map(|parts| {
            let synchronization = std::iter::once(DSTAR_SYNC_BYTES);
            synchronization.chain(parts.iter().copied())
        });
        let frames = frames.map(|slow_data| VoiceFrame {
            ambe: AMBE_SILENCE,
            slow_data,
        });
        frames.collect()
    }

    /// Send the radio this call, and wait until it has played the end.
    async fn send<S, T>(
        &self,
        modem: &mut DstarModem<S>,
        commands: &mut Radio<T>,
        findings: &mut Findings,
    ) -> TestResult
    where
        S: mmdvm::Transport + 'static,
        T: Transport,
    {
        modem.send_header(&self.header()).await?;
        let mut clock = interval(FRAME);
        for frame in self.frames() {
            let _now = clock.tick().await;
            modem.send_voice(&frame).await?;
        }
        findings.equal("in the call", commands.get_busy(Band::A).await, &true);
        modem.send_eot().await?;
        let ended = async {
            while commands.get_busy(Band::A).await? {
                sleep(FRAME).await;
            }
            Ok::<_, Failure>(())
        };
        timeout(PATIENCE, ended).await?
    }
}

/// A program has the port of the data in D-STAR data mode, and the radio goes
/// on taking commands at the port in use. Afterwards the settings are as
/// before.
///
/// Both bands are in FM, so that the radio would transmit no data. The library
/// gives it none.
pub(crate) async fn data_mode_is_on_for_a_program<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let mut radio = tm_d750.connect().await?;
    prepare(&mut radio).await?;
    radio.close().await?;
    let before = tm_d750.read_settings().await?;

    let run = tm_d750.run_dstar_data(folder.join("data.d750"), async |data| {
        for band in BANDS {
            let refused = data.send(band, b"Hello").await;
            findings.holds(
                matches!(refused, Err(Error::DataNeedsDv { band: named }) if named == band),
                format!("data on band {band}: {refused:?}"),
            );
        }
        let received = timeout(Duration::from_secs(1), data.receive()).await;
        findings.holds(received.is_err(), format!("{received:?}"));
        let gateway = data.radio().get_dv_gateway_mode().await;
        findings.equal("DV Gateway Mode", gateway, &DvGatewayMode::Off);
        Ok(())
    });
    run.await?;

    let changed = before.differences(&tm_d750.read_settings().await?);
    findings.holds(changed.is_empty(), format!("changed: {changed:?}"));
    Ok(())
}

/// Two stations call. One sends its position in the sentences of a GPS
/// receiver, and the other one in an APRS packet (D-PRS). The radio lists both
/// with everything that they sent.
pub(crate) async fn calls_are_listed_with_their_positions<H: ControlHost>(
    tm_d750: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let mut sentences = Vec::new();
    for sentence in [
        "GPGGA,120000.000,4807.0400,N,01131.0000,E,1,08,0.9,545.4,M,46.9,M,,",
        "GPRMC,120000.000,A,4807.0400,N,01131.0000,E,022.4,084.4,010126,,,A",
    ] {
        sentences.push(GpsLine::new(RawSentence::new(sentence)?.as_str())?);
    }
    let packet = "$$CRCB9A4,N0CALL>APDPRS,DSTAR*:\
                  /120000h4807.04N/01131.00E>084/022/A=001789Test";
    let calls = [
        Call {
            station: *b"W1AW    ",
            message: "Hello".parse()?,
            lines: sentences,
        },
        Call {
            station: *b"N0CALL  ",
            message: "On the road".parse()?,
            lines: vec![GpsLine::new(packet)?],
        },
    ];
    let run = tm_d750.run_terminal(folder.join("calls.d750"), async |terminal| {
        let modem = AsyncModem::spawn(StreamAdapter::new(terminal.modem));
        let station = DstarModemConfig::new("W1AW")?;
        let radio = DstarConfiguration::tm_d750_terminal();
        let started = DstarModem::initialize(modem, station, radio).await;
        let mut modem = started.map_err(|(_modem, error)| error)?;
        let mut commands = terminal.radio.connect().await?;
        for call in &calls {
            call.send(&mut modem, &mut commands, findings).await?;
        }
        Ok(())
    });
    run.await?;

    let received = RxHistory::read(&tm_d750.read_memory(&RxHistory::regions()).await?)?;
    let car = PositionSymbol::new(b'/', b'>')?;
    for (callsign, texts, time, symbol) in [
        ("W1AW", ["Hello", ""], "2026-01-01 12:00:00 UTC", None),
        ("N0CALL", ["On the road", "Test"], "12:00:00 UTC", Some(car)),
    ] {
        let mut calls = received.iter();
        let call = calls.find(|call| call.my_callsign().text() == callsign);
        let position = call.and_then(ReceivedCall::position);
        let (Some(call), Some(position)) = (call, position) else {
            findings.holds(false, format!("no position of {callsign}: {call:?}"));
            continue;
        };
        let place = format!(
            "{} {} {} {:?} {:?} {:?}",
            position.latitude,
            position.longitude,
            position.locator,
            position.altitude_meters,
            position.course_degrees,
            position.speed_knots,
        );
        let expected = "N 48°07.0400' E 11°31.0000' JN58SC Some(545) Some(84) Some(22)";
        findings.holds(place == expected, format!("{callsign}: {place}"));
        let sent = position.sent.map(|sent| sent.to_string());
        findings.holds(
            sent.as_deref() == Some(time) && position.symbol == symbol,
            format!("{callsign}: {sent:?} {:?}", position.symbol),
        );
        findings.holds(
            [call.message(), call.comment()] == texts && call.frequency().is_none(),
            format!("{callsign}: {call:?}"),
        );
    }
    Ok(())
}
