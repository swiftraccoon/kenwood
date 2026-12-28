//! `mcp group-names`: the names of the 30 groups of memory channels and of the
//! group of the weather channels.

use std::fmt;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::Channels;
use kenwood_tmd750::memory::MemoryGroup;
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::ChannelName;
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// List and change the names of the memory groups and of the weather group.
///
/// A radio with the factory names has GRP-0 to GRP-29 and Weather.
/// `mcp channel-groups` puts a channel into a group.
#[derive(Debug, Parser)]
pub(crate) struct GroupNamesRequest {
    #[command(subcommand)]
    command: GroupNamesCommand,
}

#[derive(Debug, Subcommand)]
enum GroupNamesCommand {
    /// Print the names in a backup, that of the weather channels, too.
    List(ListRequest),
    /// Show the names before and after the change, without a radio.
    Preview(NamesSelection),
    /// Change the names of the radio.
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
struct NamesSelection {
    /// The `report.json` of a backup; `apply` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Name a group, 0 to 29 or wx for the weather channels; repeatable. NAME has
    /// at most 16 characters. "" gives the group its factory name.
    #[arg(
        long = "set",
        num_args = 2,
        value_names = ["GROUP", "NAME"],
        action = clap::ArgAction::Append,
        allow_hyphen_values = true
    )]
    set: Vec<String>,
}

/// Arguments of `mcp group-names apply`.
#[derive(Debug, Args)]
pub(super) struct ApplyRequest {
    #[command(flatten)]
    names: NamesSelection,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

/// A group of memory channels, or that of the weather channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Memory(MemoryGroup),
    Weather,
}

impl Group {
    /// The group in the journal: its number, or `wx`.
    fn label(self) -> Value {
        match self {
            Self::Memory(group) => json!(group.index()),
            Self::Weather => json!("wx"),
        }
    }

    fn parse(text: &str) -> Result<Self, CommandError> {
        if text == "wx" {
            return Ok(Self::Weather);
        }
        text.parse()
            .ok()
            .and_then(|index| MemoryGroup::new(index).ok())
            .map(Self::Memory)
            .ok_or_else(|| CommandError(format!("group {text:?} is not 0 to 29 or wx")))
    }

    fn name(self, channels: &Channels) -> ChannelName {
        match self {
            Self::Memory(group) => channels.group_name(group),
            Self::Weather => channels.weather_group_name(),
        }
    }

    fn set_name(self, channels: &mut Channels, name: ChannelName) {
        match self {
            Self::Memory(group) => channels.set_group_name(group, name),
            Self::Weather => channels.set_weather_group_name(name),
        }
    }
}

impl fmt::Display for Group {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Memory(group) => write!(formatter, "Group {}", group.index()),
            Self::Weather => formatter.write_str("Weather group"),
        }
    }
}

/// A group with its name before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    group: Group,
    before: String,
    after: String,
}

/// A change, worked out from a backup.
struct Prepared {
    changes: Vec<Change>,
    replacements: Vec<PageReplacement>,
}

impl NamesSelection {
    /// Work out the change. Fails without one, for a group or a name that cannot
    /// be, and for a group that is given twice.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let mut channels = Channels::read(snapshot.configuration())?;
        let mut changes: Vec<Change> = Vec::new();
        for [group, name] in self.set.as_chunks::<2>().0 {
            let group = Group::parse(group)?;
            if changes.iter().any(|change| change.group == group) {
                return Err(CommandError(format!("{group} is named more than once")).into());
            }
            let before = group.name(&channels).text();
            group.set_name(&mut channels, name.parse()?);
            changes.push(Change {
                group,
                before,
                after: group.name(&channels).text(),
            });
        }
        if changes.is_empty() {
            return Err(CommandError("give at least one --set GROUP NAME".to_owned()).into());
        }
        Ok(Prepared {
            changes,
            replacements: snapshot.replacements(|memory| channels.store(memory))?,
        })
    }
}

impl GroupNamesRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, GroupNamesCommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp group-names apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &GroupNamesRequest) -> Option<AppResult<()>> {
    match &request.command {
        GroupNamesCommand::List(list) => Some(print_list(list)),
        GroupNamesCommand::Preview(names) => Some(preview(names)),
        GroupNamesCommand::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &GroupNamesRequest,
) -> AppResult<()> {
    match &request.command {
        GroupNamesCommand::Apply(request) => run_apply(endpoint, baud, request).await,
        GroupNamesCommand::List(list) => print_list(list),
        GroupNamesCommand::Preview(names) => preview(names),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::GroupNames)?;
    let snapshot = Snapshot::load_for_usb_write(&request.names.backup)?;
    let prepared = request.names.prepare(&snapshot)?;
    print_changes(&prepared);
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already holds these names; nothing was opened".to_owned(),
        )
        .into());
    }
    let plan = PagePlan::pages(
        PlanKind::GroupNames,
        snapshot.identity(),
        &prepared.replacements,
        description(&prepared),
    );
    page_apply::run_usb(
        endpoint,
        baud,
        &plan,
        request.output.as_deref(),
        &request.names.backup,
    )
    .await
}

fn print_list(request: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    let channels = Channels::read(snapshot.configuration())?;
    let groups = MemoryGroup::all().map(Group::Memory);
    for group in groups.chain([Group::Weather]) {
        aprintln!("{group}: {:?}", group.name(&channels).text());
    }
    Ok(())
}

fn preview(names: &NamesSelection) -> AppResult<()> {
    let prepared = names.prepare(&Snapshot::load(&names.backup)?)?;
    print_changes(&prepared);
    if prepared.replacements.is_empty() {
        aprintln!("The backup already holds these names; apply would write nothing.");
    } else {
        let pages: Vec<String> = prepared
            .replacements
            .iter()
            .map(|replacement| format!("{:#07X}", replacement.page().address().as_u32()))
            .collect();
        aprintln!(
            "Preview only; mcp group-names apply --apply writes pages {}.",
            pages.join(", ")
        );
    }
    Ok(())
}

fn print_changes(prepared: &Prepared) {
    for Change {
        group,
        before,
        after,
    } in &prepared.changes
    {
        aprintln!("{group}: {before:?} -> {after:?}");
    }
}

/// The change in the journal: each group with its name before and after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let changes: Vec<Value> = prepared
        .changes
        .iter()
        .map(|change| {
            json!({
                "group": change.group.label(),
                "before": change.before,
                "after": change.after,
            })
        })
        .collect();
    let mut description = Map::new();
    let _previous = description.insert("group_names".to_owned(), Value::Array(changes));
    description
}
