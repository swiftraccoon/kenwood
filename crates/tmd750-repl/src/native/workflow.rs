//! `identity`, `gateway`, `status`, `mcp probe` and `mcp backup` over native
//! Bluetooth, with a transcript and a report.
//!
//! The two `mcp` commands need DV Gateway Mode Off. After the radio has
//! acknowledged the end of programming mode, the connection is held for
//! [`POST_EXIT_SETTLE`] and closed. The same address and channel are opened
//! again, and the identity and DV Gateway Mode Off are read once more. The
//! radio takes up to `BLUETOOTH_EXIT_REPLY_BOUND` after the exit for the first
//! reply.

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cli_console::{aeprintln, aprintln};
use kenwood_tmd750::radio::{
    BLUETOOTH_EXIT_REPLY_BOUND, BLUETOOTH_FIRST_REPLY_TIMEOUT, DEFAULT_TIMEOUT,
    bluetooth_first_reply_timeout_after_exit,
};
use kenwood_tmd750::{DvGatewayMode, Identity};
use kenwood_transport::Transport;
use kenwood_transport::bluetooth::BluetoothService;
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::capture::{Artifacts, CaptureKind, Failure, Recorder, TranscriptSummary, save_report};
use crate::mcp::backup::{BackupEvidence, REPORT_FORMAT};
use crate::{AppResult, CommandError};

use super::opening::{self, Captured, History};
use super::{Backend, Endpoint, Resolved, SystemBackend, cat};

pub(crate) use cat::Scope as CatScope;

mod backup;

#[cfg(test)]
mod tests;

/// How long the connection stays open after the end of programming mode,
/// without sending anything. This time is chosen here; the firmware does not
/// ask for it.
pub(crate) const POST_EXIT_SETTLE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "kind", content = "scope", rename_all = "snake_case")]
pub(crate) enum Operation {
    Cat(CatScope),
    FixedMcp,
    ConfigurationBackup,
}

impl Operation {
    const fn needs_recovery(self) -> bool {
        matches!(self, Self::FixedMcp | Self::ConfigurationBackup)
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Event<'a> {
    PostExitSettle {
        milliseconds: u128,
        ownership: &'a str,
    },
    PostExitSettleCompleted,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Observation {
    Cat {
        evidence: cat::Observation,
    },
    FixedMcp {
        probe: Option<crate::mcp::ProbeEvidence>,
        gateway_before: Option<u8>,
        close_error: Option<Failure>,
        transcript: TranscriptSummary,
    },
    ConfigurationBackup {
        backup: Option<BackupEvidence>,
        gateway_before: Option<u8>,
        close_error: Option<Failure>,
        transcript: TranscriptSummary,
    },
}

impl Observation {
    fn append_failures(&self, lines: &mut Vec<String>) {
        match self {
            Self::Cat { evidence } => append_cat_failures(lines, "Original", evidence),
            Self::FixedMcp {
                probe,
                close_error,
                transcript,
                ..
            } => {
                append_failure(
                    lines,
                    "Fixed MCP read",
                    probe.as_ref().and_then(crate::mcp::ProbeEvidence::error),
                );
                append_failure(lines, "Original close", close_error.as_ref());
                append_failure(lines, "Original capture", transcript.error());
            }
            Self::ConfigurationBackup {
                backup,
                close_error,
                transcript,
                ..
            } => {
                append_failure(
                    lines,
                    "Configuration read",
                    backup.as_ref().and_then(BackupEvidence::error),
                );
                append_failure(lines, "Original close", close_error.as_ref());
                append_failure(lines, "Original capture", transcript.error());
            }
        }
    }
}

fn append_failure(lines: &mut Vec<String>, phase: &str, error: Option<&Failure>) {
    if let Some(error) = error {
        lines.push(format!("{phase} failed: {error}."));
    }
}

fn append_cat_failures(lines: &mut Vec<String>, phase: &str, evidence: &cat::Observation) {
    for (operation, error) in [
        ("CAT", evidence.operation_error.as_ref()),
        ("close", evidence.close_error.as_ref()),
        ("capture", evidence.capture_error.as_ref()),
        ("transcript", evidence.transcript.error()),
    ] {
        append_failure(lines, &format!("{phase} {operation}"), error);
    }
}

#[derive(Debug, Default, Serialize)]
struct WorkflowResult {
    original_endpoint: Option<Resolved>,
    original_opening: Option<History>,
    original: Option<Observation>,
    fresh_endpoint: Option<Resolved>,
    fresh_opening: Option<History>,
    fresh_cat: Option<cat::Observation>,
    settle_error: Option<Failure>,
    settle_transcript: Option<TranscriptSummary>,
}

impl WorkflowResult {
    fn recovered(&self) -> bool {
        self.settle_transcript
            .as_ref()
            .is_some_and(|transcript| transcript.complete)
            && self.fresh_opening.as_ref().is_some_and(History::succeeded)
            && self
                .fresh_cat
                .as_ref()
                .is_some_and(cat::Observation::succeeded)
    }

    fn succeeded(&self) -> bool {
        if !self
            .original_opening
            .as_ref()
            .is_some_and(History::succeeded)
            || self.settle_error.is_some()
        {
            return false;
        }
        match &self.original {
            Some(Observation::Cat { evidence }) => evidence.succeeded(),
            Some(Observation::FixedMcp {
                probe,
                gateway_before,
                close_error,
                transcript,
            }) => {
                probe
                    .as_ref()
                    .is_some_and(crate::mcp::ProbeEvidence::completed_with_acknowledged_exit)
                    && *gateway_before == Some(DvGatewayMode::Off.into())
                    && close_error.is_none()
                    && transcript.complete
                    && self.recovered()
            }
            Some(Observation::ConfigurationBackup {
                backup,
                gateway_before,
                close_error,
                transcript,
                ..
            }) => {
                backup
                    .as_ref()
                    .is_some_and(BackupEvidence::has_complete_configuration)
                    && *gateway_before == Some(DvGatewayMode::Off.into())
                    && close_error.is_none()
                    && transcript.complete
                    && self.recovered()
            }
            None => false,
        }
    }
}

enum PendingRead<T> {
    Fixed(crate::mcp::fixed::PendingClose<T>),
    Configuration(backup::PendingClose<T>),
}

impl<T: Transport> PendingRead<T> {
    fn ready_to_settle(&mut self, cancelled: &AtomicBool) -> bool {
        match self {
            Self::Fixed(pending) => pending.ready_to_settle(cancelled),
            Self::Configuration(pending) => pending.ready_to_settle(cancelled),
        }
    }

    async fn finish(self, cancelled: &AtomicBool) -> (Observation, Option<Identity>) {
        match self {
            Self::Fixed(pending) => {
                let observed = pending.finish().await;
                let identity = observed.verified_identity(cancelled).cloned();
                (
                    Observation::FixedMcp {
                        probe: observed.probe.as_ref().map(Into::into),
                        gateway_before: observed.gateway_mode.map(Into::into),
                        close_error: observed.close_error,
                        transcript: observed.transcript,
                    },
                    identity,
                )
            }
            Self::Configuration(pending) => {
                let observed = pending.finish().await;
                let identity = observed.verified_identity(cancelled).cloned();
                (
                    Observation::ConfigurationBackup {
                        backup: observed.backup.as_ref().map(Into::into),
                        gateway_before: observed
                            .backup
                            .as_ref()
                            .and_then(|backup| backup.gateway_mode)
                            .map(Into::into),
                        close_error: observed.close_error,
                        transcript: observed.transcript,
                    },
                    identity,
                )
            }
        }
    }
}

async fn run_workflow(
    backend: &mut impl Backend,
    endpoint: &Endpoint,
    operation: Operation,
    original: Recorder<File>,
    mut fresh: Recorder<File>,
    cancelled: &AtomicBool,
) -> WorkflowResult {
    let mut result = WorkflowResult::default();
    let selected = opening::open_selected(
        backend,
        endpoint,
        BluetoothService::SerialPort,
        original,
        cancelled,
    )
    .await;
    result.original_opening = Some(selected.history);
    let Some(Captured {
        transport,
        resolved,
        channel,
    }) = selected.opened
    else {
        return result;
    };
    result.original_endpoint = Some(resolved);
    let mut pending = match operation {
        Operation::Cat(scope) => {
            result.original = Some(Observation::Cat {
                evidence: cat::observe(
                    transport,
                    cat::Request {
                        scope,
                        expected_identity: None,
                        expected_gateway: None,
                        first_reply_timeout: BLUETOOTH_FIRST_REPLY_TIMEOUT,
                    },
                    cancelled,
                )
                .await,
            });
            return result;
        }
        Operation::FixedMcp => PendingRead::Fixed(
            crate::mcp::fixed::read(
                transport,
                crate::mcp::fixed::Admission::GatewayOff,
                Some(BLUETOOTH_FIRST_REPLY_TIMEOUT),
                cancelled,
            )
            .await,
        ),
        Operation::ConfigurationBackup => {
            PendingRead::Configuration(backup::read(transport, cancelled).await)
        }
    };
    // The radio has acknowledged the exit before this moment, so the wait for its
    // next reply is not too short.
    let read_finished = tokio::time::Instant::now();
    if pending.ready_to_settle(cancelled) {
        if let Err(error) = settle(backend, &mut fresh, cancelled).await {
            result.settle_error = Some(Failure::from_error(&error));
        }
        result.settle_transcript = Some(fresh.summary());
    }
    let (observed, identity) = pending.finish(cancelled).await;
    result.original = Some(observed);
    if let Some(identity) = identity
        && result.settle_error.is_none()
    {
        let selected = opening::open_selected(
            backend,
            endpoint,
            BluetoothService::FixedChannel(channel),
            fresh,
            cancelled,
        )
        .await;
        result.fresh_opening = Some(selected.history);
        if let Some(opened) = selected.opened {
            result.fresh_endpoint = Some(opened.resolved);
            result.fresh_cat = Some(
                cat::observe(
                    opened.transport,
                    cat::Request {
                        scope: CatScope::Gateway,
                        expected_identity: Some(&identity),
                        expected_gateway: Some(DvGatewayMode::Off),
                        first_reply_timeout: bluetooth_first_reply_timeout_after_exit(
                            read_finished.elapsed(),
                        ),
                    },
                    cancelled,
                )
                .await,
            );
        }
    }
    result
}

pub(crate) async fn settle(
    backend: &mut impl Backend,
    recorder: &mut Recorder<File>,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    recorder.record(Event::PostExitSettle {
        milliseconds: POST_EXIT_SETTLE.as_millis(),
        ownership: "original_connection_retained_without_protocol_traffic",
    });
    recorder.synchronize()?;
    if !cancelled.load(Ordering::Relaxed) {
        backend.wait(POST_EXIT_SETTLE).await;
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "native post-exit settle cancelled; no fresh open attempted",
        ));
    }
    recorder.record(Event::PostExitSettleCompleted);
    recorder.synchronize()
}

#[derive(Serialize)]
struct Report<'a> {
    format_version: u8,
    operation: Operation,
    transport: &'static str,
    requested_address: &'a str,
    helper_executable: Option<&'a Path>,
    service: &'static str,
    post_exit_service: Option<&'static str>,
    maximum_original_open_attempts: u8,
    maximum_post_exit_open_attempts: u8,
    post_exit_settle_milliseconds: u128,
    post_exit_reply_bound_milliseconds: u128,
    open_retry_delay_milliseconds: u128,
    open_budget_milliseconds: u128,
    first_reply_timeout_milliseconds: u128,
    cat_exchange_timeout_milliseconds: u128,
    close_budget_milliseconds: u128,
    identity_assurance: &'static str,
    started_at_utc: String,
    finished_at_utc: String,
    workflow: WorkflowResult,
    signal_error: Option<Failure>,
    cancelled: bool,
}

impl<'a> Report<'a> {
    fn new(
        endpoint: &'a Endpoint,
        operation: Operation,
        started_at_utc: String,
        finished_at_utc: String,
        workflow: WorkflowResult,
        signal_error: Option<Failure>,
        cancelled: bool,
    ) -> Self {
        Self {
            format_version: if matches!(operation, Operation::ConfigurationBackup) {
                REPORT_FORMAT
            } else {
                3
            },
            operation,
            transport: "native_bluetooth",
            requested_address: endpoint.address.as_str(),
            helper_executable: endpoint.helper.as_deref(),
            service: "serial_port_0x1101",
            post_exit_service: operation
                .needs_recovery()
                .then_some("fixed_previously_opened_channel"),
            maximum_original_open_attempts: opening::MAX_ATTEMPTS,
            maximum_post_exit_open_attempts: if operation.needs_recovery() {
                opening::MAX_ATTEMPTS
            } else {
                0
            },
            post_exit_settle_milliseconds: if operation.needs_recovery() {
                POST_EXIT_SETTLE.as_millis()
            } else {
                0
            },
            post_exit_reply_bound_milliseconds: if operation.needs_recovery() {
                BLUETOOTH_EXIT_REPLY_BOUND.as_millis()
            } else {
                0
            },
            open_retry_delay_milliseconds: opening::RETRY_DELAY.as_millis(),
            open_budget_milliseconds: super::OPEN_BUDGET.as_millis(),
            first_reply_timeout_milliseconds: BLUETOOTH_FIRST_REPLY_TIMEOUT.as_millis(),
            cat_exchange_timeout_milliseconds: DEFAULT_TIMEOUT.as_millis(),
            close_budget_milliseconds: super::CLOSE_BUDGET.as_millis(),
            identity_assurance: "exact_bluetooth_address_and_cat_tuple_not_physical_unit_continuity",
            started_at_utc,
            finished_at_utc,
            workflow,
            signal_error,
            cancelled,
        }
    }

    fn failure_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (phase, history) in [
            ("Original", self.workflow.original_opening.as_ref()),
            ("Post-exit", self.workflow.fresh_opening.as_ref()),
        ] {
            if let Some(history) = history {
                for attempt in &history.attempts {
                    if let Some(error) = &attempt.error {
                        lines.push(format!(
                            "{phase} native opening attempt {} failed: {error}.",
                            attempt.number
                        ));
                    }
                    if let Some(error) = &attempt.interruption {
                        lines.push(format!(
                            "{phase} native opening attempt {} interrupted: {error}.",
                            attempt.number
                        ));
                    }
                }
                for error in [&history.retry_error, &history.capture_error]
                    .into_iter()
                    .flatten()
                {
                    lines.push(format!("{phase} native opening stopped: {error}."));
                }
            }
        }
        if let Some(original) = &self.workflow.original {
            original.append_failures(&mut lines);
        }
        if let Some(fresh) = &self.workflow.fresh_cat {
            append_cat_failures(&mut lines, "Fresh", fresh);
        }
        for (phase, error) in [
            ("Post-exit settle", self.workflow.settle_error.as_ref()),
            (
                "Post-exit settle capture",
                self.workflow
                    .settle_transcript
                    .as_ref()
                    .and_then(TranscriptSummary::error),
            ),
            ("Signal listener", self.signal_error.as_ref()),
        ] {
            append_failure(&mut lines, phase, error);
        }
        lines
    }

    fn print(&self) {
        for failure in self.failure_lines() {
            aeprintln!("{failure}");
        }
        if let Some(endpoint) = &self.workflow.original_endpoint {
            aprintln!(
                "Native Bluetooth: {}, RFCOMM channel {}.",
                endpoint.address,
                endpoint.rfcomm_channel
            );
        }
        self.print_configuration();
        if let Some(Observation::Cat { evidence }) = &self.workflow.original {
            if let Some(identity) = &evidence.identity {
                crate::print_identity(&identity.0);
            }
            if let Some(status) = &evidence.status {
                aprintln!("{status}");
            } else if let Some(gateway) = evidence.gateway {
                aprintln!("DV Gateway state: {}.", DvGatewayMode::from(gateway));
            }
        }
    }

    fn print_configuration(&self) {
        if let Some(Observation::ConfigurationBackup {
            backup: Some(backup),
            ..
        }) = &self.workflow.original
        {
            aprintln!(
                "Captured {} acknowledged standard configuration pages.",
                backup.page_count()
            );
        }
    }
}

/// Run `operation` and save its report in a new directory: `output_path`, or
/// one below `captures/`.
///
/// Returns an error on a system other than macOS and after every failure. The
/// report has a field for each kind of failure.
pub(crate) async fn run(
    endpoint: &Endpoint,
    operation: &Operation,
    output_path: Option<&Path>,
) -> AppResult<()> {
    if !cfg!(target_os = "macos") {
        return Err(CommandError(
            "native Bluetooth is currently available only on macOS".to_owned(),
        )
        .into());
    }
    cli_console::check()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let artifacts = Artifacts::create(
        CaptureKind::NativeBluetooth,
        output_path,
        Arc::clone(&cancelled),
    )?;
    let fresh = artifacts.reserve_post_exit(Arc::clone(&cancelled))?;
    let Artifacts {
        directory,
        transcript,
    } = artifacts;
    aprintln!(
        "Native Bluetooth capture: {}. At most two exact-address opening attempts per phase; no serial fallback, CAT retry or MCP retry.",
        directory.display()
    );
    // Once the connection is open, a failed output must not skip the close and the
    // report.
    cli_console::check()?;
    let started_at_utc = OffsetDateTime::now_utc().format(&Rfc3339)?;
    let (workflow, signal_error) = crate::mcp::finish_on_interrupt(
        run_workflow(
            &mut SystemBackend,
            endpoint,
            *operation,
            transcript,
            fresh,
            &cancelled,
        ),
        tokio::signal::ctrl_c(),
        &cancelled,
    )
    .await;
    let report = Report::new(
        endpoint,
        *operation,
        started_at_utc,
        OffsetDateTime::now_utc().format(&Rfc3339)?,
        workflow,
        signal_error,
        cancelled.load(Ordering::Relaxed),
    );
    let report_path = directory.join("report.json");
    save_report(&report_path, &report).map_err(|error| {
        CommandError(format!(
            "native report publication failed: {error}; retain {}",
            directory.display()
        ))
    })?;
    report.print();
    aprintln!("Native Bluetooth report: {}.", report_path.display());
    if report.workflow.succeeded() && !report.cancelled && report.signal_error.is_none() {
        if matches!(operation, Operation::ConfigurationBackup) {
            aprintln!(
                "Standard configuration backup and fresh native CAT verification complete. No settings were written."
            );
        }
        cli_console::check()?;
        Ok(())
    } else {
        Err(CommandError(format!(
            "native observation incomplete; retain {}",
            directory.display()
        ))
        .into())
    }
}
