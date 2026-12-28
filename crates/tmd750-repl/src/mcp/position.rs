//! `mcp position`: the stored positions, and the target point of each profile.
//!
//! A position keeps its number. A change first removes positions, then gives
//! each new one the lowest free number, and then sets the target points.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::Profile;
use kenwood_tmd750::memory::StoredText;
use kenwood_tmd750::memory::position::{
    POSITION_MEMORY_ENTRIES, PositionMemory, PositionMemoryError, PositionNumber, PositionSymbol,
    StoredPosition,
};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::{ClockComponents, Place, RealTimeClock};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// List and change the stored positions and the target points.
///
/// The radio has room for positions 1 to 100. The navigation of a profile leads
/// to its target point, which is one of them. `mcp backup` reads the positions
/// only with `--position-memory`.
#[derive(Debug, Parser)]
pub(crate) struct PositionRequest {
    #[command(subcommand)]
    command: PositionCommand,
}

#[derive(Debug, Subcommand)]
enum PositionCommand {
    /// Print the positions and the target points in a backup.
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
    /// Remove the position with this number; repeatable. The others keep their
    /// numbers. A profile that led to it has no target point any more.
    #[arg(long = "remove", value_name = "NUMBER", action = clap::ArgAction::Append)]
    remove: Vec<u8>,
    /// Add a position with the present time under the lowest free number;
    /// repeatable. NAME has at most 9 characters. LATITUDE and LONGITUDE are
    /// decimal degrees, negative for south and west, and are rounded to 0.0001
    /// minute.
    #[arg(
        long = "add",
        num_args = 3,
        value_names = ["NAME", "LATITUDE", "LONGITUDE"],
        action = clap::ArgAction::Append,
        allow_hyphen_values = true
    )]
    add: Vec<String>,
    /// Altitude of the added positions in meters [default: none].
    #[arg(long, value_name = "METERS", allow_negative_numbers = true)]
    altitude: Option<i32>,
    /// APRS symbol of the added positions: the character of the table and the one
    /// of the symbol.
    #[arg(long, value_name = "TABLE_CODE", default_value = "\\K")]
    symbol: String,
    /// Make the position with this number the target point of a profile, pm-off or
    /// pm1 to pm5; repeatable. `none` in place of the number: no target point.
    #[arg(
        long = "target",
        num_args = 2,
        value_names = ["PROFILE", "NUMBER"],
        action = clap::ArgAction::Append
    )]
    target: Vec<String>,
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

/// Why the position with this number cannot be read; `None` if it can, and if
/// there is none.
fn unreadable(memory: &PositionMemory, number: PositionNumber) -> Option<Box<PositionMemoryError>> {
    memory.unreadable().find_map(|error| match error {
        PositionMemoryError::Entry { number: of, source } if of == number => Some(source),
        _ => None,
    })
}

fn degrees(text: &str) -> AppResult<f64> {
    text.parse()
        .map_err(|_| CommandError(format!("{text:?} is not a number of degrees")).into())
}

/// The present time in UTC.
fn now() -> AppResult<RealTimeClock> {
    let time = OffsetDateTime::now_utc();
    Ok(RealTimeClock::new(ClockComponents {
        year: u16::try_from(time.year())?,
        month: u8::from(time.month()),
        day: time.day(),
        hour: time.hour(),
        minute: time.minute(),
        second: time.second(),
    })?)
}

impl EditRequest {
    /// Work out the change. Fails without one, for the number of no position, for a
    /// name, place, altitude, symbol or profile that cannot be, and for more than
    /// 100 positions.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        if self.remove.is_empty() && self.add.is_empty() && self.target.is_empty() {
            return Err(CommandError(
                "give at least one --add NAME LATITUDE LONGITUDE, --remove NUMBER or --target PROFILE NUMBER"
                    .to_owned(),
            )
            .into());
        }
        let before = captured(snapshot)?;
        let mut after = before.clone();
        for &number in &self.remove {
            let number = PositionNumber::new(number)?;
            if before.get(number).is_none() && unreadable(&before, number).is_none() {
                return Err(CommandError(format!("the backup holds no position {number}")).into());
            }
            let _position = after.remove(number);
        }
        self.add_positions(&mut after)?;
        for [profile, number] in self.target.as_chunks().0 {
            let number = match number.as_str() {
                "none" => None,
                number => Some(PositionNumber::new(number.parse().map_err(|_| {
                    CommandError(format!(
                        "{number:?} is neither the number of a position nor none"
                    ))
                })?)?),
            };
            after.set_target(profile.parse()?, number)?;
        }
        Ok(Prepared {
            replacements: snapshot.replacements(|memory| after.store(memory))?,
            before,
            after,
        })
    }

    fn add_positions(&self, memory: &mut PositionMemory) -> AppResult<()> {
        let [table, code] = *self.symbol.as_bytes() else {
            return Err(CommandError(format!(
                "symbol {:?} is not a table byte then a code byte",
                self.symbol
            ))
            .into());
        };
        let symbol = PositionSymbol::new(table, code)?;
        for [name, latitude, longitude] in self.add.as_chunks().0 {
            let place = Place::from_degrees(degrees(latitude)?, degrees(longitude)?)?;
            let mut position = StoredPosition::new(StoredText::new(name)?, place);
            position.set_time_utc(Some(now()?));
            position.set_altitude_meters(self.altitude)?;
            position.set_symbol(symbol);
            let _number = memory.add(position)?;
        }
        Ok(())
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
    print_lines("After", &prepared.after);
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
    print_lines("Backup", &captured(&Snapshot::load(&request.backup)?)?);
    Ok(())
}

fn preview(edit: &EditRequest) -> AppResult<()> {
    let prepared = edit.prepare(&Snapshot::load(&edit.backup)?)?;
    print_lines("After", &prepared.after);
    print_pages(&prepared);
    aprintln!(
        "Preview only; mcp position apply --apply writes {} pages.",
        prepared.replacements.len()
    );
    Ok(())
}

fn print_lines(heading: &str, memory: &PositionMemory) {
    aprintln!(
        "{heading}: {} of {POSITION_MEMORY_ENTRIES} positions.",
        memory.len()
    );
    for line in lines(memory) {
        aprintln!("{line}");
    }
}

/// The positions and the target points in words.
fn lines(memory: &PositionMemory) -> Vec<String> {
    let positions = PositionNumber::all().filter_map(|number| {
        let words = match memory.get(number) {
            Some(position) => words(position),
            None => format!("cannot be read: {}", unreadable(memory, number)?),
        };
        Some(format!("{number:>3}. {words}."))
    });
    let targets = Profile::ALL.into_iter().filter_map(|profile| {
        let number = memory.target(profile)?;
        Some(format!("Target point of {profile}: {number}."))
    });
    positions.chain(targets).collect()
}

/// A position in words: its name, and what else it has.
fn words(position: &StoredPosition) -> String {
    let place = position.place().map(|place| {
        let (latitude, longitude) = (place.latitude.degrees(), place.longitude.degrees());
        format!("{latitude:.6} {longitude:.6}")
    });
    let altitude = position.altitude_meters();
    let parts = [
        Some(format!("{:?}", position.name().to_string())),
        place,
        altitude.map(|meters| format!("altitude {meters} m")),
        position.symbol().map(|symbol| format!("symbol {symbol}")),
        position.time_utc().map(|time| format!("{time} UTC")),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    parts.join(", ")
}

fn print_pages(prepared: &Prepared) {
    for replacement in &prepared.replacements {
        aprintln!(
            "Page {:#07X} changes.",
            replacement.page().address().as_u32()
        );
    }
}

/// The change in the journal: the positions and the target points before and
/// after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let positions = |memory: &PositionMemory| -> Value {
        memory
            .iter()
            .map(|(number, position)| {
                let place = position.place();
                json!({
                    "number": number.get(),
                    "name": position.name().to_string(),
                    "latitude": place.map(|place| place.latitude.degrees()),
                    "longitude": place.map(|place| place.longitude.degrees()),
                    "altitude": position.altitude_meters(),
                    "symbol": position.symbol().map(|symbol| symbol.to_string()),
                    "time": position.time_utc().map(|time| time.to_string()),
                })
            })
            .collect()
    };
    let targets =
        |memory: &PositionMemory| Profile::ALL.map(|profile| memory.target(profile).map(u8::from));
    let mut description = Map::new();
    let _previous = description.insert(
        "position_memory".to_owned(),
        json!({
            "before": positions(&prepared.before),
            "after": positions(&prepared.after),
            "targets_before": targets(&prepared.before),
            "targets_after": targets(&prepared.after),
        }),
    );
    description
}
