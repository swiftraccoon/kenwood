// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Command line of the recorder.

#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use cli_console::logging::Logging;
use cli_console::runtime::Runtime;
use cli_console::signals::EndSignals;
use cli_console::{Exit, aprintln};
use pulsar::config::{Config, ConfigError};
use pulsar::session::Recorder;

// These packages do their work in the library.
use checked_newtype as _;
use chrono as _;
use dmr_rewind as _;
use dmr_rewind_core as _;
use recorder_core as _;
use serde as _;
#[cfg(test)]
use serde_json as _;
#[cfg(test)]
use tempfile as _;
use thiserror as _;
use toml as _;

/// End of a command. `main` prints the error.
type CommandResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// The text of `--help` before the commands.
const LONG_ABOUT: &str = "\
Records DMR calls from BrandMeister master servers

Without a command, Pulsar logs in to each server of the configuration and
receives the calls of its talkgroups and private IDs. It saves each call as two
files below the recordings directory: NAME.ambe has the received AMBE+2 audio,
NAME.json the description. It never transmits and does not decode the audio.

The password of a server comes from the environment variable that its
password_env names.

Ctrl-C and SIGTERM save the calls that are still open and end Pulsar. A
recording that cannot be saved, or a call with more packets than
max_capture_records_per_call, ends it with an error. After a lost connection or
a refused login it tries again, within a second at first and within a minute
later.

Events and errors go to stderr. A filter in the environment variable RUST_LOG,
such as pulsar=debug,warn, replaces the choice of --verbose. The exit code is 0
after Ctrl-C, SIGTERM and a check without errors, 1 after a failure and 2 for a
wrong command line.";

/// The arguments of the program.
#[derive(Debug, Parser)]
#[command(version, about, long_about = LONG_ABOUT)]
struct Args {
    /// Read the settings from this TOML file.
    #[arg(
        long,
        value_name = "FILE",
        global = true,
        default_value = "pulsar.toml"
    )]
    config: PathBuf,
    /// Print debug events, too.
    #[arg(long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

/// What Pulsar does instead of recording.
#[derive(Debug, Subcommand)]
enum Command {
    /// Check the configuration and the password variables
    ///
    /// Prints the first error, or the number of servers and subscriptions, the
    /// recordings directory and the packet limit. Opens no connection and writes
    /// no file.
    #[command(verbatim_doc_comment)]
    Check,
}

fn main() -> Exit {
    cli_console::run(|args: Args| -> CommandResult { Runtime::new()?.block_on(run(&args)) })
}

async fn run(args: &Args) -> CommandResult {
    let filter = if args.verbose { "debug" } else { "info" };
    let _log = Logging::on_stderr(filter).start(env!("CARGO_PKG_NAME"));

    let config = Config::load(&args.config).map_err(|error| match error {
        ConfigError::Io { .. } => error.to_string(),
        _ => format!("{}: {error}", args.config.display()),
    })?;
    match args.command {
        Some(Command::Check) => check(&config),
        None => record(config).await,
    }
}

/// Record until a signal comes or the recorder fails.
async fn record(config: Config) -> CommandResult {
    let mut signals = EndSignals::new()?;
    let mut recorder = Recorder::start(config)?;
    tokio::select! {
        ended = recorder.wait() => return Ok(ended?),
        signal = signals.recv() => tracing::info!(%signal, "stopping"),
    }
    Ok(recorder.shutdown().await?)
}

fn check(config: &Config) -> CommandResult {
    for master in config.masters() {
        let _password = master
            .load_password()
            .map_err(|error| format!("master {}: {error}", master.name()))?;
    }
    let subscriptions = config.masters().iter().fold(0usize, |total, master| {
        total
            .saturating_add(master.talkgroups().len())
            .saturating_add(master.private_ids().len())
    });
    aprintln!(
        "valid: {} master connection(s), {subscriptions} subscription(s), output {}, max {} capture records/call",
        config.masters().len(),
        config.recordings_dir().display(),
        config.max_capture_records_per_call().get()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Args;

    #[test]
    fn readme_commands_parse() -> Result<(), String> {
        cli_console::testing::parse_commands::<Args>(include_str!("../README.md")).map(drop)
    }
}
