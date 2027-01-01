//! APRS mode: the program is a station, and the radio is its modem.
//!
//! Only `listen`, `monitor` and `igate` receive. Between two commands, what the
//! radio hears waits in the buffers of the connection.

use std::pin::pin;
use std::time::{Duration, Instant};

use aprs::{
    AprsData, AprsFrameHeader, AprsReportTimestamp, Digipeater, DigipeaterAliases,
    DirectMessageAddressee, MessageText, MiceReport, ObjectReport, PositionReport, ReportState,
    StatusText,
};
use aprs_is::{AprsIsClient, AprsIsConfig, AprsIsError, AprsIsEvent, IGateFormatError, LoginState};
use aprs_station::{AprsStation, IGate, StationConfig, StationError, StationEvent};
use ax25_codec::{Ax25Address, Ax25Packet};
use cli_console::aprintln;
use kenwood_thd75::transport::EitherTransport;
use kenwood_thd75::types::{TncDataBand, TncMode};
use kenwood_thd75::{Error, KissModeError, KissSession, Radio};
use kiss_link::{DataRate, KissSettings, PacketPort};
use nmea_codec::Position;
use time::OffsetDateTime;
use tokio::time::timeout_at;

use crate::aprs_args::StartArgs;
use crate::command::{BoxedError, CommandError};
use crate::signals::SignalRouter;
use crate::{
    AppResult, CleanupFailure, aprs_args, commands, finish_with_cleanup, output, verbosity,
};

/// The program that the packets name: the registered name of the TH-D75, which
/// sends them.
const TOCALL: &str = "APK005";

/// How long `listen` listens.
const LISTEN_TIME: Duration = Duration::from_millis(500);

/// How often `igate` looks whether the server needs a sign of life.
const KEEPALIVE_CHECK: Duration = Duration::from_secs(10);

/// How many stations `stations` lists.
const LISTED_STATIONS: usize = 20;

/// The station of this program at the radio.
pub(crate) type Station = AprsStation<KissSession<EitherTransport>>;

/// Why APRS mode did not begin, with the radio if it takes commands.
pub(crate) type StartFailure = Box<(Option<Radio<EitherTransport>>, BoxedError)>;

// ---------------------------------------------------------------------------
// Start and end
// ---------------------------------------------------------------------------

/// Turns the radio into the packet modem of a station, which can transmit by
/// itself. The user has agreed to that.
///
/// After a failure the radio comes back, if it takes commands. If it does not,
/// the connection is closed.
pub(crate) async fn start(
    radio: Radio<EitherTransport>,
    args: StartArgs,
) -> Result<Station, StartFailure> {
    let (band, config) = match station_of(args) {
        Ok(parsed) => parsed,
        Err(error) => return Err(Box::new((Some(radio), error))),
    };
    if let Some(header) = &config.header {
        aprintln!("Entering APRS mode as {}.", header.source());
    }
    let station = enter(radio, band, config).await?;
    aprintln!("{}", output::aprs_mode_active());
    if station.config().digipeater.is_some() {
        aprintln!("Packets with the path WIDE1-1 are relayed.");
    }
    Ok(station)
}

/// The band and the station that `aprs start` names.
fn station_of(args: StartArgs) -> AppResult<(TncDataBand, StationConfig)> {
    let (band, relays) = (args.data_band(), args.digipeater());
    let address = args.into_address();
    let mut config = StationConfig::new(address.clone(), TOCALL.parse()?);
    if relays {
        let aliases = DigipeaterAliases {
            uidigipeat: vec!["WIDE1-1".parse()?],
            ..DigipeaterAliases::default()
        };
        config.digipeater = Some(Digipeater::new(address, aliases));
    }
    Ok((band, config))
}

/// Makes the radio the modem of a station, for packets with 1200 bits per
/// second.
async fn enter(
    radio: Radio<EitherTransport>,
    band: TncDataBand,
    config: StationConfig,
) -> Result<Station, StartFailure> {
    let mut kiss = match radio.enter_kiss(band).await {
        Ok(kiss) => kiss,
        Err(failed) => {
            let (radio, error) = failed.into_parts();
            return Err(take_commands_again(radio, error.into()).await);
        }
    };
    let settings = KissSettings {
        data_rate: Some(DataRate::Bps1200),
        ..KissSettings::default()
    };
    if let Err(error) = kiss.configure(&settings).await {
        let radio = match kiss.exit().await {
            Ok(radio) => radio,
            Err(failed) => failed.into_radio(),
        };
        return Err(take_commands_again(radio, error.into()).await);
    }
    Ok(AprsStation::new(kiss, config))
}

/// Makes sure that the radio takes commands after it did not become a modem. If
/// it does not, this closes the connection and returns no radio.
async fn take_commands_again(
    mut radio: Radio<EitherTransport>,
    operation: BoxedError,
) -> StartFailure {
    match radio.restore_cat_after_mode_exit().await {
        Ok(()) => Box::new((Some(radio), operation)),
        Err(error) => {
            let both = CleanupFailure {
                operation,
                cleanup: error.into(),
            };
            Box::new((None, close(radio, both.into()).await))
        }
    }
}

/// Closes the connection after an error, and returns that error, with the one
/// of the close if there is one.
async fn close(radio: Radio<EitherTransport>, operation: BoxedError) -> BoxedError {
    match radio.disconnect().await {
        Ok(()) => operation,
        Err(error) => Box::new(CleanupFailure {
            operation,
            cleanup: error.into(),
        }),
    }
}

/// Ends APRS mode for `aprs stop`. After a failure the connection is closed.
pub(crate) async fn stop(station: Station) -> AppResult<Radio<EitherTransport>> {
    match leave(
        station,
        "APRS mode stopped. The other commands work again.",
        "",
    )
    .await
    {
        Ok(radio) => Ok(radio),
        Err(failed) => {
            let (radio, error) = failed_end(failed);
            finish_with_cleanup(Err(error), radio.disconnect().await.map_err(Into::into))
        }
    }
}

/// Ends APRS mode at the end of the session, and closes the connection.
pub(crate) async fn shut_down(station: Station) -> AppResult<()> {
    let (radio, ended) = match leave(station, "APRS mode stopped.", "thd75-repl ").await {
        Ok(radio) => (radio, Ok(())),
        Err(failed) => {
            let (radio, error) = failed_end(failed);
            (radio, Err(error))
        }
    };
    finish_with_cleanup(ended, radio.disconnect().await.map_err(Into::into))
}

/// Ends KISS mode, and prints `stopped` when the radio takes commands again.
///
/// If the radio did APRS by itself before, that is off now. It could transmit,
/// so the program does not turn it on again, but names the command for it, with
/// `program` before it.
async fn leave(
    station: Station,
    stopped: &str,
    program: &str,
) -> Result<Radio<EitherTransport>, KissModeError<EitherTransport>> {
    let kiss = station.into_port();
    let before = kiss.tnc_before();
    let radio = kiss.exit().await?;
    aprintln!("{stopped}");
    if before.mode == TncMode::Aprs {
        aprintln!(
            "{}",
            output::aprs_by_radio_is_off(before.data_band, program)
        );
    }
    Ok(radio)
}

/// The radio and what went wrong at the end of APRS mode.
fn failed_end(failed: KissModeError<EitherTransport>) -> (Radio<EitherTransport>, BoxedError) {
    let (radio, error) = failed.into_parts();
    let happened = match error {
        Error::Kiss(_) => "stopping APRS",
        _ => "the radio left APRS mode but takes no commands",
    };
    (radio, format!("{happened}: {error}").into())
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Runs a command of APRS mode. `words` begins with it. An error ends the
/// session. Ctrl-C ends only `monitor` and `igate`.
///
/// It may be cancelled at any time, because nothing but the end of the mode has
/// to be complete.
pub(crate) async fn run<P: PacketPort>(
    station: &mut AprsStation<P>,
    command: &str,
    words: &[&str],
    signals: &SignalRouter,
) -> AppResult<()> {
    let args = words.get(1..).unwrap_or(&[]);
    match command {
        "listen" | "poll" => listen(station).await?,
        "monitor" if !args.is_empty() => aprintln!("Usage: monitor"),
        "monitor" => {
            let mut interrupts = signals.watch();
            aprintln!("Monitoring APRS. Press Ctrl-C to stop.");
            monitor(station, interrupts.recv()).await?;
        }
        "msg" | "message" => queue_message(station, args).await?,
        "beacon" => send(beacon(station.config()), station).await?,
        "status" if args.is_empty() => {
            aprintln!("Usage: status <text>");
            aprintln!("Example: status QRV mobile");
        }
        "status" => send(status(station.config(), args), station).await?,
        "position" | "pos" => send(position(station.config(), args), station).await?,
        "compressed" => send(compressed(station.config(), args), station).await?,
        "mice" => send(mice(station.config(), args), station).await?,
        "object" => {
            let report = object(station.config(), args, OffsetDateTime::now_utc());
            send(report, station).await?;
        }
        "motion" => motion(station, args).await?,
        "stations" | "heard" => print_stations(station),
        "igate" => igate(station, args, signals).await?,
        _ => aprintln!("{}", output::error(output::unknown_command(command))),
    }
    Ok(())
}

/// Asks whether to transmit, and prints why it cannot ask in a script.
async fn may_transmit() -> AppResult<bool> {
    match commands::confirm_transmit().await {
        Ok(()) => Ok(true),
        Err(CommandError::NotConfirmed) => Ok(false),
        Err(CommandError::Failed(refusal)) => {
            aprintln!("{}", output::error(refusal));
            Ok(false)
        }
        Err(CommandError::SessionEnds(error)) => Err(error),
    }
}

/// Prints the error of a wrong argument.
fn accepted<T>(checked: Result<T, impl std::fmt::Display>) -> Option<T> {
    match checked {
        Ok(value) => Some(value),
        Err(error) => {
            aprintln!("{}", output::error(error));
            None
        }
    }
}

/// Prints what the station receives within half a second.
async fn listen<P: PacketPort>(station: &mut AprsStation<P>) -> AppResult<()> {
    let end = tokio::time::Instant::now() + LISTEN_TIME;
    let mut is_quiet = true;
    while let Ok(event) = timeout_at(end, station.next_event()).await {
        is_quiet &= !print_event(station, &event?);
    }
    if is_quiet {
        aprintln!("No APRS activity.");
    }
    Ok(())
}

/// Prints what the station receives until `stop`.
async fn monitor<P: PacketPort>(
    station: &mut AprsStation<P>,
    stop: impl Future<Output = ()>,
) -> AppResult<()> {
    let mut stop = pin!(stop);
    loop {
        tokio::select! {
            () = &mut stop => {
                aprintln!("Monitor stopped. Type monitor to resume, or help for commands.");
                return Ok(());
            }
            event = station.next_event() => {
                let _is_printed = print_event(station, &event?);
                cli_console::check()?;
            }
        }
    }
}

async fn queue_message<P: PacketPort>(
    station: &mut AprsStation<P>,
    args: &[&str],
) -> AppResult<()> {
    let Some((to, text @ [_, ..])) = args.split_first() else {
        aprintln!("Usage: msg <callsign> <message text>");
        return Ok(());
    };
    let to = DirectMessageAddressee::new(to)
        .map_err(|error| format!("invalid message addressee: {error}."));
    let Some(to) = accepted(to) else {
        return Ok(());
    };
    let text = MessageText::new(&text.join(" "))
        .map_err(|error| format!("invalid message text: {error}."));
    let Some(text) = accepted(text) else {
        return Ok(());
    };
    if may_transmit().await? {
        match station.queue_message(&to, &text) {
            Ok(id) => {
                aprintln!("Message {id} for {to} waits: {text}");
                aprintln!("monitor sends it.");
            }
            Err(error) => aprintln!(
                "{}",
                output::error(format_args!("queuing message: {error}"))
            ),
        }
    }
    Ok(())
}

async fn motion<P: PacketPort>(station: &mut AprsStation<P>, args: &[&str]) -> AppResult<()> {
    let Some(args) = accepted(aprs_args::MotionArgs::parse(args)) else {
        return Ok(());
    };
    if may_transmit().await? {
        let is_due = station.update_motion(args.speed, Some(args.heading), args.position)?;
        station.flush().await?;
        aprintln!(
            "Motion updated. {}",
            if is_due {
                "SmartBeaconing transmitted a beacon."
            } else {
                "No beacon due yet."
            }
        );
    }
    Ok(())
}

fn print_stations<P: PacketPort>(station: &AprsStation<P>) {
    let stations = station.stations().recent();
    if stations.is_empty() {
        aprintln!("No stations heard yet.");
        return;
    }
    for entry in stations.iter().take(LISTED_STATIONS) {
        aprintln!(
            "{}",
            output::aprs_station_entry(
                entry.address(),
                entry.position(),
                entry.packet_count(),
                &commands::fmt_elapsed(entry.last_heard().elapsed()),
            )
        );
    }
    aprintln!("{}", output::stations_summary(stations.len()));
}

// ---------------------------------------------------------------------------
// Commands that send one packet
// ---------------------------------------------------------------------------

/// A packet to send, and the line for the time when it was sent.
#[derive(Debug, PartialEq, Eq)]
struct Report {
    packet: Ax25Packet,
    sent: String,
}

/// Asks, then sends the packet of a command. Prints the error of a wrong
/// argument.
async fn send<P: PacketPort>(
    report: AppResult<Report>,
    station: &mut AprsStation<P>,
) -> AppResult<()> {
    let Some(report) = accepted(report) else {
        return Ok(());
    };
    if may_transmit().await? {
        station.queue_packet(report.packet)?;
        station.flush().await?;
        aprintln!("{}", report.sent);
    }
    Ok(())
}

fn header(config: &StationConfig) -> Result<AprsFrameHeader, StationError> {
    config.header.clone().ok_or(StationError::ReceiveOnly)
}

fn degrees(position: Position) -> String {
    format!(
        "{:.4}, {:.4}",
        position.latitude.degrees(),
        position.longitude.degrees()
    )
}

fn beacon(config: &StationConfig) -> AppResult<Report> {
    Ok(Report {
        packet: header(config)?.status(&StatusText::new("REPL beacon")?),
        sent: "Status beacon sent.".to_owned(),
    })
}

fn status(config: &StationConfig, args: &[&str]) -> AppResult<Report> {
    let text = StatusText::new(&args.join(" "))
        .map_err(|error| format!("invalid status text: {error}."))?;
    Ok(Report {
        packet: header(config)?.status(&text),
        sent: format!("Status sent: {text}"),
    })
}

fn position(config: &StationConfig, args: &[&str]) -> AppResult<Report> {
    let aprs_args::PositionArgs { position, comment } = aprs_args::PositionArgs::parse(args)?;
    let text = match comment.as_str() {
        "" => String::new(),
        comment => format!(" ({comment})"),
    };
    Ok(Report {
        sent: format!("Position beacon sent: {}{text}.", degrees(position)),
        packet: header(config)?.position_report(&PositionReport {
            position,
            symbol: config.symbol,
            comment,
        }),
    })
}

fn compressed(config: &StationConfig, args: &[&str]) -> AppResult<Report> {
    let aprs_args::CompressedPositionArgs { position, comment } =
        aprs_args::CompressedPositionArgs::parse(args)?;
    Ok(Report {
        packet: header(config)?.position_compressed(position, config.symbol, &comment),
        sent: format!("Compressed position beacon sent: {}.", degrees(position)),
    })
}

fn mice(config: &StationConfig, args: &[&str]) -> AppResult<Report> {
    let aprs_args::MiceArgs {
        position,
        speed,
        course,
        status_text,
    } = aprs_args::MiceArgs::parse(args)?;
    let header = header(config)?;
    let report = MiceReport::new(position, speed, course, config.symbol, status_text)?;
    Ok(Report {
        packet: report.to_packet(header.source().clone(), header.path().clone()),
        sent: format!(
            "Mic-E beacon sent: {}, {} knots, course {}.",
            degrees(position),
            speed.as_knots(),
            course.as_degrees()
        ),
    })
}

fn object(config: &StationConfig, args: &[&str], now: OffsetDateTime) -> AppResult<Report> {
    let aprs_args::ObjectArgs {
        name,
        position,
        comment,
    } = aprs_args::ObjectArgs::parse(args)?;
    let sent = format!("Object {name} sent at {}.", degrees(position));
    let object = ObjectReport {
        name,
        state: ReportState::Live,
        timestamp: AprsReportTimestamp::day_hour_minute_utc(now.day(), now.hour(), now.minute())?,
        report: PositionReport {
            position,
            symbol: config.symbol,
            comment,
        },
    };
    Ok(Report {
        packet: header(config)?.object(&object),
        sent,
    })
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

/// Prints what a station reports. Returns whether that was anything.
fn print_event<P: PacketPort>(station: &AprsStation<P>, event: &StationEvent) -> bool {
    let own = station
        .config()
        .header
        .as_ref()
        .map(AprsFrameHeader::source);
    let lines = describe(event, own, verbosity::is_verbose());
    for line in &lines {
        aprintln!("{line}");
    }
    !lines.is_empty()
}

/// Says what the station with the address `own` reports, one fact in each line.
///
/// Without `verbose`, packets that cannot be read and those that were passed on
/// are left out.
fn describe(event: &StationEvent, own: Option<&Ax25Address>, verbose: bool) -> Vec<String> {
    let line = match event {
        StationEvent::PacketReceived { packet, data } => {
            let source = &packet.header.source;
            match data {
                // What became of it are events of their own.
                Ok(AprsData::Message(message)) if own.is_some_and(|own| message.is_to(own)) => {
                    return Vec::new();
                }
                Ok(AprsData::PositionlessWeather(_)) => output::aprs_weather(source),
                Ok(AprsData::Position(report)) => {
                    return vec![
                        output::aprs_station_heard(source),
                        output::aprs_position(source, report.position()),
                    ];
                }
                Ok(_) => output::aprs_station_heard(source),
                Err(_) if verbose => output::aprs_raw_packet(source),
                Err(_) => return Vec::new(),
            }
        }
        StationEvent::NoPacket(other) => output::warning(format_args!("{other}.")),
        StationEvent::MessageReceived { from, message } => {
            output::aprs_message_received(from, message)
        }
        StationEvent::MessageDelivered(id) => output::aprs_message_delivered(id),
        StationEvent::MessageRejected(id) => output::aprs_message_rejected(id),
        StationEvent::MessageGivenUp(id) => output::aprs_message_expired(id),
        StationEvent::DigipeaterFull(queue) => output::aprs_not_relayed(*queue),
        StationEvent::PacketRelayed(packet) if verbose => {
            output::aprs_digipeated(&packet.header.source)
        }
        StationEvent::QueryAnswered { to } if verbose => output::aprs_query_responded(to),
        StationEvent::MessageSent { .. }
        | StationEvent::PacketRelayed(_)
        | StationEvent::QueryAnswered { .. } => return Vec::new(),
    };
    vec![line]
}

// ---------------------------------------------------------------------------
// Gateway
// ---------------------------------------------------------------------------

/// Asks, then passes packets between the radio and APRS-IS until Ctrl-C.
async fn igate<P: PacketPort>(
    station: &mut AprsStation<P>,
    args: &[&str],
    signals: &SignalRouter,
) -> AppResult<()> {
    let Some((filter @ [_, ..], numbers)) = args.split_last_chunk::<4>() else {
        aprintln!("Usage: igate <filter> <hops> <heard> <sender> <internet>");
        aprintln!("help igate tells more.");
        return Ok(());
    };
    let header = header(station.config())?;
    let address = header.source().to_string();
    let Some(rules) = accepted(aprs_args::igate_rules(numbers)) else {
        return Ok(());
    };
    let Some(gateway) = accepted(IGate::new(header, rules)) else {
        return Ok(());
    };
    let Some(server) = accepted(server_config(&address, &filter.join(" "))) else {
        return Ok(());
    };
    // From here on messages from the Internet are transmitted.
    if may_transmit().await? {
        let mut interrupts = signals.watch();
        aprintln!("Connecting to APRS-IS as {address}.");
        run_igate(station, gateway, server, interrupts.recv()).await?;
    }
    Ok(())
}

fn server_config(login: &str, filter: &str) -> Result<AprsIsConfig, AprsIsError> {
    AprsIsConfig::new(login)?
        .with_software("kenwood-thd75", env!("CARGO_PKG_VERSION"))?
        .with_raw_filter(filter)
}

/// Passes packets between the radio and a server until `stop`.
///
/// A packet or a line that cannot be read does not end it. The end of either
/// connection does, and is an error.
async fn run_igate<P: PacketPort>(
    station: &mut AprsStation<P>,
    mut gateway: IGate,
    server: AprsIsConfig,
    stop: impl Future<Output = ()>,
) -> AppResult<()> {
    let mut stop = pin!(stop);
    let mut server = tokio::select! {
        () = &mut stop => {
            aprintln!("IGate stopping.");
            return Ok(());
        }
        connected = AprsIsClient::connect(server) => connected?,
    };
    aprintln!("{}", output::aprs_is_connected());

    let mut keepalive = tokio::time::interval(KEEPALIVE_CHECK);
    let operation = loop {
        let handled: AppResult<()> = tokio::select! {
            () = &mut stop => {
                aprintln!("IGate stopping.");
                break Ok(());
            }
            line = server.next_event() => take_line(line, &server, &mut gateway, station),
            event = station.next_event() => match event {
                Ok(event) => {
                    let _is_printed = print_event(station, &event);
                    upload(&event, &mut gateway, &mut server).await
                }
                Err(error) => Err(error.into()),
            },
            _ = keepalive.tick() => server.maybe_send_keepalive().await.map_err(Into::into),
        };
        if let Err(error) = handled {
            break Err(error);
        }
        if let Err(error) = cli_console::check() {
            break Err(error.into());
        }
    };
    finish_with_cleanup(operation, server.shutdown().await.map_err(Into::into))
}

/// Takes what came from the server, and transmits it if the rules of the
/// gateway allow that.
fn take_line<P: PacketPort>(
    line: Result<AprsIsEvent, AprsIsError>,
    server: &AprsIsClient,
    gateway: &mut IGate,
    station: &mut AprsStation<P>,
) -> AppResult<()> {
    match line {
        Ok(AprsIsEvent::Packet(line)) => {
            // Bytes that are not UTF-8 are replaced here only.
            aprintln!("{}", output::aprs_is_incoming(&line.line()));
            match gateway.pass_to_radio(&line, Instant::now()) {
                Ok(packet) => station.queue_packet(packet)?,
                Err(reason) => tracing::debug!(%reason, "the line is not transmitted"),
            }
        }
        Ok(AprsIsEvent::Comment(line)) => tracing::debug!("APRS-IS comment: {line}"),
        Ok(AprsIsEvent::LoggedIn { server: name }) => {
            let login = server.login_state();
            match name {
                Some(name) => aprintln!("APRS-IS login {login} (server {name})."),
                None => aprintln!("APRS-IS login {login}."),
            }
        }
        Ok(AprsIsEvent::LoginRejected { reason }) => {
            return Err(IGateFailure::LoginRejected { reason }.into());
        }
        Ok(AprsIsEvent::Disconnected) => return Err(IGateFailure::Disconnected.into()),
        // The next line can be read all the same.
        Err(error @ AprsIsError::ReadLineTooLong { .. }) => {
            aprintln!("{}", output::warning(format_args!("{error}.")));
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// Passes a packet from the radio on to the server, once that has accepted the
/// callsign.
async fn upload(
    event: &StationEvent,
    gateway: &mut IGate,
    server: &mut AprsIsClient,
) -> AppResult<()> {
    let StationEvent::PacketReceived { packet, .. } = event else {
        return Ok(());
    };
    // Also before the login, the gateway learns from this who is near.
    match gateway.pass_to_internet(packet, Instant::now()) {
        Ok(line) if server.login_state() == LoginState::Verified => {
            server.send_uplink_line(&line).await?;
        }
        Ok(_) => {}
        Err(IGateFormatError::GatingRefused(reason)) => {
            tracing::debug!(%reason, "the packet does not go to APRS-IS");
        }
        Err(error) => aprintln!("{}", output::warning(format_args!("{error}."))),
    }
    Ok(())
}

/// Why the server ended the gateway.
#[derive(Debug)]
enum IGateFailure {
    LoginRejected { reason: aprs_is::LoginRejection },
    Disconnected,
}

impl std::fmt::Display for IGateFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LoginRejected { reason } => write!(f, "APRS-IS refused the login: {reason}"),
            Self::Disconnected => f.write_str("the APRS-IS server ended the connection"),
        }
    }
}

impl std::error::Error for IGateFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::LoginRejected { reason } => Some(reason),
            Self::Disconnected => None,
        }
    }
}

#[cfg(test)]
mod tests;
