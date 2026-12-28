//! `mcp channel-groups`: the group of a memory channel, a byte in the table of
//! the channel flags.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::Channels;
use kenwood_tmd750::memory::MemoryGroup;
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::PhysicalChannel;
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::cat::parse_address;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// Put memory channels into groups.
///
/// The channels must be stored. Storing a channel at the prompt puts it into
/// the group of its first digit, so store first and set the groups after it.
/// `mcp channels list` prints the groups and `mcp group-names list` their
/// names.
#[derive(Debug, Parser)]
pub(crate) struct ChannelGroupsRequest {
    #[command(subcommand)]
    command: ChannelGroupsCommand,
}

#[derive(Debug, Subcommand)]
enum ChannelGroupsCommand {
    /// Show the groups before and after the change, without a radio.
    Preview(GroupSelection),
    /// Change the groups of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct GroupSelection {
    /// The `report.json` of a backup; `apply` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Put CHANNEL, 000 to 999, into GROUP, 0 to 29; repeatable.
    #[arg(
        long = "set",
        num_args = 2,
        value_names = ["CHANNEL", "GROUP"],
        action = clap::ArgAction::Append
    )]
    set: Vec<String>,
}

/// Arguments of `mcp channel-groups apply`.
#[derive(Debug, Args)]
pub(super) struct ApplyRequest {
    #[command(flatten)]
    groups: GroupSelection,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

/// A channel with its group before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    channel: PhysicalChannel,
    before: u8,
    after: MemoryGroup,
}

/// A change, worked out from a backup.
struct Prepared {
    changes: Vec<Change>,
    replacements: Vec<PageReplacement>,
}

impl GroupSelection {
    /// Work out the change. Fails without one, for a number that is out of range,
    /// and for a channel that is not stored or is given twice.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let mut channels = Channels::read(snapshot.configuration())?;
        let mut changes: Vec<Change> = Vec::new();
        for [channel, group] in self.set.as_chunks::<2>().0 {
            let channel = PhysicalChannel::from(parse_address(channel)?);
            let group = group
                .parse()
                .map_err(|_| CommandError(format!("group {group:?} is not 0 to 29")))
                .and_then(|index| {
                    MemoryGroup::new(index).map_err(|error| CommandError(error.to_string()))
                })?;
            if changes.iter().any(|change| change.channel == channel) {
                return Err(CommandError(format!(
                    "physical channel {} is assigned a group more than once",
                    channel.index()
                ))
                .into());
            }
            let before = channels.entry(channel)?.flag().group();
            channels.set_group(channel, group)?;
            changes.push(Change {
                channel,
                before,
                after: group,
            });
        }
        if changes.is_empty() {
            return Err(CommandError("give at least one --set CHANNEL GROUP".to_owned()).into());
        }
        Ok(Prepared {
            changes,
            replacements: snapshot.replacements(|memory| channels.store(memory))?,
        })
    }
}

impl ChannelGroupsRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, ChannelGroupsCommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp channel-groups apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &ChannelGroupsRequest) -> Option<AppResult<()>> {
    match &request.command {
        ChannelGroupsCommand::Preview(groups) => Some(preview(groups)),
        ChannelGroupsCommand::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ChannelGroupsRequest,
) -> AppResult<()> {
    match &request.command {
        ChannelGroupsCommand::Apply(request) => run_apply(endpoint, baud, request).await,
        ChannelGroupsCommand::Preview(groups) => preview(groups),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::ChannelGroups)?;
    let snapshot = Snapshot::load_for_usb_write(&request.groups.backup)?;
    let prepared = request.groups.prepare(&snapshot)?;
    print_changes(&prepared);
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already holds these groups; nothing was opened".to_owned(),
        )
        .into());
    }
    let plan = PagePlan::pages(
        PlanKind::ChannelGroups,
        snapshot.identity(),
        &prepared.replacements,
        description(&prepared),
    );
    page_apply::run_usb(
        endpoint,
        baud,
        &plan,
        request.output.as_deref(),
        &request.groups.backup,
    )
    .await
}

fn preview(groups: &GroupSelection) -> AppResult<()> {
    let prepared = groups.prepare(&Snapshot::load(&groups.backup)?)?;
    print_changes(&prepared);
    if prepared.replacements.is_empty() {
        aprintln!("The backup already holds these groups; apply would write nothing.");
    } else {
        let pages: Vec<String> = prepared
            .replacements
            .iter()
            .map(|replacement| format!("{:#07X}", replacement.page().address().as_u32()))
            .collect();
        aprintln!(
            "Preview only; mcp channel-groups apply --apply writes pages {}.",
            pages.join(", ")
        );
    }
    Ok(())
}

fn print_changes(prepared: &Prepared) {
    for change in &prepared.changes {
        aprintln!(
            "Channel {}: group {} -> {}.",
            change.channel,
            change.before,
            change.after.index()
        );
    }
}

/// The change in the journal: each channel with its group before and after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let changes: Vec<Value> = prepared
        .changes
        .iter()
        .map(|change| {
            json!({
                "channel": change.channel.to_string(),
                "before": change.before,
                "after": change.after.index(),
            })
        })
        .collect();
    let mut description = Map::new();
    let _previous = description.insert("channel_groups".to_owned(), Value::Array(changes));
    description
}
