//! Saving what the radio holds.
//!
//! A backup reads the settings, channels and lists in programming mode and
//! changes nothing.
//!
//! ```rust,no_run
//! use kenwood_tmd750::Radio;
//! use kenwood_tmd750::radio::Progress;
//! use kenwood_tmd750::radio::backup::McpBackupOutcome;
//! use kenwood_tmd750::transport::Interface;
//! use kenwood_transport::Transport;
//!
//! async fn save<T: Transport>(mut radio: Radio<T>) -> Result<(), Box<dyn std::error::Error>> {
//!     let port = Some(Interface::PanelUsb);
//!     let progress = async |pages: Progress| println!("{} of {}", pages.done, pages.total);
//!     let report = radio.backup_mcp_until_exit(port, || false, progress).await;
//!     radio.into_transport().close().await?;
//!     match report.outcome {
//!         McpBackupOutcome::Failed { stage, error } => {
//!             return Err(format!("{stage:?}: {error}").into());
//!         }
//!         McpBackupOutcome::WlanOn(profile) => {
//!             return Err(format!("turn WLAN off in {profile} first").into());
//!         }
//!         McpBackupOutcome::Cancelled | McpBackupOutcome::AwaitingCatVerification => {}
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
use super::session::wlan::is_exposed;
use super::session::{Access, Request};
use super::{Identity, Progress, Radio};
use crate::error::Error;
use crate::memory::MemoryPart;
use crate::protocol::mcp::{ENTER_RESPONSE, regions};
use crate::transport::Interface;
use crate::types::{Page, Profile, Region};
use kenwood_transport::Transport;

/// The steps of a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpBackupStage {
    /// Asking which radio it is.
    Identity,
    /// Entering programming mode.
    Entry,
    /// Finding out whether WLAN is on.
    Wlan,
    /// Reading a page.
    Read {
        /// The page.
        page: Page,
    },
    /// Leaving programming mode.
    Exit {
        /// Whether the caller had stopped the backup before.
        was_stopped: bool,
    },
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
    /// WLAN is on in this profile, which is in use, and the operation panel [could
    /// crash](super::programming#with-wlan-on) before everything is read. Nothing
    /// was read but the pages that say so, and programming mode was ended as after
    /// a backup.
    ///
    /// Turn WLAN off, with [`TmD750::turn_wlan_off`](crate::TmD750::turn_wlan_off)
    /// or at the radio (Menu 710), and begin again. Or connect to the USB port of
    /// the main unit, where WLAN can stay on for everything but the start-up
    /// pictures.
    WlanOn(Profile),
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

    /// Note that [`Radio::end_lost_session`] has ended programming mode at another
    /// port of the radio.
    ///
    /// When nothing but the exit had failed, [`Self::outcome`] becomes what it
    /// would have been without that.
    pub fn mark_ended_elsewhere(&mut self) {
        self.exit = SessionExit::Acknowledged;
        if let McpBackupOutcome::Failed {
            stage: McpBackupStage::Exit { was_stopped },
            ..
        } = self.outcome
        {
            self.outcome = if was_stopped {
                McpBackupOutcome::Cancelled
            } else {
                McpBackupOutcome::AwaitingCatVerification
            };
        }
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
    /// `interface` says where the connection ends; give `None` when that is not
    /// known. Anywhere but at the USB port of the main unit, this first looks
    /// whether WLAN is on, and then reads nothing more
    /// ([`McpBackupOutcome::WlanOn`]).
    ///
    /// `progress` is called after each page, and the session is [kept
    /// alive](McpSession::keep_alive_while) until the future that it returns is
    /// done. At the port of the main unit WLAN can be on, so it has to be done at
    /// once there: the radio can stay silent after [a longer
    /// session](super::programming#with-wlan-on). To do nothing, give
    /// `|_| async {}`.
    ///
    /// `should_cancel` is asked before each step and each request for a page. When
    /// it returns `true`, no more is read. The radio waits meanwhile, so it has to
    /// return at once.
    ///
    /// After a page that failed, this leaves programming mode as well, and
    /// [`McpBackupReport::exit`] says whether the radio did. When the connection
    /// [has failed](Self::has_lost_a_session), end the mode [at another
    /// port](Self::end_lost_session) and call
    /// [`McpBackupReport::mark_ended_elsewhere`]. If the radio [may still be in
    /// it](SessionExit::needs_power_cycle) then, turn it off and on.
    ///
    /// Await this to its end. When the future is dropped halfway, the pages are
    /// lost and the radio has to be turned off and on.
    pub async fn backup_mcp_until_exit<P: Future<Output = ()>>(
        &mut self,
        interface: Option<Interface>,
        should_cancel: impl FnMut() -> bool,
        progress: impl FnMut(Progress) -> P,
    ) -> McpBackupReport {
        self.backup_mcp_with_parts_until_exit(interface, &[], should_cancel, progress)
            .await
    }

    /// [`Self::backup_mcp_until_exit`] with more parts of the memory.
    ///
    /// They are read after the settings, channels and lists, in the order of
    /// [`MemoryPart::ALL`] and each once. `progress` counts all pages.
    ///
    /// With a [`MemoryPart::StartupPicture`] this looks whether WLAN is on at the
    /// port of the main unit, too: the operation panel keeps the pictures.
    ///
    /// With [`MemoryPart::AccessPoints`] the report and any recording of the
    /// connection hold the Wi-Fi passwords as plain text.
    pub async fn backup_mcp_with_parts_until_exit<P: Future<Output = ()>>(
        &mut self,
        interface: Option<Interface>,
        parts: &[MemoryPart],
        mut should_cancel: impl FnMut() -> bool,
        mut progress: impl FnMut(Progress) -> P,
    ) -> McpBackupReport {
        let mut report = McpBackupReport::pending();
        if self.identify_backup(&mut should_cancel, &mut report).await {
            let pages = parts.iter().flat_map(|part| part.regions());
            let request = Request::new(Access::Read, pages.flat_map(Region::pages).collect());
            let looks_for_wlan = is_exposed(&request, interface);
            self.finish_backup(
                looks_for_wlan,
                &mut should_cancel,
                &mut progress,
                &mut report,
                parts,
            )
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
    ///
    /// When this `looks_for_wlan` first and finds it on, it reads no more.
    async fn finish_backup<P: Future<Output = ()>>(
        &mut self,
        looks_for_wlan: bool,
        should_cancel: &mut impl FnMut() -> bool,
        progress: &mut impl FnMut(Progress) -> P,
        report: &mut McpBackupReport,
        parts: &[MemoryPart],
    ) {
        let mut session = match self.enter_mcp_unless(&mut *should_cancel).await {
            Ok(Some(session)) => session,
            Ok(None) => {
                report.outcome = McpBackupOutcome::Cancelled;
                return;
            }
            Err(error) => {
                if self.may_be_in_programming_mode() {
                    report.exit = SessionExit::RecoveryRequired;
                }
                report.fail(McpBackupStage::Entry, error);
                return;
            }
        };
        report.entry_reply = Some(session.entry_reply().to_vec());
        let wlan = if looks_for_wlan {
            session.profile_with_wlan_on().await
        } else {
            Ok(None)
        };
        match wlan {
            Ok(None) => read_backup(&mut session, should_cancel, progress, report, parts).await,
            Ok(Some(profile)) => report.outcome = McpBackupOutcome::WlanOn(profile),
            Err(error) => report.fail(McpBackupStage::Wlan, error),
        }
        let (exit, left) = session.leave().await;
        report.exit = exit;
        let Err(error) = left else {
            return;
        };
        let was_stopped = match report.outcome {
            McpBackupOutcome::AwaitingCatVerification => false,
            McpBackupOutcome::Cancelled => true,
            // What came first is still why there is no backup.
            McpBackupOutcome::WlanOn(_) | McpBackupOutcome::Failed { .. } => return,
        };
        report.fail(McpBackupStage::Exit { was_stopped }, error);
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
        let read = match session.read_page_unless(page, &mut *should_cancel).await {
            Ok(None) => {
                report.outcome = McpBackupOutcome::Cancelled;
                return;
            }
            Ok(Some(data)) => {
                let segment = McpProbeSegment { page, data };
                let segments = if number < standard {
                    &mut report.segments
                } else {
                    &mut report.parts
                };
                segments.push(segment);
                let done = number + 1;
                let reported = progress(Progress { done, total });
                session.keep_alive_while(reported).await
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
