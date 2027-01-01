use std::panic::resume_unwind;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

use kenwood_transport::MockTransport;
use tokio::time::{Instant, timeout};

use super::*;
use crate::error::{CommandName, McpError, TimeoutOperation};
use crate::protocol::mcp::{ACK, Header, NAK, regions};
use crate::radio::programming::CLOCK_SETUP_TIME;
use crate::types::Address;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Why a session of these tests writes nothing.
#[derive(Debug)]
enum Refusal {
    Planned,
    File(durable_file::Error),
    UnknownLayout,
}

impl From<durable_file::Error> for Refusal {
    fn from(error: durable_file::Error) -> Self {
        Self::File(error)
    }
}

impl From<SettingsError> for Refusal {
    fn from(_error: SettingsError) -> Self {
        Self::UnknownLayout
    }
}

/// What `prepare` returns in these tests.
type Prepared = Result<(Writes, usize), Refusal>;

/// When a session is asked to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Never,
    /// When it has looked for a stop this often.
    AtLook(usize),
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

    let stopped = AtomicBool::new(false);
    let looks = AtomicUsize::new(0);
    let is_stopped = || {
        let look = looks.fetch_add(1, Ordering::Relaxed) + 1;
        stop == Stop::AtLook(look) || stopped.load(Ordering::Relaxed)
    };
    let mut steps = Vec::new();
    let mut progress = |step| -> Shown {
        steps.push(step);
        if stop == Stop::At(step) {
            stopped.store(true, Ordering::Relaxed);
        }
        Box::pin(ready(()))
    };
    let attendant = Attendant::new(&is_stopped, &mut progress);
    let work = Work {
        request,
        prepare: Box::new(prepare),
        is_exposed: false,
    };
    let pause = WlanPause::default();
    let finished = read_then_write(&mut radio, identity, work, &pause, attendant).await;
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
    receives(mock);
    mock.expect(b"0M PROGRAM\r", b"0M\r");
}

/// Script that the radio takes the squelch level that it has, so it does not
/// transmit.
fn receives(mock: &mut MockTransport) {
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
}

/// Script that it refuses `change` after this answer to `reading`.
fn refuses(mock: &mut MockTransport, reading: &[u8], change: &[u8]) {
    mock.expect(reading, change);
    for _ in 0..2 {
        mock.expect(change, b"N\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
    }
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
            if mode == DvGatewayMode::Off {
                receives(mock);
            } else {
                refuses(mock, b"SQ 0\r", b"SQ 0,7\r");
                mock.expect(b"VD\r", b"VD 3\r");
                mock.expect(b"VD 3\r", b"VD 3\r");
            }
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
    let ask_while_it_transmits = |mock: &mut MockTransport| {
        ask(mock);
        refuses(mock, b"SQ 0\r", b"SQ 0,7\r");
        refuses(mock, b"VD\r", b"VD 3\r");
        refuses(mock, b"GP\r", b"GP 1,0\r");
    };
    let scripts: [&dyn Fn(&mut MockTransport); 2] = [&ask, &ask_while_it_transmits];
    for (script, look) in scripts.into_iter().zip(1..) {
        let request = reading(&pages);
        let stop = Stop::AtLook(look);
        let (finished, steps) = run("1.02", script, request, write_them(&pages), stop).await?;
        assert!(finished.stopped, "{finished:?}");
        assert!(finished.report.error.is_none(), "{finished:?}");
        assert_eq!(finished.report.exit, SessionExit::NotEntered);
        assert_eq!(steps, []);
    }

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

    // The radio listens, but gives no page. The stop comes when this has asked for
    // the first one twice: the looks before that are one before the entry, one
    // right before it, and one for each request.
    let gives_no_page = |mock: &mut MockTransport| {
        enter(mock);
        for _ in 0..2 {
            mock.expect_hang(&Header::read_request(pages[0].page()));
            mock.expect(&[ACK], &[NAK]);
        }
        leave(mock);
    };
    let request = reading(&pages);
    let stop = Stop::AtLook(5);
    let (finished, steps) = run("1.02", gives_no_page, request, write_them(&pages), stop).await?;
    assert!(finished.stopped, "{finished:?}");
    assert!(finished.report.error.is_none(), "{finished:?}");
    assert_eq!(finished.report.exit, SessionExit::Acknowledged);
    assert_eq!(steps, []);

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

/// The panel could still undo what it writes. The radio stays in programming
/// mode meanwhile, and a stop is heeded.
#[tokio::test(start_paused = true)]
async fn the_clock_of_the_panel_is_waited_for_before_anything_is_saved() -> TestResult {
    let page = |address: u32| Page::new(Address::new(address)?, 256);
    // NTP Auto Correction of PM Off, On until now.
    let changed = page(0x5_1800)?;
    let on: Vec<u8> = (0..=u8::MAX).map(|place| u8::from(place == 7)).collect();
    let change = [PageReplacement::new(changed, &on, &[0; 256])?];
    // The page with the profile in use, and those with the clock of each profile.
    let clocks = (0..6).flat_map(|profile| [0x5_0500, 0x5_1800].map(|it| it + 0x2000 * profile));
    let looked_at = std::iter::once(0x4_F000)
        .chain(clocks)
        .map(page)
        .collect::<Result<Vec<_>, _>>()?;
    // Each has the pages that are read to keep the session alive. The looks before
    // the wait are two for the entry, one for the page and one after it.
    for (stop, kept_alive) in [
        (Stop::Never, 83),
        (Stop::At(SessionStep::AwaitingClock), 0),
        (Stop::AtLook(7), 1),
    ] {
        let is_stopped = stop != Stop::Never;
        let file = NewFile::new();
        let backup = BackupFile {
            path: file.path().to_owned(),
            contents: b"what it held".to_vec(),
        };
        let replacements = change.to_vec();
        let prepare = move |_, _| {
            let writes = Writes {
                backup: Some(backup),
                replacements,
            };
            Ok((writes, 0))
        };
        let script = |mock: &mut MockTransport| {
            enter(mock);
            read_all_of(mock, &change);
            for page in &looked_at {
                let held = if *page == changed { &on } else { &vec![0; 256] };
                read(mock, *page, held);
            }
            let small = regions::SMALLEST_PAGE;
            for _ in 0..kept_alive {
                read(mock, small, &vec![0; small.len()]);
            }
            if !is_stopped {
                read_all_of(mock, &change);
                for page in &change {
                    write(mock, page);
                }
            }
            leave(mock);
        };
        let begun = Instant::now();
        let (finished, steps) = run("1.02", script, reading(&change), prepare, stop).await?;
        assert_eq!(steps.get(1), Some(&SessionStep::AwaitingClock), "{stop:?}");
        assert_eq!(steps.len(), if is_stopped { 2 } else { 4 }, "{steps:?}");
        assert_eq!(finished.stopped, is_stopped, "{finished:?}");
        let has_waited = begun.elapsed() >= CLOCK_SETUP_TIME;
        assert_eq!(has_waited, !is_stopped, "{stop:?}");
        assert_eq!(file.path().exists(), !is_stopped, "{stop:?}");
        assert!(finished.report.error.is_none(), "{finished:?}");
        assert_eq!(finished.report.exit, SessionExit::Acknowledged);
    }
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

/// The connection fails while a thread of the call goes on.
#[tokio::test]
async fn a_thread_that_outlives_the_connection_still_has_an_outcome() -> TestResult {
    let pages = two_pages()?;
    let (go_on, may_go_on) = channel::<()>();
    let prepare = move |_identity, read: Vec<(Page, Vec<u8>)>| {
        let _told = may_go_on.recv();
        Ok((Writes::default(), read.len()))
    };
    let script = |mock: &mut MockTransport| {
        enter(mock);
        read_all_of(mock, &pages);
        mock.expect_eof(&Header::read_request(regions::SMALLEST_PAGE));
    };
    let (mut finished, _steps) = run("1.02", script, reading(&pages), prepare, Stop::Never).await?;
    assert!(
        matches!(finished.report.error, Some(Error::Transport(_))),
        "{finished:?}"
    );
    assert_eq!(finished.prepared, None, "it returns before the thread");
    go_on.send(())?;
    finished.finish_work().await;
    assert_eq!(finished.prepared, Some(2));

    let (go_on, may_go_on) = channel::<()>();
    let path = NewFile::new().path().to_owned();
    let saved = path.clone();
    finished.saving = Some(spawn_blocking(move || {
        let _told = may_go_on.recv();
        Ok(saved)
    }));
    let dropped = timeout(Duration::from_millis(20), finished.finish_saving()).await;
    assert!(dropped.is_err(), "{dropped:?}");
    go_on.send(())?;
    finished.finish_work().await;
    assert_eq!(finished.backup, Some(path));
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
        receives(mock);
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

/// Nothing shows whether the request has arrived.
#[tokio::test(start_paused = true)]
async fn a_radio_that_may_have_entered_programming_mode_has_to_be_turned_off() -> TestResult {
    let pages = two_pages()?;
    let script = |mock: &mut MockTransport| {
        mock.expect(b"GW\r", b"GW 0\r");
        receives(mock);
        mock.expect_eof(b"0M PROGRAM\r");
    };
    let request = reading(&pages);
    let (finished, _steps) = run("1.02", script, request, write_them(&pages), Stop::Never).await?;
    assert!(
        matches!(finished.report.error, Some(Error::Transport(_))),
        "{finished:?}"
    );
    assert_eq!(finished.report.exit, SessionExit::RecoveryRequired);
    assert!(finished.report.exit.needs_power_cycle(), "{finished:?}");
    Ok(())
}

/// The commands that the entry sends first do not put it into programming mode.
#[tokio::test(start_paused = true)]
async fn a_radio_that_does_not_answer_before_the_entry_has_not_entered() -> TestResult {
    let pages = two_pages()?;
    let is_silent = |mock: &mut MockTransport| {
        mock.expect(b"GW\r", b"GW 0\r");
        mock.expect_hang(b"SQ 0\r");
        for _ in 0..3 {
            mock.expect_hang(b"ID\r");
        }
        mock.pend_when_empty();
    };
    let request = reading(&pages);
    let (finished, _steps) =
        run("1.02", is_silent, request, write_them(&pages), Stop::Never).await?;
    assert!(
        matches!(
            finished.report.error,
            Some(Error::Timeout {
                operation: TimeoutOperation::Command(CommandName::Sq),
                ..
            })
        ),
        "{finished:?}"
    );
    assert_eq!(finished.report.exit, SessionExit::NotEntered);

    let is_unplugged = |mock: &mut MockTransport| {
        mock.expect(b"GW\r", b"GW 0\r");
        mock.expect_eof(b"SQ 0\r");
    };
    let request = reading(&pages);
    let (finished, _steps) = run(
        "1.02",
        is_unplugged,
        request,
        write_them(&pages),
        Stop::Never,
    )
    .await?;
    assert!(
        matches!(finished.report.error, Some(Error::Transport(_))),
        "{finished:?}"
    );
    assert_eq!(finished.report.exit, SessionExit::NotEntered);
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
        within: other.region(),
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
