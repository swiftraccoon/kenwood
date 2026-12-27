//! One programming session: read, work out what to write, save and write.
//!
//! [`read_then_write`] does it on a connection that is open and has been
//! identified. [`TmD750`](crate::TmD750) opens and closes the connection, and
//! waits for the radio before and after.

use std::any::Any;
use std::fmt;
use std::future::ready;
use std::path::PathBuf;
use std::pin::Pin;

use kenwood_transport::Transport;
use tokio::task::spawn_blocking;

use super::programming::{McpCompareExchangeReport, McpJournal, McpSession, PageReplacement};
use super::{Identity, Progress, Radio};
use crate::error::{Error, McpError, ProtocolError};
use crate::types::{DvGatewayMode, Page};

#[cfg(test)]
mod tests;

/// How programming mode ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionExit {
    /// It was not entered.
    NotEntered,
    /// The radio left it, and starts again.
    Acknowledged,
    /// The end was sent, but the radio did not take it. Turn the radio off and on.
    NotAcknowledged,
    /// An exchange was not completed, so it is not known whether the radio has left
    /// it. Turn the radio off and on.
    RecoveryRequired,
}

impl SessionExit {
    /// Whether the radio may still be in programming mode, where it answers
    /// nothing until it is turned off and on.
    #[must_use]
    pub const fn needs_power_cycle(self) -> bool {
        matches!(self, Self::NotAcknowledged | Self::RecoveryRequired)
    }

    /// How a session ended that [`Radio::enter_mcp`] did not begin because of
    /// `error`.
    ///
    /// After [`McpError::EntryIgnored`] and [`ProtocolError::EntryReply`] the radio
    /// goes on taking commands: [`Self::NotEntered`]. After any other error it may
    /// be in programming mode: [`Self::RecoveryRequired`].
    #[must_use]
    pub const fn after_failed_entry(error: &Error) -> Self {
        match error {
            Error::Mcp(McpError::EntryIgnored)
            | Error::Protocol(ProtocolError::EntryReply { .. }) => Self::NotEntered,
            _ => Self::RecoveryRequired,
        }
    }
}

/// How far a programming session came.
#[derive(Debug)]
#[non_exhaustive]
pub struct SessionReport {
    /// The radio.
    pub identity: Identity,
    /// Its DV Gateway Mode before programming mode.
    pub gateway: Option<DvGatewayMode>,
    /// How programming mode ended.
    pub exit: SessionExit,
    /// The pages that were written.
    pub journal: McpJournal,
    /// Which pages were written and which were only compared, when all of them were
    /// done.
    pub compare_exchange: Option<McpCompareExchangeReport>,
    /// What cut the session off.
    pub error: Option<Error>,
    /// Why programming mode was not left properly, beside [`Self::error`].
    pub exit_error: Option<Error>,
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

/// Whether a session may write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// It only reads, from any TM-D750.
    Read,
    /// It needs one of [`WRITE_TARGETS`](super::WRITE_TARGETS).
    Write,
}

/// Names pages, given those that were read first.
type NamesPages = dyn FnOnce(&[(Page, Vec<u8>)]) -> Vec<Page> + Send;

/// Pages that a session can name only when it has read others.
pub(crate) struct Further {
    /// How many there are.
    pub(crate) count: usize,
    pub(crate) pages: Box<NamesPages>,
}

/// What a session reads, and whether it may write.
pub(crate) struct Request {
    pub(crate) access: Access,
    pub(crate) pages: Vec<Page>,
    /// What it reads after `pages`.
    pub(crate) further: Option<Further>,
}

impl Request {
    /// A session that reads `pages`.
    pub(crate) const fn new(access: Access, pages: Vec<Page>) -> Self {
        Self {
            access,
            pages,
            further: None,
        }
    }
}

/// A file that does not exist yet, with what the radio holds.
pub(crate) struct BackupFile {
    pub(crate) path: PathBuf,
    pub(crate) contents: Vec<u8>,
}

/// What a session writes.
#[derive(Default)]
pub(crate) struct Writes {
    /// The file to save before the first page is written.
    pub(crate) backup: Option<BackupFile>,
    pub(crate) replacements: Vec<PageReplacement>,
}

/// Is done when a step was shown.
pub(crate) type Shown = Pin<Box<dyn Future<Output = ()> + Send>>;

/// What a session has to do with its program meanwhile.
pub(crate) struct Attendant<'a> {
    /// Whether the session is to stop before it writes.
    pub(crate) stopped: &'a (dyn Fn() -> bool + Sync),
    /// What shows each step. The session goes on after that, and keeps the radio in
    /// programming mode meanwhile.
    pub(crate) progress: &'a mut (dyn FnMut(SessionStep) -> Shown + Send),
}

/// How a session went.
#[derive(Debug)]
pub(crate) struct Finished<R, E> {
    pub(crate) report: SessionReport,
    /// What `prepare` returned with the [`Writes`].
    pub(crate) prepared: Option<R>,
    /// The pages that were to be written.
    pub(crate) replacements: Vec<PageReplacement>,
    /// The file that was saved.
    pub(crate) backup: Option<PathBuf>,
    /// Why nothing was to be written, or the file was not saved; the session was
    /// left as if it had only read.
    pub(crate) refusal: Option<E>,
    /// Whether it was stopped before it wrote anything.
    pub(crate) stopped: bool,
    /// What `prepare` panicked with. The session was left as after a refusal.
    pub(crate) panic: Option<Box<dyn Any + Send>>,
}

impl<R, E> Finished<R, E> {
    fn new(identity: Identity) -> Self {
        Self {
            report: SessionReport {
                identity,
                gateway: None,
                exit: SessionExit::NotEntered,
                journal: McpJournal::default(),
                compare_exchange: None,
                error: None,
                exit_error: None,
            },
            prepared: None,
            replacements: Vec::new(),
            backup: None,
            refusal: None,
            stopped: false,
            panic: None,
        }
    }

    /// The pages that may hold their old or their new bytes: the write was not
    /// confirmed.
    pub(crate) fn uncertain(&self) -> Vec<PageReplacement> {
        let journal = &self.report.journal;
        let is_uncertain = |page: &PageReplacement| {
            journal.possibly_written.contains(&page.page())
                && !journal.verified.contains(&page.page())
        };
        let written = self.replacements.iter();
        written.filter(|page| is_uncertain(page)).cloned().collect()
    }

    /// Whether the session was asked to stop, which this then remembers.
    fn stops(&mut self, attendant: &Attendant<'_>) -> bool {
        self.stopped = (attendant.stopped)();
        self.stopped
    }
}

/// Read pages, and write what `prepare` makes of them, in one programming
/// session on `radio`, which is `identity`.
///
/// `prepare` gets the radio and all pages before anything is written. It may
/// refuse, or return no replacement. It runs on a thread of its own, however
/// long it takes, while the radio is kept in programming mode. Its file is on
/// the disk before the first page is written.
///
/// The session can be stopped at every page that is read, when `prepare` has
/// returned, and once more before the first page is written. Then all of them
/// are written. Programming mode is left in every case, unless an exchange was
/// not completed. Drop the future only after it has ended: the radio would stay
/// in programming mode.
pub(crate) async fn read_then_write<T, R, E>(
    radio: &mut Radio<T>,
    identity: Identity,
    request: Request,
    prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, R), E> + Send + 'static,
    mut attendant: Attendant<'_>,
) -> Finished<R, E>
where
    T: Transport,
    R: Send + 'static,
    E: From<durable_file::Error> + Send + 'static,
{
    let mut finished = Finished::new(identity);
    let transferred = transfer(radio, request, prepare, &mut attendant, &mut finished).await;
    finished.report.error = transferred.err();
    finished
}

/// Check the radio, and exchange the pages in programming mode.
async fn transfer<T, R, E>(
    radio: &mut Radio<T>,
    request: Request,
    prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, R), E> + Send + 'static,
    attendant: &mut Attendant<'_>,
    finished: &mut Finished<R, E>,
) -> Result<(), Error>
where
    T: Transport,
    R: Send + 'static,
    E: From<durable_file::Error> + Send + 'static,
{
    let identity = finished.report.identity.clone();
    if request.access == Access::Write && !identity.is_write_target() {
        return Err(Error::UnsupportedWriteTarget { actual: identity });
    }
    finished.report.gateway = Some(radio.get_dv_gateway_mode().await?);
    if finished.stops(attendant) {
        return Ok(());
    }
    finished.report.exit = SessionExit::RecoveryRequired;
    let mut mcp = radio.enter_mcp().await.inspect_err(|error| {
        finished.report.exit = SessionExit::after_failed_entry(error);
    })?;
    let exchanged = exchange(&mut mcp, request, prepare, attendant, finished).await;
    leave(mcp, &mut finished.report).await;
    exchanged
}

/// Read the pages, prepare, save and write.
async fn exchange<T, R, E>(
    mcp: &mut McpSession<'_, T>,
    request: Request,
    prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, R), E> + Send + 'static,
    attendant: &mut Attendant<'_>,
    finished: &mut Finished<R, E>,
) -> Result<(), Error>
where
    T: Transport,
    R: Send + 'static,
    E: From<durable_file::Error> + Send + 'static,
{
    let Some(read) = read_all(mcp, request, attendant, finished).await? else {
        return Ok(());
    };
    let identity = finished.report.identity.clone();
    let (prepared, alive) = mcp
        .keep_alive_while(spawn_blocking(move || prepare(identity, read)))
        .await;
    let writes = match prepared {
        Ok(Ok((writes, prepared))) => {
            finished.prepared = Some(prepared);
            writes
        }
        Ok(Err(refusal)) => {
            finished.refusal = Some(refusal);
            return alive;
        }
        Err(failure) => {
            finished.panic = Some(failure.into_panic());
            return alive;
        }
    };
    alive?;
    if finished.stops(attendant) {
        return Ok(());
    }
    finished.replacements = writes.replacements;
    if let Some(file) = writes.backup {
        save(mcp, file, attendant, finished).await?;
        if finished.backup.is_none() {
            return Ok(());
        }
    }
    if finished.replacements.is_empty() || finished.stops(attendant) {
        return Ok(());
    }
    let written = mcp
        .compare_exchange_pages(
            &finished.replacements,
            |_replacement| ready(Ok(())),
            |done| (attendant.progress)(SessionStep::Writing(done)),
        )
        .await?;
    finished.report.compare_exchange = Some(written);
    Ok(())
}

/// Read the pages of `request`, or `None` when the session was stopped.
async fn read_all<T: Transport, R, E>(
    mcp: &mut McpSession<'_, T>,
    request: Request,
    attendant: &mut Attendant<'_>,
    finished: &mut Finished<R, E>,
) -> Result<Option<Vec<(Page, Vec<u8>)>>, Error> {
    let Request {
        mut pages,
        mut further,
        ..
    } = request;
    let first = pages.len();
    let total = first + further.as_ref().map_or(0, |further| further.count);
    let mut read = Vec::with_capacity(total);
    while let Some(page) = pages.get(read.len()).copied() {
        if finished.stops(attendant) {
            return Ok(None);
        }
        read.push((page, mcp.read_page(page).await?));
        let done = read.len();
        show(
            mcp,
            attendant,
            SessionStep::Reading(Progress { done, total }),
        )
        .await?;
        if done == first
            && let Some(further) = further.take()
        {
            pages.extend((further.pages)(&read));
        }
    }
    Ok((!finished.stops(attendant)).then_some(read))
}

/// Show `step`, however long that takes.
async fn show<T: Transport>(
    mcp: &mut McpSession<'_, T>,
    attendant: &mut Attendant<'_>,
    step: SessionStep,
) -> Result<(), Error> {
    let ((), alive) = mcp.keep_alive_while((attendant.progress)(step)).await;
    alive
}

/// Save `file`, whose path `finished` then has, or why it was not saved.
async fn save<T: Transport, R, E: From<durable_file::Error>>(
    mcp: &mut McpSession<'_, T>,
    file: BackupFile,
    attendant: &mut Attendant<'_>,
    finished: &mut Finished<R, E>,
) -> Result<(), Error> {
    show(mcp, attendant, SessionStep::SavingBackup).await?;
    let save = move || {
        let BackupFile { path, contents } = file;
        durable_file::create_new(&path, contents, durable_file::Access::Private).map(|()| path)
    };
    let (saved, alive) = mcp.keep_alive_while(spawn_blocking(save)).await;
    match saved {
        Ok(Ok(path)) => finished.backup = Some(path),
        Ok(Err(error)) => finished.refusal = Some(error.into()),
        Err(failure) => finished.panic = Some(failure.into_panic()),
    }
    alive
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
