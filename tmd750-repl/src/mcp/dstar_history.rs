//! The D-STAR RX history of a `.d750` file or a backup, with the positions
//! its calls carried, listed offline.
//!
//! A `.d750` file of either layout holds the history and its position table,
//! such as the one the radio's Menu 800 writes. Both lie outside the standard
//! backup schedule, so `--backup` lists them only from a report that read
//! their pages. Nothing is enumerated or opened.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use kenwood_tmd750::memory::rx_history::{
    RX_HISTORY_CAPACITY, RxHistory, RxHistoryError, RxHistoryRecord, RxPosition,
};
use kenwood_tmd750::types::Coordinate;

use super::restore::read_d750;
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError, output};

#[cfg(test)]
mod tests;

/// D-STAR history subcommand: offline listing.
#[derive(Debug, Parser)]
pub(crate) struct DstarHistoryRequest {
    #[command(subcommand)]
    command: DstarHistoryCommand,
}

#[derive(Debug, Subcommand)]
enum DstarHistoryCommand {
    /// Print the RX history's records in slot order, each followed by the
    /// position its call carried; never opens the radio.
    List(ListRequest),
}

/// Arguments of `mcp dstar-history list`.
#[derive(Debug, Args)]
struct ListRequest {
    /// `.d750` configuration file of either layout, such as the one the
    /// radio's Menu 800 writes.
    #[arg(long, value_name = "FILE", conflicts_with = "backup")]
    file: Option<PathBuf>,
    /// Configuration-backup report.json that read the history's pages; a
    /// standard backup does not.
    #[arg(long, value_name = "REPORT")]
    backup: Option<PathBuf>,
}

impl ListRequest {
    /// The history the file or backup holds.
    ///
    /// Returns an error unless exactly one of `--file` and `--backup` is
    /// given, when the source does not load, when a record fails its domain,
    /// and, naming the next step, when the backup did not read the history.
    fn history(&self) -> AppResult<RxHistory> {
        match (&self.file, &self.backup) {
            (Some(file), None) => Ok(RxHistory::from_d750(&read_d750(file)?)?),
            (None, Some(backup)) => {
                RxHistory::from_configuration(Snapshot::load(backup)?.configuration()).map_err(
                    |error| match error {
                        RxHistoryError::Uncovered { .. } => CommandError(format!(
                            "{error}; a standard backup does not read the RX history, so give --file with a .d750 file"
                        ))
                        .into(),
                        other => other.into(),
                    },
                )
            }
            _ => Err(CommandError("give --file FILE or --backup REPORT".to_owned()).into()),
        }
    }
}

pub(super) fn run(request: &DstarHistoryRequest) -> AppResult<()> {
    match &request.command {
        DstarHistoryCommand::List(list) => {
            for line in lines(&list.history()?) {
                output::line(format_args!("{line}"));
            }
            Ok(())
        }
    }
}

/// The listing: the record count, then one line per record in slot order,
/// each followed by a line for the position its call carried.
fn lines(history: &RxHistory) -> Vec<String> {
    let mut lines = vec![format!(
        "{} of {RX_HISTORY_CAPACITY} RX history slots hold a record.",
        history.len()
    )];
    for (slot, record) in history {
        lines.push(format!("{:>3}  {}", slot.index(), summary(record)));
        if let Some(position) = history.position(slot) {
            lines.push(format!("     {}", position_summary(position)));
        }
    }
    lines
}

/// A received position's locator, unsigned latitude and longitude in degrees
/// and minutes, symbol and any text, without padding.
fn position_summary(position: &RxPosition) -> String {
    let angle = |coordinate: Coordinate| {
        format!(
            "{} {:02}.{:04}'",
            coordinate.degrees(),
            coordinate.minutes(),
            coordinate.ten_thousandths()
        )
    };
    let fields = format!(
        "position {}  latitude {}  longitude {}  symbol {}",
        position.locator(),
        angle(position.latitude()),
        angle(position.longitude()),
        position.symbol()
    );
    match position.text().trim_end() {
        "" => fields,
        text => format!("{fields}  text {text:?}"),
    }
}

/// A record's reception time, caller, route and any message, without
/// padding.
fn summary(record: &RxHistoryRecord) -> String {
    let callsign = record.my_callsign().trim_end();
    let caller = match record.my_suffix().trim_end() {
        "" => callsign.to_owned(),
        suffix => format!("{callsign}/{suffix}"),
    };
    let route = format!(
        "{}  {caller}  UR {}  RPT1 {}  RPT2 {}",
        record.received(),
        record.ur_callsign().trim_end(),
        record.rpt1_callsign().trim_end(),
        record.rpt2_callsign().trim_end()
    );
    match record.message().trim_end() {
        "" => route,
        message => format!("{route}  message {message:?}"),
    }
}
