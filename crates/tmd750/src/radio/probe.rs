//! Trying out programming mode.
//!
//! A probe enters programming mode, reads 295 bytes and leaves it again. It
//! shows within seconds whether a connection can carry a
//! [backup](super::backup).
//!
//! ```rust,no_run
//! use kenwood_tmd750::Radio;
//! use kenwood_tmd750::radio::probe::McpProbeOutcome;
//! use kenwood_transport::Transport;
//!
//! async fn probe<T: Transport>(radio: &mut Radio<T>) {
//!     let report = radio.probe_mcp(|| false).await;
//!     match report.outcome {
//!         McpProbeOutcome::AwaitingCatVerification => println!("programming mode works"),
//!         McpProbeOutcome::Cancelled => println!("stopped"),
//!         McpProbeOutcome::Failed { stage, error } => {
//!             println!("{stage:?} failed: {error}; end of programming mode: {:?}", report.exit);
//!         }
//!     }
//! }
//! ```

use super::programming::{McpSession, SessionExit};
use super::{Identity, Radio};
use crate::error::Error;
use crate::types::{Page, Region};
use kenwood_transport::Transport;

/// The steps of a probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpProbeStage {
    /// Asking which radio it is.
    Identity,
    /// Entering programming mode.
    Entry,
    /// Reading 40 bytes from address 8.
    GlobalRead,
    /// Reading 255 bytes from address 327,681, among the settings of PM Off.
    ProfileRead,
    /// Leaving programming mode.
    Exit {
        /// Whether the caller had stopped the probe before.
        was_stopped: bool,
    },
}

/// A page that was read.
#[derive(Clone, PartialEq, Eq)]
pub struct McpProbeSegment {
    /// Its address and length.
    pub page: Page,
    /// Its bytes.
    pub data: Vec<u8>,
}

impl std::fmt::Debug for McpProbeSegment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpProbeSegment")
            .field("page", &self.page)
            .field("bytes", &self.data.len())
            .finish_non_exhaustive()
    }
}

/// How a probe ended.
#[derive(Debug)]
pub enum McpProbeOutcome {
    /// Both parts were read, and programming mode was left. The radio starts again
    /// now.
    AwaitingCatVerification,
    /// The caller stopped it. If programming mode had been entered, it was left
    /// properly.
    Cancelled,
    /// A step failed. The report has what was read before.
    Failed {
        /// The step.
        stage: McpProbeStage,
        /// Why.
        error: Error,
    },
}

/// What a probe has read, and how it ended.
#[derive(Debug)]
pub struct McpProbeReport {
    /// The radio, if it answered.
    pub identity: Option<Identity>,
    /// What the radio answered when it entered programming mode, without the
    /// carriage return.
    pub entry_reply: Option<Vec<u8>>,
    /// The parts that were read.
    pub segments: Vec<McpProbeSegment>,
    /// How programming mode ended.
    pub exit: SessionExit,
    /// How the probe ended.
    pub outcome: McpProbeOutcome,
}

impl McpProbeReport {
    const fn pending() -> Self {
        Self {
            identity: None,
            entry_reply: None,
            segments: Vec::new(),
            exit: SessionExit::NotEntered,
            outcome: McpProbeOutcome::AwaitingCatVerification,
        }
    }

    fn fail(&mut self, stage: McpProbeStage, error: Error) {
        self.outcome = McpProbeOutcome::Failed { stage, error };
    }

    /// Note that [`Radio::end_lost_session`] has ended programming mode at another
    /// port of the radio.
    ///
    /// When nothing but the exit had failed, [`Self::outcome`] becomes what it
    /// would have been without that.
    pub fn mark_ended_elsewhere(&mut self) {
        self.exit = SessionExit::Acknowledged;
        if let McpProbeOutcome::Failed {
            stage: McpProbeStage::Exit { was_stopped },
            ..
        } = self.outcome
        {
            self.outcome = if was_stopped {
                McpProbeOutcome::Cancelled
            } else {
                McpProbeOutcome::AwaitingCatVerification
            };
        }
    }
}

impl<T: Transport> Radio<T> {
    /// Enter programming mode, read two small parts of the memory, and leave it
    /// again.
    ///
    /// The parts are the addresses `8..48` and `327681..327936`. Nothing is
    /// written. Afterwards this connection has ended: take it back with
    /// [`Self::into_transport`], close it, and open a new one when [the radio is
    /// ready](super::readiness).
    ///
    /// `should_cancel` is asked before each step. When it returns `true`, no more
    /// is read. The radio waits meanwhile, so it has to return at once.
    ///
    /// It does not look whether WLAN is on ([why that
    /// matters](super::programming#with-wlan-on)): the two pages take less than a
    /// second. Only a connection that loses answers can make it last longer,
    /// because each page is asked for again for up to
    /// [`ANSWER_LIMIT`](super::programming::ANSWER_LIMIT).
    ///
    /// After a part that failed, this leaves programming mode as well, and
    /// [`McpProbeReport::exit`] says whether the radio did. When the connection
    /// [has failed](Self::has_lost_a_session), end the mode [at another
    /// port](Self::end_lost_session) and call
    /// [`McpProbeReport::mark_ended_elsewhere`]. If the radio [may still be in
    /// it](SessionExit::needs_power_cycle) then, turn it off and on.
    ///
    /// Await this to its end: when the future is dropped halfway, the radio has to
    /// be turned off and on.
    pub async fn probe_mcp(&mut self, mut should_cancel: impl FnMut() -> bool) -> McpProbeReport {
        let mut report = McpProbeReport::pending();
        if should_cancel() {
            report.outcome = McpProbeOutcome::Cancelled;
            return report;
        }
        match self.identify_or_end_kiss().await {
            Ok(identity) => report.identity = Some(identity),
            Err(error) => {
                report.fail(McpProbeStage::Identity, error);
                return report;
            }
        }
        let mut session = match self.enter_mcp_unless(&mut should_cancel).await {
            Ok(Some(session)) => session,
            Ok(None) => {
                report.outcome = McpProbeOutcome::Cancelled;
                return report;
            }
            Err(error) => {
                if self.may_be_in_programming_mode() {
                    report.exit = SessionExit::RecoveryRequired;
                }
                report.fail(McpProbeStage::Entry, error);
                return report;
            }
        };
        report.entry_reply = Some(session.entry_reply().to_vec());
        read_probe(&mut session, &mut should_cancel, &mut report).await;
        let (exit, left) = session.leave().await;
        report.exit = exit;
        if let Err(error) = left
            && !matches!(report.outcome, McpProbeOutcome::Failed { .. })
        {
            let was_stopped = matches!(report.outcome, McpProbeOutcome::Cancelled);
            report.fail(McpProbeStage::Exit { was_stopped }, error);
        }
        report
    }
}

/// Read both parts, until one fails or the caller stops it.
async fn read_probe<T: Transport>(
    session: &mut McpSession<'_, T>,
    should_cancel: &mut impl FnMut() -> bool,
    report: &mut McpProbeReport,
) {
    for (stage, region) in [
        (McpProbeStage::GlobalRead, Region::const_new(8, 48)),
        (
            McpProbeStage::ProfileRead,
            Region::const_new(327_681, 327_936),
        ),
    ] {
        for page in region.pages() {
            match session.read_page_unless(page, &mut *should_cancel).await {
                Ok(Some(data)) => report.segments.push(McpProbeSegment { page, data }),
                Ok(None) => {
                    report.outcome = McpProbeOutcome::Cancelled;
                    return;
                }
                Err(error) => {
                    report.fail(stage, error);
                    return;
                }
            }
        }
    }
    if should_cancel() {
        report.outcome = McpProbeOutcome::Cancelled;
    }
}
