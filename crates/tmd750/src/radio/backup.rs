//! Saving what the radio holds.
//!
//! A backup reads the settings, channels and lists in programming mode and
//! changes nothing.
//!
//! ```rust,no_run
//! use kenwood_tmd750::radio::Progress;
//! use kenwood_tmd750::{McpBackupOutcome, Radio};
//! use kenwood_transport::Transport;
//!
//! async fn save<T: Transport>(mut radio: Radio<T>) -> Result<(), Box<dyn std::error::Error>> {
//!     let progress = async |pages: Progress| println!("{} of {}", pages.done, pages.total);
//!     let report = radio.backup_mcp_until_exit(|| false, progress).await;
//!     radio.into_transport().close().await?;
//!     if let McpBackupOutcome::Failed { stage, error } = report.outcome {
//!         return Err(format!("{stage:?}: {error}").into());
//!     }
//!     for page in &report.segments {
//!         println!("{}: {} bytes", page.page.address().as_u32(), page.data.len());
//!     }
//!     Ok(())
//! }
//! ```
//!
//! [`memory`](crate::memory) decodes what the pages hold. On USB,
//! [`UsbRadio::back_up`](crate::UsbRadio::back_up) writes a backup to a `.d750`
//! file, and [`session::backup`](super::session::backup) also waits until the
//! radio answers again.

use super::probe::McpProbeSegment;
use super::session::SessionExit;
use super::{Identity, McpSession, Progress, Radio};
use crate::error::Error;
use crate::protocol::mcp::{ENTER_RESPONSE, regions};
use crate::types::{Page, Profile, Region};
use kenwood_transport::Transport;

/// The steps of a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpBackupStage {
    /// Asking which radio it is.
    Identity,
    /// Entering programming mode.
    Entry,
    /// Reading a page.
    Read {
        /// The page.
        page: Page,
    },
    /// Leaving programming mode.
    Exit,
}

/// How a backup ended.
#[derive(Debug)]
pub enum McpBackupOutcome {
    /// Every page was read, and programming mode was left. The radio starts again
    /// now.
    AwaitingCatVerification,
    /// The caller stopped it. If programming mode had been entered, it was left
    /// properly.
    Cancelled,
    /// A step failed. The report has the pages that were read before.
    Failed {
        /// The step.
        stage: McpBackupStage,
        /// Why.
        error: Error,
    },
}

/// Parts of the memory that a backup has only on request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BackupExtra {
    /// The position memory ([`regions::POSITION_MEMORY`]): 14 pages.
    PositionMemory,
    /// Seven saved Wi-Fi networks, including plaintext passwords
    /// ([`regions::ACCESS_POINT_LIST`]). Keep these four pages private.
    AccessPoints,
    /// The start-up pictures of all six PM profiles ([`regions::startup_picture`]):
    /// 3,600 pages.
    StartupPictures,
}

impl BackupExtra {
    /// All extras in read order, including passwords in [`Self::AccessPoints`].
    pub const ALL: [Self; 3] = [
        Self::PositionMemory,
        Self::AccessPoints,
        Self::StartupPictures,
    ];

    /// Its pages, in the order in which a backup reads them.
    #[must_use]
    pub fn pages(self) -> Vec<Page> {
        let regions = match self {
            Self::PositionMemory => regions::POSITION_MEMORY.to_vec(),
            Self::AccessPoints => vec![regions::ACCESS_POINT_LIST],
            Self::StartupPictures => Profile::ALL.map(regions::startup_picture).to_vec(),
        };
        regions.into_iter().flat_map(Region::pages).collect()
    }
}

/// What a backup has read, and how it ended.
///
/// After a failure or a stop it has the pages that were read before. The parts
/// of the memory that a backup does not read are missing here; they are not
/// filled with zeros.
#[derive(Debug)]
pub struct McpBackupReport {
    /// The radio, if it answered.
    pub identity: Option<Identity>,
    /// What the radio answered when it entered programming mode, without the
    /// carriage return.
    pub entry_reply: Option<Vec<u8>>,
    /// The pages of the settings, channels and lists, in the order in which they
    /// were read.
    pub segments: Vec<McpProbeSegment>,
    /// The pages of [`BackupExtra::PositionMemory`], if they were asked for.
    pub position_memory: Vec<McpProbeSegment>,
    /// The pages of [`BackupExtra::AccessPoints`], including passwords, if requested.
    pub access_points: Vec<McpProbeSegment>,
    /// The pages of [`BackupExtra::StartupPictures`], if they were asked for.
    pub startup_pictures: Vec<McpProbeSegment>,
    /// How programming mode ended.
    pub exit: SessionExit,
    /// How the backup ended.
    pub outcome: McpBackupOutcome,
}

impl McpBackupReport {
    const fn pending() -> Self {
        Self {
            identity: None,
            entry_reply: None,
            segments: Vec::new(),
            position_memory: Vec::new(),
            access_points: Vec::new(),
            startup_pictures: Vec::new(),
            exit: SessionExit::NotEntered,
            outcome: McpBackupOutcome::AwaitingCatVerification,
        }
    }

    /// Whether every page of `extra` was read.
    #[must_use]
    pub fn has_complete(&self, extra: BackupExtra) -> bool {
        let segments = match extra {
            BackupExtra::PositionMemory => &self.position_memory,
            BackupExtra::AccessPoints => &self.access_points,
            BackupExtra::StartupPictures => &self.startup_pictures,
        };
        are_pages(segments, &extra.pages())
    }

    /// The pages of `extra`, or without one those of the settings, channels and
    /// lists.
    const fn segments_of(&mut self, extra: Option<BackupExtra>) -> &mut Vec<McpProbeSegment> {
        match extra {
            None => &mut self.segments,
            Some(BackupExtra::PositionMemory) => &mut self.position_memory,
            Some(BackupExtra::AccessPoints) => &mut self.access_points,
            Some(BackupExtra::StartupPictures) => &mut self.startup_pictures,
        }
    }

    fn fail(&mut self, stage: McpBackupStage, error: Error) {
        self.outcome = McpBackupOutcome::Failed { stage, error };
    }

    /// Whether every page of the settings, channels and lists was read, and
    /// programming mode was left properly.
    #[must_use]
    pub fn has_complete_configuration(&self) -> bool {
        if !matches!(self.outcome, McpBackupOutcome::AwaitingCatVerification)
            || self.identity.is_none()
            || self.entry_reply.as_deref() != Some(ENTER_RESPONSE)
            || self.exit != SessionExit::Acknowledged
        {
            return false;
        }
        are_pages(&self.segments, &configuration_pages())
    }
}

/// Whether `segments` are these pages in this order, with all their bytes.
fn are_pages(segments: &[McpProbeSegment], pages: &[Page]) -> bool {
    segments.len() == pages.len()
        && segments
            .iter()
            .zip(pages)
            .all(|(segment, page)| segment.page == *page && segment.data.len() == page.len())
}

fn configuration_pages() -> Vec<Page> {
    regions::menu_regions()
        .into_iter()
        .flat_map(Region::pages)
        .collect()
}

impl<T: Transport> Radio<T> {
    /// [`Self::backup_mcp_until_exit`] of the radio `expected`, and of no other.
    pub(super) async fn backup_mcp_of_until_exit<P: Future<Output = ()>>(
        &mut self,
        expected: &Identity,
        mut should_cancel: impl FnMut() -> bool,
        mut progress: impl FnMut(Progress) -> P,
    ) -> McpBackupReport {
        let mut report = McpBackupReport::pending();
        if !self.identify_backup(&mut should_cancel, &mut report).await {
            return report;
        }
        if let Some(actual) = report
            .identity
            .clone()
            .filter(|identity| identity != expected)
        {
            let error = Error::IdentityMismatch {
                expected: expected.clone(),
                actual,
            };
            report.fail(McpBackupStage::Identity, error);
            return report;
        }
        self.finish_backup(&mut should_cancel, &mut progress, &mut report, &[])
            .await;
        report
    }

    /// Read the settings, channels and lists of all six PM profiles.
    ///
    /// These are 1,138 pages with 289,962 bytes. Use
    /// [`Self::backup_mcp_with_extras_until_exit`] for position memory,
    /// saved Wi-Fi networks or start-up pictures.
    ///
    /// This enters programming mode, reads, and leaves it again, and writes
    /// nothing. Afterwards this connection has ended: take it back with
    /// [`Self::into_transport`], close it, and open a new one when [the radio is
    /// ready](super::readiness).
    ///
    /// `progress` is called after each page, and the session is [kept
    /// alive](McpSession::keep_alive_while) until the future that it returns is
    /// done. To do nothing, give `|_| async {}`.
    ///
    /// `should_cancel` is asked before each step and each page. When it returns
    /// `true`, no more is read. The radio waits meanwhile, so it has to return at
    /// once. Programming mode is left in any case, also after a page that failed.
    ///
    /// Await this to its end. When the future is dropped halfway, the pages are
    /// lost and the radio has to be turned off and on.
    pub async fn backup_mcp_until_exit<P: Future<Output = ()>>(
        &mut self,
        mut should_cancel: impl FnMut() -> bool,
        mut progress: impl FnMut(Progress) -> P,
    ) -> McpBackupReport {
        let mut report = McpBackupReport::pending();
        if self.identify_backup(&mut should_cancel, &mut report).await {
            self.finish_backup(&mut should_cancel, &mut progress, &mut report, &[])
                .await;
        }
        report
    }

    /// [`Self::backup_mcp_until_exit`] with more parts of the memory.
    ///
    /// They are read after the settings, channels and lists, in the order of
    /// [`BackupExtra::ALL`] and each once. `progress` counts all pages.
    /// Selecting [`BackupExtra::AccessPoints`] includes plaintext passwords
    /// in the report and in any recording of the connection.
    pub async fn backup_mcp_with_extras_until_exit<P: Future<Output = ()>>(
        &mut self,
        extras: &[BackupExtra],
        mut should_cancel: impl FnMut() -> bool,
        mut progress: impl FnMut(Progress) -> P,
    ) -> McpBackupReport {
        let mut report = McpBackupReport::pending();
        if self.identify_backup(&mut should_cancel, &mut report).await {
            self.finish_backup(&mut should_cancel, &mut progress, &mut report, extras)
                .await;
        }
        report
    }

    async fn identify_backup(
        &mut self,
        should_cancel: &mut impl FnMut() -> bool,
        report: &mut McpBackupReport,
    ) -> bool {
        if should_cancel() {
            report.outcome = McpBackupOutcome::Cancelled;
            return false;
        }
        match self.identify().await {
            Ok(identity) => {
                report.identity = Some(identity);
                true
            }
            Err(error) => {
                report.fail(McpBackupStage::Identity, error);
                false
            }
        }
    }

    /// Enter programming mode, read the pages, those of `extras` last, and leave
    /// it.
    async fn finish_backup<P: Future<Output = ()>>(
        &mut self,
        should_cancel: &mut impl FnMut() -> bool,
        progress: &mut impl FnMut(Progress) -> P,
        report: &mut McpBackupReport,
        extras: &[BackupExtra],
    ) {
        if should_cancel() {
            report.outcome = McpBackupOutcome::Cancelled;
            return;
        }
        let mut session = match self.enter_mcp().await {
            Ok(session) => session,
            Err(error) => {
                report.exit = SessionExit::after_failed_entry(&error);
                report.fail(McpBackupStage::Entry, error);
                return;
            }
        };
        report.entry_reply = Some(session.entry_reply().to_vec());
        read_backup(&mut session, should_cancel, progress, report, extras).await;
        let (exit, left) = session.leave().await;
        report.exit = exit;
        if let Err(error) = left
            && !matches!(report.outcome, McpBackupOutcome::Failed { .. })
        {
            report.fail(McpBackupStage::Exit, error);
        }
    }
}

/// Read the pages of a backup, those of `extras` last, until one fails or the
/// caller stops it.
async fn read_backup<T: Transport, P: Future<Output = ()>>(
    session: &mut McpSession<'_, T>,
    should_cancel: &mut impl FnMut() -> bool,
    progress: &mut impl FnMut(Progress) -> P,
    report: &mut McpBackupReport,
    extras: &[BackupExtra],
) {
    let mut pages: Vec<(Option<BackupExtra>, Page)> = Vec::new();
    pages.extend(configuration_pages().into_iter().map(|page| (None, page)));
    for extra in BackupExtra::ALL {
        if extras.contains(&extra) {
            pages.extend(extra.pages().into_iter().map(|page| (Some(extra), page)));
        }
    }
    let total = pages.len();
    for (number, (extra, page)) in pages.into_iter().enumerate() {
        if should_cancel() {
            report.outcome = McpBackupOutcome::Cancelled;
            return;
        }
        let read = match session.read_page(page).await {
            Ok(data) => {
                let segment = McpProbeSegment { page, data };
                report.segments_of(extra).push(segment);
                let done = number + 1;
                let reported = progress(Progress { done, total });
                let ((), alive) = session.keep_alive_while(reported).await;
                alive
            }
            Err(error) => Err(error),
        };
        if let Err(error) = read {
            report.fail(McpBackupStage::Read { page }, error);
            return;
        }
    }
    if should_cancel() {
        report.outcome = McpBackupOutcome::Cancelled;
    }
}
