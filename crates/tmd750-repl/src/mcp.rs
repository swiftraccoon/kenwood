//! `mcp`: everything that goes through the memory of the radio, and the files
//! made from it.
//!
//! In programming mode (MCP) the radio reads and writes its memory in pages and
//! does nothing else. A command reads a [`backup`], works out new pages from it
//! without a radio, and hands them to [`page_apply`]; `mcp text set` has a way
//! of its own, [`text_set`]. After every session the program opens the radio
//! again and checks that it answers ([`reconnect`]).

use std::fs::File;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{Parser, Subcommand};
use cli_console::{aeprintln, aprintln};
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::{
    Identity, McpProbeExit, McpProbeOutcome, McpProbeReport, McpProbeSegment, McpProbeStage,
};
use kenwood_transport::Transport;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::AppResult;
use crate::capture::{
    Artifacts, CaptureKind, CaptureTransport, Failure, Recorder, TranscriptSummary, save_report,
};
use reconnect::{Backend, ReadinessVerification, SkipReason, SystemBackend};

mod aprs_history;
pub(crate) mod backup;
mod call_channel;
mod callsign_list;
mod channel_groups;
mod channel_names;
mod channels;
mod dstar_history;
mod dtmf;
#[cfg(test)]
mod eligibility_tests;
mod export;
pub(crate) mod fixed;
mod group_names;
mod link;
mod menu;
mod menu_apply;
mod mic_e;
mod page_apply;
mod position;
mod profile;
pub(crate) mod reconnect;
mod reentry_probe;
mod repeater;
mod restore;
mod settings;
pub(crate) mod snapshot;
mod startup_picture;
mod terminal;
mod text;
mod text_set;
mod vfo;
mod wifi;
#[cfg(test)]
mod workflow_tests;

/// Settings, memory channels, lists and files of the radio.
///
/// `backup` reads the configuration of the radio into a report, and the other
/// commands work on that report. `apply` and `set` write what changes back to
/// the radio. `list`, `names`, `describe`, `show`, `preview`, `compare`,
/// `preflight`, `export`, `dstar-history` and `aprs-history` need no radio.
#[derive(Debug, Parser)]
#[command(
    name = "mcp",
    color = clap::ColorChoice::Never,
    after_help = "Commands that reach the radio need --port PATH in front of mcp, as in \
        tmd750-repl --port /dev/cu.usbmodem101 mcp backup. On macOS backup, probe, menu \
        apply and text set also take --bluetooth there. The radio stops receiving for the \
        session and starts again after it."
)]
struct McpCli {
    #[command(subcommand)]
    command: McpCommand,
}

/// The end of the help of every command that writes to the radio.
const WRITE_HELP: &str = "\
Use --port PATH before mcp with either USB port on macOS or Linux. USB writes need \
firmware 1.02 or 1.03, type K,2,1 and DV Gateway Mode Off (Menu 650).

The radio stops receiving for the session and starts again after it. Before the first \
write, every page is compared with the backup: if one has changed, nothing is written. \
Every written page is read back. Nothing is undone after a failure.

If programming mode may still be active, stop sending commands until normal \
operation is restored. For a possibly written page, do not repeat the command. \
Once the radio is ready, make a fresh backup and compare. After a success, too, \
make a new backup before the next change.";

// The help of a command is the documentation of its request: a comment on the
// variant would take its place.
#[derive(Debug, Subcommand)]
pub(crate) enum McpCommand {
    Backup(backup::BackupRequest),
    Settings(settings::SettingsRequest),
    Restore(restore::RestoreRequest),
    Channels(channels::ChannelsRequest),
    Wifi(wifi::WifiRequest),
    ChannelNames(channel_names::ChannelNamesRequest),
    ChannelGroups(channel_groups::ChannelGroupsRequest),
    GroupNames(group_names::GroupNamesRequest),
    CallChannel(call_channel::CallChannelRequest),
    Vfo(vfo::VfoRequest),
    Repeater(repeater::RepeaterRequest),
    CallsignList(callsign_list::CallsignListRequest),
    Position(position::PositionRequest),
    Dtmf(dtmf::DtmfRequest),
    MicE(mic_e::MicERequest),
    StartupPicture(startup_picture::StartupPictureRequest),
    Export(export::ExportRequest),
    DstarHistory(dstar_history::DstarHistoryRequest),
    AprsHistory(aprs_history::AprsHistoryRequest),
    Menu(menu::MenuRequest),
    Text(text::TextRequest),
    Terminal(terminal::TerminalRequest),
    Probe(ProbeRequest),
    ReentryProbe(reentry_probe::Request),
}

impl McpCommand {
    /// Check that `--port` is there for a command that reaches the radio, because
    /// the program opens the same port again after the session.
    pub(crate) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        match self {
            Self::Text(request) => request.validate_endpoint_selection(explicit_port),
            Self::Settings(request) => request.validate_endpoint_selection(explicit_port),
            Self::Menu(request) => request.validate_endpoint_selection(explicit_port),
            Self::Repeater(request) => request.validate_endpoint_selection(explicit_port),
            Self::ChannelNames(request) => request.validate_endpoint_selection(explicit_port),
            Self::ChannelGroups(request) => request.validate_endpoint_selection(explicit_port),
            Self::Position(request) => request.validate_endpoint_selection(explicit_port),
            Self::CallsignList(request) => request.validate_endpoint_selection(explicit_port),
            Self::CallChannel(request) => request.validate_endpoint_selection(explicit_port),
            Self::MicE(request) => request.validate_endpoint_selection(explicit_port),
            Self::Vfo(request) => request.validate_endpoint_selection(explicit_port),
            Self::Dtmf(request) => request.validate_endpoint_selection(explicit_port),
            Self::GroupNames(request) => request.validate_endpoint_selection(explicit_port),
            Self::StartupPicture(request) => request.validate_endpoint_selection(explicit_port),
            Self::Restore(request) => request.validate_endpoint_selection(explicit_port),
            Self::Channels(request) => request.validate_endpoint_selection(explicit_port),
            Self::Wifi(request) => request.validate_endpoint_selection(explicit_port),
            Self::Terminal(_)
            | Self::Export(_)
            | Self::DstarHistory(_)
            | Self::AprsHistory(_) => Ok(()),
            Self::Probe(_) | Self::Backup(_) | Self::ReentryProbe(_) if explicit_port => Ok(()),
            Self::Probe(_) => Err(Box::new(crate::CommandError(
                "mcp probe requires an explicit --port before mcp; USB paths are not physical radio identities"
                    .to_owned(),
            ))),
            Self::Backup(_) => Err(Box::new(crate::CommandError(
                "mcp backup requires an explicit --port before mcp".to_owned(),
            ))),
            Self::ReentryProbe(_) => Err(Box::new(crate::CommandError(
                "mcp reentry-probe requires an explicit --port before mcp".to_owned(),
            ))),
        }
    }
}

/// Run a command that needs no radio; `None` for the others.
pub(crate) fn run_offline(request: &McpCommand) -> Option<AppResult<()>> {
    match request {
        McpCommand::Text(request) => text::run_offline(request),
        McpCommand::Settings(request) => settings::run_offline(request),
        McpCommand::Menu(request) => menu::run_offline(request),
        McpCommand::Repeater(request) => repeater::run_offline(request),
        McpCommand::ChannelNames(request) => channel_names::run_offline(request),
        McpCommand::ChannelGroups(request) => channel_groups::run_offline(request),
        McpCommand::Position(request) => position::run_offline(request),
        McpCommand::CallsignList(request) => callsign_list::run_offline(request),
        McpCommand::CallChannel(request) => call_channel::run_offline(request),
        McpCommand::MicE(request) => mic_e::run_offline(request),
        McpCommand::Vfo(request) => vfo::run_offline(request),
        McpCommand::Dtmf(request) => dtmf::run_offline(request),
        McpCommand::GroupNames(request) => group_names::run_offline(request),
        McpCommand::StartupPicture(request) => startup_picture::run_offline(request),
        McpCommand::Restore(request) => restore::run_offline(request),
        McpCommand::Channels(request) => channels::run_offline(request),
        McpCommand::Wifi(request) => wifi::run_offline(request),
        McpCommand::Export(request) => Some(export::run(request)),
        McpCommand::DstarHistory(request) => Some(dstar_history::run(request)),
        McpCommand::AprsHistory(request) => Some(aprs_history::run(request)),
        McpCommand::Terminal(request) => Some(terminal::run(request)),
        McpCommand::Probe(_) | McpCommand::ReentryProbe(_) | McpCommand::Backup(_) => None,
    }
}

/// Read 295 bytes, to see that programming mode works.
///
/// Reads 40 bytes at address 8 and 255 bytes at address 327681, leaves
/// programming mode and checks that the radio answers again.
#[derive(Debug, Parser)]
pub(crate) struct ProbeRequest {
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIRECTORY")]
    output: Option<PathBuf>,
}

impl ProbeRequest {
    /// The directory of `--output`.
    pub(crate) fn output(&self) -> Option<&std::path::Path> {
        self.output.as_deref()
    }
}

/// Parse the arguments from `mcp` on.
pub(crate) fn parse(arguments: &[String]) -> Result<McpCommand, clap::Error> {
    Ok(McpCli::try_parse_from(arguments)?.command)
}

#[derive(Debug, Serialize)]
struct Endpoint {
    path: String,
    usb_vendor_id: Option<u16>,
    usb_product_id: Option<u16>,
    cat_baud: std::num::NonZeroU32,
}

#[derive(Debug, Serialize)]
struct ArtifactReport {
    format_version: u8,
    software_version: &'static str,
    started_at_utc: String,
    finished_at_utc: String,
    endpoint: Endpoint,
    transcript: TranscriptSummary,
    probe: Option<ProbeEvidence>,
    open_error: Option<Failure>,
    signal_error: Option<Failure>,
    close_error: Option<Failure>,
    post_exit_verification: ReadinessVerification,
}

#[derive(Debug, Serialize)]
pub(crate) struct ProbeEvidence {
    identity: Option<IdentityEvidence>,
    entry_reply: Option<Vec<u8>>,
    segments: Vec<SegmentEvidence>,
    exit: ExitDisposition,
    outcome: Outcome,
}

impl ProbeEvidence {
    /// Why the read failed. Other fields say whether the transcript and the close
    /// did.
    pub(crate) const fn error(&self) -> Option<&Failure> {
        match &self.outcome {
            Outcome::Failed { error, .. } => Some(error),
            Outcome::AwaitingCatVerification | Outcome::Cancelled => None,
        }
    }

    pub(crate) const fn completed_with_acknowledged_exit(&self) -> bool {
        self.identity.is_some()
            && matches!(self.outcome, Outcome::AwaitingCatVerification)
            && matches!(self.exit, ExitDisposition::Acknowledged)
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct IdentityEvidence {
    model: String,
    firmware: String,
    radio_type: String,
}

impl From<&Identity> for IdentityEvidence {
    fn from(identity: &Identity) -> Self {
        Self {
            model: crate::report_labels::model(identity.model).to_owned(),
            firmware: identity.firmware.to_string(),
            radio_type: identity.radio_type.to_string(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SegmentEvidence {
    address: u32,
    length: usize,
    data: Vec<u8>,
}

impl std::fmt::Debug for SegmentEvidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SegmentEvidence")
            .field("address", &self.address)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

impl From<&McpProbeSegment> for SegmentEvidence {
    fn from(segment: &McpProbeSegment) -> Self {
        Self {
            address: segment.page.address().as_u32(),
            length: segment.page.len(),
            data: segment.data.clone(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ExitDisposition {
    NotEntered,
    RecoveryRequired,
    NotAcknowledged,
    Acknowledged,
}

impl From<McpProbeExit> for ExitDisposition {
    fn from(exit: McpProbeExit) -> Self {
        match exit {
            McpProbeExit::NotEntered => Self::NotEntered,
            McpProbeExit::RecoveryRequired => Self::RecoveryRequired,
            McpProbeExit::NotAcknowledged => Self::NotAcknowledged,
            McpProbeExit::Acknowledged => Self::Acknowledged,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Identity,
    Gateway,
    Entry,
    GlobalRead,
    SlotRead,
    Exit,
}

impl From<McpProbeStage> for Stage {
    fn from(stage: McpProbeStage) -> Self {
        match stage {
            McpProbeStage::Identity => Self::Identity,
            McpProbeStage::Gateway => Self::Gateway,
            McpProbeStage::Entry => Self::Entry,
            McpProbeStage::GlobalRead => Self::GlobalRead,
            McpProbeStage::ProfileRead => Self::SlotRead,
            McpProbeStage::Exit => Self::Exit,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    AwaitingCatVerification,
    Cancelled,
    Failed { stage: Stage, error: Failure },
}

impl From<&McpProbeReport> for ProbeEvidence {
    fn from(report: &McpProbeReport) -> Self {
        Self {
            identity: report.identity.as_ref().map(IdentityEvidence::from),
            entry_reply: report.entry_reply.clone(),
            segments: report.segments.iter().map(SegmentEvidence::from).collect(),
            exit: report.exit.into(),
            outcome: match &report.outcome {
                McpProbeOutcome::AwaitingCatVerification => Outcome::AwaitingCatVerification,
                McpProbeOutcome::Cancelled => Outcome::Cancelled,
                McpProbeOutcome::Failed { stage, error } => Outcome::Failed {
                    stage: (*stage).into(),
                    error: Failure::from_error(error),
                },
            },
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum ProbeError {
    #[error("MCP capture could not be reserved: {source}")]
    Capture { source: io::Error },
    #[error("MCP probe did not complete successfully; inspect {report}")]
    Incomplete { report: PathBuf },
    #[error("could not finish MCP report: {source}; the transcript may be partial")]
    Report { source: io::Error },
}

/// A write over native Bluetooth, worked out before a radio is looked for. It
/// goes to the radio of its backup only.
pub(crate) struct NativeWrite<'a>(NativeWriteKind<'a>);

enum NativeWriteKind<'a> {
    Text(&'a text_set::SetRequest, text_set::NativePrepared),
    Menu(
        &'a menu::ApplyRequest,
        kenwood_tmd750::MenuUpdatePlan,
        kenwood_transport::bluetooth::BluetoothAddress,
    ),
}

impl McpCommand {
    /// Work out `mcp text set` or `mcp menu apply` from a backup that was made over
    /// native Bluetooth. Every other command fails.
    pub(crate) fn prepare_native_write(&self) -> AppResult<NativeWrite<'_>> {
        if !cfg!(target_os = "macos") {
            return Err(Box::new(crate::CommandError(
                "native Bluetooth is currently available only on macOS".to_owned(),
            )));
        }
        match self {
            Self::Text(request) => {
                let (request, prepared) = request.prepare_native()?;
                Ok(NativeWrite(NativeWriteKind::Text(request, prepared)))
            }
            Self::Menu(request) => {
                let (request, plan, address) = request.prepare_native()?;
                Ok(NativeWrite(NativeWriteKind::Menu(request, plan, address)))
            }
            _ => Err(Box::new(crate::CommandError(
                "native Bluetooth writes are mcp text set and mcp menu apply".to_owned(),
            ))),
        }
    }
}

/// Run `write` over native Bluetooth. It fails when `endpoint` is not the radio
/// of the backup.
pub(crate) async fn run_native_write(
    endpoint: &crate::native::Endpoint,
    write: NativeWrite<'_>,
) -> AppResult<()> {
    match write.0 {
        NativeWriteKind::Text(request, prepared) => {
            text_set::run_native(endpoint, prepared, request).await
        }
        NativeWriteKind::Menu(request, plan, address) => {
            menu_apply::run_native(endpoint, &plan, &address, request).await
        }
    }
}

/// Run a command over the USB port `endpoint`.
pub(crate) async fn run(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &McpCommand,
) -> AppResult<()> {
    match request {
        McpCommand::Probe(request) => run_probe(endpoint, baud, request).await,
        McpCommand::ReentryProbe(request) => reentry_probe::run(endpoint, baud, request).await,
        McpCommand::Backup(request) => backup::run(endpoint, baud, request).await,
        McpCommand::Text(request) => text::run_selected(endpoint, baud, request).await,
        McpCommand::Settings(request) => settings::run_selected(endpoint, baud, request).await,
        McpCommand::Menu(request) => menu::run_selected(endpoint, baud, request).await,
        McpCommand::Repeater(request) => repeater::run_selected(endpoint, baud, request).await,
        McpCommand::ChannelNames(request) => {
            channel_names::run_selected(endpoint, baud, request).await
        }
        McpCommand::ChannelGroups(request) => {
            channel_groups::run_selected(endpoint, baud, request).await
        }
        McpCommand::Position(request) => position::run_selected(endpoint, baud, request).await,
        McpCommand::StartupPicture(request) => {
            startup_picture::run_selected(endpoint, baud, request).await
        }
        McpCommand::CallsignList(request) => {
            callsign_list::run_selected(endpoint, baud, request).await
        }
        McpCommand::CallChannel(request) => {
            call_channel::run_selected(endpoint, baud, request).await
        }
        McpCommand::MicE(request) => mic_e::run_selected(endpoint, baud, request).await,
        McpCommand::Vfo(request) => vfo::run_selected(endpoint, baud, request).await,
        McpCommand::Dtmf(request) => dtmf::run_selected(endpoint, baud, request).await,
        McpCommand::GroupNames(request) => group_names::run_selected(endpoint, baud, request).await,
        McpCommand::Restore(request) => restore::run_selected(endpoint, baud, request).await,
        McpCommand::Channels(request) => channels::run_selected(endpoint, baud, request).await,
        McpCommand::Wifi(request) => wifi::run_selected(endpoint, baud, request).await,
        McpCommand::Export(request) => export::run(request),
        McpCommand::DstarHistory(request) => dstar_history::run(request),
        McpCommand::AprsHistory(request) => aprs_history::run(request),
        McpCommand::Terminal(request) => terminal::run(request),
    }
}

async fn run_probe(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ProbeRequest,
) -> AppResult<()> {
    let cancelled = Arc::new(AtomicBool::new(false));
    let artifacts = Artifacts::create(
        CaptureKind::Mcp,
        request.output.as_deref(),
        Arc::clone(&cancelled),
    )
    .map_err(|source| ProbeError::Capture { source })?;
    let post_exit = artifacts
        .reserve_post_exit(Arc::clone(&cancelled))
        .map_err(|source| ProbeError::Capture { source })?;
    aprintln!("MCP capture: {}.", artifacts.directory.display());
    aprintln!("Fixed MCP reads only; no settings writes. Ctrl-C requests safe cancellation.");
    aprintln!("Programming mode temporarily interrupts normal radio operation.");
    let started_at_utc = OffsetDateTime::now_utc().format(&Rfc3339)?;
    let Artifacts {
        directory,
        transcript,
    } = artifacts;
    let mut backend = SystemBackend::new();
    let (result, signal_error) = finish_on_interrupt(
        run_workflow(
            &mut backend,
            endpoint,
            baud,
            WorkflowCaptures {
                original: transcript,
                post_exit,
            },
            &cancelled,
        ),
        tokio::signal::ctrl_c(),
        &cancelled,
    )
    .await;
    print_workflow_result(&result);
    let report = ArtifactReport {
        format_version: 3,
        software_version: env!("CARGO_PKG_VERSION"),
        started_at_utc,
        finished_at_utc: OffsetDateTime::now_utc().format(&Rfc3339)?,
        endpoint: Endpoint {
            path: endpoint.path.clone(),
            usb_vendor_id: endpoint.vid,
            usb_product_id: endpoint.pid,
            cat_baud: baud,
        },
        transcript: result.transcript,
        probe: result.probe.as_ref().map(ProbeEvidence::from),
        open_error: result.open_error,
        signal_error,
        close_error: result.close_error,
        post_exit_verification: result.post_exit,
    };
    let report_path = directory.join("report.json");
    save_report(&report_path, &report).map_err(|source| ProbeError::Report { source })?;
    aprintln!("MCP report: {}.", report_path.display());
    if report.succeeded() {
        Ok(())
    } else {
        Err(Box::new(ProbeError::Incomplete {
            report: report_path,
        }))
    }
}

impl ArtifactReport {
    const fn succeeded(&self) -> bool {
        self.open_error.is_none()
            && self.signal_error.is_none()
            && self.close_error.is_none()
            && self.transcript.complete
            && match &self.probe {
                Some(probe) => {
                    matches!(probe.outcome, Outcome::AwaitingCatVerification)
                        && matches!(probe.exit, ExitDisposition::Acknowledged)
                        && self.post_exit_verification.succeeded()
                }
                None => false,
            }
    }
}

#[derive(Debug)]
struct WorkflowCaptures {
    original: Recorder<File>,
    post_exit: Recorder<File>,
}

#[derive(Debug)]
struct WorkflowResult {
    probe: Option<McpProbeReport>,
    transcript: TranscriptSummary,
    open_error: Option<Failure>,
    close_error: Option<Failure>,
    post_exit: ReadinessVerification,
}

async fn run_workflow(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    captures: WorkflowCaptures,
    cancelled: &AtomicBool,
) -> WorkflowResult {
    let WorkflowCaptures {
        mut original,
        post_exit,
    } = captures;
    let mut result = WorkflowResult {
        probe: None,
        transcript: original.summary(),
        open_error: None,
        close_error: None,
        post_exit: ReadinessVerification::skipped(
            SkipReason::OriginalOpenFailed,
            post_exit.summary(),
        ),
    };
    if cancelled.load(Ordering::Relaxed) {
        result.probe = Some(McpProbeReport {
            identity: None,
            entry_reply: None,
            segments: Vec::new(),
            exit: McpProbeExit::NotEntered,
            outcome: McpProbeOutcome::Cancelled,
        });
        result.post_exit =
            ReadinessVerification::skipped(SkipReason::Cancelled, post_exit.summary());
        return result;
    }
    if let Err(error) =
        reconnect::settle_before_entry(backend, endpoint, &mut original, cancelled).await
    {
        result.open_error = Some(Failure::from_error(&error));
        result.transcript = original.summary();
        return result;
    }
    let transport = match backend.open(endpoint, baud) {
        Ok(transport) => transport,
        Err(error) => {
            result.open_error = Some(Failure::from_error(&error));
            return result;
        }
    };
    let observed = fixed::observe(
        CaptureTransport::required(transport, original),
        fixed::Admission::FixedIdentity,
        cancelled,
    )
    .await;
    result.close_error = observed.close_error;
    result.transcript = observed.transcript;
    let Some(probe) = observed.probe else {
        return result;
    };
    result.post_exit = match verification_eligibility(
        &probe,
        result.close_error.as_ref(),
        &result.transcript,
        cancelled,
    ) {
        Ok(identity) => {
            reconnect::verify_readiness(backend, endpoint, baud, identity, post_exit, cancelled)
                .await
        }
        Err(reason) => ReadinessVerification::skipped(reason, post_exit.summary()),
    };
    result.probe = Some(probe);
    result
}

fn verification_eligibility<'a>(
    probe: &'a McpProbeReport,
    close_error: Option<&Failure>,
    transcript: &TranscriptSummary,
    cancelled: &AtomicBool,
) -> Result<&'a Identity, SkipReason> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(SkipReason::Cancelled);
    }
    if close_error.is_some() {
        return Err(SkipReason::OriginalCloseFailed);
    }
    if !transcript.complete {
        return Err(SkipReason::OriginalCaptureIncomplete);
    }
    if !matches!(probe.outcome, McpProbeOutcome::AwaitingCatVerification)
        || probe.exit != McpProbeExit::Acknowledged
        || probe.segments.len() != 2
        || !probe.segments.iter().zip([(8, 40), (327_681, 255)]).all(
            |(segment, (address, length))| {
                segment.page.address().as_u32() == address
                    && segment.page.len() == length
                    && segment.data.len() == length
            },
        )
    {
        return Err(SkipReason::OriginalProbeIncomplete);
    }
    probe
        .identity
        .as_ref()
        .ok_or(SkipReason::OriginalProbeIncomplete)
}

/// Time for a connection to close.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

async fn close_transport(transport: &mut impl Transport) -> Option<Failure> {
    match tokio::time::timeout(CLOSE_TIMEOUT, transport.close()).await {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(Failure::from_error(&error)),
        Err(error) => Some(Failure::from_error(&error)),
    }
}

/// Wait for `probe`, and set `cancelled` when `signal` comes before its end.
///
/// `probe` always runs to its end, so that no exchange with the radio is cut
/// off. Returns its output and the error of the signal handler, if there is
/// one.
pub(crate) async fn finish_on_interrupt<F, S>(
    probe: F,
    signal: S,
    cancelled: &AtomicBool,
) -> (F::Output, Option<Failure>)
where
    F: Future,
    S: Future<Output = io::Result<()>>,
{
    tokio::pin!(probe);
    tokio::pin!(signal);
    tokio::select! {
        biased;
        signal_result = &mut signal => {
            cancelled.store(true, Ordering::Relaxed);
            aprintln!(
                "Cancellation requested. Finishing complete exchanges and any required restoration or exit verification."
            );
            (probe.await, signal_result.err().as_ref().map(|error| Failure::from_error(error)))
        }
        result = &mut probe => (result, None),
    }
}

fn print_workflow_result(result: &WorkflowResult) {
    if let Some(error) = &result.open_error {
        aeprintln!("Original MCP connection could not be opened: {error}");
    }
    if let Some(error) = &result.close_error {
        aeprintln!("Original MCP connection close failed: {error}");
    }
    if let Some(probe) = &result.probe {
        print_probe_result(probe);
    }
    if result.post_exit.succeeded() {
        aprintln!("Fresh CAT connection verified: selected USB endpoint and identity tuple match.");
    } else {
        aeprintln!(
            "Post-exit verification did not complete: {}. No further radio commands will be sent; inspect the report before reconnecting.",
            result.post_exit.outcome
        );
    }
}

fn print_probe_result(report: &McpProbeReport) {
    match &report.outcome {
        McpProbeOutcome::AwaitingCatVerification => aprintln!(
            "MCP fragments and exit ACK captured. The original connection is closed without further CAT; the fresh connection is reported separately."
        ),
        McpProbeOutcome::Cancelled => {
            aprintln!("MCP probe cancelled at a complete exchange boundary.");
        }
        McpProbeOutcome::Failed { stage, error } => {
            aeprintln!("MCP probe failed at {stage:?}: {error}");
        }
    }
    if matches!(
        report.exit,
        McpProbeExit::RecoveryRequired | McpProbeExit::NotAcknowledged
    ) {
        aeprintln!(
            "MCP framing is uncertain. Stop using this connection. No recovery commands or automatic retry will be sent."
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_tmd750::{Address, McpProbeSegment, Page};
    use std::error::Error as StdError;
    use tokio::sync::oneshot;

    type TestResult = Result<(), Box<dyn StdError + Send + Sync>>;

    #[test]
    fn parser_preserves_capture_path_and_rejects_write_surface() -> TestResult {
        let arguments = ["mcp", "probe", "--output", "Mixed Case/Capture One"].map(str::to_owned);
        let McpCommand::Probe(request) = parse(&arguments)? else {
            return Err("expected probe request".into());
        };
        assert_eq!(
            request.output,
            Some(PathBuf::from("Mixed Case/Capture One"))
        );
        for arguments in [
            vec!["mcp", "write"],
            vec!["mcp", "probe", "--address", "8"],
            vec!["mcp", "probe", "--force"],
        ] {
            assert!(
                parse(&arguments.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err(),
                "probe must expose neither writes nor arbitrary reads"
            );
        }
        Ok(())
    }

    #[test]
    fn fresh_verification_requires_an_explicit_endpoint() -> TestResult {
        let request = parse(&["mcp", "probe"].map(str::to_owned))?;
        assert!(
            request.validate_endpoint_selection(false).is_err(),
            "every probe requires explicit endpoint selection before reconnecting"
        );
        request.validate_endpoint_selection(true)?;
        assert!(
            parse(&["mcp", "probe", "--verify-reconnect"].map(str::to_owned)).is_err(),
            "the check after the session always runs and has no option"
        );
        Ok(())
    }

    #[test]
    fn backup_requires_explicit_endpoint_and_has_no_arbitrary_write_surface() -> TestResult {
        let request = parse(&["mcp", "backup"].map(str::to_owned))?;
        assert!(
            request.validate_endpoint_selection(false).is_err(),
            "backup reconnect must be explicitly pinned"
        );
        request.validate_endpoint_selection(true)?;
        for option in ["--address", "--force", "--write", "--startup-bitmap"] {
            assert!(
                parse(&["mcp", "backup", option].map(str::to_owned)).is_err(),
                "backup cannot expose {option}"
            );
        }
        Ok(())
    }

    #[test]
    fn offline_text_dispatch_requires_no_endpoint() -> TestResult {
        let request = parse(&["mcp", "text", "list"].map(str::to_owned))?;
        request.validate_endpoint_selection(false)?;
        run_offline(&request).ok_or("text must dispatch before discovery")??;
        assert!(
            run_offline(&parse(&["mcp", "backup"].map(str::to_owned))?).is_none(),
            "backup must stay on explicit hardware branch"
        );
        Ok(())
    }

    #[tokio::test]
    async fn interruption_finishes_the_in_flight_probe() -> TestResult {
        let cancelled = AtomicBool::new(false);
        let completed = AtomicBool::new(false);
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let probe = async {
            entered_tx
                .send(())
                .map_err(|()| "probe marker receiver dropped")?;
            release_rx.await?;
            tokio::task::yield_now().await;
            assert!(
                cancelled.load(Ordering::Relaxed),
                "interruption must reach the boundary callback"
            );
            completed.store(true, Ordering::Relaxed);
            Ok::<_, Box<dyn StdError + Send + Sync>>(17)
        };
        let signal = async {
            entered_rx.await.map_err(io::Error::other)?;
            release_tx
                .send(())
                .map_err(|()| io::Error::other("probe was dropped"))?;
            Ok(())
        };
        let (result, signal_error) = finish_on_interrupt(probe, signal, &cancelled).await;
        assert_eq!(result?, 17);
        assert!(
            completed.load(Ordering::Relaxed),
            "probe must finish instead of being cancelled by drop"
        );
        assert!(
            signal_error.is_none(),
            "successful interruption must not invent a signal error"
        );
        Ok(())
    }

    #[tokio::test]
    async fn signal_registration_failure_still_finishes_probe() {
        let cancelled = AtomicBool::new(false);
        let completed = AtomicBool::new(false);
        let probe = async {
            assert!(
                cancelled.load(Ordering::Relaxed),
                "signal failure requests cooperative cancellation"
            );
            completed.store(true, Ordering::Relaxed);
        };
        let ((), error) = finish_on_interrupt(
            probe,
            std::future::ready(Err(io::Error::other("signal registration failed"))),
            &cancelled,
        )
        .await;
        assert!(error.is_some(), "signal failure must appear in the report");
        assert!(
            completed.load(Ordering::Relaxed),
            "cleanup must run despite signal failure"
        );
    }

    #[test]
    fn partial_evidence_serializes_without_inventing_image_bytes() -> TestResult {
        let report = McpProbeReport {
            identity: None,
            entry_reply: Some(b"0M".to_vec()),
            segments: vec![McpProbeSegment {
                page: Page::new(Address::new(8)?, 40)?,
                data: vec![0x42; 40],
            }],
            exit: McpProbeExit::RecoveryRequired,
            outcome: McpProbeOutcome::Failed {
                stage: McpProbeStage::ProfileRead,
                error: kenwood_transport::TransportError::Read(io::Error::other(
                    "USB disconnected mid-page",
                ))
                .into(),
            },
        };
        let json = serde_json::to_value(ProbeEvidence::from(&report))?;
        let segments = json
            .get("segments")
            .and_then(serde_json::Value::as_array)
            .ok_or("serialized segments missing")?;
        assert_eq!(segments.len(), 1);
        let segment = segments.first().ok_or("first segment missing")?;
        assert_eq!(segment.get("address"), Some(&serde_json::json!(8)));
        assert_eq!(segment.get("length"), Some(&serde_json::json!(40)));
        assert_eq!(
            segment.get("data"),
            Some(&serde_json::json!(vec![0x42; 40]))
        );
        assert_eq!(
            json.get("exit"),
            Some(&serde_json::json!("recovery_required"))
        );
        let outcome = json.get("outcome").ok_or("serialized outcome missing")?;
        assert_eq!(outcome.get("status"), Some(&serde_json::json!("failed")));
        assert_eq!(outcome.get("stage"), Some(&serde_json::json!("slot_read")));
        assert!(
            outcome.to_string().contains("USB disconnected mid-page"),
            "the original transport cause must survive serialization"
        );
        Ok(())
    }
}
