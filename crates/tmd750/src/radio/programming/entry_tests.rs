//! Tests of the entry into programming mode, when its reply is late or missing.

use std::time::Duration;

use tokio::time::Instant;

use super::exchange::LONG_ACK;
use super::script::{Script, Step};
use super::{ENTRY_ANSWER_TIME, McpSession};
use crate::error::{Error, McpError, ProtocolError, TimeoutOperation};
use crate::protocol::mcp::{ACK, ENTER, EXIT, Header, NAK, regions};
use crate::radio::Radio;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The bytes that a name in a script stands for.
fn bytes(name: &str) -> Vec<u8> {
    match name {
        "identify" => b"ID\r".to_vec(),
        "firmware" => b"FV\r".to_vec(),
        "type" => b"TY\r".to_vec(),
        "enter" => ENTER.to_vec(),
        "model" => b"ID TM-D750\r".to_vec(),
        "version" => b"FV 1.03\r".to_vec(),
        "variant" => b"TY K,2,1\r".to_vec(),
        "0M" => b"0M\r".to_vec(),
        "?" => b"?\r".to_vec(),
        "N" => b"N\r".to_vec(),
        "text" => b"Hello from W1AW\r".to_vec(),
        "position" => b"$GPGGA,000000,,,,,0,,,,,,,,*7A\r\n".to_vec(),
        "06" => vec![ACK],
        "long" => LONG_ACK.to_vec(),
        "15" => vec![NAK],
        "E" => vec![EXIT],
        "read" => Header::read_request(regions::SMALLEST_PAGE).to_vec(),
        "page" => [&Header::write_request(regions::SMALLEST_PAGE)[..], &[7; 32]].concat(),
        _ => unreachable!("{name} has no bytes"),
    }
}

const IDENTIFY: [Step; 3] = [
    ("identify", "1:model"),
    ("firmware", "1:version"),
    ("type", "1:variant"),
];

/// A radio that has said which one it is.
async fn identified(steps: &[Step]) -> Result<Radio<Script>, Error> {
    let mut radio = Radio::new(Script::new(bytes, &[&IDENTIFY, steps].concat()));
    let _identity = radio.identify().await?;
    Ok(radio)
}

#[tokio::test(start_paused = true)]
async fn the_session_begins_when_the_radio_is_in_programming_mode() -> TestResult {
    let cases: &[(&str, &[Step], u64)] = &[
        ("the reply comes", &[("enter", "970:0M")], 970),
        (
            "the reply comes after what the radio sends by itself",
            &[("enter", "300:position 970:0M")],
            970,
        ),
        (
            "the reply is late",
            &[("enter", "1250:0M"), ("identify", "")],
            1250,
        ),
        (
            "the reply was lost",
            &[("enter", ""), ("identify", ""), ("06", "3:15")],
            1503,
        ),
        (
            "a late answer to an earlier command stands in front of the reply",
            &[("enter", "3:model 970:0M")],
            970,
        ),
        (
            "the data of a D-STAR call stands in front of the reply",
            &[("enter", "3:text 970:0M")],
            970,
        ),
        (
            "the answer to a line of another program stands in front of the reply",
            &[("enter", "3:? 970:0M")],
            970,
        ),
        (
            "the same, and the reply was lost",
            &[("enter", "3:N"), ("identify", ""), ("06", "3:15")],
            1503,
        ),
        (
            "the reply was lost, and another program goes on sending lines",
            &[
                ("enter", "3:?"),
                ("identify", "3:?"),
                ("identify", "3:?"),
                ("identify", "3:?"),
                ("06", "3:15"),
            ],
            2103,
        ),
        (
            "the entry was put aside until the next command",
            &[("enter", ""), ("identify", "250:0M")],
            1450,
        ),
        (
            "the same, and the radio answers that command first",
            &[("enter", ""), ("identify", "3:model 970:0M")],
            2170,
        ),
        (
            "the same, and the entry ends while the radio is asked again",
            &[
                ("enter", ""),
                ("identify", "850:0M"),
                ("06", ""),
                ("long", ""),
                ("06", ""),
                ("06", "3:15"),
            ],
            2103,
        ),
        (
            "the same, and the entry ends after that",
            &[
                ("enter", ""),
                ("identify", "970:0M"),
                ("06", ""),
                ("long", ""),
                ("06", ""),
                ("06", "3:15"),
            ],
            2173,
        ),
    ];
    for (case, steps, milliseconds) in cases {
        let page: &[Step] = &[("read", "20:page"), ("06", "3:06")];
        let mut radio = identified(&[steps, page].concat()).await?;
        let started = Instant::now();
        let mut session = radio
            .enter_mcp()
            .await
            .map_err(|error| format!("{case}: {error}"))?;
        let time = Duration::from_millis(*milliseconds);
        assert_eq!(started.elapsed(), time, "{case}");
        assert!(session.is_ready(), "{case}");
        assert_eq!(session.entry_reply(), b"0M", "{case}");
        let page = session.read_page(regions::SMALLEST_PAGE).await?;
        assert_eq!(page, [7; 32], "{case}");
        assert_eq!(radio.into_transport().left(), [], "{case}");
    }
    Ok(())
}

/// A radio does so as a cross-band repeater, and under wireless remote control.
#[tokio::test(start_paused = true)]
async fn a_radio_that_only_answers_commands_has_ignored_the_entry() -> TestResult {
    let steps: &[Step] = &[("enter", ""), ("identify", "3:model")];
    let mut radio = identified(&[steps, &IDENTIFY].concat()).await?;
    let started = Instant::now();
    let result = radio.enter_mcp().await.map(drop);
    assert!(
        matches!(result, Err(Error::Mcp(McpError::EntryIgnored))),
        "{result:?}"
    );
    let answered = ENTRY_ANSWER_TIME + Duration::from_millis(3);
    assert_eq!(started.elapsed(), answered + ENTRY_ANSWER_TIME);
    let session = radio.mcp_session().map(drop);
    assert!(
        matches!(session, Err(Error::Mcp(McpError::SessionNotActive))),
        "{session:?}"
    );
    let _identity = radio.identify().await?;
    assert_eq!(radio.into_transport().left(), [], "commands go on");
    Ok(())
}

/// Nothing shows what the radio does. If only its answers do not arrive, the
/// exit ends programming mode.
#[tokio::test(start_paused = true)]
async fn an_entry_without_an_answer_is_not_repeated() -> TestResult {
    for entry in [("enter", ""), ("enter", "3:?")] {
        let steps: &[Step] = &[
            entry,
            ("identify", ""),
            ("06", ""),
            ("long", ""),
            ("06", ""),
            ("E", ""),
        ];
        let mut radio = identified(steps).await?;
        let started = Instant::now();
        let result = radio.enter_mcp().await.map(drop);
        assert!(
            matches!(
                result,
                Err(Error::Timeout {
                    operation: TimeoutOperation::ProgrammingEntry,
                    timeout,
                }) if timeout == started.elapsed()
            ),
            "{entry:?}: {result:?}"
        );
        let session: Result<McpSession<'_, _>, _> = radio.mcp_session();
        assert!(
            matches!(session, Err(Error::Mcp(McpError::RecoveryRequired))),
            "{entry:?}: {session:?}"
        );
        let command = radio.identify().await;
        assert!(
            matches!(command, Err(Error::Mcp(McpError::RecoveryRequired))),
            "{entry:?}: {command:?}"
        );
        assert_eq!(radio.into_transport().left(), [], "{entry:?}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn commands_go_on_after_a_refused_entry() -> TestResult {
    let cases: [&[Step]; 2] = [
        &[("enter", "5:?"), ("identify", "3:model")],
        // The end of the request was lost, so the next command is a part of it.
        &[("enter", ""), ("identify", "3:?"), ("identify", "3:model")],
    ];
    for steps in cases {
        let mut radio = identified(&[steps, &IDENTIFY].concat()).await?;
        let result = radio.enter_mcp().await.map(drop);
        assert!(
            matches!(
                &result,
                Err(Error::Protocol(ProtocolError::EntryReply { expected, reply }))
                    if expected == "0M" && reply == "?"
            ),
            "{steps:?}: {result:?}"
        );
        let session = radio.mcp_session().map(drop);
        assert!(
            matches!(session, Err(Error::Mcp(McpError::SessionNotActive))),
            "{steps:?}: {session:?}"
        );
        let _identity = radio.identify().await?;
        assert_eq!(radio.into_transport().left(), [], "{steps:?}");
    }
    Ok(())
}
