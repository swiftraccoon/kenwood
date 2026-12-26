//! A whole programming session in one call.
//!
//! [`write_pages`] writes pages, and [`backup`] reads the settings, channels
//! and lists. Both wait until the port is steady, open it, check that the radio
//! is the expected one, do their work in programming mode, close the port, and
//! wait until the radio answers again. To write, DV Gateway Mode (Menu 650) has
//! to be off.
//!
//! ```rust,no_run
//! use std::sync::atomic::AtomicBool;
//!
//! use kenwood_tmd750::radio::readiness::SystemControlHost;
//! use kenwood_tmd750::radio::session;
//! use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate};
//! use kenwood_tmd750::{Identity, PageReplacement};
//!
//! async fn write(port: &SerialCandidate, radio: &Identity, pages: &[PageReplacement]) -> bool {
//!     let mut host = SystemControlHost::new();
//!     let stop = AtomicBool::new(false);
//!     let mut journal = |page: &PageReplacement| {
//!         println!("writing the page at {}", page.page().address().as_u32());
//!         Ok(())
//!     };
//!     let baud = DEFAULT_BAUD;
//!     session::write_pages(&mut host, port, baud, radio, pages, &mut journal, &stop)
//!         .await
//!         .succeeded()
//! }
//! ```
//!
//! The report says how far the session came. Nothing is tried again, and
//! nothing that was written is taken back.
//!
//! To change settings, use [`UsbRadio`](crate::UsbRadio), which also saves a
//! backup.

use std::fmt;
use std::io;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use kenwood_transport::Transport;

use super::backup::McpBackupReport;
use super::programming::{McpCompareExchangeReport, McpJournal, McpSession, PageReplacement};
use super::readiness::{
    CloseFailure, ControlHost, ControlStage, ReadinessReport, SettleReport, await_settled,
    verify_readiness,
};
use super::{Identity, Progress, Radio};
use crate::error::{Error, McpError};
use crate::transport::{SerialCandidate, UsbRole};
use crate::types::{DvGatewayMode, Page};

#[cfg(test)]
mod tests;

/// Where a program keeps the old bytes of each page before it is written.
///
/// A closure with one [`PageReplacement`] is one. The radio waits meanwhile,
/// and gives up after [`SESSION_IDLE_LIMIT`](super::SESSION_IDLE_LIMIT), so
/// return well before that.
pub trait WriteJournal {
    /// Keep `replacement`, which is written next. To be of use after a power
    /// failure, the record has to be on the disk when this returns.
    ///
    /// # Errors
    ///
    /// After an error this page and the later ones are not written.
    fn before_write(&mut self, replacement: &PageReplacement) -> io::Result<()>;
}

impl<F: FnMut(&PageReplacement) -> io::Result<()>> WriteJournal for F {
    fn before_write(&mut self, replacement: &PageReplacement) -> io::Result<()> {
        self(replacement)
    }
}

/// How programming mode ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionExit {
    /// It was not entered.
    NotEntered,
    /// The radio left it, and starts again.
    Acknowledged,
    /// The end was sent, but the radio did not take it. Turn the radio off and on.
    NotAcknowledged,
    /// An exchange was not completed, so the end was not sent. Turn the radio off
    /// and on.
    RecoveryRequired,
}

impl SessionExit {
    /// How a session ended that [`Radio::enter_mcp`] did not begin because of
    /// `error`.
    ///
    /// After [`McpError::EntryIgnored`] the radio goes on taking commands:
    /// [`Self::NotEntered`]. After any other error it may be in programming mode:
    /// [`Self::RecoveryRequired`].
    #[must_use]
    pub const fn after_failed_entry(error: &Error) -> Self {
        match error {
            Error::Mcp(McpError::EntryIgnored) => Self::NotEntered,
            _ => Self::RecoveryRequired,
        }
    }
}

/// How far a programming session came.
#[derive(Debug)]
#[non_exhaustive]
pub struct SessionReport {
    /// The wait until the port was steady, which only the panel's USB port needs.
    pub settle: SettleReport,
    /// Whether the caller stopped it before anything was written. [`backup`] sets
    /// this only when it was stopped before the port was opened.
    pub cancelled: bool,
    /// The radio that answered.
    pub identity: Option<Identity>,
    /// Its DV Gateway Mode before programming mode, which [`backup`] does not ask
    /// for.
    pub gateway: Option<DvGatewayMode>,
    /// How programming mode ended.
    pub exit: SessionExit,
    /// The pages that were written.
    pub journal: McpJournal,
    /// Which pages were written and which were only compared, when all of them were
    /// done.
    pub compare_exchange: Option<McpCompareExchangeReport>,
    /// What stopped the session.
    pub error: Option<Error>,
    /// Why programming mode was not left properly, beside [`Self::error`].
    pub exit_error: Option<Error>,
    /// Whether the port was closed properly, if it was opened.
    pub close: Option<Result<(), CloseFailure>>,
    /// The wait until the radio answered again, after a session that ended
    /// properly.
    pub readiness: Option<ReadinessReport>,
}

impl SessionReport {
    fn new(settle: SettleReport) -> Self {
        Self {
            settle,
            cancelled: false,
            identity: None,
            gateway: None,
            exit: SessionExit::NotEntered,
            journal: McpJournal::default(),
            compare_exchange: None,
            error: None,
            exit_error: None,
            close: None,
            readiness: None,
        }
    }

    /// Whether nothing failed, and the radio answered again after the session.
    ///
    /// This can also be so when the caller stopped the session early.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.error.is_none()
            && self.exit_error.is_none()
            && self.exit == SessionExit::Acknowledged
            && matches!(self.close, Some(Ok(())))
            && self
                .readiness
                .as_ref()
                .is_some_and(ReadinessReport::succeeded)
    }
}

/// What [`backup`] has read, and how the session went.
#[derive(Debug)]
#[non_exhaustive]
pub struct BackupSession {
    /// How the session went. What failed while pages were read is in
    /// [`McpBackupReport::outcome`] instead.
    pub session: SessionReport,
    /// The backup, if the port was opened.
    pub backup: Option<McpBackupReport>,
}

impl BackupSession {
    /// Whether the backup is complete, and the radio answered again after the
    /// session.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.session.succeeded()
            && self
                .backup
                .as_ref()
                .is_some_and(McpBackupReport::has_complete_configuration)
    }
}

/// Write `replacements` in one programming session.
///
/// `identity` is the radio that they were worked out for; another one is
/// refused. Pages that would not change are only compared. `journal` is called
/// before each page that is written.
///
/// Set `cancelled` to stop it before programming mode is entered. After that it
/// runs to its end. Await it to its end: when the future is dropped halfway,
/// the radio may have to be turned off and on.
pub async fn write_pages<C: ControlHost>(
    host: &mut C,
    endpoint: &SerialCandidate,
    baud: NonZeroU32,
    identity: &Identity,
    replacements: &[PageReplacement],
    journal: &mut impl WriteJournal,
    cancelled: &AtomicBool,
) -> SessionReport {
    let (opened, mut report) = open(host, endpoint, baud, cancelled).await;
    let Some(mut radio) = opened else {
        return report;
    };
    if let Err(error) = program(
        &mut radio,
        identity,
        replacements,
        journal,
        cancelled,
        &mut report,
    )
    .await
    {
        report.error = Some(error);
    }
    finish(
        host,
        radio,
        endpoint,
        baud,
        identity,
        Some(DvGatewayMode::Off),
        &mut report,
    )
    .await;
    report
}

/// Read the settings, channels and lists in one programming session, as
/// [`Radio::backup_mcp_until_exit`] does.
///
/// `identity` is the radio that is expected; another one is refused. Set
/// `cancelled` to stop it between two pages. Programming mode is then left
/// properly, and this waits until the radio answers. Await it to its end, as
/// [`write_pages`].
pub async fn backup<C: ControlHost>(
    host: &mut C,
    endpoint: &SerialCandidate,
    baud: NonZeroU32,
    identity: &Identity,
    cancelled: &AtomicBool,
) -> BackupSession {
    let (opened, mut report) = open(host, endpoint, baud, cancelled).await;
    let Some(mut radio) = opened else {
        return BackupSession {
            session: report,
            backup: None,
        };
    };
    let captured = radio
        .backup_mcp_of_until_exit(
            identity,
            || cancelled.load(Ordering::Relaxed),
            |_progress| async {},
        )
        .await;
    report.identity.clone_from(&captured.identity);
    report.exit = captured.exit;
    if let Some(actual) = report
        .identity
        .clone()
        .filter(|reported| reported != identity)
    {
        report.error = Some(Error::IdentityMismatch {
            expected: identity.clone(),
            actual,
        });
    }
    finish(host, radio, endpoint, baud, identity, None, &mut report).await;
    BackupSession {
        session: report,
        backup: Some(captured),
    }
}

/// Check the radio, and write the pages in programming mode.
async fn program<T: Transport>(
    radio: &mut Radio<T>,
    identity: &Identity,
    replacements: &[PageReplacement],
    journal: &mut impl WriteJournal,
    cancelled: &AtomicBool,
    report: &mut SessionReport,
) -> Result<(), Error> {
    let actual = radio.identify().await?;
    report.identity = Some(actual.clone());
    if &actual != identity {
        return Err(Error::IdentityMismatch {
            expected: identity.clone(),
            actual,
        });
    }
    let gateway = radio.get_dv_gateway_mode().await?;
    report.gateway = Some(gateway);
    if gateway != DvGatewayMode::Off {
        return Err(Error::GatewayNotOff { observed: gateway });
    }
    if cancelled.load(Ordering::Relaxed) {
        report.cancelled = true;
        return Ok(());
    }
    report.exit = SessionExit::RecoveryRequired;
    let mut session = radio
        .enter_mcp()
        .await
        .inspect_err(|error| report.exit = SessionExit::after_failed_entry(error))?;
    let outcome = session
        .compare_exchange_pages(
            replacements,
            |replacement| std::future::ready(journal.before_write(replacement)),
            |_progress| async {},
        )
        .await;
    leave(session, report).await;
    report.compare_exchange = Some(outcome?);
    Ok(())
}

/// Wait until the port is steady, and open it. Without a radio, the report has
/// the reason.
async fn open<C: ControlHost>(
    host: &mut C,
    endpoint: &SerialCandidate,
    baud: NonZeroU32,
    cancelled: &AtomicBool,
) -> (Option<Radio<C::Connection>>, SessionReport) {
    host.stage(ControlStage::Programming);
    let settle = await_settled(host, endpoint, cancelled).await;
    let mut report = SessionReport::new(settle);
    report.cancelled = cancelled.load(Ordering::Relaxed);
    if report.cancelled || !report.settle.settled() {
        return (None, report);
    }
    match host.open(endpoint, baud) {
        Ok(connection) => (Some(Radio::new(connection)), report),
        Err(error) => {
            report.error = Some(error.into());
            (None, report)
        }
    }
}

/// Keep which pages were written, and leave programming mode if the last
/// exchange was completed.
async fn leave<T: Transport>(session: McpSession<'_, T>, report: &mut SessionReport) {
    report.journal = session.journal().clone();
    if session.is_ready() {
        report.exit = SessionExit::NotAcknowledged;
        match session.exit().await {
            Ok(()) => report.exit = SessionExit::Acknowledged,
            Err(error) => report.exit_error = Some(error),
        }
    }
}

/// How far a session has come, for a display of its progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionStep {
    /// Waiting until the panel's USB port has stayed for
    /// [`SETTLE_QUIET`](super::readiness::SETTLE_QUIET).
    Settling,
    /// Reading the memory of the radio.
    Reading(Progress),
    /// Saving the backup file.
    SavingBackup,
    /// Writing the changed parts of the memory, and reading them back.
    Writing(Progress),
    /// Waiting until the radio, which starts again after programming mode, answers.
    Restarting,
}

impl fmt::Display for SessionStep {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Settling => formatter.write_str("waiting until the port is steady"),
            Self::Reading(Progress { done, total }) => {
                write!(formatter, "reading {done} of {total}")
            }
            Self::SavingBackup => formatter.write_str("saving the backup"),
            Self::Writing(Progress { done, total }) => {
                write!(formatter, "writing {done} of {total}")
            }
            Self::Restarting => formatter.write_str("waiting for the radio to start again"),
        }
    }
}

/// What gets each step of a session.
pub(crate) type Observer<'a> = &'a mut (dyn FnMut(SessionStep) + Send);

/// Whether a [`read_then_write`] session may write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// It only reads, from any TM-D750 in any DV Gateway Mode.
    Read,
    /// It needs one of [`WRITE_TARGETS`](super::WRITE_TARGETS) with DV Gateway Mode
    /// off.
    Write,
}

/// Names pages, given those that were read first.
type NamesPages<'a> = dyn Fn(&[(Page, Vec<u8>)]) -> Vec<Page> + Sync + 'a;

/// Pages that a session can name only when it has read others.
#[derive(Clone, Copy)]
pub(crate) struct Further<'a> {
    /// How many there are.
    pub(crate) count: usize,
    pub(crate) pages: &'a NamesPages<'a>,
}

impl Further<'_> {
    pub(crate) const NONE: Self = Self {
        count: 0,
        pages: &|_read| Vec::new(),
    };
}

/// Where a [`read_then_write`] session runs and what it reads.
#[derive(Clone, Copy)]
pub(crate) struct Session<'a> {
    pub(crate) endpoint: &'a SerialCandidate,
    pub(crate) baud: NonZeroU32,
    pub(crate) access: Access,
    pub(crate) pages: &'a [Page],
    /// What it reads after `pages`.
    pub(crate) further: Further<'a>,
    pub(crate) cancelled: &'a AtomicBool,
}

impl Session<'_> {
    /// Whether the session was cancelled, which `report` then says.
    fn is_cancelled(&self, report: &mut SessionReport) -> bool {
        report.cancelled = self.cancelled.load(Ordering::Relaxed);
        report.cancelled
    }
}

/// A file that does not exist yet, with what the radio holds.
pub(crate) struct BackupFile {
    pub(crate) path: PathBuf,
    pub(crate) contents: Vec<u8>,
}

/// What a [`read_then_write`] session writes.
pub(crate) struct Writes {
    /// The file to save before the first page is written.
    pub(crate) backup: Option<BackupFile>,
    pub(crate) replacements: Vec<PageReplacement>,
    /// Whether the endpoint answers commands again afterwards.
    pub(crate) returns: bool,
}

/// How a [`read_then_write`] session went.
#[derive(Debug)]
pub(crate) struct Finished<R, E> {
    pub(crate) report: SessionReport,
    /// What the session's `prepare` returned with the [`Writes`].
    pub(crate) prepared: Option<R>,
    /// The file that was saved.
    pub(crate) backup: Option<PathBuf>,
    /// Why nothing was to be written, or the file was not saved; the session was
    /// left as if it had only read.
    pub(crate) refusal: Option<E>,
    /// Whether the endpoint was not expected back, so that no readiness check
    /// ran.
    pub(crate) gone: bool,
}

/// Read pages, and write what `prepare` makes of them, in one programming
/// session.
///
/// The steps before and after are those of [`write_pages`]. `prepare` gets the
/// radio and all pages before anything is written. It may refuse, or return no
/// replacement. It runs on a thread of its own, however long it takes, while
/// the radio is kept in programming mode. Its file is on the disk before the
/// first page is written.
///
/// The session can be stopped at every page that is read, and once more before
/// the first is written. Afterwards the radio has to report the identity and
/// the DV Gateway Mode that it had before.
pub(crate) async fn read_then_write<C, R, E>(
    host: &mut C,
    session: Session<'_>,
    prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, R), E> + Send + 'static,
    progress: Observer<'_>,
) -> Finished<R, E>
where
    C: ControlHost,
    R: Send + 'static,
    E: From<durable_file::Error> + Send + 'static,
{
    let Session {
        endpoint,
        baud,
        cancelled,
        ..
    } = session;
    if endpoint.usb_role() == Some(UsbRole::OperationPanel) {
        progress(SessionStep::Settling);
    }
    let (opened, report) = open(host, endpoint, baud, cancelled).await;
    let mut finished = Finished {
        report,
        prepared: None,
        backup: None,
        refusal: None,
        gone: false,
    };
    let Some(mut radio) = opened else {
        return finished;
    };
    if let Err(error) = transfer(&mut radio, session, prepare, progress, &mut finished).await {
        finished.report.error = Some(error);
    }
    let report = &mut finished.report;
    let identity = report.identity.clone();
    match identity.filter(|_| report.exit == SessionExit::Acknowledged && !finished.gone) {
        Some(identity) => {
            progress(SessionStep::Restarting);
            let gateway = report.gateway;
            finish(host, radio, endpoint, baud, &identity, gateway, report).await;
        }
        None => report.close = Some(host.close(radio.into_transport()).await),
    }
    finished
}

/// Check the radio, and exchange the pages in programming mode.
async fn transfer<T, R, E>(
    radio: &mut Radio<T>,
    session: Session<'_>,
    prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, R), E> + Send + 'static,
    progress: Observer<'_>,
    finished: &mut Finished<R, E>,
) -> Result<(), Error>
where
    T: Transport,
    R: Send + 'static,
    E: From<durable_file::Error> + Send + 'static,
{
    let identity = radio.identify_or_end_kiss().await?;
    finished.report.identity = Some(identity.clone());
    if session.access == Access::Write && !identity.is_write_target() {
        return Err(Error::UnsupportedWriteTarget { actual: identity });
    }
    let gateway = radio.get_dv_gateway_mode().await?;
    finished.report.gateway = Some(gateway);
    if session.access == Access::Write && gateway != DvGatewayMode::Off {
        return Err(Error::GatewayNotOff { observed: gateway });
    }
    if session.is_cancelled(&mut finished.report) {
        return Ok(());
    }
    finished.report.exit = SessionExit::RecoveryRequired;
    let mut mcp = radio.enter_mcp().await.inspect_err(|error| {
        finished.report.exit = SessionExit::after_failed_entry(error);
    })?;
    let exchanged = exchange(&mut mcp, identity, session, prepare, progress, finished).await;
    leave(mcp, &mut finished.report).await;
    exchanged
}

/// Read the pages, prepare, save and write.
async fn exchange<T, R, E>(
    mcp: &mut McpSession<'_, T>,
    identity: Identity,
    session: Session<'_>,
    prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, R), E> + Send + 'static,
    progress: Observer<'_>,
    finished: &mut Finished<R, E>,
) -> Result<(), Error>
where
    T: Transport,
    R: Send + 'static,
    E: From<durable_file::Error> + Send + 'static,
{
    let total = session.pages.len() + session.further.count;
    let mut pages = session.pages.to_vec();
    let mut read = Vec::with_capacity(total);
    while let Some(page) = pages.get(read.len()).copied() {
        if session.is_cancelled(&mut finished.report) {
            return Ok(());
        }
        read.push((page, mcp.read_page(page).await?));
        progress(SessionStep::Reading(Progress {
            done: read.len(),
            total,
        }));
        if read.len() == session.pages.len() {
            pages.extend((session.further.pages)(&read));
        }
    }
    if session.is_cancelled(&mut finished.report) {
        return Ok(());
    }
    let (prepared, alive) = mcp
        .keep_alive_while(on_another_thread(move || prepare(identity, read)))
        .await;
    let writes = match prepared {
        Ok((writes, prepared)) => {
            finished.prepared = Some(prepared);
            writes
        }
        Err(refusal) => {
            finished.refusal = Some(refusal);
            return alive;
        }
    };
    alive?;
    if let Some(BackupFile { path, contents }) = writes.backup {
        progress(SessionStep::SavingBackup);
        let save = move || {
            let access = durable_file::Access::Private;
            durable_file::create_new(&path, contents, access).map(|()| path)
        };
        let (saved, alive) = mcp.keep_alive_while(on_another_thread(save)).await;
        match saved {
            Ok(path) => finished.backup = Some(path),
            Err(error) => {
                finished.refusal = Some(error.into());
                return alive;
            }
        }
        alive?;
    }
    if writes.replacements.is_empty() || session.is_cancelled(&mut finished.report) {
        return Ok(());
    }
    let written = mcp
        .compare_exchange_pages(
            &writes.replacements,
            |_replacement| async { Ok(()) },
            |done| {
                progress(SessionStep::Writing(done));
                std::future::ready(())
            },
        )
        .await?;
    finished.report.compare_exchange = Some(written);
    finished.gone = !writes.returns;
    Ok(())
}

/// Run `work` without keeping this thread from its other tasks.
async fn on_another_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure.into_panic()))
}

/// Close the port and, if programming mode ended properly, wait until the radio
/// answers again.
async fn finish<C: ControlHost>(
    host: &mut C,
    radio: Radio<C::Connection>,
    endpoint: &SerialCandidate,
    baud: NonZeroU32,
    identity: &Identity,
    gateway: Option<DvGatewayMode>,
    report: &mut SessionReport,
) {
    let closed = host.close(radio.into_transport()).await;
    let released = closed.is_ok();
    report.close = Some(closed);
    if released && report.exit == SessionExit::Acknowledged {
        host.stage(ControlStage::ReadinessAfterProgramming);
        let finish = AtomicBool::new(false);
        report.readiness =
            Some(verify_readiness(host, endpoint, baud, identity, gateway, &finish).await);
    }
}
