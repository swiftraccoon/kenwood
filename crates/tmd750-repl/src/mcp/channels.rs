//! `mcp channels`: the memory channels. [`edit`] changes them.

use std::error::Error as _;
use std::fmt::Display;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::memory::CallChannel;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::{PhysicalChannel, WeatherChannel};
use kenwood_tmd750::{Channels, ChannelsError};

use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

mod edit;
#[cfg(test)]
pub(super) mod tests;

/// List, edit, store and clear memory channels.
///
/// The numbers are 000 to 999, L00 to L49 and U00 to U49 for the limits of a
/// program scan, and Pri for the priority channel.
#[derive(Debug, Parser)]
pub(crate) struct ChannelsRequest {
    #[command(subcommand)]
    command: ChannelsCommand,
}

#[derive(Debug, Subcommand)]
enum ChannelsCommand {
    /// Print the channels of a backup, the CALL and weather ones, too.
    List(ListRequest),
    /// Show what is stored before and after the change, without a radio.
    Preview(edit::EditSelection),
    /// Edit, store and clear channels of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Apply(edit::ApplyRequest),
}

#[derive(Debug, Args)]
struct ListRequest {
    /// The `report.json` of a backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
}

impl ChannelsRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, ChannelsCommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp channels apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &ChannelsRequest) -> Option<AppResult<()>> {
    match &request.command {
        ChannelsCommand::List(list) => Some(print_list(list)),
        ChannelsCommand::Preview(edits) => Some(edit::preview(edits)),
        ChannelsCommand::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ChannelsRequest,
) -> AppResult<()> {
    match &request.command {
        ChannelsCommand::Apply(apply) => edit::run_apply(endpoint, baud, apply).await,
        ChannelsCommand::List(list) => print_list(list),
        ChannelsCommand::Preview(edits) => edit::preview(edits),
    }
}

fn print_list(list: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&list.backup)?;
    for line in lines(&Channels::read(snapshot.configuration())?) {
        aprintln!("{line}");
    }
    Ok(())
}

/// One line per stored channel and per CALL and weather channel. For a channel
/// that cannot be decoded, the line has the reason.
fn lines(channels: &Channels) -> Vec<String> {
    let mut lines = Vec::new();
    let mut stored = 0_usize;
    for channel in PhysicalChannel::all() {
        match channels.entry(channel) {
            Ok(entry) if entry.record().is_none() => {}
            Ok(entry) => {
                stored += 1;
                if channel.index() < PhysicalChannel::FIRST_PROGRAM_SCAN {
                    lines.push(format!("{entry}, group {}", entry.flag().group()));
                } else {
                    lines.push(entry.to_string());
                }
            }
            Err(error) => lines.push(undecodable(channel, &error)),
        }
    }
    lines.push(format!("Stored memory channels: {stored}."));
    for (channel, entry) in CallChannel::ALL.into_iter().zip(channels.call_channels()) {
        lines.push(entry.map_or_else(
            |error| undecodable(channel, &error),
            |entry| entry.to_string(),
        ));
    }
    for (channel, entry) in WeatherChannel::all().zip(channels.weather_channels()) {
        lines.push(entry.map_or_else(
            |error| undecodable(channel, &error),
            |entry| entry.to_string(),
        ));
    }
    lines
}

/// The line of a channel whose bytes do not decode, with the reason.
fn undecodable(channel: impl Display, error: &ChannelsError) -> String {
    let reason = error
        .source()
        .map_or_else(|| error.to_string(), ToString::to_string);
    format!("{channel}: undecodable: {reason}")
}
