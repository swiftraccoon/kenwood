//! Tests of KISS mode: how it begins, how it ends, and what is left when either
//! fails.

use ax25_codec::Ax25Packet;
use kenwood_transport::MockTransport;
use kiss_link::{DataRate, KissSettings, PacketPort, Received};
use kiss_tnc::KissFrame;
use tokio::time::{Instant, timeout};

use super::kiss::PORT_CHANGE;
use super::*;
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
    mock.expect(b"TN\r", b"TN 1,0\r");
    mock.expect(b"TN 2,1\r", b"TN 2,1\r");
    mock.expect(END, b"");
    mock.expect(b"TN\r", b"TN 0,1\r");
    mock.expect(b"TN 2,1\r", b"TN 2,1\r");
    mock
}

/// The radio refuses `line`, with which it is not in KISS mode at this port.
fn refuse(mock: &mut MockTransport, line: &str) {
    mock.expect(format!("{line}\r").as_bytes(), b"N\r");
    mock.expect(b"ID\r", b"ID TM-D750\r");
}

/// Nobody tunes the radio. It is asked for that before APRS mode begins.
fn stay_tuned(mock: &mut MockTransport) {
    mock.expect(b"BC\r", b"BC 0,0\r");
    for _ in 0..2 {
        mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
    }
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
    mock.expect(b"TN\r", b"TN 0,1\r");
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
    mock.expect(b"TN\r", b"TN 0,0\r");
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

/// The beginning of a packet comes together with the answer that begins KISS
/// mode. What came before the mode was turned on for good is dropped.
#[tokio::test(start_paused = true)]
async fn the_first_packet_may_come_together_with_the_answer() -> TestResult {
    let (early, heard) = (packet("early")?, packet("heard")?);
    let frame = wire(&heard);
    let (begun, rest) = frame.split_at(5);
    let mut mock = radio_102();
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(END, wire(&early));
    mock.expect(b"TN\r", b"TN 0,0\r");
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
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(END, b"");
    mock.expect_hang(b"TN\r");
    mock.expect_hang(b"TN\r");
    mock.expect(END_AFTER_A_PART, b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    let kiss = Radio::new(mock).enter_kiss(Band::A).await?;
    kiss.into_transport().assert_complete();
    Ok(())
}

/// The radio takes the end of KISS mode for the beginning of a command, so this
/// port has not the packets. A line that the radio sends by itself is kept.
#[tokio::test(start_paused = true)]
async fn at_another_port_the_tnc_is_put_back() -> TestResult {
    const HEARD: &str = "N0CALL-7>APRS:>heard";
    for (before, back) in [("1,1", "1,1"), ("0,0", "0,0"), ("3,1", "0,1")] {
        let mut mock = radio_102();
        mock.expect(b"TN\r", format!("TN {before}\r").as_bytes());
        mock.expect(b"TN 2,0\r", b"TN 2,0\r");
        mock.expect(END, format!("{HEARD}\r\n").as_bytes());
        mock.expect(b"TN\r", b"?\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"TN\r", b"TN 2,0\r");
        if back.starts_with('1') {
            stay_tuned(&mut mock);
        }
        let old = format!("TN {back}\r");
        mock.expect(old.as_bytes(), old.as_bytes());
        mock.expect(b"TN\r", old.as_bytes());
        mock.expect(b"MD 1\r", b"MD 1,0\r");

        let (mut radio, error) = refused(mock).await?;
        assert!(matches!(error, Error::KissOnOtherPort), "{error:?}");
        assert!(error.to_string().contains("Menu 984"), "{error}");
        let output = radio.take_output().map(|output| output.to_string());
        assert_eq!(output.as_deref(), Some(HEARD), "a line of its own");
        let mode = radio.get_operating_mode(Band::B).await?;
        assert_eq!(mode, OperatingMode::Fm, "a command");
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The band of before is in DV mode by now, so the radio refuses it. KISS mode
/// ends all the same.
#[tokio::test(start_paused = true)]
async fn a_data_band_that_the_radio_refuses_is_no_error() -> TestResult {
    // This port has the packets.
    let mut mock = at_the_kiss_port();
    mock.expect(END, b"");
    mock.expect(b"TN\r", b"TN 0,1\r");
    refuse(&mut mock, "TN 0,0");
    refuse(&mut mock, "TN 0,0");
    mock.expect(b"TN\r", b"TN 0,1\r");
    mock.expect(b"MD 0\r", b"MD 0,1\r");
    let mut radio = Radio::new(mock).enter_kiss(Band::B).await?.exit().await?;
    let mode = radio.get_operating_mode(Band::A).await?;
    assert_eq!(mode, OperatingMode::Dv, "a command");
    radio.into_transport().assert_complete();

    // Another port has them.
    let mut mock = radio_102();
    mock.expect(b"TN\r", b"TN 0,1\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(END, b"");
    mock.expect(b"TN\r", b"?\r");
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"TN\r", b"TN 2,0\r");
    refuse(&mut mock, "TN 0,1");
    refuse(&mut mock, "TN 0,1");
    mock.expect(b"TN\r", b"TN 2,0\r");
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
    mock.expect(b"TN\r", b"TN 0,0\r");
    let (radio, error) = refused(mock).await?;
    assert!(matches!(error, Error::KissOnOtherPort), "{error:?}");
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
        mock.expect(b"TN\r", format!("TN {before}\r").as_bytes());
        mock.expect(b"TN 2,1\r", b"TN 2,1\r");
        mock.expect(END, b"");
        mock.expect(b"TN\r", b"?\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"TN\r", b"TN 2,1\r");
        // It is on for this band now, so the next call only asks.
        mock.expect(b"TN\r", b"TN 2,1\r");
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
        mock.expect(b"TN\r", b"TN 1,0\r");
        mock.expect(b"TN 2,1\r", b"TN 2,1\r");
        mock.expect(END, b"");
        if in_a_frame {
            mock.expect_hang(b"TN\r");
            mock.expect_hang(b"TN\r");
            mock.expect(END_AFTER_A_PART, b"");
        }
        mock.expect(b"TN\r", b"TN 0,1\r");
        stay_tuned(&mut mock);
        mock.expect(b"TN 1,0\r", b"TN 1,0\r");
        mock.expect(b"TN\r", b"TN 1,0\r");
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
    mock.expect(b"TN\r", b"TN 2,0\r");
    refuse(&mut mock, "TN 2,1");
    refuse(&mut mock, "TN 2,1");
    mock.expect(b"MD 1\r", b"MD 1,1\r");
    let mut radio = Radio::new(mock);
    let refused = radio.start_kiss_on_other_port(Band::B).await;
    assert!(
        matches!(refused, Err(Error::KissNeedsFm { band: Band::B })),
        "{refused:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_band_in_another_mode_than_fm_is_named() -> TestResult {
    for mode in ["1", "2", "4"] {
        let answer = format!("MD 0,{mode}\r");
        let mut mock = radio_102();
        mock.expect(b"TN\r", b"TN 0,0\r");
        refuse(&mut mock, "TN 2,0");
        refuse(&mut mock, "TN 2,0");
        mock.expect(b"MD 0\r", answer.as_bytes());
        mock.expect(b"MD 0\r", answer.as_bytes());
        let (mut radio, error) = refused(mock).await?;
        assert_eq!(
            error.to_string(),
            "band A has to be in FM or NFM for KISS mode",
            "{mode}: {error:?}"
        );
        let _mode = radio.get_operating_mode(Band::A).await?;
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// A radio that transmits refuses KISS mode and every other change of the TNC,
/// although the band is in FM.
#[tokio::test(start_paused = true)]
async fn a_radio_that_transmits_is_not_told_to_use_fm() -> TestResult {
    let mut at_once = radio_102();
    at_once.expect(b"TN\r", b"TN 1,0\r");
    refuse(&mut at_once, "TN 2,0");
    refuse(&mut at_once, "TN 2,0");
    at_once.expect(b"MD 0\r", b"MD 0,0\r");

    // It had a part of a packet, and transmits this when KISS mode begins.
    let mut the_second_time = radio_102();
    the_second_time.expect(b"TN\r", b"TN 1,0\r");
    the_second_time.expect(b"TN 2,0\r", b"TN 2,0\r");
    the_second_time.expect(END, b"");
    the_second_time.expect(b"TN\r", b"TN 0,0\r");
    refuse(&mut the_second_time, "TN 2,0");
    refuse(&mut the_second_time, "TN 2,0");
    the_second_time.expect(b"MD 0\r", b"MD 0,3\r");
    stay_tuned(&mut the_second_time);
    refuse(&mut the_second_time, "TN 1,0");
    the_second_time.expect(b"BC\r", b"BC 0,0\r");
    the_second_time.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
    refuse(&mut the_second_time, "TN 1,0");
    the_second_time.expect(b"TN\r", b"TN 0,0\r");

    for (mock, when) in [(at_once, "at once"), (the_second_time, "the second time")] {
        let (radio, error) = refused(mock).await?;
        assert!(
            matches!(
                error,
                Error::Protocol(ProtocolError::NotAvailable {
                    command: CommandName::Tn
                })
            ),
            "{when}: {error:?}"
        );
        assert!(radio.identity().is_some(), "{when}: it takes commands");
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn another_answer_than_the_requested_one_is_an_error() -> TestResult {
    for answer in ["TN 2,1", "TN 0,0"] {
        let mut mock = radio_102();
        mock.expect(b"TN\r", b"TN 0,0\r");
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
    let mut mock = radio_102();
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect_reads(b"TN 2,0\r", [b"TN 0,0\r".to_vec(), b"TN 2,0\r".to_vec()]);
    mock.expect(b"ID\r", b"");
    mock.expect(END, b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    let kiss = Radio::new(mock).enter_kiss(Band::A).await?;
    kiss.into_transport().assert_complete();
    Ok(())
}

/// A port that does not answer `TN 2` can be in KISS mode, so it gets no other
/// command.
#[tokio::test(start_paused = true)]
async fn nothing_follows_kiss_mode_that_is_not_answered() -> TestResult {
    let mut mock = radio_102();
    mock.expect(b"TN\r", b"TN 0,0\r");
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
    let mut before_the_answer = radio_102();
    before_the_answer.expect(b"TN\r", b"TN 0,0\r");
    before_the_answer.expect_eof(b"TN 2,0\r");
    let mut after_it = radio_102();
    after_it.expect(b"TN\r", b"TN 0,0\r");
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
    let mut mock = radio_102();
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect_hang(b"TN 2,0\r");
    mock.expect(END, b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    let mut radio = Radio::new(mock);
    let begun = timeout(MOMENT, radio.start_kiss_on_other_port(Band::A)).await;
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
    assert_eq!(writes, 4, "nothing was sent");
    Ok(())
}
