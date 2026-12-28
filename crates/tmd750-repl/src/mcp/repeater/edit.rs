//! The change of `mcp repeater preview` and `set`: one record is changed, added
//! or removed.

use std::path::PathBuf;

use clap::{Args, ValueEnum};
use kenwood_tmd750::error::ValidationError;
use kenwood_tmd750::memory::StoredText;
use kenwood_tmd750::memory::repeater_list::{
    REPEATER_TEXT_SIZE, RepeaterFrequency, RepeaterList, RepeaterListKind, RepeaterMode,
    RepeaterNames, RepeaterOffset, RepeaterPlace, RepeaterRecord, RepeaterShift, RepeaterSlot,
};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::types::DstarCallsign;
use serde_json::{Map, Value, json};

use crate::cat::parse_switch;
use crate::mcp::snapshot::Snapshot;
use crate::{AppResult, CommandError, report_labels};

/// Arguments of `mcp repeater preview`.
#[derive(Debug, Args)]
#[command(next_line_help = true)]
pub(super) struct EditRequest {
    /// The `report.json` of a backup; `set` needs a new one.
    #[arg(long, value_name = "REPORT")]
    pub(super) backup: PathBuf,
    /// Change the hotspot list instead of the repeater list.
    #[arg(long)]
    hotspots: bool,
    #[command(flatten)]
    target: Target,
    #[command(flatten)]
    fields: Fields,
}

/// The record: one of these.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
struct Target {
    /// Change the record with this number in `mcp repeater list`.
    #[arg(long, value_name = "SLOT")]
    slot: Option<u16>,
    /// Add a record at the end of the list. It needs --callsign and --frequency,
    /// and in the repeater list --region, --country and --group.
    #[arg(long)]
    add: bool,
    /// Remove the record with this number.
    #[arg(long, value_name = "SLOT", conflicts_with = "Fields")]
    remove: Option<u16>,
}

/// What the record gets. It keeps what is not given.
#[derive(Debug, Args)]
struct Fields {
    /// The callsign of the repeater (RPT1), such as "N0CALL B", at most 8
    /// characters.
    #[arg(long, value_parser = DstarCallsign::new)]
    callsign: Option<DstarCallsign>,
    /// The callsign of its gateway (RPT2), such as "N0CALL G"; "" for none.
    #[arg(long, value_parser = gateway)]
    gateway: Option<Gateway>,
    /// The frequency on which the repeater transmits, in MHz.
    #[arg(long, value_name = "MHZ", value_parser = RepeaterFrequency::from_mhz_str)]
    frequency: Option<RepeaterFrequency>,
    /// How far its receive frequency is from that, in MHz.
    #[arg(long, value_name = "MHZ", value_parser = RepeaterOffset::from_mhz_str)]
    offset: Option<RepeaterOffset>,
    /// Whether it receives below (`minus`) or above (`plus`) it, or on the same
    /// frequency (`off`).
    #[arg(long, value_enum)]
    shift: Option<Shift>,
    /// The mode. DR mode uses `dv` alone.
    #[arg(long, value_enum)]
    mode: Option<Mode>,
    /// Whether the DR scan passes over the repeater.
    #[arg(long, value_name = "on|off", value_parser = parse_switch)]
    lockout: Option<bool>,
    /// The name, at most 16 characters.
    #[arg(long, value_parser = Text::new, allow_hyphen_values = true)]
    name: Option<Text>,
    /// The second name, at most 16 characters.
    #[arg(long, value_parser = Text::new, allow_hyphen_values = true)]
    sub_name: Option<Text>,
    /// The world region below which the radio lists the repeater, by its name in
    /// `mcp repeater names`.
    #[arg(long, value_name = "NAME")]
    region: Option<String>,
    /// The country, by its name there.
    #[arg(long, value_name = "NAME")]
    country: Option<String>,
    /// The group in the country, by its name there.
    #[arg(long, value_name = "NAME")]
    group: Option<String>,
}

type Text = StoredText<REPEATER_TEXT_SIZE>;

/// The callsign of a gateway, or none.
#[derive(Clone, Debug)]
struct Gateway(Option<DstarCallsign>);

fn gateway(text: &str) -> Result<Gateway, ValidationError> {
    if text.is_empty() {
        return Ok(Gateway(None));
    }
    DstarCallsign::new(text).map(|callsign| Gateway(Some(callsign)))
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Shift {
    /// It receives on the same frequency.
    Off,
    /// It receives below.
    Minus,
    /// It receives above.
    Plus,
}

impl From<Shift> for RepeaterShift {
    fn from(shift: Shift) -> Self {
        match shift {
            Shift::Off => Self::Off,
            Shift::Minus => Self::Minus,
            Shift::Plus => Self::Plus,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Mode {
    /// D-STAR.
    Dv,
    /// FM.
    Fm,
    /// Narrow FM.
    Nfm,
}

impl From<Mode> for RepeaterMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Dv => Self::Digital,
            Mode::Fm => Self::Fm,
            Mode::Nfm => Self::FmNarrow,
        }
    }
}

/// A change, worked out from a backup.
pub(super) struct Prepared {
    pub(super) slot: RepeaterSlot,
    /// The record, or `None` when it is added.
    pub(super) before: Option<RepeaterRecord>,
    /// The record, or `None` when it is removed.
    pub(super) after: Option<RepeaterRecord>,
    pub(super) replacements: Vec<PageReplacement>,
}

impl EditRequest {
    /// Work out the change. Fails for a number without a record, for a new record
    /// that lacks something, for a place without that name, for an offset that the
    /// radio does not take with the frequency, and for a full list.
    pub(super) fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let memory = snapshot.configuration();
        let kind = super::kind(self.hotspots);
        let mut list = RepeaterList::read(memory, kind)?;
        let names = RepeaterNames::read(memory)?;
        let (slot, before, after) = match (self.target.slot, self.target.remove) {
            (Some(slot), _) => {
                let slot = RepeaterSlot::new(kind, slot)?;
                let record = list.get_mut(slot).ok_or_else(|| no_record(slot))?;
                let before = record.clone();
                self.fields.put(record, &names)?;
                (slot, Some(before), Some(record.clone()))
            }
            (None, Some(slot)) => {
                let slot = RepeaterSlot::new(kind, slot)?;
                let before = list.remove(slot).ok_or_else(|| no_record(slot))?;
                (slot, Some(before), None)
            }
            (None, None) => {
                let record = self.fields.record(kind, &names)?;
                (list.push(record.clone())?, None, Some(record))
            }
        };
        Ok(Prepared {
            slot,
            before,
            after,
            replacements: snapshot.replacements(|memory| list.store(memory))?,
        })
    }
}

fn no_record(slot: RepeaterSlot) -> CommandError {
    CommandError(format!(
        "{slot} holds no record; list the stored slots with mcp repeater list"
    ))
}

impl Fields {
    /// A new record.
    fn record(&self, kind: RepeaterListKind, names: &RepeaterNames) -> AppResult<RepeaterRecord> {
        let (Some(callsign), Some(frequency)) = (self.callsign, self.frequency) else {
            return Err(
                CommandError("a new record needs --callsign and --frequency".to_owned()).into(),
            );
        };
        let mut record = RepeaterRecord::hotspot(callsign, frequency);
        self.put(&mut record, names)?;
        if matches!(kind, RepeaterListKind::Repeater) && record.place().is_none() {
            return Err(CommandError(
                "a new repeater needs --region, --country and --group".to_owned(),
            )
            .into());
        }
        Ok(record)
    }

    /// Change what is given.
    fn put(&self, record: &mut RepeaterRecord, names: &RepeaterNames) -> AppResult<()> {
        if let Some(callsign) = self.callsign {
            record.set_callsign(callsign);
        }
        if let Some(Gateway(gateway)) = self.gateway {
            record.set_gateway(gateway);
        }
        // The highest offset depends on the frequency, and both may change.
        let frequency = self.frequency.unwrap_or_else(|| record.frequency());
        let offset = self.offset.unwrap_or_else(|| record.offset());
        record.set_offset(RepeaterOffset::ZERO)?;
        record.set_frequency(frequency)?;
        record.set_offset(offset)?;
        if let Some(shift) = self.shift {
            record.set_shift(shift.into());
        }
        if let Some(mode) = self.mode {
            record.set_mode(mode.into());
        }
        if let Some(locked_out) = self.lockout {
            record.set_locked_out(locked_out);
        }
        if let Some(name) = self.name {
            record.set_name(name);
        }
        if let Some(sub_name) = self.sub_name {
            record.set_sub_name(sub_name);
        }
        if let Some(place) = self.place(record.place(), names)? {
            record.set_place(Some(place));
        }
        Ok(())
    }

    /// The place that the options make of the `present` one, or `None` without one
    /// of the three.
    fn place(
        &self,
        present: Option<RepeaterPlace>,
        names: &RepeaterNames,
    ) -> AppResult<Option<RepeaterPlace>> {
        if self.region.is_none() && self.country.is_none() && self.group.is_none() {
            return Ok(None);
        }
        let region = named(self.region.as_deref(), "region", |name| {
            names.find_region(name)
        })?;
        let country = named(self.country.as_deref(), "country", |name| {
            names.find_country(name)
        })?;
        let group = named(self.group.as_deref(), "group", |name| {
            names.find_group(name)
        })?;
        let place = match (region, country, group, present) {
            (Some(region), Some(country), Some(group), _) => RepeaterPlace {
                region,
                country,
                group,
            },
            (region, country, group, Some(present)) => RepeaterPlace {
                region: region.unwrap_or(present.region),
                country: country.unwrap_or(present.country),
                group: group.unwrap_or(present.group),
            },
            _ => {
                return Err(CommandError(
                    "a record without a place needs --region, --country and --group together"
                        .to_owned(),
                )
                .into());
            }
        };
        Ok(Some(place))
    }
}

/// The index that `find` has for a name, if one is given.
fn named<Index>(
    name: Option<&str>,
    table: &str,
    find: impl Fn(&str) -> Option<Index>,
) -> Result<Option<Index>, CommandError> {
    let Some(name) = name else {
        return Ok(None);
    };
    find(name).map(Some).ok_or_else(|| {
        CommandError(format!(
            "no {table} has the name {name:?}; mcp repeater names prints the names"
        ))
    })
}

/// The change in the journal: the number, and the record before and after.
pub(super) fn description(prepared: &Prepared) -> Map<String, Value> {
    let mut description = Map::new();
    let _previous = description.insert(
        "repeater".to_owned(),
        json!({
            "list": report_labels::repeater_list(prepared.slot.kind()),
            "slot": prepared.slot.index(),
            "before": prepared.before.as_ref().map(fields),
            "after": prepared.after.as_ref().map(fields),
        }),
    );
    description
}

/// A record in the journal.
fn fields(record: &RepeaterRecord) -> Value {
    let place = record.place();
    json!({
        "name": record.name().to_string(),
        "sub_name": record.sub_name().to_string(),
        "callsign": record.callsign().as_str(),
        "gateway": record.gateway().as_ref().map(DstarCallsign::as_str),
        "frequency_hz": record.frequency().as_hz(),
        "offset_hz": record.offset().as_hz(),
        "shift": report_labels::repeater_shift(record.shift()),
        "mode": report_labels::repeater_mode(record.mode()),
        "locked_out": record.is_locked_out(),
        "region": place.map(|place| place.region.get()),
        "country": place.map(|place| place.country.get()),
        "group": place.map(|place| place.group.get()),
    })
}
