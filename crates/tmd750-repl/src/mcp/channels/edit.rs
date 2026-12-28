//! `mcp channels preview` and `apply` edit, store and clear channels.
//!
//! A store starts with the whole record of the source, its D-STAR repeaters
//! too, and an edit with that of the channel, or with the frequency that is
//! given for an empty one. Both keep the name and the group of the channel
//! unless a new one is given.

use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::Args;
use cli_console::aprintln;
use kenwood_tmd750::memory::vfo::VfoMemory;
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::{
    Band, CatMemoryChannelRecord, MemoryChannelAddress, Page, PhysicalChannel, StoredChannel,
    StoredChannelEntry,
};
use kenwood_tmd750::{Channels, Profile};
use serde_json::{Map, Value, json};

use crate::cat::parse_address;
use crate::mcp::page_apply::{self, PagePlan, PlanKind};
use crate::mcp::snapshot::Snapshot;
use crate::{AppResult, CommandError};

use self::fields::Fields;
use super::{repeaters, undecodable};

mod fields;
#[cfg(test)]
mod tests;

/// Arguments of `mcp channels preview`.
#[derive(Debug, Args)]
#[command(next_line_help = true)]
pub(super) struct EditSelection {
    /// The `report.json` of a backup; `apply` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Edit one channel. Supply at least one channel field. An empty channel needs
    /// --frequency, and is FM without an offset and a tone unless you give them.
    /// The same fields can be used with a single --store instead.
    #[arg(long, value_name = "CHANNEL", value_parser = parse_address, conflicts_with_all = ["store", "clear"])]
    edit: Option<MemoryChannelAddress>,
    #[command(flatten)]
    fields: Fields,
    /// Store CHANNEL from SOURCE; repeatable. SOURCE is a stored channel, or a or b
    /// for the VFO of that band in the profile PM Off. The name and the group of
    /// CHANNEL stay and the scan lockout comes from SOURCE (off for a VFO) unless
    /// overridden.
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

impl Prepared {
    fn writes(&self) -> impl Iterator<Item = &PageReplacement> {
        self.replacements.iter().filter(|page| !page.is_noop())
    }
}

impl EditSelection {
    /// Work out the change. Fails without one, for a channel that cannot be or is
    /// given twice, and for an empty source.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let (pairs, _) = self.store.as_chunks::<2>();
        let has_fields = self.fields != Fields::default();
        if self.edit.is_some() && !has_fields {
            return Err(CommandError("give at least one field with --edit".to_owned()).into());
        }
        if has_fields && self.edit.is_none() && (pairs.len() != 1 || !self.clear.is_empty()) {
            return Err(
                CommandError("channel fields need one --edit or one --store".to_owned()).into(),
            );
        }
        let memory = snapshot.configuration();
        let before = Channels::read(memory)?;
        let mut after = before.clone();
        let mut changes = BTreeMap::new();
        let mut guards = Vec::new();
        let store = pairs
            .iter()
            .map(|[channel, source]| (parse_address(channel), Some(source)));
        let clear = self
            .clear
            .iter()
            .map(|channel| (parse_address(channel), None));
        let edit = self.edit.map(|address| (Ok(address), None));
        for (address, source) in store.chain(clear).chain(edit) {
            let address = address?;
            guards.extend(Channels::entry_pages(address));
            if source.is_some() || self.edit.is_some() {
                let mut edit = self.fields.edit()?;
                if let Some(source) = source {
                    let (record, lockout) = read_source(snapshot, &before, source, &mut guards)?;
                    edit.source = Some(record);
                    // The other channels have no lockout to take over.
                    if matches!(address, MemoryChannelAddress::Regular(_)) {
                        edit.scan_lockout = edit.scan_lockout.or(Some(lockout));
                    }
                }
                after.edit(address, &edit)?;
                let entry = after.entry(address)?;
                if edit.reverse == Some(true) && entry.record().is_some_and(StoredChannel::split) {
                    return Err(CommandError(format!(
                        "channel {address} transmits on a frequency of its own and has no reverse"
                    ))
                    .into());
                }
            } else {
                after.clear(address);
            }
            let entry = after.entry(address)?;
            let record = entry
                .record()
                .map(|record| {
                    record.cat_record().map(|channel| {
                        CatMemoryChannelRecord::from_channel(channel, entry.flag().scan_lockout())
                            .to_wire_fields()
                    })
                })
                .transpose()?;
            let change = Change {
                address,
                before: before
                    .entry(address)
                    .map_or_else(|error| undecodable(&error), |entry| summary(&entry)),
                after: summary(&entry),
                record,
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
                "give at least one --store CHANNEL SOURCE, --edit CHANNEL or --clear CHANNEL"
                    .to_owned(),
            )
            .into());
        }
        let mut target = memory.clone();
        after.store(&mut target)?;
        Ok(Prepared {
            changes: changes.into_values().collect(),
            replacements: memory.guarded_replacements(&target, guards)?,
        })
    }
}

/// Include the fields that a frequency and mode alone cannot distinguish.
fn summary(entry: &StoredChannelEntry) -> String {
    let Some(record) = entry.record() else {
        return "empty".to_owned();
    };
    let tuning = record.cat_record().map_or_else(
        |_| format!("{} {}", record.receive_frequency, record.mode.mode()),
        |channel| channel.to_string(),
    );
    let lockout = if entry.flag().scan_lockout() {
        "on"
    } else {
        "off"
    };
    format!(
        "{tuning}, TX step {}, URCALL {:?}{}, DV SQL {}, code {}, name {:?}, group {}, lockout {lockout}",
        record.transmit_step,
        record.ur_call.text(),
        repeaters(record),
        record.digital_squelch,
        record.digital_code,
        entry.name().text(),
        entry.flag().group()
    )
}

/// The record of `source` and whether a scan skips it: a stored channel, or the
/// VFO of a band in PM Off.
fn read_source(
    snapshot: &Snapshot,
    channels: &Channels,
    source: &str,
    guards: &mut Vec<Page>,
) -> AppResult<(StoredChannel, bool)> {
    let band = match source {
        "a" | "A" => Some(Band::A),
        "b" | "B" => Some(Band::B),
        _ => None,
    };
    if let Some(band) = band {
        guards.extend(VfoMemory::vfo_pages(Profile::PmOff, band));
        let memory = VfoMemory::read(snapshot.configuration(), Profile::PmOff)?;
        return Ok((memory.vfo(band).clone(), false));
    }
    let address = parse_address(source)?;
    guards.extend(Channels::entry_pages(address));
    let entry = channels.entry(address)?;
    let record = entry
        .record()
        .ok_or_else(|| CommandError(format!("source channel {address} is empty")))?;
    Ok((record.clone(), entry.flag().scan_lockout()))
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
    if prepared.writes().next().is_none() {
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
    if prepared.writes().next().is_none() {
        aprintln!("The backup already holds these channels; apply would write nothing.");
    } else {
        let address = |page: &PageReplacement| format!("{:#07X}", page.page().address().as_u32());
        let pages: Vec<_> = prepared.writes().map(address).collect();
        let guards: Vec<_> = prepared
            .replacements
            .iter()
            .filter(|page| page.is_noop())
            .map(address)
            .collect();
        if !guards.is_empty() {
            aprintln!(
                "Also compare unchanged pages {} before writing.",
                guards.join(", ")
            );
        }
        aprintln!(
            "Preview only. Apply would write pages {}.",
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
