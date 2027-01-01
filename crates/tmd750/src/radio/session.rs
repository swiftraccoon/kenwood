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
use tokio::task::{JoinHandle, spawn_blocking};

use super::programming::{McpCompareExchangeReport, McpJournal, McpSession, PageReplacement};
use super::{Identity, Progress, Radio};
use crate::error::Error;
use crate::protocol::mcp::regions;
use crate::settings::SettingsError;
use crate::types::{DvGatewayMode, Page, Profile, Region};

use wlan::{WlanPause, see_to_wlan};

#[cfg(test)]
mod tests;
pub(crate) mod wlan;

/// How programming mode ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionExit {
    /// It was not entered.
    NotEntered,
    /// The radio left it, and starts again.
    ///
    /// The radio disconnects then. So a connection that fails or falls silent as
    /// soon as the end was sent counts as this, too. When that has another cause,
    /// such as a cable that is pulled in that moment, the radio can still be in
    /// programming mode, unless it has confirmed the end at another port.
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
    /// The pages that were written. That of WLAN, which a long session [turns off
    /// and on](crate::tm_d750#wlan), is left out once the radio has confirmed it.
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
    /// Turning WLAN off [for a longer session](crate::tm_d750#wlan), which turns it
    /// on again.
    TurningWlanOff,
    /// Reading the memory of the radio.
    Reading(Progress),
    /// Waiting until the operation panel has set up its clock, which could
    /// [undo a change](super::programming#what-the-panel-stores-by-itself) of the
    /// time zone or of NTP Auto Correction.
    AwaitingClock,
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
            Self::TurningWlanOff => {
                formatter.write_str("turning WLAN off until the next programming session")
            }
            Self::Reading(Progress { done, total }) => {
                write!(formatter, "reading {done} of {total}")
            }
            Self::AwaitingClock => {
                formatter.write_str("waiting until the panel has set up its clock")
            }
            Self::SavingBackup => formatter.write_str("saving the backup"),
            Self::Writing(Progress { done, total }) => {
                write!(formatter, "writing {done} of {total}")
            }
            Self::Restarting => formatter.write_str("waiting for the radio to start again"),
        }
    }
}

/// Whether a session may write. One that may needs a radio of
/// [`WRITE_TARGETS`](super::WRITE_TARGETS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// It only reads, from any TM-D750.
    Read,
    /// It writes.
    Write,
    /// It turns WLAN off, and writes nothing else.
    WlanOff,
}

/// Names pages, given those that were read first.
type NamesPages = dyn FnOnce(&[(Page, Vec<u8>)]) -> Vec<Page> + Send;

/// Pages that a session can name only when it has read others.
pub(crate) struct Further {
    /// How many there are.
    pub(crate) count: usize,
    /// Where they can be.
    pub(crate) within: Region,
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

    /// Whether it can read from a start-up picture. The operation panel keeps
    /// those, and not the main unit.
    fn reads_a_picture(&self) -> bool {
        let pictures = regions::STARTUP_BITMAP;
        let further = self.further.as_ref();
        further.is_some_and(|further| further.within.overlaps(pictures))
            || self
                .pages
                .iter()
                .any(|page| pictures.contains(page.address()))
    }
}

/// A file that does not exist yet, with what the radio holds.
pub(crate) struct BackupFile {
    pub(crate) path: PathBuf,
    pub(crate) contents: Vec<u8>,
}

/// Without the contents, which can hold a password.
impl fmt::Debug for BackupFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BackupFile")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// What a session writes.
#[derive(Debug, Default)]
pub(crate) struct Writes {
    /// The file to save before the first page is written.
    pub(crate) backup: Option<BackupFile>,
    pub(crate) replacements: Vec<PageReplacement>,
}

/// Makes of the pages that a session has read what it writes, and what its call
/// returns.
type Prepare<R, E> = dyn FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, R), E> + Send;

/// What a session is to do.
pub(crate) struct Work<R, E> {
    pub(crate) request: Request,
    pub(crate) prepare: Box<Prepare<R, E>>,
    /// Whether a crash of the operation panel would harm it if it takes long, so
    /// that WLAN has to be [off for it](wlan) then.
    pub(crate) is_exposed: bool,
}

/// Without `prepare`, which is a function.
impl<R, E> fmt::Debug for Work<R, E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Work")
            .field("access", &self.request.access)
            .field("is_exposed", &self.is_exposed)
            .finish_non_exhaustive()
    }
}

/// Is done when a step was shown. When it is dropped, the step is still shown.
pub(crate) type Shown = Pin<Box<dyn Future<Output = ()> + Send>>;

/// What a session has to do with its program meanwhile.
pub(crate) struct Attendant<'a> {
    stopped: &'a (dyn Fn() -> bool + Sync),
    progress: &'a mut (dyn FnMut(SessionStep) -> Shown + Send),
    /// Whether the session knows that WLAN was off when it began, and so can take
    /// as long as it likes.
    can_wait: bool,
}

impl<'a> Attendant<'a> {
    /// `stopped` says whether the session is to stop before it writes. `progress`
    /// shows each step after the one before.
    pub(crate) fn new(
        stopped: &'a (dyn Fn() -> bool + Sync),
        progress: &'a mut (dyn FnMut(SessionStep) -> Shown + Send),
    ) -> Self {
        Self {
            stopped,
            progress,
            can_wait: false,
        }
    }

    /// Show `step`. The session goes on when the returned future is done, and keeps
    /// the radio in programming mode meanwhile. As long as WLAN may be on, that is
    /// at once: the operation panel [can crash](wlan) if the session takes longer.
    fn show(&mut self, step: SessionStep) -> Shown {
        let shown = (self.progress)(step);
        if self.can_wait {
            shown
        } else {
            Box::pin(ready(()))
        }
    }
}

/// How a session went.
#[derive(Debug)]
pub(crate) struct Finished<R, E> {
    pub(crate) report: SessionReport,
    /// The work, when this session has turned WLAN off for it and has done nothing
    /// else. The next session is to do it.
    pub(crate) postponed: Option<Work<R, E>>,
    /// The profile in which WLAN was to be turned on or off, and which of the two,
    /// while the radio has not confirmed that.
    pub(crate) wlan_in_doubt: Option<(Profile, bool)>,
    /// `prepare` on its thread.
    preparing: Option<JoinHandle<Result<(Writes, R), E>>>,
    /// What `prepare` returned with the [`Writes`].
    pub(crate) prepared: Option<R>,
    /// The pages that were to be written.
    pub(crate) replacements: Vec<PageReplacement>,
    /// The thread that saves the file.
    saving: Option<JoinHandle<Result<PathBuf, durable_file::Error>>>,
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
            postponed: None,
            wlan_in_doubt: None,
            preparing: None,
            prepared: None,
            replacements: Vec::new(),
            saving: None,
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

    /// Wait until `prepare` returns, and return what is to be written, unless it
    /// has refused or panicked. This may be dropped and called again.
    async fn finish_preparing(&mut self) -> Option<Writes> {
        let prepared = self.preparing.as_mut()?.await;
        self.preparing = None;
        match prepared {
            Ok(Ok((writes, prepared))) => {
                self.prepared = Some(prepared);
                return Some(writes);
            }
            Ok(Err(refusal)) => self.refusal = Some(refusal),
            Err(failure) => self.panic = Some(failure.into_panic()),
        }
        None
    }
}

impl<R, E: From<durable_file::Error>> Finished<R, E> {
    /// Wait until the file is saved, or not. This may be dropped and called again.
    async fn finish_saving(&mut self) {
        let Some(saving) = &mut self.saving else {
            return;
        };
        let saved = saving.await;
        self.saving = None;
        match saved {
            Ok(Ok(path)) => self.backup = Some(path),
            Ok(Err(error)) => self.refusal = Some(error.into()),
            Err(failure) => self.panic = Some(failure.into_panic()),
        }
    }

    /// Wait for the threads of a session whose connection has failed, and take
    /// their outcome in.
    pub(crate) async fn finish_work(&mut self) {
        let _unwritten = self.finish_preparing().await;
        self.finish_saving().await;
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
/// If the work would take long with WLAN on, the session turns [WLAN off](wlan)
/// instead, notes that in `pause`, and leaves the work in
/// [`Finished::postponed`]. A session turns on again first what an earlier one
/// has noted there.
///
/// The session can be stopped while it waits for the end of a transmission, at
/// every request for a page that is read, when `prepare` has returned and while
/// the session waits for the clock of the panel then, and once more before the
/// first page is written. Then all of them are written. While WLAN is off for a
/// session, it is first turned on again. Programming mode is left in every
/// case, unless an exchange was not completed. Drop the future only after it
/// has ended: the radio would stay in programming mode.
///
/// When the connection fails, this returns at once, although `prepare`, the
/// saving of its file or the showing of a step can go on.
/// [`Finished::finish_work`] waits for the first two.
pub(crate) async fn read_then_write<T, R, E>(
    radio: &mut Radio<T>,
    identity: Identity,
    work: Work<R, E>,
    pause: &WlanPause,
    mut attendant: Attendant<'_>,
) -> Finished<R, E>
where
    T: Transport,
    R: Send + 'static,
    E: From<durable_file::Error> + From<SettingsError> + Send + 'static,
{
    let mut finished = Finished::new(identity);
    let transferred = transfer(radio, work, pause, &mut attendant, &mut finished).await;
    finished.report.error = transferred.err();
    finished
}

/// Check the radio, and exchange the pages in programming mode.
async fn transfer<T, R, E>(
    radio: &mut Radio<T>,
    work: Work<R, E>,
    pause: &WlanPause,
    attendant: &mut Attendant<'_>,
    finished: &mut Finished<R, E>,
) -> Result<(), Error>
where
    T: Transport,
    R: Send + 'static,
    E: From<durable_file::Error> + From<SettingsError> + Send + 'static,
{
    let identity = finished.report.identity.clone();
    if work.request.access != Access::Read && !identity.is_write_target() {
        return Err(Error::UnsupportedWriteTarget { actual: identity });
    }
    finished.report.gateway = Some(radio.get_dv_gateway_mode().await?);
    let is_paused = pause.keeps_it_off();
    if !is_paused && finished.stops(attendant) {
        return Ok(());
    }
    let stopped = || !is_paused && (attendant.stopped)();
    let mut mcp = match radio.enter_mcp_unless(stopped).await {
        Ok(Some(mcp)) => mcp,
        Ok(None) => {
            finished.stopped = true;
            return Ok(());
        }
        Err(error) => {
            if radio.may_be_in_programming_mode() {
                finished.report.exit = SessionExit::RecoveryRequired;
            }
            return Err(error);
        }
    };
    finished.report.exit = SessionExit::RecoveryRequired;
    let exchanged = exchange(&mut mcp, work, pause, attendant, finished).await;
    leave(mcp, &mut finished.report).await;
    exchanged
}

/// See to WLAN, read the pages, prepare, save and write.
async fn exchange<T, R, E>(
    mcp: &mut McpSession<'_, T>,
    work: Work<R, E>,
    pause: &WlanPause,
    attendant: &mut Attendant<'_>,
    finished: &mut Finished<R, E>,
) -> Result<(), Error>
where
    T: Transport,
    R: Send + 'static,
    E: From<durable_file::Error> + From<SettingsError> + Send + 'static,
{
    let Some(work) = see_to_wlan(mcp, work, pause, attendant, finished).await? else {
        return Ok(());
    };
    let Work {
        request, prepare, ..
    } = work;
    let Some(read) = read_all(mcp, request, attendant, finished).await? else {
        return Ok(());
    };
    let identity = finished.report.identity.clone();
    finished.preparing = Some(spawn_blocking(move || prepare(identity, read)));
    let prepared = mcp.keep_alive_while(finished.finish_preparing()).await?;
    let Some(writes) = prepared else {
        return Ok(());
    };
    let left = mcp.clock_setup_left(&writes.replacements).await?;
    if !left.is_zero() {
        show(mcp, attendant, SessionStep::AwaitingClock).await?;
    }
    if !mcp.wait_unless(left, attendant.stopped).await? {
        finished.stopped = true;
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
            |done| attendant.show(SessionStep::Writing(done)),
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
        let Some(bytes) = mcp.read_page_unless(page, attendant.stopped).await? else {
            finished.stopped = true;
            return Ok(None);
        };
        read.push((page, bytes));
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

/// [Show](Attendant::show) `step`.
async fn show<T: Transport>(
    mcp: &mut McpSession<'_, T>,
    attendant: &mut Attendant<'_>,
    step: SessionStep,
) -> Result<(), Error> {
    mcp.keep_alive_while(attendant.show(step)).await
}

/// Save `file`, whose path `finished` then has, or why it was not saved.
async fn save<T: Transport, R, E: From<durable_file::Error>>(
    mcp: &mut McpSession<'_, T>,
    file: BackupFile,
    attendant: &mut Attendant<'_>,
    finished: &mut Finished<R, E>,
) -> Result<(), Error> {
    show(mcp, attendant, SessionStep::SavingBackup).await?;
    finished.saving = Some(spawn_blocking(move || {
        let BackupFile { path, contents } = file;
        durable_file::create_new(&path, contents, durable_file::Access::Private).map(|()| path)
    }));
    mcp.keep_alive_while(finished.finish_saving()).await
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
