//! Command line program for the Kenwood TM-D750.
//!
//! The words after the options are one command; without them the program asks
//! for commands at a prompt. Commands of the prompt go over a CAT connection
//! that this module opens. `mcp` and `dstar` work on the command line only and
//! open their own connections. Output is lines of plain text.

#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::error::Error as StdError;
use std::fmt;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use clap::error::ErrorKind;
use cli_console::logging::LogOptions;
use cli_console::{
    Exit, Layout, Settings, Stream, UtcOffset, aeprintln, aprintln, configure, explain, finish,
};
use kenwood_tmd750::transport::{
    DEFAULT_BAUD, RadioPort, SerialCandidate, discover_serial, named_port,
};
use kenwood_tmd750::types::{DvGatewayMode, OperatingMode, SelectableMode};
use kenwood_tmd750::{Band, Identity, Radio};
use kenwood_transport::Transport;
use kenwood_transport::bluetooth::BluetoothAddress;
use rustyline::DefaultEditor;
use rustyline::error::ReadlineError;

use connection::Connection;

mod capture;
mod cat;
mod connection;
mod dstar;
mod end_signal;
mod help;
mod mcp;
mod native;
mod report_labels;
mod watch;

const PROMPT: &str = "tmd750> ";

type AppResult<T> = Result<T, Box<dyn StdError + Send + Sync>>;
type ConnectedRadio = (Radio<Connection>, Identity, String);

/// Reads and controls a Kenwood TM-D750 from a terminal.
///
/// Without a command the program connects to the radio and asks for commands
/// until `quit`. With one it runs that command and ends.
#[derive(Debug, Parser)]
#[command(version)]
#[command(group(clap::ArgGroup::new("native_selection")
    .args(["bluetooth", "bluetooth_address"]).multiple(true)))]
struct Cli {
    /// USB port of the radio, such as `/dev/cu.usbmodem101` or `COM5`.
    ///
    /// Without it the program takes the TM-D750 that it finds on USB or, on macOS,
    /// the paired one. The main unit and the operation panel each have a port: when
    /// both are connected, name one of them.
    #[arg(long, conflicts_with = "native_selection")]
    port: Option<String>,

    /// Take the paired Bluetooth radio even when one is on USB (macOS only).
    #[arg(long)]
    bluetooth: bool,

    /// Take the paired radio with this Bluetooth address (macOS, and on Linux for
    /// `dstar`).
    #[arg(long, value_name = "ADDRESS")]
    bluetooth_address: Option<BluetoothAddress>,

    /// Program to run instead of the built-in Bluetooth helper.
    #[arg(long, requires = "native_selection", value_name = "EXECUTABLE")]
    bluetooth_helper: Option<PathBuf>,

    /// Speed of the USB port. Writing with `mcp` and `dstar` need 9600.
    #[arg(long, default_value_t = DEFAULT_BAUD, conflicts_with = "native_selection")]
    baud: NonZeroU32,

    /// Put the time of day in UTC before every line, such as `[14:32:07]`.
    #[arg(short, long)]
    timestamps: bool,

    #[command(flatten)]
    log: LogOptions,

    /// One command, such as `status` or `freq b 446.000`.
    ///
    /// `help` lists them. They are the same here and at the prompt, but for two:
    /// `mcp` (settings by menu number, backup, restore, memory channels, lists and
    /// files; see `mcp --help`) and `dstar` (talk to D-STAR reflectors; see
    /// `dstar --help`) work here only.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    command: Vec<String>,
}

impl Cli {
    const fn requests_bluetooth(&self) -> bool {
        self.bluetooth || self.bluetooth_address.is_some()
    }

    fn bluetooth_request(&self) -> native::discovery::Request {
        native::discovery::Request {
            address: self.bluetooth_address.clone(),
            helper: self.bluetooth_helper.clone(),
        }
    }

    /// Where the radio takes its commands during a D-STAR command.
    fn dstar_commands(&self) -> dstar::Commands<'_> {
        if self.requests_bluetooth() {
            dstar::Commands::Bluetooth(self.bluetooth_address.as_ref())
        } else {
            dstar::Commands::Usb(self.port.as_deref())
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    Help,
    Identity,
    Status,
    Watch(watch::Watch),
    Mode {
        band: Band,
        set_to: Option<SelectableMode>,
    },
    Dv(Band),
    Fm(Band),
    Gateway,
    Read(cat::Read),
    Write(cat::Write),
    Action(cat::Action),
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CommandError(String);

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl StdError for CommandError {}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
enum ParseCommandError {
    #[error("{0}")]
    Syntax(#[from] CommandError),
    #[error("{0}")]
    Cat(#[from] cat::ParseError),
}

/// Why a CAT connection over USB failed.
#[derive(Debug, thiserror::Error)]
enum ConnectionError {
    #[error("could not identify a TM-D750 at {path}: {source}")]
    Probe {
        path: String,
        #[source]
        source: Box<dyn StdError + Send + Sync>,
    },
    #[error("{operation}; the end of the connection also failed: {close}")]
    OperationAndClose {
        #[source]
        operation: Box<dyn StdError + Send + Sync>,
        close: kenwood_tmd750::Error,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoopAction {
    Continue,
    Quit,
}

/// What the words after the options ask for.
#[derive(Debug)]
enum Request {
    /// One command, or a session when there is none.
    Command(Option<Command>),
    Mcp(mcp::McpCommand),
    Dstar(dstar::Request),
}

impl Request {
    /// Parse the words.
    ///
    /// The parsers of `mcp` and `dstar` keep the argument boundaries. The words of
    /// any other command are joined, so that it can also be a single quoted
    /// argument.
    fn parse(words: &[String]) -> Result<Self, clap::Error> {
        if let Some(arguments) = dstar::arguments(words) {
            return dstar::parse(&arguments).map(Self::Dstar);
        }
        if words.first().is_some_and(|word| word == "mcp") {
            return mcp::parse(words).map(Self::Mcp);
        }
        parse_command(&words.join(" "))
            .map(Self::Command)
            .map_err(|error| clap::Error::raw(ErrorKind::InvalidSubcommand, error))
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Exit {
    let mut settings = Settings {
        layout: Layout::Wrapped,
        ..Settings::default()
    };
    // Help and usage errors follow the layout, too.
    configure(settings);
    let cli: Cli = match cli_console::parse() {
        Ok(cli) => cli,
        Err(exit) => return exit,
    };
    settings.timestamps = cli.timestamps.then_some(UtcOffset::UTC);
    configure(settings);
    match Request::parse(&cli.command) {
        Ok(request) => finish(Box::pin(run(&cli, request)).await),
        Err(error) => explain(&error),
    }
}

async fn run(cli: &Cli, request: Request) -> AppResult<()> {
    let log = cli.log.start(env!("CARGO_PKG_NAME"));
    log.announce(Stream::Stderr);
    match request {
        Request::Command(command) => run_command(cli, command).await,
        Request::Mcp(command) => run_mcp(cli, &command).await,
        Request::Dstar(request) => run_dstar(cli, &request).await,
    }
}

/// Run a D-STAR command, for which the library opens the connections.
async fn run_dstar(cli: &Cli, request: &dstar::Request) -> AppResult<()> {
    if cli.bluetooth_helper.is_some() {
        return Err(CommandError(
            "dstar runs the built-in Bluetooth helper only: leave --bluetooth-helper out"
                .to_owned(),
        )
        .into());
    }
    if cli.baud != DEFAULT_BAUD {
        return Err(CommandError(format!(
            "dstar works at {DEFAULT_BAUD} baud only: leave --baud out"
        ))
        .into());
    }
    dstar::run(request, cli.dstar_commands()).await
}

/// Run one MCP command; an offline one selects and opens no radio.
async fn run_mcp(cli: &Cli, command: &mcp::McpCommand) -> AppResult<()> {
    if let Some(result) = mcp::run_offline(command) {
        return result;
    }
    if cli.requests_bluetooth() {
        return run_native_mcp(cli, command).await;
    }
    command.validate_endpoint_selection(cli.port.is_some())?;
    let endpoint = select_probe_endpoint(cli.port.as_deref(), discover_serial()?)?;
    mcp::run(&endpoint, cli.baud, command).await
}

/// Run one command, or a session when there is none.
///
/// A command that needs no radio is done before a connection is selected.
async fn run_command(cli: &Cli, one_shot: Option<Command>) -> AppResult<()> {
    if let Some(command) = one_shot.as_ref() {
        match command {
            Command::Help => {
                help::print();
                return Ok(());
            }
            Command::Quit => return Ok(()),
            Command::Identity
            | Command::Status
            | Command::Watch(_)
            | Command::Mode { .. }
            | Command::Dv(_)
            | Command::Fm(_)
            | Command::Gateway
            | Command::Read(_)
            | Command::Write(_)
            | Command::Action(_) => {}
        }
    }

    let has_bluetooth = native::require_macos().is_ok();
    let selection = select_connection(cli, has_bluetooth, discover_serial)?;
    let ConnectionSelection::Serial(path) = selection else {
        return run_native(cli, one_shot).await;
    };
    let (radio, identity, path) = connect_serial(cli, path).await?;
    aprintln!(
        "Connected to {} firmware {} on {} (type {}).",
        identity.model,
        identity.firmware,
        path,
        identity.radio_type
    );
    run_connected(radio, one_shot).await
}

/// Run one MCP command over the native Bluetooth transport.
///
/// A command this transport does not support is rejected before any capture
/// file is created and before the endpoint is opened.
async fn run_native_mcp(cli: &Cli, command: &mcp::McpCommand) -> AppResult<()> {
    use native::workflow::Operation;

    if let Some(write) = command.native_write() {
        let write = write?;
        let endpoint = resolve_native(cli).await?;
        return write.run(&endpoint).await;
    }
    let (operation, output_path) = match command {
        mcp::McpCommand::Probe(request) => (Operation::FixedMcp, request.output()),
        mcp::McpCommand::Backup(request) => {
            if request.scope() != mcp::backup::Scope::STANDARD {
                return Err(Box::new(CommandError(
                    "native Bluetooth backups read the standard configuration only. Use USB for --position-memory, --access-points or --startup-pictures".to_owned(),
                )));
            }
            (Operation::ConfigurationBackup, request.output())
        }
        _ => {
            return Err(Box::new(CommandError(
                "native Bluetooth supports mcp probe, backup and settings apply; every other mcp command that reaches the radio needs USB"
                    .to_owned(),
            )));
        }
    };
    let endpoint = resolve_native(cli).await?;
    native::workflow::run(&endpoint, &operation, output_path).await
}

/// Run one command, or a session when there is none, over the native Bluetooth
/// transport.
///
/// `run_command` has answered the commands that need no radio.
async fn run_native(cli: &Cli, command: Option<Command>) -> AppResult<()> {
    use native::workflow::{CatScope, Operation};

    let endpoint = resolve_native(cli).await?;
    let scope = match command {
        Some(Command::Identity) => CatScope::Identity,
        Some(Command::Status) => CatScope::Status,
        Some(Command::Gateway) => CatScope::Gateway,
        command => return Box::pin(native::repl::run(&endpoint, command)).await,
    };
    native::workflow::run(&endpoint, &Operation::Cat(scope), None).await
}

/// Resolve the native endpoint, opening no radio.
///
/// The discovery helper is joined before this returns, including after Ctrl-C.
async fn resolve_native(cli: &Cli) -> AppResult<native::Endpoint> {
    let cancelled = AtomicBool::new(false);
    let request = cli.bluetooth_request();
    let (selected, signal_error) = mcp::finish_on_interrupt(
        native::discovery::resolve(&request, &cancelled),
        tokio::signal::ctrl_c(),
        &cancelled,
    )
    .await;
    if let Some(error) = signal_error {
        let detail = selected.err().map_or_else(
            || "no radio connection was opened".to_owned(),
            |error| error.to_string(),
        );
        return Err(CommandError(format!(
            "Bluetooth selection signal listener failed: {error}; selection: {detail}"
        ))
        .into());
    }
    selected
}

async fn connect_serial(cli: &Cli, path: String) -> AppResult<ConnectedRadio> {
    match probe_path(&path, cli.baud).await {
        Ok((radio, identity)) => Ok((radio, identity, path)),
        Err(source) => Err(Box::new(ConnectionError::Probe { path, source })),
    }
}

/// The connection to open: a serial port, or the paired Bluetooth radio.
///
/// When it cannot be opened, the other one is not tried.
#[derive(Debug, PartialEq, Eq)]
enum ConnectionSelection {
    Serial(String),
    Bluetooth,
}

/// The connection that the options name, or else the one radio on USB.
///
/// With no radio on USB it is the paired one, where `has_bluetooth` says that
/// this system can open it.
fn select_connection(
    cli: &Cli,
    has_bluetooth: bool,
    discover: impl FnOnce() -> Result<Vec<SerialCandidate>, kenwood_transport::TransportError>,
) -> AppResult<ConnectionSelection> {
    if let Some(path) = &cli.port {
        return Ok(ConnectionSelection::Serial(path.clone()));
    }
    if cli.requests_bluetooth() {
        return Ok(ConnectionSelection::Bluetooth);
    }
    let mut candidates = discover()?;
    candidates.retain(SerialCandidate::is_tmd750);
    if candidates.is_empty() && has_bluetooth {
        if cli.baud != DEFAULT_BAUD {
            return Err(CommandError(
                "no TM-D750 found on USB, and --baud does not apply to Bluetooth".to_owned(),
            )
            .into());
        }
        return Ok(ConnectionSelection::Bluetooth);
    }
    Ok(ConnectionSelection::Serial(
        unique_candidate(&candidates)?.path.clone(),
    ))
}

fn select_probe_endpoint(
    requested: Option<&str>,
    mut candidates: Vec<SerialCandidate>,
) -> Result<SerialCandidate, CommandError> {
    candidates.retain(SerialCandidate::is_tmd750);
    if let Some(path) = requested {
        return named_port(path, &candidates).cloned().ok_or_else(|| {
            CommandError(format!(
                "{path} is not a USB port of a connected TM-D750, which mcp needs"
            ))
        });
    }
    unique_candidate(&candidates).cloned()
}

fn unique_candidate(candidates: &[SerialCandidate]) -> Result<&SerialCandidate, CommandError> {
    match candidates {
        [] => Err(CommandError(
            "no TM-D750 found on USB; connect one of its USB ports and turn the radio on"
                .to_owned(),
        )),
        [candidate] => Ok(candidate),
        multiple => Err(CommandError(format!(
            "several USB ports of a TM-D750 found: {}; name one with --port",
            multiple
                .iter()
                .map(|candidate| candidate.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

async fn probe_path(path: &str, baud: NonZeroU32) -> AppResult<(Radio<Connection>, Identity)> {
    let is_tmd750 = discover_serial()
        .is_ok_and(|ports| named_port(path, &ports).is_some_and(SerialCandidate::is_tmd750));
    let port = RadioPort::open(path, baud)?;
    let mut radio = Radio::new(Connection::Serial(port));
    match identify(&mut radio, is_tmd750).await {
        Ok(identity) => Ok((radio, identity)),
        Err(error) => finish_connection(Err(error.into()), radio.close().await),
    }
}

/// Ask which radio this is.
///
/// A program that was stopped can have left the port in KISS mode, where
/// nothing answers. This ends it when the port belongs to a TM-D750.
async fn identify(
    radio: &mut Radio<impl Transport>,
    is_tmd750: bool,
) -> Result<Identity, kenwood_tmd750::Error> {
    if is_tmd750 {
        radio.identify_or_end_kiss().await
    } else {
        radio.identify().await
    }
}

async fn run_connected<T: Transport + 'static>(
    radio: Radio<T>,
    one_shot: Option<Command>,
) -> AppResult<()> {
    let (radio, session_result) = if let Some(command) = one_shot {
        let (radio, action) = execute_command(radio, command, CommandPolicy::Direct).await;
        (radio, action.map(|_action| ()))
    } else {
        interactive(radio).await
    };
    // This also ends a transmission, or puts the bands back, if a command could
    // not.
    finish_connection(session_result, radio.close().await)
}

/// What an operation and the end of the connection after it have given.
fn finish_connection<R>(
    operation: AppResult<R>,
    close: Result<(), kenwood_tmd750::Error>,
) -> AppResult<R> {
    match (operation, close) {
        (Err(operation), Err(close)) => Err(Box::new(ConnectionError::OperationAndClose {
            operation,
            close,
        })),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(Box::new(error)),
        (Ok(done), Ok(())) => Ok(done),
    }
}

/// Run commands from the prompt until `quit`, Ctrl-C or the end of the input,
/// and give the connection back.
async fn interactive<T: Transport + 'static>(mut radio: Radio<T>) -> (Radio<T>, AppResult<()>) {
    help::print_start();
    let mut editor = match DefaultEditor::new() {
        Ok(editor) => editor,
        Err(error) => return (radio, Err(Box::new(error))),
    };
    loop {
        // Nobody can follow a session whose output fails, so it ends here.
        if let Err(error) = cli_console::check() {
            return (radio, Err(error.into()));
        }
        let command = match next_command(&mut editor) {
            Ok(Some(command)) => command,
            Ok(None) => return (radio, Ok(())),
            Err(error) => return (radio, Err(error)),
        };
        let (returned, action) = execute_command(radio, command, CommandPolicy::Direct).await;
        radio = returned;
        match action {
            Ok(LoopAction::Continue) => {}
            Ok(LoopAction::Quit) => return (radio, Ok(())),
            Err(error) => aeprintln!("Radio command failed: {error}"),
        }
    }
}

/// Read lines from the prompt until one is a command, and report the others.
///
/// Returns `None` after Ctrl-C and at the end of the input.
fn next_command(editor: &mut DefaultEditor) -> AppResult<Option<Command>> {
    loop {
        let line = match editor.readline(PROMPT) {
            Ok(line) => line,
            Err(ReadlineError::Interrupted) => {
                aprintln!("Interrupted; closing the radio connection.");
                return Ok(None);
            }
            Err(ReadlineError::Eof) => {
                aprintln!("End of input; closing the radio connection.");
                return Ok(None);
            }
            Err(error) => return Err(Box::new(error)),
        };
        if !line.trim().is_empty()
            && let Err(error) = editor.add_history_entry(line.as_str())
        {
            aeprintln!("Warning: history entry was not recorded: {error}");
        }
        match parse_command(&line) {
            Ok(Some(command)) => return Ok(Some(command)),
            Ok(None) => {}
            Err(error) => aeprintln!("Command error: {error}"),
        }
    }
}

/// What is checked between the exchanges of a command, besides the output.
#[derive(Clone, Copy)]
enum CommandPolicy<'a> {
    /// Nothing: a connection over USB.
    Direct,
    /// A connection over Bluetooth. The command ends when the flag is set, and
    /// everything that changes the radio needs a fresh `GW` reply of Off.
    GatewayOff(&'a AtomicBool),
}

impl CommandPolicy<'_> {
    /// Fail when the output is broken or the command was cancelled.
    fn boundary(self) -> AppResult<()> {
        cli_console::check()?;
        if let Self::GatewayOff(cancelled) = self
            && cancelled.load(Ordering::Relaxed)
        {
            return Err(
                CommandError("CAT command cancelled at a command boundary".to_owned()).into(),
            );
        }
        Ok(())
    }

    /// Check that the radio may be changed now.
    async fn admit_mode_write(self, radio: &mut Radio<impl Transport>) -> AppResult<()> {
        self.boundary()?;
        if matches!(self, Self::GatewayOff(_)) {
            let gateway = radio.get_dv_gateway_mode().await?;
            if gateway != DvGatewayMode::Off {
                return Err(CommandError(format!(
                    "native CAT mode writes require Gateway Off; observed {gateway}"
                ))
                .into());
            }
            self.boundary()?;
        }
        Ok(())
    }
}

/// Run one command and print its result.
///
/// Takes the connection, which `watch` needs for itself, and gives it back with
/// the outcome. A cancelled command ends between two calls of the library: a
/// write that has started reads its value back first.
async fn execute_command<T: Transport + 'static>(
    mut radio: Radio<T>,
    command: Command,
    policy: CommandPolicy<'_>,
) -> (Radio<T>, AppResult<LoopAction>) {
    if let Command::Watch(watch) = command {
        let (radio, result) = watch::run(radio, watch, policy).await;
        return (radio, result.map(|()| LoopAction::Continue));
    }
    let action = execute_on(&mut radio, command, policy).await;
    (radio, action)
}

/// Execute any command but `watch`.
async fn execute_on<T: Transport>(
    radio: &mut Radio<T>,
    command: Command,
    policy: CommandPolicy<'_>,
) -> AppResult<LoopAction> {
    policy.boundary()?;
    match command {
        Command::Help => help::print(),
        Command::Identity => {
            let identity = radio.identify().await?;
            print_identity(&identity);
        }
        Command::Status => {
            let identity = radio.identify().await?;
            policy.boundary()?;
            let status = radio.read_status().await?;
            print_identity(&identity);
            aprintln!("{status}");
        }
        Command::Watch(_) => unreachable!("execute_command runs watch itself"),
        Command::Mode { band, set_to: None } => {
            let mode = radio.get_operating_mode(band).await?;
            aprintln!("Band {band} mode: {mode}.");
        }
        Command::Mode {
            band,
            set_to: Some(mode),
        } => {
            policy.admit_mode_write(radio).await?;
            radio.set_operating_mode(band, mode).await?;
            let selected = OperatingMode::from(mode);
            aprintln!("Band {band} mode: {selected} (write and readback verified).");
        }
        Command::Dv(band) => {
            policy.admit_mode_write(radio).await?;
            radio.set_operating_mode(band, SelectableMode::Dv).await?;
            aprintln!("Band {band} mode: DV, for D-STAR (write and readback verified).");
        }
        Command::Fm(band) => {
            policy.admit_mode_write(radio).await?;
            radio.set_operating_mode(band, SelectableMode::Fm).await?;
            aprintln!("Band {band} mode: FM (write and readback verified).");
        }
        Command::Gateway => {
            let gateway = radio.get_dv_gateway_mode().await?;
            aprintln!("DV Gateway state: {gateway} (read only).");
        }
        Command::Read(read) => cat::execute_read(radio, read, policy).await?,
        Command::Write(write) => {
            policy.admit_mode_write(radio).await?;
            cat::execute_write(radio, write, policy).await?;
        }
        Command::Action(cat::Action::Receive) => {
            cat::execute_action(radio, cat::Action::Receive).await?;
        }
        Command::Action(action) => {
            policy.admit_mode_write(radio).await?;
            cat::execute_action(radio, action).await?;
        }
        Command::Quit => return Ok(LoopAction::Quit),
    }
    Ok(LoopAction::Continue)
}

fn print_identity(identity: &Identity) {
    aprintln!(
        "Radio: {}; firmware: {}; type: {}.",
        identity.model,
        identity.firmware,
        identity.radio_type
    );
}

fn parse_command(line: &str) -> Result<Option<Command>, ParseCommandError> {
    let typed: Vec<&str> = line.split_ascii_whitespace().collect();
    if let Some(parsed) = cat::parse(&typed) {
        return match parsed? {
            cat::Parsed::Read(read) => Ok(Some(Command::Read(read))),
            cat::Parsed::Write(write) => Ok(Some(Command::Write(write))),
            cat::Parsed::Action(action) => Ok(Some(Command::Action(action))),
        };
    }
    let lowercase: Vec<String> = typed.iter().map(|word| word.to_ascii_lowercase()).collect();
    let words: Vec<&str> = lowercase.iter().map(String::as_str).collect();
    let command = match words.as_slice() {
        [] => return Ok(None),
        ["help" | "?"] => Command::Help,
        ["identity" | "id"] => Command::Identity,
        ["status"] => Command::Status,
        ["watch"] => Command::Watch(watch::Watch::WithoutSignal),
        ["watch", "all"] => Command::Watch(watch::Watch::All),
        ["watch", ..] => {
            return Err(CommandError(
                "watch takes only the word all, which adds the signal strength".to_owned(),
            )
            .into());
        }
        ["mode"] => Command::Mode {
            band: Band::A,
            set_to: None,
        },
        ["mode", value] => match parse_band(value) {
            Ok(band) => Command::Mode { band, set_to: None },
            Err(_) => Command::Mode {
                band: Band::A,
                set_to: Some(parse_selectable_mode(value)?),
            },
        },
        ["mode", band, mode] => Command::Mode {
            band: parse_band(band)?,
            set_to: Some(parse_selectable_mode(mode)?),
        },
        ["dv"] => Command::Dv(Band::A),
        ["dv", band] => Command::Dv(parse_band(band)?),
        ["dstar" | "d-star", ..] => {
            return Err(CommandError(
                "dstar works on the command line only, because it needs two connections to the radio: quit, and run tmd750-repl dstar --help. For D-STAR over the air use dv [a|b]"
                    .to_owned(),
            ).into());
        }
        ["fm" | "normal"] => Command::Fm(Band::A),
        ["fm" | "normal", band] => Command::Fm(parse_band(band)?),
        ["gateway"] => Command::Gateway,
        ["mcp", ..] => {
            return Err(CommandError(
                "MCP commands are startup-only; live operations require dedicated connections. Quit this prompt and run tmd750-repl mcp --help."
                    .to_owned(),
            ).into());
        }
        ["quit" | "exit"] => Command::Quit,
        [name, ..] => {
            return Err(CommandError(format!(
                "unknown or malformed command {name:?}; enter help for syntax"
            ))
            .into());
        }
    };
    Ok(Some(command))
}

fn parse_band(word: &str) -> Result<Band, CommandError> {
    match word {
        "a" => Ok(Band::A),
        "b" => Ok(Band::B),
        _ => Err(CommandError(format!("band must be a or b, not {word:?}"))),
    }
}

fn parse_selectable_mode(word: &str) -> Result<SelectableMode, CommandError> {
    match word {
        "fm" => Ok(SelectableMode::Fm),
        "dv" | "dstar" | "d-star" => Ok(SelectableMode::Dv),
        "am" => Ok(SelectableMode::Am),
        "nfm" | "narrow" => Ok(SelectableMode::Nfm),
        "dr" => Err(CommandError(
            "DR is a tuning mode, not an MD value: use tuning [a|b] dr".to_owned(),
        )),
        _ => Err(CommandError(format!(
            "selectable mode must be fm, dv, am or nfm, not {word:?}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cli_console::logging::LogLevel;
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn StdError + Send + Sync>>;

    #[test]
    fn operation_and_close_errors_remain_independently_typed() -> TestResult {
        let operation = std::io::Error::new(std::io::ErrorKind::InvalidData, "operation failed");
        let close = kenwood_transport::TransportError::Write(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "close refused",
        ));
        let error = finish_connection::<()>(Err(Box::new(operation)), Err(close.into()))
            .err()
            .ok_or("both failures discarded")?;
        let Some(ConnectionError::OperationAndClose { operation, close }) =
            error.downcast_ref::<ConnectionError>()
        else {
            return Err("independent failure record missing".into());
        };
        assert!(
            operation
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::InvalidData)
        );
        assert!(
            matches!(close, kenwood_tmd750::Error::Transport(kenwood_transport::TransportError::Write(error)) if error.kind() == std::io::ErrorKind::PermissionDenied)
        );
        Ok(())
    }

    /// The radio has not confirmed the end of a transmission, so the end of the
    /// session sends it once more. The radio is off by then.
    #[tokio::test(start_paused = true)]
    async fn the_end_of_a_session_ends_a_transmission() -> TestResult {
        let mut mock = cat::tests::identified();
        cat::tests::script_tx(&mut mock);
        for command in [&b"RX\r"[..], b"ID\r", b"ID\r", b"ID\r", b"RX\r"] {
            mock.expect_hang(command);
        }
        let hold = cat::TransmitHold::new(std::time::Duration::from_millis(1))?;
        let transmit = Command::Action(cat::Action::Transmit(Band::B, hold));
        let ended = run_connected(Radio::new(mock), Some(transmit)).await;
        let error = ended.err().ok_or("the radio may still transmit")?;
        assert!(
            matches!(
                error.downcast_ref(),
                Some(ConnectionError::OperationAndClose {
                    close: kenwood_tmd750::Error::ReleaseUnconfirmed { .. },
                    ..
                })
            ),
            "{error}"
        );
        Ok(())
    }

    /// A program that was stopped has left the radio in KISS mode.
    #[tokio::test(start_paused = true)]
    async fn a_radio_in_kiss_mode_answers_after_its_end() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_hang(b"ID\r");
        mock.expect_hang(b"ID\r");
        mock.expect_hang(b"\xC0\xFF\xC0");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        let mut radio = Radio::new(mock);
        let identity = identify(&mut radio, true).await?;
        assert_eq!(identity.firmware.to_string(), "1.02", "it answers");
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn another_device_gets_nothing_but_the_question() {
        let mut mock = MockTransport::new();
        mock.expect_hang(b"ID\r");
        let mut radio = Radio::new(mock);
        let identified = identify(&mut radio, false).await;
        assert!(identified.is_err(), "{identified:?}");
        radio.into_transport().assert_complete();
    }

    struct CancelAfterReply {
        mock: MockTransport,
        cancelled: std::sync::Arc<AtomicBool>,
        reply_prefix: &'static [u8],
    }

    impl Transport for CancelAfterReply {
        async fn write(&mut self, bytes: &[u8]) -> Result<(), kenwood_transport::TransportError> {
            self.mock.write(bytes).await
        }
        async fn read(
            &mut self,
            buffer: &mut [u8],
        ) -> Result<usize, kenwood_transport::TransportError> {
            let count = self.mock.read(buffer).await?;
            if buffer
                .get(..count)
                .is_some_and(|bytes| bytes.starts_with(self.reply_prefix))
            {
                self.cancelled.store(true, Ordering::Relaxed);
            }
            Ok(count)
        }
        async fn close(&mut self) -> Result<(), kenwood_transport::TransportError> {
            self.mock.close().await
        }
    }

    #[tokio::test]
    async fn cancellation_after_channel_read_prevents_a_memory_write() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"GW\r", b"GW 0\r");
        mock.expect(
            b"FO 1\r",
            b"FO 1,0145190000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r",
        );
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let radio = Radio::new(CancelAfterReply {
            mock,
            cancelled: std::sync::Arc::clone(&cancelled),
            reply_prefix: b"FO ",
        });
        let (radio, result) = execute_command(
            radio,
            Command::Write(cat::Write::Memory(cat::MemoryWrite::Store(
                Band::B,
                kenwood_tmd750::types::MemoryChannelAddress::regular(995)?,
            ))),
            CommandPolicy::GatewayOff(&cancelled),
        )
        .await;
        assert!(
            result.is_err(),
            "cancelled command must not begin a memory write"
        );
        let transport = radio.into_transport();
        assert_eq!(
            transport.mock.writes().len(),
            2,
            "no query or write may follow the completed channel read"
        );
        transport.mock.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn cancellation_between_vox_queries_prevents_the_next_query() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"VX\r", b"VX 0\r");
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let radio = Radio::new(CancelAfterReply {
            mock,
            cancelled: std::sync::Arc::clone(&cancelled),
            reply_prefix: b"VX ",
        });
        let (radio, result) = execute_command(
            radio,
            Command::Read(cat::Read::Vox),
            CommandPolicy::GatewayOff(&cancelled),
        )
        .await;
        assert!(
            result.is_err(),
            "cancellation must stop the multi-query command"
        );
        let transport = radio.into_transport();
        assert_eq!(
            transport.mock.writes(),
            [b"VX\r".to_vec()],
            "no delay or gain query may start"
        );
        transport.mock.assert_complete();
        Ok(())
    }

    #[test]
    fn readme_commands_parse() -> TestResult {
        let readme = include_str!("../README.md");
        for cli in cli_console::testing::parse_commands::<Cli>(readme)? {
            if let Err(error) = Request::parse(&cli.command) {
                // The text also shows how to ask one command for its help.
                assert_eq!(error.exit_code(), 0, "{:?}: {error}", cli.command);
            }
        }
        Ok(())
    }

    #[test]
    fn blank_line_is_ignored() {
        assert_eq!(parse_command("  \t "), Ok(None));
    }

    #[test]
    fn serial_auto_discovery_refuses_ambiguity() {
        let main = SerialCandidate {
            path: "/dev/cu.main".to_owned(),
            vid: None,
            pid: None,
        };
        let panel = SerialCandidate {
            path: "/dev/cu.panel".to_owned(),
            vid: None,
            pid: None,
        };
        assert!(unique_candidate(&[]).is_err());
        assert_eq!(unique_candidate(std::slice::from_ref(&main)), Ok(&main));
        let candidates = [main, panel];
        let ambiguous = unique_candidate(&candidates);
        assert!(
            matches!(ambiguous, Err(CommandError(ref message)) if message.contains("--port")),
            "ambiguous discovery must require an explicit endpoint: {ambiguous:?}"
        );
    }

    #[test]
    fn mcp_probe_requires_a_known_usb_identity_even_for_explicit_paths() -> TestResult {
        let known = SerialCandidate {
            path: "/dev/cu.main".to_owned(),
            vid: Some(0x2166),
            pid: Some(0x9030),
        };
        let unrelated = SerialCandidate {
            path: "/dev/cu.unrelated".to_owned(),
            vid: Some(0x2166),
            pid: Some(0x9023),
        };
        let candidates = vec![known.clone(), unrelated];
        assert_eq!(select_probe_endpoint(None, candidates.clone())?, known);
        assert_eq!(
            select_probe_endpoint(Some("/dev/cu.main"), candidates.clone())?,
            known
        );
        for path in ["/dev/cu.unrelated", "/dev/cu.not_enumerated"] {
            assert!(
                select_probe_endpoint(Some(path), candidates.clone()).is_err(),
                "explicit MCP endpoints must also have a known USB identity"
            );
        }
        assert!(
            select_probe_endpoint(
                None,
                vec![
                    known,
                    SerialCandidate {
                        path: "/dev/cu.panel".to_owned(),
                        vid: Some(0x2166),
                        pid: Some(0x9032),
                    }
                ]
            )
            .is_err(),
            "MCP probes must not guess between main and panel endpoints"
        );
        Ok(())
    }

    #[test]
    fn mcp_probe_is_rejected_inside_the_cat_prompt() {
        assert!(
            matches!(parse_command("mcp probe"), Err(ParseCommandError::Syntax(CommandError(message))) if message.contains("dedicated connection")),
            "interactive MCP probes require an explicit startup-only diagnostic"
        );
    }

    #[test]
    fn read_commands_and_aliases_parse() {
        assert_eq!(parse_command("ID"), Ok(Some(Command::Identity)));
        assert_eq!(parse_command("status"), Ok(Some(Command::Status)));
        assert_eq!(
            parse_command("Watch"),
            Ok(Some(Command::Watch(watch::Watch::WithoutSignal)))
        );
        assert_eq!(
            parse_command("watch ALL"),
            Ok(Some(Command::Watch(watch::Watch::All)))
        );
        for unknown in ["watch signal", "watch all a"] {
            let rejected = parse_command(unknown);
            assert!(
                matches!(&rejected, Err(ParseCommandError::Syntax(CommandError(message))) if message.contains("only the word all")),
                "{unknown}: {rejected:?}"
            );
        }
        assert_eq!(
            parse_command("mode"),
            Ok(Some(Command::Mode {
                band: Band::A,
                set_to: None,
            }))
        );
        assert_eq!(
            parse_command("mode b"),
            Ok(Some(Command::Mode {
                band: Band::B,
                set_to: None,
            }))
        );
        assert_eq!(parse_command("gateway"), Ok(Some(Command::Gateway)));
    }

    #[test]
    fn qualified_mode_writes_parse() {
        assert_eq!(
            parse_command("mode b dv"),
            Ok(Some(Command::Mode {
                band: Band::B,
                set_to: Some(SelectableMode::Dv),
            }))
        );
        assert_eq!(
            parse_command("mode fm"),
            Ok(Some(Command::Mode {
                band: Band::A,
                set_to: Some(SelectableMode::Fm),
            }))
        );
        assert_eq!(parse_command("dv"), Ok(Some(Command::Dv(Band::A))));
        assert_eq!(parse_command("DV b"), Ok(Some(Command::Dv(Band::B))));
        assert_eq!(parse_command("normal b"), Ok(Some(Command::Fm(Band::B))));
    }

    #[test]
    fn dstar_is_no_command_of_the_prompt() {
        for line in ["dstar", "dstar start N0CALL REF030C", "D-STAR probe"] {
            let rejected = parse_command(line);
            assert!(
                matches!(&rejected, Err(ParseCommandError::Syntax(CommandError(message))) if message.contains("tmd750-repl dstar --help")),
                "{line}: {rejected:?}"
            );
        }
    }

    #[test]
    fn favorite_startup_flags_are_distinct_from_gateway_arguments() -> TestResult {
        let cli = Cli::try_parse_from([
            "tmd750-repl",
            "--trace",
            "--timestamps",
            "dstar",
            "start",
            "AB1CDE",
            "REF030C",
        ])?;
        assert_eq!(cli.log.level(), LogLevel::Trace, "--trace asks for a log");
        assert!(cli.timestamps);
        assert_eq!(cli.command, ["dstar", "start", "AB1CDE", "REF030C"]);
        assert_eq!(cli.baud, DEFAULT_BAUD);
        assert!(cli.port.is_none());
        assert!(!cli.bluetooth);
        assert!(cli.bluetooth_address.is_none());
        assert!(matches!(Request::parse(&cli.command)?, Request::Dstar(_)));
        Ok(())
    }

    #[test]
    fn dstar_takes_its_commands_where_the_options_say() -> TestResult {
        let address: BluetoothAddress = "01:23:45:67:89:AB".parse()?;
        for (options, commands) in [
            (vec![], dstar::Commands::Usb(None)),
            (
                vec!["--port", "/not/a/radio"],
                dstar::Commands::Usb(Some("/not/a/radio")),
            ),
            (vec!["--bluetooth"], dstar::Commands::Bluetooth(None)),
            (
                vec!["--bluetooth-address", "01:23:45:67:89:AB"],
                dstar::Commands::Bluetooth(Some(&address)),
            ),
        ] {
            let line = std::iter::once("tmd750-repl").chain(options);
            let cli = Cli::try_parse_from(line.chain(["dstar", "probe"]))?;
            assert_eq!(cli.dstar_commands(), commands, "{:?}", cli.command);
        }
        Ok(())
    }

    #[test]
    fn native_endpoint_preserves_typed_address_and_helper_path() -> TestResult {
        let cli = Cli::try_parse_from([
            "tmd750-repl",
            "--bluetooth-address",
            "01:23:45:67:89:AB",
            "--bluetooth-helper",
            "/Applications/Radio Tools/Native Helper",
            "status",
        ])?;
        assert_eq!(
            cli.bluetooth_address.as_ref().map(BluetoothAddress::as_str),
            Some("01-23-45-67-89-AB")
        );
        assert_eq!(
            cli.bluetooth_helper,
            Some(PathBuf::from("/Applications/Radio Tools/Native Helper"))
        );
        assert_eq!(cli.command, ["status"]);
        assert_eq!(cli.baud, DEFAULT_BAUD);
        Ok(())
    }

    #[test]
    fn native_endpoint_rejects_serial_options_and_orphaned_helper() {
        for arguments in [
            vec!["--bluetooth-helper", "/not/a/helper"],
            vec!["--bluetooth-address", "not-an-address"],
            vec!["--bluetooth", "--port", "/not/a/port"],
            vec!["--bluetooth", "--baud", "9600"],
            vec![
                "--bluetooth-address",
                "01:23:45:67:89:AB",
                "--port",
                "/not/a/port",
            ],
            vec!["--bluetooth-address", "01:23:45:67:89:AB", "--baud", "9600"],
        ] {
            assert!(Cli::try_parse_from(std::iter::once("tmd750-repl").chain(arguments)).is_err());
        }
    }

    #[test]
    fn bluetooth_flag_needs_no_address_and_never_consumes_the_command() -> TestResult {
        for command in [
            vec![],
            vec!["status"],
            vec!["mode", "b"],
            vec!["mcp", "backup"],
        ] {
            let cli = Cli::try_parse_from(
                [
                    "tmd750-repl",
                    "--bluetooth",
                    "--bluetooth-helper",
                    "/absolute/helper",
                ]
                .into_iter()
                .chain(command.iter().copied()),
            )?;
            assert!(cli.requests_bluetooth(), "flag forces Bluetooth selection");
            assert!(cli.bluetooth_address.is_none(), "no address is required");
            assert_eq!(cli.command, command, "startup command remains intact");
            assert_eq!(
                cli.bluetooth_request().helper,
                Some(PathBuf::from("/absolute/helper")),
                "a helper override does not require an address"
            );
        }
        Ok(())
    }

    #[test]
    fn ordinary_auto_selection_prefers_usb_then_paired_bluetooth() -> TestResult {
        let cli = Cli::try_parse_from(["tmd750-repl"])?;
        let usb = SerialCandidate {
            path: "/dev/cu.radio".to_owned(),
            vid: Some(0x2166),
            pid: Some(0x9032),
        };
        for has_bluetooth in [true, false] {
            assert_eq!(
                select_connection(&cli, has_bluetooth, || Ok(vec![usb.clone()]))?,
                ConnectionSelection::Serial(usb.path.clone()),
                "USB remains the first automatic choice"
            );
        }
        assert_eq!(
            select_connection(&cli, true, || Ok(vec![]))?,
            ConnectionSelection::Bluetooth,
            "a paired radio can be selected without any CLI address"
        );
        let other = SerialCandidate {
            path: "/dev/cu.other".to_owned(),
            vid: None,
            pid: None,
        };
        assert_eq!(
            select_connection(&cli, true, || Ok(vec![other.clone()]))?,
            ConnectionSelection::Bluetooth,
            "unrelated serial devices cannot suppress Bluetooth discovery"
        );
        for candidates in [vec![], vec![other]] {
            let error = select_connection(&cli, false, || Ok(candidates));
            assert_eq!(
                error.map_err(|error| error.to_string()),
                Err(
                    "no TM-D750 found on USB; connect one of its USB ports and turn the radio on"
                        .to_owned()
                ),
                "a system without native Bluetooth asks for the cable"
            );
        }
        let second = SerialCandidate {
            path: "/dev/cu.second".to_owned(),
            ..usb
        };
        let error = select_connection(&cli, true, || Ok(vec![usb, second]));
        assert!(
            error.is_err(),
            "ambiguous USB selection must not choose another radio"
        );
        Ok(())
    }

    #[test]
    fn explicit_transport_selection_does_not_enumerate_other_devices() -> TestResult {
        for arguments in [
            vec!["--bluetooth"],
            vec!["--bluetooth-address", "01:23:45:67:89:AB"],
            vec!["--port", "/dev/cu.chosen"],
        ] {
            let cli = Cli::try_parse_from(std::iter::once("tmd750-repl").chain(arguments))?;
            let enumerated = std::cell::Cell::new(false);
            let selected = select_connection(&cli, true, || {
                enumerated.set(true);
                Ok(vec![])
            })?;
            assert!(!enumerated.get(), "explicit choices bypass USB discovery");
            assert_eq!(
                selected,
                cli.port
                    .map_or(ConnectionSelection::Bluetooth, ConnectionSelection::Serial),
                "the selected transport matches the explicit override"
            );
        }
        Ok(())
    }

    #[test]
    fn custom_serial_baud_cannot_silently_turn_into_bluetooth() -> TestResult {
        let cli = Cli::try_parse_from(["tmd750-repl", "--baud", "19200"])?;
        let error = select_connection(&cli, true, || Ok(vec![]));
        assert!(
            error.is_err_and(|error| error.to_string().contains("--baud")),
            "serial-only settings must not be ignored during fallback"
        );
        Ok(())
    }

    #[test]
    fn unqualified_writes_are_rejected() {
        let dr = parse_command("mode a dr");
        assert!(
            matches!(dr, Err(ParseCommandError::Syntax(CommandError(ref message))) if message.contains("tuning [a|b] dr")),
            "DR is selected as a tuning mode, never as an MD write: {dr:?}"
        );
        assert_eq!(
            parse_command("mode b nfm"),
            Ok(Some(Command::Mode {
                band: Band::B,
                set_to: Some(SelectableMode::Nfm),
            }))
        );
        assert_eq!(
            parse_command("tuning b dr"),
            Ok(Some(Command::Write(cat::Write::Tuning(
                Band::B,
                kenwood_tmd750::types::TuningMode::DStarRepeater
            ))))
        );
        assert_eq!(
            parse_command("freq"),
            Ok(Some(Command::Read(cat::Read::Frequency(Band::A))))
        );
        assert!(
            parse_command("raw MD 0,1").is_err(),
            "raw CAT input must not be accepted"
        );
        assert!(
            parse_command("mode c dv").is_err(),
            "only Band A and Band B may be selected"
        );
    }

    #[tokio::test]
    async fn dv_command_uses_a_verified_mode_write() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(b"MD 1,1\r", b"MD 1,1\r");
        mock.expect(b"MD 1\r", b"MD 1,1\r");
        let radio = Radio::new(mock);

        let (radio, action) =
            execute_command(radio, Command::Dv(Band::B), CommandPolicy::Direct).await;

        assert_eq!(action?, LoopAction::Continue);
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn fm_command_uses_one_verified_mode_write() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(b"MD 0,0\r", b"MD 0,0\r");
        mock.expect(b"MD 0\r", b"MD 0,0\r");
        let radio = Radio::new(mock);

        let (radio, action) =
            execute_command(radio, Command::Fm(Band::A), CommandPolicy::Direct).await;

        assert_eq!(action?, LoopAction::Continue);
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn gateway_command_is_read_only() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"GW\r", b"GW 0\r");
        let radio = Radio::new(mock);

        let (radio, action) = execute_command(radio, Command::Gateway, CommandPolicy::Direct).await;

        assert_eq!(action?, LoopAction::Continue);
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn native_receive_skips_the_gateway_read_that_transmit_requires() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"RX\r", b"RX\r");
        mock.expect(b"GW\r", b"GW 0\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        cat::tests::script_tx(&mut mock);
        mock.expect(b"RX\r", b"RX\r");
        let radio = Radio::new(mock);
        let cancelled = AtomicBool::new(false);
        let policy = CommandPolicy::GatewayOff(&cancelled);

        let (radio, released) =
            execute_command(radio, Command::Action(cat::Action::Receive), policy).await;
        let hold = cat::TransmitHold::new(std::time::Duration::from_millis(1))?;
        let transmit = cat::Action::Transmit(Band::B, hold);
        let (radio, transmitted) = execute_command(radio, Command::Action(transmit), policy).await;

        assert_eq!(
            (released?, transmitted?),
            (LoopAction::Continue, LoopAction::Continue)
        );
        radio.into_transport().assert_complete();
        Ok(())
    }
}
