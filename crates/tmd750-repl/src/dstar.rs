//! `dstar start` and `dstar probe`: the radio as a D-STAR modem.
//!
//! [`request`] reads the words of the command line and [`typed`] what is typed
//! during a run, and [`session`] works with the radio and the reflector. This
//! module finds the radio, prints the lines, and takes the wish to end.

use std::error::Error;
use std::fmt;
use std::io;
use std::mem;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use cli_console::{aeprintln, aprintln};
use kenwood_tmd750::TmD750;
use kenwood_tmd750::tm_d750::{FindError, SessionStep, StopHandle};
use kenwood_tmd750::transport::{Interface, SerialCandidate, discover_serial};
use kenwood_transport::bluetooth::BluetoothAddress;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::capture::{CaptureKind, create_directory};
use crate::{AppResult, CommandError};
use request::Task;
use typed::LinkChange;

mod request;
mod session;
#[cfg(test)]
mod tests;
mod typed;

pub(crate) use request::{Request, arguments, parse};

/// Where the radio takes its commands during a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Commands<'a> {
    /// At the USB port with this name, or at the one that [`TmD750::find`]
    /// chooses.
    Usb(Option<&'a str>),
    /// Over Bluetooth: the paired radio with this address, or the only one.
    Bluetooth(Option<&'a BluetoothAddress>),
}

/// Run a command. The radio takes its commands at `commands`, and one of its
/// USB ports becomes the modem.
pub(crate) async fn run(request: &Request, commands: Commands<'_>) -> AppResult<()> {
    let found = match commands {
        Commands::Usb(None) => TmD750::find(),
        Commands::Usb(Some(port)) => TmD750::at(port),
        Commands::Bluetooth(None) => {
            aprintln!("Looking for the paired radio.");
            TmD750::bluetooth().await
        }
        Commands::Bluetooth(Some(address)) => TmD750::bluetooth_at(address.clone()),
    };
    let mut radio = found.map_err(|error| CommandError(describe(&error)))?;
    check_ports(radio.endpoint().interface(), &discover_serial()?)?;
    radio.stop_when(end_signal()?);
    let directory = create_directory(CaptureKind::Dstar, request.output.as_deref())?;

    let (printer, printing) = Printer::start()?;
    let over_bluetooth = if radio.endpoint().uses_bluetooth() {
        " over Bluetooth"
    } else {
        ""
    };
    printer.print(format!(
        "The radio takes commands{over_bluetooth} at {}. Its backups go to {}.",
        radio.endpoint(),
        directory.display()
    ));
    radio.on_progress(printer.steps());

    let tell = |line: &dyn fmt::Display| printer.print(line.to_string());
    let stop = radio.stop_handle();
    let result = match &request.task {
        Task::Start { station, reflector } => {
            let (changes, typed) = unbounded_channel();
            read_typed(stop, Some(changes))?;
            let (station, reflector) = (station.clone(), reflector.as_ref());
            session::start(&mut radio, station, reflector, &directory, typed, &tell).await
        }
        Task::Probe => {
            read_typed(stop, None)?;
            session::probe(&mut radio, &directory, &tell).await
        }
    };
    printer.finish();
    let _ended = printing.join();
    Ok(result?)
}

/// Check that `ports` has a USB port of a radio that can become the modem while
/// the commands go to `commands`. Nothing is opened for this.
fn check_ports(commands: Option<Interface>, ports: &[SerialCandidate]) -> Result<(), CommandError> {
    let can_be_the_modem = |port: &SerialCandidate| match port.interface() {
        usb @ Some(Interface::MainUnitUsb | Interface::PanelUsb) => usb != commands,
        Some(Interface::Bluetooth) | None => false,
    };
    if ports.iter().any(can_be_the_modem) {
        return Ok(());
    }
    let (there, missing) = match commands {
        Some(Interface::MainUnitUsb) => ("main unit", "operation panel"),
        Some(Interface::PanelUsb) => ("operation panel", "main unit"),
        Some(Interface::Bluetooth) | None => {
            return Err(CommandError(
                "no USB port of the radio is connected. Connect that of the operation panel or \
                 that of the main unit to this computer: it becomes the modem, while the commands \
                 go over Bluetooth. Nothing was changed"
                    .to_owned(),
            ));
        }
    };
    Err(CommandError(format!(
        "only the USB port of the {there} is connected, and the modem needs a second connection. \
         Connect the USB port of the {missing} to this computer, too, or pair the radio with it \
         and put --bluetooth in front of dstar. Nothing was changed"
    )))
}

/// Why no radio was found, with the options of this program in place of the
/// functions of the library.
fn describe(error: &FindError) -> String {
    error
        .to_string()
        .replace("TmD750::bluetooth_at", "--bluetooth-address")
        .replace("TmD750::at", "--port")
}

/// Wait for Ctrl-C, for the end of the terminal, or for a request to end the
/// program. From this call on none of them ends it by itself.
#[cfg(unix)]
fn end_signal() -> io::Result<impl Future<Output = ()> + Send + 'static> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = hangup.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

/// Wait for Ctrl-C. From this call on it does not end the program by itself.
#[cfg(windows)]
fn end_signal() -> io::Result<impl Future<Output = ()> + Send + 'static> {
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    Ok(async move {
        let _pressed = interrupt.recv().await;
    })
}

/// Read what is typed, on a thread that nobody waits for: it can stay in a read
/// until the program ends. A run with a link takes its changes from `changes`.
fn read_typed(stop: StopHandle, changes: Option<UnboundedSender<LinkChange>>) -> io::Result<()> {
    let _reader = thread::Builder::new().spawn(move || {
        for line in io::stdin().lines().map_while(Result::ok) {
            if asks_to_stop(&line) {
                stop.stop();
                return;
            }
            if line.trim().is_empty() {
                continue;
            }
            if let Err(error) = pass_on(&line, changes.as_ref()) {
                aeprintln!("Command error: {error}");
            }
        }
    })?;
    Ok(())
}

/// Hand the run the change of its link that this line asks for.
fn pass_on(
    line: &str,
    changes: Option<&UnboundedSender<LinkChange>>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let changes = changes.ok_or("type stop, or press Ctrl-C, to end this")?;
    // Nobody takes it any more when the run has ended.
    let _taken = changes.send(LinkChange::read(line)?);
    Ok(())
}

/// Whether this line is one of the words that end a run.
fn asks_to_stop(line: &str) -> bool {
    ["stop", "quit", "exit"]
        .iter()
        .any(|word| line.trim().eq_ignore_ascii_case(word))
}

/// Prints lines on a thread of its own, so that neither the radio nor a call
/// waits for the terminal.
#[derive(Clone, Debug)]
struct Printer(mpsc::Sender<Option<String>>);

impl Printer {
    /// Start the thread, which ends after [`Self::finish`].
    fn start() -> io::Result<(Self, JoinHandle<()>)> {
        let (lines, printed) = mpsc::channel::<Option<String>>();
        let printing = thread::Builder::new().spawn(move || {
            for line in printed.iter().map_while(|line| line) {
                aprintln!("{line}");
            }
        })?;
        Ok((Self(lines), printing))
    }

    /// Print a line after those before it.
    fn print(&self, line: String) {
        let _sent = self.0.send(Some(line));
    }

    /// End the thread when it has printed the lines before this.
    fn finish(&self) {
        let _sent = self.0.send(None);
    }

    /// Print each step of the radio's work once, however often it is reported.
    fn steps(&self) -> impl FnMut(SessionStep) + Send + use<> {
        let printer = self.clone();
        let mut last = None;
        move |step| {
            let kind = Some(mem::discriminant(&step));
            if mem::replace(&mut last, kind) == kind {
                return;
            }
            if let Some(line) = step_line(step) {
                printer.print(line.to_owned());
            }
        }
    }
}

/// The line for a step, or `None` for one that takes no time.
const fn step_line(step: SessionStep) -> Option<&'static str> {
    match step {
        SessionStep::Settling => Some("Waiting until the USB port of the panel stays."),
        SessionStep::Reading(_) => Some("Reading the memory of the radio."),
        SessionStep::Writing(_) => Some("Changing the settings."),
        SessionStep::Restarting => Some("Waiting for the radio to start again."),
        _ => None,
    }
}
