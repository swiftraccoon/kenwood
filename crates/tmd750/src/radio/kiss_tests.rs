//! Tests of KISS mode: how it begins, how it ends, and what is left when either
//! fails.

use ax25_codec::Ax25Packet;
use kenwood_transport::MockTransport;
use kiss_link::{
    DataRate, Duplex, KissLinkError, KissSettings, PacketPort, Persistence, Received, SlotTime,
    TxDelay, TxTail,
};
use kiss_tnc::KissFrame;
use tokio::time::{Instant, timeout};

use super::exchange::SCAN_END;
use super::kiss::{KissSession, PORT_CHANGE};
use super::programming::{TRANSMISSION_LIMIT, TRANSMISSION_POLL_INTERVAL};
use super::roles_tests::TAKES_CHANGES;
use super::tnc::TNC_REST;
use super::transmit::PACKET_LIMIT;
use super::*;
use crate::status::fixture::Bench;
use crate::types::{TncMode, TncState};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The frame that ends KISS mode.
const END: &[u8] = b"\xC0\xFF\xC0";

/// What ends it when the radio was in the middle of another frame.
const END_AFTER_A_PART: &[u8] = b"\xC0\xC0\xFF\xC0";

/// A radio with firmware 1.02 at a line that is quiet when nothing is scripted.
fn radio_102() -> MockTransport {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.02\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
    mock
}

/// The same radio at the port that Menu 984 names, with KISS mode turned on for
/// band B. It was in APRS mode on band A before.
fn at_the_kiss_port() -> MockTransport {
    let mut mock = radio_102();
    has_tnc(&mut mock, "1,0");
    begin_kiss(&mut mock, "1");
    mock.expect(END, b"");
    has_tnc(&mut mock, "0,1");
    begin_kiss(&mut mock, "1");
    mock
}

/// The same radio with its TNC off, just before KISS mode is to begin on band
/// A.
fn before_kiss() -> MockTransport {
    let mut mock = radio_102();
    has_tnc(&mut mock, "0,0");
    turn_off(&mut mock, "0");
    is_quiet(&mut mock, "0");
    mock
}

/// The radio is asked what the TNC does, and answers with its mode and its
/// band.
fn has_tnc(mock: &mut MockTransport, tnc: &str) {
    mock.expect(b"TN\r", format!("TN {tnc}\r").as_bytes());
}

/// The radio turns the TNC off and gives it to `band`.
fn turn_off(mock: &mut MockTransport, band: &str) {
    let line = format!("TN 0,{band}\r");
    mock.expect(line.as_bytes(), line.as_bytes());
    has_tnc(mock, &format!("0,{band}"));
}

/// The radio takes a change, so it does not transmit.
fn takes_changes(mock: &mut MockTransport) {
    for (command, reply) in TAKES_CHANGES {
        mock.expect(format!("{command}\r").as_bytes(), reply.as_bytes());
    }
}

/// The TNC has been off for `band` for a while without a transmission.
fn is_quiet(mock: &mut MockTransport, band: &str) {
    takes_changes(mock);
    has_tnc(mock, &format!("0,{band}"));
}

/// The radio turns the TNC off, and then KISS mode on for `band`.
fn begin_kiss(mock: &mut MockTransport, band: &str) {
    turn_off(mock, band);
    is_quiet(mock, band);
    let line = format!("TN 2,{band}\r");
    mock.expect(line.as_bytes(), line.as_bytes());
}

/// The radio refuses `line`, with which it is not in KISS mode at this port.
fn refuse(mock: &mut MockTransport, line: &str) {
    mock.expect(format!("{line}\r").as_bytes(), b"N\r");
    mock.expect(b"ID\r", b"ID TM-D750\r");
}

/// The radio refuses to turn the TNC off on `band`. The first refusal can be
/// the end of a scan.
fn refuse_off(mock: &mut MockTransport, band: &str) {
    for _ in 0..2 {
        refuse(mock, &format!("TN 0,{band}"));
    }
}

/// The radio transmits for longer than this, and refuses to turn the TNC off on
/// `band` for all that time. The band has this `mode`.
fn transmit_on(mock: &mut MockTransport, band: &str, mode: &str, time: Duration) {
    let round = SCAN_END + TRANSMISSION_POLL_INTERVAL;
    let waits = time.saturating_sub(SCAN_END);
    let rounds = 1 + waits.as_millis().div_ceil(round.as_millis());
    for _ in 0..rounds {
        refuse_off(mock, band);
        blame(mock, mode);
    }
}

/// The radio is asked for the reason of a refusal: it shows both bands, and
/// `mode` is the answer about the band.
fn blame(mock: &mut MockTransport, mode: &str) {
    mock.expect(b"BC\r", b"BC 0,0\r");
    mock.expect(b"DL\r", b"DL 0\r");
    let band = mode.split(',').next().unwrap_or_default();
    mock.expect(
        format!("MD {band}\r").as_bytes(),
        format!("MD {mode}\r").as_bytes(),
    );
}

/// The radio turns the TNC off, and then APRS mode on for `band`. Nobody tunes
/// it: it is asked for that in between.
fn begin_aprs(mock: &mut MockTransport, band: &str) {
    turn_off(mock, band);
    for look in 0..3 {
        if look == 2 {
            takes_changes(mock);
        }
        mock.expect(b"BC\r", b"BC 0,0\r");
        mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
    }
    let line = format!("TN 1,{band}\r");
    mock.expect(line.as_bytes(), line.as_bytes());
    has_tnc(mock, &format!("1,{band}"));
}

/// What [`Error::TncChanged`] says: what the TNC did before and does now, and
/// the reason. Any other error is returned as it is.
fn changed(error: Error) -> Result<([TncState; 2], Error), Error> {
    match error {
        Error::TncChanged {
            before,
            now,
            reason,
        } => Ok(([before, now], *reason)),
        error => Err(error),
    }
}

const fn tnc(mode: TncMode, data_band: Band) -> TncState {
    TncState { mode, data_band }
}

fn packet(text: &str) -> Result<Ax25Packet, Box<dyn std::error::Error>> {
    Ok(Ax25Packet::from_text(
        format!("W1AW>APZ001:>{text}").as_bytes(),
    )?)
}

fn wire(packet: &Ax25Packet) -> Vec<u8> {
    KissFrame::data(packet.to_bytes()).to_bytes()
}

/// What another crate does with a session.
async fn send_and_receive<P: PacketPort>(
    port: &mut P,
    packet: &Ax25Packet,
) -> Result<Received, P::Error> {
    port.queue_packet(packet)?;
    port.flush().await?;
    port.receive().await
}

/// The error of a session that did not begin, with the radio.
async fn refused(
    mock: MockTransport,
) -> Result<(Radio<MockTransport>, Error), Box<dyn std::error::Error>> {
    match Radio::new(mock).enter_kiss(Band::A).await {
        Ok(session) => Err(format!("KISS mode began: {session:?}").into()),
        Err(failed) => Ok(failed.into_parts()),
    }
}

#[tokio::test(start_paused = true)]
async fn packets_go_both_ways_and_then_the_radio_takes_commands() -> TestResult {
    let (sent, heard) = (packet("sent")?, packet("heard")?);
    let mut mock = at_the_kiss_port();
    mock.expect(b"\xC0\x06\x05\xC0", b"");
    mock.expect(wire(&sent), wire(&heard));
    mock.expect(END, b"");
    has_tnc(&mut mock, "0,1");
    turn_off(&mut mock, "0");
    mock.expect(b"MD 1\r", b"MD 1,0\r");

    let mut radio = Radio::new(mock);
    radio.set_timeout(Duration::from_secs(3));
    let mut kiss = radio.enter_kiss(Band::B).await?;
    assert_eq!(kiss.data_band(), Band::B, "the band");
    let aprs_before = TncState {
        mode: TncMode::Aprs,
        data_band: Band::A,
    };
    assert_eq!(kiss.tnc_before(), aprs_before, "the mode before");
    kiss.configure(&KissSettings {
        data_rate: Some(DataRate::Bps9600),
        ..KissSettings::default()
    })
    .await?;
    let received = send_and_receive(&mut kiss, &sent).await?;
    assert_eq!(received, Received::Packet(heard), "the packet");

    let mut radio = kiss.exit().await?;
    assert!(radio.identity().is_some(), "the radio is still known");
    assert_eq!(radio.timeout(), Duration::from_secs(3), "the time limit");
    let mode = radio.get_operating_mode(Band::B).await?;
    assert_eq!(mode, OperatingMode::Fm, "a command");
    radio.into_transport().assert_complete();
    Ok(())
}

/// A connection that notes when each write came.
struct Timed {
    mock: MockTransport,
    writes: Vec<(Vec<u8>, Instant)>,
}

impl Transport for Timed {
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> + Send {
        self.writes.push((data.to_vec(), Instant::now()));
        self.mock.write(data)
    }

    fn read(
        &mut self,
        buffer: &mut [u8],
    ) -> impl Future<Output = Result<usize, TransportError>> + Send {
        self.mock.read(buffer)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        self.mock.close()
    }
}

/// A session whose radio expects these frames and then the end of KISS mode.
async fn timed_session(frames: &[Vec<u8>]) -> Result<KissSession<Timed>, Error> {
    let mut mock = at_the_kiss_port();
    for frame in frames {
        mock.expect(frame.as_slice(), b"");
    }
    mock.expect(END, b"");
    has_tnc(&mut mock, "0,1");
    turn_off(&mut mock, "0");
    let writes = Vec::new();
    let timed = Radio::new(Timed { mock, writes });
    Ok(timed.enter_kiss(Band::B).await?)
}

/// End the session. Returns how long after each of these frames the next one
/// was written, and the end of KISS mode after the last.
async fn pauses_after(
    kiss: KissSession<Timed>,
    frames: &[Vec<u8>],
) -> Result<Vec<Duration>, Box<dyn std::error::Error>> {
    let Timed { mock, writes } = kiss.exit().await?.into_transport();
    mock.assert_complete();
    let mut times = Vec::new();
    for frame in frames.iter().map(Vec::as_slice).chain([END]) {
        let write = writes.iter().rfind(|(written, _)| written == frame);
        times.push(write.ok_or("a frame was not written")?.1);
    }
    let pairs = times.iter().zip(times.iter().skip(1));
    Ok(pairs.map(|(first, next)| *next - *first).collect())
}

/// Whether these times are this many milliseconds, as exact as the clock is.
fn are_all(times: &[Duration], ms: u64) -> bool {
    let exact = Duration::from_millis(ms);
    let end = exact + Duration::from_millis(3);
    times.iter().all(|time| (exact..end).contains(time))
}

/// Packets of 100 bytes.
fn long_packets(count: usize) -> Result<Vec<Ax25Packet>, Box<dyn std::error::Error>> {
    let packets = (0..count).map(|number| packet(&number.to_string().repeat(83)));
    let packets = packets.collect::<Result<Vec<_>, _>>()?;
    assert!(packets.iter().all(|packet| packet.to_bytes().len() == 100));
    Ok(packets)
}

/// The radio gets a packet when the one before it is over on a free channel,
/// and the end of KISS mode as well. That depends on what the program has set,
/// in whatever way.
#[tokio::test(start_paused = true)]
async fn a_packet_waits_until_the_one_before_it_is_over() -> TestResult {
    let as_it_begins = KissSettings::default();
    let faster = KissSettings {
        tx_delay: Some(TxDelay::from_milliseconds(200)?),
        data_rate: Some(DataRate::Bps9600),
        ..as_it_begins
    };
    let certain = KissSettings {
        persistence: Some(Persistence::new(255)),
        data_rate: Some(DataRate::Bps1200),
        ..as_it_begins
    };
    let polite = KissSettings {
        persistence: Some(Persistence::new(63)),
        slot_time: Some(SlotTime::from_milliseconds(50)?),
        ..as_it_begins
    };
    let hesitant = KissSettings {
        persistence: Some(Persistence::new(0)),
        ..as_it_begins
    };
    let with_a_tail = KissSettings {
        tx_tail: Some(TxTail::from_milliseconds(500)?),
        duplex: Some(Duplex::Full),
        ..as_it_begins
    };
    let packets = long_packets(3)?;
    let sent: Vec<_> = packets.iter().map(wire).collect();
    for (settings, frames, ms) in [
        (as_it_begins, &[][..], 3_461),
        (faster, &[[1, 20], [6, 5]], 1_933),
        (certain, &[[2, 255], [6, 0]], 2_161),
        (polite, &[[2, 63], [3, 5]], 3_711),
        (hesitant, &[[2, 0]], 236_561),
        (with_a_tail, &[[4, 50], [5, 1]], 3_931),
    ] {
        let frames = frames
            .iter()
            .map(|[command, value]| vec![0xC0, *command, *value, 0xC0]);
        let frames: Vec<_> = frames.collect();
        for is_raw in [false, true] {
            let mut kiss = timed_session(&[&frames[..], &sent].concat()).await?;
            if is_raw {
                for frame in &frames {
                    kiss.send_frame(&KissFrame::from_bytes(frame)?).await?;
                }
            } else {
                kiss.configure(&settings).await?;
            }
            for packet in &packets {
                kiss.queue_packet(packet)?;
            }
            let pauses = pauses_after(kiss, &sent).await?;
            assert_eq!(pauses.len(), 3, "{settings:?}");
            assert!(are_all(&pauses, ms), "{pauses:?}, {settings:?}, {is_raw}");
        }
    }
    Ok(())
}

/// New values are for the packets that follow. Those from before go out first.
#[tokio::test(start_paused = true)]
async fn new_values_wait_for_the_packets_from_before() -> TestResult {
    let mut frames: Vec<_> = long_packets(2)?.iter().map(wire).collect();
    frames.insert(1, b"\xC0\x01\x0A\xC0".to_vec());
    let mut kiss = timed_session(&frames).await?;
    for frame in &frames {
        kiss.queue_frame(&KissFrame::from_bytes(frame)?)?;
    }
    let pauses = pauses_after(kiss, &frames).await?;
    let [before, at_once, after] = pauses[..] else {
        return Err(format!("{pauses:?}").into());
    };
    assert!(are_all(&[before], 3_461), "{pauses:?}");
    assert!(are_all(&[at_once], 0), "{pauses:?}");
    assert!(are_all(&[after], 2_561), "{pauses:?}");
    Ok(())
}

/// Every packet goes out once and in order, however often the calls are
/// dropped, and none too early.
#[tokio::test(start_paused = true)]
async fn dropped_calls_keep_the_packets_apart() -> TestResult {
    let packets = long_packets(4)?;
    let sent: Vec<_> = packets.iter().map(wire).collect();
    for step in [1, 7, 40, 900] {
        let step = Duration::from_millis(step);
        let mut kiss = timed_session(&sent).await?;
        for packet in &packets {
            let _dropped = timeout(step, kiss.send_packet(packet)).await;
        }
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(4) {
            let received = timeout(step, kiss.receive()).await;
            assert!(received.is_err(), "{received:?}");
            let flushed = timeout(step, kiss.flush()).await;
            assert!(flushed.is_err(), "{flushed:?}");
        }
        let pauses = pauses_after(kiss, &sent).await?;
        assert!(are_all(&pauses, 3_461), "{pauses:?}, {step:?}");
    }
    Ok(())
}

/// A packet comes in while another one waits to be sent.
#[tokio::test(start_paused = true)]
async fn a_session_receives_while_a_packet_waits() -> TestResult {
    let [first, next, heard] = ["first", "next", "heard"].map(packet);
    let (first, next, heard) = (first?, next?, heard?);
    let mut mock = at_the_kiss_port();
    mock.expect(wire(&first), wire(&heard));
    let writes = Vec::new();
    let timed = Radio::new(Timed { mock, writes });
    let mut kiss = timed.enter_kiss(Band::B).await?;
    kiss.queue_packet(&first)?;
    kiss.queue_packet(&next)?;
    let received = timeout(Duration::from_secs(1), kiss.receive()).await??;
    assert_eq!(received, Received::Packet(heard));
    let Timed { mock, writes } = kiss.into_transport();
    mock.assert_complete();
    let last = writes.last().map(|(frame, _)| frame.as_slice());
    assert_eq!(last, Some(&wire(&first)[..]), "the next one waits");
    Ok(())
}

/// A program can end KISS mode with a frame of its own. Nothing follows that,
/// and `exit` does not send another one.
#[tokio::test(start_paused = true)]
async fn nothing_follows_the_frame_that_ends_kiss_mode() -> TestResult {
    let last = packet("last")?;
    let sent = [wire(&last)];
    let mut kiss = timed_session(&sent).await?;
    kiss.queue_packet(&last)?;
    kiss.queue_frame(&KissFrame::return_command())?;
    let refused = kiss.queue_packet(&last);
    assert!(matches!(refused, Err(KissLinkError::Ended)), "{refused:?}");
    let pauses = pauses_after(kiss, &sent).await?;
    assert_eq!(pauses.len(), 1);
    Ok(())
}

/// The radio sends the packets that are left over as one transmission, which
/// can take longer than a packet. It takes the data band from before after
/// that.
#[tokio::test(start_paused = true)]
async fn the_data_band_is_the_one_from_before_after_several_packets() -> TestResult {
    for (time, tnc_after) in [
        (Duration::ZERO, "0,0"),
        (2 * PACKET_LIMIT, "0,0"),
        (TRANSMISSION_LIMIT, "0,1"),
    ] {
        let mut mock = at_the_kiss_port();
        mock.expect(END, b"");
        has_tnc(&mut mock, "0,1");
        if !time.is_zero() {
            transmit_on(&mut mock, "0", "0,0", time);
        }
        if time < TRANSMISSION_LIMIT {
            turn_off(&mut mock, "0");
        } else {
            has_tnc(&mut mock, "0,1");
        }
        has_tnc(&mut mock, tnc_after);
        let kiss = Radio::new(mock).enter_kiss(Band::B).await?;
        let mut radio = kiss.exit().await?;
        let data_band = radio.get_tnc_mode().await?.data_band;
        assert_eq!(data_band == Band::A, tnc_after == "0,0", "{time:?}");
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The beginning of a packet comes together with the answer that begins KISS
/// mode. What came before the mode was turned on for good is dropped.
#[tokio::test(start_paused = true)]
async fn the_first_packet_may_come_together_with_the_answer() -> TestResult {
    let (early, heard) = (packet("early")?, packet("heard")?);
    let frame = wire(&heard);
    let (begun, rest) = frame.split_at(5);
    let mut mock = radio_102();
    has_tnc(&mut mock, "0,0");
    begin_kiss(&mut mock, "0");
    mock.expect(END, wire(&early));
    has_tnc(&mut mock, "0,0");
    turn_off(&mut mock, "0");
    is_quiet(&mut mock, "0");
    let answer = [b"TN 2,0\r", begun].concat();
    mock.expect_reads(b"TN 2,0\r", [answer, rest.to_vec()]);
    let mut kiss = Radio::new(mock).enter_kiss(Band::A).await?;
    let received = timeout(Duration::from_secs(1), kiss.receive()).await??;
    assert_eq!(received, Received::Packet(heard), "the packet");
    kiss.into_transport().assert_complete();
    Ok(())
}

/// The radio still has a part of a frame from an earlier program, so it takes
/// the end of KISS mode for the beginning of another frame.
#[tokio::test(start_paused = true)]
async fn a_radio_in_the_middle_of_a_frame_is_brought_into_step() -> TestResult {
    let mut mock = radio_102();
    has_tnc(&mut mock, "0,0");
    begin_kiss(&mut mock, "0");
    mock.expect(END, b"");
    mock.expect_hang(b"TN\r");
    mock.expect_hang(b"TN\r");
    mock.expect(END_AFTER_A_PART, b"");
    has_tnc(&mut mock, "0,0");
    begin_kiss(&mut mock, "0");
    let kiss = Radio::new(mock).enter_kiss(Band::A).await?;
    kiss.into_transport().assert_complete();
    Ok(())
}

/// The radio takes the end of KISS mode for the beginning of a command, so this
/// port has not the packets. A line that the radio sends by itself is kept.
/// This crate does not know the last mode, and says that it is not back.
#[tokio::test(start_paused = true)]
async fn at_another_port_the_tnc_is_put_back() -> TestResult {
    const HEARD: &str = "N0CALL-7>APRS:>heard";
    for (mode, band, is_back) in [("1", "1", true), ("0", "0", true), ("3", "1", false)] {
        let mut mock = radio_102();
        has_tnc(&mut mock, &format!("{mode},{band}"));
        begin_kiss(&mut mock, "0");
        mock.expect(END, format!("{HEARD}\r\n").as_bytes());
        mock.expect(b"TN\r", b"?\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        has_tnc(&mut mock, "2,0");
        if mode == "1" {
            has_tnc(&mut mock, "2,0");
            begin_aprs(&mut mock, band);
        } else {
            turn_off(&mut mock, band);
        }
        mock.expect(b"MD 1\r", b"MD 1,0\r");

        let (mut radio, error) = refused(mock).await?;
        assert!(error.to_string().contains("Menu 984"), "{error}");
        let reason = if is_back { error } else { changed(error)?.1 };
        assert!(matches!(reason, Error::KissOnOtherPort), "{reason:?}");
        let output = radio.take_output().map(|output| output.to_string());
        assert_eq!(output.as_deref(), Some(HEARD), "a line of its own");
        let mode = radio.get_operating_mode(Band::B).await?;
        assert_eq!(mode, OperatingMode::Fm, "a command");
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The band of before is in DV mode by now, so the radio refuses it. KISS mode
/// ends all the same, and the TNC keeps the other band.
#[tokio::test(start_paused = true)]
async fn kiss_mode_ends_when_the_radio_refuses_the_band_of_before() -> TestResult {
    // This port has the packets.
    let mut mock = at_the_kiss_port();
    mock.expect(END, b"");
    has_tnc(&mut mock, "0,1");
    refuse_off(&mut mock, "0");
    blame(&mut mock, "0,1");
    has_tnc(&mut mock, "0,1");
    mock.expect(b"MD 0\r", b"MD 0,1\r");
    let mut radio = Radio::new(mock).enter_kiss(Band::B).await?.exit().await?;
    let mode = radio.get_operating_mode(Band::A).await?;
    assert_eq!(mode, OperatingMode::Dv, "a command");
    radio.into_transport().assert_complete();

    // Another port has them.
    let mut mock = radio_102();
    has_tnc(&mut mock, "0,1");
    begin_kiss(&mut mock, "0");
    mock.expect(END, b"");
    mock.expect(b"TN\r", b"?\r");
    mock.expect(b"ID\r", b"ID TM-D750\r");
    has_tnc(&mut mock, "2,0");
    refuse_off(&mut mock, "1");
    blame(&mut mock, "1,1");
    has_tnc(&mut mock, "2,0");
    turn_off(&mut mock, "0");
    let (radio, error) = refused(mock).await?;
    let (tnc_states, reason) = changed(error)?;
    assert_eq!(
        tnc_states,
        [Band::B, Band::A].map(|band| tnc(TncMode::Off, band))
    );
    assert!(matches!(reason, Error::KissOnOtherPort), "{reason:?}");
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn kiss_mode_of_another_port_is_left_alone() -> TestResult {
    let mut mock = radio_102();
    mock.expect(b"TN\r", b"TN 2,1\r");
    let (radio, error) = refused(mock).await?;
    assert!(matches!(error, Error::KissOnOtherPort), "{error:?}");
    radio.into_transport().assert_complete();
    Ok(())
}

/// KISS mode is for a program at another port, and this one goes on with
/// commands.
#[tokio::test(start_paused = true)]
async fn another_program_gets_the_packets_at_another_port() -> TestResult {
    for before in ["0,0", "1,1", "2,0"] {
        let mut mock = radio_102();
        has_tnc(&mut mock, before);
        begin_kiss(&mut mock, "1");
        mock.expect(END, b"");
        mock.expect(b"TN\r", b"?\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        has_tnc(&mut mock, "2,1");
        // It is on for this band now, so the next call only asks.
        has_tnc(&mut mock, "2,1");
        let mut radio = Radio::new(mock);
        radio.start_kiss_on_other_port(Band::B).await?;
        radio.start_kiss_on_other_port(Band::B).await?;
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// Menu 984 names this port. KISS mode ends again, also when a program was
/// stopped here in the middle of a frame.
#[tokio::test(start_paused = true)]
async fn another_program_cannot_have_the_packets_at_this_port() -> TestResult {
    for in_a_frame in [false, true] {
        let mut mock = radio_102();
        has_tnc(&mut mock, "1,0");
        begin_kiss(&mut mock, "1");
        mock.expect(END, b"");
        if in_a_frame {
            mock.expect_hang(b"TN\r");
            mock.expect_hang(b"TN\r");
            mock.expect(END_AFTER_A_PART, b"");
        }
        has_tnc(&mut mock, "0,1");
        has_tnc(&mut mock, "0,1");
        begin_aprs(&mut mock, "0");
        mock.expect(b"MD 0\r", b"MD 0,0\r");
        let mut radio = Radio::new(mock);
        let refused = radio.start_kiss_on_other_port(Band::B).await;
        assert!(matches!(refused, Err(Error::KissOnThisPort)), "{refused:?}");
        let mode = radio.get_operating_mode(Band::A).await?;
        assert_eq!(mode, OperatingMode::Fm, "a command");
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The radio refuses the new band. The other program keeps the packets on the
/// old one.
#[tokio::test(start_paused = true)]
async fn another_program_keeps_its_band_after_a_refusal() -> TestResult {
    let mut mock = radio_102();
    has_tnc(&mut mock, "2,0");
    refuse_off(&mut mock, "1");
    blame(&mut mock, "1,1");
    let mut radio = Radio::new(mock);
    let refused = radio.start_kiss_on_other_port(Band::B).await;
    assert!(
        matches!(refused, Err(Error::TncNeedsFm { band: Band::B })),
        "{refused:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_band_in_another_mode_than_fm_is_named() -> TestResult {
    for mode in ["0,1", "0,2", "0,4"] {
        let mut mock = radio_102();
        has_tnc(&mut mock, "0,0");
        refuse_off(&mut mock, "0");
        blame(&mut mock, mode);
        mock.expect(b"MD 0\r", format!("MD {mode}\r").as_bytes());
        let (mut radio, error) = refused(mock).await?;
        assert_eq!(
            error.to_string(),
            "band A has to be in FM or NFM for the TNC, and it is in another mode",
            "{mode}: {error:?}"
        );
        let _mode = radio.get_operating_mode(Band::A).await?;
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The mode of a hidden band is not asked for, because the radio would refuse
/// another one.
#[tokio::test(start_paused = true)]
async fn a_hidden_band_is_named() -> TestResult {
    let mut mock = radio_102();
    has_tnc(&mut mock, "0,1");
    refuse_off(&mut mock, "0");
    mock.expect(b"BC\r", b"BC 1,1\r");
    mock.expect(b"DL\r", b"DL 1\r");
    let (radio, error) = refused(mock).await?;
    assert_eq!(
        error.to_string(),
        "single band display hides band A, so it is switched off; show both bands, or use the \
         other one",
        "{error:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// A radio that transmits refuses every change of the TNC, although the band is
/// in FM. When it transmits for longer than a packet takes, that is an error.
#[tokio::test(start_paused = true)]
async fn a_radio_that_transmits_is_not_told_to_use_fm() -> TestResult {
    let mut mock = radio_102();
    has_tnc(&mut mock, "1,0");
    transmit_on(&mut mock, "0", "0,0", PACKET_LIMIT);
    let (radio, error) = refused(mock).await?;
    assert!(is_unavailable(&error), "{error:?}");
    assert!(radio.identity().is_some(), "it takes commands");
    radio.into_transport().assert_complete();

    // It had a part of a packet, and transmits this when KISS mode begins. So APRS
    // mode does not come back, either.
    let mut mock = radio_102();
    has_tnc(&mut mock, "1,0");
    begin_kiss(&mut mock, "0");
    mock.expect(END, b"");
    has_tnc(&mut mock, "0,0");
    transmit_on(&mut mock, "0", "0,3", PACKET_LIMIT);
    has_tnc(&mut mock, "0,0");
    transmit_on(&mut mock, "0", "0,3", PACKET_LIMIT);
    has_tnc(&mut mock, "0,0");
    let (radio, error) = refused(mock).await?;
    let (tnc_states, reason) = changed(error)?;
    assert_eq!(
        tnc_states,
        [TncMode::Aprs, TncMode::Off].map(|mode| tnc(mode, Band::A))
    );
    assert!(is_unavailable(&reason), "{reason:?}");
    assert!(radio.identity().is_some(), "it takes commands");
    radio.into_transport().assert_complete();
    Ok(())
}

const fn is_unavailable(error: &Error) -> bool {
    matches!(
        error,
        Error::Protocol(ProtocolError::NotAvailable {
            command: CommandName::Tn
        })
    )
}

/// The radio transmits a packet when KISS mode is to begin, and takes the
/// change after that.
#[tokio::test(start_paused = true)]
async fn kiss_mode_waits_for_the_end_of_a_packet() -> TestResult {
    let mut mock = radio_102();
    has_tnc(&mut mock, "0,1");
    refuse_off(&mut mock, "0");
    blame(&mut mock, "0,0");
    begin_kiss(&mut mock, "0");
    mock.expect(END, b"");
    has_tnc(&mut mock, "0,0");
    begin_kiss(&mut mock, "0");
    let kiss = Radio::new(mock).enter_kiss(Band::A).await?;
    kiss.into_transport().assert_complete();
    Ok(())
}

/// A transmission can begin while the TNC is off, and the pause has to follow
/// its end. So KISS mode is not asked for a second time without another one.
#[tokio::test(start_paused = true)]
async fn a_transmission_in_the_pause_is_followed_by_another_pause() -> TestResult {
    for is_seen in [false, true] {
        let mut mock = radio_102();
        has_tnc(&mut mock, "0,0");
        turn_off(&mut mock, "0");
        if is_seen {
            mock.expect(b"VD\r", b"VD 4\r");
            refuse(&mut mock, "VD 4");
        } else {
            is_quiet(&mut mock, "0");
            refuse(&mut mock, "TN 2,0");
            blame(&mut mock, "0,0");
        }
        begin_kiss(&mut mock, "0");
        mock.expect(END, b"");
        has_tnc(&mut mock, "0,0");
        begin_kiss(&mut mock, "0");
        let kiss = Radio::new(mock).enter_kiss(Band::A).await?;
        kiss.into_transport().assert_complete();
    }

    // One comes each time. The TNC then does what it did before.
    let mut mock = radio_102();
    has_tnc(&mut mock, "1,1");
    for _ in 0..2 {
        turn_off(&mut mock, "0");
        is_quiet(&mut mock, "0");
        refuse(&mut mock, "TN 2,0");
        blame(&mut mock, "0,0");
    }
    has_tnc(&mut mock, "0,0");
    begin_aprs(&mut mock, "1");
    let (radio, error) = refused(mock).await?;
    assert!(is_unavailable(&error), "{error:?}");
    radio.into_transport().assert_complete();
    Ok(())
}

/// Without the pause, a packet right after a transmission on the other band
/// would go out on the frequency of that. Another program can set the volume in
/// the pause, and `TN 2` must not be the next command after that.
#[tokio::test(start_paused = true)]
async fn the_tnc_is_off_for_a_while_before_kiss_mode_begins() -> TestResult {
    let bench = Bench::new();
    bench.show("TN", ["TN 1,0", "TN 0,0"]);
    for line in ["TN 0,0", "TN 2,0"] {
        bench.show(line, [line]);
    }
    for (command, reply) in TAKES_CHANGES {
        bench.show(command, [reply.trim_end()]);
    }
    let _kiss = bench.connect().enter_kiss(Band::A).await?;

    let heard = bench.heard_at();
    let mut off_since = None;
    let mut pauses = Vec::new();
    for (place, (time, command)) in heard.iter().enumerate() {
        match command.as_str() {
            "TN 0,0" => off_since = Some(*time),
            "TN 2,0" => {
                let since = off_since.take().ok_or("the TNC was not turned off")?;
                pauses.push(time.saturating_sub(since));
                let before = place.checked_sub(1).and_then(|place| heard.get(place));
                assert_eq!(before.map(|(_, command)| command.as_str()), Some("TN"));
            }
            _ => {}
        }
    }
    assert_eq!(pauses.len(), 2, "it is turned on twice: {heard:?}");
    assert!(pauses.iter().all(|pause| *pause >= TNC_REST), "{pauses:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn another_answer_than_the_requested_one_is_an_error() -> TestResult {
    for answer in ["TN 2,1", "TN 0,0"] {
        let mut mock = before_kiss();
        mock.expect(b"TN 2,0\r", format!("{answer}\r").as_bytes());
        mock.expect(b"ID\r", b"ID TM-D750\r");
        let (radio, error) = refused(mock).await?;
        assert!(
            matches!(
                error,
                Error::Protocol(ProtocolError::EchoMismatch {
                    command: CommandName::Tn,
                    ..
                })
            ),
            "{answer}: {error:?}"
        );
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The radio answers `TN` a second time when the next command was sent. The
/// `ID` after that arrives in KISS mode, which does not answer it.
#[tokio::test(start_paused = true)]
async fn the_second_answer_to_a_reading_is_not_the_one_to_kiss_mode() -> TestResult {
    let mut mock = before_kiss();
    mock.expect_reads(b"TN 2,0\r", [b"TN 0,0\r".to_vec(), b"TN 2,0\r".to_vec()]);
    mock.expect(b"ID\r", b"");
    mock.expect(END, b"");
    has_tnc(&mut mock, "0,0");
    begin_kiss(&mut mock, "0");
    let kiss = Radio::new(mock).enter_kiss(Band::A).await?;
    kiss.into_transport().assert_complete();
    Ok(())
}

/// A port that does not answer `TN 2` can be in KISS mode, so it gets no other
/// command.
#[tokio::test(start_paused = true)]
async fn nothing_follows_kiss_mode_that_is_not_answered() -> TestResult {
    let mut mock = before_kiss();
    mock.expect(b"TN 2,0\r", b"");
    let (radio, error) = refused(mock).await?;
    assert!(
        matches!(error, Error::LostEnteringKiss(_) | Error::Timeout { .. }),
        "{error:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_this_crate_does_not_change_is_not_asked() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.00\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
    let (radio, error) = refused(mock).await?;
    assert!(
        matches!(error, Error::UnsupportedWriteTarget { .. }),
        "{error:?}"
    );
    let writes = radio.into_transport().writes().len();
    assert_eq!(writes, 3, "the identity only");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_port_that_vanishes_says_how_to_go_on() -> TestResult {
    let mut before_the_answer = before_kiss();
    before_the_answer.expect_eof(b"TN 2,0\r");
    let mut after_it = before_kiss();
    after_it.expect(b"TN 2,0\r", b"TN 2,0\r");
    after_it.expect_eof(END);
    for (mock, when) in [(before_the_answer, "before"), (after_it, "after")] {
        let (radio, error) = refused(mock).await?;
        assert!(
            matches!(error, Error::LostEnteringKiss(_)),
            "{when}: {error:?}"
        );
        let text = error.to_string();
        assert!(text.contains("connect again and end KISS mode"), "{text}");
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The radio does not answer after the end. The error holds the radio, with
/// which the program can try again.
#[tokio::test(start_paused = true)]
async fn after_a_failed_end_the_radio_can_be_brought_back() -> TestResult {
    let mut mock = at_the_kiss_port();
    mock.expect(END, b"");
    mock.expect_hang(b"TN\r");
    mock.expect_hang(b"TN\r");
    mock.expect(END_AFTER_A_PART, b"");
    mock.expect_hang(b"TN\r");
    mock.expect(END, b"");
    mock.expect(b"TN\r", b"TN 0,1\r");
    let kiss = Radio::new(mock).enter_kiss(Band::B).await?;
    let failed = match kiss.exit().await {
        Ok(radio) => return Err(format!("the radio is back: {radio:?}").into()),
        Err(failed) => failed,
    };
    assert_eq!(failed.to_string(), failed.error().to_string(), "the text");
    assert_eq!(
        format!("{failed:?}"),
        format!("KissModeError(\"{failed}\")"),
        "a main function prints this"
    );
    let (mut radio, error) = failed.into_parts();
    assert!(matches!(error, Error::Timeout { .. }), "{error:?}");
    let refused = radio.get_tnc_mode().await;
    assert!(
        matches!(refused, Err(Error::Mcp(McpError::RecoveryRequired))),
        "no command is sent before: {refused:?}"
    );
    radio.end_kiss().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_fails_in_kiss_mode_ends_with_its_error() -> TestResult {
    let mut mock = at_the_kiss_port();
    mock.expect_eof(wire(&packet("sent")?));
    let mut kiss = Radio::new(mock).enter_kiss(Band::B).await?;
    kiss.send_packet(&packet("sent")?).await?;
    let closed = kiss.receive().await;
    assert!(closed.is_err(), "the connection has ended: {closed:?}");
    let late = kiss.queue_packet(&packet("late")?);
    assert!(matches!(late, Err(KissLinkError::Failed)), "{late:?}");
    let error = match kiss.exit().await {
        Ok(radio) => return Err(format!("the radio is back: {radio:?}").into()),
        Err(failed) => Error::from(failed),
    };
    assert!(matches!(error, Error::Kiss(_)), "{error:?}");
    Ok(())
}

/// A radio that `script` tells what to expect after the end of KISS mode.
async fn ends_kiss(script: impl FnOnce(&mut MockTransport)) -> TestResult {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    script(&mut mock);
    mock.expect(b"MD 0\r", b"MD 0,0\r");
    let mut radio = Radio::new(mock);
    radio.end_kiss().await?;
    let mode = radio.get_operating_mode(Band::A).await?;
    assert_eq!(mode, OperatingMode::Fm, "a command");
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn kiss_mode_can_be_ended_between_two_frames() -> TestResult {
    ends_kiss(|mock| {
        mock.expect(END, b"");
        mock.expect(b"TN\r", b"TN 0,0\r");
    })
    .await
}

/// The packets that nobody has read yet are no answers.
#[tokio::test(start_paused = true)]
async fn kiss_mode_can_be_ended_after_packets_came_in() -> TestResult {
    let packets = [wire(&packet("one\rtwo")?), wire(&packet("three")?)].concat();
    ends_kiss(|mock| {
        mock.expect(END, packets);
        mock.expect(b"TN\r", b"TN 0,0\r");
    })
    .await
}

/// The radio answers only after another end. Without an answer nothing more is
/// sent, because a delimiter too many would harm the next KISS mode.
#[tokio::test(start_paused = true)]
async fn kiss_mode_can_be_ended_in_the_middle_of_a_frame() -> TestResult {
    ends_kiss(|mock| {
        mock.expect(END, b"");
        mock.expect_hang(b"TN\r");
        mock.expect_hang(b"TN\r");
        mock.expect(END_AFTER_A_PART, b"");
        mock.expect(b"TN\r", b"TN 0,0\r");
    })
    .await
}

/// When KISS mode is off, the end of it is the beginning of a line that the
/// radio refuses.
#[tokio::test(start_paused = true)]
async fn to_end_kiss_mode_changes_nothing_when_it_is_off() -> TestResult {
    ends_kiss(|mock| {
        mock.expect(END, b"");
        mock.expect(b"TN\r", b"?\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"TN\r", b"TN 1,0\r");
    })
    .await
}

/// The `?` for that line goes to the port that was used last. Then the radio is
/// not in the middle of a frame, and more delimiters would only harm.
#[tokio::test(start_paused = true)]
async fn to_end_kiss_mode_when_it_is_off_may_be_refused_at_another_port() -> TestResult {
    ends_kiss(|mock| {
        mock.expect(END, b"");
        mock.expect_hang(b"TN\r");
        mock.expect(b"TN\r", b"TN 1,0\r");
    })
    .await
}

/// A program that has the packets at another port keeps them.
#[tokio::test(start_paused = true)]
async fn to_end_kiss_mode_does_not_reach_another_port() -> TestResult {
    ends_kiss(|mock| {
        mock.expect(END, b"");
        mock.expect(b"TN\r", b"?\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"TN\r", b"TN 2,1\r");
    })
    .await
}

/// KISS mode can begin only after the call was dropped. An end that comes
/// before that is lost.
#[tokio::test(start_paused = true)]
async fn the_end_of_kiss_mode_waits_after_a_dropped_call() -> TestResult {
    const MOMENT: Duration = Duration::from_millis(1);
    let mut mock = before_kiss();
    mock.expect_hang(b"TN 2,0\r");
    mock.expect(END, b"");
    has_tnc(&mut mock, "0,0");
    let mut radio = Radio::new(mock);
    let moment = TNC_REST + MOMENT;
    let begun = timeout(moment, radio.start_kiss_on_other_port(Band::A)).await;
    assert!(begun.is_err(), "the answer does not come");
    let sent = radio.transport.writes().len();

    let too_short = PORT_CHANGE.saturating_sub(MOMENT);
    let ended = timeout(too_short, radio.end_kiss()).await;
    assert!(ended.is_err(), "it waits");
    assert_eq!(radio.transport.writes().len(), sent, "nothing is sent yet");

    radio.end_kiss().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

/// Somebody has set Menu 984 to another port during the session. This one takes
/// commands since then.
#[tokio::test(start_paused = true)]
async fn a_session_ends_after_its_port_has_changed() -> TestResult {
    let mut mock = at_the_kiss_port();
    mock.expect(END, b"");
    mock.expect(b"TN\r", b"?\r");
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"TN\r", b"TN 2,1\r");
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
    mock.expect(b"TN\r", b"TN 0,0\r");
    let radio = Radio::new(mock).enter_kiss(Band::B).await?.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

/// The first exchange on a new connection. Each command of `script` has what
/// comes from the radio after it, and the two after the script are answered as
/// usual.
async fn first_exchange(
    script: &[(&[u8], &[u8])],
) -> Result<(Radio<MockTransport>, Result<Identity, Error>), Box<dyn std::error::Error>> {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    for (sent, received) in script {
        mock.expect(*sent, *received);
    }
    let mut radio = Radio::new(mock);
    let identified = radio.identify_or_end_kiss().await;
    let sent = script.iter().map(|(sent, _)| sent.to_vec());
    assert_eq!(radio.transport.writes(), sent.collect::<Vec<_>>());
    Ok((radio, identified))
}

/// How a radio that takes commands answers.
const ANSWERED: [(&[u8], &[u8]); 3] = [
    (b"ID\r", b"ID TM-D750\r"),
    (b"FV\r", b"FV 1.02\r"),
    (b"TY\r", b"TY K,2,1\r"),
];

/// A program has tried to end a transmission at a port that was left in KISS
/// mode. Every way to end that mode sends the `RX` again.
#[tokio::test(start_paused = true)]
async fn kiss_mode_can_be_ended_after_an_unanswered_receive() -> TestResult {
    const LOST: (&[u8], &[u8]) = (b"RX\r", b"");
    const RX: (&[u8], &[u8]) = (b"RX\r", b"RX\r");
    const TNC: (&[u8], &[u8]) = (b"TN\r", b"TN 0,1\r");
    const ENDS: [(&[u8], &[u8]); 2] = [(END, b""), (END_AFTER_A_PART, b"")];
    let [end, second_end] = ENDS;
    for (only_ends_it, script) in [
        (true, vec![LOST, end, RX, TNC]),
        (true, vec![LOST, end, LOST, LOST, second_end, RX, TNC]),
        (false, [&[LOST, LOST, end, RX][..], &ANSWERED].concat()),
        (
            false,
            [&[LOST, LOST, end, LOST, second_end, RX][..], &ANSWERED].concat(),
        ),
    ] {
        let mut radio = owes_an_end(&script).await?;
        if only_ends_it {
            radio.end_kiss().await?;
        } else {
            let _identity = radio.identify_or_end_kiss().await?;
        }
        radio.into_transport().assert_complete();
    }

    let mut radio = owes_an_end(&[LOST, end, LOST, LOST, second_end, LOST]).await?;
    let started = Instant::now();
    let ended = radio.end_kiss().await;
    assert!(
        matches!(ended, Err(Error::ReleaseUnconfirmed { .. })),
        "{ended:?}"
    );
    let pauses = started.elapsed().saturating_sub(3 * RELEASE_TIMEOUT);
    assert!(pauses > Duration::ZERO, "{pauses:?}");
    assert!(pauses < Duration::from_secs(1), "{pauses:?}");
    radio.into_transport().assert_complete();
    Ok(())
}

/// A radio that has not answered an `RX`. Each later command of `script` has
/// what comes from the radio after it.
async fn owes_an_end(
    script: &[(&[u8], &[u8])],
) -> Result<Radio<MockTransport>, Box<dyn std::error::Error>> {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    mock.expect(b"RX\r", b"");
    for (sent, received) in script {
        mock.expect(*sent, *received);
    }
    let mut radio = Radio::new(mock);
    let unanswered = radio.receive().await;
    assert!(
        matches!(unanswered, Err(Error::Timeout { .. })),
        "{unanswered:?}"
    );
    Ok(radio)
}

/// Nobody knows of a new connection whether a program has left KISS mode on
/// there. No answer comes then, or a packet in its place.
#[tokio::test(start_paused = true)]
async fn a_new_connection_ends_the_kiss_mode_that_was_left_on() -> TestResult {
    let long = packet(&"long".repeat(60))?;
    let packets = [&b""[..], &wire(&packet("one\rtwo\r")?), &wire(&long)];
    for heard in packets {
        let silent = [(&b"ID\r"[..], heard), (b"ID\r", b""), (END, b"")];
        let in_a_frame = [(&b"ID\r"[..], &b""[..]), (END_AFTER_A_PART, b"")];
        let between_frames = [&silent[..], &ANSWERED].concat();
        let in_a_frame = [&silent[..], &in_a_frame, &ANSWERED].concat();
        for script in [between_frames, in_a_frame] {
            let (mut radio, identified) = first_exchange(&script).await?;
            assert!(identified?.is_write_target(), "it is a TM-D750");
            assert_eq!(radio.take_output(), None, "a packet is no line");
        }
    }
    Ok(())
}

/// What a stopped program has left at the port is refused together with the
/// first `ID`, here or at the port that was used last.
#[tokio::test(start_paused = true)]
async fn a_new_connection_asks_again_before_it_ends_kiss_mode() -> TestResult {
    for refusal in [&b"?\r"[..], b"N\r", b""] {
        let script = [&[(&b"ID\r"[..], refusal)][..], &ANSWERED].concat();
        let (_radio, identified) = first_exchange(&script).await?;
        assert!(identified?.is_write_target(), "it is a TM-D750");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn another_radio_gets_nothing_after_the_first_question() -> TestResult {
    let (_radio, identified) = first_exchange(&[(b"ID\r", b"ID TH-D75\r")]).await?;
    assert!(
        matches!(
            identified,
            Err(Error::Protocol(ProtocolError::UnexpectedIdentity { .. }))
        ),
        "{identified:?}"
    );
    Ok(())
}

/// The port of the panel sends back what it gets while the radio starts, and
/// what it has got before.
#[tokio::test(start_paused = true)]
async fn a_radio_that_is_starting_is_said_to_be() -> TestResult {
    let at_once = [(&b"ID\r"[..], &b"ID\r\n"[..])];
    let later = [
        (&b"ID\r"[..], &b""[..]),
        (b"ID\r", b""),
        (END, b""),
        (b"ID\r", b"ID\r\nID\r\n\xC0\xFF\xC0ID\r\n"),
    ];
    for script in [&at_once[..], &later] {
        let (_radio, identified) = first_exchange(script).await?;
        assert!(matches!(identified, Err(Error::Starting)), "{identified:?}");
    }
    Ok(())
}

/// Everything that is tried at a port where the radio answers no command.
const TRIED: [(&[u8], &[u8]); 7] = [
    (b"ID\r", b""),
    (b"ID\r", b""),
    (END, b""),
    (b"ID\r", b""),
    (END_AFTER_A_PART, b""),
    (b"ID\r", b""),
    (b"\xE0\x03\x00", b""),
];

/// Also when it sends back the question that only a modem answers.
#[tokio::test(start_paused = true)]
async fn a_port_that_stays_silent_is_said_to_be_so() -> TestResult {
    for received in [&b""[..], b"\xE0\x03\x00", b"\xE0^C^@"] {
        let mut script = [&TRIED[..], &[(b"\r", b"?\r")]].concat();
        if let [.., (_request, echo), _end] = &mut script[..] {
            *echo = received;
        }
        let started = Instant::now();
        let (_radio, identified) = first_exchange(&script).await?;
        assert!(matches!(identified, Err(Error::Silent)), "{identified:?}");
        let took = started.elapsed();
        assert!(took < Duration::from_secs(7), "{took:?}");
    }
    Ok(())
}

/// In Terminal Mode the port of Menu 986 is a modem.
#[tokio::test(start_paused = true)]
async fn a_modem_is_said_to_be_one() -> TestResult {
    let version = b"\xE0\x13\x00\x01TM-D750 RTM1.00";
    let in_a_call = [b"\xE0\x0F\x11123456789ABC".as_slice(), version].concat();
    for answer in [version.as_slice(), &in_a_call] {
        let mut script = TRIED;
        if let Some((_request, received)) = script.last_mut() {
            *received = answer;
        }
        let (_radio, identified) = first_exchange(&script).await?;
        assert!(
            matches!(identified, Err(Error::ModemOnThisPort)),
            "{identified:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn programming_mode_takes_no_end_of_kiss_mode() -> TestResult {
    let mut mock = radio_102();
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
    mock.expect(b"0M PROGRAM\r", b"0M\r");
    let mut radio = Radio::new(mock);
    let session = radio.enter_mcp().await?;
    drop(session);
    let refused = radio.end_kiss().await;
    assert!(
        matches!(refused, Err(Error::Mcp(McpError::SessionActive))),
        "{refused:?}"
    );
    let writes = radio.into_transport().writes().len();
    assert_eq!(writes, 6, "nothing was sent");
    Ok(())
}
