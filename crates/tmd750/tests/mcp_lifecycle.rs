//! Tests of what can be done with a connection before, during and after
//! programming mode, above all when a call was dropped before the radio had
//! answered.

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

use std::fmt::Debug;
use std::future::pending;
use std::time::Duration;

use kenwood_tmd750::error::{AckStage, McpError, ProtocolError, TimeoutOperation};
use kenwood_tmd750::protocol::mcp::{ACK, ENTER, EXIT, Header, NAK};
use kenwood_tmd750::types::{Address, Page, Region};
use kenwood_tmd750::{Error, Radio};
use kenwood_transport::{MockTransport, Transport, TransportError};
use tokio::time::timeout;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A connection that never finishes sending one request.
#[derive(Debug)]
struct BlockedWrite {
    mock: MockTransport,
    blocked: Vec<u8>,
}

impl Transport for BlockedWrite {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.mock.write(data).await?;
        if data == self.blocked {
            pending().await
        } else {
            Ok(())
        }
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        self.mock.read(buffer).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.mock.close().await
    }
}

/// A radio that does not transmit, and is asked to enter programming mode next.
fn receiving() -> MockTransport {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.02\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
    mock
}

fn entering() -> MockTransport {
    let mut mock = receiving();
    mock.expect(ENTER, b"0M\r");
    mock
}

/// The beginning of the answer with `page`, or all of it.
fn answer(page: Page, bytes: usize) -> Vec<u8> {
    let data = std::iter::repeat_n(0x12, bytes);
    Header::write_request(page)
        .into_iter()
        .chain(data)
        .collect()
}

/// Let `future` run until it waits for the radio, and drop it.
async fn drop_pending(future: impl Future) {
    let result = timeout(Duration::from_millis(5), future).await;
    assert!(result.is_err(), "the radio has not answered yet");
}

/// Neither a command nor a session is possible, and nothing is sent.
async fn assert_uncertain<T: Transport + Debug>(radio: &mut Radio<T>) {
    let command = radio.identify().await;
    assert!(
        matches!(command, Err(Error::Mcp(McpError::RecoveryRequired))),
        "{command:?}"
    );
    let session = radio.mcp_session();
    assert!(
        matches!(session, Err(Error::Mcp(McpError::RecoveryRequired))),
        "{session:?}"
    );
}

#[tokio::test]
async fn a_session_can_be_taken_up_again_until_it_ends() -> TestResult {
    let mut mock = entering();
    mock.expect(&[EXIT], &[ACK]);
    let mut radio = Radio::new(mock);
    {
        let session = radio.enter_mcp().await?;
        assert_eq!(session.entry_reply(), b"0M");
        assert!(session.is_ready());
    }
    let command = radio.identify().await;
    assert!(
        matches!(command, Err(Error::Mcp(McpError::SessionActive))),
        "{command:?}"
    );
    {
        let entry = radio.enter_mcp().await;
        assert!(
            matches!(entry, Err(Error::Mcp(McpError::SessionActive))),
            "{entry:?}"
        );
    }
    let session = radio.mcp_session()?;
    assert_eq!(session.entry_reply(), b"0M");
    session.exit().await?;
    let command = radio.identify().await;
    assert!(
        matches!(command, Err(Error::Mcp(McpError::ConnectionRetired))),
        "{command:?}"
    );
    let session = radio.mcp_session();
    assert!(
        matches!(session, Err(Error::Mcp(McpError::ConnectionRetired))),
        "{session:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// It gets the exit at last, because it may be in programming mode.
#[tokio::test(start_paused = true)]
async fn an_entry_without_any_answer_leaves_the_connection_unusable() -> TestResult {
    let mut mock = receiving();
    mock.expect_hang(ENTER);
    mock.expect_hang(&[EXIT]);
    mock.expect_any_write();
    mock.pend_when_empty();
    let mut radio = Radio::new(mock);
    {
        let entry = radio.enter_mcp().await;
        let entry = entry.err().ok_or("the radio did not answer")?;
        assert!(
            matches!(
                entry,
                Error::Timeout {
                    operation: TimeoutOperation::ProgrammingEntry,
                    ..
                }
            ),
            "{entry:?}"
        );
    }
    assert_uncertain(&mut radio).await;
    let mock = radio.into_transport();
    mock.assert_complete();
    assert_eq!(
        mock.writes().last(),
        Some(&vec![EXIT]),
        "and nothing after it"
    );
    Ok(())
}

/// The entry, a read and the exit, each dropped while the request is on its
/// way.
#[tokio::test]
async fn a_request_that_was_dropped_while_it_was_sent_blocks_the_connection() -> TestResult {
    let region = Region::new(8, 48)?;
    let page = Page::new(Address::new(8)?, 40)?;
    let requests = [
        ENTER.to_vec(),
        Header::read_request(page).to_vec(),
        vec![EXIT],
    ];
    for blocked in requests {
        let mut mock = entering();
        if blocked != ENTER {
            mock.expect(&blocked, &[]);
        }
        let entry = blocked == ENTER;
        let exit = blocked == [EXIT];
        let mut radio = Radio::new(BlockedWrite { mock, blocked });
        if entry {
            drop_pending(radio.enter_mcp()).await;
        } else {
            let mut session = radio.enter_mcp().await?;
            if exit {
                drop_pending(session.exit()).await;
            } else {
                drop_pending(session.read_regions(&[region], |_| async {})).await;
                assert!(!session.is_ready());
                let exit = session.exit().await;
                assert!(
                    matches!(exit, Err(Error::Mcp(McpError::RecoveryRequired))),
                    "{exit:?}"
                );
            }
        }
        assert_uncertain(&mut radio).await;
        radio.into_transport().mock.assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn an_entry_or_exit_that_was_dropped_unanswered_blocks_the_connection() -> TestResult {
    let mut mock = receiving();
    mock.expect_partial_then_hang(ENTER, b"0");
    let mut radio = Radio::new(mock);
    drop_pending(radio.enter_mcp()).await;
    assert_uncertain(&mut radio).await;
    radio.into_transport().assert_complete();

    let mut mock = entering();
    mock.expect_hang(&[EXIT]);
    let mut radio = Radio::new(mock);
    let session = radio.enter_mcp().await?;
    drop_pending(session.exit()).await;
    assert_uncertain(&mut radio).await;
    radio.into_transport().assert_complete();
    Ok(())
}

/// The header, the bytes and the confirmation of a page.
#[tokio::test]
async fn a_read_that_was_dropped_at_any_place_blocks_the_connection() -> TestResult {
    let page = Page::new(Address::new(8)?, 40)?;
    let request = Header::read_request(page);
    for place in 0..3 {
        let mut mock = entering();
        match place {
            0 => mock.expect_partial_then_hang(&request, b"W\0"),
            1 => mock.expect_partial_then_hang(&request, answer(page, 7)),
            _ => {
                mock.expect(&request, answer(page, 40));
                mock.expect_hang(&[ACK]);
            }
        }
        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        drop_pending(session.read_page(page)).await;
        assert!(!session.is_ready(), "{place}");
        let nothing = session.read_regions(&[], |_| async {}).await;
        assert!(
            matches!(nothing, Err(Error::Mcp(McpError::RecoveryRequired))),
            "{nothing:?}"
        );
        let exit = session.exit().await;
        assert!(
            matches!(exit, Err(Error::Mcp(McpError::RecoveryRequired))),
            "{exit:?}"
        );
        assert_uncertain(&mut radio).await;
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The radio goes on waiting for a request, however often the end is sent.
#[tokio::test(start_paused = true)]
async fn no_command_is_possible_when_the_radio_does_not_take_the_exit() -> TestResult {
    let mut mock = entering();
    for _ in 0..3 {
        mock.expect_hang(&[EXIT]);
        mock.expect(&[ACK], &[NAK]);
    }
    let mut radio = Radio::new(mock);
    let exit = radio.enter_mcp().await?.exit().await;
    assert!(
        matches!(
            exit,
            Err(Error::Protocol(ProtocolError::MissingAck {
                stage: AckStage::Exit,
                byte: NAK,
            }))
        ),
        "{exit:?}"
    );
    let command = radio.identify().await;
    assert!(
        matches!(command, Err(Error::Mcp(McpError::SessionActive))),
        "{command:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}
