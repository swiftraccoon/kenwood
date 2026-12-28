//! `mcp callsign-list`: the D-STAR callsign list.
//!
//! A change takes the list of the backup in the order that the radio shows,
//! removes entries, and adds others at the end. The others keep their slots.

use std::collections::BTreeSet;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::memory::StoredText;
use kenwood_tmd750::memory::callsign_list::{
    CALLSIGN_LIST_CAPACITY, CallsignEntry, CallsignList, CallsignSlot,
};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::DstarCallsign;
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// List the D-STAR callsign list, add and remove entries.
///
/// The list holds up to 300 entries, and each callsign once. In a name or memo,
/// a letter such as ę takes the room of two. `mcp export callsign-list` writes
/// the list as a file for the radio's microSD card.
#[derive(Debug, Parser)]
pub(crate) struct CallsignListRequest {
    #[command(subcommand)]
    command: CallsignListCommand,
}

#[derive(Debug, Subcommand)]
enum CallsignListCommand {
    /// Print the entries of a backup.
    List(ListRequest),
    /// Show the list after the changes, without a radio.
    Preview(EditRequest),
    /// Change the list of the radio.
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
    /// Remove the entry with this number in `list`; repeatable. The numbers are
    /// those of the backup, however many entries are removed.
    #[arg(long = "remove", value_name = "POSITION", action = clap::ArgAction::Append)]
    remove: Vec<usize>,
    /// Add an entry at the end; repeatable. NAME has at most 16 characters,
    /// CALLSIGN 8 and MEMO 32; "" is no memo.
    #[arg(
        long = "add",
        num_args = 3,
        value_names = ["NAME", "CALLSIGN", "MEMO"],
        action = clap::ArgAction::Append,
        allow_hyphen_values = true
    )]
    add: Vec<String>,
}

/// Arguments of `mcp callsign-list apply`.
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

/// A change, worked out from a backup.
struct Prepared {
    before: CallsignList,
    after: CallsignList,
    replacements: Vec<PageReplacement>,
}

impl EditRequest {
    /// Work out the change. Fails without one, for a number that the list does not
    /// have or that is given twice, for a callsign that the list has already, and
    /// for a text or a list that is too long.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        if self.remove.is_empty() && self.add.is_empty() {
            return Err(CommandError(
                "give at least one --add NAME CALLSIGN MEMO or --remove POSITION".to_owned(),
            )
            .into());
        }
        let before = CallsignList::read(snapshot.configuration())?;
        let slots: Vec<CallsignSlot> = before.iter().map(|(slot, _)| slot).collect();
        let mut removed = BTreeSet::new();
        let mut after = before.clone();
        for &position in &self.remove {
            let slot = position.checked_sub(1).and_then(|index| slots.get(index));
            let Some(&slot) = slot else {
                return Err(CommandError(format!(
                    "position {position} is not in the backup's list of {} entries",
                    slots.len()
                ))
                .into());
            };
            if !removed.insert(position) {
                return Err(
                    CommandError(format!("position {position} is removed more than once")).into(),
                );
            }
            let _entry = after.remove(slot);
        }
        for [name, callsign, memo] in self.add.as_chunks::<3>().0 {
            let _slot = after.push(CallsignEntry::new(
                StoredText::new(name)?,
                DstarCallsign::new(callsign)?,
                StoredText::new(memo)?,
            ))?;
        }
        Ok(Prepared {
            replacements: snapshot.replacements(|memory| after.store(memory))?,
            before,
            after,
        })
    }
}

impl CallsignListRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, CallsignListCommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp callsign-list apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &CallsignListRequest) -> Option<AppResult<()>> {
    match &request.command {
        CallsignListCommand::List(list) => Some(print_list(list)),
        CallsignListCommand::Preview(edit) => Some(preview(edit)),
        CallsignListCommand::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &CallsignListRequest,
) -> AppResult<()> {
    match &request.command {
        CallsignListCommand::Apply(request) => run_apply(endpoint, baud, request).await,
        CallsignListCommand::List(list) => print_list(list),
        CallsignListCommand::Preview(edit) => preview(edit),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::CallsignList)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edit.backup)?;
    let prepared = request.edit.prepare(&snapshot)?;
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already contains the edited list; nothing was opened".to_owned(),
        )
        .into());
    }
    print_entries("After", &prepared.after);
    print_pages(&prepared);
    let plan = PagePlan::pages(
        PlanKind::CallsignList,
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

fn print_list(request: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    print_entries("Backup", &CallsignList::read(snapshot.configuration())?);
    Ok(())
}

fn preview(edit: &EditRequest) -> AppResult<()> {
    let prepared = edit.prepare(&Snapshot::load(&edit.backup)?)?;
    print_entries("After", &prepared.after);
    print_pages(&prepared);
    aprintln!(
        "Preview only; mcp callsign-list apply --apply writes {} pages.",
        prepared.replacements.len()
    );
    Ok(())
}

fn print_entries(heading: &str, list: &CallsignList) {
    aprintln!(
        "{heading}: {} of {CALLSIGN_LIST_CAPACITY} entries.",
        list.len()
    );
    for line in lines(list) {
        aprintln!("{line}");
    }
}

/// A line for each entry, and one for each thing that is wrong with the list.
fn lines(list: &CallsignList) -> Vec<String> {
    let entries = (1..).zip(list).map(|(position, (slot, entry))| {
        format!(
            "{position:>3}. {:?} {:?} memo {:?} (slot {}).",
            entry.name().to_string(),
            entry.callsign().as_str(),
            entry.memo().to_string(),
            slot.index()
        )
    });
    let faults = list.unreadable().map(|fault| format!("Damaged: {fault}."));
    entries.chain(faults).collect()
}

fn print_pages(prepared: &Prepared) {
    for replacement in &prepared.replacements {
        aprintln!(
            "Page {:#07X} changes.",
            replacement.page().address().as_u32()
        );
    }
}

/// The change in the journal: the list before and after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let entries = |list: &CallsignList| -> Value {
        list.iter()
            .map(|(slot, entry)| {
                json!({
                    "slot": slot.index(),
                    "name": entry.name().to_string(),
                    "callsign": entry.callsign().as_str(),
                    "memo": entry.memo().to_string(),
                })
            })
            .collect()
    };
    let mut description = Map::new();
    let _previous = description.insert(
        "callsign_list".to_owned(),
        json!({
            "before": entries(&prepared.before),
            "after": entries(&prepared.after),
        }),
    );
    description
}
