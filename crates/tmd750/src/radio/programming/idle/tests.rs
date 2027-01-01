//! Tests of the time limit in programming mode, on the paused clock.

use std::pin::pin;
use std::time::Duration;

use kenwood_transport::MockTransport;
use tokio::time::{Instant, advance, sleep};

use super::super::exchange::lone_ack;
use super::{KEEP_ALIVE_INTERVAL, SESSION_IDLE_LIMIT};
use crate::error::{Error, McpError, TimeoutOperation};
use crate::protocol::mcp::{ACK, EXIT, Header, regions};
use crate::radio::Radio;
use crate::radio::programming::PageReplacement;
use crate::types::{Address, Page};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A radio that identifies itself and enters programming mode.
fn entering() -> MockTransport {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.02\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
    mock.expect(b"0M PROGRAM\r", b"0M\r");
    mock
}

/// Script the reading of `page`, in which every byte is `value`.
fn reads(mock: &mut MockTransport, page: Page, value: u8) {
    let mut reply = Header::write_request(page).to_vec();
    reply.extend(vec![value; page.len()]);
    mock.expect(&Header::read_request(page), &reply);
    mock.expect(&[ACK], &[ACK]);
}

/// Script a radio that answers neither `request` nor the `lone_acks` after it.
fn silent(mock: &mut MockTransport, request: &[u8], lone_acks: usize) {
    mock.expect_hang(request);
    for unanswered in 0..lone_acks {
        mock.expect_hang(lone_ack(unanswered));
    }
}

/// How many lone ACKs a session sends before it gives up a radio that may still
/// be in programming mode, and one that has left it because of a long pause.
const LONE_ACKS_IN_ALL: usize = 50;
const LONE_ACKS_AFTER_A_PAUSE: usize = 3;

/// Work that takes longer than the radio waits.
async fn slow_work() -> &'static str {
    sleep(SESSION_IDLE_LIMIT + KEEP_ALIVE_INTERVAL / 2).await;
    "done"
}

#[tokio::test(start_paused = true)]
async fn slow_work_leaves_no_long_pause() -> TestResult {
    let mut mock = entering();
    for _ in 0..3 {
        reads(&mut mock, regions::SMALLEST_PAGE, 0x42);
    }
    mock.expect(&[EXIT], &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let started = Instant::now();
    assert_eq!(session.keep_alive_while(slow_work()).await?, "done");
    assert_eq!(
        started.elapsed(),
        SESSION_IDLE_LIMIT + KEEP_ALIVE_INTERVAL / 2,
        "it returns when the work is done"
    );
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn quick_work_costs_nothing() -> TestResult {
    let mut radio = Radio::new(entering());
    let mut session = radio.enter_mcp().await?;
    assert_eq!(session.keep_alive_while(async { 7 }).await?, 7);
    radio.into_transport().assert_complete();
    Ok(())
}

/// The program has to end the session at another port, before the radio gives
/// it up. The work can go on after that.
#[tokio::test(start_paused = true)]
async fn a_session_that_fails_does_not_wait_for_the_work() -> TestResult {
    let request = Header::read_request(regions::SMALLEST_PAGE);
    for is_broken in [true, false] {
        let mut mock = entering();
        if is_broken {
            mock.expect_eof(&request);
        } else {
            silent(&mut mock, &request, LONE_ACKS_IN_ALL);
            mock.expect_hang(&[EXIT]);
        }
        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        let started = Instant::now();
        let mut work = pin!(slow_work());
        match session.keep_alive_while(work.as_mut()).await {
            Err(Error::Transport(_)) if is_broken => {
                assert_eq!(started.elapsed(), KEEP_ALIVE_INTERVAL, "it returns at once");
            }
            // The pause was too short for an expired session.
            Err(Error::Timeout {
                operation: TimeoutOperation::McpPage,
                ..
            }) if !is_broken => {}
            other => return Err(format!("the session cannot go on: {other:?}").into()),
        }
        assert_eq!(work.await, "done");

        let mut has_begun = false;
        let refused = session.keep_alive_while(async { has_begun = true }).await;
        assert!(
            matches!(refused, Err(Error::Mcp(McpError::RecoveryRequired))),
            "{refused:?}"
        );
        assert!(!has_begun, "work without a session does not begin");
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_wait_leaves_no_long_pause_and_can_be_stopped() -> TestResult {
    const LONG: Duration = Duration::from_mins(1);
    // Each has the look for a stop that finds one, how long the wait lasts, and how
    // many pages are read meanwhile.
    for (time, stop_at, lasts, pages) in [
        (KEEP_ALIVE_INTERVAL * 3, 0, KEEP_ALIVE_INTERVAL * 3, 2),
        (LONG, 3, KEEP_ALIVE_INTERVAL * 2, 1),
        (LONG, 1, Duration::ZERO, 0),
        (Duration::ZERO, 0, Duration::ZERO, 0),
        (Duration::ZERO, 1, Duration::ZERO, 0),
    ] {
        let mut mock = entering();
        for _ in 0..pages {
            reads(&mut mock, regions::SMALLEST_PAGE, 0x42);
        }
        mock.expect(&[EXIT], &[ACK]);
        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        let started = Instant::now();
        let mut looks = 0;
        let is_over = session
            .wait_unless(time, || {
                looks += 1;
                looks == stop_at
            })
            .await?;
        assert_eq!(is_over, stop_at == 0, "{time:?}, {stop_at}");
        assert_eq!(started.elapsed(), lasts, "{time:?}, {stop_at}");
        session.exit().await?;
        radio.into_transport().assert_complete();
    }

    let mut mock = entering();
    let request = Header::read_request(regions::SMALLEST_PAGE);
    silent(&mut mock, &request, LONE_ACKS_IN_ALL);
    mock.expect_hang(&[EXIT]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let started = Instant::now();
    let waited = session.wait_unless(LONG, || false).await;
    assert!(matches!(waited, Err(Error::Timeout { .. })), "{waited:?}");
    assert!(started.elapsed() < LONG, "it does not wait to the end");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_request_after_a_long_pause_says_that_the_session_ended() -> TestResult {
    let page = Page::new(Address::new(8)?, 40)?;
    for (pause, expired) in [(1, false), (800, false), (900, true), (5_000, true)] {
        let pause = Duration::from_millis(pause);
        for exits in [false, true] {
            let mut mock = entering();
            if exits {
                silent(&mut mock, &[EXIT], LONE_ACKS_AFTER_A_PAUSE);
            } else {
                let lone_acks = if expired {
                    LONE_ACKS_AFTER_A_PAUSE
                } else {
                    LONE_ACKS_IN_ALL
                };
                silent(&mut mock, &Header::read_request(page), lone_acks);
                mock.expect_hang(&[EXIT]);
            }
            let mut radio = Radio::new(mock);
            let mut session = radio.enter_mcp().await?;
            advance(pause).await;
            let result = if exits {
                session.exit().await
            } else {
                session.read_page(page).await.map(drop)
            };
            assert!(
                match result {
                    Err(Error::Mcp(McpError::SessionExpired { silence })) => {
                        expired && silence == pause
                    }
                    Err(Error::Timeout { .. }) => !expired && !exits,
                    // A radio that is silent after the exit is starting again.
                    Ok(()) => !expired && exits,
                    _ => false,
                },
                "{pause:?}, exits {exits}: {result:?}"
            );
            let next = radio.mcp_session().map(drop);
            assert!(
                matches!(
                    next,
                    Err(Error::Mcp(
                        McpError::RecoveryRequired | McpError::ConnectionRetired
                    ))
                ),
                "nothing more is sent: {next:?}"
            );
            radio.into_transport().assert_complete();
        }
    }
    Ok(())
}

/// A callback that keeps the thread from everything else runs between the last
/// look at a page and its write. The clock goes on during it alone.
#[tokio::test(start_paused = true)]
async fn a_blocking_callback_is_followed_by_a_page_read_before_the_write() -> TestResult {
    let page = Page::new(Address::new(512)?, 256)?;
    let change = PageReplacement::new(page, &[0; 256], &[1; 256])?;
    for listening in [true, false] {
        let mut mock = entering();
        reads(&mut mock, page, 0);
        if listening {
            reads(&mut mock, regions::SMALLEST_PAGE, 0x42);
            for request in change.requests() {
                mock.expect(request, &[ACK]);
            }
            reads(&mut mock, page, 1);
        } else {
            let request = Header::read_request(regions::SMALLEST_PAGE);
            silent(&mut mock, &request, LONE_ACKS_AFTER_A_PAUSE);
            mock.expect_hang(&[EXIT]);
        }
        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        let result = session
            .compare_exchange_pages(
                std::slice::from_ref(&change),
                |_page| {
                    tokio::time::resume();
                    std::thread::sleep(SESSION_IDLE_LIMIT);
                    tokio::time::pause();
                    async { Ok(()) }
                },
                |_progress| async {},
            )
            .await;
        if listening {
            let _report = result?;
            assert_eq!(session.journal().verified, [page], "the radio listened");
        } else {
            assert!(
                matches!(
                    &result,
                    Err(Error::Mcp(McpError::Interrupted { source, .. }))
                        if matches!(**source, Error::Mcp(McpError::SessionExpired { .. }))
                ),
                "{result:?}"
            );
            assert_eq!(session.journal().possibly_written, []);
        }
        radio.into_transport().assert_complete();
    }
    Ok(())
}
