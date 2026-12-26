//! Saving what the radio holds.
//!
//! A backup reads the settings, channels and lists in programming mode and
//! changes nothing.
//!
//! ```rust,no_run
//! use kenwood_tmd750::{McpBackupOutcome, Radio};
//! use kenwood_transport::Transport;
//!
//! async fn save<T: Transport>(mut radio: Radio<T>) -> Result<(), Box<dyn std::error::Error>> {
//!     let report = radio
//!         .backup_mcp_until_exit(|| false, |pages| println!("{} of {}", pages.done, pages.total))
//!         .await;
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

use super::probe::{McpProbeExit, McpProbeSegment};
use super::{Identity, Progress, Radio};
use crate::error::Error;
use crate::protocol::mcp::{ENTER_RESPONSE, regions};
use crate::types::{DvGatewayMode, Page, Profile, Region};
use kenwood_transport::Transport;

/// The steps of a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpBackupStage {
    /// Asking which radio it is.
    Identity,
    /// Reading DV Gateway Mode.
    Gateway,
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
    /// DV Gateway Mode before the backup, which only
    /// [`Radio::backup_mcp_gateway_off_until_exit`] reads.
    pub gateway_mode: Option<DvGatewayMode>,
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
    pub exit: McpProbeExit,
    /// How the backup ended.
    pub outcome: McpBackupOutcome,
}

impl McpBackupReport {
    const fn pending() -> Self {
        Self {
            identity: None,
            gateway_mode: None,
            entry_reply: None,
            segments: Vec::new(),
            position_memory: Vec::new(),
            access_points: Vec::new(),
            startup_pictures: Vec::new(),
            exit: McpProbeExit::NotEntered,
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
            || self.exit != McpProbeExit::Acknowledged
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
    /// [`Self::backup_mcp_until_exit`] for a radio that is about to be written.
    ///
    /// As for a change of the memory, the radio has to be one of
    /// [`WRITE_TARGETS`](super::WRITE_TARGETS), and DV Gateway Mode (Menu 650) has
    /// to be off. Otherwise programming mode is not entered, and the report has
    /// [`Error::UnsupportedWriteTarget`] or [`Error::GatewayNotOff`].
    pub async fn backup_mcp_gateway_off_until_exit(
        &mut self,
        should_cancel: impl FnMut() -> bool,
        progress: impl FnMut(Progress),
    ) -> McpBackupReport {
        self.backup_mcp_checked_until_exit(None, should_cancel, progress)
            .await
    }

    /// [`Self::backup_mcp_gateway_off_until_exit`], for the radio `expected` if one
    /// is given.
    pub(super) async fn backup_mcp_checked_until_exit(
        &mut self,
        expected: Option<&Identity>,
        mut should_cancel: impl FnMut() -> bool,
        mut progress: impl FnMut(Progress),
    ) -> McpBackupReport {
        let mut report = McpBackupReport::pending();
        if !self.identify_backup(&mut should_cancel, &mut report).await {
            return report;
        }
        if let Some(identity) = report
            .identity
            .clone()
            .filter(|identity| !identity.is_write_target())
        {
            report.fail(
                McpBackupStage::Identity,
                Error::UnsupportedWriteTarget { actual: identity },
            );
            return report;
        }
        if let (Some(expected), Some(actual)) = (expected, report.identity.as_ref())
            && expected != actual
        {
            report.fail(
                McpBackupStage::Identity,
                Error::IdentityMismatch {
                    expected: expected.clone(),
                    actual: actual.clone(),
                },
            );
            return report;
        }
        if should_cancel() {
            report.outcome = McpBackupOutcome::Cancelled;
            return report;
        }
        match self.get_dv_gateway_mode().await {
            Ok(mode) => report.gateway_mode = Some(mode),
            Err(error) => {
                report.fail(McpBackupStage::Gateway, error);
                return report;
            }
        }
        if let Some(observed) = report
            .gateway_mode
            .filter(|mode| *mode != DvGatewayMode::Off)
        {
            report.fail(McpBackupStage::Gateway, Error::GatewayNotOff { observed });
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
    /// `progress` is called after each page. `should_cancel` is asked before each
    /// step and each page; when it returns `true`, programming mode is left and no
    /// more is read. After a page that failed, nothing more is sent.
    ///
    /// Await this to its end. When the future is dropped halfway, the pages are
    /// lost and the radio has to be turned off and on.
    pub async fn backup_mcp_until_exit(
        &mut self,
        mut should_cancel: impl FnMut() -> bool,
        mut progress: impl FnMut(Progress),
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
    pub async fn backup_mcp_with_extras_until_exit(
        &mut self,
        extras: &[BackupExtra],
        mut should_cancel: impl FnMut() -> bool,
        mut progress: impl FnMut(Progress),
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
    async fn finish_backup(
        &mut self,
        should_cancel: &mut impl FnMut() -> bool,
        progress: &mut impl FnMut(Progress),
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
                report.exit = McpProbeExit::RecoveryRequired;
                report.fail(McpBackupStage::Entry, error);
                return;
            }
        };
        report.entry_reply = Some(session.entry_reply().to_vec());
        report.exit = McpProbeExit::RecoveryRequired;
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
                break;
            }
            match session.read_page(page).await {
                Ok(data) => report
                    .segments_of(extra)
                    .push(McpProbeSegment { page, data }),
                Err(error) => {
                    report.fail(McpBackupStage::Read { page }, error);
                    return;
                }
            }
            progress(Progress {
                done: number + 1,
                total,
            });
        }
        if should_cancel() {
            report.outcome = McpBackupOutcome::Cancelled;
        }
        if let Err(error) = session.exit().await {
            report.exit = McpProbeExit::NotAcknowledged;
            report.fail(McpBackupStage::Exit, error);
            return;
        }
        report.exit = McpProbeExit::Acknowledged;
    }
}
