//! Tests of the exchanges of a session, for each request and answer that can
//! get lost, late or damaged. What the radio does in the scripts is what
//! firmware 1.02 and 1.03 do in an emulator.

use std::io;
use std::iter::once;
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

/// The first byte after it.
const BEHIND: Page = Page::const_new(768, 1);

/// The bytes that a name in a script stands for.
///
/// `R` asks for the page. `old`, `new` and `mixed` are the answers with what it
/// can hold, and `W` writes the new bytes. With a digit behind them, all of
/// these are about the first or the second half of the page.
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
        "squelch" => b"SQ 0\r".to_vec(),
        "level" => b"SQ 0,7\r".to_vec(),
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
        // Every byte of the page is an ACK.
        "acks" => [&Header::write_request(half)[..], &vec![ACK; half.len()]].concat(),
        // The first byte after the page: the request for it, what it was before, and
        // an ACK in its place.
        "behind" => Header::read_request(BEHIND).to_vec(),
        "before" => [&Header::write_request(BEHIND)[..], &[0]].concat(),
        "ack" => [&Header::write_request(BEHIND)[..], &[ACK]].concat(),
        // The answer to a request in which a byte was missing at the end.
        "other" => page_with(Page::const_new(512, 6), "old"),
        "junk" => b"?".to_vec(),
        // The connection ends.
        "end" => Vec::new(),
        _ => unreachable!("{name} has no bytes"),
    }
}

/// What the page holds: its `old` bytes, the `new` ones, or new ones of which
/// one is wrong.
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
        ("squelch", "1:level"),
        ("level", "1:level"),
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

/// Read the page once for each of `cases`: what happens, the steps, and how
/// many milliseconds it takes.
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

/// A request that brings nothing, and the lone ACK that the radio answers. This
/// takes 403 ms.
const NOTHING: [Step; 2] = [("R", ""), ("06", "3:15")];

/// A panel that is still starting gives no start-up picture, while the main
/// unit answers.
#[tokio::test(start_paused = true)]
async fn a_page_is_asked_for_as_long_as_the_radio_listens() -> TestResult {
    let page: [Step; 2] = [("R", "20:old"), ("06", "3:06")];
    let latest = [NOTHING.repeat(24), page.to_vec()].concat();
    the_page_comes(&[("the page comes at last", &latest, 24 * 403 + 23)]).await?;

    // Another answer can come meanwhile, once.
    let refusal: [Step; 2] = [("R", "2:15"), ("06", "3:15")];
    let refused = [&NOTHING[..], &refusal, &NOTHING, &page].concat();
    let (result, _, ready) = read(&refused).await?;
    assert_eq!(result?, contents("old"));
    assert!(ready);

    let (silence, time, ready) = read(&NOTHING.repeat(25)).await?;
    assert!(
        matches!(
            silence,
            Err(Error::Timeout {
                operation: TimeoutOperation::McpPage,
                timeout,
            }) if timeout == time
        ),
        "{silence:?}"
    );
    assert_eq!(time, Duration::from_millis(25 * 403));
    assert!(ready, "the radio answered the lone ACK");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_asking_for_a_page_stops_between_two_requests() -> TestResult {
    let mut radio = entered(&NOTHING.repeat(3)).await?;
    let mut session = radio.mcp_session()?;
    let started = Instant::now();
    let mut looks = 0;
    let should_stop = || {
        looks += 1;
        looks == 4
    };
    assert_eq!(session.read_page_unless(PAGE, should_stop).await?, None);
    assert_eq!(started.elapsed(), Duration::from_millis(3 * 403));
    assert!(session.is_ready(), "the session can go on");
    assert_eq!(radio.into_transport().left(), []);
    Ok(())
}

/// A connection that holds every answer back for 250 ms. This takes 700 ms, and
/// the second refusal comes when the page has been asked for again.
const SLOW: [Step; 3] = [("R", ""), ("06", "250:15"), ("long", "250:15")];

#[tokio::test(start_paused = true)]
async fn a_late_answer_to_a_lone_ack_does_not_refuse_the_page() -> TestResult {
    let page: [Step; 4] = [
        ("R", "270:old"),
        ("06", "250:06"),
        ("06", "250:15"),
        ("06", "250:15"),
    ];
    let slow = [SLOW.repeat(5), page.to_vec()].concat();
    the_page_comes(&[("the page comes at last", &slow, 5 * 700 + 720)]).await?;

    let refusal: [Step; 2] = [("R", "2:15"), ("06", "3:15")];
    // The radio takes the first lone ACK for something else. So nobody knows
    // whether the first refusal is an answer to it.
    let taken: [Step; 3] = [("R", ""), ("06", ""), ("long", "3:15")];
    for (steps, refusals) in [(&SLOW, 2), (&taken, 3)] {
        let steps = [&steps[..], &refusal.repeat(refusals)].concat();
        let (result, _, ready) = read(&steps).await?;
        assert!(
            matches!(result, Err(Error::Mcp(McpError::Refused { .. }))),
            "{refusals}: {result:?}"
        );
        assert!(ready, "{refusals}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn another_answer_than_the_page_twice_is_an_error_and_the_session_goes_on() -> TestResult {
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

/// A request, the lone ACKs after it, and the last exit, none of which the
/// radio answers.
fn unanswered(request: &'static str, lone_acks: usize) -> Vec<Step> {
    let names = ["06", "long", "06"].into_iter().cycle().take(lone_acks);
    let sent = once(request).chain(names).chain(once("E"));
    sent.map(|name| (name, "")).collect()
}

/// The last exit ends programming mode when only the answers do not arrive.
#[tokio::test(start_paused = true)]
async fn a_radio_that_answers_nothing_more_ends_the_session() -> TestResult {
    let mut radio = entered(&unanswered("R", 50)).await?;
    let mut session = radio.mcp_session()?;
    let started = Instant::now();
    let result = session.read_page(PAGE).await;
    assert!(
        matches!(
            result,
            Err(Error::Timeout {
                operation: TimeoutOperation::McpPage,
                timeout,
            }) if timeout == started.elapsed() && timeout == PAGE_ANSWER_TIME + ANSWER_LIMIT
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

/// One changed bit makes a fill of the request for a page. The radio takes the
/// lone ACK for the byte that the page is filled with.
#[tokio::test(start_paused = true)]
async fn a_page_that_was_filled_by_a_damaged_request_is_told() -> TestResult {
    let page: [Step; 2] = [("R", "20:acks"), ("06", "3:06")];
    let filled: [Step; 3] = [("R", ""), ("06", "30:06"), ("06", "3:15")];
    // Its answer was lost.
    let silent: [Step; 3] = [("R", ""), ("06", ""), ("long", "3:15")];
    for steps in [
        [&filled[..], &page].concat(),
        [&silent[..], &page].concat(),
        [&NOTHING[..], &filled, &NOTHING, &page].concat(),
    ] {
        let (result, _, ready) = read(&steps).await?;
        assert!(
            matches!(
                result,
                Err(Error::Mcp(McpError::DamagedRequest {
                    address: 512,
                    len: 256
                }))
            ),
            "{steps:?}: {result:?}"
        );
        assert!(ready, "the session can be ended");
    }
    // Nothing was damaged when such a page comes at once, or when the radio has
    // refused every lone ACK before.
    for steps in [page.to_vec(), [&NOTHING.repeat(3)[..], &page].concat()] {
        let (result, ..) = read(&steps).await?;
        assert_eq!(result?, [ACK; 256], "{steps:?}");
    }
    Ok(())
}

/// The lone ACK shows that nothing else follows.
#[tokio::test(start_paused = true)]
async fn one_byte_can_stand_for_a_whole_page() -> TestResult {
    let steps = [("R", "20:filled"), ("06", "3:06"), ("06", "3:15")];
    let (result, ..) = read(&steps).await?;
    assert_eq!(result?, [7; 256]);
    Ok(())
}

#[test]
fn an_answer_is_told_from_what_came_before_it() {
    let page = Page::const_new(512, 3);
    let answer = |bytes: &[u8]| PageAnswer::find(bytes, page, 0);
    let read = |after_ack, end| {
        PageAnswer::Page(ReadPage {
            data: vec![7, 8, 9],
            is_fill: false,
            after_ack,
            end,
        })
    };
    let fill = || {
        PageAnswer::Page(ReadPage {
            data: vec![7; 3],
            is_fill: true,
            after_ack: false,
            end: 6,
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
        let late = PageAnswer::find(refused, page, 1);
        assert_eq!(late, PageAnswer::Incomplete, "{refused:?}");
    }
    let one_more = PageAnswer::find(b"\x15\x15", page, 1);
    assert_eq!(one_more, PageAnswer::Refused);
    assert_eq!(answer(b"W\0\x02\0\x03\x07\x08\x09"), read(false, 8));
    assert_eq!(answer(b"\x15W\0\x02\0\x03\x07\x08\x09\x06"), read(false, 9));
    assert_eq!(answer(b"\x06\x15W\0\x02\0\x03\x07\x08\x09"), read(true, 10));
    assert_eq!(answer(b"Z\0\x02\0\x03\x07"), fill());
    assert_eq!(answer(b"Z\0\x02\0\x03\x07\x06"), fill());
    for (unexpected, command) in [
        (&b"R\0\x02\0\x03"[..], HeaderCommand::Read),
        (b"Z\0\x02\0\x03\x07\x08\x09", HeaderCommand::Fill),
        (b"Z\0\x02\0\x03\x07\x06\x09\x06", HeaderCommand::Fill),
    ] {
        assert_eq!(
            answer(unexpected),
            PageAnswer::Other(ProtocolError::UnexpectedPageResponse { command }),
            "{unexpected:?}"
        );
    }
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

/// What can get lost of the write of the first half: its name, the exchanges,
/// and the milliseconds that they take.
const LOSSES_OF_A_WRITE: &[(&str, &[Step], u64)] = &[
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
            ("long", "3:15"),
            ("R1", "20:new1"),
            ("06", "3:06"),
            ("06*", "3:15"),
        ],
        10_216,
    ),
    (
        "the write",
        &[
            ("W1", ""),
            ("06", "3:15"),
            ("R1", "20:old1"),
            ("06", "3:06"),
            ("W1", "9:06"),
        ],
        335,
    ),
    (
        "nothing, but the radio refused the write",
        &[
            ("W1", "2:15"),
            ("R1", "20:old1"),
            ("06", "3:06"),
            ("W1", "9:06"),
        ],
        34,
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

#[tokio::test(start_paused = true)]
async fn a_page_is_written_whatever_was_lost() -> TestResult {
    // The second half and the page that is read back.
    let rest: &[Step] = &[("W2", "9:06"), ("R", "20:new"), ("06", "3:06")];
    for (lost, steps, milliseconds) in LOSSES_OF_A_WRITE {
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
async fn a_write_that_the_radio_does_not_take_twice_is_an_error() -> TestResult {
    let first: &[Step] = &[
        ("W1", ""),
        ("06", "3:15"),
        ("R1", "20:old1"),
        ("06", "3:06"),
    ];
    let changed = change(&[first, first].concat()).await?;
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
    assert_eq!(changed.time, Duration::from_millis(2 * 326));
    assert!(changed.ready, "the session can be ended");
    assert_eq!(changed.journal, McpJournal::default(), "nothing changed");

    let second: &[Step] = &[
        ("W2", ""),
        ("06", "3:15"),
        ("R2", "20:old2"),
        ("06", "3:06"),
    ];
    let changed = change(&[&[("W1", "9:06")], second, second].concat()).await?;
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
    let changed = change(&[refusal, refusal].concat()).await?;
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
    assert_eq!(changed.time, Duration::from_millis(2 * 25));
    assert!(changed.ready);
    assert_eq!(changed.journal, McpJournal::default());
    Ok(())
}

/// A lone ACK every 300 ms keeps the radio in programming mode for ten seconds.
/// The last exit ends that when only the answers do not arrive.
#[tokio::test(start_paused = true)]
async fn a_radio_that_is_silent_after_a_write_ends_the_session() -> TestResult {
    let changed = change(&unanswered("W1", 33)).await?;
    let error = cause(changed.result)?;
    assert!(
        matches!(
            error,
            Error::Timeout {
                operation: TimeoutOperation::Acknowledgement(AckStage::PageWrite),
                timeout,
            } if timeout == changed.time
        ),
        "{error:?}"
    );
    assert_eq!(changed.time, Duration::from_millis(10_200));
    assert!(!changed.ready);
    assert_eq!(changed.journal.possibly_written, [PAGE]);
    Ok(())
}

/// When the length of a write arrives too long, the radio takes the lone ACK
/// for a byte that is still missing, and puts it behind the page.
#[tokio::test(start_paused = true)]
async fn a_write_that_goes_on_behind_the_page_is_told() -> TestResult {
    for (behind, is_damaged) in [("20:before", false), ("20:ack", true)] {
        let changed = change(&[
            ("W1", "9:06"),
            ("W2", ""),
            ("06", "12:06"),
            ("R", "20:new"),
            ("06", "3:06"),
            ("behind", behind),
            ("06", "3:06"),
        ])
        .await?;
        assert!(changed.ready, "{behind}");
        assert_eq!(changed.journal.verified, [PAGE], "{behind}");
        if is_damaged {
            let error = cause(changed.result)?;
            assert!(
                matches!(
                    error,
                    Error::Mcp(McpError::DamagedRequest {
                        address: 640,
                        len: 128
                    })
                ),
                "{error:?}"
            );
        } else {
            assert_eq!(changed.result?.verified_pages, [PAGE]);
        }
    }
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

/// The radio would carry out a fill whose length arrives too long.
#[test]
fn equal_bytes_are_not_sent_as_a_fill() {
    let request = write_request(Page::const_new(512, 128), &[7; 128]);
    assert_eq!(request.first_chunk(), Some(b"W\0\x02\0\x80"));
    assert_eq!(request.get(HEADER_LEN..), Some(&[7; 128][..]));
}
