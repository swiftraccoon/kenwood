//! `mcp text set`: writes the name of PM1, the first DV Gateway callsign of PM
//! Off or the name of a memory channel, and shows that it stays.
//!
//! It takes two programming sessions. The first compares the page with the
//! backup, writes it and reads it back; the second reads it once more. After
//! each, the program checks over a new connection that the radio answers. Only
//! the callsign needs DV Gateway Mode Off, and over native Bluetooth all three
//! do.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use clap::Args;
use cli_console::{aeprintln, aprintln};
use kenwood_tmd750::Region;
use kenwood_tmd750::memory::{
    ChannelNameText, ChannelNameUpdate, My1Callsign, My1CallsignUpdate, Pm1Name, Pm1NameUpdate,
    TextFieldUpdateStatus, TextSetting,
};
use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate, TMD750_MAIN_PID, TMD750_PANEL_PID};
use kenwood_tmd750::types::PhysicalChannel;
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use kenwood_transport::bluetooth::BluetoothAddress;

use super::link::{NativeLink, ReportEndpoint, UsbLink, WriteLink};
use super::reconnect::SystemBackend;
use super::snapshot::Snapshot;
use super::{Failure, finish_on_interrupt};
use crate::capture::{Artifacts, CaptureKind, Recorder, save_report};
use crate::{AppResult, CommandError, native};
use journal::UpdateJournal;
use target::{PreparedUpdate, Update, UpdateKind};
use workflow::{SessionCaptures, WorkflowResult};

mod journal;
#[cfg(test)]
mod my1_tests;
mod target;
#[cfg(test)]
mod tests;
mod workflow;

/// The end of the help of `mcp text set`.
pub(super) const HELP: &str = "\
Needs --port PATH in front of mcp, where PATH is either USB port of the radio, and macOS \
or Linux. On macOS --bluetooth works, too, with a backup that was made over Bluetooth. \
USB accepts firmware 1.02 or 1.03, Bluetooth only 1.02. Both need type K,2,1. \
The callsign, and every text over Bluetooth, needs DV Gateway Mode \
Off (Menu 650).

The radio stops receiving for each session and starts again after it. When the text in \
the radio is not the one of --expect, or its page has changed since the backup, nothing \
is written. Nothing is undone after a failure.

When the last line says PossiblyChanged, do not repeat the command: make a new backup \
and look at the text. After a success, too, make a new backup before the next change.";

/// Arguments of `mcp text set`.
#[derive(Debug, Args)]
pub(super) struct SetRequest {
    /// The `report.json` of a new backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// The text as it is now; "" for an empty callsign or channel name.
    #[arg(long = "expect", value_parser = parse_expected, value_name = "CURRENT_TEXT")]
    expected: String,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIRECTORY")]
    output: Option<PathBuf>,
    /// The channel for channel-name: 000 to 999, L00 to L49, U00 to U49 or Pri.
    #[arg(long, value_parser = parse_channel, value_name = "CHANNEL")]
    channel: Option<PhysicalChannel>,
    /// Make the callsign or the channel name empty, instead of a new text.
    #[arg(long, conflicts_with = "value")]
    clear: bool,
    /// What to set.
    setting: SetTarget,
    /// The new text: for a name 1 to 16 printable ASCII characters, for the
    /// callsign 1 to 8 uppercase letters, digits or spaces.
    #[arg(value_parser = parse_value, value_name = "NEW_TEXT", required_unless_present = "clear")]
    value: Option<String>,
}

/// The texts that `set` can write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum SetTarget {
    /// The name of PM1.
    #[value(name = "pm-name-1")]
    PmName1,
    /// First DV Gateway callsign (Menu 651).
    #[value(name = "dv-gateway-my-callsign-1")]
    DvGatewayMyCallsign1,
    /// The name of a memory channel.
    #[value(name = "channel-name")]
    ChannelName,
}

impl SetTarget {
    /// The word on the command line and in the report.
    const fn key(self) -> &'static str {
        match self {
            Self::PmName1 => TextSetting::PmName1.key(),
            Self::DvGatewayMyCallsign1 => TextSetting::DvGatewayMyCallsign1.key(),
            Self::ChannelName => "channel-name",
        }
    }
}

fn parse_channel(value: &str) -> Result<PhysicalChannel, crate::cat::ParseError> {
    crate::cat::parse_address(value).map(PhysicalChannel::from)
}

fn parse_value(value: &str) -> Result<String, String> {
    Pm1Name::new(value)
        .map(|value| value.as_str().to_owned())
        .map_err(|error| error.to_string())
}

fn parse_expected(value: &str) -> Result<String, String> {
    if value.is_empty() {
        Ok(String::new())
    } else {
        parse_value(value)
    }
}

/// The change that the command line asks for.
enum RequestedChange {
    Pm1 {
        expected: Pm1Name,
        desired: Pm1Name,
    },
    My1 {
        expected: Option<My1Callsign>,
        desired: Option<My1Callsign>,
    },
    ChannelName {
        channel: PhysicalChannel,
        expected: Option<ChannelNameText>,
        desired: Option<ChannelNameText>,
    },
}

impl SetRequest {
    pub(super) fn validate_options(&self) -> AppResult<()> {
        self.requested_change().map(|_change| ())
    }

    fn requested_change(&self) -> AppResult<RequestedChange> {
        if !self.apply {
            return Err(Box::new(CommandError(
                "mcp text set requires explicit --apply".to_owned(),
            )));
        }
        if self.setting != SetTarget::ChannelName && self.channel.is_some() {
            return Err(Box::new(CommandError(
                "--channel applies to channel-name only".to_owned(),
            )));
        }
        if self.setting == SetTarget::PmName1 && self.clear {
            return Err(Box::new(CommandError(
                "--clear applies to dv-gateway-my-callsign-1 and channel-name only".to_owned(),
            )));
        }
        match self.setting {
            SetTarget::PmName1 => {
                let expected = Pm1Name::new(&self.expected)?;
                let desired = Pm1Name::new(self.value.as_deref().unwrap_or_default())?;
                if expected == desired {
                    return Err(Box::new(CommandError(
                        "no name change requested; the radio was not opened or checked".to_owned(),
                    )));
                }
                Ok(RequestedChange::Pm1 { expected, desired })
            }
            SetTarget::DvGatewayMyCallsign1 => {
                let expected = if self.expected.is_empty() {
                    None
                } else {
                    Some(My1Callsign::new(&self.expected)?)
                };
                let desired = self.value.as_deref().map(My1Callsign::new).transpose()?;
                if expected == desired {
                    return Err(Box::new(CommandError(
                        "no MY1 change requested; the radio was not opened or checked".to_owned(),
                    )));
                }
                Ok(RequestedChange::My1 { expected, desired })
            }
            SetTarget::ChannelName => {
                let Some(channel) = self.channel else {
                    return Err(Box::new(CommandError(
                        "channel-name requires --channel".to_owned(),
                    )));
                };
                let expected = if self.expected.is_empty() {
                    None
                } else {
                    Some(ChannelNameText::new(&self.expected)?)
                };
                let desired = self
                    .value
                    .as_deref()
                    .map(ChannelNameText::new)
                    .transpose()?;
                if expected == desired {
                    return Err(Box::new(CommandError(
                        "no channel name change requested; the radio was not opened or checked"
                            .to_owned(),
                    )));
                }
                Ok(RequestedChange::ChannelName {
                    channel,
                    expected,
                    desired,
                })
            }
        }
    }

    /// The new text in quotation marks, or `cleared`.
    fn requested_text(&self) -> String {
        self.value
            .as_deref()
            .map_or_else(|| "cleared".to_owned(), |value| format!("{value:?}"))
    }

    fn prepare(
        &self,
        endpoint: &SerialCandidate,
        baud: std::num::NonZeroU32,
    ) -> AppResult<PreparedUpdate> {
        let change = self.requested_change()?;
        if !endpoint.is_tmd750()
            || !matches!(endpoint.pid, Some(TMD750_MAIN_PID | TMD750_PANEL_PID))
            || baud != DEFAULT_BAUD
        {
            return Err(Box::new(CommandError(
                "text updates require a TM-D750 USB endpoint, main unit or operation panel, at 9600 baud".to_owned(),
            )));
        }
        Self::build(change, &Snapshot::load_for_usb_write(&self.backup)?)
    }

    /// Work out the write from a backup that was made over native Bluetooth.
    pub(super) fn prepare_native(&self) -> AppResult<NativePrepared> {
        let change = self.requested_change()?;
        let (snapshot, address) = Snapshot::load_for_native_write(&self.backup)?;
        Ok(NativePrepared {
            update: Self::build(change, &snapshot)?,
            address,
        })
    }

    /// Work out the write of `change` from the pages of the backup.
    fn build(change: RequestedChange, snapshot: &Snapshot) -> AppResult<PreparedUpdate> {
        let memory = snapshot.configuration();
        match change {
            RequestedChange::Pm1 { expected, desired } => {
                let page = Pm1NameUpdate::required_page()?;
                Ok(PreparedUpdate::Pm1(Box::new(Pm1NameUpdate::prepare(
                    memory.identity(),
                    memory.bytes(page.region())?,
                    &expected,
                    &desired,
                )?)))
            }
            RequestedChange::My1 { expected, desired } => {
                if memory.bytes(Region::new(10, 11)?)? != [0] {
                    return Err("MY1 update requires captured memory-format byte zero".into());
                }
                let target = My1CallsignUpdate::required_page()?;
                let control = My1CallsignUpdate::required_control_page()?;
                Ok(PreparedUpdate::My1(Box::new(My1CallsignUpdate::prepare(
                    memory.identity(),
                    memory.bytes(target.region())?,
                    memory.bytes(control.region())?,
                    expected.as_ref(),
                    desired.as_ref(),
                )?)))
            }
            RequestedChange::ChannelName {
                channel,
                expected,
                desired,
            } => {
                if memory.bytes(Region::new(10, 11)?)? != [0] {
                    return Err(
                        "channel name update requires captured memory-format byte zero".into(),
                    );
                }
                let page = ChannelNameUpdate::required_page(channel)?;
                Ok(PreparedUpdate::ChannelName(Box::new(
                    ChannelNameUpdate::prepare(
                        memory.identity(),
                        memory.bytes(page.region())?,
                        channel,
                        expected.as_ref(),
                        desired.as_ref(),
                    )?,
                )))
            }
        }
    }

    fn print_start(&self, directory: &Path, kind: UpdateKind) {
        aprintln!("{} update capture: {}.", kind.label(), directory.display());
        aprintln!(
            "Requested {} text: {:?} -> {}. The requested text will remain in place; no RF commands or automatic rollback.",
            kind.label(),
            self.expected.as_str(),
            self.requested_text()
        );
        aprintln!(
            "Keep this radio connected. Ctrl-C cancels before the write is journaled; afterward the verification finishes before stopping."
        );
        if kind == UpdateKind::PmOffMy1 {
            aprintln!(
                "This writes PM-Off MY1 only, with Gateway Off; Terminal Mode and routing are left unchanged."
            );
        }
        if let Some(channel) = self.channel {
            aprintln!(
                "This writes the sixteen name bytes of channel {channel} only; the other names on its page are compared in full before and after the write."
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum UpdateStatus {
    NotWritten,
    PossiblyChanged,
    VerifiedAcrossSessions,
}

impl From<TextFieldUpdateStatus> for UpdateStatus {
    fn from(status: TextFieldUpdateStatus) -> Self {
        match status {
            TextFieldUpdateStatus::NotWritten => Self::NotWritten,
            TextFieldUpdateStatus::PossiblyChanged => Self::PossiblyChanged,
            TextFieldUpdateStatus::VerifiedAcrossSessions => Self::VerifiedAcrossSessions,
        }
    }
}

#[derive(Debug, Serialize)]
struct Report {
    format_version: u8,
    operation: &'static str,
    /// `native_bluetooth`, or nothing over USB.
    #[serde(skip_serializing_if = "Option::is_none")]
    transport: Option<&'static str>,
    software_version: &'static str,
    started_at_utc: String,
    finished_at_utc: String,
    endpoint: ReportEndpoint,
    source_backup: PathBuf,
    setting: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    channel: Option<u16>,
    expected_name: String,
    requested_name: String,
    scope: &'static str,
    status: UpdateStatus,
    workflow: WorkflowResult,
    signal_error: Option<Failure>,
    journal_error: Option<Failure>,
}

#[derive(Debug, thiserror::Error)]
#[error(
    "could not finalize text update report: {source}; update status {status:?}. Retain the adjacent recovery journal and transcripts; do not retry or restore blindly"
)]
struct ReportError {
    status: UpdateStatus,
    source: io::Error,
}

fn verification_captures(
    directory: &Path,
    failed: &Arc<AtomicBool>,
) -> io::Result<SessionCaptures> {
    let create = |name| Recorder::create(directory, name, Arc::clone(failed));
    Ok(SessionCaptures {
        original: create("verify-transcript.jsonl")?,
        post_exit: create("verify-post-exit-transcript.jsonl")?,
    })
}

/// The `format_version` of a report over native Bluetooth.
const NATIVE_REPORT_FORMAT: u8 = 16;

/// Write over USB. Fails on a system that is not Unix.
pub(super) async fn run(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &SetRequest,
) -> AppResult<()> {
    if !cfg!(unix) {
        return Err(Box::new(CommandError(
            "text updates require Unix private files and directory synchronization".to_owned(),
        )));
    }
    let prepared = request.prepare(endpoint, baud)?;
    let mut backend = SystemBackend::new();
    run_update(
        prepared,
        &mut UsbLink::new(&mut backend, endpoint, baud),
        request,
    )
    .await
}

/// A write that was worked out from a backup over native Bluetooth, and the
/// address of the radio of that backup.
pub(super) struct NativePrepared {
    update: PreparedUpdate,
    address: BluetoothAddress,
}

/// Write over native Bluetooth, if `endpoint` has the address of the backup.
pub(super) async fn run_native(
    endpoint: &native::Endpoint,
    prepared: NativePrepared,
    request: &SetRequest,
) -> AppResult<()> {
    if endpoint.address != prepared.address {
        return Err(Box::new(CommandError(format!(
            "the selected radio {} is not {}, the radio of the source backup; nothing was opened",
            endpoint.address, prepared.address
        ))));
    }
    let mut backend = native::SystemBackend;
    run_update(
        prepared.update,
        &mut NativeLink::new(&mut backend, endpoint),
        request,
    )
    .await
}

async fn run_update(
    prepared: PreparedUpdate,
    link: &mut impl WriteLink,
    request: &SetRequest,
) -> AppResult<()> {
    match prepared {
        PreparedUpdate::Pm1(mut update) => run_prepared(update.as_mut(), link, request).await,
        PreparedUpdate::My1(mut update) => run_prepared(update.as_mut(), link, request).await,
        PreparedUpdate::ChannelName(mut update) => {
            run_prepared(update.as_mut(), link, request).await
        }
    }
}

/// Create the files, run both sessions and save the report.
async fn run_prepared(
    update: &mut impl Update,
    link: &mut impl WriteLink,
    request: &SetRequest,
) -> AppResult<()> {
    let kind = update.kind();
    let cancelled = AtomicBool::new(false);
    let capture_failed = Arc::new(AtomicBool::new(false));
    let artifacts = Artifacts::create(
        CaptureKind::Mcp,
        request.output.as_deref(),
        Arc::clone(&capture_failed),
    )?;
    let post_exit = artifacts.reserve_post_exit(Arc::clone(&capture_failed))?;
    let verification = verification_captures(&artifacts.directory, &capture_failed)?;
    let mut journal = UpdateJournal::create(&artifacts.directory, capture_failed)?;
    journal.prepare(update, &request.backup)?;
    let Artifacts {
        directory,
        transcript,
    } = artifacts;
    let captures = [
        SessionCaptures {
            original: transcript,
            post_exit,
        },
        verification,
    ];
    request.print_start(&directory, kind);
    let started_at_utc = OffsetDateTime::now_utc().format(&Rfc3339)?;
    let (workflow, signal_error) = finish_on_interrupt(
        Box::pin(workflow::run(
            link,
            update,
            &mut journal,
            captures,
            &cancelled,
        )),
        tokio::signal::ctrl_c(),
        &cancelled,
    )
    .await;
    let journal_error = journal
        .finish(update)
        .err()
        .as_ref()
        .map(|error| Failure::from_error(error));
    workflow.print_failures(kind);
    if let Some(error) = &journal_error {
        aeprintln!(
            "{} update journal could not be finalized: {error}",
            kind.label()
        );
    }
    let succeeded = workflow.succeeded(update) && journal_error.is_none() && signal_error.is_none();
    let report = Report {
        format_version: if link.native() {
            NATIVE_REPORT_FORMAT
        } else {
            kind.format_version()
        },
        operation: kind.operation(),
        transport: link.native().then_some("native_bluetooth"),
        software_version: env!("CARGO_PKG_VERSION"),
        started_at_utc,
        finished_at_utc: OffsetDateTime::now_utc().format(&Rfc3339)?,
        endpoint: link.report_endpoint(),
        source_backup: request.backup.clone(),
        setting: request.setting.key(),
        channel: request.channel.map(PhysicalChannel::index),
        expected_name: request.expected.as_str().to_owned(),
        requested_name: request.value.clone().unwrap_or_default(),
        scope: kind.scope(),
        status: update.status(),
        workflow,
        signal_error,
        journal_error,
    };
    let report_path = directory.join("report.json");
    save_report(&report_path, &report).map_err(|source| ReportError {
        status: report.status,
        source,
    })?;
    aprintln!("{} update report: {}.", kind.label(), report_path.display());
    if succeeded {
        aprintln!(
            "{} is now {}; the whole page was verified across MCP exit and re-entry. Refresh the configuration backup before another edit.",
            kind.label(),
            request.requested_text()
        );
        Ok(())
    } else {
        Err(Box::new(CommandError(format!(
            "{} update incomplete; status {:?}. Do not retry or restore blindly. Inspect the retained capture and journal in {}.",
            kind.label(),
            report.status,
            directory.display()
        ))))
    }
}
