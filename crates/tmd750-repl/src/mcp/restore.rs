//! `mcp restore`: write an older backup or a `.d750` file back to the radio.
//!
//! The library's `RestorePlan` compares it with a new backup, takes the pages
//! that differ, and leaves out the settings with which the radio could lose its
//! connection or transmit by itself.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::Settings;
use kenwood_tmd750::file::{D750File, D750Layout};
use kenwood_tmd750::memory::Configuration;
use kenwood_tmd750::memory::restore::{OperatingModes, RestorePlan};
use kenwood_tmd750::transport::SerialCandidate;
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::settings;
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// Pages that are printed by address; the others are only counted.
const LISTED_PAGES: usize = 16;

/// Write the settings, channels and lists of a backup back.
///
/// Takes an older backup or a `.d750` file, compares it with a new backup, and
/// writes only the pages that differ.
///
/// Some settings stay as they are, and are listed when they differ: the profile
/// in use, WLAN and DHCP, Bluetooth, USB and the interfaces, DV Gateway and
/// Terminal Mode, Auto Power Off, and what can make the radio transmit by
/// itself, such as APRS mode, its beacons and the D-STAR data mode. In Direct
/// Mode or Terminal Mode the control band, the PTT band and the display stay,
/// too. The list of the recorded voice messages, the GPS position memory and
/// the start-up pictures are not restored.
#[derive(Debug, Parser)]
pub(crate) struct RestoreRequest {
    #[command(subcommand)]
    command: RestoreCommand,
}

#[derive(Debug, Subcommand)]
enum RestoreCommand {
    /// Show how much would be written and what would stay, without a radio.
    Preview(RestoreSelection),
    /// Write to the radio.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct RestoreSelection {
    /// The `report.json` of a new backup: the radio as it is now.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// The `report.json` of the backup to restore, made with the same firmware and
    /// from the same type of radio.
    #[arg(long, value_name = "REPORT", conflicts_with = "from_file")]
    from: Option<PathBuf>,
    /// The `.d750` file to restore, from the same type of radio. Files of the
    /// official program have not been tried.
    #[arg(long, value_name = "FILE")]
    from_file: Option<PathBuf>,
}

/// What to restore.
enum Source<'a> {
    /// The report of a backup.
    Backup(&'a Path),
    /// A `.d750` file.
    File(&'a Path),
}

/// Read a `.d750` file.
pub(super) fn read_d750(path: &Path) -> AppResult<Configuration> {
    let unreadable = |error: std::io::Error| {
        CommandError(format!("{} could not be read: {error}", path.display()))
    };
    let limit = u64::try_from(D750Layout::Program.file_size())?;
    let mut bytes = Vec::new();
    let _read = File::open(path)
        .map_err(unreadable)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    Ok(Configuration::from_d750(&D750File::from_bytes(&bytes)?)?)
}

/// Arguments of `mcp restore apply`.
#[derive(Debug, Args)]
pub(super) struct ApplyRequest {
    #[command(flatten)]
    selection: RestoreSelection,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

impl RestoreSelection {
    /// What to restore: `--from` or `--from-file`.
    fn source(&self) -> AppResult<Source<'_>> {
        match (&self.from, &self.from_file) {
            (Some(path), None) => Ok(Source::Backup(path)),
            (None, Some(path)) => Ok(Source::File(path)),
            _ => Err(CommandError("give --from REPORT or --from-file FILE".to_owned()).into()),
        }
    }

    /// Work out what to write to a radio that holds `current`.
    fn prepare(&self, current: &Settings) -> AppResult<RestorePlan> {
        let saved = Settings::new(match self.source()? {
            Source::Backup(path) => Snapshot::load(path)?.configuration().clone(),
            Source::File(path) => read_d750(path)?,
        })?;
        Ok(RestorePlan::new(
            current,
            &saved,
            &[],
            OperatingModes::Keep,
        )?)
    }
}

impl RestoreRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, RestoreCommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp restore apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &RestoreRequest) -> Option<AppResult<()>> {
    match &request.command {
        RestoreCommand::Preview(selection) => Some(preview(selection)),
        RestoreCommand::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &RestoreRequest,
) -> AppResult<()> {
    match &request.command {
        RestoreCommand::Apply(request) => run_apply(endpoint, baud, request).await,
        RestoreCommand::Preview(selection) => preview(selection),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::Restore)?;
    let backup = Snapshot::load_for_usb_write(&request.selection.backup)?;
    let current = Settings::new(backup.configuration().clone())?;
    let plan = request.selection.prepare(&current)?;
    print_plan(&plan);
    if plan.replacements().is_empty() {
        return Err(CommandError(
            "the radio's backup already holds the restored configuration; nothing was opened"
                .to_owned(),
        )
        .into());
    }
    let pages = PagePlan::pages(
        PlanKind::Restore,
        current.identity(),
        plan.replacements(),
        description(&current, &plan, &request.selection.source()?),
    );
    page_apply::run_usb(
        endpoint,
        baud,
        &pages,
        request.output.as_deref(),
        &request.selection.backup,
    )
    .await
}

fn preview(selection: &RestoreSelection) -> AppResult<()> {
    let backup = Snapshot::load(&selection.backup)?;
    let plan = selection.prepare(&Settings::new(backup.configuration().clone())?)?;
    print_plan(&plan);
    if plan.replacements().is_empty() {
        aprintln!(
            "The radio's backup already holds the restored configuration; apply would write nothing."
        );
    } else {
        aprintln!(
            "Preview only; mcp restore apply --apply writes {} pages.",
            plan.replacements().len()
        );
    }
    Ok(())
}

/// How many bytes change.
fn changed_bytes(plan: &RestorePlan) -> usize {
    plan.replacements()
        .iter()
        .map(|replacement| {
            replacement
                .expected()
                .iter()
                .zip(replacement.replacement())
                .filter(|(before, after)| before != after)
                .count()
        })
        .sum()
}

fn print_plan(plan: &RestorePlan) {
    let pages: Vec<String> = plan
        .replacements()
        .iter()
        .take(LISTED_PAGES)
        .map(|replacement| format!("{:#07X}", replacement.page().address().as_u32()))
        .collect();
    let more = plan.replacements().len().saturating_sub(LISTED_PAGES);
    aprintln!(
        "Restore changes {} bytes in {} pages{}{}.",
        changed_bytes(plan),
        plan.replacements().len(),
        if pages.is_empty() { "" } else { ": " },
        pages.join(", ")
    );
    if more > 0 {
        aprintln!("  and {more} more pages.");
    }
    for kept in plan.kept() {
        aprintln!("Keeps {}", settings::kept(kept));
    }
    for profile in plan.kept_displays() {
        aprintln!("Keeps the number of bands on the display in {profile}, not the saved one.");
    }
}

/// The restore of a radio that holds `current` in the journal: from where, how
/// much, and what stays.
fn description(current: &Settings, plan: &RestorePlan, source: &Source<'_>) -> Map<String, Value> {
    let (kind, from) = match source {
        Source::Backup(path) => ("backup", path),
        Source::File(path) => ("d750", path),
    };
    let displays = plan.kept_displays().iter().map(|profile| profile.index());
    let mut description = Map::new();
    let _previous = description.insert(
        "restore".to_owned(),
        json!({
            "source": kind,
            "from": from.display().to_string(),
            "pages": plan.replacements().len(),
            "changed_bytes": changed_bytes(plan),
            "kept": settings::recorded(current, plan.kept()),
            "kept_displays": displays.collect::<Vec<_>>(),
        }),
    );
    description
}
