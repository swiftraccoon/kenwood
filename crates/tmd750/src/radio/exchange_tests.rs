//! Tests of sending a command and finding the answer that belongs to it.

use kenwood_transport::MockTransport;
use tokio::time::{Instant, timeout};

use super::*;
use crate::protocol::line::CatLine;
use crate::types::{BandControl, SquelchLevel, StepCount, StepDirection, TuningMode, VolumeLevel};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Commands with what the radio answers.
pub(super) type Script<'a> = &'a [(&'a str, &'a str)];

const ID: (&str, &str) = ("ID", "ID TM-D750\r");
const FIRMWARE_AND_TYPE: Script<'_> = &[("FV", "FV 1.03\r"), ("TY", "TY K,2,1\r")];
pub(super) const IDENTITY: Script<'_> = &[ID, ("FV", "FV 1.03\r"), ("TY", "TY K,2,1\r")];

/// A connection to a radio that answers as in `script`.
pub(super) fn connected(script: Script<'_>) -> Radio<MockTransport> {
    let mut transport = MockTransport::new();
    for (command, reply) in script {
        transport.expect(format!("{command}\r").into_bytes(), reply.as_bytes());
    }
    transport.pend_when_empty();
    Radio::new(transport)
}

/// The same after the radio has said who it is.
pub(super) async fn identified(script: Script<'_>) -> Result<Radio<MockTransport>, Error> {
    let mut radio = connected(&[IDENTITY, script].concat());
    let _identity = radio.identify().await?;
    Ok(radio)
}

/// Check that the radio got every command of its script. It answers no other.
pub(super) fn assert_all_sent(radio: Radio<MockTransport>) {
    radio.into_transport().assert_complete();
}

pub(super) const fn is_rejected<V>(result: &Result<V, Error>) -> bool {
    matches!(result, Err(Error::Protocol(ProtocolError::Rejected { .. })))
}

pub(super) const fn is_not_available<V>(result: &Result<V, Error>) -> bool {
    matches!(
        result,
        Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
    )
}

const fn is_uncertain<V>(result: &Result<V, Error>) -> bool {
    matches!(result, Err(Error::Mcp(McpError::RecoveryRequired)))
}

#[tokio::test(start_paused = true)]
async fn the_question_mark_for_another_line_does_not_refuse_a_change() -> TestResult {
    let mut radio = identified(&[
        ("SQ 0,7", "?\r"),
        ("ID", "SQ 0,7\rID TM-D750\r"),
        ("SQ 0", "SQ 0,7\r"),
    ])
    .await?;
    radio.set_squelch(Band::A, SquelchLevel::new(7)?).await?;
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_refused_change_is_not_sent_again() -> TestResult {
    let mut radio =
        identified(&[("SQ 0,7", "?\r"), ("ID", "ID TM-D750\r"), ("GW", "GW 0\r")]).await?;
    let refused = radio.set_squelch(Band::A, SquelchLevel::new(7)?).await;
    assert!(is_rejected(&refused), "{refused:?}");
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_refused_reading_is_sent_again_once() -> TestResult {
    let mut radio = connected(&[
        ("SQ 0", "?\r"),
        ("ID", "ID TM-D750\r"),
        ("SQ 0", "SQ 0,7\r"),
        ("SQ 0", "?\r"),
        ("ID", "ID TM-D750\r"),
        ("SQ 0", "?\r"),
        ("ID", "ID TM-D750\r"),
    ]);
    assert_eq!(radio.get_squelch(Band::A).await?.as_raw(), 7);
    let refused = radio.get_squelch(Band::A).await;
    assert!(is_rejected(&refused), "{refused:?}");
    assert_all_sent(radio);
    Ok(())
}

/// The radio answers the next command twice after some of the lines that it
/// refuses, and it can refuse the `ID` for what another program has sent.
#[tokio::test(start_paused = true)]
async fn what_comes_around_the_answer_to_the_id_is_discarded() -> TestResult {
    let mut radio = connected(&[
        ("SQ 0", "?\r"),
        ("ID", "?\rID TM-D750\rID TM-D750\r"),
        ("SQ 0", "SQ 0,7\r"),
        ("SQ 1", "SQ 1,3\r"),
    ]);
    assert_eq!(radio.get_squelch(Band::A).await?.as_raw(), 7);
    assert_eq!(radio.get_squelch(Band::B).await?.as_raw(), 3);
    assert_all_sent(radio);
    Ok(())
}

/// While the radio scans, it refuses the first change and ends the scan. For up
/// to 20 ms after that it refuses others, too.
#[tokio::test(start_paused = true)]
async fn a_change_that_is_not_available_is_sent_again_once() -> TestResult {
    let mut radio = identified(&[
        ("SQ 0,7", "N\r"),
        ("SQ 0,7", "SQ 0,7\r"),
        ("SQ 0", "SQ 0,7\r"),
        ("SQ 0,7", "N\r"),
        ("SQ 0,7", "N\r"),
        ("SQ 0", "N\r"),
    ])
    .await?;
    let level = SquelchLevel::new(7)?;
    let started = Instant::now();
    radio.set_squelch(Band::A, level).await?;
    let waited = started.elapsed();
    assert!(waited > Duration::from_millis(20), "{waited:?}");
    let refused = radio.set_squelch(Band::A, level).await;
    assert!(is_not_available(&refused), "{refused:?}");
    let refused = radio.get_squelch(Band::A).await;
    assert!(is_not_available(&refused), "{refused:?}");
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn what_does_more_the_second_time_is_sent_once() -> TestResult {
    let mut radio = identified(&[
        ("BE", "N\r"),
        ("BC", "BC 0,0\r"),
        ("VM 0", "VM 0,0\r"),
        ("FQ 0", "FQ 0,0145000000\r"),
        ("UP 001", "N\r"),
        ("VM 0,1", "N\r"),
    ])
    .await?;
    let beacon = radio.send_aprs_beacon().await;
    assert!(is_not_available(&beacon), "{beacon:?}");
    let step = radio.step(Band::A, StepDirection::Up, StepCount::ONE).await;
    assert!(is_not_available(&step), "{step:?}");
    let line = radio.send_cat_line(&CatLine::new("VM 0,1")?).await?;
    assert_eq!(line, Response::NotAvailable);
    assert_all_sent(radio);
    Ok(())
}

/// The radio answers the command after a change of the volume twice.
#[tokio::test(start_paused = true)]
async fn an_id_takes_the_second_answer_after_a_change_of_the_volume() -> TestResult {
    let mut radio = identified(&[
        ("AG 0,050", "AG 0,050\r"),
        ("ID", "ID TM-D750\rID TM-D750\r"),
        ("AG 0", "AG 0,050\r"),
        ("AG 0,060", "AG 0,060\r"),
        ("ID", "ID TM-D750\rID TM-D750\r"),
        ("BC", "BC 1,0\r"),
        ("AG 0", "AG 0,060\r"),
    ])
    .await?;
    radio.set_volume(Band::A, VolumeLevel::new(50)?).await?;
    let line = radio.send_cat_line(&CatLine::new("AG 0,060")?).await?;
    let level = VolumeLevel::new(60)?;
    assert_eq!(
        line,
        Response::Volume {
            band: Band::A,
            level
        }
    );
    let roles = BandControl {
        control: Band::B,
        ptt: Band::A,
    };
    assert_eq!(radio.get_band_control().await?, roles);
    let line = radio.send_cat_line(&CatLine::new("AG 0")?).await?;
    assert_eq!(
        line,
        Response::Volume {
            band: Band::A,
            level
        },
        "no ID follows a reading"
    );
    assert_all_sent(radio);
    Ok(())
}

/// What a stopped program has left at the port stands in front of the first
/// `ID`.
#[tokio::test(start_paused = true)]
async fn identify_asks_again_after_a_refusal() -> TestResult {
    for refusal in ["?\r", "N\r"] {
        let mut radio = connected(&[&[("ID", refusal)], IDENTITY].concat());
        assert_eq!(radio.identify().await?.firmware.as_str(), "1.03");
        assert_all_sent(radio);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn identify_reports_silence_and_never_a_refusal() -> TestResult {
    for script in [&[("ID", "")][..], &[("ID", "?\r"), ("ID", "")]] {
        let mut radio = connected(script);
        let silent = radio.identify().await;
        assert!(
            matches!(
                silent,
                Err(Error::Timeout {
                    operation: TimeoutOperation::Command(CommandName::Id),
                    timeout: FIRST_REPLY_TIMEOUT | DEFAULT_TIMEOUT,
                })
            ),
            "{silent:?}"
        );
        assert_all_sent(radio);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn identify_brings_the_connection_back_after_a_timeout() -> TestResult {
    let mut radio = connected(
        &[
            IDENTITY,
            &[("SQ 0", ""), ("ID", "SQ 0,7\rID TM-D750\r")],
            FIRMWARE_AND_TYPE,
            &[("SQ 0", "SQ 0,9\r")],
        ]
        .concat(),
    );
    let _identity = radio.identify().await?;
    let unanswered = radio.get_squelch(Band::A).await;
    assert!(
        matches!(
            unanswered,
            Err(Error::Timeout {
                timeout: DEFAULT_TIMEOUT,
                ..
            })
        ),
        "{unanswered:?}"
    );
    let blocked = radio.get_squelch(Band::A).await;
    assert!(is_uncertain(&blocked), "{blocked:?}");
    let _identity = radio.identify().await?;
    assert_eq!(
        radio.get_squelch(Band::A).await?.as_raw(),
        9,
        "the late reply is not taken for this one"
    );
    assert_all_sent(radio);
    Ok(())
}

/// A connection where nothing answers is found out soon. A radio that has
/// answered gets more time, because it can be busy with a program at another
/// port.
#[tokio::test(start_paused = true)]
async fn a_reply_has_less_time_while_the_radio_is_silent() -> TestResult {
    let mut radio = connected(&[&[("ID", "")], IDENTITY, &[("GW", ""), ("ID", "")]].concat());
    for expected in [Some(FIRST_REPLY_TIMEOUT), None, Some(FIRST_REPLY_TIMEOUT)] {
        let started = Instant::now();
        let identity = radio.identify().await;
        if let Some(expected) = expected {
            assert!(
                matches!(identity, Err(Error::Timeout { timeout, .. }) if timeout == expected),
                "{identity:?}"
            );
            assert_eq!(started.elapsed(), expected);
        } else {
            let _identity = identity?;
            let gateway = radio.get_dv_gateway_mode().await;
            assert!(
                matches!(
                    gateway,
                    Err(Error::Timeout {
                        timeout: DEFAULT_TIMEOUT,
                        ..
                    })
                ),
                "{gateway:?}"
            );
        }
    }
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_limit_of_the_caller_holds_for_the_first_reply_too() -> TestResult {
    for limit in [Duration::from_millis(200), Duration::from_secs(9)] {
        let mut radio = connected(&[("ID", "")]);
        radio.set_timeout(limit);
        let started = Instant::now();
        let silent = radio.identify().await;
        assert!(matches!(silent, Err(Error::Timeout { .. })), "{silent:?}");
        assert_eq!(started.elapsed(), limit);
    }
    Ok(())
}

/// The reply comes after `delay`. The future that waits for it is dropped
/// before that.
async fn drop_a_reading(
    delay: Duration,
    script: Script<'_>,
) -> Result<Radio<MockTransport>, Box<dyn std::error::Error>> {
    let mut transport = MockTransport::new();
    transport.expect(b"SQ 0\r", b"");
    transport.queue_read_delayed(b"SQ 0,7\r", delay);
    for (command, reply) in script {
        transport.expect(format!("{command}\r").into_bytes(), reply.as_bytes());
    }
    transport.pend_when_empty();
    let mut radio = Radio::new(transport);
    let dropped = timeout(Duration::from_millis(10), radio.get_squelch(Band::A)).await;
    assert!(dropped.is_err(), "{dropped:?}");
    Ok(radio)
}

#[tokio::test(start_paused = true)]
async fn the_next_method_discards_the_reply_to_a_dropped_one() -> TestResult {
    let delay = Duration::from_millis(800);
    let started = Instant::now();
    let mut radio = drop_a_reading(delay, &[("SQ 0", "SQ 0,9\r")]).await?;
    assert_eq!(radio.get_squelch(Band::A).await?.as_raw(), 9);
    assert_eq!(started.elapsed(), delay);
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_dropped_method_has_the_time_that_it_had() -> TestResult {
    let mut radio = drop_a_reading(Duration::from_secs(60), IDENTITY).await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let started = Instant::now();
    let next = radio.get_dv_gateway_mode().await;
    assert!(
        matches!(
            next,
            Err(Error::Timeout {
                operation: TimeoutOperation::Command(CommandName::Sq),
                timeout: FIRST_REPLY_TIMEOUT,
            })
        ),
        "{next:?}"
    );
    assert_eq!(started.elapsed(), Duration::from_millis(490));
    let blocked = radio.get_dv_gateway_mode().await;
    assert!(is_uncertain(&blocked), "{blocked:?}");
    Ok(())
}

/// What has arrived meanwhile is read, however late the next method is called.
#[tokio::test(start_paused = true)]
async fn a_dropped_method_may_be_followed_much_later() -> TestResult {
    let mut transport = MockTransport::new();
    transport.expect_reads(b"SQ 0\r", []);
    transport.expect(b"SQ 0\r", b"SQ 0,9\r");
    transport.pend_when_empty();
    let mut radio = Radio::new(transport);
    let dropped = timeout(Duration::from_millis(10), radio.get_squelch(Band::A)).await;
    assert!(dropped.is_err(), "{dropped:?}");
    tokio::time::sleep(Duration::from_secs(60)).await;
    radio.transport.queue_read(b"SQ 0,7\r");
    assert_eq!(radio.get_squelch(Band::A).await?.as_raw(), 9);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_dropped_method_that_was_refused_does_not_disturb_the_next_one() -> TestResult {
    let mut transport = MockTransport::new();
    transport.expect(b"SQ 0\r", b"");
    transport.queue_read_delayed(b"?\r", Duration::from_millis(20));
    transport.expect(b"ID\r", b"ID TM-D750\r");
    transport.expect(b"GW\r", b"GW 0\r");
    transport.pend_when_empty();
    let mut radio = Radio::new(transport);
    let dropped = timeout(Duration::from_millis(10), radio.get_squelch(Band::A)).await;
    assert!(dropped.is_err(), "{dropped:?}");
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn identify_after_a_dropped_method_does_not_wait_for_its_reply() -> TestResult {
    let mut radio = drop_a_reading(Duration::from_millis(500), IDENTITY).await?;
    let _identity = radio.identify().await?;
    assert_all_sent(radio);
    Ok(())
}

/// D-STAR data comes in at the port that takes the commands, with or without a
/// line end.
#[tokio::test(start_paused = true)]
async fn dstar_data_around_a_reply_is_kept_for_the_caller() -> TestResult {
    let cases: [(&[u8], &[&[u8]]); 5] = [
        (b"Hello from W1AWSQ 0,7\r", &[b"Hello from W1AW"]),
        (b"Hello from W1AW\rSQ 0,7\r", &[b"Hello from W1AW"]),
        (b"\x00\xFF\x12SQ 0,7\r", &[b"\x00\xFF\x12"]),
        (b"GP 1,0\rHi\rCQSQ 0,7\r", &[b"Hi", b"CQ"]),
        (b"73 SQ 0,x SQ 0,7\r", &[b"73 SQ 0,x "]),
    ];
    for (reply, data) in cases {
        let mut transport = MockTransport::new();
        transport.expect(b"SQ 0\r", reply);
        transport.pend_when_empty();
        let mut radio = Radio::new(transport);
        let level = radio.get_squelch(Band::A).await?;
        assert_eq!(level.as_raw(), 7, "{}", reply.escape_ascii());
        for bytes in data {
            assert_eq!(
                radio.take_output(),
                Some(PcOutput::DvData(bytes.to_vec())),
                "{}",
                reply.escape_ascii()
            );
        }
        assert_eq!(radio.take_output(), None, "{}", reply.escape_ascii());
    }
    Ok(())
}

/// The reply to the `ID` after a `?` is found behind such data, too.
#[tokio::test(start_paused = true)]
async fn dstar_data_does_not_hide_the_answer_to_the_id() -> TestResult {
    let mut radio = connected(&[
        ("SQ 0", "?\r"),
        ("ID", "CQ CQID TM-D750\r"),
        ("SQ 0", "SQ 0,7\r"),
    ]);
    assert_eq!(radio.get_squelch(Band::A).await?.as_raw(), 7);
    assert_eq!(
        radio.take_output(),
        Some(PcOutput::DvData(b"CQ CQ".to_vec()))
    );
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_unreadable_reply_leaves_the_connection_usable() -> TestResult {
    let mut radio = identified(&[("VM 0,0", "VM 0,9\r"), ("GW", "GW 0\r")]).await?;
    let change = radio.set_tuning_mode(Band::A, TuningMode::Vfo).await;
    assert!(
        matches!(
            change,
            Err(Error::Protocol(ProtocolError::FieldParse { .. }))
        ),
        "{change:?}"
    );
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_error_names_the_command_of_a_callers_line() -> TestResult {
    let mut radio = identified(&[("VM 0", "")]).await?;
    let silent = radio.send_cat_line(&CatLine::new("VM 0")?).await;
    let Err(error) = silent else {
        return Err("the radio did not answer".into());
    };
    assert_eq!(error.to_string(), "VM timed out after 5s");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_line_of_the_caller_has_the_time_of_its_command() -> TestResult {
    let mut radio = identified(&[]).await?;
    radio.set_timeout(Duration::from_millis(10));
    for (line, expected) in [
        ("BT 1", BLUETOOTH_WRITE_TIMEOUT),
        ("VM 0", Duration::from_millis(10)),
    ] {
        let line = CatLine::new(line)?;
        assert_eq!(radio.reply_timeout(&Command::Raw { line }), expected);
    }
    assert_eq!(radio.reply_timeout(&Command::Receive), RELEASE_TIMEOUT);
    Ok(())
}
