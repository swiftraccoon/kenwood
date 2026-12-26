//! Trying out programming mode.
//!
//! A probe enters programming mode, reads 295 bytes and leaves it again. It
//! shows within seconds whether a connection can carry a
//! [backup](super::backup).
//!
//! ```rust,no_run
//! use kenwood_tmd750::{McpProbeOutcome, Radio};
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

use super::{Identity, Radio};
use crate::error::Error;
use crate::types::{DvGatewayMode, Page, Region};
use kenwood_transport::Transport;

/// The steps of a probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpProbeStage {
    /// Asking which radio it is.
    Identity,
    /// Reading DV Gateway Mode.
    Gateway,
    /// Entering programming mode.
    Entry,
    /// Reading 40 bytes from address 8.
    GlobalRead,
    /// Reading 255 bytes from address 327,681, where the settings of PM Off begin.
    ProfileRead,
    /// Leaving programming mode.
    Exit,
}

/// How programming mode ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpProbeExit {
    /// It was not entered.
    NotEntered,
    /// An exchange was not completed, so the end was not sent. Turn the radio off
    /// and on.
    RecoveryRequired,
    /// The end was sent but not acknowledged. Turn the radio off and on.
    NotAcknowledged,
    /// The radio acknowledged its end, and starts again.
    Acknowledged,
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
    pub exit: McpProbeExit,
    /// How the probe ended.
    pub outcome: McpProbeOutcome,
}

/// What [`Radio::probe_mcp_gateway_off_until_exit`] has read.
#[derive(Debug)]
pub struct McpGatewayOffProbeReport {
    /// The probe.
    pub probe: McpProbeReport,
    /// DV Gateway Mode before the probe, also when that is why programming mode was
    /// not entered.
    pub gateway_mode: Option<DvGatewayMode>,
}

impl McpProbeReport {
    const fn pending() -> Self {
        Self {
            identity: None,
            entry_reply: None,
            segments: Vec::new(),
            exit: McpProbeExit::NotEntered,
            outcome: McpProbeOutcome::AwaitingCatVerification,
        }
    }

    fn fail(&mut self, stage: McpProbeStage, error: Error) {
        self.outcome = McpProbeOutcome::Failed { stage, error };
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
    /// `should_cancel` is asked before each step; when it returns `true`,
    /// programming mode is left and no more is read. After a part that failed,
    /// nothing more is sent. Await this to its end: when the future is dropped
    /// halfway, the radio has to be turned off and on.
    pub async fn probe_mcp(&mut self, mut should_cancel: impl FnMut() -> bool) -> McpProbeReport {
        let mut report = McpProbeReport::pending();
        if should_cancel() {
            report.outcome = McpProbeOutcome::Cancelled;
            return report;
        }
        if !self.identify_mcp_probe(&mut report).await {
            return report;
        }
        if should_cancel() {
            report.outcome = McpProbeOutcome::Cancelled;
            return report;
        }
        self.finish_mcp_probe(&mut should_cancel, &mut report).await;
        report
    }

    /// [`Self::probe_mcp`] for a radio that can be written.
    ///
    /// The radio has to be one of [`WRITE_TARGETS`](super::WRITE_TARGETS), and DV
    /// Gateway Mode (Menu 650) has to be off. Otherwise programming mode is not
    /// entered, and the report has [`Error::UnsupportedWriteTarget`] or
    /// [`Error::GatewayNotOff`].
    pub async fn probe_mcp_gateway_off_until_exit(
        &mut self,
        mut should_cancel: impl FnMut() -> bool,
    ) -> McpGatewayOffProbeReport {
        let mut report = McpGatewayOffProbeReport {
            probe: McpProbeReport::pending(),
            gateway_mode: None,
        };
        if should_cancel() {
            report.probe.outcome = McpProbeOutcome::Cancelled;
            return report;
        }
        if !self.identify_mcp_probe(&mut report.probe).await {
            return report;
        }
        if let Some(identity) = report
            .probe
            .identity
            .clone()
            .filter(|identity| !identity.is_write_target())
        {
            report.probe.fail(
                McpProbeStage::Identity,
                Error::UnsupportedWriteTarget { actual: identity },
            );
            return report;
        }
        if should_cancel() {
            report.probe.outcome = McpProbeOutcome::Cancelled;
            return report;
        }
        match self.get_dv_gateway_mode().await {
            Ok(mode) => report.gateway_mode = Some(mode),
            Err(error) => {
                report.probe.fail(McpProbeStage::Gateway, error);
                return report;
            }
        }
        if let Some(observed) = report
            .gateway_mode
            .filter(|mode| *mode != DvGatewayMode::Off)
        {
            report
                .probe
                .fail(McpProbeStage::Gateway, Error::GatewayNotOff { observed });
            return report;
        }
        if should_cancel() {
            report.probe.outcome = McpProbeOutcome::Cancelled;
            return report;
        }
        self.finish_mcp_probe(&mut should_cancel, &mut report.probe)
            .await;
        report
    }

    async fn identify_mcp_probe(&mut self, report: &mut McpProbeReport) -> bool {
        match self.identify().await {
            Ok(identity) => {
                report.identity = Some(identity);
                true
            }
            Err(error) => {
                report.fail(McpProbeStage::Identity, error);
                false
            }
        }
    }

    async fn finish_mcp_probe(
        &mut self,
        should_cancel: &mut impl FnMut() -> bool,
        report: &mut McpProbeReport,
    ) {
        let mut session = match self.enter_mcp().await {
            Ok(session) => session,
            Err(error) => {
                report.exit = McpProbeExit::RecoveryRequired;
                report.fail(McpProbeStage::Entry, error);
                return;
            }
        };
        report.entry_reply = Some(session.entry_reply().to_vec());
        report.exit = McpProbeExit::RecoveryRequired;
        for (stage, region) in [
            (McpProbeStage::GlobalRead, Region::const_new(8, 48)),
            (
                McpProbeStage::ProfileRead,
                Region::const_new(327_681, 327_936),
            ),
        ] {
            if should_cancel() {
                report.outcome = McpProbeOutcome::Cancelled;
                break;
            }
            for page in region.pages() {
                match session.read_page(page).await {
                    Ok(data) => report.segments.push(McpProbeSegment { page, data }),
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
        if let Err(error) = session.exit().await {
            report.exit = McpProbeExit::NotAcknowledged;
            report.fail(McpProbeStage::Exit, error);
            return;
        }
        report.exit = McpProbeExit::Acknowledged;
    }
}
