//! Tests of the entry into programming mode, when the radio transmits and when
//! its reply is late or missing.

use std::ops::Range;
use std::time::Duration;

use tokio::time::Instant;

use super::exchange::LONG_ACK;
use super::script::{Script, Step};
use super::{ENTRY_ANSWER_TIME, McpSession, TRANSMISSION_LIMIT, TRANSMISSION_POLL_INTERVAL};
use crate::error::{Error, McpError, ProtocolError, TimeoutOperation};
use crate::protocol::mcp::{ACK, ENTER, EXIT, Header, NAK, regions};
use crate::radio::Radio;
use crate::radio::exchange::SCAN_END;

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
        "squelch" => b"SQ 0\r".to_vec(),
        "level" => b"SQ 0,7\r".to_vec(),
        "vox" => b"VD\r".to_vec(),
        "delay" => b"VD 3\r".to_vec(),
        "unknown-delay" => b"VD 9\r".to_vec(),
        "gps" => b"GP\r".to_vec(),
        "receiver" => b"GP 1,0\r".to_vec(),
        "gateway" => b"GW\r".to_vec(),
        "off" => b"GW 0\r".to_vec(),
        "direct" => b"GW 1\r".to_vec(),
        "terminal" => b"GW 2\r".to_vec(),
        "bands" => b"BC\r".to_vec(),
        "ptt-a" => b"BC 1,0\r".to_vec(),
        "ptt-b" => b"BC 0,1\r".to_vec(),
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
        "end-of-the-connection" => Vec::new(),
        _ => unreachable!("{name} has no bytes"),
    }
}

const IDENTIFY: [Step; 3] = [
    ("identify", "1:model"),
    ("firmware", "1:version"),
    ("type", "1:variant"),
];

/// The radio takes the squelch level that it has.
const TAKES_THE_LEVEL: [Step; 2] = [("squelch", "0:level"), ("level", "0:level")];

/// The radio refuses that level, the delay of VOX that it has, and the settings
/// of its GPS receiver.
const REFUSES_THE_LEVEL: [Step; 5] = refuses("squelch", "0:level", "level");
const REFUSES_THE_DELAY: [Step; 5] = refuses("vox", "0:delay", "delay");
const REFUSES_THE_RECEIVER: [Step; 5] = refuses("gps", "0:receiver", "receiver");

/// The radio refuses `change` after `answer` to `reading`. It is asked after
/// each `N` whether that was its answer, and gets the change once more after
/// [`SCAN_END`].
const fn refuses(reading: &'static str, answer: &'static str, change: &'static str) -> [Step; 5] {
    [
        (reading, answer),
        (change, "0:N"),
        ("identify", "0:model"),
        (change, "0:N"),
        ("identify", "0:model"),
    ]
}

/// The radio refuses every change.
fn transmits() -> Vec<Step> {
    [REFUSES_THE_LEVEL, REFUSES_THE_DELAY, REFUSES_THE_RECEIVER].concat()
}

/// How long it takes until each change was refused twice.
const LOOK: Duration = SCAN_END.saturating_mul(3);
/// From one look to the next.
const BETWEEN_LOOKS: Duration = LOOK.saturating_add(TRANSMISSION_POLL_INTERVAL);

/// The radio goes on refusing every change until the limit.
fn transmits_to_the_limit() -> Result<Vec<Step>, std::num::TryFromIntError> {
    let after_the_first = TRANSMISSION_LIMIT.saturating_sub(LOOK).as_millis();
    let looks = 1 + usize::try_from(after_the_first.div_ceil(BETWEEN_LOOKS.as_millis()))?;
    Ok(transmits().repeat(looks))
}

/// The times that can pass until the limit is noticed.
const TO_THE_LIMIT: Range<Duration> =
    TRANSMISSION_LIMIT..TRANSMISSION_LIMIT.saturating_add(BETWEEN_LOOKS);

/// A radio that has said which one it is.
async fn identified(steps: &[Step]) -> Result<Radio<Script>, Error> {
    let mut radio = Radio::new(Script::new(bytes, &[&IDENTIFY, steps].concat()));
    let _identity = radio.identify().await?;
    Ok(radio)
}

/// The same for one that receives.
async fn receiving(steps: &[Step]) -> Result<Radio<Script>, Error> {
    identified(&[&TAKES_THE_LEVEL, steps].concat()).await
}

/// In programming mode its transmitter would stay on.
#[tokio::test(start_paused = true)]
async fn the_entry_waits_for_the_end_of_a_transmission() -> TestResult {
    let entry: &[Step] = &[("enter", "970:0M")];
    let steps = [&transmits().repeat(2), &TAKES_THE_LEVEL[..], entry].concat();
    let mut radio = identified(&steps).await?;
    let started = Instant::now();
    let session = radio.enter_mcp().await?;
    assert!(session.is_ready());
    let waited = 2 * BETWEEN_LOOKS;
    assert_eq!(started.elapsed(), waited + Duration::from_millis(970));
    assert!(radio.may_be_in_programming_mode());
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}

/// PTT calls over the air when DV Gateway Mode is off, and always on band B.
#[tokio::test(start_paused = true)]
async fn a_radio_that_goes_on_transmitting_is_not_asked_to_enter() -> TestResult {
    let is_off: &[Step] = &[("gateway", "0:off")];
    let is_on_band_b: &[Step] = &[("gateway", "0:terminal"), ("bands", "0:ptt-b")];
    for state in [is_off, is_on_band_b] {
        let steps = [&transmits_to_the_limit()?[..], state, &IDENTIFY].concat();
        let mut radio = identified(&steps).await?;
        let started = Instant::now();
        let result = radio.enter_mcp().await.map(drop);
        assert!(
            matches!(result, Err(Error::Mcp(McpError::Transmitting))),
            "{state:?}: {result:?}"
        );
        let waited = started.elapsed();
        assert!(TO_THE_LIMIT.contains(&waited), "{state:?}: {waited:?}");
        assert!(!radio.may_be_in_programming_mode(), "{state:?}");
        let _identity = radio.identify().await?;
        assert_eq!(radio.into_transport().left(), [], "{state:?}");
    }
    Ok(())
}

/// Such a call turns no transmitter on, and can last until the program with the
/// modem ends it.
#[tokio::test(start_paused = true)]
async fn a_call_over_the_gateway_delays_the_entry_only() -> TestResult {
    for mode in ["0:direct", "0:terminal"] {
        let entry: &[Step] = &[("gateway", mode), ("bands", "0:ptt-a"), ("enter", "970:0M")];
        let steps = [&transmits_to_the_limit()?[..], entry].concat();
        let mut radio = identified(&steps).await?;
        let started = Instant::now();
        let session = radio.enter_mcp().await?;
        assert!(session.is_ready(), "{mode}");
        let waited = started.elapsed().saturating_sub(Duration::from_millis(970));
        assert!(TO_THE_LIMIT.contains(&waited), "{mode}: {waited:?}");
        assert_eq!(radio.into_transport().left(), [], "{mode}");
    }
    Ok(())
}

/// It can refuse some changes for other reasons, hold a value that this crate
/// does not know, or not know a command.
#[tokio::test(start_paused = true)]
async fn a_radio_that_does_not_refuse_every_change_enters_at_once() -> TestResult {
    let takes_the_delay: &[Step] = &[("vox", "0:delay"), ("delay", "0:delay")];
    let takes_the_receiver: &[Step] = &[("gps", "0:receiver"), ("receiver", "0:receiver")];
    let unknown_delay: &[Step] = &[("vox", "0:unknown-delay")];
    let does_not_know = |reading| [(reading, "0:?"), ("identify", "0:model")].repeat(2);
    for (steps, waited) in [
        ([&REFUSES_THE_LEVEL, takes_the_delay].concat(), SCAN_END),
        (
            [
                &REFUSES_THE_LEVEL[..],
                &REFUSES_THE_DELAY,
                takes_the_receiver,
            ]
            .concat(),
            2 * SCAN_END,
        ),
        (
            [&REFUSES_THE_LEVEL, unknown_delay, takes_the_receiver].concat(),
            SCAN_END,
        ),
        (
            ["squelch", "vox", "gps"].map(does_not_know).concat(),
            Duration::ZERO,
        ),
    ] {
        let entry: &[Step] = &[("enter", "970:0M")];
        let mut radio = identified(&[&steps, entry].concat()).await?;
        let started = Instant::now();
        let session = radio.enter_mcp().await?;
        assert!(session.is_ready(), "{steps:?}");
        let time = waited + Duration::from_millis(970);
        assert_eq!(started.elapsed(), time, "{steps:?}");
        assert_eq!(radio.into_transport().left(), [], "{steps:?}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_stop_before_the_entry_leaves_the_radio_as_it_is() -> TestResult {
    let ends = [&transmits()[..], &TAKES_THE_LEVEL].concat();
    for (steps, stop, waited) in [
        (TAKES_THE_LEVEL.to_vec(), 1, Duration::ZERO),
        (transmits().repeat(2), 2, BETWEEN_LOOKS + LOOK),
        (ends, 2, BETWEEN_LOOKS),
    ] {
        let mut radio = identified(&[&steps[..], &IDENTIFY].concat()).await?;
        let started = Instant::now();
        let mut asked = 0;
        let should_stop = || {
            asked += 1;
            asked == stop
        };
        let session = radio.enter_mcp_unless(should_stop).await?;
        assert!(session.is_none(), "{steps:?}");
        assert_eq!(started.elapsed(), waited, "{steps:?}");
        assert!(!radio.may_be_in_programming_mode(), "{steps:?}");
        let _identity = radio.identify().await?;
        assert_eq!(radio.into_transport().left(), [], "{steps:?}");
    }
    Ok(())
}

/// Before the request for programming mode the radio cannot be there.
#[tokio::test(start_paused = true)]
async fn a_connection_that_ends_before_the_request_is_no_entry() -> TestResult {
    let before: &[Step] = &[("squelch", "0:end-of-the-connection")];
    let after = [
        &TAKES_THE_LEVEL[..],
        &[("enter", "0:end-of-the-connection")],
    ]
    .concat();
    for (steps, may_be_there) in [(before, false), (&after, true)] {
        let mut radio = identified(steps).await?;
        let result = radio.enter_mcp().await.map(drop);
        assert!(
            matches!(result, Err(Error::Transport(_))),
            "{steps:?}: {result:?}"
        );
        assert_eq!(
            radio.may_be_in_programming_mode(),
            may_be_there,
            "{steps:?}"
        );
    }
    Ok(())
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
        let mut radio = receiving(&[steps, page].concat()).await?;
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
    let mut radio = receiving(&[steps, &IDENTIFY].concat()).await?;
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
    assert!(!radio.may_be_in_programming_mode());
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
        let mut radio = receiving(steps).await?;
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
        assert!(radio.may_be_in_programming_mode(), "{entry:?}");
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
        let mut radio = receiving(&[steps, &IDENTIFY].concat()).await?;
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
        assert!(!radio.may_be_in_programming_mode(), "{steps:?}");
        let _identity = radio.identify().await?;
        assert_eq!(radio.into_transport().left(), [], "{steps:?}");
    }
    Ok(())
}
