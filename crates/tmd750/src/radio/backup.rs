//! Saving what the radio holds.
//!
//! A backup reads the settings, channels and lists in programming mode and
//! changes nothing.
//!
//! ```rust,no_run
//! use kenwood_tmd750::Radio;
//! use kenwood_tmd750::radio::Progress;
//! use kenwood_tmd750::radio::backup::McpBackupOutcome;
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
//! [`memory`](crate::memory) decodes what the pages hold.
//! [`TmD750::back_up`](crate::TmD750::back_up) writes a backup to a `.d750`
//! file, and waits until the radio answers again.

use super::probe::McpProbeSegment;
use super::programming::{McpSession, SessionExit};
use super::{Identity, Progress, Radio};
use crate::error::Error;
use crate::memory::MemoryPart;
use crate::protocol::mcp::{ENTER_RESPONSE, regions};
use crate::types::{Page, Region};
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
    /// The pages of each [`MemoryPart`] that was asked for, in the order in which
    /// they were read. [`Self::pages_of`] has those of one part.
    pub parts: Vec<McpProbeSegment>,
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
            parts: Vec::new(),
            exit: SessionExit::NotEntered,
            outcome: McpBackupOutcome::AwaitingCatVerification,
        }
    }

    /// The pages of `part` that were read.
    pub fn pages_of(&self, part: MemoryPart) -> impl Iterator<Item = &McpProbeSegment> {
        let regions = part.regions();
        self.parts.iter().filter(move |segment| {
            let read = segment.page.region();
            regions.iter().any(|region| region.contains_region(read))
        })
    }

    /// Whether every page of `part` was read.
    #[must_use]
    pub fn has_complete(&self, part: MemoryPart) -> bool {
        are_pages(self.pages_of(part), &part.pages())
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
fn are_pages<'a>(segments: impl IntoIterator<Item = &'a McpProbeSegment>, pages: &[Page]) -> bool {
    let whole = |segment: &McpProbeSegment| {
        (segment.data.len() == segment.page.len()).then_some(segment.page)
    };
    segments
        .into_iter()
        .map(whole)
        .eq(pages.iter().copied().map(Some))
}

fn configuration_pages() -> Vec<Page> {
    regions::menu_regions()
        .into_iter()
        .flat_map(Region::pages)
        .collect()
}

impl<T: Transport> Radio<T> {
    /// Read the settings, channels and lists of all six PM profiles.
    ///
    /// These are 1,138 pages with 289,968 bytes. Use
    /// [`Self::backup_mcp_with_parts_until_exit`] for the position memory, the
    /// Wi-Fi networks and every other [`MemoryPart`].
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
    /// [`MemoryPart::ALL`] and each once. `progress` counts all pages.
    /// With [`MemoryPart::AccessPoints`] the report and any recording of the
    /// connection hold the Wi-Fi passwords as plain text.
    pub async fn backup_mcp_with_parts_until_exit<P: Future<Output = ()>>(
        &mut self,
        parts: &[MemoryPart],
        mut should_cancel: impl FnMut() -> bool,
        mut progress: impl FnMut(Progress) -> P,
    ) -> McpBackupReport {
        let mut report = McpBackupReport::pending();
        if self.identify_backup(&mut should_cancel, &mut report).await {
            self.finish_backup(&mut should_cancel, &mut progress, &mut report, parts)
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
        match self.identify_or_end_kiss().await {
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

    /// Enter programming mode, read the pages, those of `parts` last, and leave
    /// it.
    async fn finish_backup<P: Future<Output = ()>>(
        &mut self,
        should_cancel: &mut impl FnMut() -> bool,
        progress: &mut impl FnMut(Progress) -> P,
        report: &mut McpBackupReport,
        parts: &[MemoryPart],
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
        read_backup(&mut session, should_cancel, progress, report, parts).await;
        let (exit, left) = session.leave().await;
        report.exit = exit;
        if let Err(error) = left
            && !matches!(report.outcome, McpBackupOutcome::Failed { .. })
        {
            report.fail(McpBackupStage::Exit, error);
        }
    }
}

/// Read the pages of a backup, those of `parts` last, until one fails or the
/// caller stops it.
async fn read_backup<T: Transport, P: Future<Output = ()>>(
    session: &mut McpSession<'_, T>,
    should_cancel: &mut impl FnMut() -> bool,
    progress: &mut impl FnMut(Progress) -> P,
    report: &mut McpBackupReport,
    parts: &[MemoryPart],
) {
    let mut pages = configuration_pages();
    let standard = pages.len();
    for part in MemoryPart::ALL {
        if parts.contains(&part) {
            pages.extend(part.pages());
        }
    }
    let total = pages.len();
    for (number, page) in pages.into_iter().enumerate() {
        if should_cancel() {
            report.outcome = McpBackupOutcome::Cancelled;
            return;
        }
        let read = match session.read_page(page).await {
            Ok(data) => {
                let segment = McpProbeSegment { page, data };
                let segments = if number < standard {
                    &mut report.segments
                } else {
                    &mut report.parts
                };
                segments.push(segment);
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
