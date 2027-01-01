//! `mcp call-channel`: the frequency of a CALL channel.
//!
//! The rest of the channel's record stays as it is in the backup. In tuning
//! mode CALL the radio reports the stored record in its reply to `FO`.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use cli_console::aprintln;
use kenwood_tmd750::Channels;
use kenwood_tmd750::memory::{CallBand, CallChannel, CallMode};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::{Frequency, StoredCallsign, StoredChannel};
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// Set the frequency of a CALL channel.
///
/// Mode, step, shift and tones of the channel stay as they are, and so does its
/// name, which `mcp channel-names` changes. `mcp channels list` prints the CALL
/// channels of a backup.
#[derive(Debug, Parser)]
pub(crate) struct CallChannelRequest {
    #[command(subcommand)]
    command: CallChannelCommand,
}

#[derive(Debug, Subcommand)]
enum CallChannelCommand {
    /// Show the channel before and after the change, without a radio.
    Preview(EditRequest),
    /// Change the channel of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Set(SetRequest),
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct EditRequest {
    /// The `report.json` of a backup; `set` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// The CALL channel to change.
    #[arg(long, value_enum)]
    channel: Channel,
    /// The new receive frequency: 136 to 174 MHz for VHF, 216 to 260 MHz for 220,
    /// 410 to 470 MHz for UHF, each without the upper limit itself.
    #[arg(long, value_name = "MHZ")]
    frequency: String,
}

/// Arguments of `mcp call-channel set`.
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

/// A CALL channel as the command line names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Channel {
    /// VHF, FM.
    #[value(name = "vhf-fm")]
    VhfFm,
    /// VHF, DV.
    #[value(name = "vhf-dv")]
    VhfDv,
    /// 220 MHz, FM.
    #[value(name = "220-fm")]
    Band220Fm,
    /// 220 MHz, DV.
    #[value(name = "220-dv")]
    Band220Dv,
    /// UHF, FM.
    #[value(name = "uhf-fm")]
    UhfFm,
    /// UHF, DV.
    #[value(name = "uhf-dv")]
    UhfDv,
}

impl Channel {
    const fn call_channel(self) -> CallChannel {
        let (band, mode) = match self {
            Self::VhfFm => (CallBand::Vhf, CallMode::Fm),
            Self::VhfDv => (CallBand::Vhf, CallMode::Dv),
            Self::Band220Fm => (CallBand::Band220, CallMode::Fm),
            Self::Band220Dv => (CallBand::Band220, CallMode::Dv),
            Self::UhfFm => (CallBand::Uhf, CallMode::Fm),
            Self::UhfDv => (CallBand::Uhf, CallMode::Dv),
        };
        CallChannel::new(band, mode)
    }
}

/// The channel in the journal, spelled as on the command line.
pub(super) const fn label(channel: CallChannel) -> &'static str {
    match (channel.band(), channel.mode()) {
        (CallBand::Vhf, CallMode::Fm) => "vhf-fm",
        (CallBand::Vhf, CallMode::Dv) => "vhf-dv",
        (CallBand::Band220, CallMode::Fm) => "220-fm",
        (CallBand::Band220, CallMode::Dv) => "220-dv",
        (CallBand::Uhf, CallMode::Fm) => "uhf-fm",
        (CallBand::Uhf, CallMode::Dv) => "uhf-dv",
    }
}

/// A change, worked out from a backup.
struct Prepared {
    channel: CallChannel,
    before: StoredChannel,
    after: StoredChannel,
    replacement: Option<PageReplacement>,
}

impl EditRequest {
    /// Work out the change. Fails if the frequency is outside the channel's band.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let channel = self.channel.call_channel();
        let mut channels = Channels::read(snapshot.configuration())?;
        let before = channels
            .call_channel(channel)?
            .record()
            .cloned()
            .ok_or_else(|| CommandError(format!("the backup holds no {channel} record")))?;
        let mut after = before.clone();
        after.receive_frequency = Frequency::from_mhz_str(&self.frequency)?;
        channels.set_call_channel(channel, &after)?;
        let replacements = snapshot.replacements(|memory| channels.store(memory))?;
        Ok(Prepared {
            channel,
            before,
            after,
            replacement: replacements.into_iter().next(),
        })
    }
}

impl CallChannelRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, CallChannelCommand::Set(_)) && !explicit_port {
            return Err(CommandError(
                "mcp call-channel set requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &CallChannelRequest) -> Option<AppResult<()>> {
    match &request.command {
        CallChannelCommand::Preview(edit) => Some(preview(edit)),
        CallChannelCommand::Set(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &CallChannelRequest,
) -> AppResult<()> {
    match &request.command {
        CallChannelCommand::Set(request) => run_set(endpoint, baud, request).await,
        CallChannelCommand::Preview(edit) => preview(edit),
    }
}

async fn run_set(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &SetRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::CallChannel)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edit.backup)?;
    let prepared = request.edit.prepare(&snapshot)?;
    print_edit(&prepared);
    let Some(replacement) = &prepared.replacement else {
        return Err(CommandError(format!(
            "the backup's {} record already holds {}; nothing was opened",
            prepared.channel, prepared.after.receive_frequency
        ))
        .into());
    };
    let plan = PagePlan::pages(
        PlanKind::CallChannel,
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

fn preview(edit: &EditRequest) -> AppResult<()> {
    let prepared = edit.prepare(&Snapshot::load(&edit.backup)?)?;
    print_edit(&prepared);
    match &prepared.replacement {
        Some(replacement) => aprintln!(
            "Preview only; mcp call-channel set --apply writes page {:#07X}.",
            replacement.page().address().as_u32()
        ),
        None => {
            aprintln!("The backup's record already holds this frequency; set would write nothing.");
        }
    }
    Ok(())
}

fn print_edit(prepared: &Prepared) {
    aprintln!("{} before: {}", prepared.channel, text(&prepared.before));
    aprintln!("{} after:  {}", prepared.channel, text(&prepared.after));
}

/// Where a channel receives and transmits, with its mode, step and tones.
fn text(record: &StoredChannel) -> String {
    let mut record = record.clone();
    // The text does not have it, and a stored one can be of no use to a command.
    record.ur_call = StoredCallsign::CQCQCQ;
    let record = record.cat_record();
    record.map_or_else(|error| error.to_string(), |record| record.to_string())
}

/// The change in the journal: the channel and both frequencies.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let mut description = Map::new();
    let _previous = description.insert(
        "call_channel".to_owned(),
        json!({
            "channel": label(prepared.channel),
            "before_hz": prepared.before.receive_frequency.as_hz(),
            "after_hz": prepared.after.receive_frequency.as_hz(),
        }),
    );
    description
}
