//! Tests of the exchanges of a session, for each request and answer that can get
//! lost, late or damaged. What the radio does in the scripts is what firmware 1.02
//! and 1.03 do in an emulator.

use std::io;
use std::time::Duration;

use tokio::time::Instant;

use super::super::script::{Script, Step};
use super::*;
use crate::protocol::mcp::ENTER;
use crate::radio::Radio;
use crate::radio::programming::{McpCompareExchangeReport, McpJournal, PageReplacement};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The page that the tests read and write.
const PAGE: Page = Page::const_new(512, 256);

/// The bytes that a name in a script stands for.
///
/// `R` asks for the page. `old`, `new` and `mixed` are the answers with what it
/// can hold, and `W` writes the new bytes. With a digit behind them, all of these
/// are about the first or the second half of the page.
fn bytes(name: &str) -> Vec<u8> {
    let (kind, half) = match name.strip_suffix(['1', '2']) {
        Some(kind) if name.ends_with('1') => (kind, Page::const_new(512, 128)),
        Some(kind) => (kind, Page::const_new(640, 128)),
        None => (name, PAGE),
    };
    match kind {
        "identify" => b"ID\r".to_vec(),
        "firmware" => b"FV\r".to_vec(),
        "type" => b"TY\r".to_vec(),
        "enter" => ENTER.to_vec(),
        "model" => b"ID TM-D750\r".to_vec(),
        "version" => b"FV 1.03\r".to_vec(),
        "variant" => b"TY K,2,1\r".to_vec(),
        "0M" => b"0M\r".to_vec(),
        "06" => vec![ACK],
        "long" => LONG_ACK.to_vec(),
        "15" => vec![NAK],
        "E" => vec![EXIT],
        "R" => Header::read_request(half).to_vec(),
        "W" => page_with(half, "new"),
        "old" | "new" | "mixed" => page_with(half, kind),
        // The page without its last byte.
        "cut" => page_with(half, "old")
            .split_last()
            .map_or_else(Vec::new, |(_, rest)| rest.to_vec()),
        // The first bytes of the page.
        "begun" => page_with(half, "old").into_iter().take(100).collect(),
        // Every byte of the page is 7.
        "filled" => [&Header::fill_request(half)[..], &[7]].concat(),
        // The answer to a request in which a byte was missing at the end.
        "other" => page_with(Page::const_new(512, 6), "old"),
        "junk" => b"?".to_vec(),
        // The connection ends.
        "end" => Vec::new(),
        _ => unreachable!("{name} has no bytes"),
    }
}

/// What the page holds: its `old` bytes, the `new` ones, or new ones of which one is
/// wrong.
fn contents(kind: &str) -> Vec<u8> {
    let bytes = 0..=u8::MAX;
    match kind {
        "old" => bytes.collect(),
        "new" => bytes.map(|byte| !byte).collect(),
        _ => bytes
            .map(|byte| if byte == 100 { 0 } else { !byte })
            .collect(),
    }
}

/// A part of the page in a request or an answer.
fn page_with(part: Page, kind: &str) -> Vec<u8> {
    let start = part.address().as_u32() - PAGE.address().as_u32();
    let start = usize::try_from(start).unwrap_or(usize::MAX);
    let data = contents(kind).into_iter().skip(start).take(part.len());
    Header::write_request(part)
        .into_iter()
        .chain(data)
        .collect()
}

/// A radio in programming mode that goes on with `steps`.
async fn entered(steps: &[Step]) -> Result<Radio<Script>, Error> {
    let entry: &[Step] = &[
        ("identify", "1:model"),
        ("firmware", "1:version"),
        ("type", "1:variant"),
        ("enter", "900:0M"),
    ];
    let mut radio = Radio::new(Script::new(bytes, &[entry, steps].concat()));
    let _session = radio.enter_mcp().await?;
    Ok(radio)
}

/// Read the page with `steps`. Return what came of it, how long it took, and
/// whether the session can go on.
async fn read(steps: &[Step]) -> Result<(Result<Vec<u8>, Error>, Duration, bool), Error> {
    let mut radio = entered(steps).await?;
    let mut session = radio.mcp_session()?;
    let started = Instant::now();
    let result = session.read_page(PAGE).await;
    let time = started.elapsed();
    let ready = session.is_ready();
    assert_eq!(radio.into_transport().left(), [], "{result:?}");
    Ok((result, time, ready))
}

/// Read the page once for each of `cases`: what happens, the steps, and how many
/// milliseconds it takes.
async fn the_page_comes(cases: &[(&str, &[Step], u64)]) -> TestResult {
    for (what, steps, milliseconds) in cases {
        let (result, time, ready) = read(steps).await?;
        assert_eq!(result?, contents("old"), "{what}");
        assert_eq!(time, Duration::from_millis(*milliseconds), "{what}");
        assert!(ready, "{what}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_page_comes_whatever_was_lost() -> TestResult {
    the_page_comes(&[
        ("nothing", &[("R", "20:old"), ("06", "3:06")], 23),
        (
            "the request",
            &[("R", ""), ("06", "3:15"), ("R", "20:old"), ("06", "3:06")],
            426,
        ),
        (
            "the page",
            &[
                ("R", ""),
                ("06", "3:06"),
                ("06", "3:15"),
                ("R", "20:old"),
                ("06", "3:06"),
            ],
            479,
        ),
        (
            "all but the first bytes of the page",
            &[
                ("R", "20:begun"),
                ("06", "3:06"),
                ("06", "3:15"),
                ("R", "20:old"),
                ("06", "3:06"),
            ],
            479,
        ),
        (
            "the last byte of the page",
            &[
                ("R", "20:cut"),
                ("06", "3:06"),
                ("06", "3:15"),
                ("R", "20:old"),
                ("06", "3:06"),
            ],
            479,
        ),
        (
            "the answer to the confirmation",
            &[("R", "20:old"), ("06", ""), ("06", "3:15")],
            223,
        ),
        // The radio takes the first two lone ACKs for the rest of a message.
        (
            "a byte of the confirmation",
            &[
                ("R", "20:old"),
                ("06", ""),
                ("06", ""),
                ("long", ""),
                ("06", "3:06"),
                ("06", "3:15"),
            ],
            676,
        ),
        (
            "the request, and a byte of the question",
            &[
                ("R", ""),
                ("06", ""),
                ("long", ""),
                ("06", "3:15"),
                ("R", "20:old"),
                ("06", "3:06"),
            ],
            876,
        ),
        (
            "the last byte of the request",
            &[
                ("R", ""),
                ("06", "3:other"),
                ("06", "3:06"),
                ("06", "3:15"),
                ("R", "20:old"),
                ("06", "3:06"),
            ],
            532,
        ),
    ])
    .await
}

#[tokio::test(start_paused = true)]
async fn a_page_comes_when_an_answer_is_late() -> TestResult {
    the_page_comes(&[
        (
            "the page comes just after the question",
            &[("R", "402:old"), ("06", "5:06"), ("06", "3:15")],
            458,
        ),
        (
            "a refusal from before comes first",
            &[("R", "2:15 20:old"), ("06", "23:06"), ("06", "3:15")],
            78,
        ),
        (
            "an acknowledgement from before comes first",
            &[("R", "2:06 20:old"), ("06", "3:06")],
            23,
        ),
    ])
    .await
}

#[tokio::test(start_paused = true)]
async fn a_page_that_does_not_come_twice_is_an_error_and_the_session_goes_on() -> TestResult {
    let twice = |steps: &[Step]| [steps, steps].concat();
    let (refusal, _, ready) = read(&twice(&[("R", "2:15"), ("06", "3:15")])).await?;
    assert!(
        matches!(
            refusal,
            Err(Error::Mcp(McpError::Refused {
                address: 512,
                len: 256
            }))
        ),
        "{refusal:?}"
    );
    assert!(ready, "a refusal is an answer");

    let (silence, time, ready) = read(&twice(&[("R", ""), ("06", "3:15")])).await?;
    assert!(
        matches!(
            silence,
            Err(Error::Timeout {
                operation: TimeoutOperation::McpPage,
                timeout: PAGE_ANSWER_TIME,
            })
        ),
        "{silence:?}"
    );
    assert_eq!(time, Duration::from_millis(806));
    assert!(ready, "the radio answered the lone ACK");

    let lost: &[Step] = &[("R", ""), ("06", "3:other"), ("06", "3:06"), ("06", "3:15")];
    let (other, _, ready) = read(&twice(lost)).await?;
    assert!(
        matches!(
            &other,
            Err(Error::Protocol(ProtocolError::HeaderEcho { expected, actual }))
                if *expected == Header::read_request(PAGE)
                    && *actual == Header::write_request(Page::const_new(512, 6))
        ),
        "{other:?}"
    );
    assert!(ready);

    let (junk, _, ready) = read(&twice(&[("R", "2:junk"), ("06", "3:15")])).await?;
    assert!(
        matches!(
            junk,
            Err(Error::Protocol(ProtocolError::UnknownHeaderCommand {
                command: b'?'
            }))
        ),
        "{junk:?}"
    );
    assert!(ready);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_answers_nothing_more_ends_the_session() -> TestResult {
    let steps = &[("R", ""), ("06", ""), ("long", ""), ("06", "")];
    let mut radio = entered(steps).await?;
    let mut session = radio.mcp_session()?;
    let started = Instant::now();
    let result = session.read_page(PAGE).await;
    assert!(
        matches!(
            result,
            Err(Error::Timeout {
                operation: TimeoutOperation::McpPage,
                timeout,
            }) if timeout == started.elapsed() && timeout == Duration::from_secs(1)
        ),
        "{result:?}"
    );
    assert!(!session.is_ready());
    let next = session.exit().await;
    assert!(
        matches!(next, Err(Error::Mcp(McpError::RecoveryRequired))),
        "nothing more is sent: {next:?}"
    );
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn one_byte_can_stand_for_a_whole_page() -> TestResult {
    let (result, ..) = read(&[("R", "20:filled"), ("06", "3:06")]).await?;
    assert_eq!(result?, [7; 256]);
    Ok(())
}

#[test]
fn an_answer_is_told_from_what_came_before_it() {
    let page = Page::const_new(512, 3);
    let answer = |bytes: &[u8]| PageAnswer::find(bytes, page);
    let read = |after_ack, end| {
        PageAnswer::Page(ReadPage {
            data: vec![7, 8, 9],
            after_ack,
            end,
        })
    };
    for incomplete in [
        &b""[..],
        b"\x06",
        b"\x06\x06",
        b"W",
        b"W\0\x02",
        b"\x15W\0\x02\0\x03",
        b"W\0\x02\0\x03\x07\x08",
        b"Z\0\x02\0\x03",
    ] {
        assert_eq!(answer(incomplete), PageAnswer::Incomplete, "{incomplete:?}");
    }
    for refused in [&b"\x15"[..], b"\x06\x15", b"\x15\x06"] {
        assert_eq!(answer(refused), PageAnswer::Refused, "{refused:?}");
    }
    assert_eq!(answer(b"W\0\x02\0\x03\x07\x08\x09"), read(false, 8));
    assert_eq!(answer(b"\x15W\0\x02\0\x03\x07\x08\x09\x06"), read(false, 9));
    assert_eq!(answer(b"\x06\x15W\0\x02\0\x03\x07\x08\x09"), read(true, 10));
    assert_eq!(
        answer(b"R\0\x02\0\x03"),
        PageAnswer::Other(ProtocolError::UnexpectedPageResponse {
            command: HeaderCommand::Read
        })
    );
    assert_eq!(
        answer(b"W\0\x02\0\x04\x07\x08\x09\x0A"),
        PageAnswer::Other(ProtocolError::HeaderEcho {
            expected: *b"R\0\x02\0\x03",
            actual: *b"W\0\x02\0\x04",
        }),
        "another length"
    );
}

/// What came of a change.
struct Changed {
    result: Result<McpCompareExchangeReport, Error>,
    time: Duration,
    journal: McpJournal,
    ready: bool,
}

/// Change the page with `steps`, after it was compared.
async fn change(steps: &[Step]) -> Result<Changed, Box<dyn std::error::Error>> {
    let compare: &[Step] = &[("R", "20:old"), ("06", "3:06")];
    let mut radio = entered(&[compare, steps].concat()).await?;
    let mut session = radio.mcp_session()?;
    let replacement = PageReplacement::new(PAGE, &contents("old"), &contents("new"))?;
    let mut started = Instant::now();
    let result = session
        .compare_exchange_pages(
            &[replacement],
            |_page| {
                started = Instant::now();
                async { io::Result::Ok(()) }
            },
            |_progress| async {},
        )
        .await;
    let changed = Changed {
        time: started.elapsed(),
        journal: session.journal().clone(),
        ready: session.is_ready(),
        result,
    };
    assert_eq!(radio.into_transport().left(), [], "{:?}", changed.result);
    Ok(changed)
}

#[tokio::test(start_paused = true)]
async fn a_page_is_written_whatever_was_lost() -> TestResult {
    // The second half and the page that is read back.
    let rest: &[Step] = &[("W2", "9:06"), ("R", "20:new"), ("06", "3:06")];
    let cases: &[(&str, &[Step], u64)] = &[
        ("nothing", &[("W1", "9:06")], 9),
        (
            "nothing, but the confirmation comes just after the question",
            &[("W1", "302:06"), ("06", "5:15")],
            305,
        ),
        (
            "nothing, but the confirmation comes while the half is read back",
            &[
                ("W1", "310:06"),
                ("06", "3:15"),
                ("R1", "20:new1"),
                ("06", "3:06"),
            ],
            326,
        ),
        (
            "nothing, but the radio takes five seconds",
            &[
                ("W1", "5000:06"),
                ("06", "3:15"),
                ("R1", "20:new1"),
                ("06", "3:06"),
                ("06*", "3:15"),
            ],
            5000,
        ),
        (
            "the confirmation",
            &[
                ("W1", ""),
                ("06", "3:15"),
                ("R1", "20:new1"),
                ("06", "3:06"),
                ("06*", "3:15"),
            ],
            10_019,
        ),
        (
            "the confirmation, and the first answer after it",
            &[
                ("W1", ""),
                ("06", ""),
                ("06", "3:15"),
                ("R1", "20:new1"),
                ("06", "3:06"),
                ("06*", "3:15"),
            ],
            10_216,
        ),
        (
            "the half that was read back",
            &[
                ("W1", "1000:06"),
                ("06", "3:15"),
                ("R1", ""),
                ("06", "3:06"),
                ("06", "3:15"),
            ],
            1000,
        ),
        (
            "an unknown byte came instead of the confirmation",
            &[
                ("W1", "9:junk"),
                ("06", "3:15"),
                ("R1", "20:new1"),
                ("06", "3:06"),
            ],
            35,
        ),
    ];
    for (lost, steps, milliseconds) in cases {
        let changed = change(&[steps, rest].concat()).await?;
        let report = changed.result.map_err(|error| format!("{lost}: {error}"))?;
        assert_eq!(report.verified_pages, [PAGE], "{lost}");
        assert_eq!(changed.journal.verified, [PAGE], "{lost}");
        let time = Duration::from_millis(milliseconds + 9 + 23);
        assert_eq!(changed.time, time, "{lost}");
        assert!(changed.ready, "{lost}");
    }
    Ok(())
}

/// The radio takes the lone ACK for a byte of the page that is missing.
#[tokio::test(start_paused = true)]
async fn a_half_with_a_wrong_byte_is_written_once_more() -> TestResult {
    let first: &[Step] = &[
        ("W1", ""),
        ("06", "12:06"),
        ("W2", "9:06"),
        ("R", "20:mixed"),
        ("06", "3:06"),
        ("W1", "9:06"),
    ];
    let changed = change(&[first, &[("R", "20:new"), ("06", "3:06")]].concat()).await?;
    assert_eq!(changed.result?.verified_pages, [PAGE]);

    let changed = change(&[first, &[("R", "20:mixed"), ("06", "3:06")]].concat()).await?;
    let error = cause(changed.result)?;
    assert!(
        matches!(
            error,
            Error::Mcp(McpError::VerifyMismatch {
                address: 512,
                offset: 100
            })
        ),
        "{error:?}"
    );
    assert!(changed.ready, "the session can be ended");
    assert_eq!(changed.journal.possibly_written, [PAGE]);
    assert_eq!(changed.journal.verified, []);
    Ok(())
}

/// The error that interrupted a change.
fn cause(
    result: Result<McpCompareExchangeReport, Error>,
) -> Result<Error, Box<dyn std::error::Error>> {
    match result {
        Err(Error::Mcp(McpError::Interrupted { source, .. })) => Ok(*source),
        other => Err(format!("not interrupted: {other:?}").into()),
    }
}

#[tokio::test(start_paused = true)]
async fn a_write_that_the_radio_did_not_take_is_not_sent_again() -> TestResult {
    let first: &[Step] = &[
        ("W1", ""),
        ("06", "3:15"),
        ("R1", "20:old1"),
        ("06", "3:06"),
    ];
    let changed = change(first).await?;
    let error = cause(changed.result)?;
    assert!(
        matches!(
            error,
            Error::Mcp(McpError::WriteNotTaken {
                address: 512,
                len: 128
            })
        ),
        "{error:?}"
    );
    assert_eq!(changed.time, Duration::from_millis(326));
    assert!(changed.ready, "the session can be ended");
    assert_eq!(changed.journal, McpJournal::default(), "nothing changed");

    let second: &[Step] = &[
        ("W1", "9:06"),
        ("W2", ""),
        ("06", "3:15"),
        ("R2", "20:old2"),
        ("06", "3:06"),
    ];
    let changed = change(second).await?;
    let error = cause(changed.result)?;
    assert!(
        matches!(
            error,
            Error::Mcp(McpError::WriteNotTaken {
                address: 640,
                len: 128
            })
        ),
        "{error:?}"
    );
    assert!(changed.ready);
    assert_eq!(
        changed.journal.possibly_written,
        [PAGE],
        "the first half is written"
    );

    let refusal: &[Step] = &[("W1", "2:15"), ("R1", "20:old1"), ("06", "3:06")];
    let changed = change(refusal).await?;
    let error = cause(changed.result)?;
    assert!(
        matches!(
            error,
            Error::Mcp(McpError::Refused {
                address: 512,
                len: 128
            })
        ),
        "{error:?}"
    );
    assert_eq!(changed.time, Duration::from_millis(25));
    assert!(changed.ready);
    assert_eq!(changed.journal, McpJournal::default());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_is_silent_after_a_write_ends_the_session() -> TestResult {
    let changed = change(&[("W1", ""), ("06*", "")]).await?;
    let error = cause(changed.result)?;
    assert!(
        matches!(
            error,
            Error::Timeout {
                operation: TimeoutOperation::Acknowledgement(AckStage::PageWrite),
                timeout: WRITE_ANSWER_TIME,
            }
        ),
        "{error:?}"
    );
    assert_eq!(changed.time, Duration::from_millis(10_200));
    assert!(!changed.ready);
    assert_eq!(changed.journal.possibly_written, [PAGE]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_session_ends_whatever_was_lost() -> TestResult {
    let cases: &[(&str, &[Step], u64)] = &[
        ("nothing", &[("E", "2:06")], 2),
        ("the exit", &[("E", ""), ("06", "3:15"), ("E", "2:06")], 205),
        (
            "the exit, twice",
            &[
                ("E", ""),
                ("06", "3:15"),
                ("E", ""),
                ("06", ""),
                ("long", "3:15"),
                ("E", "2:06"),
            ],
            608,
        ),
        // The radio takes the first two lone ACKs for the rest of a message.
        (
            "a byte of the exit",
            &[
                ("E", ""),
                ("06", ""),
                ("long", ""),
                ("06", "3:15"),
                ("E", "2:06"),
            ],
            605,
        ),
        (
            "the confirmation",
            &[("E", ""), ("06", ""), ("long", ""), ("06", "")],
            1000,
        ),
        (
            "the exit, and the answer to the question is late",
            &[
                ("E", ""),
                ("06", "603:15"),
                ("long", "403:15"),
                ("06", "203:15"),
                ("E", "2:06"),
            ],
            805,
        ),
        (
            "nothing, but the confirmation is late",
            &[("E", "210:06"), ("06", "")],
            210,
        ),
        ("nothing, but the port is gone", &[("E", "30:end")], 30),
        (
            "nothing, but an answer from before comes first",
            &[("E", "1:15 2:06")],
            2,
        ),
    ];
    for (lost, steps, milliseconds) in cases {
        let mut radio = entered(steps).await?;
        let started = Instant::now();
        let result = radio.mcp_session()?.exit().await;
        assert!(result.is_ok(), "{lost}: {result:?}");
        assert_eq!(
            started.elapsed(),
            Duration::from_millis(*milliseconds),
            "{lost}"
        );
        let next = radio.mcp_session();
        assert!(
            matches!(next, Err(Error::Mcp(McpError::ConnectionRetired))),
            "{lost}: {next:?}"
        );
        assert_eq!(radio.into_transport().left(), [], "{lost}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_exit_that_the_radio_never_takes_is_an_error() -> TestResult {
    let steps: &[Step] = &[("E", ""), ("06", "3:15")];
    let mut radio = entered(&[steps, steps, steps].concat()).await?;
    let result = radio.mcp_session()?.exit().await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::MissingAck {
                stage: AckStage::Exit,
                byte: NAK
            }))
        ),
        "{result:?}"
    );
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}

#[test]
fn a_page_goes_out_in_parts_of_at_most_128_bytes() -> TestResult {
    let parts = |start, len| -> Result<Vec<_>, Box<dyn std::error::Error>> {
        Ok(halves(Page::new(Address::new(start)?, len)?)
            .map(|(half, range)| (half.address().as_u32(), half.len(), range.start, range.end))
            .collect())
    };
    assert_eq!(parts(480, 32)?, [(480, 32, 0, 32)]);
    assert_eq!(parts(332_800, 128)?, [(332_800, 128, 0, 128)]);
    assert_eq!(parts(56, 200)?, [(56, 128, 0, 128), (184, 72, 128, 200)]);
    assert_eq!(
        parts(327_681, 255)?,
        [(327_681, 128, 0, 128), (327_809, 127, 128, 255)]
    );
    assert_eq!(parts(512, 256)?, [(512, 128, 0, 128), (640, 128, 128, 256)]);
    Ok(())
}

#[test]
fn equal_bytes_go_out_as_one_except_in_the_pictures() -> TestResult {
    let half = Page::const_new(512, 128);
    assert_eq!(write_request(half, &[7; 128]), b"Z\0\x02\0\x80\x07");
    let mut data = [7; 128];
    data[127] = 8;
    let request = write_request(half, &data);
    assert_eq!(request.first_chunk(), Some(b"W\0\x02\0\x80"));
    assert_eq!(request.get(5..), Some(&data[..]));
    let single = Page::const_new(512, 1);
    assert_eq!(write_request(single, &[7]), b"Z\0\x02\0\x01\x07");
    for (address, fills) in [
        (393_215, true),
        (393_216, false),
        (1_929_215, false),
        (1_929_216, true),
    ] {
        let page = Page::new(Address::new(address)?, 1)?;
        let command = write_request(page, &[7]).first().copied();
        assert_eq!(command == Some(b'Z'), fills, "{address}");
    }
    Ok(())
}
