//! `mcp channels preview` and `apply`: store and clear channels.
//!
//! The records get the bytes that the CAT command `ME` writes. Unlike `ME`, a
//! store keeps the group of the channel, and the priority channel can be
//! written.

use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::Args;
use cli_console::aprintln;
use kenwood_tmd750::memory::vfo::VfoMemory;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::{Band, CatMemoryChannelRecord, MemoryChannelAddress, PhysicalChannel};
use kenwood_tmd750::{Channels, PageReplacement, Profile};
use serde_json::{Map, Value, json};

use crate::cat::parse_address;
use crate::mcp::page_apply::{self, PagePlan, PlanKind};
use crate::mcp::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// Arguments of `mcp channels preview`.
#[derive(Debug, Args)]
#[command(next_line_help = true)]
pub(super) struct EditSelection {
    /// The `report.json` of a backup; `apply` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Store CHANNEL from SOURCE; repeatable. SOURCE is a stored channel, or a or b
    /// for what the VFO of that band holds in the profile PM Off. The name and the
    /// group of CHANNEL stay; the scan lockout is that of SOURCE, off for a VFO.
    #[arg(
        long = "store",
        num_args = 2,
        value_names = ["CHANNEL", "SOURCE"],
        action = clap::ArgAction::Append
    )]
    store: Vec<String>,
    /// Clear a channel and its name; repeatable.
    #[arg(long = "clear", value_name = "CHANNEL", action = clap::ArgAction::Append)]
    clear: Vec<String>,
}

/// Arguments of `mcp channels apply`.
#[derive(Debug, Args)]
pub(super) struct ApplyRequest {
    #[command(flatten)]
    edits: EditSelection,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

/// A channel before and after, with the fields of the new record as the radio
/// reports them over CAT.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    address: MemoryChannelAddress,
    before: String,
    after: String,
    record: Option<String>,
}

/// A change, worked out from a backup.
struct Prepared {
    changes: Vec<Change>,
    replacements: Vec<PageReplacement>,
}

impl EditSelection {
    /// Work out the change. Fails without one, for a channel that cannot be or is
    /// given twice, and for an empty source.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let before = Channels::read(snapshot.configuration())?;
        let mut after = before.clone();
        let mut changes = BTreeMap::new();
        let (pairs, _) = self.store.as_chunks::<2>();
        let store = pairs
            .iter()
            .map(|[channel, source]| (channel, Some(source)));
        let clear = self.clear.iter().map(|channel| (channel, None));
        for (channel, source) in store.chain(clear) {
            let address = parse_address(channel)?;
            let record = source
                .map(|source| source_record(snapshot, &before, source))
                .transpose()?;
            match &record {
                Some(record) => after.set(address, record)?,
                None => after.clear(address),
            }
            let empty = || "empty".to_owned();
            let change = Change {
                address,
                before: before
                    .entry(address)?
                    .record()
                    .map_or_else(empty, |record| {
                        format!("{} {}", record.receive_frequency, record.mode)
                    }),
                after: record.as_ref().map_or_else(empty, |record| {
                    let channel = &record.channel;
                    format!("{} {}", channel.receive_frequency, channel.mode)
                }),
                record: record.as_ref().map(CatMemoryChannelRecord::to_wire_fields),
            };
            let place = PhysicalChannel::from(address);
            if changes.insert(place, change).is_some() {
                return Err(CommandError(format!(
                    "memory channel {address} is planned more than once"
                ))
                .into());
            }
        }
        if changes.is_empty() {
            return Err(CommandError(
                "give at least one --store CHANNEL SOURCE or --clear CHANNEL".to_owned(),
            )
            .into());
        }
        Ok(Prepared {
            changes: changes.into_values().collect(),
            replacements: snapshot.replacements(|memory| after.store(memory))?,
        })
    }
}

/// The record that `source` holds: a stored channel, or the VFO of a band in PM
/// Off.
fn source_record(
    snapshot: &Snapshot,
    channels: &Channels,
    source: &str,
) -> AppResult<CatMemoryChannelRecord> {
    let band = match source {
        "a" | "A" => Some(Band::A),
        "b" | "B" => Some(Band::B),
        _ => None,
    };
    if let Some(band) = band {
        let memory = VfoMemory::read(snapshot.configuration(), Profile::PmOff)?;
        let record = memory.current(band).cat_record()?;
        return Ok(CatMemoryChannelRecord::from_channel(record, false));
    }
    let address = parse_address(source)?;
    let entry = channels.entry(address)?;
    let record = entry
        .record()
        .ok_or_else(|| CommandError(format!("source channel {address} is empty")))?;
    Ok(CatMemoryChannelRecord::from_channel(
        record.cat_record()?,
        entry.flag().scan_lockout(),
    ))
}

pub(super) async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::MemoryChannels)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edits.backup)?;
    let prepared = request.edits.prepare(&snapshot)?;
    print_changes(&prepared);
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already holds these channels; nothing was opened".to_owned(),
        )
        .into());
    }
    let plan = PagePlan::pages(
        PlanKind::MemoryChannels,
        snapshot.identity(),
        &prepared.replacements,
        description(&prepared),
    );
    page_apply::run_usb(
        endpoint,
        baud,
        &plan,
        request.output.as_deref(),
        &request.edits.backup,
    )
    .await
}

pub(super) fn preview(edits: &EditSelection) -> AppResult<()> {
    let prepared = edits.prepare(&Snapshot::load(&edits.backup)?)?;
    print_changes(&prepared);
    if prepared.replacements.is_empty() {
        aprintln!("The backup already holds these channels; apply would write nothing.");
    } else {
        let pages: Vec<String> = prepared
            .replacements
            .iter()
            .map(|replacement| format!("{:#07X}", replacement.page().address().as_u32()))
            .collect();
        aprintln!(
            "Preview only; mcp channels apply --apply writes pages {}.",
            pages.join(", ")
        );
    }
    Ok(())
}

fn print_changes(prepared: &Prepared) {
    for change in &prepared.changes {
        aprintln!(
            "Channel {}: {} -> {}.",
            change.address,
            change.before,
            change.after
        );
    }
}

/// The change in the journal.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let changes: Vec<Value> = prepared
        .changes
        .iter()
        .map(|change| {
            json!({
                "channel": change.address.to_string(),
                "before": change.before,
                "after": change.after,
                "record": change.record,
            })
        })
        .collect();
    let mut description = Map::new();
    let _previous = description.insert("memory_channels".to_owned(), Value::Array(changes));
    description
}
