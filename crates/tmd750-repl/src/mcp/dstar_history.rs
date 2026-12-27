//! `mcp dstar-history`: the D-STAR calls that the radio has received and sent,
//! and the reflectors that it was linked to.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::memory::rx_history::{
    RX_HISTORY_CAPACITY, ReceivedCall, RxHistory, RxPosition,
};
use kenwood_tmd750::memory::tx_history::{
    LINK_HISTORY_CAPACITY, LinkHistory, SentCall, TX_HISTORY_CAPACITY, TxHistory,
};
use kenwood_tmd750::memory::{Configuration, NotRead};
use kenwood_tmd750::types::RealTimeClock;

use super::restore::read_d750;
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// List the D-STAR calls that the radio has received and sent.
///
/// The radio keeps up to 100 received and 20 sent calls, and the last five
/// reflectors. `mcp backup` does not read them, so take the `.d750` file that
/// the radio writes to its microSD card with Menu 800.
#[derive(Debug, Parser)]
pub(crate) struct DstarHistoryRequest {
    #[command(subcommand)]
    command: DstarHistoryCommand,
}

#[derive(Debug, Subcommand)]
enum DstarHistoryCommand {
    /// Print the calls, the newest first, each with the position that came with
    /// it, and the reflectors.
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

/// What the radio keeps of its D-STAR calls.
struct Histories {
    received: RxHistory,
    sent: TxHistory,
    links: LinkHistory,
}

impl Histories {
    fn read(memory: &Configuration) -> Result<Self, NotRead> {
        Ok(Self {
            received: RxHistory::read(memory)?,
            sent: TxHistory::read(memory)?,
            links: LinkHistory::read(memory)?,
        })
    }

    /// The number of the calls of each kind, then a line for each. A second line
    /// has the position of a received one.
    fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "Received calls: {} of {RX_HISTORY_CAPACITY}.",
            self.received.len()
        )];
        for (number, call) in (1..).zip(self.received.iter()) {
            lines.push(format!("{number:>3}. {}", received(call)));
            if let Some(position) = call.position() {
                lines.push(format!("     {}", place(&position, &call.comment())));
            }
        }
        lines.push(format!(
            "Sent calls: {} of {TX_HISTORY_CAPACITY}.",
            self.sent.len()
        ));
        for (number, call) in (1..).zip(self.sent.iter()) {
            lines.push(format!("{number:>3}. {}", sent(call)));
        }
        lines.push(format!(
            "Linked reflectors: {} of {LINK_HISTORY_CAPACITY}.",
            self.links.len()
        ));
        for (number, command) in (1..).zip(self.links.iter()) {
            lines.push(format!("{number:>3}. {command}"));
        }
        lines
    }
}

impl ListRequest {
    /// The calls in the file or the backup.
    fn histories(&self) -> AppResult<Histories> {
        let (histories, advice) = match (&self.file, &self.backup) {
            (Some(file), None) => (
                Histories::read(&read_d750(file)?),
                "the file was made without the D-STAR calls, so give one that the radio's Menu 800 wrote",
            ),
            (None, Some(backup)) => (
                Histories::read(Snapshot::load(backup)?.configuration()),
                "a standard backup does not have the D-STAR calls, so give --file with a .d750 file",
            ),
            _ => return Err(CommandError("give --file FILE or --backup REPORT".to_owned()).into()),
        };
        histories.map_err(|error| CommandError(format!("{error}; {advice}")).into())
    }
}

pub(super) fn run(request: &DstarHistoryRequest) -> AppResult<()> {
    match &request.command {
        DstarHistoryCommand::List(list) => {
            for line in list.histories()?.lines() {
                aprintln!("{line}");
            }
            Ok(())
        }
    }
}

/// A received call: time, caller, route, frequency and message.
fn received(call: &ReceivedCall) -> String {
    let suffix = call.my_suffix();
    let caller = match suffix.as_str() {
        "" => call.my_callsign().text(),
        suffix => format!("{}/{suffix}", call.my_callsign()),
    };
    let message = call.message();
    let parts = [
        Some(time(call.received())),
        Some(caller),
        Some(format!("UR {}", call.ur_callsign())),
        Some(format!("RPT1 {}", call.rpt1_callsign())),
        Some(format!("RPT2 {}", call.rpt2_callsign())),
        call.frequency().map(|frequency| frequency.to_string()),
        (!message.is_empty()).then(|| format!("message {message:?}")),
    ];
    line(parts)
}

/// Where a caller was: place, height, course and speed, time, symbol and
/// comment.
fn place(position: &RxPosition, comment: &str) -> String {
    let parts = [
        Some(format!(
            "at {:.5}, {:.5} ({})",
            position.latitude.degrees(),
            position.longitude.degrees(),
            position.locator
        )),
        position.altitude_meters.map(|meters| format!("{meters} m")),
        position
            .course_degrees
            .map(|course| format!("course {course}")),
        position.speed_knots.map(|knots| format!("{knots} knots")),
        position.sent.map(|sent| format!("sent {sent}")),
        position.symbol.map(|symbol| format!("symbol {symbol}")),
        (!comment.is_empty()).then(|| format!("comment {comment:?}")),
    ];
    line(parts)
}

/// A sent call: time, own callsign, route, mode and frequency.
fn sent(call: &SentCall) -> String {
    let parts = [
        Some(time(call.sent())),
        Some(call.my_callsign().text()),
        Some(format!("UR {}", call.ur_callsign())),
        Some(format!("RPT1 {}", call.rpt1_callsign())),
        Some(format!("RPT2 {}", call.rpt2_callsign())),
        Some(call.mode().to_string()),
        call.transmit_frequency()
            .map(|frequency| frequency.to_string()),
    ];
    line(parts)
}

/// The parts that are there, with two spaces between them.
fn line(parts: impl IntoIterator<Item = Option<String>>) -> String {
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    parts.join("  ")
}

fn time(clock: Option<RealTimeClock>) -> String {
    clock.map_or_else(|| "clock not set".to_owned(), |clock| clock.to_string())
}
