#![doc = include_str!("../README.md")]
#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::future::Future;
use std::io::IsTerminal as _;
use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, PoisonError};

use clap::error::ErrorKind;
use clap::{Parser, ValueEnum};
use cli_console::logging::LogOptions;
use cli_console::{
    Exit, Layout, Settings, Signal, Stream, UtcOffset, aprintln, configure, explain, finish,
};
use dstar_gateway_core::RoutingCallsign;
use kenwood_thd75::LinkDiagnosis;
use kenwood_thd75::radio::programming::DetachedMcpPageUpdate;
use kenwood_thd75::transport::EitherTransport;
use kenwood_thd75::types::{DvGatewayMode, FirmwareIdentity, PcOutputInterface};
use kenwood_thd75::{DstarGateway, FirmwareProfile, PersistentMmdvm, Radio};
use mmdvm::core::{ModemMode, ModemStatus};
use mmdvm::dstar::DstarModemConfig;

use crate::script::Script;

mod aprs_args;
mod aprs_mode;
mod backup;
mod cat_monitor;
mod channel;
mod check;
mod commands;
mod confirm;
mod help_text;
mod journal;
#[cfg(feature = "testing")]
mod mock_scenarios;
mod output;
#[cfg(test)]
mod process_tests;
mod profile;
#[cfg(test)]
mod programming_script;
mod script;
mod transport;
mod verbosity;

/// Lines that `last` can repeat unless `--history-lines` says otherwise.
const HISTORY_LINES: usize = 30;

/// First signal that a radio operation took. The exit code names it, whatever
/// the operation returned.
static ROUTED_SIGNAL: Mutex<Option<Signal>> = Mutex::new(None);

fn routed_signal() -> MutexGuard<'static, Option<Signal>> {
    ROUTED_SIGNAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the serial port of `--port` leads to.
#[derive(Clone, Copy, Debug, ValueEnum)]
enum PortInterface {
    /// The USB port of the radio.
    Usb,
    /// The paired radio.
    Bluetooth,
}

impl From<PortInterface> for PcOutputInterface {
    fn from(interface: PortInterface) -> Self {
        match interface {
            PortInterface::Usb => Self::Usb,
            PortInterface::Bluetooth => Self::Bluetooth,
        }
    }
}

/// Commands that work on files and open no radio.
#[derive(clap::Subcommand, Debug)]
enum Subcommand {
    /// Compare backups, find channels, or try a channel command on a backup.
    #[command(subcommand)]
    Backup(backup::Command),

    /// Show, compare and import the profiles of display and sound settings
    ///
    /// Actions: fields, list, journal,
    /// inspect NAME, compare NAME NAME,
    /// import NAME BACKUP [SETTING...] and diff NAME BACKUP.
    ///
    /// NAME is home, mobile, travel or emergency. import needs a profile that
    /// is empty and, without SETTING, takes all 16 settings.
    /// `help profile` tells what else works with a radio.
    #[command(verbatim_doc_comment)]
    Profile {
        /// Action with its values, such as `import travel saved.d75 beep`.
        #[arg(required = true, value_name = "ACTION")]
        operation: Vec<String>,
    },

    /// Test samples of the output against rules for screen readers.
    ///
    /// Exit code 0 says that every sample follows the eight tested rules.
    Check,
}

/// Controls a Kenwood TH-D75 from a terminal, in lines for a screen reader.
///
/// The program connects to the radio and asks for commands until `quit`.
#[derive(Parser, Debug)]
#[command(
    version,
    override_usage = "thd75-repl [OPTIONS] [COMMAND]...",
    disable_help_subcommand = true,
    subcommand_help_heading = "Commands for files, without a radio"
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each `bool` is an option of the command line"
)]
struct Cli {
    #[command(subcommand)]
    command_mode: Option<Subcommand>,

    /// Port of the radio, such as `/dev/cu.usbmodem101` or `COM5`.
    ///
    /// Without it the program takes the radio on USB, else the paired one.
    /// On macOS and Linux a Bluetooth address selects one paired radio,
    /// such as `--port 00-11-22-33-44-55`. On Windows name the port of a
    /// paired radio and add `--port-interface bluetooth`.
    #[arg(short, long, verbatim_doc_comment)]
    port: Option<String>,

    /// What the port is, if its name does not tell.
    ///
    /// Say it for a `COM` port and for a link to a port.
    #[arg(long, value_enum, requires = "port", value_name = "INTERFACE")]
    port_interface: Option<PortInterface>,

    /// Show model, firmware, Bluetooth and TNC of the radio, then end.
    ///
    /// Nothing is changed, and the first error ends it.
    #[arg(long, conflicts_with_all = ["script", "command", "exit_terminal_mode", "set_gateway_off"])]
    diagnose: bool,

    /// Speed of the USB port. Bluetooth has its own.
    #[arg(short, long, default_value = "115200")]
    baud: NonZeroU32,

    /// Put the time of day in UTC before every line, such as `[14:32:07]`.
    #[arg(short, long)]
    timestamps: bool,

    /// Put the local time before every line.
    ///
    /// Its offset from UTC is read once, at the start. If the system does
    /// not know it, the program prints a warning and shows UTC.
    #[arg(long, verbatim_doc_comment)]
    local_time: bool,

    /// Put the time at this offset from UTC before every line.
    ///
    /// Such as `+05:30`, `-08:00` or `+0530`.
    #[arg(long, allow_hyphen_values = true, value_name = "OFFSET")]
    utc_offset: Option<UtcOffset>,

    #[command(flatten)]
    log: LogOptions,

    /// Run the commands of a file, one in each line, then end.
    ///
    /// `-` is the standard input. Empty lines and lines that start with `#`
    /// are skipped. It goes on after a wrong command and after one that the
    /// radio refuses, and ends at `quit` or with the file.
    #[arg(long, value_name = "FILE", verbatim_doc_comment)]
    script: Option<std::path::PathBuf>,

    /// Use a scripted radio, for the tests of this program.
    #[cfg(feature = "testing")]
    #[arg(long, value_name = "SCENARIO")]
    mock_radio: Option<String>,

    /// Number of the latest lines that `last` can repeat; 0 for none.
    #[arg(long, default_value_t = HISTORY_LINES, value_name = "LINES")]
    history_lines: usize,

    /// Transmit without asking first.
    ///
    /// A script needs it for each command that asks: nobody can answer
    /// there. `help confirm` names them.
    #[arg(long, verbatim_doc_comment)]
    yes: bool,

    /// Wait until you turn DV Gateway off at the radio, then connect again.
    ///
    /// For a radio that is in DV Gateway mode (Menu 650) on this connection.
    #[arg(long)]
    exit_terminal_mode: bool,

    /// Turn DV Gateway (Menu 650) off, then end.
    ///
    /// It needs the connection that takes commands: USB while the radio is
    /// a modem over Bluetooth (Menu 985), and the other way round. The
    /// setting is written to the memory of the radio, which starts again.
    #[arg(long, verbatim_doc_comment)]
    set_gateway_off: bool,

    /// One command, such as `status` or `tune b 446.100`
    ///
    /// `help` lists them. Options come before the command. After it the
    /// prompt asks for the next one.
    #[arg(trailing_var_arg = true, verbatim_doc_comment)]
    command: Vec<String>,
}

impl Cli {
    /// Command to run after startup, as one line.
    fn startup_command(&self) -> Option<String> {
        (!self.command.is_empty()).then(|| self.command.join(" "))
    }

    /// The words after `help`, when that is all that the program has to do.
    fn help_words(&self) -> Option<Vec<&str>> {
        let mut words = self.command.iter().flat_map(|part| part.split_whitespace());
        let help = matches!(words.next(), Some(word) if is_help(word));
        (help && self.script.is_none()).then(|| words.collect())
    }

    /// Check what the option parser cannot, before anything is opened.
    fn validate(&self) -> Result<(), clap::Error> {
        let offline = matches!(
            self.command_mode,
            Some(Subcommand::Backup(_) | Subcommand::Profile { .. })
        );
        if offline
            && (self.script.is_some()
                || self.diagnose
                || self.exit_terminal_mode
                || self.set_gateway_off)
        {
            return Err(clap::Error::raw(
                ErrorKind::ArgumentConflict,
                "backup and profile work on files. Use them without --script, --diagnose, \
                 --exit-terminal-mode and --set-gateway-off.",
            ));
        }
        if let Some(command) = self.startup_command() {
            let _terminal = self
                .preflight(&command)
                .map_err(|error| clap::Error::raw(ErrorKind::ValueValidation, error))?;
        }
        Ok(())
    }

    /// Check a D-STAR command before the radio is opened, and return whether
    /// the command needs a persistent binary connection.
    fn preflight(&self, command: &str) -> Result<bool, DstarStartError> {
        let parts: Vec<_> = command.split_whitespace().collect();
        if !parts
            .first()
            .is_some_and(|word| word.eq_ignore_ascii_case("dstar"))
        {
            return Ok(false);
        }
        let _config = parse_dstar_command(&parts)?;
        if self.exit_terminal_mode || self.set_gateway_off {
            return Err(DstarStartError::ConflictingExit);
        }
        Ok(true)
    }
}

/// Open a serial or native Bluetooth connection
/// and return it alongside a fresh tokio runtime.
///
/// Discovery runs with the runtime's reactor active so serial descriptor
/// registration has a current Tokio I/O driver. The runtime is returned with
/// the connection so the caller keeps that driver alive.
fn open_real_transport(
    cli_port: Option<&str>,
    cli_baud: NonZeroU32,
    port_interface: Option<PcOutputInterface>,
) -> AppResult<(transport::OpenedTransport, tokio::runtime::Runtime)> {
    let rt = tokio::runtime::Runtime::new()?;
    let opened = {
        let _reactor = rt.enter();
        transport::discover_and_open(cli_port, cli_baud, port_interface)?
    };
    Ok((opened, rt))
}

fn main() -> Exit {
    // Help and usage errors follow the layout, too.
    configure(Settings {
        layout: Layout::Ascii,
        ..Settings::default()
    });
    let cli: Cli = match cli_console::parse() {
        Ok(cli) => cli,
        Err(exit) => return exit,
    };
    configure_process(&cli);
    if let Err(error) = cli.validate() {
        return explain(&error);
    }
    let exit = finish(run(&cli));
    let signal = *routed_signal();
    signal.map_or(exit, Exit::Signal)
}

/// Apply the options for messages and transmit confirmation to this process.
fn configure_process(cli: &Cli) {
    let mut unknown_offset = None;
    let timestamps = match cli.utc_offset {
        None if cli.local_time => Some(local_offset().unwrap_or_else(|error| {
            unknown_offset = Some(error);
            UtcOffset::UTC
        })),
        None if cli.timestamps => Some(UtcOffset::UTC),
        offset => offset,
    };
    configure(Settings {
        layout: Layout::Ascii,
        timestamps,
        history: cli.history_lines,
    });
    if let Some(error) = unknown_offset {
        aprintln!("{}", output::local_offset_unavailable(error));
    }
    if cli.yes {
        confirm::set_required(false);
    }
    // A prompt cannot be answered from a script or a pipe without taking the
    // next command for the answer.
    if cli.script.is_some() || !std::io::stdin().is_terminal() {
        confirm::set_script_mode(true);
    }
}

/// Offset of the local time from UTC at this moment.
fn local_offset() -> AppResult<UtcOffset> {
    let offset = time::UtcOffset::current_local_offset()?;
    Ok(UtcOffset::from_minutes(offset.whole_minutes())?)
}

fn run_offline(command: &Subcommand) -> AppResult<()> {
    match command {
        Subcommand::Backup(action) => action.run(),
        Subcommand::Profile { operation } => {
            let args = operation.iter().map(String::as_str).collect::<Vec<_>>();
            profile::offline(&args)
        }
        Subcommand::Check => {
            if check::run() {
                Ok(())
            } else {
                Err("some samples break a rule for screen readers".into())
            }
        }
    }
}

/// Read the commands of a script, or say which file cannot be read.
fn load_script(path: &std::path::Path) -> Result<Script, String> {
    Script::from_path(path)
        .map_err(|error| format!("Cannot read script {}: {error}", path.display()))
}

/// Whether a word asks for help.
fn is_help(word: &str) -> bool {
    word.eq_ignore_ascii_case("help") || word == "?"
}

/// Answer `help` with these words after it. Without a word it lists `commands`.
fn help(words: &[&str], commands: &str) -> AppResult<()> {
    match words {
        [] => aprintln!("{commands}"),
        [word, ..] if word.eq_ignore_ascii_case("all") => {
            for text in help_text::topics() {
                aprintln!("{text}");
                aprintln!();
            }
        }
        [word, ..] => {
            let text = help_text::topic(word)
                .ok_or_else(|| format!("no help about {word:?}. help lists the commands."))?;
            aprintln!("{text}");
        }
    }
    Ok(())
}

fn run(cli: &Cli) -> AppResult<()> {
    if let Some(command) = &cli.command_mode {
        return run_offline(command);
    }
    if let Some(words) = cli.help_words() {
        return help(&words, help_text::CAT_COMMANDS);
    }

    let initial_command = cli.startup_command();
    let script = cli.script.as_deref().map(load_script).transpose()?;
    let mut terminal_check = false;
    for command in initial_command
        .iter()
        .chain(script.iter().flat_map(Script::commands))
    {
        terminal_check |= cli.preflight(command)?;
    }

    // The log starts before the connection, so that it has all of its steps.
    let log = cli.log.start(env!("CARGO_PKG_NAME"));
    log.announce(Stream::Stdout);

    // A serial port registers itself with the runtime while it opens, so the
    // runtime comes first. Bluetooth on macOS has a process of its own.
    #[cfg(feature = "testing")]
    let (opened, rt) = if let Some(ref scenario) = cli.mock_radio {
        let mock = mock_scenarios::build(scenario).ok_or_else(|| {
            format!(
                "Unknown mock scenario: {scenario}. Known: {}.",
                mock_scenarios::NAMES.join(", ")
            )
        })?;
        let rt = tokio::runtime::Runtime::new()?;
        (
            transport::OpenedTransport {
                label: format!("mock:{scenario}"),
                transport: EitherTransport::Mock(mock),
                endpoint_interface: transport::EndpointInterface::Known(PcOutputInterface::Usb),
            },
            rt,
        )
    } else {
        open_real_transport(
            cli.port.as_deref(),
            cli.baud,
            cli.port_interface.map(PcOutputInterface::from),
        )?
    };
    #[cfg(not(feature = "testing"))]
    let (opened, rt) = open_real_transport(
        cli.port.as_deref(),
        cli.baud,
        cli.port_interface.map(PcOutputInterface::from),
    )?;

    let transport::OpenedTransport {
        label,
        transport,
        endpoint_interface,
    } = opened;
    tracing::debug!(label, ?endpoint_interface, "opened the port");

    if cli.diagnose {
        aprintln!("{}", output::port(&label));
        return rt.block_on(diagnose(transport, endpoint_interface));
    }
    if cli.set_gateway_off {
        aprintln!("{}", output::port(&label));
        let local = tokio::task::LocalSet::new();
        return local.block_on(&rt, run_set_gateway_off(transport));
    }

    let local = tokio::task::LocalSet::new();
    local.block_on(
        &rt,
        run_repl(
            transport,
            ReplOptions {
                label,
                endpoint_interface,
                initial_command,
                script,
                script_mode: cli.script.is_some(),
                terminal_check,
                exit_terminal_mode: cli.exit_terminal_mode,
            },
        ),
    )
}

async fn diagnose<T: kenwood_transport::Transport>(
    transport: T,
    interface: transport::EndpointInterface,
) -> AppResult<()> {
    use kenwood_thd75::radio::diagnostics::FirmwareCapabilities;
    let mut radio = Radio::new(transport);
    let result = radio.inspect_cat().await.map_err(Into::into);
    let closed = radio.disconnect().await.map_err(Into::into);
    let report = finish_with_cleanup(result, closed)?;
    let profile = FirmwareCapabilities::from_identity(&report.firmware).profile();
    let firmware = match profile {
        FirmwareProfile::StandardCat => "Kenwood",
        FirmwareProfile::AzimuthAutomation => "Azimuth",
        FirmwareProfile::Unknown => "not known to this program",
    };
    match interface {
        transport::EndpointInterface::Known(value) => aprintln!("Interface: {value}"),
        transport::EndpointInterface::UnspecifiedExplicitPort => {
            aprintln!("Interface: unknown, --port-interface can tell it");
        }
    }
    aprintln!("Model: {}", report.model);
    aprintln!("Type: {}", report.identity.model_code());
    aprintln!("Firmware: {} ({firmware})", report.firmware);
    let availability = |supported| {
        if supported {
            "available"
        } else {
            "not available"
        }
    };
    aprintln!(
        "Command GM: {}",
        availability(profile.supports_bare_gps_mode())
    );
    aprintln!(
        "Command GW: {}",
        availability(profile.supports_bare_gateway())
    );
    aprintln!("{}", output::bluetooth(report.bluetooth_enabled));
    aprintln!(
        "{}",
        output::tnc_mode_read(report.tnc.mode, report.tnc.data_band)
    );
    aprintln!("Port closed. Nothing was changed.");
    Ok(())
}

/// Read one line while the signal tasks go on.
async fn read_line_async(
    mut editor: rustyline::DefaultEditor,
    prompt: &'static str,
) -> Result<
    (
        rustyline::DefaultEditor,
        Result<Option<String>, rustyline::error::ReadlineError>,
    ),
    tokio::task::JoinError,
> {
    tokio::task::spawn_blocking(move || {
        let line = read_line_blocking(&mut editor, prompt);
        (editor, line)
    })
    .await
}

/// Read one line. `None` is the end of the input or Ctrl-C.
fn read_line_blocking(
    rl: &mut rustyline::DefaultEditor,
    prompt: &str,
) -> Result<Option<String>, rustyline::error::ReadlineError> {
    match rl.readline(prompt) {
        Ok(line) => Ok(Some(line)),
        Err(
            rustyline::error::ReadlineError::Interrupted | rustyline::error::ReadlineError::Eof,
        ) => Ok(None),
        Err(error) => Err(error),
    }
}

type AppResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Two errors: that of an operation, and that of what had to follow it.
#[derive(Debug)]
struct CleanupFailure {
    operation: Box<dyn std::error::Error + Send + Sync>,
    cleanup: Box<dyn std::error::Error + Send + Sync>,
}

impl std::fmt::Display for CleanupFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}; then another error followed: {}",
            self.operation, self.cleanup
        )
    }
}

impl std::error::Error for CleanupFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.operation.as_ref())
    }
}

fn finish_with_cleanup<T>(operation: AppResult<T>, cleanup: AppResult<()>) -> AppResult<T> {
    match (operation, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(operation), Err(cleanup)) => Err(Box::new(CleanupFailure { operation, cleanup })),
    }
}

/// Leave APRS mode if it is on, and close the connection.
async fn shutdown_state(state: ReplState) -> AppResult<()> {
    match state {
        ReplState::Cat(radio) | ReplState::Mmdvm(radio) => {
            radio.disconnect().await.map_err(Into::into)
        }
        ReplState::Aprs(station) => aprs_mode::shut_down(*station).await,
    }
}

/// What the connection carries.
enum ReplState {
    /// The commands of the radio (CAT).
    Cat(Box<Radio<EitherTransport>>),
    /// The D-STAR modem of the radio (MMDVM), which takes no commands. Its
    /// answer does not tell which mode Menu 650 selects.
    Mmdvm(Box<Radio<EitherTransport>>),
    /// The packets of APRS (KISS).
    Aprs(Box<aprs_mode::Station>),
}

/// Gives a signal to the operation that must not be cut off by it, such as a
/// write to the memory of the radio.
///
/// Without one, SIGTERM and SIGHUP end the program. Tokio catches a signal for
/// good once there was a listener, so the listeners live as long as the
/// session.
#[derive(Debug)]
struct ProcessSignalRouter {
    critical_slot: CriticalSignalSlot,
    interrupt_installed: std::sync::atomic::AtomicBool,
}

type CriticalSignalSlot = std::sync::Arc<Mutex<Option<SignalRoute>>>;

/// Where a signal goes while an operation runs.
#[derive(Debug)]
struct SignalRoute {
    sender: tokio::sync::mpsc::Sender<Signal>,
    /// For `monitor`: Ctrl-C goes here and ends only the listening. The other
    /// signals still arrive while the settings of the radio are put back.
    monitor_stop: Option<tokio::sync::mpsc::Sender<()>>,
}

/// Why an operation cannot go on, or not begin.
#[derive(Debug)]
enum SignalError {
    LockPoisoned,
    OperationActive,
    Install(std::io::Error),
    RouterStopped,
    /// The program was asked to end.
    Received(Signal),
}

impl std::fmt::Display for SignalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LockPoisoned => f.write_str("the list of running operations is damaged"),
            Self::OperationActive => f.write_str("another operation is still running"),
            Self::Install(error) => write!(f, "listening for Ctrl-C failed: {error}"),
            Self::RouterStopped => f.write_str("the listener for signals ended"),
            Self::Received(signal) => write!(f, "{signal} signal received"),
        }
    }
}

impl std::error::Error for SignalError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Install(error) => Some(error),
            Self::LockPoisoned
            | Self::OperationActive
            | Self::RouterStopped
            | Self::Received(_) => None,
        }
    }
}

impl ProcessSignalRouter {
    fn install() -> std::io::Result<Self> {
        let critical_slot = std::sync::Arc::new(Mutex::new(None));
        install_process_signal_task(critical_slot.clone())?;
        Ok(Self {
            critical_slot,
            interrupt_installed: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// A router that listens to no signal of the test process.
    #[cfg(test)]
    fn disconnected_for_test() -> Self {
        Self {
            critical_slot: std::sync::Arc::new(Mutex::new(None)),
            interrupt_installed: std::sync::atomic::AtomicBool::new(true),
        }
    }

    /// Hold back signals until the guard is finished.
    fn begin_critical(&self) -> Result<CriticalSignalGuard, SignalError> {
        self.begin_operation(None)
    }

    fn begin_operation(
        &self,
        monitor_stop: Option<tokio::sync::mpsc::Sender<()>>,
    ) -> Result<CriticalSignalGuard, SignalError> {
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        let mut slot = self
            .critical_slot
            .lock()
            .map_err(|_| SignalError::LockPoisoned)?;
        if slot.is_some() {
            return Err(SignalError::OperationActive);
        }
        *slot = Some(SignalRoute {
            sender: sender.clone(),
            monitor_stop,
        });
        drop(slot);

        if self
            .interrupt_installed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            && let Err(error) = install_process_interrupt_task(self.critical_slot.clone())
        {
            self.interrupt_installed.store(false, Ordering::Release);
            if let Ok(mut slot) = self.critical_slot.lock()
                && slot
                    .as_ref()
                    .is_some_and(|active| active.sender.same_channel(&sender))
            {
                drop(slot.take());
            }
            return Err(SignalError::Install(error));
        }
        Ok(CriticalSignalGuard {
            receiver,
            critical_slot: self.critical_slot.clone(),
            armed: true,
        })
    }
}

/// Receives the signals while one operation runs.
#[derive(Debug)]
struct CriticalSignalGuard {
    receiver: tokio::sync::mpsc::Receiver<Signal>,
    critical_slot: CriticalSignalSlot,
    armed: bool,
}

impl CriticalSignalGuard {
    /// End a command that may have used the programming mode of the radio.
    ///
    /// Its error is printed, and the session goes on. The session ends when the
    /// radio may still be in programming mode, after a signal, and when nothing
    /// can be printed.
    fn finish_programming(
        self,
        radio: &Radio<impl kenwood_transport::Transport>,
        result: AppResult<()>,
    ) -> AppResult<()> {
        let signal = self.finish().map_err(Into::into);
        if radio.cat_recovery_required() {
            aprintln!("Warning: The radio may still be in programming mode. The session ends.");
            let result = result.and(Err("look at the radio before you connect again".into()));
            return finish_with_cleanup(result, signal);
        }
        if signal.is_err() {
            return finish_with_cleanup(result, signal);
        }
        if let Err(error) = result {
            aprintln!("{}", output::error(error));
        }
        Ok(cli_console::check()?)
    }

    async fn recv(&mut self) -> Result<Signal, SignalError> {
        self.receiver.recv().await.ok_or(SignalError::RouterStopped)
    }

    /// Let signals end the program again. One that came meanwhile, also at the
    /// very end, is the error.
    fn finish(mut self) -> Result<(), SignalError> {
        self.unregister()?;
        self.armed = false;
        match self.receiver.try_recv() {
            Ok(signal) => Err(SignalError::Received(signal)),
            Err(
                tokio::sync::mpsc::error::TryRecvError::Empty
                | tokio::sync::mpsc::error::TryRecvError::Disconnected,
            ) => Ok(()),
        }
    }

    fn unregister(&self) -> Result<(), SignalError> {
        drop(
            self.critical_slot
                .lock()
                .map_err(|_| SignalError::LockPoisoned)?
                .take(),
        );
        Ok(())
    }
}

impl Drop for CriticalSignalGuard {
    fn drop(&mut self) {
        if self.armed {
            drop(self.unregister());
        }
    }
}

fn route_process_signal(signal: Signal, critical_slot: &CriticalSignalSlot) {
    let delivered = critical_slot
        .lock()
        .ok()
        .and_then(|slot| {
            slot.as_ref().map(|route| {
                if signal == Signal::Interrupt
                    && let Some(stop) = &route.monitor_stop
                {
                    let _stopped = stop.try_send(());
                    return true;
                }
                let delivered = matches!(
                    route.sender.try_send(signal),
                    Ok(()) | Err(tokio::sync::mpsc::error::TrySendError::Full(_))
                );
                if delivered {
                    let _first = *routed_signal().get_or_insert(signal);
                }
                delivered
            })
        })
        .unwrap_or(false);
    if delivered {
        return;
    }

    if signal != Signal::Interrupt {
        std::process::exit(Exit::Signal(signal).code().into());
    }
}

#[cfg(unix)]
fn install_process_signal_task(critical_slot: CriticalSignalSlot) -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    drop(tokio::spawn(async move {
        loop {
            let observed = tokio::select! {
                _ = terminate.recv() => Signal::Terminate,
                _ = hangup.recv() => Signal::Hangup,
            };
            route_process_signal(observed, &critical_slot);
        }
    }));
    Ok(())
}

#[cfg(windows)]
fn install_process_signal_task(critical_slot: CriticalSignalSlot) -> std::io::Result<()> {
    use tokio::signal::windows;

    let mut ctrl_close = windows::ctrl_close()?;
    let mut ctrl_logoff = windows::ctrl_logoff()?;
    let mut ctrl_shutdown = windows::ctrl_shutdown()?;
    drop(tokio::spawn(async move {
        loop {
            let observed = tokio::select! {
                _ = ctrl_close.recv() => Signal::Terminate,
                _ = ctrl_logoff.recv() => Signal::Hangup,
                _ = ctrl_shutdown.recv() => Signal::Terminate,
            };
            route_process_signal(observed, &critical_slot);
        }
    }));
    Ok(())
}

#[cfg(not(any(unix, windows)))]
const fn install_process_signal_task(_critical_slot: CriticalSignalSlot) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn install_process_interrupt_task(critical_slot: CriticalSignalSlot) -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut interrupt = signal(SignalKind::interrupt())?;
    drop(tokio::spawn(async move {
        loop {
            let _received = interrupt.recv().await;
            route_process_signal(Signal::Interrupt, &critical_slot);
        }
    }));
    Ok(())
}

#[cfg(windows)]
fn install_process_interrupt_task(critical_slot: CriticalSignalSlot) -> std::io::Result<()> {
    use tokio::signal::windows;

    let mut ctrl_c = windows::ctrl_c()?;
    let mut ctrl_break = windows::ctrl_break()?;
    drop(tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = ctrl_c.recv() => {}
                _ = ctrl_break.recv() => {}
            }
            route_process_signal(Signal::Interrupt, &critical_slot);
        }
    }));
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn install_process_interrupt_task(critical_slot: CriticalSignalSlot) -> std::io::Result<()> {
    drop(tokio::spawn(async move {
        loop {
            if let Err(error) = tokio::signal::ctrl_c().await {
                tracing::error!(%error, "process interrupt listener stopped");
                return;
            }
            route_process_signal(Signal::Interrupt, &critical_slot);
        }
    }));
    Ok(())
}

/// What a session starts with.
#[derive(Debug)]
struct ReplOptions {
    /// Path or address of the radio, for messages.
    label: String,
    endpoint_interface: transport::EndpointInterface,
    initial_command: Option<String>,
    script: Option<Script>,
    script_mode: bool,
    terminal_check: bool,
    exit_terminal_mode: bool,
}

/// Find out what the radio answers, then run commands until the end.
#[expect(
    clippy::cognitive_complexity,
    clippy::too_many_lines,
    reason = "each command can move the connection to another mode, so one loop holds it"
)]
async fn run_repl(transport: EitherTransport, options: ReplOptions) -> AppResult<()> {
    let mut editors = editors(&transport);
    let ReplOptions {
        label,
        endpoint_interface,
        initial_command,
        script,
        script_mode: in_script_mode,
        terminal_check,
        exit_terminal_mode,
    } = options;

    let mut radio = Radio::new(transport);

    // While the radio is monitored or in programming mode, a signal reaches
    // that operation. At other times SIGTERM and SIGHUP end the program.
    let process_signals = match ProcessSignalRouter::install() {
        Ok(signals) => signals,
        Err(error) => {
            return finish_with_cleanup(
                Err(error.into()),
                radio.disconnect().await.map_err(Into::into),
            );
        }
    };

    // Ask for the model first, which changes nothing. Only when that fails,
    // leave a packet mode. A radio that takes no commands even then may still
    // answer as a D-STAR modem, which is asked below on the same connection.
    let cat_ready = if terminal_check {
        // `dstar start` needs the modem, so nothing is sent to leave it. A
        // radio that takes commands here is on the wrong connection.
        if radio.identify().await.is_ok() {
            return finish_with_cleanup(
                Err(DstarStartError::RequiresTerminal.into()),
                radio.disconnect().await.map_err(Into::into),
            );
        }
        false
    } else {
        match radio.prepare_cat_or_retain_for_diagnosis().await {
            Ok(()) => true,
            Err(error) => {
                tracing::debug!(%error, "the radio takes no commands; asking for a modem");
                false
            }
        }
    };

    let cat_startup = if cat_ready {
        match radio.identify().await {
            Ok(info) => match radio.get_firmware_version().await {
                Ok(firmware) => Some((info, firmware)),
                Err(error) => {
                    tracing::debug!(%error, "no answer about the firmware; asking for a modem");
                    None
                }
            },
            Err(error) => {
                tracing::debug!(%error, "no second answer about the model; asking for a modem");
                None
            }
        }
    } else {
        None
    };

    let mut state = if let Some((info, firmware)) = cat_startup {
        if let Err(error) = radio.get_serial_information().await {
            return finish_with_cleanup(
                Err(error.into()),
                radio.disconnect().await.map_err(Into::into),
            );
        }
        aprintln!("{}", output::connected(info.model, &firmware, &label));
        ReplState::Cat(Box::new(radio))
    } else {
        match radio.probe_silent_link().await {
            LinkDiagnosis::MmdvmMode if exit_terminal_mode => {
                let RestoredCat {
                    radio,
                    identity,
                    firmware,
                } = guide_exit_terminal_mode(radio).await?;
                aprintln!("{}", output::connected(identity.model, &firmware, &label));
                ReplState::Cat(Box::new(radio))
            }
            LinkDiagnosis::MmdvmMode => {
                aprintln!("{}", output::connected_to_modem(&label));
                ReplState::Mmdvm(Box::new(radio))
            }
            diagnosis @ (LinkDiagnosis::ReconnectRequired | LinkDiagnosis::Unresponsive) => {
                return finish_with_cleanup(
                    Err(StartupFailure { label, diagnosis }.into()),
                    radio.disconnect().await.map_err(Into::into),
                );
            }
        }
    };
    if !in_script_mode {
        aprintln!("{}", output::start_hint(matches!(state, ReplState::Cat(_))));
    }

    let mut rl = Some(match rustyline::DefaultEditor::new() {
        Ok(editor) => editor,
        Err(error) => return finish_with_cleanup(Err(error.into()), shutdown_state(state).await),
    });
    let mut pending_command = initial_command;
    let mut script_commands: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    if let Some(s) = script {
        for cmd in s.into_commands() {
            script_commands.push_back(cmd);
        }
    }

    loop {
        // Nobody can follow a session whose output fails, so it ends here.
        if let Err(error) = cli_console::check() {
            return finish_with_cleanup(Err(error.into()), shutdown_state(state).await);
        }

        let prompt = match &state {
            ReplState::Cat(_) | ReplState::Mmdvm(_) => "d75> ",
            ReplState::Aprs(_) => "aprs> ",
        };

        // First the command of the command line, then the script. A session
        // without a script goes on at the prompt.
        let line = if let Some(cmd) = pending_command.take() {
            aprintln!("{prompt}{cmd}");
            Some(cmd)
        } else if let Some(cmd) = script_commands.pop_front() {
            aprintln!("{prompt}{cmd}");
            Some(cmd)
        } else if in_script_mode {
            None
        } else {
            let editor = rl.take().ok_or("the line editor was lost")?;
            let (editor, line) = match read_line_async(editor, prompt).await {
                Ok(result) => result,
                Err(error) => {
                    return finish_with_cleanup(Err(error.into()), shutdown_state(state).await);
                }
            };
            rl = Some(editor);
            match line {
                Ok(line) => line,
                Err(error) => {
                    return finish_with_cleanup(Err(error.into()), shutdown_state(state).await);
                }
            }
        };
        let Some(line) = line else {
            shutdown_state(state).await?;
            aprintln!("{}", output::goodbye());
            return Ok(());
        };

        let line = line.trim().to_owned();
        if line.is_empty() {
            continue;
        }
        if let Some(editor) = rl.as_mut() {
            drop(editor.add_history_entry(&line));
        }

        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(first_word) = parts.first() else {
            continue;
        };

        let cmd = first_word.to_lowercase();

        // These commands work in every mode.
        match cmd.as_str() {
            word if is_help(word) => {
                let commands = match &state {
                    ReplState::Cat(_) => help_text::CAT_COMMANDS,
                    ReplState::Mmdvm(_) => help_text::MMDVM_COMMANDS,
                    ReplState::Aprs(_) => help_text::APRS_COMMANDS,
                };
                if let Err(error) = help(parts.get(1..).unwrap_or(&[]), commands) {
                    aprintln!("{}", output::error(error));
                }
                continue;
            }
            "quit" | "exit" | "q" => {
                shutdown_state(state).await?;
                aprintln!("{}", output::goodbye());
                return Ok(());
            }
            "last" | "repeat" => {
                let count = if let Some(arg) = parts.get(1) {
                    if *arg == "all" {
                        // The replay ends with what the history holds.
                        usize::MAX
                    } else if let Ok(n) = arg.parse::<usize>() {
                        n
                    } else {
                        aprintln!(
                            "{}",
                            output::error(format_args!(
                                "invalid count {arg:?}. Use a number or \"all\"."
                            ))
                        );
                        continue;
                    }
                } else {
                    1
                };
                if cli_console::replay(count) == 0 {
                    aprintln!("There are no lines to repeat.");
                }
                continue;
            }
            "verbose" => {
                let new_value = match parts.get(1).map(|s| s.to_lowercase()).as_deref() {
                    Some("on" | "true" | "1") => true,
                    Some("off" | "false" | "0") => false,
                    Some(other) => {
                        aprintln!(
                            "{}",
                            output::error(format_args!(
                                "unknown verbose argument {other:?}. Use on or off."
                            ))
                        );
                        continue;
                    }
                    None => !verbosity::is_verbose(),
                };
                verbosity::set_verbose(new_value);
                aprintln!("Verbose output: {}", if new_value { "on" } else { "off" });
                continue;
            }
            "quiet" => {
                verbosity::set_verbose(false);
                aprintln!("Verbose output: off");
                continue;
            }
            "confirm" => {
                let new_value = match parts.get(1).map(|s| s.to_lowercase()).as_deref() {
                    Some("on" | "true" | "1") => true,
                    Some("off" | "false" | "0") => false,
                    Some(other) => {
                        aprintln!(
                            "{}",
                            output::error(format_args!(
                                "unknown confirm argument {other:?}. Use on or off."
                            ))
                        );
                        continue;
                    }
                    None => !confirm::is_required(),
                };
                confirm::set_required(new_value);
                aprintln!(
                    "Transmit confirmation: {}",
                    if new_value { "on" } else { "off" }
                );
                continue;
            }
            "check" => {
                // The report is the answer here. Only the `check` subcommand
                // turns the result into an exit code.
                let _passed = check::run();
                continue;
            }
            "dstar" => {
                let config = match parse_dstar_command(&parts) {
                    Ok(config) => config,
                    Err(error) => {
                        aprintln!("Error: {error}");
                        continue;
                    }
                };
                let ReplState::Mmdvm(radio) = state else {
                    aprintln!("Error: {}", DstarStartError::RequiresTerminal);
                    continue;
                };
                let radio = check_dstar_modem(*radio, config, &process_signals).await?;
                state = ReplState::Mmdvm(Box::new(radio));
                continue;
            }
            _ => {}
        }

        // Other commands would only wait for an answer that never comes.
        if matches!(&state, ReplState::Mmdvm(_)) {
            aprintln!(
                "{}",
                output::error(format_args!("{cmd} does not work in DV Gateway mode."))
            );
            aprintln!("Set Menu 650 to Off at the radio, then start the program again.");
            continue;
        }

        state = match state {
            ReplState::Cat(mut radio) => {
                match dispatch_cat(
                    &mut radio,
                    &cmd,
                    &parts,
                    endpoint_interface,
                    &process_signals,
                    &mut editors,
                )
                .await
                {
                    Ok(true) => {}
                    Ok(false) => aprintln!("{}", output::unknown_command(&cmd)),
                    Err(error) => {
                        return finish_with_cleanup(
                            Err(error),
                            shutdown_state(ReplState::Cat(radio)).await,
                        );
                    }
                }

                // The command has reported its failure. An answer that is
                // still on its way would be taken for that of the next one.
                if radio.cat_recovery_required() {
                    aprintln!("The radio did not finish an answer. Repairing the connection.");
                    if let Err(error) = radio.recover_cat().await {
                        aprintln!(
                            "{}",
                            output::error(format_args!("repairing the connection failed: {error}"))
                        );
                        let cleanup = radio.disconnect().await.map_err(Into::into);
                        return finish_with_cleanup(Err(error.into()), cleanup);
                    }
                    aprintln!("The connection works again.");
                }

                if cmd == "aprs" && parts.get(1).is_some_and(|s| *s == "start") {
                    match aprs_mode::start(*radio, parts.get(2..).unwrap_or(&[])).await {
                        Ok(next_state) => next_state,
                        Err(failure) => {
                            let (radio_back, error) = *failure;
                            aprintln!(
                                "{}",
                                output::error(format_args!("entering APRS mode: {error}"))
                            );
                            match radio_back {
                                Some(radio) => ReplState::Cat(Box::new(radio)),
                                None => return Err(error),
                            }
                        }
                    }
                } else {
                    ReplState::Cat(radio)
                }
            }

            ReplState::Mmdvm(radio) => ReplState::Mmdvm(radio),

            ReplState::Aprs(mut station) => {
                if cmd == "aprs" && parts.get(1).is_some_and(|s| *s == "stop") {
                    ReplState::Cat(Box::new(aprs_mode::stop(*station).await?))
                } else {
                    if let Err(error) = aprs_mode::run(&mut station, &cmd, &parts).await {
                        let cleanup = shutdown_state(ReplState::Aprs(station)).await;
                        return finish_with_cleanup(Err(error), cleanup);
                    }
                    ReplState::Aprs(station)
                }
            }
        };
    }
}

// ---------------------------------------------------------------------------
// CAT mode dispatch
// ---------------------------------------------------------------------------

/// What `tune`, `channel` and `profile` keep from one command to the next.
#[derive(Default)]
struct Editors {
    tuning: journal::Journal,
    channels: channel::Editor,
    profiles: profile::Editor,
}

/// The editors of a session. With a scripted radio they do not use the files of
/// the user.
fn editors(transport: &EitherTransport) -> Editors {
    #[cfg(feature = "testing")]
    if matches!(transport, EitherTransport::Mock(_)) {
        return Editors {
            tuning: journal::Journal::simulated(),
            channels: channel::Editor::simulated(),
            profiles: profile::Editor::simulated(),
        };
    }
    #[cfg(not(feature = "testing"))]
    let _ = transport;
    Editors::default()
}

/// Run a command of the radio, or return `false` if there is no such command.
///
/// An error ends the session. What only fails for the command is printed.
#[expect(
    clippy::cognitive_complexity,
    reason = "a table of all commands, with one line for most of them"
)]
async fn dispatch_cat(
    radio: &mut Radio<EitherTransport>,
    cmd: &str,
    parts: &[&str],
    interface: transport::EndpointInterface,
    signals: &ProcessSignalRouter,
    editors: &mut Editors,
) -> AppResult<bool> {
    let Editors {
        tuning,
        channels,
        profiles,
    } = editors;
    let args = parts.get(1..).unwrap_or(&[]);
    match cmd {
        "id" | "identify" => commands::identify(radio).await,
        "freq" | "frequency" => commands::frequency(radio, args).await,
        "mode" => commands::set_operating_mode(radio, args).await,
        "squelch" | "sq" => commands::squelch(radio, args).await,
        "power" | "pwr" => commands::set_power(radio, args).await,
        "tnc" => commands::tnc_mode(radio, args).await,
        "beaconmode" => commands::beacon_mode(radio, args).await?,
        "battery" | "bat" => commands::battery(radio).await,
        "lock" => commands::lock(),
        "dualband" | "dual" => commands::dual_band(radio, args).await,
        "bluetooth" | "bt" => commands::bluetooth(radio, args, interface).await?,
        "vox" => commands::vox(radio, args).await,
        "fm" => commands::fm_radio(radio, args).await,
        "attenuator" | "att" => commands::attenuator(radio, args).await,
        "step" => commands::step_size(radio, args).await,
        "up" => commands::step_up(radio, args).await,
        "down" => commands::step_down(radio, args).await,
        "channel" if !matches!(args, [slot] if slot.parse::<u16>().is_ok()) => {
            channels.run(radio, args, signals).await?;
        }
        "channel" | "ch" => commands::channel(radio, args).await,
        "channels" => commands::channels(radio, args).await,
        "profile" => profiles.run(radio, args, signals).await?,
        "tune"
            if matches!(args, [_, _, method] if method.eq_ignore_ascii_case("dv-mcp") || method.eq_ignore_ascii_case("direct"))
                || matches!(args, [action] if action.eq_ignore_ascii_case("restore")) =>
        {
            let guard = signals.begin_critical()?;
            commands::tune(radio, args, tuning).await;
            let completed = if radio.cat_recovery_required() {
                Err("look at the radio before you connect again. See help recovery".into())
            } else {
                Ok(())
            };
            finish_with_cleanup(completed, guard.finish().map_err(Into::into))?;
        }
        "tune" => commands::tune(radio, args, tuning).await,
        "recall" => commands::recall(radio, args).await,
        "meter" | "smeter" => commands::smeter(radio, args).await,
        "health" => cat_monitor::diagnostics(radio, args, signals).await?,
        "monitor" => cat_monitor::run(radio, args, signals).await?,
        "vfo" => commands::vfo(radio, args).await,
        "clock" | "time" => commands::clock(radio).await,
        "gps" => commands::gps(radio, args).await,
        "callsign" => commands::callsign(radio, args).await,
        "slot" => commands::callsign_slot(radio, args).await,
        "urcall" | "ur" => commands::urcall(radio, args).await,
        "status" => commands::status(radio).await,
        "band" => commands::band(radio, args).await,
        "ifout" | "usbout" => commands::ifout(radio, args).await,
        "aprs" => {
            // The caller starts APRS mode, because it takes the radio.
            if parts.get(1).is_none_or(|word| *word != "start") {
                aprintln!("Usage: {}", aprs_args::StartArgs::USAGE);
                aprintln!("help aprs tells more.");
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// ---------------------------------------------------------------------------
// End of DV Gateway mode
// ---------------------------------------------------------------------------

/// Wait until the user has set Menu 650 to Off, then open the same port again
/// and read model, firmware and serial number.
///
/// At the end of the input and after a failure it closes the connection.
async fn guide_exit_terminal_mode<T: kenwood_transport::Transport>(
    radio: Radio<T>,
) -> AppResult<RestoredCat<T>> {
    aprintln!("The radio is in DV Gateway mode and takes no commands here.");
    aprintln!("Set DV Gateway (Menu 650) to Off at the radio, then press Enter.");
    let response = match cli_console::check() {
        Ok(()) => read_guidance_response(&mut std::io::stdin().lock()).map_err(Into::into),
        Err(error) => Err(error.into()),
    };
    finish_terminal_exit(radio, response).await
}

/// A radio that takes commands again, and what it said about itself.
struct RestoredCat<T: kenwood_transport::Transport> {
    radio: Radio<T>,
    identity: kenwood_thd75::radio::RadioInfo,
    firmware: FirmwareIdentity,
}

/// The port is open, but no session can start on it.
#[derive(Debug)]
struct StartupFailure {
    label: String,
    diagnosis: LinkDiagnosis,
}

impl std::fmt::Display for StartupFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.label, self.diagnosis.guidance())
    }
}

impl std::error::Error for StartupFailure {}

/// Open the port again, if the user has answered.
async fn finish_terminal_exit<T: kenwood_transport::Transport>(
    mut radio: Radio<T>,
    response: AppResult<()>,
) -> AppResult<RestoredCat<T>> {
    if let Err(error) = response {
        return finish_with_cleanup(Err(error), radio.disconnect().await.map_err(Into::into));
    }
    aprintln!("Connecting again.");
    let reconnect: AppResult<_> = async {
        radio.reconnect().await?;
        let identity = radio.identify().await?;
        let firmware = radio.get_firmware_version().await?;
        let _serial = radio.get_serial_information().await?;
        Ok((identity, firmware))
    }
    .await;
    let (identity, firmware) = match reconnect {
        Ok(identity) => identity,
        Err(error) => {
            return finish_with_cleanup(Err(error), radio.disconnect().await.map_err(Into::into));
        }
    };
    Ok(RestoredCat {
        radio,
        identity,
        firmware,
    })
}

/// Wait for the Enter key: any line of up to 64 bytes.
fn read_guidance_response(reader: &mut impl std::io::BufRead) -> std::io::Result<()> {
    let mut line = String::new();
    let mut bounded = std::io::Read::take(reader, 65);
    if std::io::BufRead::read_line(&mut bounded, &mut line)? == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "the input ended before the Enter key; the connection was closed",
        ));
    }
    if line.len() > 64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the answer has more than 64 bytes; the connection was closed",
        ));
    }
    Ok(())
}

/// Do what `--set-gateway-off` asks: write Off to Menu 650, unless it is off.
///
/// After the write the radio starts again, and this connection ends.
async fn run_set_gateway_off<T: kenwood_transport::Transport>(transport: T) -> AppResult<()> {
    // Not `Radio::connect_with_tnc_exit`: when the radio does not answer at
    // once, that turns the TNC off.
    let mut radio = Radio::new(transport);
    let target = match inspect_gateway_target(&mut radio).await {
        Ok(target) => target,
        Err(error) => {
            let cleanup = radio.disconnect().await.map_err(Into::into);
            return finish_with_cleanup(Err(error), cleanup);
        }
    };
    let GatewayTarget { firmware, mode } = target;
    aprintln!("Radio: TH-D75, firmware {firmware}.");
    if let Some(gateway) = mode {
        aprintln!("DV Gateway (Menu 650): {gateway}.");
        if gateway == DvGatewayMode::Off {
            radio.disconnect().await?;
            aprintln!("Nothing was written.");
            return Ok(());
        }
    }

    aprintln!("Setting DV Gateway to Off in the memory of the radio.");
    let process_signals = match ProcessSignalRouter::install() {
        Ok(signals) => signals,
        Err(error) => {
            let cleanup = radio.disconnect().await.map_err(Into::into);
            return finish_with_cleanup(Err(error.into()), cleanup);
        }
    };
    let mut critical_signals = match process_signals.begin_critical() {
        Ok(signals) => signals,
        Err(error) => {
            let cleanup = radio.disconnect().await.map_err(Into::into);
            return finish_with_cleanup(Err(error.into()), cleanup);
        }
    };
    let operation = clear_gateway_mode_with_interrupt(&mut radio, critical_signals.recv()).await;
    let late_signal = critical_signals.finish().err();

    match operation {
        InterruptibleMcpOperation::Completed(Ok(update)) if late_signal.is_none() => {
            finish_gateway_clear(radio, update).await
        }
        InterruptibleMcpOperation::Completed(Ok(update)) => {
            let signal = late_signal.ok_or(SignalError::RouterStopped)?;
            let cleanup = finish_gateway_clear(radio, update).await;
            finish_with_cleanup(Err(signal.into()), cleanup)
        }
        InterruptibleMcpOperation::Completed(Err(error)) => {
            gateway_clear_failure(radio, error, late_signal).await
        }
        InterruptibleMcpOperation::Interrupted { signal, completion } => match completion {
            Ok(update) => {
                let signal = signal.map_or_else(|error| error, SignalError::Received);
                let cleanup = finish_gateway_clear(radio, update).await;
                finish_with_cleanup(Err(signal.into()), cleanup)
            }
            Err(error) => {
                let interruption = signal.map_or_else(|error| error, SignalError::Received);
                gateway_clear_failure(radio, error, Some(interruption)).await
            }
        },
    }
}

#[derive(Debug)]
struct GatewayTarget {
    firmware: FirmwareIdentity,
    mode: Option<DvGatewayMode>,
}

/// Check the radio, and read Menu 650 if its firmware has a command for it.
async fn inspect_gateway_target<T: kenwood_transport::Transport>(
    radio: &mut Radio<T>,
) -> AppResult<GatewayTarget> {
    radio.verify_mcp_schema_target().await?;
    let firmware = match radio.cached_firmware_version() {
        Some(firmware) => firmware.clone(),
        None => radio.get_firmware_version().await?,
    };
    let _serial = radio.get_serial_information().await?;
    let mode = if FirmwareProfile::from_identity(&firmware).supports_bare_gateway() {
        Some(radio.read_gateway().await?)
    } else {
        None
    };
    Ok(GatewayTarget { firmware, mode })
}

async fn finish_gateway_clear<T: kenwood_transport::Transport>(
    radio: Radio<T>,
    update: DetachedMcpPageUpdate,
) -> AppResult<()> {
    match update {
        DetachedMcpPageUpdate::UnchangedCatReady => {
            radio.disconnect().await?;
            aprintln!("DV Gateway was off already. Nothing was written.");
        }
        DetachedMcpPageUpdate::ChangedRadioRebooting => {
            radio.disconnect().await?;
            aprintln!("DV Gateway is off now. The radio starts again.");
        }
    }
    Ok(())
}

async fn gateway_clear_failure<T: kenwood_transport::Transport>(
    radio: Radio<T>,
    error: kenwood_thd75::Error,
    interruption: Option<SignalError>,
) -> AppResult<()> {
    let requires_recovery = error.requires_recovery() || radio.cat_recovery_required();
    let close_error = radio.disconnect().await.err();
    Err(Box::new(GatewayClearFailure {
        operation: error,
        close_error,
        interruption,
        requires_recovery,
    }))
}

#[derive(Debug)]
struct GatewayClearFailure {
    operation: kenwood_thd75::Error,
    close_error: Option<kenwood_thd75::Error>,
    interruption: Option<SignalError>,
    requires_recovery: bool,
}

impl std::fmt::Display for GatewayClearFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(signal) = &self.interruption {
            write!(f, "{signal}; ")?;
        }
        write!(f, "setting Menu 650 to Off failed: {}.", self.operation)?;
        if let Some(error) = &self.close_error {
            write!(f, " Closing the connection failed, too: {error}.")?;
        }
        if self.requires_recovery {
            f.write_str(" The radio may still wait in programming mode: turn it off and on.")?;
        }
        Ok(())
    }
}

impl std::error::Error for GatewayClearFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.operation)
    }
}

/// Result of a write that a signal does not stop halfway: with a signal, the
/// write still ran to its end.
#[derive(Debug)]
enum InterruptibleMcpOperation {
    Completed(Result<DetachedMcpPageUpdate, kenwood_thd75::Error>),
    Interrupted {
        signal: Result<Signal, SignalError>,
        completion: Result<DetachedMcpPageUpdate, kenwood_thd75::Error>,
    },
}

/// Write Off to Menu 650, unless it is off, and notice a signal meanwhile.
async fn clear_gateway_mode_with_interrupt<T: kenwood_transport::Transport, I>(
    radio: &mut Radio<T>,
    interrupt: I,
) -> InterruptibleMcpOperation
where
    I: Future<Output = Result<Signal, SignalError>>,
{
    let operation = radio.disable_dv_gateway_detached_unverified();
    tokio::pin!(operation);
    tokio::pin!(interrupt);
    tokio::select! {
        biased;
        result = &mut operation => InterruptibleMcpOperation::Completed(result),
        signal = &mut interrupt => {
            // Stopping here would leave the radio in programming mode.
            let completion = operation.await;
            InterruptibleMcpOperation::Interrupted { signal, completion }
        },
    }
}

/// Read the callsign of `dstar start`, without a radio.
fn parse_dstar_start(args: &[&str]) -> Result<DstarModemConfig, DstarStartError> {
    let Some(raw_callsign) = args.first() else {
        return Err(DstarStartError::Usage);
    };
    if args.len() > 2 {
        return Err(DstarStartError::Usage);
    }

    let callsign = raw_callsign.to_ascii_uppercase();
    let modem_config = DstarModemConfig::new(&callsign).map_err(DstarStartError::Identity)?;
    let _routing =
        RoutingCallsign::try_from(modem_config.callsign()).map_err(DstarStartError::Routing)?;
    if args.len() == 2 {
        return Err(DstarStartError::ReflectorUnsupported);
    }
    Ok(modem_config)
}

/// Read a `dstar` command, at the prompt or before the radio is opened.
fn parse_dstar_command(parts: &[&str]) -> Result<DstarModemConfig, DstarStartError> {
    match parts {
        [_, action, args @ ..] if action.eq_ignore_ascii_case("start") => parse_dstar_start(args),
        _ => Err(DstarStartError::Usage),
    }
}

#[derive(Debug)]
enum DstarStartError {
    Usage,
    Identity(mmdvm::dstar::DstarConfigError),
    Routing(dstar_gateway_core::TypeError),
    ReflectorUnsupported,
    RequiresTerminal,
    ConflictingExit,
}

impl std::fmt::Display for DstarStartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage => f.write_str("usage: dstar start <callsign>"),
            Self::Identity(error) => write!(f, "invalid callsign: {error}"),
            Self::Routing(error) => write!(f, "invalid callsign: {error}"),
            Self::ReflectorUnsupported => f.write_str(
                "dstar start cannot link a reflector; it only checks the modem. \
                 Enter it without the reflector",
            ),
            Self::RequiresTerminal => f.write_str(
                "dstar start needs a radio that is in DV Gateway mode on this connection. \
                 See help dstar",
            ),
            Self::ConflictingExit => f.write_str(
                "dstar start needs DV Gateway mode, which --exit-terminal-mode and \
                 --set-gateway-off end",
            ),
        }
    }
}

impl std::error::Error for DstarStartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Identity(error) => Some(error),
            Self::Routing(error) => Some(error),
            Self::Usage
            | Self::ReflectorUnsupported
            | Self::RequiresTerminal
            | Self::ConflictingExit => None,
        }
    }
}

/// Ask for the status until it can only be newer than the change of the mode.
///
/// The first answer may still be one from before it.
async fn confirm_dstar_mode(
    gateway: &mut DstarGateway<EitherTransport, PersistentMmdvm>,
) -> AppResult<ModemStatus> {
    let _initial = gateway.poll_status().await?;
    let status = gateway.poll_status().await?;
    if status.mode != ModemMode::Dstar {
        return Err(format!(
            "the modem is in mode {} and not in mode D-STAR",
            status.mode
        )
        .into());
    }
    Ok(status)
}

/// Check the modem and stop it again. After a failure the connection is closed.
///
/// A signal ends the program only when the modem has stopped.
async fn check_dstar_modem(
    radio: Radio<EitherTransport>,
    config: DstarModemConfig,
    signals: &ProcessSignalRouter,
) -> AppResult<Radio<EitherTransport>> {
    let critical = match signals.begin_critical() {
        Ok(guard) => guard,
        Err(error) => {
            return finish_with_cleanup(
                Err(error.into()),
                radio.disconnect().await.map_err(Into::into),
            );
        }
    };
    let (radio, operation) = match DstarGateway::start_gateway_mode(radio, config).await {
        Err(failure) => {
            let (radio, error) = *failure;
            (radio, Err(error.into()))
        }
        Ok(mut gateway) => {
            let status = confirm_dstar_mode(&mut gateway).await;
            match gateway.stop().await {
                Ok(completed) => {
                    let (radio, summary) = completed.into_parts();
                    let stopped = match summary.dropped_frames() {
                        Some(0) => Ok(()),
                        Some(count) => Err(format!("the modem lost {count} frames").into()),
                        None => Err("the modem did not say whether it lost frames".into()),
                    };
                    (Some(radio), finish_with_cleanup(status, stopped))
                }
                Err(error) => (None, finish_with_cleanup(status, Err(error.into()))),
            }
        }
    };
    let result = finish_with_cleanup(operation, critical.finish().map_err(Into::into));
    match result {
        Ok(status) => {
            let radio = radio.ok_or("the connection was lost at the end")?;
            aprintln!(
                "The D-STAR modem works. Mode: {}. Transmitting: {}. Free slots: {}.",
                status.mode,
                if status.flags.tx() { "yes" } else { "no" },
                status.dstar_space
            );
            aprintln!("The check is over. The radio stays in DV Gateway mode.");
            Ok(radio)
        }
        Err(error) => {
            let cleanup = match radio {
                Some(radio) => radio.disconnect().await.map_err(Into::into),
                None => Ok(()),
            };
            finish_with_cleanup(Err(error), cleanup)
        }
    }
}

#[cfg(test)]
mod dstar_start_tests {
    use super::parse_dstar_start;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn startup_validates_the_modem_identity_and_leaves_the_echo_off() -> TestResult {
        let config = parse_dstar_start(&["n0call"])?;
        assert_eq!(config, super::DstarModemConfig::new("N0CALL")?);
        for reflector in ["ref030c", "b:ref030c"] {
            assert!(
                matches!(
                    parse_dstar_start(&["n0call", reflector]),
                    Err(super::DstarStartError::ReflectorUnsupported)
                ),
                "a reflector would change the requested check"
            );
        }
        Ok(())
    }

    #[test]
    fn startup_rejects_invalid_identity_before_preparing_the_radio() {
        for callsign in [
            "",
            "        ",
            "N0,CALL",
            "N0\x0DCALL",
            "N0\nCALL",
            "NØCALL",
            "N0CALL   ",
        ] {
            assert!(
                parse_dstar_start(&[callsign]).is_err(),
                "invalid station identity accepted: {callsign:?}"
            );
        }
    }

    #[test]
    fn startup_rejects_bad_arguments_and_reflector() {
        for arguments in [
            &[][..],
            &["N0CALL", "REF030C", "extra"][..],
            &["N0CALL", "REF030?"][..],
        ] {
            assert!(
                parse_dstar_start(arguments).is_err(),
                "invalid startup arguments accepted: {arguments:?}"
            );
        }
    }

    #[test]
    fn identity_error_retains_the_typed_validation_failure() -> TestResult {
        let error = parse_dstar_start(&["N0\x0DCALL"])
            .err()
            .ok_or("control byte must fail identity validation")?;
        assert!(
            matches!(
                error,
                super::DstarStartError::Identity(mmdvm::dstar::DstarConfigError::InvalidByte {
                    byte: 13,
                    ..
                })
            ),
            "{error:?}"
        );
        Ok(())
    }
}

#[cfg(test)]
mod gateway_off_tests {
    use super::{
        InterruptibleMcpOperation, ProcessSignalRouter, Signal, clear_gateway_mode_with_interrupt,
        route_process_signal, routed_signal, run_set_gateway_off,
    };

    /// Wire pins for Menu 650 scripts below. Production offsets
    /// are registry-pinned inside `kenwood-thd75::radio::terminal_mode`.
    /// Page containing Menu 650.
    const GATEWAY_MODE_PAGE: u16 = 0x1C;
    /// Byte index of the gateway mode value within its page.
    const GATEWAY_MODE_BYTE: usize = 0xA0;
    use kenwood_thd75::Radio;
    use kenwood_thd75::protocol::programming;
    use kenwood_thd75::transport::EitherTransport;
    use kenwood_transport::MockTransport;

    type TestResult = super::AppResult<()>;
    static SIGNAL_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[derive(Debug)]
    struct RecordedMock {
        inner: MockTransport,
        writes: std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    }

    impl kenwood_transport::Transport for RecordedMock {
        async fn write(&mut self, bytes: &[u8]) -> Result<(), kenwood_transport::TransportError> {
            self.writes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(bytes.to_vec());
            self.inner.write(bytes).await
        }

        async fn read(
            &mut self,
            buffer: &mut [u8],
        ) -> Result<usize, kenwood_transport::TransportError> {
            self.inner.read(buffer).await
        }

        async fn close(&mut self) -> Result<(), kenwood_transport::TransportError> {
            self.inner.assert_complete();
            self.inner.close().await
        }
    }

    fn page_response(page: u16, data: &[u8; programming::PAGE_SIZE]) -> Vec<u8> {
        let [page_hi, page_lo] = page.to_be_bytes();
        let mut response = Vec::with_capacity(programming::W_RESPONSE_SIZE);
        response.extend_from_slice(&[b'W', page_hi, page_lo, 0, 0]);
        response.extend_from_slice(data);
        response
    }

    #[tokio::test]
    async fn monitor_interrupt_returns_to_prompt_but_termination_requests_exit() -> TestResult {
        let _test_lock = SIGNAL_TEST_LOCK.lock().await;
        *routed_signal() = None;
        let signals = ProcessSignalRouter::disconnected_for_test();
        let (stop, mut interruptions) = tokio::sync::mpsc::channel(1);
        let guard = signals.begin_operation(Some(stop))?;
        route_process_signal(Signal::Interrupt, &signals.critical_slot);
        assert_eq!(interruptions.try_recv(), Ok(()));
        assert_eq!(*routed_signal(), None, "an interrupted monitor goes on");
        route_process_signal(Signal::Terminate, &signals.critical_slot);
        let finished = guard.finish();
        let routed = routed_signal().take();
        assert!(
            matches!(
                finished,
                Err(super::SignalError::Received(Signal::Terminate))
            ),
            "{finished:?}"
        );
        assert_eq!(routed, Some(Signal::Terminate), "the exit code names it");
        Ok(())
    }

    #[tokio::test]
    async fn critical_signal_guard_detects_a_signal_racing_with_finish() -> TestResult {
        let _test_lock = SIGNAL_TEST_LOCK.lock().await;
        *routed_signal() = None;
        let signals = ProcessSignalRouter::disconnected_for_test();
        let guard = signals.begin_critical()?;
        route_process_signal(Signal::Interrupt, &signals.critical_slot);
        let finish_error = guard
            .finish()
            .err()
            .ok_or("queued critical signal was lost during guard finish")?;
        let routed = routed_signal().take();
        assert_eq!(
            finish_error.to_string(),
            "interrupt signal received",
            "the failure names the signal"
        );
        assert_eq!(routed, Some(Signal::Interrupt), "the exit code names it");
        Ok(())
    }

    #[tokio::test]
    async fn repeated_critical_signals_coalesce_and_retain_the_first_exit_status() -> TestResult {
        let _test_lock = SIGNAL_TEST_LOCK.lock().await;
        *routed_signal() = None;
        let signals = ProcessSignalRouter::disconnected_for_test();
        let guard = signals.begin_critical()?;
        route_process_signal(Signal::Interrupt, &signals.critical_slot);
        for _ in 0..1024 {
            route_process_signal(Signal::Terminate, &signals.critical_slot);
        }
        assert_eq!(
            guard.receiver.len(),
            1,
            "repeated signals must use bounded storage"
        );
        let finish = guard.finish();
        let routed = routed_signal().take();
        assert!(
            matches!(finish, Err(super::SignalError::Received(Signal::Interrupt))),
            "{finish:?}"
        );
        assert_eq!(
            routed,
            Some(Signal::Interrupt),
            "later signals must not overwrite the first one"
        );
        Ok(())
    }

    #[tokio::test]
    async fn refuses_wrong_model_before_firmware_query() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D74\x0D");

        let result = run_set_gateway_off(EitherTransport::Mock(mock)).await;
        let error = match result {
            Ok(()) => return Err("wrong-model gateway write unexpectedly succeeded".into()),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(
            message.contains("expected exact TH-D75") && message.contains("TH-D74"),
            "wrong-model refusal lost its safety context: {message}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn refuses_wrong_firmware_before_gateway_query() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"FV\x0D", b"FV 1.04\x0D");

        let result = run_set_gateway_off(EitherTransport::Mock(mock)).await;
        let error = match result {
            Ok(()) => return Err("wrong-firmware gateway write unexpectedly succeeded".into()),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(
            message.contains("vendor firmware 1.03")
                && message.contains("1.03.000")
                && message.contains("1.04"),
            "wrong-firmware refusal lost its safety context: {message}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn already_off_disconnects_without_memory_write() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"FV\x0D", b"FV 1.03\x0D");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"GW\x0D", b"GW 0\x0D");

        run_set_gateway_off(EitherTransport::Mock(mock)).await?;
        Ok(())
    }

    #[tokio::test]
    async fn active_gateway_is_cleared_with_verified_memory_write() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"FV\x0D", b"FV 1.03.000\x0D");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"GW\x0D", b"GW 1\x0D");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let mut original = [0x5A; programming::PAGE_SIZE];
        original[GATEWAY_MODE_BYTE] = 1;
        let read_command =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        let original_response = page_response(GATEWAY_MODE_PAGE, &original);
        mock.expect(&read_command, &original_response);
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let mut modified = original;
        modified[GATEWAY_MODE_BYTE] = 0;
        let write_command = programming::build_write_command(
            programming::WritableMcpPage::new(GATEWAY_MODE_PAGE)?,
            &modified,
        );
        mock.expect(&write_command, &[programming::ACK]);
        let modified_response = page_response(GATEWAY_MODE_PAGE, &modified);
        mock.expect(&read_command, &modified_response);
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);

        let writes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        run_set_gateway_off(RecordedMock {
            inner: mock,
            writes: writes.clone(),
        })
        .await?;
        let observed = writes.lock().map_err(|_| "write record lock poisoned")?;
        assert!(
            observed.contains(&write_command),
            "the page was not written"
        );
        assert_eq!(
            observed.last().map(Vec::as_slice),
            Some(&[programming::EXIT][..]),
            "the successful operation must complete its binary exit"
        );
        drop(observed);
        Ok(())
    }

    #[tokio::test]
    async fn azimuth_already_off_uses_mcp_read_without_gw_or_page_write() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"FV\x0D", b"FV 1.03.AZM\x0D");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let mut original = [0x5A; programming::PAGE_SIZE];
        original[GATEWAY_MODE_BYTE] = 0;
        let read_command =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(&read_command, page_response(GATEWAY_MODE_PAGE, &original));
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // The script has no page write and no GW, so either would fail.
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");

        run_set_gateway_off(EitherTransport::Mock(mock)).await?;
        Ok(())
    }

    #[tokio::test]
    async fn azimuth_active_gateway_is_cleared_without_gw_query() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\x0D", b"ID TH-D75\x0D");
        mock.expect(b"FV\x0D", b"FV 1.03.AZM\x0D");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let mut original = [0x5A; programming::PAGE_SIZE];
        original[GATEWAY_MODE_BYTE] = 1;
        let read_command =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(&read_command, page_response(GATEWAY_MODE_PAGE, &original));
        mock.expect(&[programming::ACK], &[programming::ACK]);

        let mut modified = original;
        modified[GATEWAY_MODE_BYTE] = 0;
        let write_command = programming::build_write_command(
            programming::WritableMcpPage::new(GATEWAY_MODE_PAGE)?,
            &modified,
        );
        mock.expect(&write_command, &[programming::ACK]);
        mock.expect(&read_command, page_response(GATEWAY_MODE_PAGE, &modified));
        mock.expect(&[programming::ACK], &[programming::ACK]);
        mock.expect(&[programming::EXIT], &[programming::ACK]);

        run_set_gateway_off(EitherTransport::Mock(mock)).await?;
        Ok(())
    }

    #[tokio::test]
    async fn interrupted_gateway_write_reports_ambiguous_partial_progress() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let mut original = [0x5A; programming::PAGE_SIZE];
        original[GATEWAY_MODE_BYTE] = 1;
        let read_command =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect(&read_command, page_response(GATEWAY_MODE_PAGE, &original));
        mock.expect(&[programming::ACK], &[programming::ACK]);

        // The page is written, and the interrupt comes while it is read back.
        let mut modified = original;
        modified[GATEWAY_MODE_BYTE] = 0;
        let write_command = programming::build_write_command(
            programming::WritableMcpPage::new(GATEWAY_MODE_PAGE)?,
            &modified,
        );
        mock.expect(&write_command, &[programming::ACK]);
        mock.expect_hang(&read_command);

        let mut radio = Radio::new(EitherTransport::Mock(mock));
        let interrupt = async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            Ok(Signal::Interrupt)
        };
        let InterruptibleMcpOperation::Interrupted {
            signal: Ok(Signal::Interrupt),
            completion: Err(error),
        } = clear_gateway_mode_with_interrupt(&mut radio, interrupt).await
        else {
            return Err("interrupted gateway write lost its signal or failure outcome".into());
        };
        assert!(
            error.requires_recovery()
                && error.to_string().contains("possibly written pages: [")
                && error.to_string().contains("verified pages: []")
                && error.to_string().contains("wire boundary is ambiguous"),
            "interruption outcome lost partial-write or ambiguous-boundary state: {error}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn interrupted_gateway_read_with_unproved_boundary_requires_recovery() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let read_command =
            programming::build_read_command(programming::McpPage::new(GATEWAY_MODE_PAGE)?);
        mock.expect_hang(&read_command);

        let mut radio = Radio::new(EitherTransport::Mock(mock));
        let interrupt = async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            Ok(Signal::Interrupt)
        };
        let InterruptibleMcpOperation::Interrupted {
            signal: Ok(Signal::Interrupt),
            completion: Err(error),
        } = clear_gateway_mode_with_interrupt(&mut radio, interrupt).await
        else {
            return Err("interrupted terminal read lost its signal or failure outcome".into());
        };
        assert!(
            error.requires_recovery()
                && error.to_string().contains("possibly written pages: []")
                && error.to_string().contains("wire boundary is ambiguous"),
            "unproved-boundary outcome was incomplete: {error}"
        );
        Ok(())
    }
}
