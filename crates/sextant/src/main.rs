// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The program `sextant`: a window to listen and to talk on D-STAR reflectors.
//!
//! The window runs on the main thread. The link to a reflector is a task of
//! tokio ([`session`]), and the audio devices have a thread of their own
//! ([`audio`]). Received audio goes straight from one to the other, so the
//! window does not delay it.
//!
//! A sextant measures the height of the pole star, Polaris. POLARIS is the
//! reflector of this workspace that runs on the own computer.

#![windows_subsystem = "windows"]
#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::path::PathBuf;

use clap::Parser;
use cli_console::logging::{Log, Logging, environment_filter};
use cli_console::runtime::Runtime;
use cli_console::signals::EndSignals;
use cli_console::{Exit, Stream, aprintln};
use dstar_gateway::auth::AuthClient;
use time::UtcOffset;

use crate::program::{Background, Program, close_after_signal};

mod app;
mod audio;
mod bundle;
mod geo;
mod heard;
mod hosts;
mod persistence;
mod program;
mod session;
mod settings;
mod theme;
mod ui;

/// What `--help` says before the options.
const LONG_ABOUT: &str = "\
Listens and talks on D-STAR reflectors, without a radio

Without an option, Sextant opens its window. It uses the microphone and the
speaker of this computer. First enter your callsign: a click on SET CALLSIGN in
the header opens the settings. Before that, Sextant sends nothing. A click on
the name of the reflector opens the list of reflectors, and a click on one of
them links to it.

The settings, the list of the stations that were heard and the recordings are in
the directory sextant below ~/Library/Application Support on macOS, below
$XDG_CONFIG_HOME or ~/.config on Linux and below %APPDATA% on Windows.

Each run writes its events to a new log file and prints its path on stderr. A
filter in the environment variable RUST_LOG, such as sextant=trace,warn, selects
other events and prints them on stderr, too.

Sextant ends when you close its window. On macOS and Linux Ctrl-C and SIGTERM
close it, too. A transmission, a recording and the link are ended properly, and
the settings are saved. This takes two seconds if the reflector does not answer.

The exit code is 0 after that, 1 after a failure and 2 for a wrong command line.";

/// The arguments of the program.
#[derive(Debug, Parser)]
#[command(version, about, long_about = LONG_ABOUT)]
struct Arguments {
    /// Create an application for macOS instead of opening the window
    ///
    /// The application has a copy of this program and the reason why it needs
    /// the microphone, which macOS shows when it asks you. Without a path it is
    /// target/Sextant.app in the source tree. If it is there already, only its
    /// program and its Info.plist are replaced. It is not signed.
    #[arg(
        long,
        value_name = "DESTINATION.app",
        num_args = 0..=1,
        default_missing_value = bundle::DESTINATION,
        verbatim_doc_comment
    )]
    bundle: Option<PathBuf>,
}

fn main() -> Exit {
    // On Unix this reads the environment, so it comes before the first thread.
    let local_offset = UtcOffset::current_local_offset().ok();
    cli_console::run(|arguments: Arguments| match arguments.bundle {
        Some(destination) => {
            bundle::create(&destination)?;
            aprintln!("Created {}", destination.display());
            Ok(Exit::Success)
        }
        None => run(local_offset),
    })
}

/// Opens the window and runs until it is closed. [`Program`] says how it ends.
fn run(local_offset: Option<UtcOffset>) -> Result<Exit, Box<dyn std::error::Error + Send + Sync>> {
    let log = start_log();
    let runtime = Runtime::new()?;
    // From now on a signal waits for the window and closes it.
    let signals = runtime.block_on(async { EndSignals::with_hangup() })?;
    let mut background = Background::start(
        runtime.handle(),
        cpal::default_host,
        AuthClient::new(),
        Some(log),
    )?;

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Sextant: D-STAR Client")
            .with_inner_size([960.0, 680.0])
            .with_min_inner_size([880.0, 560.0]),
        ..Default::default()
    };
    let window = eframe::run_native(
        "sextant",
        native_options,
        Box::new(|creation| {
            let window = &creation.egui_ctx;
            let _task = runtime
                .handle()
                .spawn(close_after_signal(signals, window.clone()));
            let files = persistence::config_dir();
            let program = Program::new(window, files, &mut background, local_offset);
            Ok(Box::new(program))
        }),
    );
    // This only does something if the window could not be opened.
    let exit = background.end(Vec::new);
    window.map_err(|error| format!("window: {error}"))?;
    Ok(exit)
}

/// Creates the log file of this run and prints its path.
///
/// It tells why a transmission ended or why received audio had gaps. A filter
/// in `RUST_LOG` replaces that of the file, and prints the events on stderr,
/// too.
fn start_log() -> Log {
    const FILTER: &str = "sextant=debug,dstar_gateway=debug,dstar_gateway_core=info,warn";

    let requested = environment_filter();
    let log = Logging {
        stderr: requested.clone(),
        file: Some(requested.unwrap_or_else(|| FILTER.to_owned())),
    }
    .start(env!("CARGO_PKG_NAME"));
    log.announce(Stream::Stderr);
    log
}

#[cfg(test)]
mod tests {
    use tempfile as _;

    use super::Arguments;

    #[test]
    fn readme_commands_parse() -> Result<(), String> {
        cli_console::testing::parse_commands::<Arguments>(include_str!("../README.md")).map(drop)
    }
}
