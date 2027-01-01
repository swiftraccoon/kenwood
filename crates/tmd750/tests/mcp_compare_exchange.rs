//! Tests of the way in which a session writes pages: what it sends in which
//! order, and what stops it.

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

use std::cell::{Cell, RefCell};
use std::fmt::Debug;
use std::future::{Future, Ready, poll_fn, ready};
use std::io;
use std::num::NonZeroU32;
use std::pin::pin;
use std::slice::from_ref;
use std::sync::{Arc, Mutex};
use std::task::Poll;

use kenwood_tmd750::error::McpError;
use kenwood_tmd750::protocol::mcp::{ACK, Header, NAK};
use kenwood_tmd750::radio::Progress;
use kenwood_tmd750::radio::programming::{McpCompareExchangeReport, McpJournal, PageReplacement};
use kenwood_tmd750::types::{Address, Page};
use kenwood_tmd750::{Error, Radio};
use kenwood_transport::{MockTransport, Transport, TransportError};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

fn page(address: u32, length: usize) -> Result<Page, TestError> {
    Ok(Page::new(Address::new(address)?, length)?)
}

/// The bytes 0 to 255.
fn counting() -> Vec<u8> {
    (0..=u8::MAX).collect()
}

/// The page `bytes` with another last byte.
fn ending_with(byte: u8, mut bytes: Vec<u8>) -> Vec<u8> {
    let _last = bytes.pop();
    bytes.push(byte);
    bytes
}

/// A change of a whole page to other bytes, from `counting` or back to it.
fn change(address: u32) -> Result<PageReplacement, TestError> {
    let other: Vec<u8> = counting().iter().map(|byte| !byte).collect();
    Ok(PageReplacement::new(
        page(address, 256)?,
        &counting(),
        &other,
    )?)
}

/// A radio that enters programming mode.
fn entering(firmware: &str) -> MockTransport {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", format!("FV {firmware}\r").as_bytes());
    mock.expect(b"TY\r", b"TY K,2,1\r");
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
    mock.expect(b"0M PROGRAM\r", b"0M\r");
    mock
}

/// Expect that `page` is read, which holds `data`.
fn read(mock: &mut MockTransport, page: Page, data: &[u8]) {
    let answer = [&Header::write_request(page)[..], data].concat();
    mock.expect(&Header::read_request(page), answer);
    mock.expect(&[ACK], &[ACK]);
}

/// Expect that a change is written and read back.
fn written(mock: &mut MockTransport, change: &PageReplacement) {
    for request in change.requests() {
        mock.expect(request, &[ACK]);
    }
    read(mock, change.page(), change.replacement());
}

/// Do nothing before a page is written.
fn unsaved(_page: &PageReplacement) -> Ready<io::Result<()>> {
    ready(Ok(()))
}

async fn silent(_progress: Progress) {}

/// The cause of an interrupted change, which must have written so many pages.
fn interrupted(
    error: &Error,
    possibly_written: usize,
    verified: usize,
) -> Result<&Error, TestError> {
    match error {
        Error::Mcp(McpError::Interrupted {
            possibly_written: written,
            verified: read_back,
            source,
            ..
        }) => {
            assert_eq!(
                (*written, *read_back),
                (possibly_written, verified),
                "{error}"
            );
            Ok(source)
        }
        other => Err(format!("not interrupted: {other:?}").into()),
    }
}

/// A connection that takes down every request.
#[derive(Debug)]
struct Recorded {
    mock: MockTransport,
    log: Arc<Mutex<Vec<Vec<u8>>>>,
    speeds: Vec<u32>,
}

/// Add an entry to a log.
fn note(log: &Mutex<Vec<Vec<u8>>>, entry: impl AsRef<[u8]>) -> io::Result<()> {
    log.lock()
        .map_err(|_| io::Error::other("another thread failed"))?
        .push(entry.as_ref().to_vec());
    Ok(())
}

impl Transport for Recorded {
    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        note(&self.log, bytes).map_err(TransportError::Write)?;
        self.mock.write(bytes).await
    }

    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        self.mock.read(bytes).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.mock.close().await
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        self.speeds.push(baud.get());
        self.mock.set_baud_rate(baud)
    }
}

/// Every request of a change, and where the functions of the caller run.
#[tokio::test]
async fn all_pages_are_compared_before_the_first_one_is_saved_and_written() -> TestResult {
    let last_byte = ending_with(0, counting());
    let changes = [
        // All bytes become equal.
        PageReplacement::new(page(768, 256)?, &counting(), &[0x5A; 256])?,
        PageReplacement::new(page(8, 40)?, &[0x11; 40], &[0x11; 40])?,
        PageReplacement::new(page(512, 256)?, &counting(), &last_byte)?,
    ];
    let mut mock = entering("1.02");
    for change in &changes {
        read(&mut mock, change.page(), change.expected());
    }
    written(&mut mock, &changes[0]);
    written(&mut mock, &changes[2]);
    mock.expect(b"E", &[ACK]);

    let log = Arc::new(Mutex::new(Vec::new()));
    let mut radio = Radio::new(Recorded {
        mock,
        log: Arc::clone(&log),
        speeds: Vec::new(),
    });
    let mut session = radio.enter_mcp().await?;
    let report = session
        .compare_exchange_pages(
            &changes,
            |change| {
                let address = change.page().address().as_u32();
                ready(note(&log, format!("save {address}")))
            },
            |Progress { done, total }| {
                let noted = note(&log, format!("{done} of {total}"));
                assert!(noted.is_ok(), "{noted:?}");
                ready(())
            },
        )
        .await?;
    let [first, second, third] = changes.each_ref().map(PageReplacement::page);
    assert_eq!(
        report.compared_pages,
        [first, second, third],
        "in the given order"
    );
    assert_eq!(report.already_written_pages, []);
    assert_eq!(report.unchanged_pages, [second]);
    assert_eq!(report.verified_pages, [first, third]);
    assert_eq!(
        session.journal(),
        &McpJournal {
            possibly_written: report.verified_pages.clone(),
            verified: report.verified_pages
        }
    );
    session.exit().await?;

    let second_half = last_byte.get(128..).unwrap_or_default();
    let equal = &[0x5A; 128][..];
    let expected: Vec<Vec<u8>> = [
        &b"ID\r"[..],
        b"FV\r",
        b"TY\r",
        b"SQ 0\r",
        b"SQ 0,7\r",
        b"0M PROGRAM\r",
        b"R\0\x03\0\0",
        &[ACK],
        b"R\0\0\x08\x28",
        &[ACK],
        b"R\0\x02\0\0",
        &[ACK],
        b"save 768",
        &[b"W\0\x03\0\x80", equal].concat(),
        &[b"W\0\x03\x80\x80", equal].concat(),
        b"R\0\x03\0\0",
        &[ACK],
        b"1 of 3",
        b"2 of 3",
        b"save 512",
        &[b"W\0\x02\x80\x80", second_half].concat(),
        b"R\0\x02\0\0",
        &[ACK],
        b"3 of 3",
        b"E",
    ]
    .into_iter()
    .map(<[u8]>::to_vec)
    .collect();
    let log = log.lock().map_err(|_| "another thread failed")?.clone();
    assert_eq!(log, expected);
    let transport = radio.into_transport();
    assert_eq!(transport.speeds, [9600], "the speed is set once");
    transport.mock.assert_complete();
    Ok(())
}

#[tokio::test]
async fn one_page_with_other_bytes_stops_a_change_before_it_begins() -> TestResult {
    let changes = [change(512)?, change(768)?];
    let mut mock = entering("1.02");
    read(&mut mock, changes[0].page(), changes[0].expected());
    read(&mut mock, changes[1].page(), &ending_with(7, counting()));
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let called = Cell::new(false);
    let error = session
        .compare_exchange_pages(
            &changes,
            |change| {
                called.set(true);
                unsaved(change)
            },
            |_| {
                called.set(true);
                ready(())
            },
        )
        .await
        .err()
        .ok_or("the page is another one now")?;
    assert!(
        matches!(
            interrupted(&error, 0, 0)?,
            Error::Mcp(McpError::CompareMismatch {
                address: 768,
                offset: 255
            })
        ),
        "{error:?}"
    );
    assert!(!called.get(), "nothing is saved, and no page is done");
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

/// The first page is written, the second one half, and the third one not at
/// all.
#[tokio::test]
async fn an_interrupted_change_is_finished_or_taken_back() -> TestResult {
    let changes = [change(512)?, change(768)?, change(1024)?];
    let halves = |first: &[u8], second: &[u8]| {
        let (first, _) = first.split_at(128);
        let (_, second) = second.split_at(128);
        [first, second].concat()
    };
    let holds = [
        changes[0].replacement().to_vec(),
        halves(changes[1].replacement(), changes[1].expected()),
        changes[2].expected().to_vec(),
    ];

    let mut mock = entering("1.03");
    for (change, held) in changes.iter().zip(&holds) {
        read(&mut mock, change.page(), held);
    }
    let requests = changes[1].requests();
    mock.expect(requests.last().ok_or("two halves")?, &[ACK]);
    read(&mut mock, changes[1].page(), changes[1].replacement());
    written(&mut mock, &changes[2]);
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let saved = RefCell::new(Vec::new());
    let report = session
        .compare_exchange_pages(
            &changes,
            |change| {
                saved.borrow_mut().push(change.page());
                unsaved(change)
            },
            silent,
        )
        .await?;
    let [first, second, third] = changes.each_ref().map(PageReplacement::page);
    assert_eq!(report.already_written_pages, [first]);
    assert_eq!(report.compared_pages, [second, third]);
    assert_eq!(report.verified_pages, [second, third]);
    assert_eq!(*saved.borrow(), [second, third], "only what is written");
    session.exit().await?;
    radio.into_transport().assert_complete();

    let mut back = changes.each_ref().map(PageReplacement::reversed);
    back.reverse();
    let mut mock = entering("1.03");
    for (change, held) in back.iter().zip(holds.iter().rev()) {
        read(&mut mock, change.page(), held);
    }
    let requests = back[1].requests();
    mock.expect(requests.first().ok_or("two halves")?, &[ACK]);
    read(&mut mock, second, &counting());
    written(&mut mock, &back[2]);
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let report = session
        .compare_exchange_pages(&back, unsaved, silent)
        .await?;
    assert_eq!(report.already_written_pages, [third]);
    assert_eq!(report.verified_pages, [second, first]);
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_page_twice_and_an_untested_firmware_are_errors_before_a_page_is_read() -> TestResult {
    for firmware in ["1.02", "1.01"] {
        let mut mock = entering(firmware);
        mock.expect(b"E", &[ACK]);
        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        let result = session
            .compare_exchange_pages(&[change(512)?, change(512)?], unsaved, silent)
            .await;
        if firmware == "1.02" {
            assert!(
                matches!(
                    result,
                    Err(Error::Mcp(McpError::DuplicateReplacement { address: 512 }))
                ),
                "{result:?}"
            );
        } else {
            assert!(
                matches!(
                    &result,
                    Err(Error::UnsupportedWriteTarget { actual })
                        if actual.firmware.as_str() == "1.01"
                ),
                "{result:?}"
            );
        }
        assert_eq!(session.journal(), &McpJournal::default());
        session.exit().await?;
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn a_change_that_changes_nothing_reads_only() -> TestResult {
    for firmware in ["1.02", "1.01"] {
        let equal = PageReplacement::new(page(8, 40)?, &[0xA5; 40], &[0xA5; 40])?;
        let mut mock = entering(firmware);
        if firmware == "1.02" {
            read(&mut mock, equal.page(), equal.expected());
        }
        mock.expect(b"E", &[ACK]);
        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        let called = Cell::new(false);
        let save = |change: &PageReplacement| {
            called.set(true);
            unsaved(change)
        };
        let empty = session.compare_exchange_pages(&[], save, silent).await;
        let compared = session
            .compare_exchange_pages(from_ref(&equal), save, silent)
            .await;
        if firmware == "1.02" {
            assert_eq!(empty?, McpCompareExchangeReport::default());
            let compared = compared?;
            assert_eq!(compared.compared_pages, [equal.page()]);
            assert_eq!(compared.unchanged_pages, [equal.page()]);
            assert_eq!(compared.verified_pages, []);
        } else {
            for result in [empty, compared] {
                assert!(
                    matches!(result, Err(Error::UnsupportedWriteTarget { .. })),
                    "{result:?}"
                );
            }
        }
        assert!(!called.get(), "there is nothing to save");
        assert_eq!(session.journal(), &McpJournal::default());
        session.exit().await?;
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn a_page_that_was_not_saved_is_not_written() -> TestResult {
    for failing in 0..2 {
        let changes = [change(512)?, change(768)?];
        let mut mock = entering("1.02");
        for change in &changes {
            read(&mut mock, change.page(), change.expected());
        }
        if failing == 1 {
            written(&mut mock, &changes[0]);
        }
        mock.expect(b"E", &[ACK]);
        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        let mut called = 0;
        let error = session
            .compare_exchange_pages(
                &changes,
                |_| {
                    let fails = called == failing;
                    called += 1;
                    async move {
                        if fails {
                            Err(io::Error::other("the disk is full"))
                        } else {
                            Ok(())
                        }
                    }
                },
                silent,
            )
            .await
            .err()
            .ok_or("the page cannot be saved")?;
        let cause = interrupted(&error, failing, failing)?;
        assert!(
            matches!(
                cause,
                Error::Mcp(McpError::IntentJournal { source, .. })
                    if source.to_string() == "the disk is full"
            ),
            "{cause:?}"
        );
        assert_eq!(called, failing + 1, "it stops there");
        assert_eq!(session.journal().possibly_written.len(), failing);
        session.exit().await?;
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The last byte of the page stays another one, also after the second half was
/// sent once more.
#[tokio::test]
async fn a_page_that_holds_other_bytes_than_were_written_is_an_error() -> TestResult {
    let change = change(512)?;
    let wrong = ending_with(7, change.replacement().to_vec());
    let mut mock = entering("1.02");
    read(&mut mock, change.page(), change.expected());
    let requests = change.requests();
    for request in &requests {
        mock.expect(request, &[ACK]);
    }
    read(&mut mock, change.page(), &wrong);
    mock.expect(requests.last().ok_or("two halves")?, &[ACK]);
    read(&mut mock, change.page(), &wrong);
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let error = session
        .compare_exchange_pages(&[change], unsaved, silent)
        .await
        .err()
        .ok_or("the page has another byte")?;
    assert!(
        matches!(
            interrupted(&error, 1, 0)?,
            Error::Mcp(McpError::VerifyMismatch {
                address: 512,
                offset: 255
            })
        ),
        "{error:?}"
    );
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

/// The beginning of a page arrives, and then nothing more. The session asks for
/// a while whether the radio listens.
#[tokio::test(start_paused = true)]
async fn a_radio_that_falls_silent_gets_the_exit_at_last() -> TestResult {
    for after_write in [false, true] {
        let change = change(512)?;
        let mut mock = entering("1.02");
        if after_write {
            read(&mut mock, change.page(), change.expected());
            for request in change.requests() {
                mock.expect(request, &[ACK]);
            }
        }
        mock.expect_partial_then_hang(&Header::read_request(change.page()), b"W\0");
        mock.expect_hang(b"E");
        mock.expect_any_write();
        mock.pend_when_empty();
        let mut radio = Radio::new(mock);
        let mut session = radio.enter_mcp().await?;
        let error = session
            .compare_exchange_pages(&[change], unsaved, silent)
            .await
            .err()
            .ok_or("the radio is silent")?;
        let cause = interrupted(&error, usize::from(after_write), 0)?;
        assert!(matches!(cause, Error::Timeout { .. }), "{cause:?}");
        assert!(!session.is_ready());
        let exit = session.exit().await;
        assert!(
            matches!(exit, Err(Error::Mcp(McpError::RecoveryRequired))),
            "{exit:?}"
        );
        assert_closed(&mut radio).await;
        let mock = radio.into_transport();
        mock.assert_complete();
        let last = mock.writes().last().ok_or("the exit")?;
        assert_eq!(last, b"E", "nothing follows it");
    }
    Ok(())
}

/// The radio refuses the write, and once more when it comes again.
#[tokio::test]
async fn a_page_that_is_written_again_is_not_verified_until_it_is_read_back() -> TestResult {
    let first = change(512)?;
    let second = first.reversed();
    let mut mock = entering("1.02");
    read(&mut mock, first.page(), first.expected());
    written(&mut mock, &first);
    read(&mut mock, second.page(), second.expected());
    let requests = second.requests();
    let first_half = Page::new(second.page().address(), 128)?;
    let (old, _) = second.expected().split_at(128);
    for _ in 0..2 {
        mock.expect(requests.first().ok_or("two halves")?, &[NAK]);
        read(&mut mock, first_half, old);
    }
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let report = session
        .compare_exchange_pages(from_ref(&first), unsaved, silent)
        .await?;
    assert_eq!(report.verified_pages, [first.page()]);
    let error = session
        .compare_exchange_pages(&[second], unsaved, silent)
        .await
        .err()
        .ok_or("the radio refused the write")?;
    assert!(
        matches!(
            interrupted(&error, 1, 0)?,
            Error::Mcp(McpError::Refused {
                address: 512,
                len: 128
            })
        ),
        "{error:?}"
    );
    assert_eq!(
        session.journal(),
        &McpJournal {
            possibly_written: vec![first.page()],
            verified: Vec::new()
        },
        "the first change wrote it"
    );
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

/// Poll `future` once, and drop it.
async fn drop_pending(future: impl Future) {
    let mut future = pin!(future);
    let result = poll_fn(|context| Poll::Ready(future.as_mut().poll(context))).await;
    assert!(result.is_pending(), "the radio has not answered yet");
}

#[tokio::test]
async fn a_dropped_write_ends_the_session() -> TestResult {
    let change = change(512)?;
    let page = change.page();
    let mut mock = entering("1.02");
    read(&mut mock, page, change.expected());
    mock.expect_hang(change.requests().first().ok_or("two halves")?);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    drop_pending(session.compare_exchange_pages(&[change], unsaved, silent)).await;
    assert_eq!(
        session.journal(),
        &McpJournal {
            possibly_written: vec![page],
            verified: Vec::new()
        }
    );
    let exit = session.exit().await;
    assert!(
        matches!(exit, Err(Error::Mcp(McpError::RecoveryRequired))),
        "{exit:?}"
    );
    assert_closed(&mut radio).await;
    radio.into_transport().assert_complete();
    Ok(())
}

/// Neither a command nor the session can be used any more, and nothing is sent.
async fn assert_closed<T: Transport + Debug>(radio: &mut Radio<T>) {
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
