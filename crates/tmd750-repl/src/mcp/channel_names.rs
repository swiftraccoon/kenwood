//! `mcp channel-names`: the names of the memory channels, a table of its own in
//! the memory of the radio.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::memory::ChannelNameText;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::PhysicalChannel;
use kenwood_tmd750::{Channels, PageReplacement};
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::cat::parse_address;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// Name memory channels.
///
/// Storing a channel at the prompt keeps its name, and clearing it erases the
/// name. `mcp channels list` prints the names.
#[derive(Debug, Parser)]
pub(crate) struct ChannelNamesRequest {
    #[command(subcommand)]
    command: ChannelNamesCommand,
}

#[derive(Debug, Subcommand)]
enum ChannelNamesCommand {
    /// Show the names after the change, without a radio.
    Preview(NamesSelection),
    /// Change the names of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct NamesSelection {
    /// The `report.json` of a backup; `apply` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Name a channel, 000 to 999, L00 to L49, U00 to U49 or Pri; repeatable. NAME
    /// has at most 16 letters, digits, signs and spaces of ASCII.
    #[arg(
        long = "set",
        num_args = 2,
        value_names = ["CHANNEL", "NAME"],
        action = clap::ArgAction::Append,
        allow_hyphen_values = true
    )]
    set: Vec<String>,
    /// Remove the name of a channel; repeatable.
    #[arg(long = "clear", value_name = "CHANNEL", action = clap::ArgAction::Append)]
    clear: Vec<String>,
}

/// Arguments of `mcp channel-names apply`.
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

/// A change, worked out from a backup.
struct Prepared {
    entries: Vec<(String, Option<String>)>,
    replacements: Vec<PageReplacement>,
}

impl NamesSelection {
    /// Work out the change. Fails without one, for a channel or a name that cannot
    /// be, and for a channel that is given twice.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let mut channels = Channels::read(snapshot.configuration())?;
        let mut entries: Vec<(String, Option<String>)> = Vec::new();
        let (pairs, _) = self.set.as_chunks::<2>();
        let set = pairs.iter().map(|[channel, name]| (channel, Some(name)));
        let clear = self.clear.iter().map(|channel| (channel, None));
        for (channel, name) in set.chain(clear) {
            let address = parse_address(channel)?;
            let label = address.to_string();
            if entries.iter().any(|(named, _)| *named == label) {
                return Err(CommandError(format!(
                    "physical channel {} is named more than once",
                    PhysicalChannel::from(address).index()
                ))
                .into());
            }
            match name {
                Some(name) => channels.set_name(address, &ChannelNameText::new(name)?),
                None => channels.clear_name(address),
            }
            entries.push((label, name.cloned()));
        }
        if entries.is_empty() {
            return Err(CommandError(
                "give at least one --set CHANNEL NAME or --clear CHANNEL".to_owned(),
            )
            .into());
        }
        Ok(Prepared {
            entries,
            replacements: snapshot.replacements(|memory| channels.store(memory))?,
        })
    }
}

impl ChannelNamesRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, ChannelNamesCommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp channel-names apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &ChannelNamesRequest) -> Option<AppResult<()>> {
    match &request.command {
        ChannelNamesCommand::Preview(names) => Some(preview(names)),
        ChannelNamesCommand::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ChannelNamesRequest,
) -> AppResult<()> {
    match &request.command {
        ChannelNamesCommand::Apply(request) => run_apply(endpoint, baud, request).await,
        ChannelNamesCommand::Preview(names) => preview(names),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::ChannelNames)?;
    let snapshot = Snapshot::load_for_usb_write(&request.names.backup)?;
    let prepared = request.names.prepare(&snapshot)?;
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already contains every requested channel name; nothing was opened"
                .to_owned(),
        )
        .into());
    }
    print_plan(&prepared);
    let plan = PagePlan::pages(
        PlanKind::ChannelNames,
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

fn preview(names: &NamesSelection) -> AppResult<()> {
    let prepared = names.prepare(&Snapshot::load(&names.backup)?)?;
    print_plan(&prepared);
    aprintln!(
        "Preview only; mcp channel-names apply --apply writes {} pages.",
        prepared.replacements.len()
    );
    Ok(())
}

fn print_plan(prepared: &Prepared) {
    for (channel, name) in &prepared.entries {
        match name {
            Some(name) => aprintln!("Channel {channel}: {name:?}."),
            None => aprintln!("Channel {channel}: unnamed."),
        }
    }
    for replacement in &prepared.replacements {
        aprintln!(
            "Name-table page {:#07X} changes.",
            replacement.page().address().as_u32()
        );
    }
}

/// The change in the journal: each channel with its new name.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let mut description = Map::new();
    let _previous = description.insert(
        "channel_names".to_owned(),
        prepared
            .entries
            .iter()
            .map(|(channel, name)| json!({ "channel": channel, "name": name }))
            .collect(),
    );
    description
}
