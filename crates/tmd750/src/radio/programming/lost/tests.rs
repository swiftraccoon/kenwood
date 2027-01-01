//! Tests of the end of a session at another port. What the radio does in the
//! scripts is what firmware 1.02 and 1.03 do in an emulator.

use std::time::Duration;

use tokio::time::{Instant, sleep};

use super::super::script::{STUCK, Script, Step};
use super::*;
use crate::error::McpError;
use crate::protocol::mcp::ENTER;
use crate::types::{Address, Page};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The bytes that a name in a script stands for.
fn bytes(name: &str) -> Vec<u8> {
    match name {
        "identify" => b"ID\r".to_vec(),
        "firmware" => b"FV\r".to_vec(),
        "type" => b"TY\r".to_vec(),
        "model" => b"ID TM-D750\r".to_vec(),
        "version" => b"FV 1.03\r".to_vec(),
        "variant" => b"TY K,2,1\r".to_vec(),
        "squelch" => b"SQ 0\r".to_vec(),
        "level" => b"SQ 0,7\r".to_vec(),
        "enter" => ENTER.to_vec(),
        "0M" => b"0M\r".to_vec(),
        "request" => vec![b'R', 0, 0, 8, 40],
        "own-exit" => vec![EXIT],
        "exit" => b"E\r".to_vec(),
        "?" => b"?\r".to_vec(),
        "06" => vec![ACK],
        "position" => b"$GPGGA,000000,,,,,0,,,,,,,,*7A\r\n".to_vec(),
        // A frame of a D-STAR modem, which holds the byte of a confirmation.
        "frame" => vec![0xE0, 4, 1, ACK],
        "end-of-the-connection" => Vec::new(),
        _ => unreachable!("{name} has no bytes"),
    }
}

const IDENTIFY: [Step; 3] = [
    ("identify", "1:model"),
    ("firmware", "1:version"),
    ("type", "1:variant"),
];

/// A connection to a radio that expects `steps`.
fn at_other_port(steps: &[Step]) -> Radio<Script> {
    Radio::new(Script::new(bytes, steps))
}

/// Whether the radio has not confirmed the end.
const fn is_unconfirmed(ended: &Result<(), Error>) -> bool {
    matches!(
        ended,
        Err(Error::Timeout {
            operation: TimeoutOperation::Acknowledgement(AckStage::Exit),
            timeout: SESSION_IDLE_LIMIT,
        })
    )
}

/// Before the radio confirms the entry it can take commands. Before it confirms
/// the exit, that can be on its way or lost. After that nothing is lost, even
/// if a read has failed before.
#[tokio::test(start_paused = true)]
async fn only_a_session_that_has_begun_and_not_ended_is_lost() -> TestResult {
    const CUT: &str = "1:end-of-the-connection";
    const LEVEL: &str = "0:level";
    const LEVEL_AND_FAILURE: &str = "0:level 0:end-of-the-connection";
    const BEGUN: Step = ("enter", "970:0M");
    let page = Page::new(Address::new(8)?, 40)?;
    for (level, last_steps, is_lost, is_error) in [
        (LEVEL, &[("enter", CUT)][..], false, true),
        (LEVEL, &[BEGUN, ("request", CUT)], true, true),
        (LEVEL, &[BEGUN, ("own-exit", CUT)], true, false),
        (LEVEL, &[BEGUN, ("own-exit", "3:06")], false, false),
        (
            LEVEL_AND_FAILURE,
            &[BEGUN, ("own-exit", "3:06")],
            false,
            false,
        ),
    ] {
        let ready = [("squelch", LEVEL), ("level", level)];
        let mut radio = at_other_port(&[&IDENTIFY[..], &ready, last_steps].concat());
        let _identity = radio.identify().await?;
        let result = match radio.enter_mcp().await {
            Ok(mut session) if is_error => session.read_page(page).await.map(|_data| ()),
            Ok(session) => session.exit().await,
            Err(error) => Err(error),
        };
        assert_eq!(result.is_err(), is_error, "{last_steps:?}: {result:?}");
        assert_eq!(radio.has_lost_a_session(), is_lost, "{last_steps:?}");
        assert_eq!(radio.into_transport().left(), []);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_radio_takes_the_end_at_another_port() -> TestResult {
    let mut radio = at_other_port(&[("exit", "3:06")]);
    let begun = Instant::now();
    radio.end_lost_session().await?;
    assert_eq!(begun.elapsed(), Duration::from_millis(3));
    let ended = radio.identify().await;
    assert!(
        matches!(ended, Err(Error::Mcp(McpError::ConnectionRetired))),
        "the radio starts again: {ended:?}"
    );
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}

/// The radio can lose a line between the panel and the main unit.
#[tokio::test(start_paused = true)]
async fn the_end_is_sent_until_the_radio_confirms_it() -> TestResult {
    let steps = [("exit", ""), ("exit", ""), ("exit", "0:position 5:06")];
    let mut radio = at_other_port(&steps);
    let begun = Instant::now();
    radio.end_lost_session().await?;
    let waited = 2 * LONE_ACK_ANSWER_TIME + Duration::from_millis(5);
    assert_eq!(begun.elapsed(), waited);
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}

/// The connection can hold it back.
#[tokio::test(start_paused = true)]
async fn a_late_confirmation_counts() -> TestResult {
    let mut radio = at_other_port(&[("exit", "250:06"), ("exit", "")]);
    let begun = Instant::now();
    radio.end_lost_session().await?;
    assert_eq!(begun.elapsed(), Duration::from_millis(250));
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}

/// The radio waits for one second only. The first port is that of another
/// radio, or takes nothing, or fails.
#[tokio::test(start_paused = true)]
async fn the_second_port_does_not_wait_for_the_first_one() -> TestResult {
    for (answer, waited) in [
        ("2:?", LONE_ACK_ANSWER_TIME),
        (STUCK, LONE_ACK_ANSWER_TIME),
        ("0:end-of-the-connection", Duration::ZERO),
    ] {
        let first = at_other_port(&[("exit", answer)]);
        let mut ports = [first, at_other_port(&[("exit", "3:06")])];
        let begun = Instant::now();
        end_lost_session_at(&mut ports).await?;
        let expected = waited + Duration::from_millis(3);
        assert_eq!(begun.elapsed(), expected, "{answer}");
        for port in ports {
            assert_eq!(port.into_transport().left(), [], "{answer}");
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_takes_commands_goes_on() -> TestResult {
    let steps = [&[("exit", "2:?"); 5][..], &IDENTIFY].concat();
    let mut radio = at_other_port(&steps);
    let begun = Instant::now();
    let ended = radio.end_lost_session().await;
    assert!(is_unconfirmed(&ended), "{ended:?}");
    assert_eq!(begun.elapsed(), SESSION_IDLE_LIMIT);
    let unknown = radio.get_dv_gateway_mode().await;
    assert!(
        matches!(unknown, Err(Error::Mcp(McpError::RecoveryRequired))),
        "it has to show that it takes commands: {unknown:?}"
    );
    let _identity = radio.identify().await?;
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}

/// The port can be that of a D-STAR modem, with a call that came before the
/// session.
#[tokio::test(start_paused = true)]
async fn what_came_before_confirms_nothing() -> TestResult {
    let mut steps = IDENTIFY.to_vec();
    if let Some((_, answers)) = steps.last_mut() {
        *answers = "1:variant 2:frame";
    }
    steps.extend([("exit", ""); 5]);
    let mut radio = at_other_port(&steps);
    let _identity = radio.identify().await?;
    sleep(Duration::from_millis(5)).await;
    let ended = radio.end_lost_session().await;
    assert!(is_unconfirmed(&ended), "{ended:?}");
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_port_that_fails_as_well_is_not_waited_for() -> TestResult {
    let mut radio = at_other_port(&[("exit", "4:end-of-the-connection")]);
    let begun = Instant::now();
    let ended = radio.end_lost_session().await;
    assert!(matches!(ended, Err(Error::Transport(_))), "{ended:?}");
    assert_eq!(begun.elapsed(), Duration::from_millis(4));
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_connection_with_its_own_session_sends_nothing() -> TestResult {
    let entry = [
        ("squelch", "0:level"),
        ("level", "0:level"),
        ("enter", "970:0M"),
    ];
    let mut radio = at_other_port(&[&IDENTIFY[..], &entry].concat());
    let _identity = radio.identify().await?;
    let _session = radio.enter_mcp().await?;
    let ended = radio.end_lost_session().await;
    assert!(
        matches!(ended, Err(Error::Mcp(McpError::SessionActive))),
        "{ended:?}"
    );
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}
