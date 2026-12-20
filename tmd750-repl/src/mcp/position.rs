//! `mcp position`: the GPS position memory.
//!
//! A change takes the positions of the backup in the order of their list,
//! removes some, adds others at the end, and stores the result from slot 0 on
//! without gaps.

use std::collections::BTreeSet;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::PageReplacement;
use kenwood_tmd750::memory::StoredText;
use kenwood_tmd750::memory::position::{
    POSITION_MEMORY_ENTRIES, PositionMemory, PositionMemoryError, PositionSymbol, PositionTime,
    StoredPosition,
};
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::{
    Coordinate, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere,
};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// List the GPS position memory, add and remove positions.
///
/// The memory holds up to 100 positions. `mcp backup` reads it only with
/// `--position-memory`.
#[derive(Debug, Parser)]
pub(crate) struct PositionRequest {
    #[command(subcommand)]
    command: PositionCommand,
}

#[derive(Debug, Subcommand)]
enum PositionCommand {
    /// Print the positions in a backup.
    List(ListRequest),
    /// Show the positions after the change, without a radio.
    Preview(EditRequest),
    /// Change the positions of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
struct ListRequest {
    /// The `report.json` of `mcp backup --position-memory`.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct EditRequest {
    /// The `report.json` of `mcp backup --position-memory`; `apply` needs a new
    /// one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Remove the position with this number in `list`; repeatable. The numbers are
    /// those of the backup, however many positions are removed.
    #[arg(long = "remove", value_name = "NUMBER", action = clap::ArgAction::Append)]
    remove: Vec<usize>,
    /// Add a position at the end, with the present time; repeatable. NAME has at
    /// most 9 characters. LATITUDE and LONGITUDE are decimal degrees, negative for
    /// south and west, and are rounded to 0.0001 minute.
    #[arg(
        long = "add",
        num_args = 3,
        value_names = ["NAME", "LATITUDE", "LONGITUDE"],
        action = clap::ArgAction::Append,
        allow_hyphen_values = true
    )]
    add: Vec<String>,
    /// Altitude of the added positions in meters.
    #[arg(
        long,
        value_name = "METERS",
        default_value_t = 0,
        allow_negative_numbers = true
    )]
    altitude: i32,
    /// APRS symbol of the added positions: the character of the table and the one
    /// of the symbol.
    #[arg(long, value_name = "TABLE_CODE", default_value = "\\K")]
    symbol: String,
}

/// Arguments of `mcp position apply`.
#[derive(Debug, Args)]
pub(super) struct ApplyRequest {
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

/// A change, worked out from a backup.
struct Prepared {
    before: PositionMemory,
    after: PositionMemory,
    replacements: Vec<PageReplacement>,
}

/// The positions of a backup.
fn captured(snapshot: &Snapshot) -> AppResult<PositionMemory> {
    PositionMemory::read(snapshot.configuration()).map_err(|error| match error {
        PositionMemoryError::NotRead(_) => CommandError(
            "the backup holds no position memory; take one with mcp backup --position-memory"
                .to_owned(),
        )
        .into(),
        other => other.into(),
    })
}

/// Which coordinate a number is, and so how large it can be.
#[derive(Clone, Copy, Debug)]
enum CoordinateKind {
    Latitude,
    Longitude,
}

impl CoordinateKind {
    const fn limit(self) -> u64 {
        match self {
            Self::Latitude => 90,
            Self::Longitude => 180,
        }
    }
}

/// Whether decimal degrees are negative, and their size rounded to 0.0001
/// minute. The text has up to 3 digits before the point and 9 after it.
fn parse_degrees(text: &str, kind: CoordinateKind) -> AppResult<(bool, Coordinate)> {
    let invalid = || {
        CommandError(format!(
            "{text:?} is not decimal degrees with at most three whole and nine fractional digits"
        ))
    };
    let (negative, digits) = text
        .strip_prefix('-')
        .map_or((false, text), |rest| (true, rest));
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty()
        || whole.len() > 3
        || fraction.len() > 9
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return Err(invalid().into());
    }
    let whole: u64 = whole.parse().map_err(|_| invalid())?;
    let mut nanodegrees = whole * 1_000_000_000;
    for (digit, scale) in fraction.bytes().zip([
        100_000_000,
        10_000_000,
        1_000_000,
        100_000,
        10_000,
        1_000,
        100,
        10,
        1,
    ]) {
        nanodegrees += u64::from(digit - b'0') * scale;
    }
    if nanodegrees > kind.limit() * 1_000_000_000 {
        let name = match kind {
            CoordinateKind::Latitude => "latitude",
            CoordinateKind::Longitude => "longitude",
        };
        return Err(
            CommandError(format!("{name} degrees {text:?} exceed {}", kind.limit())).into(),
        );
    }
    let units = (nanodegrees * 6 + 5_000) / 10_000;
    let coordinate = Coordinate::new(
        u8::try_from(units / 600_000).map_err(|_| invalid())?,
        u8::try_from(units % 600_000 / 10_000)?,
        u16::try_from(units % 10_000)?,
    )?;
    Ok((negative, coordinate))
}

/// The present time in UTC.
fn now() -> AppResult<PositionTime> {
    let time = OffsetDateTime::now_utc();
    Ok(PositionTime::new(
        u16::try_from(time.year())?,
        u8::from(time.month()),
        time.day(),
        time.hour(),
        time.minute(),
        time.second(),
    )?)
}

impl EditRequest {
    /// Work out the change. Fails without one, for a number that the backup does
    /// not have or that is given twice, for a name, coordinate or symbol that
    /// cannot be, and for more than 100 positions.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        if self.remove.is_empty() && self.add.is_empty() {
            return Err(CommandError(
                "give at least one --add NAME LATITUDE LONGITUDE or --remove NUMBER".to_owned(),
            )
            .into());
        }
        let before = captured(snapshot)?;
        let mut removed = BTreeSet::new();
        for &number in &self.remove {
            if !(1..=before.len()).contains(&number) {
                return Err(CommandError(format!(
                    "position {number} is not in the backup's {} positions",
                    before.len()
                ))
                .into());
            }
            if !removed.insert(number) {
                return Err(
                    CommandError(format!("position {number} is removed more than once")).into(),
                );
            }
        }
        let mut after = before.clone();
        // From the end, so that the numbers before it stay as they are.
        for number in removed.into_iter().rev() {
            let _entry = after.remove(number - 1)?;
        }
        if !self.add.is_empty() {
            let symbol = match self.symbol.as_bytes() {
                [table, code] => PositionSymbol::new(*table, *code)?,
                _ => {
                    return Err(CommandError(format!(
                        "symbol {:?} is not a table byte then a code byte",
                        self.symbol
                    ))
                    .into());
                }
            };
            let time = now()?;
            for [name, latitude, longitude] in self.add.as_chunks::<3>().0 {
                let (south, latitude) = parse_degrees(latitude, CoordinateKind::Latitude)?;
                let (west, longitude) = parse_degrees(longitude, CoordinateKind::Longitude)?;
                after.push(StoredPosition::new(
                    StoredText::new(name)?,
                    time,
                    Latitude::new(
                        if south {
                            LatitudeHemisphere::South
                        } else {
                            LatitudeHemisphere::North
                        },
                        latitude,
                    )?,
                    Longitude::new(
                        if west {
                            LongitudeHemisphere::West
                        } else {
                            LongitudeHemisphere::East
                        },
                        longitude,
                    )?,
                    self.altitude,
                    symbol,
                ))?;
            }
        }
        Ok(Prepared {
            replacements: snapshot.replacements(|memory| after.store(memory))?,
            before,
            after,
        })
    }
}

impl PositionRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, PositionCommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp position apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &PositionRequest) -> Option<AppResult<()>> {
    match &request.command {
        PositionCommand::List(list) => Some(print_list(list)),
        PositionCommand::Preview(edit) => Some(preview(edit)),
        PositionCommand::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &PositionRequest,
) -> AppResult<()> {
    match &request.command {
        PositionCommand::Apply(request) => run_apply(endpoint, baud, request).await,
        PositionCommand::List(list) => print_list(list),
        PositionCommand::Preview(edit) => preview(edit),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::PositionMemory)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edit.backup)?;
    let prepared = request.edit.prepare(&snapshot)?;
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already contains the edited positions; nothing was opened".to_owned(),
        )
        .into());
    }
    print_entries("After", &prepared.after);
    print_pages(&prepared);
    let plan = PagePlan::pages(
        PlanKind::PositionMemory,
        snapshot.identity(),
        &prepared.replacements,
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

fn print_list(request: &ListRequest) -> AppResult<()> {
    print_entries("Backup", &captured(&Snapshot::load(&request.backup)?)?);
    Ok(())
}

fn preview(edit: &EditRequest) -> AppResult<()> {
    let prepared = edit.prepare(&Snapshot::load(&edit.backup)?)?;
    print_entries("After", &prepared.after);
    print_pages(&prepared);
    aprintln!(
        "Preview only; mcp position apply --apply writes {} pages.",
        prepared.replacements.len()
    );
    Ok(())
}

fn print_entries(heading: &str, memory: &PositionMemory) {
    aprintln!(
        "{heading}: {} of {POSITION_MEMORY_ENTRIES} positions.",
        memory.len()
    );
    for (number, entry) in (1..).zip(memory.iter()) {
        aprintln!(
            "{number:>3}. {:?} {:.6} {:.6} altitude {} m symbol {} at {}.",
            entry.name.to_string(),
            entry.latitude.degrees(),
            entry.longitude.degrees(),
            entry.altitude,
            entry.symbol,
            entry.time
        );
    }
}

fn print_pages(prepared: &Prepared) {
    for replacement in &prepared.replacements {
        aprintln!(
            "Page {:#07X} changes.",
            replacement.page().address().as_u32()
        );
    }
}

/// The change in the journal: the positions before and after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let entries = |memory: &PositionMemory| -> Value {
        memory
            .iter()
            .map(|entry| {
                json!({
                    "name": entry.name.to_string(),
                    "latitude": entry.latitude.degrees(),
                    "longitude": entry.longitude.degrees(),
                    "altitude": entry.altitude,
                    "symbol": entry.symbol.to_string(),
                    "time": entry.time.to_string(),
                })
            })
            .collect()
    };
    let mut description = Map::new();
    let _previous = description.insert(
        "position_memory".to_owned(),
        json!({
            "before": entries(&prepared.before),
            "after": entries(&prepared.after),
        }),
    );
    description
}
