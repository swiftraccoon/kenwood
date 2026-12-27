//! `mcp aprs-history`: the APRS stations that the radio has received, and the
//! messages that it has received and sent.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::memory::aprs_messages::{
    APRS_MESSAGE_CAPACITY, AprsMessage, AprsMessages, MessageState,
};
use kenwood_tmd750::memory::aprs_stations::{
    APRS_STATION_CAPACITY, AprsStation, AprsStations, StationAntenna, StationKind, StationWeather,
    UnreadableRow,
};
use kenwood_tmd750::memory::mic_e::MicETypeCodeTables;
use kenwood_tmd750::memory::{Configuration, NotRead};
use kenwood_tmd750::types::RealTimeClock;

use super::restore::read_d750;
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// List the APRS stations and messages of the radio.
///
/// The radio keeps up to 100 stations, objects and items that it has received,
/// and up to 100 messages that it has received and sent. `mcp backup` does not
/// read them, so take the `.d750` file that the radio writes to its microSD
/// card with Menu 800.
#[derive(Debug, Parser)]
pub(crate) struct AprsHistoryRequest {
    #[command(subcommand)]
    command: AprsHistoryCommand,
}

#[derive(Debug, Subcommand)]
enum AprsHistoryCommand {
    /// Print the stations and the messages in the order of the radio, which is the
    /// newest first.
    List(ListRequest),
}

/// Arguments of `mcp aprs-history list`.
#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct ListRequest {
    /// A `.d750` file that the radio wrote (Menu 800).
    #[arg(long, value_name = "FILE", conflicts_with = "backup")]
    file: Option<PathBuf>,
    /// The `report.json` of a backup, for one that holds the lists; those of `mcp
    /// backup` do not.
    #[arg(long, value_name = "REPORT")]
    backup: Option<PathBuf>,
}

/// What the radio keeps of the APRS packets.
struct Histories {
    stations: AprsStations,
    messages: AprsMessages,
    /// The names for the user's own Mic-E codes.
    models: MicETypeCodeTables,
}

impl Histories {
    fn read(memory: &Configuration) -> Result<Self, NotRead> {
        Ok(Self {
            stations: AprsStations::read(memory)?,
            messages: AprsMessages::read(memory)?,
            models: MicETypeCodeTables::read(memory).unwrap_or_default(),
        })
    }

    /// The number of the stations and of the messages, each with a line for every
    /// one. More lines have the weather and the antenna of a station.
    fn lines(&self) -> Vec<String> {
        let (stations, messages) = (&self.stations, &self.messages);
        let mut lines = vec![format!(
            "Stations: {} of {APRS_STATION_CAPACITY}.",
            stations.len()
        )];
        for (number, station) in (1..).zip(stations.iter()) {
            lines.push(format!("{number:>3}. {}", self.station(station)));
            let more = [
                station.weather().map(|weather| weather_line(&weather)),
                station.antenna().map(antenna_line),
            ];
            lines.extend(
                more.into_iter()
                    .flatten()
                    .map(|line| format!("     {line}")),
            );
        }
        lines.extend(stations.unreadable().iter().map(unlisted));
        lines.push(format!(
            "Messages: {} of {APRS_MESSAGE_CAPACITY}.",
            messages.len()
        ));
        for (number, message) in (1..).zip(messages.iter()) {
            lines.push(format!("{number:>3}. {}", message_line(message)));
        }
        lines.extend(messages.unreadable().iter().map(unlisted));
        lines
    }

    /// A station: when it was heard, its name and type, where it is and how it
    /// moves, and what it says.
    fn station(&self, station: &AprsStation) -> String {
        let place = station.place().map(|place| {
            let (latitude, longitude) = (place.latitude.degrees(), place.longitude.degrees());
            format!("at {latitude:.5}, {longitude:.5}")
        });
        let digipeaters: Vec<String> = [station.first_digipeater(), station.last_digipeater()]
            .into_iter()
            .flatten()
            .collect();
        let text = station.text();
        line([
            Some(time(station.heard())),
            Some(station.name()),
            Some(self.kind(station.kind())),
            station.sender().map(|sender| format!("from {sender}")),
            place,
            station
                .altitude_meters()
                .map(|meters| format!("{meters} m")),
            station
                .course_degrees()
                .map(|course| format!("course {course}")),
            station.speed_knots().map(|knots| format!("{knots} knots")),
            station.symbol().map(|symbol| format!("symbol {symbol}")),
            (!digipeaters.is_empty()).then(|| format!("via {}", digipeaters.join(", "))),
            station
                .position_comment()
                .map(|comment| comment.to_string()),
            (!text.is_empty()).then(|| format!("text {text:?}")),
        ])
    }

    /// The type as the radio shows it: for an own Mic-E code, the model of its
    /// entry.
    fn kind(&self, kind: StationKind) -> String {
        let own = match kind {
            StationKind::OwnCode { family, position } => self.models.get(family, position),
            _ => None,
        };
        own.map_or_else(|| kind.to_string(), |entry| entry.model().to_owned())
    }
}

impl ListRequest {
    /// The stations and the messages in the file or the backup.
    fn histories(&self) -> AppResult<Histories> {
        let (histories, advice) = match (&self.file, &self.backup) {
            (Some(file), None) => (
                Histories::read(&read_d750(file)?),
                "the file was made without the APRS lists, so give one that the radio's Menu 800 wrote",
            ),
            (None, Some(backup)) => (
                Histories::read(Snapshot::load(backup)?.configuration()),
                "a standard backup does not have the APRS lists, so give --file with a .d750 file",
            ),
            _ => return Err(CommandError("give --file FILE or --backup REPORT".to_owned()).into()),
        };
        histories.map_err(|error| CommandError(format!("{error}; {advice}")).into())
    }
}

pub(super) fn run(request: &AprsHistoryRequest) -> AppResult<()> {
    match &request.command {
        AprsHistoryCommand::List(list) => {
            for line in list.histories()?.lines() {
                aprintln!("{line}");
            }
            Ok(())
        }
    }
}

/// The values of the weather that the station reports.
fn weather_line(weather: &StationWeather) -> String {
    line([
        weather
            .wind_direction_degrees
            .map(|degrees| format!("wind from {degrees} degrees")),
        weather.wind_speed_mph.map(|mph| format!("wind {mph} mph")),
        weather
            .temperature_fahrenheit
            .map(|degrees| format!("{degrees} F")),
        weather
            .rain_hundredths_inch
            .map(|rain| format!("rain {:.2} inch in an hour", f64::from(rain) / 100.0)),
        weather
            .humidity_percent
            .map(|percent| format!("humidity {percent} %")),
        weather
            .pressure_tenths_hpa
            .map(|pressure| format!("{:.1} hPa", f64::from(pressure) / 10.0)),
    ])
}

fn antenna_line(antenna: StationAntenna) -> String {
    line([
        Some(format!("{} W", antenna.power_watts)),
        Some(format!("antenna {} feet high", antenna.height_feet)),
        Some(format!("gain {} dB", antenna.gain_db)),
        antenna
            .direction_degrees
            .map(|degrees| format!("to {degrees} degrees")),
    ])
}

/// A message: its time, the other station, its state, what it is, and the text.
fn message_line(message: &AprsMessage) -> String {
    let time = time(message.time());
    let direction = match message.state() {
        MessageState::Unread | MessageState::Read => "from",
        MessageState::Sending { .. }
        | MessageState::Acknowledged
        | MessageState::NotAcknowledged => "to",
        _ => "station",
    };
    let kind = message.number().map_or_else(
        || message.kind().to_string(),
        |number| format!("{} {number}", message.kind()),
    );
    line([
        // The radio stores no seconds.
        Some(time.strip_suffix(":00").unwrap_or(&time).to_owned()),
        Some(format!("{direction} {}", message.callsign())),
        Some(message.state().to_string()),
        Some(kind),
        message.group().map(|group| format!("group {group}")),
        Some(format!("{:?}", message.text())),
    ])
}

fn unlisted(row: &UnreadableRow) -> String {
    format!("Not listed: {row}.")
}

/// The parts that are there, with two spaces between them.
fn line(parts: impl IntoIterator<Item = Option<String>>) -> String {
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    parts.join("  ")
}

fn time(clock: Option<RealTimeClock>) -> String {
    clock.map_or_else(|| "clock not set".to_owned(), |clock| clock.to_string())
}
