//! Command line program for the Kenwood TM-D750.
//!
//! The words after the options are one command; without them the program asks
//! for commands at a prompt. Commands of the prompt go over a CAT connection
//! that this module opens. `mcp` and `dstar probe` work on the command line
//! only and open their own connections. Output is lines of plain text.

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
use kenwood_tmd750::transport::reenumeration::deduplicate_aliases;
use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate, discover_serial, open_serial};
use kenwood_tmd750::{Band, DvGatewayMode, Identity, OperatingMode, Radio, SelectableMode};
use kenwood_transport::Transport;
use kenwood_transport::bluetooth::BluetoothAddress;
use rustyline::DefaultEditor;
use rustyline::error::ReadlineError;

use connection::Connection;

mod capture;
mod cat;
mod connection;
mod dstar;
mod help;
mod mcp;
mod native;
mod report_labels;
mod terminal;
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

    /// Take the paired radio with this Bluetooth address (macOS only).
    #[arg(long, value_name = "ADDRESS")]
    bluetooth_address: Option<BluetoothAddress>,

    /// Program to run instead of the built-in Bluetooth helper.
    #[arg(long, requires = "native_selection", value_name = "EXECUTABLE")]
    bluetooth_helper: Option<PathBuf>,

    /// Speed of the USB port. Writing with `mcp` and `dstar probe` need 9600.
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
    /// files; see `mcp --help`) and `dstar probe` work here only.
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
    DstarStart(dstar::StartRequest),
    Fm(Band),
    Gateway,
    Terminal,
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
    #[error("{0}")]
    Dstar(#[from] dstar::StartParseError),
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
    #[error("{operation}; connection close also failed: {close}")]
    OperationAndClose {
        #[source]
        operation: Box<dyn StdError + Send + Sync>,
        close: kenwood_transport::TransportError,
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
    DstarProbe(dstar::probe::Request),
}

impl Request {
    /// Parse the words.
    ///
    /// The parsers of `mcp` and `dstar probe` keep the argument boundaries. The
    /// words of any other command are joined, so that it can also be a single
    /// quoted argument.
    fn parse(words: &[String]) -> Result<Self, clap::Error> {
        if dstar::probe::matches_arguments(words) {
            dstar::probe::parse(words).map(Self::DstarProbe)
        } else if words.first().is_some_and(|word| word == "mcp") {
            mcp::parse(words).map(Self::Mcp)
        } else {
            parse_command(&words.join(" "))
                .map(Self::Command)
                .map_err(|error| clap::Error::raw(ErrorKind::InvalidSubcommand, error))
        }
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
        Request::DstarProbe(request) => run_dstar_probe(cli, &request).await,
    }
}

async fn run_dstar_probe(cli: &Cli, request: &dstar::probe::Request) -> AppResult<()> {
    if cli.requests_bluetooth() {
        return Err(CommandError(
            "dstar probe requires USB; native Bluetooth diagnostics use identity, status, or gateway"
                .to_owned(),
        )
        .into());
    }
    let path = request.validate(cli.port.as_deref(), cli.baud)?;
    let endpoint = dstar::probe::select_endpoint(path, discover_serial()?)?;
    dstar::probe::run(&endpoint, request).await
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
    let one_shot = match one_shot {
        Some(Command::DstarStart(request)) => return run_dstar_start(cli, request),
        other => other,
    };
    if let Some(command) = one_shot.as_ref() {
        match command {
            Command::Help => {
                help::print();
                return Ok(());
            }
            Command::Terminal => {
                print_terminal_information();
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
            Command::DstarStart(_) => unreachable!("D-STAR startup was dispatched above"),
        }
    }

    let selection = select_connection(cli, discover_serial)?;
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

fn run_dstar_start(cli: &Cli, request: dstar::StartRequest) -> AppResult<()> {
    if cli.port.is_none() && cli.baud != DEFAULT_BAUD {
        return Err(CommandError(
            "--baud needs --port, because it does not apply to Bluetooth".to_owned(),
        )
        .into());
    }
    Err(Box::new(request.refuse()))
}

/// Run one MCP command over the native Bluetooth transport.
///
/// A command this transport does not support is rejected before any capture
/// file is created and before the endpoint is opened.
async fn run_native_mcp(cli: &Cli, command: &mcp::McpCommand) -> AppResult<()> {
    use native::workflow::Operation;

    let (operation, output_path) = match command {
        mcp::McpCommand::Probe(request) => (Operation::FixedMcp, request.output()),
        mcp::McpCommand::Backup(request) => {
            if request.scope() != mcp::backup::Scope::STANDARD {
                return Err(Box::new(CommandError(
                    "native Bluetooth backups read the standard configuration only; --position-memory and --startup-pictures require USB".to_owned(),
                )));
            }
            (Operation::ConfigurationBackup, request.output())
        }
        mcp::McpCommand::Text(_) | mcp::McpCommand::Menu(_) => {
            let write = command.prepare_native_write()?;
            let endpoint = resolve_native(cli).await?;
            return mcp::run_native_write(&endpoint, write).await;
        }
        _ => return Err(Box::new(CommandError(
            "native Bluetooth supports mcp probe, backup, text set and menu apply; the reentry probe, repeater set, channel-names apply, callsign-list apply, call-channel set, mic-e apply, vfo set, dtmf apply, group-names apply, channel-groups apply, channels apply, position apply, startup-picture apply, restore apply and settings apply require USB"
                .to_owned(),
        ))),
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

fn select_connection(
    cli: &Cli,
    discover: impl FnOnce() -> Result<Vec<SerialCandidate>, kenwood_transport::TransportError>,
) -> AppResult<ConnectionSelection> {
    if let Some(path) = &cli.port {
        return Ok(ConnectionSelection::Serial(path.clone()));
    }
    if cli.requests_bluetooth() {
        return Ok(ConnectionSelection::Bluetooth);
    }
    let candidates =
        deduplicate_aliases(discover()?.into_iter().filter(SerialCandidate::is_tmd750));
    if candidates.is_empty() {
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
    candidates: Vec<SerialCandidate>,
) -> Result<SerialCandidate, CommandError> {
    let known = candidates.into_iter().filter(SerialCandidate::is_tmd750);
    if let Some(path) = requested {
        return known
            .into_iter()
            .find(|candidate| candidate.path == path)
            .ok_or_else(|| {
                CommandError(format!(
                    "{path} is not a USB port of a connected TM-D750, which mcp needs"
                ))
            });
    }
    let unique = deduplicate_aliases(known);
    unique_candidate(&unique).cloned()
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
    let transport = open_serial(path, baud)?;
    let mut radio = Radio::new(Connection::Serial(transport));
    let is_tmd750 = || {
        discover_serial().is_ok_and(|ports| {
            ports
                .iter()
                .any(|port| port.path == path && port.is_tmd750())
        })
    };
    match identify(&mut radio, is_tmd750).await {
        Ok(identity) => Ok((radio, identity)),
        Err(error) => {
            let mut transport = radio.into_transport();
            match transport.close().await {
                Ok(()) => Err(Box::new(error)),
                Err(close) => Err(Box::new(ConnectionError::OperationAndClose {
                    operation: Box::new(error),
                    close,
                })),
            }
        }
    }
}

/// Ask which radio this is.
///
/// A port does not answer while the radio is in KISS mode there. That can be left
/// from a program that was stopped, so this ends it when `is_tmd750` confirms that
/// the port belongs to such a radio.
async fn identify(
    radio: &mut Radio<impl Transport>,
    is_tmd750: impl FnOnce() -> bool,
) -> Result<Identity, kenwood_tmd750::Error> {
    let identified = radio.identify().await;
    let is_silent = matches!(identified, Err(kenwood_tmd750::Error::Timeout { .. }));
    if !is_silent || !is_tmd750() || radio.end_kiss().await.is_err() {
        return identified;
    }
    aprintln!("The radio did not answer, so KISS mode was ended at this port.");
    radio.identify().await
}

async fn run_connected(radio: Radio<Connection>, one_shot: Option<Command>) -> AppResult<()> {
    let (radio, session_result) = if let Some(command) = one_shot {
        let (radio, action) = execute_command(radio, command, CommandPolicy::Direct).await;
        (radio, action.map(|_action| ()))
    } else {
        interactive(radio).await
    };

    let mut transport = radio.into_transport();
    let close_result = transport.close().await;
    finish_connection(session_result, close_result)
}

fn finish_connection(
    operation: AppResult<()>,
    close: Result<(), kenwood_transport::TransportError>,
) -> AppResult<()> {
    match (operation, close) {
        (Err(operation), Err(close)) => Err(Box::new(ConnectionError::OperationAndClose {
            operation,
            close,
        })),
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(error)) => Err(Box::new(error)),
        (Ok(()), Ok(())) => Ok(()),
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
            radio.enter_dstar(band).await?;
            aprintln!(
                "Band {band} D-STAR DV mode: active (write and readback verified). Terminal Mode was not changed."
            );
        }
        Command::DstarStart(_) => {
            aeprintln!(
                "Command error: dstar start is unavailable because the Kenwood modem configuration is unsupported."
            );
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
        Command::Terminal => print_terminal_information(),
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
            if action == cat::Action::PowerOff {
                return Ok(LoopAction::Quit);
            }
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

fn print_terminal_information() {
    aprintln!("{}", terminal::instructions());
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
        ["dstar" | "d-star", "start", arguments @ ..] => {
            Command::DstarStart(dstar::StartRequest::parse(arguments)?)
        }
        ["dstar" | "d-star", "probe", ..] => {
            return Err(CommandError(
                "dstar probe is startup-only; quit this prompt and run tmd750-repl dstar probe --help"
                    .to_owned(),
            ).into());
        }
        ["dstar" | "d-star", "terminal"] | ["terminal"] => Command::Terminal,
        ["dv"] => Command::Dv(Band::A),
        ["dv", band] => Command::Dv(parse_band(band)?),
        ["dstar" | "d-star", ..] => {
            return Err(CommandError(
                "dstar requires: dstar start <callsign> [reflector]; use dv [a|b] for ordinary RF DV mode"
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
        let error = finish_connection(Err(Box::new(operation)), Err(close))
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
            matches!(close, kenwood_transport::TransportError::Write(error) if error.kind() == std::io::ErrorKind::PermissionDenied)
        );
        Ok(())
    }

    /// A program that was stopped has left the radio in KISS mode.
    #[tokio::test(start_paused = true)]
    async fn a_radio_in_kiss_mode_answers_after_its_end() -> TestResult {
        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        mock.expect(b"ID\r", b"");
        mock.expect(b"\xC0\xFF\xC0", b"");
        mock.expect(b"TN\r", b"TN 0,0\r");
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        let mut radio = Radio::new(mock);
        let identity = identify(&mut radio, || true).await?;
        assert_eq!(identity.firmware.to_string(), "1.02", "it answers");
        radio.into_transport().assert_complete();
        Ok(())
    }

    /// Something else at the port gets only the question, and so does a radio that
    /// answers.
    #[tokio::test(start_paused = true)]
    async fn only_a_silent_radio_gets_the_end_of_kiss_mode() {
        for (answer, is_tmd750) in [("", false), ("?\r", true)] {
            let mut mock = MockTransport::new();
            mock.pend_when_empty();
            mock.expect(b"ID\r", answer.as_bytes());
            let mut radio = Radio::new(mock);
            let identified = identify(&mut radio, || is_tmd750).await;
            assert!(identified.is_err(), "{answer:?}: {identified:?}");
            let writes = radio.into_transport().writes().len();
            assert_eq!(writes, 1, "{answer:?}: the question");
        }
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
            Command::Write(cat::Write::StoreMemory(
                Band::B,
                kenwood_tmd750::types::MemoryChannelAddress::regular(995)?,
            )),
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
    fn favorite_dstar_start_command_parses() -> TestResult {
        let request = dstar::StartRequest::parse(&["KQ4NIT", "REF030C"])?;
        assert_eq!(
            parse_command("dstar start KQ4NIT REF030C"),
            Ok(Some(Command::DstarStart(request)))
        );
        assert!(parse_command("dstar").is_err());
        assert!(parse_command("dstar b").is_err());
        Ok(())
    }

    #[test]
    fn favorite_startup_flags_are_distinct_from_gateway_arguments() -> TestResult {
        let cli = Cli::try_parse_from([
            "tmd750-repl",
            "--trace",
            "--timestamps",
            "dstar",
            "start",
            "KQ4NIT",
            "REF030C",
        ])?;
        assert_eq!(cli.log.level(), LogLevel::Trace, "--trace asks for a log");
        assert!(cli.timestamps);
        assert_eq!(cli.command, ["dstar", "start", "KQ4NIT", "REF030C"]);
        assert_eq!(cli.baud, DEFAULT_BAUD);
        assert!(cli.port.is_none());
        assert!(!cli.bluetooth);
        assert!(cli.bluetooth_address.is_none());
        assert!(matches!(
            parse_command(&cli.command.join(" "))?,
            Some(Command::DstarStart(_))
        ));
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
        assert_eq!(
            select_connection(&cli, || Ok(vec![usb.clone()]))?,
            ConnectionSelection::Serial(usb.path.clone()),
            "USB remains the first automatic choice"
        );
        assert_eq!(
            select_connection(&cli, || Ok(vec![]))?,
            ConnectionSelection::Bluetooth,
            "a paired radio can be selected without any CLI address"
        );
        let other = SerialCandidate {
            path: "/dev/cu.other".to_owned(),
            vid: None,
            pid: None,
        };
        assert_eq!(
            select_connection(&cli, || Ok(vec![other]))?,
            ConnectionSelection::Bluetooth,
            "unrelated serial devices cannot suppress Bluetooth discovery"
        );
        let second = SerialCandidate {
            path: "/dev/cu.second".to_owned(),
            ..usb
        };
        let error = select_connection(&cli, || Ok(vec![usb, second]));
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
            let selected = select_connection(&cli, || {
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
        let error = select_connection(&cli, || Ok(vec![]));
        assert!(
            error.is_err_and(|error| error.to_string().contains("--baud")),
            "serial-only settings must not be ignored during fallback"
        );
        Ok(())
    }

    #[test]
    fn terminal_has_two_names() {
        assert_eq!(parse_command("terminal"), Ok(Some(Command::Terminal)));
        assert_eq!(parse_command("dstar terminal"), Ok(Some(Command::Terminal)));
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
    async fn power_off_ends_the_session_once_acknowledged() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        mock.expect(b"FV\r", b"FV 1.02\r");
        mock.expect(b"TY\r", b"TY K,2,1\r");
        mock.expect(b"PS 0\r", b"PS 0\r");
        let radio = Radio::new(mock);

        let (radio, action) = execute_command(
            radio,
            Command::Action(cat::Action::PowerOff),
            CommandPolicy::Direct,
        )
        .await;

        assert_eq!(action?, LoopAction::Quit);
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
        mock.expect(b"TX\r", b"TX 1\r");
        mock.expect(b"RX\r", b"RX\r");
        let radio = Radio::new(mock);
        let cancelled = AtomicBool::new(false);
        let policy = CommandPolicy::GatewayOff(&cancelled);

        let (radio, released) =
            execute_command(radio, Command::Action(cat::Action::Receive), policy).await;
        let hold = cat::TransmitHold::new(std::time::Duration::from_millis(1))?;
        let (radio, transmitted) =
            execute_command(radio, Command::Action(cat::Action::Transmit(hold)), policy).await;

        assert_eq!(
            (released?, transmitted?),
            (LoopAction::Continue, LoopAction::Continue)
        );
        radio.into_transport().assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn terminal_command_performs_no_radio_io() -> TestResult {
        let mock = MockTransport::new();
        let radio = Radio::new(mock);

        let (radio, action) =
            execute_command(radio, Command::Terminal, CommandPolicy::Direct).await;

        assert_eq!(action?, LoopAction::Continue);
        radio.into_transport().assert_complete();
        Ok(())
    }
}
