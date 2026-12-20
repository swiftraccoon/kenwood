//! `mcp dstar-history`: the D-STAR calls that the radio has received, with the
//! positions that came with them.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::memory::rx_history::{
    RX_HISTORY_CAPACITY, RxHistory, RxHistoryError, RxHistoryRecord, RxPosition,
};
use kenwood_tmd750::types::Coordinate;

use super::restore::read_d750;
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// List the D-STAR calls that the radio has received.
///
/// The radio keeps up to 100 calls. `mcp backup` does not read them, so take
/// the `.d750` file that the radio writes to its microSD card with Menu 800.
#[derive(Debug, Parser)]
pub(crate) struct DstarHistoryRequest {
    #[command(subcommand)]
    command: DstarHistoryCommand,
}

#[derive(Debug, Subcommand)]
enum DstarHistoryCommand {
    /// Print the calls, each with the position that came with it.
    List(ListRequest),
}

/// Arguments of `mcp dstar-history list`.
#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct ListRequest {
    /// A `.d750` file from the radio (Menu 800) or from the official program.
    #[arg(long, value_name = "FILE", conflicts_with = "backup")]
    file: Option<PathBuf>,
    /// The `report.json` of a backup, for one that holds the calls; those of `mcp
    /// backup` do not.
    #[arg(long, value_name = "REPORT")]
    backup: Option<PathBuf>,
}

impl ListRequest {
    /// The calls in the file or the backup.
    fn history(&self) -> AppResult<RxHistory> {
        let (history, advice) = match (&self.file, &self.backup) {
            (Some(file), None) => (
                RxHistory::read(&read_d750(file)?),
                "the file was made without the RX history, so give one that the radio's Menu 800 wrote",
            ),
            (None, Some(backup)) => (
                RxHistory::read(Snapshot::load(backup)?.configuration()),
                "a standard backup does not read the RX history, so give --file with a .d750 file",
            ),
            _ => return Err(CommandError("give --file FILE or --backup REPORT".to_owned()).into()),
        };
        history.map_err(|error| match error {
            RxHistoryError::NotRead(_) => CommandError(format!("{error}; {advice}")).into(),
            other => other.into(),
        })
    }
}

pub(super) fn run(request: &DstarHistoryRequest) -> AppResult<()> {
    match &request.command {
        DstarHistoryCommand::List(list) => {
            for line in lines(&list.history()?) {
                aprintln!("{line}");
            }
            Ok(())
        }
    }
}

/// The number of calls, then a line for each, followed by one with its
/// position.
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

/// A position: locator, degrees and minutes, symbol and text.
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

/// A call: time, caller, route and message.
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
