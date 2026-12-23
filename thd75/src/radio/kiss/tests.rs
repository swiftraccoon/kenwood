use kenwood_transport::MockTransport;
use kiss_link::{DataRate, SlotTime, TxDelay};
use tokio::time::timeout;

use super::*;
use crate::radio::LinkState;
use crate::types::{FirmwareIdentity, GpsSettings, NmeaSentences, RadioModel, TuningMode};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The frame that ends KISS mode.
const END: &[u8] = b"\xC0\xFF\xC0";

/// What ends KISS mode when the radio is in the middle of a frame.
const END_AFTER_A_PART: &[u8] = b"\xC0\xC0\xFF\xC0";

/// The question that follows each of them.
const QUESTION: &[u8] = b"TN\r";

/// A radio at a line that is quiet when nothing is scripted.
fn quiet_line() -> MockTransport {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    mock
}

/// A radio whose TNC is off on Band A. It begins KISS mode on Band B.
fn at_the_kiss_interface() -> MockTransport {
    let mut mock = quiet_line();
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,1\r", b"TN 2,1\r");
    mock.expect(END, b"");
    mock.expect(QUESTION, b"TN 0,1\r");
    mock.expect(b"TN 2,1\r", b"TN 2,1\r");
    mock
}

/// The end of KISS mode, and the data band of before.
fn expect_end(mock: &mut MockTransport) {
    mock.expect(END, b"");
    mock.expect(QUESTION, b"TN 0,1\r");
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
}

/// Makes sure that the next command gets its own answer.
async fn takes_commands(mut radio: Radio<MockTransport>) -> TestResult {
    radio.transport.assert_complete();
    radio.transport.expect(b"ID\r", b"ID TH-D75\r");
    let info = radio.identify().await?;
    assert_eq!(info.model, RadioModel::ThD75, "the answer to this command");
    radio.transport.assert_complete();
    Ok(())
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

/// The error of a session that did not begin or did not end, with the radio.
fn failed<S: fmt::Debug>(
    result: Result<S, KissModeError<MockTransport>>,
) -> Result<(Radio<MockTransport>, Error), String> {
    match result {
        Ok(value) => Err(format!("this worked: {value:?}")),
        Err(failed) => Ok(failed.into_parts()),
    }
}

#[tokio::test(start_paused = true)]
async fn packets_go_both_ways_and_then_the_radio_takes_commands() -> TestResult {
    let (sent, heard) = (packet("sent")?, packet("heard")?);
    let mut mock = at_the_kiss_interface();
    mock.expect(b"\xC0\x01\x32\xC0", b"");
    mock.expect(b"\xC0\x03\x0A\xC0", b"");
    mock.expect(b"\xC0\x06\x05\xC0", b"");
    mock.expect(wire(&sent), wire(&heard));
    expect_end(&mut mock);

    let mut kiss = Radio::new(mock).enter_kiss(TncDataBand::B).await?;
    assert_eq!(kiss.data_band(), TncDataBand::B, "the band");
    let off = TncState {
        mode: TncMode::Off,
        data_band: TncDataBand::A,
    };
    assert_eq!(kiss.tnc_before(), off, "before");
    kiss.configure(&KissSettings {
        tx_delay: Some(TxDelay::from_milliseconds(500)?),
        slot_time: Some(SlotTime::from_milliseconds(100)?),
        data_rate: Some(DataRate::Bps9600),
        ..KissSettings::default()
    })
    .await?;
    let received = send_and_receive(&mut kiss, &sent).await?;
    assert_eq!(received, Received::Packet(heard), "the packet");
    takes_commands(kiss.exit().await?).await
}

/// The beginning of a packet comes together with the answer to `TN`. In the
/// short KISS mode before that, a packet is dropped.
#[tokio::test(start_paused = true)]
async fn the_first_packet_may_come_together_with_the_answer() -> TestResult {
    let heard = packet("heard")?;
    let frame = wire(&heard);
    let (begun, rest) = frame.split_at(5);
    let answer = [b"TN 2,0\r", begun].concat();
    let mut mock = quiet_line();
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", answer.clone());
    mock.expect(END, rest);
    mock.expect(QUESTION, b"TN 0,0\r");
    mock.expect_reads(b"TN 2,0\r", [answer, rest.to_vec()]);
    let mut kiss = Radio::new(mock).enter_kiss(TncDataBand::A).await?;
    let received = timeout(Duration::from_secs(1), kiss.receive()).await??;
    assert_eq!(received, Received::Packet(heard), "the packet");
    kiss.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn after_kiss_mode_the_radio_is_as_it_was() -> TestResult {
    let mut mock = at_the_kiss_interface();
    expect_end(&mut mock);
    let mut radio = Radio::new(mock);
    let firmware = FirmwareIdentity::new("1.03.AZM")?;
    let gps = GpsSettings::new().with_enabled(true).with_pc_output(true);
    radio.set_timeout(Duration::from_millis(731));
    radio.firmware_version = Some(firmware.clone());
    radio.tuning_mode_a = Some(TuningMode::Memory);
    radio.auto_info_enabled = true;
    radio.gps_settings = Some(gps);
    radio.gps_sentences = Some(NmeaSentences::all());

    let radio = radio.enter_kiss(TncDataBand::B).await?.exit().await?;
    assert_eq!(radio.timeout, Duration::from_millis(731), "time limit");
    assert_eq!(radio.firmware_version, Some(firmware), "firmware");
    assert_eq!(radio.tuning_mode_a, Some(TuningMode::Memory), "tuning");
    assert!(radio.auto_info_enabled, "reports");
    assert_eq!(radio.gps_settings, Some(gps), "GPS");
    assert_eq!(radio.gps_sentences, Some(NmeaSentences::all()), "NMEA");
    assert!(!radio.cat_recovery_required(), "ready");
    assert_eq!(*radio.link_state().borrow(), LinkState::Up, "the link");
    radio.transport.assert_complete();
    Ok(())
}

/// Packets that nobody has received are no answers of the radio. What it
/// reports by itself goes to the subscribers. And the end takes no longer than
/// the answer.
#[tokio::test(start_paused = true)]
async fn the_answer_after_kiss_mode_is_found_at_once() -> TestResult {
    let (one, two) = (wire(&packet("one\rTN 2,1\r")?), wire(&packet("two")?));
    let (begun, rest) = two.split_at(9);
    let mut mock = at_the_kiss_interface();
    mock.expect_reads(END, [one, begun.to_vec()]);
    mock.expect_reads(
        QUESTION,
        [
            rest.to_vec(),
            b"BY 0,".to_vec(),
            b"1\rTN 0,".to_vec(),
            b"1\r".to_vec(),
        ],
    );
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
    let radio = Radio::new(mock);
    let mut reports = radio.subscribe();
    let kiss = radio.enter_kiss(TncDataBand::B).await?;
    let started = Instant::now();
    let radio = kiss.exit().await?;
    assert!(
        started.elapsed() < Duration::from_millis(20),
        "{:?}",
        started.elapsed()
    );
    let report = reports.try_recv()?;
    assert!(matches!(report, Response::Busy { .. }), "{report:?}");
    takes_commands(radio).await
}

/// The data band stays that of KISS mode when the radio refuses the one of
/// before. KISS mode has ended all the same.
#[tokio::test(start_paused = true)]
async fn a_data_band_that_the_radio_refuses_is_no_error() -> TestResult {
    let mut mock = at_the_kiss_interface();
    mock.expect(END, b"");
    mock.expect(QUESTION, b"TN 0,1\r");
    mock.expect(b"TN 0,0\r", b"N\r");
    mock.expect(b"TN\r", b"TN 0,1\r");
    let kiss = Radio::new(mock).enter_kiss(TncDataBand::B).await?;
    takes_commands(kiss.exit().await?).await
}

/// Someone selects DV mode at the radio, which ends KISS mode. After that a
/// packet is a command that the radio does not know, and so is the end of KISS
/// mode.
#[tokio::test(start_paused = true)]
async fn kiss_mode_can_have_ended_before() -> TestResult {
    let late = packet("too late\r")?;
    let mut mock = at_the_kiss_interface();
    mock.expect(wire(&late), b"?\r");
    mock.expect(END, b"");
    mock.expect(QUESTION, b"?\r");
    mock.expect(QUESTION, b"TN 0,1\r");
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
    let mut kiss = Radio::new(mock).enter_kiss(TncDataBand::B).await?;
    kiss.send_packet(&late).await?;
    takes_commands(kiss.exit().await?).await
}

/// Returns the error of [`Radio::enter_kiss`] when the radio refuses it on
/// `data_band`. `answers` is what the radio says about its bands.
async fn refusal(
    data_band: TncDataBand,
    answers: &[(&[u8], &[u8])],
) -> Result<Error, Box<dyn std::error::Error>> {
    let mut mock = quiet_line();
    mock.expect(b"TN\r", b"TN 0,0\r");
    let command = format!("TN 2,{}\r", u8::from(data_band));
    mock.expect(command.into_bytes(), b"N\r");
    for (command, answer) in answers {
        mock.expect(*command, *answer);
    }
    let (radio, error) = failed(Radio::new(mock).enter_kiss(data_band).await)?;
    takes_commands(radio).await?;
    Ok(error)
}

/// It is the data band or the selected one that is in DV or DR mode.
#[tokio::test]
async fn a_refusal_says_which_band_is_the_reason() -> TestResult {
    let data_band_in_dr = [(&b"BC\r"[..], &b"BC 0\r"[..]), (b"MD 0\r", b"MD 0,7\r")];
    let error = refusal(TncDataBand::A, &data_band_in_dr).await?;
    assert!(
        matches!(error, Error::KissNeedsFm { band: Band::A }),
        "{error:?}"
    );

    let selected_band_in_dv = [
        (&b"BC\r"[..], &b"BC 1\r"[..]),
        (b"MD 0\r", b"MD 0,6\r"),
        (b"MD 1\r", b"MD 1,1\r"),
    ];
    let error = refusal(TncDataBand::A, &selected_band_in_dv).await?;
    assert!(
        matches!(error, Error::KissNeedsFm { band: Band::B }),
        "{error:?}"
    );

    let both_in_fm = [
        (&b"BC\r"[..], &b"BC 0\r"[..]),
        (b"MD 1\r", b"MD 1,0\r"),
        (b"MD 0\r", b"MD 0,0\r"),
    ];
    let error = refusal(TncDataBand::B, &both_in_fm).await?;
    assert!(
        matches!(&error, Error::NotAvailableInCurrentMode { mnemonic } if mnemonic == "TN"),
        "{error:?}"
    );
    Ok(())
}

/// The packets go to the other interface. The TNC is put back as it was.
#[tokio::test(start_paused = true)]
async fn only_the_interface_of_menu_983_gets_the_packets() -> TestResult {
    // KISS mode is on there already.
    let mut mock = quiet_line();
    mock.expect(b"TN\r", b"TN 2,0\r");
    let (radio, error) = failed(Radio::new(mock).enter_kiss(TncDataBand::B).await)?;
    assert!(matches!(error, Error::KissOnOtherPort), "{error:?}");
    takes_commands(radio).await?;

    // The end of KISS mode is a command that the radio does not know here.
    for before in [&b"TN 0,0\r"[..], b"TN 1,0\r"] {
        for refused in [false, true] {
            let mut mock = quiet_line();
            mock.expect(b"TN\r", before);
            mock.expect(b"TN 2,1\r", b"TN 2,1\r");
            mock.expect(END, b"");
            mock.expect(QUESTION, b"?\r");
            mock.expect(QUESTION, b"TN 2,1\r");
            if refused {
                // The band of before is in DR mode by now.
                mock.expect(before, b"N\r");
                mock.expect(b"TN\r", b"TN 2,1\r");
                mock.expect(b"TN 0,1\r", b"TN 0,1\r");
            } else {
                mock.expect(before, before);
            }
            let (radio, error) = failed(Radio::new(mock).enter_kiss(TncDataBand::B).await)?;
            assert!(matches!(error, Error::KissOnOtherPort), "{error:?}");
            takes_commands(radio).await?;
        }
    }
    Ok(())
}

/// KISS mode is for a program on the other interface, and this connection goes
/// on with commands.
#[tokio::test(start_paused = true)]
async fn another_program_gets_the_packets_on_the_other_interface() -> TestResult {
    for before in [&b"TN 0,0\r"[..], b"TN 1,1\r", b"TN 2,0\r"] {
        let mut mock = quiet_line();
        mock.expect(b"TN\r", before);
        mock.expect(b"TN 2,1\r", b"TN 2,1\r");
        mock.expect(END, b"");
        mock.expect(QUESTION, b"?\r");
        mock.expect(QUESTION, b"TN 2,1\r");
        let mut radio = Radio::new(mock);
        radio.start_kiss_on_other_port(TncDataBand::B).await?;
        takes_commands(radio).await?;
    }

    // It is on for this band already.
    let mut mock = quiet_line();
    mock.expect(b"TN\r", b"TN 2,1\r");
    let mut radio = Radio::new(mock);
    radio.start_kiss_on_other_port(TncDataBand::B).await?;
    takes_commands(radio).await
}

/// Menu 983 names the interface of this connection. KISS mode ends again, also
/// when a program was stopped here in the middle of a frame.
#[tokio::test(start_paused = true)]
async fn another_program_cannot_have_the_packets_on_this_interface() -> TestResult {
    for in_a_frame in [false, true] {
        let mut mock = quiet_line();
        mock.expect(b"TN\r", b"TN 1,0\r");
        mock.expect(b"TN 2,1\r", b"TN 2,1\r");
        mock.expect(END, b"");
        if in_a_frame {
            mock.expect(QUESTION, b"");
            mock.expect(END_AFTER_A_PART, b"");
        }
        mock.expect(QUESTION, b"TN 0,1\r");
        mock.expect(b"TN 1,0\r", b"TN 1,0\r");
        let mut radio = Radio::new(mock);
        let refused = radio.start_kiss_on_other_port(TncDataBand::B).await;
        assert!(matches!(refused, Err(Error::KissOnThisPort)), "{refused:?}");
        takes_commands(radio).await?;
    }
    Ok(())
}

/// The radio refuses the new band. The other program keeps the packets on the
/// old one.
#[tokio::test(start_paused = true)]
async fn another_program_keeps_its_band_after_a_refusal() -> TestResult {
    let mut mock = quiet_line();
    mock.expect(b"TN\r", b"TN 2,0\r");
    mock.expect(b"TN 2,1\r", b"N\r");
    mock.expect(b"BC\r", b"BC 0\r");
    mock.expect(b"MD 1\r", b"MD 1,1\r");
    let mut radio = Radio::new(mock);
    let refused = radio.start_kiss_on_other_port(TncDataBand::B).await;
    assert!(
        matches!(refused, Err(Error::KissNeedsFm { band: Band::B })),
        "{refused:?}"
    );
    takes_commands(radio).await
}

/// A program was stopped in the middle of a frame. The radio takes the first
/// end of KISS mode for the end of that frame and the beginning of the next.
#[tokio::test(start_paused = true)]
async fn a_session_is_in_step_after_another_program_was_stopped() -> TestResult {
    let sent = packet("sent")?;
    let mut mock = quiet_line();
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,1\r", b"TN 2,1\r");
    mock.expect(END, b"");
    mock.expect(QUESTION, b"");
    mock.expect(END_AFTER_A_PART, b"");
    mock.expect(QUESTION, b"TN 0,1\r");
    mock.expect(b"TN 2,1\r", b"TN 2,1\r");
    mock.expect(wire(&sent), b"");
    expect_end(&mut mock);
    let mut kiss = Radio::new(mock).enter_kiss(TncDataBand::B).await?;
    kiss.send_packet(&sent).await?;
    takes_commands(kiss.exit().await?).await
}

/// The first answer after KISS mode comes too late. It is not taken for the
/// answer to the second question, whose answer would then be that of the next
/// command.
#[tokio::test(start_paused = true)]
async fn a_late_answer_is_not_taken_for_the_next_one() -> TestResult {
    let mut mock = at_the_kiss_interface();
    mock.expect(END, b"");
    mock.expect_partial_then_hang_with_late(QUESTION, b"TN 0", b",1\r");
    mock.expect(END_AFTER_A_PART, b"");
    mock.expect(QUESTION, b"?\r");
    mock.expect(QUESTION, b"TN 0,1\r");
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
    let kiss = Radio::new(mock).enter_kiss(TncDataBand::B).await?;
    takes_commands(kiss.exit().await?).await
}

#[tokio::test(start_paused = true)]
async fn packets_that_keep_coming_do_not_make_the_wait_longer() -> TestResult {
    let limit = Duration::from_secs(1);
    let mut mock = quiet_line();
    for _ in 0..3 {
        mock.queue_read_delayed(wire(&packet("heard")?), Duration::from_millis(400));
    }
    mock.expect(QUESTION, b"TN 0,1\r");
    let mut radio = Radio::new(mock);
    let asked = Instant::now();
    let answer = radio.ask_tnc(limit).await?;
    assert_eq!(
        (answer, asked.elapsed()),
        (None, limit),
        "no answer in time"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_does_not_answer_takes_no_commands() -> TestResult {
    let mut mock = quiet_line();
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,1\r", b"TN 2,1\r");
    mock.expect(END, b"");
    mock.expect(QUESTION, b"");
    mock.expect(END_AFTER_A_PART, b"");
    mock.expect(QUESTION, b"");
    let (radio, error) = failed(Radio::new(mock).enter_kiss(TncDataBand::B).await)?;
    assert!(matches!(error, Error::Timeout(_)), "{error:?}");
    assert!(radio.cat_recovery_required(), "KISS mode may be on");
    radio.transport.assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn another_answer_than_the_requested_one_blocks_commands() -> TestResult {
    for answer in [b"TN 0,0\r", b"TN 2,1\r"] {
        let mut mock = quiet_line();
        mock.expect(b"TN\r", b"TN 0,0\r");
        mock.expect(b"TN 2,0\r", answer);
        let (mut radio, error) = failed(Radio::new(mock).enter_kiss(TncDataBand::A).await)?;
        assert!(matches!(error, Error::Timeout(_)), "{error:?}");
        let next = radio.identify().await;
        assert!(matches!(next, Err(Error::CatRecoveryRequired)), "{next:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_session_needs_a_radio_in_kiss_mode() -> TestResult {
    let mmdvm = CatState::BinaryProven(BinaryProtocolProof::Mmdvm { data_band: None });
    for state in [CatState::Ready, mmdvm] {
        let mut radio = Radio::new(MockTransport::new());
        radio.cat_state = state;
        let (radio, error) = failed(radio.into_kiss_session())?;
        assert!(matches!(error, Error::BinaryModeNotProven), "{error:?}");
        assert_eq!(radio.cat_state, state, "the radio is as before");
    }
    Ok(())
}

/// The connection ends, and comes back later.
#[tokio::test(start_paused = true)]
async fn after_a_failed_connection_the_radio_can_be_brought_back() -> TestResult {
    let sent = packet("sent")?;
    let mut mock = at_the_kiss_interface();
    mock.expect_eof(wire(&sent));
    mock.expect_hang(b"ID\r");
    mock.expect(END, b"");
    mock.expect(QUESTION, b"TN 0,1\r");
    mock.expect(b"ID\r", b"ID TH-D75\r");
    let mut kiss = Radio::new(mock).enter_kiss(TncDataBand::B).await?;
    let ended = send_and_receive(&mut kiss, &sent).await;
    assert!(matches!(ended, Err(KissLinkError::Closed)), "{ended:?}");

    let (mut radio, error) = failed(kiss.exit().await)?;
    assert!(
        matches!(error, Error::Kiss(KissLinkError::Failed)),
        "{error:?}"
    );
    assert!(error.is_link_lost(), "{error:?}");
    assert!(radio.cat_recovery_required(), "no commands yet");
    radio.recover_cat().await?;
    assert!(!radio.cat_recovery_required(), "ready");
    radio.transport.assert_complete();
    Ok(())
}

/// The connection is opened again once. A second silence is an error.
#[tokio::test(start_paused = true)]
async fn a_silent_radio_gets_a_new_connection() -> TestResult {
    for answers in [true, false] {
        let mut mock = at_the_kiss_interface();
        mock.expect(END, b"");
        mock.expect(QUESTION, b"");
        mock.expect(END_AFTER_A_PART, b"");
        mock.expect(QUESTION, b"");
        mock.expect_reopen(Ok(()));
        if answers {
            mock.expect(b"ID\r", b"ID TH-D75\r");
            mock.expect(b"TN\r", b"TN 0,1\r");
            mock.expect(b"TN 0,0\r", b"TN 0,0\r");
        } else {
            mock.expect(b"ID\r", b"");
            mock.expect(END, b"");
            mock.expect(QUESTION, b"");
            mock.expect(END_AFTER_A_PART, b"");
            mock.expect(QUESTION, b"");
        }
        let kiss = Radio::new(mock).enter_kiss(TncDataBand::B).await?;
        let result = kiss.exit().await;
        if answers {
            let radio = result?;
            radio.transport.assert_reopen_script_complete();
            takes_commands(radio).await?;
            continue;
        }
        let (radio, error) = failed(result)?;
        assert!(
            matches!(error, Error::CatRestorationFailed { .. }),
            "{error:?}"
        );
        assert!(radio.cat_recovery_required(), "no commands");
        radio.transport.assert_reopen_script_complete();
        radio.transport.assert_complete();
    }
    Ok(())
}
