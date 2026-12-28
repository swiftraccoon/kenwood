//! `mcp channel-names`: the names of the memory, CALL and weather channels, a
//! table of its own in the memory of the radio.

use std::fmt;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::Channels;
use kenwood_tmd750::memory::CallChannel;
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::{ChannelName, MemoryChannelAddress, WeatherChannel};
use serde_json::{Map, Value, json};

use super::call_channel;
use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::cat::parse_address;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// Name channels, the CALL and weather ones, too.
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
    /// Name a channel; repeatable. CHANNEL is 000 to 999, L00 to L49, U00 to U49 or
    /// Pri, a weather channel wx1 to wx10, or a CALL channel: vhf-fm, vhf-dv,
    /// 220-fm, 220-dv, uhf-fm or uhf-dv. NAME has at most 16 characters.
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

/// A channel that has a name, printed as the command line and the journal spell
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NamedChannel {
    Memory(MemoryChannelAddress),
    Call(CallChannel),
    Weather(WeatherChannel),
}

impl NamedChannel {
    fn parse(text: &str) -> AppResult<Self> {
        let call = CallChannel::ALL.into_iter().map(Self::Call);
        let weather = WeatherChannel::all().map(Self::Weather);
        if let Some(channel) = call
            .chain(weather)
            .find(|channel| channel.to_string() == text)
        {
            return Ok(channel);
        }
        Ok(Self::Memory(parse_address(text)?))
    }

    fn set_name(self, channels: &mut Channels, name: ChannelName) {
        match self {
            Self::Memory(address) => channels.set_name(address, name),
            Self::Call(channel) => channels.set_call_channel_name(channel, name),
            Self::Weather(channel) => channels.set_weather_channel_name(channel, name),
        }
    }
}

impl fmt::Display for NamedChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Memory(address) => address.fmt(formatter),
            Self::Call(channel) => formatter.write_str(call_channel::label(*channel)),
            Self::Weather(channel) => write!(formatter, "wx{}", channel.number()),
        }
    }
}

/// A change, worked out from a backup.
struct Prepared {
    entries: Vec<(NamedChannel, ChannelName)>,
    replacements: Vec<PageReplacement>,
}

impl NamesSelection {
    /// Work out the change. Fails without one, for a channel or a name that cannot
    /// be, and for a channel that is given twice.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let mut channels = Channels::read(snapshot.configuration())?;
        let mut entries: Vec<(NamedChannel, ChannelName)> = Vec::new();
        let (pairs, _) = self.set.as_chunks::<2>();
        let set = pairs.iter().map(|[channel, name]| (channel, name.as_str()));
        let clear = self.clear.iter().map(|channel| (channel, ""));
        for (channel, name) in set.chain(clear) {
            let channel = NamedChannel::parse(channel)?;
            if entries.iter().any(|(named, _)| *named == channel) {
                return Err(
                    CommandError(format!("channel {channel} is named more than once")).into(),
                );
            }
            let name = ChannelName::new(name)?;
            channel.set_name(&mut channels, name);
            entries.push((channel, name));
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
        if name.is_empty() {
            aprintln!("Channel {channel}: unnamed.");
        } else {
            aprintln!("Channel {channel}: {:?}.", name.text());
        }
    }
    for replacement in &prepared.replacements {
        aprintln!(
            "Name-table page {:#07X} changes.",
            replacement.page().address().as_u32()
        );
    }
}

/// The change in the journal: each channel with its new name, or `null` for
/// none.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let entry = |(channel, name): &(NamedChannel, ChannelName)| {
        let name = (!name.is_empty()).then(|| name.text());
        json!({ "channel": channel.to_string(), "name": name })
    };
    let mut description = Map::new();
    let _previous = description.insert(
        "channel_names".to_owned(),
        prepared.entries.iter().map(entry).collect(),
    );
    description
}
