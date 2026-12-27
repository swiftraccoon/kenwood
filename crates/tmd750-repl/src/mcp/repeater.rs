//! `mcp repeater`: the D-STAR repeater and hotspot lists. [`edit`] has the
//! change of a record, [`voice`] the names and voice codes of the countries and
//! groups.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::memory::repeater_list::{
    RepeaterList, RepeaterListKind, RepeaterNames, RepeaterRecord, RepeaterShift,
};
use kenwood_tmd750::transport::SerialCandidate;

use self::edit::{EditRequest, Prepared, description};
use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

mod edit;
#[cfg(test)]
mod tests;
mod voice;

/// List the D-STAR repeater and hotspot lists, change, add and remove records.
///
/// The repeater list holds up to 1500 records, the hotspot list 30. In a name,
/// a letter such as ę takes the room of two. `mcp export repeater-list` and
/// `hotspot-list` write the lists as files for the radio's microSD card.
#[derive(Debug, Parser)]
pub(crate) struct RepeaterRequest {
    #[command(subcommand)]
    command: RepeaterCommand,
}

#[derive(Debug, Subcommand)]
enum RepeaterCommand {
    /// Print a list in the order of the radio.
    List(ListRequest),
    /// Show the record before and after the change, without a radio.
    Preview(EditRequest),
    /// Change, add or remove a record of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Set(SetRequest),
    /// Print the names of regions, countries and groups, and voice codes.
    Names(voice::NamesRequest),
    /// Change the voice code of a country or a group.
    Voice(voice::VoiceRequest),
}

#[derive(Debug, Args)]
struct ListRequest {
    /// The `report.json` of a backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Print the hotspot list instead of the repeater list.
    #[arg(long)]
    hotspots: bool,
}

/// Arguments of `mcp repeater set`.
#[derive(Debug, Args)]
pub(super) struct SetRequest {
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

const fn kind(hotspots: bool) -> RepeaterListKind {
    if hotspots {
        RepeaterListKind::Hotspot
    } else {
        RepeaterListKind::Repeater
    }
}

impl RepeaterRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        let command = match &self.command {
            RepeaterCommand::Set(_) => "mcp repeater set",
            RepeaterCommand::Voice(voice) if voice.writes() => "mcp repeater voice set",
            _ => return Ok(()),
        };
        if explicit_port {
            Ok(())
        } else {
            Err(CommandError(format!("{command} requires an explicit --port before mcp")).into())
        }
    }
}

pub(super) fn run_offline(request: &RepeaterRequest) -> Option<AppResult<()>> {
    match &request.command {
        RepeaterCommand::List(list) => Some(print_list(list)),
        RepeaterCommand::Preview(edit) => Some(preview(edit)),
        RepeaterCommand::Names(names) => Some(voice::print_names(names)),
        RepeaterCommand::Voice(voice) => voice.run_offline(),
        RepeaterCommand::Set(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &RepeaterRequest,
) -> AppResult<()> {
    match &request.command {
        RepeaterCommand::Set(request) => run_set(endpoint, baud, request).await,
        RepeaterCommand::Voice(voice) => voice.run_selected(endpoint, baud).await,
        RepeaterCommand::List(list) => print_list(list),
        RepeaterCommand::Preview(edit) => preview(edit),
        RepeaterCommand::Names(names) => voice::print_names(names),
    }
}

async fn run_set(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &SetRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::Repeater)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edit.backup)?;
    let prepared = request.edit.prepare(&snapshot)?;
    print_edit(&prepared);
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already holds this record; nothing was opened".to_owned(),
        )
        .into());
    }
    let plan = PagePlan::pages(
        PlanKind::Repeater,
        snapshot.identity(),
        &prepared.replacements,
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

fn preview(edit: &EditRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&edit.backup)?;
    let prepared = edit.prepare(&snapshot)?;
    print_edit(&prepared);
    if prepared.replacements.is_empty() {
        aprintln!("The backup already holds this record; set would write nothing.");
    } else {
        for replacement in &prepared.replacements {
            let address = replacement.page().address().as_u32();
            aprintln!("Page {address:#07X} changes.");
        }
        aprintln!(
            "Preview only; mcp repeater set --apply writes {} pages.",
            prepared.replacements.len()
        );
    }
    Ok(())
}

fn print_list(request: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    let kind = kind(request.hotspots);
    let list = RepeaterList::read(snapshot.configuration(), kind)?;
    let names = RepeaterNames::read(snapshot.configuration())?;
    aprintln!("{} {kind} records of {}.", list.len(), kind.capacity());
    for line in lines(&list, &names) {
        aprintln!("{line}");
    }
    Ok(())
}

/// A line for each record, and one for each thing that is wrong with the list.
fn lines(list: &RepeaterList, names: &RepeaterNames) -> Vec<String> {
    let records = list.iter().map(|(slot, record)| {
        let place = record.place().map_or_else(String::new, |place| {
            format!(
                "  [{} / {} / {}]",
                names.region(place.region),
                names.country(place.country),
                names.group(place.group)
            )
        });
        format!("{:>4}  {}{place}", slot.index(), summary(record))
    });
    let faults = list.unreadable().map(|fault| format!("Damaged: {fault}."));
    records.chain(faults).collect()
}

/// A record in one line, without its place.
fn summary(record: &RepeaterRecord) -> String {
    let names: Vec<String> = [record.name(), record.sub_name()]
        .iter()
        .filter(|name| !name.is_empty())
        .map(ToString::to_string)
        .collect();
    let (callsign, frequency) = (record.callsign(), record.frequency());
    let mut parts = vec![
        names.join(" / "),
        record.gateway().map_or_else(
            || callsign.to_string(),
            |gateway| format!("{callsign} via {gateway}"),
        ),
        match record.shift() {
            RepeaterShift::Off => frequency.to_string(),
            shift @ (RepeaterShift::Minus | RepeaterShift::Plus) => {
                format!("{frequency} {shift}{}", record.offset())
            }
        },
        record.mode().to_string(),
        record.position().map_or_else(String::new, |position| {
            let (latitude, longitude) = (position.latitude, position.longitude);
            format!("{:.5},{:.5}", latitude.degrees(), longitude.degrees())
        }),
        format!("UTC{}", record.utc_offset()),
    ];
    if record.is_locked_out() {
        parts.push("locked out".to_owned());
    }
    parts.retain(|part| !part.is_empty());
    parts.join("  ")
}

fn print_edit(prepared: &Prepared) {
    let shown = |record: Option<&RepeaterRecord>| record.map_or_else(|| "none".to_owned(), summary);
    aprintln!(
        "{} before: {}",
        prepared.slot,
        shown(prepared.before.as_ref())
    );
    aprintln!(
        "{} after:  {}",
        prepared.slot,
        shown(prepared.after.as_ref())
    );
}
