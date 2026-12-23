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
use cli_console::{Exit, Stream, aprintln};
use time::UtcOffset;

mod app;
mod audio;
mod bundle;
mod geo;
mod heard;
mod hosts;
mod persistence;
mod session;
mod settings;
mod theme;
mod ui;

/// What `--help` says before the options.
const LONG_ABOUT: &str = "\
Listens and talks on D-STAR reflectors, without a radio

Without an option, Sextant opens its window. It uses the microphone and the
speaker of this computer. A click on your callsign in the header opens the
settings, and a click on the name of the reflector the list of reflectors. A
click on one of them links to it.

The settings, the list of the stations that were heard and the recordings are in
the directory sextant below ~/Library/Application Support on macOS, below
$XDG_CONFIG_HOME or ~/.config on Linux and below %APPDATA% on Windows.

Each run writes its events to a new log file and prints its path on stderr. A
filter in the environment variable RUST_LOG, such as sextant=trace,warn, selects
other events and prints them on stderr, too.

The exit code is 0 after the window was closed, 1 after a failure and 2 for a
wrong command line.";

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
            Ok(())
        }
        None => run(local_offset),
    })
}

/// Opens the window and runs until it is closed.
///
/// Afterwards it waits for the audio thread, which saves a recording, and for
/// the session, which ends the link. What failed up to then, and was not shown
/// in the window, is the error.
fn run(local_offset: Option<UtcOffset>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _log = start_log();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let (session_control, cmd_rx, terminal) = session::SessionHandle::channel();
    let cmd_tx = session_control.clone();
    let evt_rx = session::SessionEvents::default();
    let evt_tx = evt_rx.clone();
    let final_session_events = evt_rx.clone();

    let (audio, audio_status_rx, audio_worker) = audio::AudioHandle::start(cmd_tx.audio_sender())?;
    let final_audio_status = audio_status_rx.clone();
    let audio_for_session = audio.clone();
    let session_handle = runtime.spawn(session::run(cmd_rx, terminal, evt_tx, audio_for_session));

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Sextant: D-STAR Client")
            .with_inner_size([960.0, 680.0])
            .with_min_inner_size([880.0, 560.0]),
        ..Default::default()
    };

    let gui_result = eframe::run_native(
        "sextant",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(app::App::new(
                cc,
                cmd_tx,
                evt_rx,
                audio,
                audio_status_rx,
                local_offset,
            )))
        }),
    )
    .map_err(|error| format!("window: {error}"));
    session_control.shutdown();
    let mut failures = Vec::new();
    if let Err(error) = gui_result {
        failures.push(error);
    }
    if audio_worker.shutdown().is_err() {
        failures.push("the audio thread panicked".to_owned());
    }
    if let Err(error) = runtime.block_on(session_handle) {
        failures.push(format!("the session failed: {error}"));
    }
    for status in final_audio_status.drain() {
        if let audio::AudioStatus::Error(error) = status {
            failures.push(format!("audio: {error}"));
        }
    }
    while let Ok(event) = final_session_events.try_recv() {
        if let session::SessionEvent::Error(error) = event {
            failures.push(format!("link: {error}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; ").into())
    }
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
