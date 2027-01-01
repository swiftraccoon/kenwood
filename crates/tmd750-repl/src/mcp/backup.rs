//! `mcp backup` over USB. Over native Bluetooth, [`crate::native::workflow`]
//! does it.
//!
//! One programming session reads the pages. After it the radio must answer over
//! a new connection, or the backup counts as incomplete and no command takes
//! it.

use std::fs::File;
use std::future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use cli_console::{aeprintln, aprintln};
use kenwood_tmd750::radio::Progress;
use kenwood_tmd750::radio::backup::{McpBackupOutcome, McpBackupReport, McpBackupStage};
use kenwood_tmd750::radio::programming::SessionExit;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::{Identity, MemoryPart, Profile, Radio};
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::task::JoinHandle;

use super::reconnect::{self, Backend, ReadinessVerification, SkipReason, SystemBackend};
use super::{
    Endpoint, Failure, IdentityEvidence, POWER_CYCLE, SegmentEvidence, close_transport,
    finish_on_interrupt, other_ports, print_in_background, wlan,
};
use crate::capture::{
    Artifacts, CaptureKind, CaptureTransport, Recorder, TranscriptSummary, save_report,
};
use crate::{AppResult, CommandError};

/// The `format_version` of a backup report, over USB and over native Bluetooth.
///
/// A change of the report raises it, and [`super::snapshot`] reads no other.
pub(crate) const REPORT_FORMAT: u8 = 5;

/// The separate USB report that includes saved Wi-Fi passwords.
pub(super) const WIFI_OPERATION: &str = "wifi_backup";
pub(super) const WIFI_FORMAT: u8 = 2;

/// Read the configuration of the radio into a report.
///
/// Reads the settings of all six profiles, the memory channels and the lists:
/// 1138 pages, 289,968 bytes. Writes nothing to the radio. The report,
/// `report.json`, is what the other `mcp` commands read. It can hold callsigns,
/// messages and positions.
///
/// It does not depend on DV Gateway Mode (Menu 650), but use a connection that
/// takes commands: the one that carries the D-STAR data takes none.
#[derive(Debug, Parser)]
pub(crate) struct BackupRequest {
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIRECTORY")]
    output: Option<PathBuf>,
    /// Also read the GPS position memory; USB only.
    #[arg(long)]
    position_memory: bool,
    /// Include saved networks and plaintext passwords in a private USB
    /// backup for `mcp wifi` only. Protect the report and transcripts.
    #[arg(long, conflicts_with_all = ["position_memory", "startup_pictures"])]
    access_points: bool,
    /// Also read the start-up pictures of all profiles, which takes about two
    /// minutes more; USB only, and with WLAN off.
    #[arg(long)]
    startup_pictures: bool,
}

impl BackupRequest {
    /// The directory of `--output`.
    pub(crate) fn output(&self) -> Option<&Path> {
        self.output.as_deref()
    }

    /// What the backup reads.
    pub(crate) const fn scope(&self) -> Scope {
        Scope {
            position_memory: self.position_memory,
            access_points: self.access_points,
            startup_pictures: self.startup_pictures,
        }
    }
}

/// What a backup reads besides the standard configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Scope {
    position_memory: bool,
    access_points: bool,
    startup_pictures: bool,
}

impl Scope {
    /// Nothing.
    pub(crate) const STANDARD: Self = Self {
        position_memory: false,
        access_points: false,
        startup_pictures: false,
    };

    fn parts(self) -> Vec<MemoryPart> {
        let mut parts = Vec::new();
        parts.extend(self.access_points.then_some(MemoryPart::AccessPoints));
        parts.extend(self.position_memory.then_some(MemoryPart::PositionMemory));
        parts.extend(self.startup_pictures.then(pictures).into_iter().flatten());
        parts
    }

    /// The `scope` of the report.
    const fn label(self) -> &'static str {
        if self.access_points {
            return "standard_configuration_and_access_points";
        }
        match (self.position_memory, self.startup_pictures) {
            (false, false) => {
                "standard_configuration_without_startup_screen; unread gaps are absent, not zero-filled"
            }
            (true, false) => {
                "standard_configuration_and_position_memory_without_startup_screen; unread gaps are absent, not zero-filled"
            }
            (false, true) => {
                "standard_configuration_and_startup_pictures; unread gaps are absent, not zero-filled"
            }
            (true, true) => {
                "standard_configuration_position_memory_and_startup_pictures; unread gaps are absent, not zero-filled"
            }
        }
    }

    /// What is read, inside a sentence.
    const fn noun(self) -> &'static str {
        if self.access_points {
            return "the standard configuration and Wi-Fi networks including plaintext passwords";
        }
        match (self.position_memory, self.startup_pictures) {
            (false, false) => "the standard configuration",
            (true, false) => "the standard configuration and the GPS position memory",
            (false, true) => "the standard configuration and the start-up pictures",
            (true, true) => {
                "the standard configuration, the GPS position memory and the start-up pictures"
            }
        }
    }
}

/// The start-up pictures of all profiles.
fn pictures() -> [MemoryPart; 6] {
    Profile::ALL.map(MemoryPart::StartupPicture)
}

/// What a session read, for the report over USB and over native Bluetooth.
#[derive(Debug, Serialize)]
pub(crate) struct BackupEvidence {
    identity: Option<IdentityEvidence>,
    entry_reply: Option<Vec<u8>>,
    segments: Vec<SegmentEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    position_memory: Option<Vec<SegmentEvidence>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    access_points: Option<Vec<SegmentEvidence>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    startup_pictures: Option<Vec<SegmentEvidence>>,
    exit: super::ExitDisposition,
    complete_configuration: bool,
    outcome: BackupOutcome,
}

impl BackupEvidence {
    /// Whether every page of the standard configuration is there and the radio has
    /// left programming mode.
    pub(crate) const fn has_complete_configuration(&self) -> bool {
        self.complete_configuration
    }

    /// How many pages were read.
    pub(crate) const fn page_count(&self) -> usize {
        self.segments.len()
    }

    /// Why the read failed. Other fields say whether the transcript and the close
    /// did.
    pub(crate) const fn error(&self) -> Option<&Failure> {
        match &self.outcome {
            BackupOutcome::WlanOn { error, .. } | BackupOutcome::Failed { error, .. } => {
                Some(error)
            }
            BackupOutcome::AwaitingCatVerification | BackupOutcome::Cancelled => None,
        }
    }
}

/// Why nothing was read with WLAN on in `profile`, and what to do.
fn with_wlan_on(profile: Profile) -> CommandError {
    CommandError(format!(
        "{}, or make a backup without --startup-pictures at the USB port of the main unit",
        wlan::refusal(profile)
    ))
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum BackupOutcome {
    AwaitingCatVerification,
    Cancelled,
    /// In the profile with this number, which is in use. Nothing was read.
    WlanOn {
        slot: u8,
        error: Failure,
    },
    Failed {
        stage: BackupStage,
        error: Failure,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum BackupStage {
    Identity,
    Entry,
    Wlan,
    Read { address: u32, length: usize },
    Exit,
}

impl From<McpBackupStage> for BackupStage {
    fn from(stage: McpBackupStage) -> Self {
        match stage {
            McpBackupStage::Identity => Self::Identity,
            McpBackupStage::Entry => Self::Entry,
            McpBackupStage::Wlan => Self::Wlan,
            McpBackupStage::Read { page } => Self::Read {
                address: page.address().as_u32(),
                length: page.len(),
            },
            McpBackupStage::Exit { .. } => Self::Exit,
        }
    }
}

impl From<&McpBackupReport> for BackupEvidence {
    fn from(report: &McpBackupReport) -> Self {
        let read = |parts: &[MemoryPart]| {
            let pages = parts.iter().flat_map(|part| report.pages_of(*part));
            let pages: Vec<SegmentEvidence> = pages.map(SegmentEvidence::from).collect();
            (!pages.is_empty()).then_some(pages)
        };
        Self {
            identity: report.identity.as_ref().map(IdentityEvidence::from),
            entry_reply: report.entry_reply.clone(),
            segments: report.segments.iter().map(SegmentEvidence::from).collect(),
            position_memory: read(&[MemoryPart::PositionMemory]),
            access_points: read(&[MemoryPart::AccessPoints]),
            startup_pictures: read(&pictures()),
            exit: report.exit.into(),
            complete_configuration: report.has_complete_configuration(),
            outcome: match &report.outcome {
                McpBackupOutcome::AwaitingCatVerification => BackupOutcome::AwaitingCatVerification,
                McpBackupOutcome::Cancelled => BackupOutcome::Cancelled,
                McpBackupOutcome::WlanOn(profile) => BackupOutcome::WlanOn {
                    slot: profile.index(),
                    error: Failure::from_error(&with_wlan_on(*profile)),
                },
                McpBackupOutcome::Failed { stage, error } => BackupOutcome::Failed {
                    stage: (*stage).into(),
                    error: Failure::from_error(error),
                },
            },
        }
    }
}

/// The report of a backup, complete or not.
#[derive(Debug, Serialize)]
pub(super) struct ArtifactReport {
    format_version: u8,
    operation: &'static str,
    software_version: &'static str,
    started_at_utc: String,
    finished_at_utc: String,
    endpoint: Endpoint,
    scope: &'static str,
    transcript: TranscriptSummary,
    backup: Option<BackupEvidence>,
    open_error: Option<Failure>,
    close_error: Option<Failure>,
    signal_error: Option<Failure>,
    post_exit_verification: ReadinessVerification,
}

impl ArtifactReport {
    /// The report of `result`.
    pub(super) fn new(
        endpoint: &SerialCandidate,
        baud: std::num::NonZeroU32,
        started_at_utc: String,
        finished_at_utc: String,
        result: WorkflowResult,
        signal_error: Option<Failure>,
    ) -> Self {
        let (operation, format_version) = if result.scope.access_points {
            (WIFI_OPERATION, WIFI_FORMAT)
        } else {
            ("configuration_backup", REPORT_FORMAT)
        };
        Self {
            format_version,
            operation,
            software_version: env!("CARGO_PKG_VERSION"),
            started_at_utc,
            finished_at_utc,
            endpoint: Endpoint {
                path: endpoint.path.clone(),
                usb_vendor_id: endpoint.vid,
                usb_product_id: endpoint.pid,
                cat_baud: baud,
            },
            scope: result.scope.label(),
            transcript: result.transcript,
            backup: result.backup.as_ref().map(BackupEvidence::from),
            open_error: result.open_error,
            close_error: result.close_error,
            signal_error,
            post_exit_verification: result.post_exit,
        }
    }
}

/// Make a backup over USB. After a failure the report has the pages that were
/// read.
pub(super) async fn run(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &BackupRequest,
) -> AppResult<()> {
    let cancelled = Arc::new(AtomicBool::new(false));
    let artifacts = Artifacts::create(
        CaptureKind::Mcp,
        request.output.as_deref(),
        Arc::clone(&cancelled),
    )?;
    let post_exit = artifacts.reserve_post_exit(Arc::clone(&cancelled))?;
    aprintln!(
        "MCP configuration capture: {}.",
        artifacts.directory.display()
    );
    aprintln!(
        "Reading {}; no settings writes. Normal operation pauses during programming.",
        request.scope().noun()
    );
    aprintln!("Ctrl-C requests cancellation after the current complete exchange.");
    let started_at_utc = OffsetDateTime::now_utc().format(&Rfc3339)?;
    let Artifacts {
        directory,
        transcript,
    } = artifacts;
    let (result, signal_error) = finish_on_interrupt(
        run_workflow(
            &mut SystemBackend::new(endpoint),
            endpoint,
            baud,
            request.scope(),
            transcript,
            post_exit,
            &cancelled,
        ),
        crate::end_signal::received(),
        &cancelled,
    )
    .await;
    let succeeded = result.succeeded() && signal_error.is_none();
    print_result(&result);
    let report = ArtifactReport::new(
        endpoint,
        baud,
        started_at_utc,
        OffsetDateTime::now_utc().format(&Rfc3339)?,
        result,
        signal_error,
    );
    let report_path = directory.join("report.json");
    save_report(&report_path, &report)?;
    aprintln!("Configuration report: {}.", report_path.display());
    if succeeded {
        aprintln!("Backup of {} complete.", request.scope().noun());
        Ok(())
    } else {
        Err(Box::new(CommandError(format!(
            "MCP backup incomplete; capture retained in {}",
            directory.display()
        ))))
    }
}

#[derive(Debug)]
pub(super) struct WorkflowResult {
    pub(super) scope: Scope,
    pub(super) backup: Option<McpBackupReport>,
    pub(super) transcript: TranscriptSummary,
    pub(super) open_error: Option<Failure>,
    pub(super) close_error: Option<Failure>,
    pub(super) post_exit: ReadinessVerification,
}

impl WorkflowResult {
    pub(super) fn succeeded(&self) -> bool {
        self.open_error.is_none()
            && self.close_error.is_none()
            && self.transcript.complete
            && self.backup.as_ref().is_some_and(|backup| {
                let parts = self.scope.parts();
                backup.has_complete_configuration()
                    && parts.into_iter().all(|part| backup.has_complete(part))
            })
            && self.post_exit.succeeded()
    }
}

pub(super) async fn run_workflow(
    backend: &mut impl Backend,
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    scope: Scope,
    mut original: Recorder<File>,
    post_exit: Recorder<File>,
    cancelled: &AtomicBool,
) -> WorkflowResult {
    let mut result = WorkflowResult {
        scope,
        backup: None,
        transcript: original.summary(),
        open_error: None,
        close_error: None,
        post_exit: ReadinessVerification::skipped(SkipReason::Cancelled, post_exit.summary()),
    };
    if cancelled.load(Ordering::Relaxed) {
        return result;
    }
    let ready = other_ports::settle_and_hold(backend, endpoint, baud, &mut original, cancelled);
    let (settled, mut others) = match ready.await {
        Ok(ready) => ready,
        Err(failure) => {
            result.open_error = Some(failure);
            result.transcript = original.summary();
            result.post_exit =
                ReadinessVerification::skipped(SkipReason::OriginalOpenFailed, post_exit.summary());
            return result;
        }
    };
    let transport = match backend.open(&settled, baud) {
        Ok(transport) => transport,
        Err(error) => {
            result.open_error = Some(Failure::from_error(&error));
            result.transcript = original.summary();
            result.post_exit =
                ReadinessVerification::skipped(SkipReason::OriginalOpenFailed, post_exit.summary());
            return result;
        }
    };
    let mut radio = Radio::new(CaptureTransport::new(transport, original));
    let should_cancel = || cancelled.load(Ordering::Relaxed);
    let parts = scope.parts();
    let mut counts = PageCounts::default();
    let progress = |progress| {
        counts.print(progress);
        future::ready(())
    };
    let mut backup = radio
        .backup_mcp_with_parts_until_exit(endpoint.interface(), &parts, should_cancel, progress)
        .await;
    let (mut transport, has_ended) = others.end_if_lost(radio).await;
    if has_ended {
        backup.mark_ended_elsewhere();
    }
    result.close_error = close_transport(&mut transport).await;
    others.close().await;
    counts.finish().await;
    result.transcript = transport.into_recorder().summary();
    result.post_exit = match verification_eligibility(
        &backup,
        result.close_error.as_ref(),
        &result.transcript,
        cancelled,
    ) {
        Ok(identity) => {
            reconnect::verify_readiness(
                backend, endpoint, baud, identity, None, post_exit, cancelled,
            )
            .await
        }
        Err(reason) => ReadinessVerification::skipped(reason, post_exit.summary()),
    };
    result.backup = Some(backup);
    result
}

/// Prints page counts while the session goes on. At the port of the main unit
/// WLAN can be on, and then the radio can stay silent after a session that
/// waited for the terminal.
#[derive(Debug, Default)]
struct PageCounts(Option<JoinHandle<()>>);

impl PageCounts {
    /// Print the [`page_count`] of `progress` after those before it.
    fn print(&mut self, progress: Progress) {
        let Some(line) = page_count(progress) else {
            return;
        };
        let before = self.0.take();
        self.0 = Some(tokio::spawn(async move {
            if let Some(before) = before {
                let _printed = before.await;
            }
            print_in_background(line).await;
        }));
    }

    /// Wait until all are printed.
    async fn finish(self) {
        if let Some(last) = self.0 {
            let _printed = last.await;
        }
    }
}

/// Print the [`page_count`] of `progress`.
pub(crate) async fn print_progress(progress: Progress) {
    if let Some(line) = page_count(progress) {
        print_in_background(line).await;
    }
}

/// The line for the first, every 64th and the last page.
fn page_count(progress: Progress) -> Option<String> {
    let Progress { done, total } = progress;
    let is_told = done == 1 || done.is_multiple_of(64) || done == total;
    is_told.then(|| format!("Configuration pages: {done}/{total}."))
}

fn verification_eligibility<'a>(
    backup: &'a McpBackupReport,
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
    if !backup.has_complete_configuration() {
        return Err(SkipReason::OriginalBackupIncomplete);
    }
    backup
        .identity
        .as_ref()
        .ok_or(SkipReason::OriginalBackupIncomplete)
}

fn print_result(result: &WorkflowResult) {
    if let Some(backup) = &result.backup {
        aprintln!(
            "Captured {} acknowledged configuration pages; exit: {:?}.",
            backup.segments.len(),
            backup.exit
        );
        for (name, parts) in [
            ("position memory", [MemoryPart::PositionMemory].as_slice()),
            ("Wi-Fi", &[MemoryPart::AccessPoints]),
            ("start-up picture", &pictures()),
        ] {
            let pages = parts.iter().flat_map(|part| backup.pages_of(*part)).count();
            if pages != 0 {
                aprintln!("Captured {pages} acknowledged {name} pages.");
            }
        }
        match &backup.outcome {
            McpBackupOutcome::AwaitingCatVerification | McpBackupOutcome::Cancelled => {}
            McpBackupOutcome::WlanOn(profile) => {
                aeprintln!("Configuration read failed: {}", with_wlan_on(*profile));
            }
            McpBackupOutcome::Failed { stage, error } => {
                let stage = BackupStage::from(*stage);
                aeprintln!("Configuration read failed at {stage:?}: {error}");
            }
        }
        if matches!(
            backup.exit,
            SessionExit::RecoveryRequired | SessionExit::NotAcknowledged
        ) {
            aeprintln!("{POWER_CYCLE}");
        }
    }
    if let Some(error) = &result.open_error {
        aeprintln!("Original open failed: {error}");
    }
    if let Some(error) = &result.close_error {
        aeprintln!("Original close failed: {error}");
    }
    aprintln!("Fresh CAT verification: {}.", result.post_exit.outcome);
}
