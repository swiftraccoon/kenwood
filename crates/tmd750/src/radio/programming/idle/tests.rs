//! Tests of the time limit in programming mode, on the paused clock.

use std::time::Duration;

use kenwood_transport::MockTransport;
use tokio::time::{Instant, advance, sleep};

use super::{KEEP_ALIVE_INTERVAL, SESSION_IDLE_LIMIT};
use crate::PageReplacement;
use crate::error::{Error, McpError, TimeoutOperation};
use crate::protocol::mcp::{ACK, EXIT, Header, regions};
use crate::radio::{DEFAULT_TIMEOUT, Radio};
use crate::types::{Address, Page};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A radio that identifies itself and enters programming mode.
fn entering() -> MockTransport {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.02\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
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
    let (output, alive) = session.keep_alive_while(slow_work()).await;
    alive?;
    assert_eq!(output, "done");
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
    let (output, alive) = session.keep_alive_while(async { 7 }).await;
    alive?;
    assert_eq!(output, 7);
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn work_ends_even_when_the_session_does_not_go_on() -> TestResult {
    let mut mock = entering();
    mock.expect_hang(&Header::read_request(regions::SMALLEST_PAGE));
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let (output, alive) = session.keep_alive_while(slow_work()).await;
    assert_eq!(output, "done");
    assert!(
        matches!(
            alive,
            Err(Error::Timeout {
                operation: TimeoutOperation::McpReadHeader,
                timeout: DEFAULT_TIMEOUT,
            })
        ),
        "the pause was short: {alive:?}"
    );
    let (output, alive) = session.keep_alive_while(slow_work()).await;
    assert_eq!(output, "done");
    assert!(
        matches!(alive, Err(Error::Mcp(McpError::RecoveryRequired))),
        "{alive:?}"
    );
    radio.into_transport().assert_complete();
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
                mock.expect_hang(&[EXIT]);
            } else {
                mock.expect_hang(&Header::read_request(page));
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
                    Err(Error::Timeout { .. }) => !expired,
                    _ => false,
                },
                "{pause:?}, exits {exits}: {result:?}"
            );
            let next = radio.mcp_session();
            assert!(
                matches!(next, Err(Error::Mcp(McpError::RecoveryRequired))),
                "nothing more is sent: {next:?}"
            );
            radio.into_transport().assert_complete();
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn nothing_is_written_into_a_session_that_ended() -> TestResult {
    let page = Page::new(Address::new(512)?, 256)?;
    let mut fill = Header::fill_request(page).to_vec();
    fill.push(0);

    let mut mock = entering();
    mock.expect_hang(&Header::read_request(regions::SMALLEST_PAGE));
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    advance(Duration::from_secs(3)).await;
    let result = session.fill_page(page, 0).await;
    assert!(
        matches!(result, Err(Error::Mcp(McpError::SessionExpired { .. }))),
        "{result:?}"
    );
    assert_eq!(session.journal().possibly_written, []);
    radio.into_transport().assert_complete();

    let mut mock = entering();
    reads(&mut mock, regions::SMALLEST_PAGE, 0x42);
    mock.expect(&fill, &[ACK]);
    reads(&mut mock, page, 0);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    advance(Duration::from_secs(3)).await;
    session.fill_page(page, 0).await?;
    assert_eq!(session.journal().verified, [page], "the radio listened");
    radio.into_transport().assert_complete();
    Ok(())
}

/// The callback runs between the last look at a page and its write.
#[tokio::test]
async fn a_slow_callback_is_followed_by_a_page_read_before_the_write() -> TestResult {
    let page = Page::new(Address::new(512)?, 256)?;
    let change = PageReplacement::new(page, &[0; 256], &[1; 256])?;
    let mut frame = Header::write_request(page).to_vec();
    frame.extend([1; 256]);
    for listening in [true, false] {
        let mut mock = entering();
        reads(&mut mock, page, 0);
        if listening {
            reads(&mut mock, regions::SMALLEST_PAGE, 0x42);
            mock.expect(&frame, &[ACK]);
            reads(&mut mock, page, 1);
        } else {
            mock.expect_hang(&Header::read_request(regions::SMALLEST_PAGE));
        }
        let mut radio = Radio::new(mock);
        radio.set_timeout(Duration::from_millis(100));
        let mut session = radio.enter_mcp().await?;
        let slow = |_: &PageReplacement| {
            std::thread::sleep(SESSION_IDLE_LIMIT);
            Ok(())
        };
        let result = session
            .compare_exchange_pages(std::slice::from_ref(&change), slow, |_| ())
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
