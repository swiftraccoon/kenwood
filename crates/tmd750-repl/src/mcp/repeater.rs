//! `mcp repeater`: the D-STAR repeater and hotspot lists. [`voice`] has the
//! voice codes of the countries and groups.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use cli_console::aprintln;
use kenwood_tmd750::PageReplacement;
use kenwood_tmd750::memory::StoredText;
use kenwood_tmd750::memory::repeater_list::{
    RepeaterFrequency, RepeaterList, RepeaterListKind, RepeaterNames, RepeaterRecord,
    RepeaterShift, RepeaterSlot,
};
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::StoredCallsign;
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;
mod voice;

/// List the D-STAR repeater and hotspot lists, change a record.
///
/// The repeater list holds up to 1500 records, the hotspot list 30. A record
/// can be changed, not added or removed. In a name, a letter such as ę takes
/// the room of two. `mcp export repeater-list` and `hotspot-list` write the
/// lists as files for the radio's microSD card.
#[derive(Debug, Parser)]
pub(crate) struct RepeaterRequest {
    #[command(subcommand)]
    command: RepeaterCommand,
}

#[derive(Debug, Subcommand)]
enum RepeaterCommand {
    /// Print a list in the order of the radio.
    List(ListRequest),
    /// Show the record before and after the change, without a radio.
    Preview(EditRequest),
    /// Change a record of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Set(SetRequest),
    /// Print the names and voice codes of the countries and groups.
    Names(voice::NamesRequest),
    /// Change the voice code of a country or a group.
    Voice(voice::VoiceRequest),
}

#[derive(Debug, Args)]
struct ListRequest {
    /// The `report.json` of a backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Print the hotspot list instead of the repeater list.
    #[arg(long)]
    hotspots: bool,
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct EditRequest {
    /// The `report.json` of a backup; `set` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Change the hotspot list instead of the repeater list.
    #[arg(long)]
    hotspots: bool,
    /// The number of the record in `mcp repeater list`.
    #[arg(long, value_name = "SLOT")]
    slot: u16,
    /// The frequency on which the repeater transmits, in MHz.
    #[arg(long, value_name = "MHZ")]
    frequency: Option<String>,
    /// How far its receive frequency is from that, in MHz.
    #[arg(long, value_name = "MHZ")]
    offset: Option<String>,
    /// Whether it receives below (`minus`) or above (`plus`) it.
    #[arg(long, value_enum)]
    shift: Option<Shift>,
    /// The name, at most 16 characters.
    #[arg(long, allow_hyphen_values = true)]
    name: Option<String>,
    /// The second name, at most 16 characters.
    #[arg(long, allow_hyphen_values = true)]
    sub_name: Option<String>,
    /// The callsign of the repeater (RPT1), such as "N0CALL B", at most 8
    /// characters.
    #[arg(long)]
    callsign: Option<String>,
    /// The callsign of its gateway (RPT2), such as "N0CALL G"; "" for none.
    #[arg(long)]
    gateway: Option<String>,
}

/// Arguments of `mcp repeater set`.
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

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Shift {
    /// It receives below.
    Minus,
    /// It receives above.
    Plus,
}

/// A change, worked out from a backup.
struct Prepared {
    slot: RepeaterSlot,
    before: RepeaterRecord,
    after: RepeaterRecord,
    replacement: Option<PageReplacement>,
}

const fn kind(hotspots: bool) -> RepeaterListKind {
    if hotspots {
        RepeaterListKind::Hotspot
    } else {
        RepeaterListKind::Repeater
    }
}

impl EditRequest {
    /// Work out the change. Fails without one, for a number without a record, and
    /// for a value that cannot be stored.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        if self.frequency.is_none()
            && self.offset.is_none()
            && self.shift.is_none()
            && self.name.is_none()
            && self.sub_name.is_none()
            && self.callsign.is_none()
            && self.gateway.is_none()
        {
            return Err(CommandError(
                "give at least one of --frequency, --offset, --shift, --name, --sub-name, --callsign or --gateway".to_owned(),
            )
            .into());
        }
        let kind = kind(self.hotspots);
        let slot = RepeaterSlot::new(kind, self.slot)?;
        let mut list = RepeaterList::read(snapshot.configuration(), kind)?;
        let record = list.get_mut(slot).ok_or_else(|| {
            CommandError(format!(
                "{slot} holds no record; list the stored slots with mcp repeater list"
            ))
        })?;
        let before = record.clone();
        if let Some(text) = &self.frequency {
            record.set_frequency(RepeaterFrequency::from_mhz_str(text)?);
        }
        if let Some(text) = &self.offset {
            record.set_offset(RepeaterFrequency::from_mhz_str(text)?);
        }
        if let Some(shift) = self.shift {
            record.set_shift(match shift {
                Shift::Minus => RepeaterShift::Minus,
                Shift::Plus => RepeaterShift::Plus,
            });
        }
        if let Some(text) = &self.name {
            record.set_name(StoredText::new(text)?);
        }
        if let Some(text) = &self.sub_name {
            record.set_sub_name(StoredText::new(text)?);
        }
        if let Some(text) = &self.callsign {
            record.set_callsign(StoredCallsign::new(text)?)?;
        }
        if let Some(text) = &self.gateway {
            record.set_gateway(StoredCallsign::new(text)?)?;
        }
        let after = record.clone();
        let replacements = snapshot.replacements(|memory| list.store(memory))?;
        Ok(Prepared {
            slot,
            before,
            after,
            replacement: replacements.into_iter().next(),
        })
    }
}

impl RepeaterRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        let command = match &self.command {
            RepeaterCommand::Set(_) => "mcp repeater set",
            RepeaterCommand::Voice(voice) if voice.writes() => "mcp repeater voice set",
            _ => return Ok(()),
        };
        if explicit_port {
            Ok(())
        } else {
            Err(CommandError(format!("{command} requires an explicit --port before mcp")).into())
        }
    }
}

pub(super) fn run_offline(request: &RepeaterRequest) -> Option<AppResult<()>> {
    match &request.command {
        RepeaterCommand::List(list) => Some(print_list(list)),
        RepeaterCommand::Preview(edit) => Some(preview(edit)),
        RepeaterCommand::Names(names) => Some(voice::print_names(names)),
        RepeaterCommand::Voice(voice) => voice.run_offline(),
        RepeaterCommand::Set(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &RepeaterRequest,
) -> AppResult<()> {
    match &request.command {
        RepeaterCommand::Set(request) => run_set(endpoint, baud, request).await,
        RepeaterCommand::Voice(voice) => voice.run_selected(endpoint, baud).await,
        RepeaterCommand::List(list) => print_list(list),
        RepeaterCommand::Preview(edit) => preview(edit),
        RepeaterCommand::Names(names) => voice::print_names(names),
    }
}

async fn run_set(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &SetRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::Repeater)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edit.backup)?;
    let prepared = request.edit.prepare(&snapshot)?;
    print_edit(&prepared);
    let Some(replacement) = &prepared.replacement else {
        return Err(CommandError(
            "the backup already holds this record; nothing was opened".to_owned(),
        )
        .into());
    };
    let plan = PagePlan::pages(
        PlanKind::Repeater,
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
    let snapshot = Snapshot::load(&edit.backup)?;
    let prepared = edit.prepare(&snapshot)?;
    print_edit(&prepared);
    if let Some(replacement) = &prepared.replacement {
        aprintln!(
            "Preview only; mcp repeater set --apply writes page {:#07X}.",
            replacement.page().address().as_u32()
        );
    } else {
        aprintln!("The backup already holds this record; set would write nothing.");
    }
    Ok(())
}

fn print_list(request: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    let kind = kind(request.hotspots);
    let list = RepeaterList::read(snapshot.configuration(), kind)?;
    let names = RepeaterNames::read(snapshot.configuration())?;
    aprintln!("{} {kind} records of {}.", list.len(), kind.capacity());
    for (slot, record) in &list {
        let place = [
            record.region().map(|index| names.region(index).to_string()),
            record
                .country()
                .map(|index| names.country(index).to_string()),
            record.group().map(|index| names.group(index).to_string()),
        ]
        .map(Option::unwrap_or_default)
        .join(" / ");
        aprintln!("{:>4}  {}  [{place}]", slot.index(), summary(record));
    }
    Ok(())
}

/// A record in one line.
fn summary(record: &RepeaterRecord) -> String {
    let position = record.position();
    format!(
        "{} / {}  {} via {:?}  {} {}{}  {:.5},{:.5}  UTC{}",
        record.name(),
        record.sub_name(),
        record.callsign(),
        record.gateway().text(),
        record.frequency(),
        record.shift(),
        record.offset(),
        position.latitude.degrees(),
        position.longitude.degrees(),
        record.utc_offset()
    )
}

fn print_edit(prepared: &Prepared) {
    aprintln!("{} before: {}", prepared.slot, summary(&prepared.before));
    aprintln!("{} after:  {}", prepared.slot, summary(&prepared.after));
}

/// The change in the journal: the number and the record before and after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let fields = |record: &RepeaterRecord| {
        json!({
            "name": record.name().to_string(),
            "sub_name": record.sub_name().to_string(),
            "callsign": record.callsign().text(),
            "gateway": record.gateway().text(),
            "frequency_hz": record.frequency().hertz(),
            "offset_hz": record.offset().hertz(),
            "shift": u8::from(record.shift()),
        })
    };
    let mut description = Map::new();
    let _previous = description.insert(
        "repeater".to_owned(),
        json!({
            "list": crate::report_labels::repeater_list(prepared.slot.kind()),
            "slot": prepared.slot.index(),
            "before": fields(&prepared.before),
            "after": fields(&prepared.after),
        }),
    );
    description
}
