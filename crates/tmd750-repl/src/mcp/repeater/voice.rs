//! `mcp repeater names` and `mcp repeater voice`: the world regions, countries
//! and groups of the repeater list. Each has a name, a country or group also a
//! voice code.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::memory::repeater_list::{
    CountryIndex, GroupIndex, RegionIndex, RepeaterNames, VoiceCode,
};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use serde_json::{Map, Value, json};

use crate::mcp::page_apply::{self, PagePlan, PlanKind};
use crate::mcp::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// Arguments of `mcp repeater names`.
#[derive(Debug, Args)]
pub(super) struct NamesRequest {
    /// The `report.json` of a backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
}

/// Change the voice code of a country or a group.
///
/// It is a short code such as JPN. How the radio uses it is not known.
#[derive(Debug, Parser)]
pub(super) struct VoiceRequest {
    #[command(subcommand)]
    command: VoiceCommand,
}

#[derive(Debug, Subcommand)]
enum VoiceCommand {
    /// Show the code before and after the change, without a radio.
    Preview(VoiceEdit),
    /// Change the code on the radio.
    #[command(after_help = crate::mcp::WRITE_HELP)]
    Set(VoiceSet),
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct VoiceEdit {
    /// The `report.json` of a backup; `set` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// The number of the country in `mcp repeater names`, 0 to 149.
    #[arg(long, value_name = "INDEX", conflicts_with = "group")]
    country: Option<u8>,
    /// The number of the group in `mcp repeater names`, 0 to 299.
    #[arg(long, value_name = "INDEX")]
    group: Option<u16>,
    /// The code, up to four capital letters and digits.
    #[arg(long, conflicts_with = "clear")]
    code: Option<String>,
    /// Remove the code.
    #[arg(long)]
    clear: bool,
}

/// Arguments of `mcp repeater voice set`.
#[derive(Debug, Args)]
struct VoiceSet {
    #[command(flatten)]
    edit: VoiceEdit,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

/// A country or a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Country(CountryIndex),
    Group(GroupIndex),
}

/// A change, worked out from a backup.
struct Prepared {
    entry: Entry,
    name: String,
    before: VoiceCode,
    after: VoiceCode,
    replacements: Vec<PageReplacement>,
}

impl VoiceEdit {
    /// Work out the change.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let entry = match (self.country, self.group) {
            (Some(index), None) => Entry::Country(CountryIndex::new(index)?),
            (None, Some(index)) => Entry::Group(GroupIndex::new(index)?),
            _ => {
                return Err(
                    CommandError("give --country INDEX or --group INDEX".to_owned()).into(),
                );
            }
        };
        let after = match (&self.code, self.clear) {
            (Some(code), false) => VoiceCode::new(code)?,
            (None, true) => VoiceCode::EMPTY,
            _ => return Err(CommandError("give --code CODE or --clear".to_owned()).into()),
        };
        let mut names = RepeaterNames::read(snapshot.configuration())?;
        let (name, before) = match entry {
            Entry::Country(index) => {
                let before = names.country_voice(index);
                names.set_country_voice(index, after);
                (names.country(index).to_string(), before)
            }
            Entry::Group(index) => {
                let before = names.group_voice(index);
                names.set_group_voice(index, after);
                (names.group(index).to_string(), before)
            }
        };
        Ok(Prepared {
            entry,
            name,
            before,
            after,
            replacements: snapshot.replacements(|memory| names.store(memory))?,
        })
    }
}

impl VoiceRequest {
    pub(super) const fn writes(&self) -> bool {
        matches!(self.command, VoiceCommand::Set(_))
    }

    pub(super) fn run_offline(&self) -> Option<AppResult<()>> {
        match &self.command {
            VoiceCommand::Preview(edit) => Some(preview(edit)),
            VoiceCommand::Set(_) => None,
        }
    }

    pub(super) async fn run_selected(
        &self,
        endpoint: &SerialCandidate,
        baud: std::num::NonZeroU32,
    ) -> AppResult<()> {
        match &self.command {
            VoiceCommand::Set(request) => run_set(endpoint, baud, request).await,
            VoiceCommand::Preview(edit) => preview(edit),
        }
    }
}

async fn run_set(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &VoiceSet,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::Repeater)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edit.backup)?;
    let prepared = request.edit.prepare(&snapshot)?;
    print_edit(&prepared);
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already holds this voice code; nothing was opened".to_owned(),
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

fn preview(edit: &VoiceEdit) -> AppResult<()> {
    let prepared = edit.prepare(&Snapshot::load(&edit.backup)?)?;
    print_edit(&prepared);
    if prepared.replacements.is_empty() {
        aprintln!("The backup already holds this voice code; set would write nothing.");
    } else {
        aprintln!(
            "Preview only; mcp repeater voice set --apply writes page {:#07X}.",
            prepared
                .replacements
                .first()
                .map_or(0, |replacement| replacement.page().address().as_u32())
        );
    }
    Ok(())
}

pub(super) fn print_names(request: &NamesRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    for line in name_lines(&RepeaterNames::read(snapshot.configuration())?) {
        aprintln!("{line}");
    }
    Ok(())
}

/// A line for each world region, country and group that has a name or a code.
fn name_lines(names: &RepeaterNames) -> Vec<String> {
    let show = |code: VoiceCode| {
        if code.is_empty() {
            "no voice code".to_owned()
        } else {
            format!("voice code {code}")
        }
    };
    let mut lines = vec!["World regions:".to_owned()];
    for index in (0..RegionIndex::COUNT).filter_map(|index| RegionIndex::new(index).ok()) {
        let name = names.region(index);
        if !name.is_empty() {
            lines.push(format!("  {:>3} {name}", index.get()));
        }
    }
    lines.push("Countries:".to_owned());
    for index in (0..CountryIndex::COUNT).filter_map(|index| CountryIndex::new(index).ok()) {
        let (name, code) = (names.country(index), names.country_voice(index));
        if !name.is_empty() || !code.is_empty() {
            lines.push(format!("  {:>3} {name}: {}", index.get(), show(code)));
        }
    }
    lines.push("Groups:".to_owned());
    for index in (0..GroupIndex::COUNT).filter_map(|index| GroupIndex::new(index).ok()) {
        let (name, code) = (names.group(index), names.group_voice(index));
        if !name.is_empty() || !code.is_empty() {
            lines.push(format!("  {:>3} {name}: {}", index.get(), show(code)));
        }
    }
    lines
}

fn print_edit(prepared: &Prepared) {
    let (table, index) = match prepared.entry {
        Entry::Country(index) => ("Country", u16::from(index.get())),
        Entry::Group(index) => ("Group", index.get()),
    };
    aprintln!(
        "{table} {index} {}: voice code {:?} -> {:?}.",
        prepared.name,
        prepared.before.as_str(),
        prepared.after.as_str()
    );
}

/// The change in the journal: the country or group, and its code before and
/// after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let (table, index) = match prepared.entry {
        Entry::Country(index) => ("country", u16::from(index.get())),
        Entry::Group(index) => ("group", index.get()),
    };
    let mut description = Map::new();
    let _previous = description.insert(
        "voice".to_owned(),
        json!({
            "table": table,
            "index": index,
            "name": prepared.name,
            "before": prepared.before.as_str(),
            "after": prepared.after.as_str(),
        }),
    );
    description
}
