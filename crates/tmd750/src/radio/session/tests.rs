use std::panic::resume_unwind;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use kenwood_transport::MockTransport;

use super::*;
use crate::protocol::mcp::{ACK, Header, NAK};
use crate::types::Address;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Why a session of these tests writes nothing.
#[derive(Debug)]
enum Refusal {
    Planned,
    File(durable_file::Error),
}

impl From<durable_file::Error> for Refusal {
    fn from(error: durable_file::Error) -> Self {
        Self::File(error)
    }
}

/// What `prepare` returns in these tests.
type Prepared = Result<(Writes, usize), Refusal>;

/// When a session is asked to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Never,
    Before,
    At(SessionStep),
}

/// A name for a file of one test, which is removed at its end.
struct NewFile(PathBuf);

impl NewFile {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("kenwood-tmd750-session-{}-{number}", std::process::id());
        Self(std::env::temp_dir().join(name))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for NewFile {
    fn drop(&mut self) {
        let _removed = std::fs::remove_file(&self.0);
    }
}

/// Run a session with a radio that has this firmware and answers what `script`
/// says. Return how it went, and its steps.
async fn run(
    firmware: &str,
    script: impl FnOnce(&mut MockTransport),
    request: Request,
    prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Prepared + Send + 'static,
    stop: Stop,
) -> Result<(Finished<usize, Refusal>, Vec<SessionStep>), Box<dyn std::error::Error>> {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", format!("FV {firmware}\r").as_bytes());
    mock.expect(b"TY\r", b"TY K,2,1\r");
    script(&mut mock);
    let mut radio = Radio::new(mock);
    let identity = radio.identify().await?;

    let stopped = AtomicBool::new(stop == Stop::Before);
    let is_stopped = || stopped.load(Ordering::Relaxed);
    let mut steps = Vec::new();
    let mut progress = |step| -> Shown {
        steps.push(step);
        if stop == Stop::At(step) {
            stopped.store(true, Ordering::Relaxed);
        }
        Box::pin(ready(()))
    };
    let attendant = Attendant {
        stopped: &is_stopped,
        progress: &mut progress,
    };
    let finished = read_then_write(&mut radio, identity, request, prepare, attendant).await;
    radio.into_transport().assert_complete();
    Ok((finished, steps))
}

/// Two pages that can be written, with zeros, and what is to be written there.
fn two_pages() -> Result<[PageReplacement; 2], Box<dyn std::error::Error>> {
    let replacement = |address: u32, text: u8| -> Result<_, Box<dyn std::error::Error>> {
        let page = Page::new(Address::new(address)?, 256)?;
        Ok(PageReplacement::new(page, &[0; 256], &[text; 256])?)
    };
    Ok([replacement(0x1_3E00, b'a')?, replacement(0x1_3F00, b'b')?])
}

fn reading(pages: &[PageReplacement]) -> Request {
    let pages = pages.iter().map(PageReplacement::page).collect();
    Request::new(Access::Write, pages)
}

/// Script the commands before programming mode, and its beginning.
fn enter(mock: &mut MockTransport) {
    mock.expect(b"GW\r", b"GW 0\r");
    mock.expect(b"0M PROGRAM\r", b"0M\r");
}

fn read(mock: &mut MockTransport, page: Page, data: &[u8]) {
    let mut reply = Header::write_request(page).to_vec();
    reply.extend_from_slice(data);
    mock.expect(&Header::read_request(page), reply);
    mock.expect(&[ACK], &[ACK]);
}

/// Script that `pages` are read and hold what is expected.
fn read_all_of(mock: &mut MockTransport, pages: &[PageReplacement]) {
    for page in pages {
        read(mock, page.page(), page.expected());
    }
}

/// Script that `page` is written and read back.
fn write(mock: &mut MockTransport, page: &PageReplacement) {
    for request in page.requests() {
        mock.expect(request, &[ACK]);
    }
    read(mock, page.page(), page.replacement());
}

fn leave(mock: &mut MockTransport) {
    mock.expect(b"E", &[ACK]);
}

/// Write `replacements` without a file, and return how many pages were read.
fn write_them(
    replacements: &[PageReplacement],
) -> impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Prepared + Send + 'static {
    let replacements = replacements.to_vec();
    move |_identity, pages| {
        let writes = Writes {
            backup: None,
            replacements,
        };
        Ok((writes, pages.len()))
    }
}

fn step(make: fn(Progress) -> SessionStep, done: usize) -> SessionStep {
    make(Progress { done, total: 2 })
}

#[tokio::test(start_paused = true)]
async fn pages_are_read_saved_written_and_read_back() -> TestResult {
    let pages = two_pages()?;
    let file = NewFile::new();
    let backup = BackupFile {
        path: file.path().to_owned(),
        contents: b"what it held".to_vec(),
    };
    let planned = pages.to_vec();
    let prepare = move |identity: Identity, read: Vec<(Page, Vec<u8>)>| {
        assert_eq!(identity.firmware.to_string(), "1.02");
        assert!(
            read.iter()
                .map(|(page, bytes)| (*page, bytes.as_slice()))
                .eq(planned.iter().map(|page| (page.page(), page.expected()))),
            "it gets every page"
        );
        let writes = Writes {
            backup: Some(backup),
            replacements: planned,
        };
        Ok((writes, 7))
    };
    let script = |mock: &mut MockTransport| {
        enter(mock);
        read_all_of(mock, &pages);
        read_all_of(mock, &pages);
        for page in &pages {
            write(mock, page);
        }
        leave(mock);
    };
    let (finished, steps) = run("1.02", script, reading(&pages), prepare, Stop::Never).await?;
    assert_eq!(
        steps,
        [
            step(SessionStep::Reading, 1),
            step(SessionStep::Reading, 2),
            SessionStep::SavingBackup,
            step(SessionStep::Writing, 1),
            step(SessionStep::Writing, 2),
        ]
    );
    assert_eq!(finished.report.exit, SessionExit::Acknowledged);
    assert!(finished.report.error.is_none(), "{finished:?}");
    assert_eq!(finished.report.gateway, Some(DvGatewayMode::Off));
    assert_eq!(
        finished.report.journal.verified,
        pages.clone().map(|page| page.page())
    );
    assert!(finished.report.compare_exchange.is_some(), "all are done");
    assert_eq!(finished.uncertain(), []);
    assert_eq!(finished.prepared, Some(7));
    assert_eq!(finished.backup.as_deref(), Some(file.path()));
    assert_eq!(std::fs::read(file.path())?, b"what it held");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_cannot_be_written_is_only_read() -> TestResult {
    let pages = two_pages()?;
    let nothing = |_: &mut MockTransport| {};
    let request = reading(&pages);
    let (finished, _steps) = run("1.00", nothing, request, write_them(&pages), Stop::Never).await?;
    assert!(
        matches!(
            finished.report.error,
            Some(Error::UnsupportedWriteTarget { .. })
        ),
        "{finished:?}"
    );
    assert_eq!(finished.report.exit, SessionExit::NotEntered);

    let request = Request {
        access: Access::Read,
        ..reading(&pages)
    };
    let script = |mock: &mut MockTransport| {
        enter(mock);
        read_all_of(mock, &pages);
        leave(mock);
    };
    let (finished, _steps) = run("1.00", script, request, write_them(&[]), Stop::Never).await?;
    assert_eq!(finished.prepared, Some(2), "{finished:?}");
    assert_eq!(finished.report.exit, SessionExit::Acknowledged);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_is_written_in_every_gateway_mode() -> TestResult {
    let pages = two_pages()?;
    for (reply, mode) in [
        (&b"GW 0\r"[..], DvGatewayMode::Off),
        (b"GW 1\r", DvGatewayMode::Direct),
        (b"GW 2\r", DvGatewayMode::Terminal),
    ] {
        let script = |mock: &mut MockTransport| {
            mock.expect(b"GW\r", reply);
            mock.expect(b"0M PROGRAM\r", b"0M\r");
            read_all_of(mock, &pages);
            read_all_of(mock, &pages);
            for page in &pages {
                write(mock, page);
            }
            leave(mock);
        };
        let request = reading(&pages);
        let (finished, _steps) =
            run("1.03", script, request, write_them(&pages), Stop::Never).await?;
        assert_eq!(finished.report.gateway, Some(mode));
        assert_eq!(finished.report.journal.verified.len(), 2, "{finished:?}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_session_stops_before_it_writes() -> TestResult {
    let pages = two_pages()?;
    let ask = |mock: &mut MockTransport| {
        mock.expect(b"GW\r", b"GW 0\r");
    };
    let request = reading(&pages);
    let (finished, steps) = run("1.02", ask, request, write_them(&pages), Stop::Before).await?;
    assert!(finished.stopped, "{finished:?}");
    assert_eq!(finished.report.exit, SessionExit::NotEntered);
    assert_eq!(steps, []);

    for read in [1, 2] {
        let script = |mock: &mut MockTransport| {
            enter(mock);
            for page in pages.iter().take(read) {
                self::read(mock, page.page(), page.expected());
            }
            leave(mock);
        };
        let stop = Stop::At(step(SessionStep::Reading, read));
        let request = reading(&pages);
        let (finished, steps) = run("1.02", script, request, write_them(&pages), stop).await?;
        assert!(finished.stopped, "{finished:?}");
        assert_eq!(finished.report.exit, SessionExit::Acknowledged);
        assert_eq!(finished.prepared, None, "it is not even planned");
        assert_eq!(steps.len(), read);
    }

    let script = |mock: &mut MockTransport| {
        enter(mock);
        read_all_of(mock, &pages);
        read_all_of(mock, &pages);
        for page in &pages {
            write(mock, page);
        }
        leave(mock);
    };
    let stop = Stop::At(step(SessionStep::Writing, 1));
    let (finished, _steps) = run("1.02", script, reading(&pages), write_them(&pages), stop).await?;
    assert!(!finished.stopped, "the rest is written too: {finished:?}");
    assert_eq!(finished.report.journal.verified.len(), 2);
    Ok(())
}

/// Whatever goes wrong here, the radio is told that programming mode ends.
#[tokio::test(start_paused = true)]
async fn a_session_that_writes_nothing_ends_in_order() -> TestResult {
    let pages = two_pages()?;
    let script = |mock: &mut MockTransport| {
        enter(mock);
        read_all_of(mock, &pages);
        leave(mock);
    };
    let refuse = |_, _| Err(Refusal::Planned);
    let (finished, _steps) = run("1.02", script, reading(&pages), refuse, Stop::Never).await?;
    assert!(
        matches!(finished.refusal, Some(Refusal::Planned)),
        "{finished:?}"
    );
    assert_eq!(finished.report.exit, SessionExit::Acknowledged);

    let panic = |_, _| resume_unwind(Box::new("a bug"));
    let (finished, _steps) = run("1.02", script, reading(&pages), panic, Stop::Never).await?;
    let panic = finished.panic.as_ref().ok_or("it panicked")?;
    assert_eq!(panic.downcast_ref(), Some(&"a bug"));
    assert_eq!(finished.report.exit, SessionExit::Acknowledged);

    let taken = NewFile::new();
    std::fs::write(taken.path(), "mine")?;
    let backup = BackupFile {
        path: taken.path().to_owned(),
        contents: b"what it held".to_vec(),
    };
    let replacements = pages.to_vec();
    let save = move |_, _| {
        let writes = Writes {
            backup: Some(backup),
            replacements,
        };
        Ok((writes, 0))
    };
    let (finished, steps) = run("1.02", script, reading(&pages), save, Stop::Never).await?;
    let Some(Refusal::File(error)) = &finished.refusal else {
        return Err(format!("the name is taken: {finished:?}").into());
    };
    assert!(!error.took_effect(), "{error}");
    assert_eq!(finished.backup, None);
    assert_eq!(finished.report.exit, SessionExit::Acknowledged);
    assert_eq!(steps.last(), Some(&SessionStep::SavingBackup));
    assert_eq!(std::fs::read_to_string(taken.path())?, "mine");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_write_that_is_not_confirmed_is_uncertain() -> TestResult {
    let pages = two_pages()?;
    let [first, last] = &pages;
    let request = last.requests().into_iter().next().ok_or("a request")?;
    let script = |mock: &mut MockTransport| {
        enter(mock);
        read_all_of(mock, &pages);
        read_all_of(mock, &pages);
        write(mock, first);
        mock.expect_eof(request);
    };
    let request = reading(&pages);
    let (finished, _steps) = run("1.02", script, request, write_them(&pages), Stop::Never).await?;
    assert_eq!(finished.uncertain(), std::slice::from_ref(last));
    assert_eq!(finished.report.journal.verified, [first.page()]);
    assert!(finished.report.error.is_some(), "{finished:?}");
    assert_eq!(finished.report.exit, SessionExit::RecoveryRequired);
    assert!(finished.report.exit.needs_power_cycle(), "{finished:?}");
    assert!(finished.report.compare_exchange.is_none(), "not all");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_end_that_is_not_confirmed_is_an_error_of_its_own() -> TestResult {
    let pages = two_pages()?;
    let script = |mock: &mut MockTransport| {
        enter(mock);
        read_all_of(mock, &pages);
        // The radio goes on answering a lone ACK with NAK.
        for _ in 0..3 {
            mock.expect_hang(b"E");
            mock.expect(&[ACK], &[NAK]);
        }
    };
    let (finished, _steps) = run(
        "1.02",
        script,
        reading(&pages),
        write_them(&[]),
        Stop::Never,
    )
    .await?;
    assert_eq!(finished.report.exit, SessionExit::NotAcknowledged);
    assert!(finished.report.exit.needs_power_cycle(), "{finished:?}");
    assert!(finished.report.error.is_none(), "{finished:?}");
    assert!(finished.report.exit_error.is_some(), "{finished:?}");
    Ok(())
}

/// Such as a cross-band repeater. It takes commands, so nobody has to turn it
/// off and on.
#[tokio::test(start_paused = true)]
async fn a_radio_that_ignores_the_entry_has_not_entered_programming_mode() -> TestResult {
    let pages = two_pages()?;
    let script = |mock: &mut MockTransport| {
        mock.expect(b"GW\r", b"GW 0\r");
        mock.expect_hang(b"0M PROGRAM\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.pend_when_empty();
    };
    let request = reading(&pages);
    let (finished, _steps) = run("1.02", script, request, write_them(&pages), Stop::Never).await?;
    assert!(
        matches!(
            finished.report.error,
            Some(Error::Mcp(McpError::EntryIgnored))
        ),
        "{finished:?}"
    );
    assert_eq!(finished.report.exit, SessionExit::NotEntered);
    assert!(!finished.report.exit.needs_power_cycle(), "{finished:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_first_pages_can_name_the_others() -> TestResult {
    let pages = two_pages()?;
    let [first, last] = &pages;
    let script = |mock: &mut MockTransport| {
        enter(mock);
        read(mock, first.page(), &[1; 256]);
        read(mock, last.page(), last.expected());
        leave(mock);
    };
    let other = last.page();
    let further = Further {
        count: 1,
        pages: Box::new(move |read| {
            let is_named = read.iter().all(|(_, bytes)| bytes.first() == Some(&1));
            is_named.then_some(other).into_iter().collect()
        }),
    };
    let request = Request {
        further: Some(further),
        ..reading(std::slice::from_ref(first))
    };
    let (finished, steps) = run("1.02", script, request, write_them(&[]), Stop::Never).await?;
    assert_eq!(finished.prepared, Some(2), "{finished:?}");
    assert_eq!(
        steps,
        [step(SessionStep::Reading, 1), step(SessionStep::Reading, 2)],
        "both are counted from the beginning"
    );
    Ok(())
}
