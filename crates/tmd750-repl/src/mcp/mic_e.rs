//! `mcp mic-e`: the tables with the user's own Mic-E type codes and model
//! names.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use cli_console::aprintln;
use kenwood_tmd750::memory::mic_e::{
    MIC_E_TABLE_ENTRIES, MicEFamily, MicETypeCode, MicETypeCodeError, MicETypeCodeTables,
};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// List and change your own Mic-E type codes for radio models.
///
/// The station list shows the radio model of a station that sends its position
/// in the Mic-E form. Here you add codes with their models, up to five for each
/// of three families.
#[derive(Debug, Parser)]
pub(crate) struct MicERequest {
    #[command(subcommand)]
    command: MicECommand,
}

#[derive(Debug, Subcommand)]
enum MicECommand {
    /// Print the tables of a backup.
    List(ListRequest),
    /// Show the entry before and after the change, without a radio.
    Preview(EditRequest),
    /// Change an entry of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
struct ListRequest {
    /// The `report.json` of a backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct EditRequest {
    /// The `report.json` of a backup; `apply` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// The table to change.
    #[arg(long, value_enum)]
    family: Family,
    /// The entry, 1 to 5, as `list` numbers it.
    #[arg(long, value_name = "POSITION")]
    position: usize,
    /// The code: one ASCII character, not a space.
    #[arg(long, requires = "model", conflicts_with = "clear")]
    code: Option<char>,
    /// The name of the model: at most 15 ASCII characters.
    #[arg(long, requires = "code", allow_hyphen_values = true)]
    model: Option<String>,
    /// Remove the entry.
    #[arg(long)]
    clear: bool,
}

/// Arguments of `mcp mic-e apply`.
#[derive(Debug, Args)]
pub(super) struct ApplyRequest {
    #[command(flatten)]
    edit: EditRequest,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

/// A table as the command line names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Family {
    /// Codes of Kenwood handhelds.
    KenwoodHandheld,
    /// Codes of Kenwood mobile radios.
    KenwoodMobile,
    /// Codes of Yaesu radios.
    Yaesu,
}

impl Family {
    const fn library(self) -> MicEFamily {
        match self {
            Self::KenwoodHandheld => MicEFamily::KenwoodHandheld,
            Self::KenwoodMobile => MicEFamily::KenwoodMobile,
            Self::Yaesu => MicEFamily::Yaesu,
        }
    }
}

/// The table in the journal, spelled as on the command line.
const fn label(family: MicEFamily) -> &'static str {
    match family {
        MicEFamily::KenwoodHandheld => "kenwood-handheld",
        MicEFamily::KenwoodMobile => "kenwood-mobile",
        MicEFamily::Yaesu => "yaesu",
    }
}

/// A change of one entry, worked out from a backup.
struct Prepared {
    family: MicEFamily,
    position: usize,
    before: MicETypeCodeTables,
    after: MicETypeCodeTables,
    replacement: Option<PageReplacement>,
}

/// The entry in words. The position is counted from 0.
fn show(tables: &MicETypeCodeTables, family: MicEFamily, position: usize) -> String {
    if let Some(entry) = tables.get(family, position) {
        return entry.to_string();
    }
    let reason = tables.unreadable().find_map(|error| match error {
        MicETypeCodeError::Entry {
            family: of,
            position: at,
            source,
        } if (of, at) == (family, position) => Some(source),
        _ => None,
    });
    reason.map_or_else(
        || "unused".to_owned(),
        |reason| format!("cannot be read: {reason}"),
    )
}

impl EditRequest {
    /// Work out the change. Fails without one, and for a position or an entry that
    /// cannot be.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let entry = match (&self.code, &self.model, self.clear) {
            (Some(code), Some(model), false) => Some(MicETypeCode::new(*code, model)?),
            (None, None, true) => None,
            _ => {
                return Err(
                    CommandError("give --code CODE --model NAME, or --clear".to_owned()).into(),
                );
            }
        };
        let position = self
            .position
            .checked_sub(1)
            .filter(|&index| index < MIC_E_TABLE_ENTRIES)
            .ok_or_else(|| {
                CommandError(format!(
                    "position {} is not 1 to {MIC_E_TABLE_ENTRIES}",
                    self.position
                ))
            })?;
        let family = self.family.library();
        let before = MicETypeCodeTables::read(snapshot.configuration())?;
        let mut after = before.clone();
        match entry {
            Some(entry) => after.set(family, position, entry)?,
            None => after.clear(family, position)?,
        }
        let replacements = snapshot.replacements(|memory| after.store(memory))?;
        Ok(Prepared {
            family,
            position,
            before,
            after,
            replacement: replacements.into_iter().next(),
        })
    }
}

impl MicERequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, MicECommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp mic-e apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &MicERequest) -> Option<AppResult<()>> {
    match &request.command {
        MicECommand::List(list) => Some(print_list(list)),
        MicECommand::Preview(edit) => Some(preview(edit)),
        MicECommand::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &MicERequest,
) -> AppResult<()> {
    match &request.command {
        MicECommand::Apply(request) => run_apply(endpoint, baud, request).await,
        MicECommand::List(list) => print_list(list),
        MicECommand::Preview(edit) => preview(edit),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::MicE)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edit.backup)?;
    let prepared = request.edit.prepare(&snapshot)?;
    print_edit(&prepared);
    let Some(replacement) = &prepared.replacement else {
        return Err(CommandError(
            "the backup already holds this entry; nothing was opened".to_owned(),
        )
        .into());
    };
    let plan = PagePlan::pages(
        PlanKind::MicE,
        snapshot.identity(),
        std::slice::from_ref(replacement),
        description(&prepared),
    );
    page_apply::run_usb(
        endpoint,
        baud,
        &plan,
        request.output.as_deref(),
        &request.edit.backup,
    )
    .await
}

fn print_list(request: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    let tables = MicETypeCodeTables::read(snapshot.configuration())?;
    for family in MicEFamily::ALL {
        aprintln!("{family}:");
        for position in 0..MIC_E_TABLE_ENTRIES {
            aprintln!("  {}. {}", position + 1, show(&tables, family, position));
        }
    }
    Ok(())
}

fn preview(edit: &EditRequest) -> AppResult<()> {
    let prepared = edit.prepare(&Snapshot::load(&edit.backup)?)?;
    print_edit(&prepared);
    if prepared.replacement.is_some() {
        aprintln!("Preview only; mcp mic-e apply --apply writes page 0x00800.");
    } else {
        aprintln!("The backup already holds this entry; apply would write nothing.");
    }
    Ok(())
}

fn print_edit(prepared: &Prepared) {
    let (family, position) = (prepared.family, prepared.position);
    let show = |tables| show(tables, family, position);
    aprintln!(
        "{family} {} before: {}",
        position + 1,
        show(&prepared.before)
    );
    aprintln!(
        "{family} {} after:  {}",
        position + 1,
        show(&prepared.after)
    );
}

/// The change in the journal: the table, the position and the entry before and
/// after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let entry = |tables: &MicETypeCodeTables| {
        tables.get(prepared.family, prepared.position).map_or(
            Value::Null,
            |entry| json!({"code": entry.code().to_string(), "model": entry.model()}),
        )
    };
    let mut description = Map::new();
    let _previous = description.insert(
        "mic_e".to_owned(),
        json!({
            "family": label(prepared.family),
            "position": prepared.position + 1,
            "before": entry(&prepared.before),
            "after": entry(&prepared.after),
        }),
    );
    description
}
