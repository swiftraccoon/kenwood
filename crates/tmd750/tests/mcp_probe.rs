//! Tests of the probe, which tries out programming mode: what it sends, and
//! what its report says when it is stopped or fails.

use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use dstar_station as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use kenwood_tmd750::error::{AckStage, McpError, ProtocolError};
use kenwood_tmd750::protocol::mcp::{ACK, ENTER, EXIT, Header, NAK};
use kenwood_tmd750::radio::probe::{McpProbeOutcome, McpProbeStage};
use kenwood_tmd750::radio::programming::SessionExit;
use kenwood_tmd750::types::{Address, Page};
use kenwood_tmd750::{Error, Radio};
use kenwood_transport::MockTransport;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What ends KISS mode.
const END_KISS: &[u8] = &[0xC0, 0xFF, 0xC0];

/// The two parts that a probe reads.
fn parts() -> Result<[Page; 2], Error> {
    Ok([
        Page::new(Address::new(8)?, 40)?,
        Page::new(Address::new(327_681)?, 255)?,
    ])
}

fn identified() -> MockTransport {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.03\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
    mock
}

/// Expect the two commands which show that the radio does not transmit.
fn receives(mock: &mut MockTransport) {
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
}

/// A radio that is asked to enter programming mode next.
fn receiving() -> MockTransport {
    let mut mock = identified();
    receives(&mut mock);
    mock
}

fn entered() -> MockTransport {
    let mut mock = receiving();
    mock.expect(ENTER, b"0M\r");
    mock
}

/// Expect that `page` is read, which holds `byte` everywhere.
fn read(mock: &mut MockTransport, page: Page, byte: u8) {
    let data = vec![byte; page.len()];
    let answer = [&Header::write_request(page)[..], &data].concat();
    mock.expect(&Header::read_request(page), answer);
    mock.expect(&[ACK], &[ACK]);
}

/// Let the radio answer nothing more. The session asks for a while whether it
/// listens, and sends the exit then.
fn fall_silent(mock: &mut MockTransport) {
    mock.expect_hang(&[EXIT]);
    mock.expect_any_write();
    mock.pend_when_empty();
}

#[tokio::test]
async fn a_probe_reads_two_parts_and_leaves_programming_mode() -> TestResult {
    let [global, profile] = parts()?;
    let mut mock = entered();
    read(&mut mock, global, 0xA5);
    read(&mut mock, profile, 0x5A);
    mock.expect(&[EXIT], &[ACK]);
    let mut radio = Radio::new(mock);
    let report = radio.probe_mcp(|| false).await;
    assert!(
        matches!(report.outcome, McpProbeOutcome::AwaitingCatVerification),
        "{report:?}"
    );
    assert_eq!(report.exit, SessionExit::Acknowledged);
    let identity = report.identity.ok_or("the radio said what it is")?;
    assert_eq!(identity.firmware.as_str(), "1.03");
    assert_eq!(report.entry_reply.as_deref(), Some(&b"0M"[..]));
    let read: Vec<_> = report
        .segments
        .iter()
        .map(|part| (part.page, part.data.as_slice()))
        .collect();
    assert_eq!(read, [(global, &[0xA5; 40][..]), (profile, &[0x5A; 255])]);
    let command = radio.identify().await;
    assert!(
        matches!(command, Err(Error::Mcp(McpError::ConnectionRetired))),
        "{command:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// An earlier program can leave the port in KISS mode, where nothing answers.
#[tokio::test(start_paused = true)]
async fn a_probe_ends_the_kiss_mode_that_was_left_on() -> TestResult {
    let [global, profile] = parts()?;
    let mut mock = MockTransport::new();
    mock.expect_hang(b"ID\r");
    mock.expect_hang(b"ID\r");
    mock.expect_hang(END_KISS);
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.03\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
    receives(&mut mock);
    mock.expect(ENTER, b"0M\r");
    read(&mut mock, global, 7);
    read(&mut mock, profile, 7);
    mock.expect(&[EXIT], &[ACK]);
    let mut radio = Radio::new(mock);
    let report = radio.probe_mcp(|| false).await;
    assert!(
        matches!(report.outcome, McpProbeOutcome::AwaitingCatVerification),
        "{report:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// It is asked before the identity, the entry and each part, and at the end.
#[tokio::test]
async fn a_probe_stops_when_the_caller_says_so() -> TestResult {
    for stop in 1..=5_usize {
        let mut mock = match stop {
            1 => MockTransport::new(),
            2 => receiving(),
            _ => entered(),
        };
        let mut expected = parts()?.to_vec();
        expected.truncate(stop.saturating_sub(3));
        for page in &expected {
            read(&mut mock, *page, 7);
        }
        if stop > 2 {
            mock.expect(&[EXIT], &[ACK]);
        }
        let mut radio = Radio::new(mock);
        let mut asked = 0;
        let report = radio
            .probe_mcp(|| {
                asked += 1;
                asked >= stop
            })
            .await;
        assert!(
            matches!(report.outcome, McpProbeOutcome::Cancelled),
            "{report:?}"
        );
        let exit = if stop > 2 {
            SessionExit::Acknowledged
        } else {
            SessionExit::NotEntered
        };
        assert_eq!(report.exit, exit, "{stop}");
        assert_eq!(report.identity.is_some(), stop > 1);
        assert_eq!(report.entry_reply.is_some(), stop > 2);
        let read: Vec<Page> = report.segments.iter().map(|part| part.page).collect();
        assert_eq!(read, expected);
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The radio refuses the second part twice, or it falls silent there.
#[tokio::test(start_paused = true)]
async fn a_part_that_fails_keeps_the_one_before_it() -> TestResult {
    let [global, profile] = parts()?;
    for silent in [false, true] {
        let mut mock = entered();
        read(&mut mock, global, 7);
        let request = Header::read_request(profile);
        if silent {
            mock.expect_partial_then_hang(&request, b"W\x05");
            fall_silent(&mut mock);
        } else {
            for _ in 0..2 {
                mock.expect(&request, &[NAK]);
                mock.expect(&[ACK], &[NAK]);
            }
            mock.expect(&[EXIT], &[ACK]);
        }
        let mut radio = Radio::new(mock);
        let report = radio.probe_mcp(|| false).await;
        let McpProbeOutcome::Failed {
            stage: McpProbeStage::ProfileRead,
            error,
        } = &report.outcome
        else {
            return Err(format!("the second part failed: {report:?}").into());
        };
        if silent {
            assert!(matches!(error, Error::Timeout { .. }), "{error:?}");
            assert_eq!(report.exit, SessionExit::RecoveryRequired);
        } else {
            let refused = matches!(error, Error::Mcp(McpError::Refused { .. }));
            assert!(refused, "{error:?}");
            assert_eq!(report.exit, SessionExit::Acknowledged);
        }
        assert_eq!(report.segments.len(), 1);
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The cable is pulled after the second part, before it, or when the caller has
/// stopped the probe there. Then the radio confirms the end at its other port.
#[tokio::test]
async fn a_probe_that_ended_elsewhere_is_complete_if_no_part_is_missing() -> TestResult {
    let parts = parts()?;
    for (missing, stage) in [
        (0, McpProbeStage::Exit { was_stopped: false }),
        (1, McpProbeStage::ProfileRead),
        (1, McpProbeStage::Exit { was_stopped: true }),
    ] {
        let is_stopped = stage == McpProbeStage::Exit { was_stopped: true };
        let mut mock = entered();
        for part in parts.iter().take(parts.len() - missing) {
            read(&mut mock, *part, 7);
        }
        // Whatever is written now fails, because the script is over.
        let mut radio = Radio::new(mock);
        let mut asked = 0;
        let mut report = radio
            .probe_mcp(|| {
                asked += 1;
                // The fourth time is before the second part.
                is_stopped && asked >= 4
            })
            .await;
        assert!(radio.has_lost_a_session(), "{stage:?}");
        let McpProbeOutcome::Failed { stage: failed, .. } = report.outcome else {
            return Err(format!("the connection failed: {report:?}").into());
        };
        assert_eq!(failed, stage);

        report.mark_ended_elsewhere();
        assert_eq!(report.exit, SessionExit::Acknowledged);
        let is_right = match stage {
            McpProbeStage::Exit { was_stopped: true } => {
                matches!(report.outcome, McpProbeOutcome::Cancelled)
            }
            McpProbeStage::Exit { was_stopped: false } => {
                matches!(report.outcome, McpProbeOutcome::AwaitingCatVerification)
            }
            _ => matches!(report.outcome, McpProbeOutcome::Failed { .. }),
        };
        assert!(is_right, "{report:?}");
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// It ignores the request, refuses it, or answers nothing at all.
#[tokio::test(start_paused = true)]
async fn the_report_tells_a_radio_that_did_not_enter_from_one_that_may_have() -> TestResult {
    let mut ignored = receiving();
    ignored.expect_hang(ENTER);
    ignored.expect(b"ID\r", b"ID TM-D750\r");
    ignored.pend_when_empty();
    let mut refused = receiving();
    refused.expect(ENTER, b"N\r");
    refused.expect(b"ID\r", b"ID TM-D750\r");
    refused.pend_when_empty();
    let mut silent = receiving();
    silent.expect_hang(ENTER);
    fall_silent(&mut silent);
    for (mock, exit) in [
        (ignored, SessionExit::NotEntered),
        (refused, SessionExit::NotEntered),
        (silent, SessionExit::RecoveryRequired),
    ] {
        let mut radio = Radio::new(mock);
        let report = radio.probe_mcp(|| false).await;
        let McpProbeOutcome::Failed {
            stage: McpProbeStage::Entry,
            error,
        } = &report.outcome
        else {
            return Err(format!("the entry failed: {report:?}").into());
        };
        let did_not_enter = matches!(
            error,
            Error::Mcp(McpError::EntryIgnored) | Error::Protocol(ProtocolError::EntryReply { .. })
        );
        assert_eq!(did_not_enter, exit == SessionExit::NotEntered, "{error:?}");
        assert_eq!(report.exit, exit);
        assert_eq!(report.segments, []);
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// A radio that is silent after the exit has left programming mode. One that
/// goes on waiting for a request has not.
#[tokio::test(start_paused = true)]
async fn the_report_says_whether_the_radio_took_the_exit() -> TestResult {
    let [global, profile] = parts()?;
    for silent in [true, false] {
        let mut mock = entered();
        read(&mut mock, global, 7);
        read(&mut mock, profile, 7);
        if silent {
            mock.expect_hang(&[EXIT]);
            for zeros in [0, 239, 0] {
                mock.expect_hang([vec![0; zeros], vec![ACK]].concat());
            }
        } else {
            for _ in 0..3 {
                mock.expect_hang(&[EXIT]);
                mock.expect(&[ACK], &[NAK]);
            }
        }
        let mut radio = Radio::new(mock);
        let report = radio.probe_mcp(|| false).await;
        assert_eq!(report.segments.len(), 2);
        if silent {
            assert!(
                matches!(report.outcome, McpProbeOutcome::AwaitingCatVerification),
                "{report:?}"
            );
            assert_eq!(report.exit, SessionExit::Acknowledged);
        } else {
            assert!(
                matches!(
                    report.outcome,
                    McpProbeOutcome::Failed {
                        stage: McpProbeStage::Exit { was_stopped: false },
                        error: Error::Protocol(ProtocolError::MissingAck {
                            stage: AckStage::Exit,
                            byte: NAK
                        }),
                    }
                ),
                "{report:?}"
            );
            assert_eq!(report.exit, SessionExit::NotAcknowledged);
        }
        radio.into_transport().assert_complete();
    }
    Ok(())
}
