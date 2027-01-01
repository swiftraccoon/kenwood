//! Tests of a reset, with a scripted radio.

use std::time::Duration;

use kenwood_transport::MockTransport;
use tokio::time::Instant;

use super::*;
use crate::error::{McpError, ProtocolError};
use crate::radio::RESET_TIMEOUT;
use crate::transport::fixture::Rfcomm;
use crate::types::{Band, OperatingMode};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A radio that says who it is.
fn script() -> MockTransport {
    let mut script = MockTransport::new();
    script.expect(b"ID\r", b"ID TM-D750\r");
    script.expect(b"FV\r", b"FV 1.03\r");
    script.expect(b"TY\r", b"TY K,2,1\r");
    script
}

const fn is_timeout(reset: &Result<(), Error>) -> bool {
    matches!(
        reset,
        Err(Error::Timeout {
            operation: TimeoutOperation::Command(CommandName::Sr),
            ..
        })
    )
}

/// Nothing more is sent on the connection of a radio that was reset.
async fn assert_retired<T: Transport>(radio: &mut Radio<T>) {
    let blocked = radio.identify().await;
    assert!(
        matches!(blocked, Err(Error::Mcp(McpError::ConnectionRetired))),
        "{blocked:?}"
    );
}

#[tokio::test]
async fn it_succeeds_when_the_connection_ends() -> TestResult {
    for (kind, line) in [
        (ResetKind::Vfo, b"SR 0\r"),
        (ResetKind::Partial, b"SR 1\r"),
        (ResetKind::Full, b"SR 2\r"),
    ] {
        for end_of_input in [true, false] {
            let mut script = script();
            if end_of_input {
                script.expect_eof(line);
            } else {
                // With nothing queued the next read fails, as a read from an
                // unplugged serial port does.
                script.expect(line, b"");
            }
            let mut radio = Radio::new(script);
            radio.reset(kind).await?;
            assert_retired(&mut radio).await;
            radio.into_transport().assert_complete();
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_refused_one_leaves_the_connection_usable() -> TestResult {
    let mut script = script();
    script.expect(b"SR 0\r", b"?\r");
    script.expect(b"ID\r", b"ID TM-D750\r");
    script.expect(b"SR 1\r", b"N\r");
    script.expect(b"ID\r", b"ID TM-D750\r");
    script.expect(b"MD 0\r", b"MD 0,0\r");
    let mut radio = Radio::new(script);
    let rejected = radio.reset(ResetKind::Vfo).await;
    assert!(
        matches!(
            rejected,
            Err(Error::Protocol(ProtocolError::Rejected {
                command: CommandName::Sr
            }))
        ),
        "{rejected:?}"
    );
    let unavailable = radio.reset(ResetKind::Partial).await;
    assert!(
        matches!(
            unavailable,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Sr
            }))
        ),
        "{unavailable:?}"
    );
    assert_eq!(radio.get_operating_mode(Band::A).await?, OperatingMode::Fm);
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn one_without_an_outcome_is_an_error_and_blocks_the_connection() -> TestResult {
    let mut silence = script();
    silence.expect_hang(b"SR 0\r");
    silence.expect_hang(b"ID\r");
    let mut silent = Radio::new(silence);
    let timed_out = silent.reset(ResetKind::Vfo).await;
    assert!(is_timeout(&timed_out), "{timed_out:?}");

    let mut unwritten = Radio::new(script());
    let failed = unwritten.reset(ResetKind::Vfo).await;
    assert!(
        matches!(failed, Err(Error::Transport(TransportError::Write(_)))),
        "it was not sent: {failed:?}"
    );

    for mut radio in [silent, unwritten] {
        let blocked = radio.get_operating_mode(Band::A).await;
        assert!(
            matches!(blocked, Err(Error::Mcp(McpError::RecoveryRequired))),
            "{blocked:?}"
        );
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// As at the port of the main unit just after a start. The radio answers the
/// next command twice then.
#[tokio::test(start_paused = true)]
async fn one_that_the_radio_ignores_is_sent_again() -> TestResult {
    let mut ignored = script();
    for _ in 1..TRIES {
        ignored.expect_hang(b"SR 0\r");
        ignored.expect(b"ID\r", b"ID TM-D750\rID TM-D750\r");
    }
    ignored.expect_eof(b"SR 0\r");
    let mut radio = Radio::new(ignored);
    radio.reset(ResetKind::Vfo).await?;
    assert_retired(&mut radio).await;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn one_that_the_radio_always_ignores_changes_nothing() -> TestResult {
    let mut always = script();
    for _ in 0..TRIES {
        always.expect_hang(b"SR 0\r");
        always.expect(b"ID\r", b"ID TM-D750\rID TM-D750\r");
    }
    always.expect(b"MD 0\r", b"MD 0,0\r");
    let mut radio = Radio::new(Rfcomm(always));
    let ignored = radio.reset(ResetKind::Vfo).await;
    assert!(matches!(ignored, Err(Error::ResetIgnored)), "{ignored:?}");
    let mode = radio.get_operating_mode(Band::A).await?;
    assert_eq!(mode, OperatingMode::Fm, "the connection goes on");
    radio.into_transport().0.assert_complete();
    Ok(())
}

/// A radio that is about to start again can still answer, so a short time limit
/// does not make it one that ignores the reset.
#[tokio::test(start_paused = true)]
async fn the_radio_has_time_to_go_away() -> TestResult {
    let mut silence = script();
    silence.expect_hang(b"SR 0\r");
    silence.expect_eof(b"ID\r");
    let mut radio = Radio::new(silence);
    radio.set_timeout(Duration::from_millis(100));
    let sent = Instant::now();
    radio.reset(ResetKind::Vfo).await?;
    assert_eq!(sent.elapsed(), RESET_TIMEOUT);
    radio.into_transport().assert_complete();
    Ok(())
}

/// The computer keeps the connection for some time after the radio has left it.
#[tokio::test(start_paused = true)]
async fn over_bluetooth_silence_is_the_end_of_the_connection() -> TestResult {
    let mut gone = script();
    gone.expect_hang(b"SR 0\r");
    gone.expect_hang(b"ID\r");
    let mut radio = Radio::new(Rfcomm(gone));
    radio.reset(ResetKind::Vfo).await?;
    assert_retired(&mut radio).await;
    radio.into_transport().0.assert_complete();

    let mut noticed_late = script();
    noticed_late.expect_hang(b"SR 0\r");
    noticed_late.expect_eof(b"ID\r");
    let mut radio = Radio::new(Rfcomm(noticed_late));
    radio.reset(ResetKind::Vfo).await?;
    assert_retired(&mut radio).await;
    radio.into_transport().0.assert_complete();
    Ok(())
}
