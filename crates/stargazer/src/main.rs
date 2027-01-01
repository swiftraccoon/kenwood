// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The command line of Stargazer.

#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::num::{NonZeroU64, NonZeroUsize};
use std::path::PathBuf;
#[cfg(unix)]
use std::sync::Arc;
use std::time::Duration;

use aprs as _;
use checked_newtype as _;
use clap::{Parser, Subcommand};
use cli_console::logging::Logging;
use cli_console::runtime::Runtime;
use cli_console::signals::EndSignals;
use cli_console::{Exit, aprintln};
use dstar_gateway as _;
use dstar_gateway_core::RoutingCallsign;
#[cfg(not(unix))]
use durable_file as _;
#[cfg(unix)]
use durable_file::{Access, LockedFile};
use mbelib_rs as _;
use recorder_core as _;
use reqwest as _;
use serde as _;
use serde_json as _;
#[cfg(test)]
use tempfile as _;
use thiserror as _;
#[cfg(unix)]
use tokio::sync::mpsc;
use toml as _;

use stargazer::config::{Config, TargetKey};
#[cfg(unix)]
use stargazer::control::{CommandRequest, Coordinator};
use stargazer::harvest::{DashboardUrl, HarvestOptions};
use stargazer::survey::{ActivityRanking, MIN_INTERVAL_SECS, SurveyLimits, Surveyor};

/// End of a command. `main` prints the error.
type CommandResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The text of `--help` before the commands.
const LONG_ABOUT: &str = "\
Records D-STAR reflectors and shows which ones are busy

Without a command, Stargazer links to the reflectors of the settings file and
records every transmission on their modules. It only listens. Each transmission
becomes three files below the recordings directory: NAME.ambe has the frames as
they arrived, NAME.wav the audio and NAME.json the description.

A lost link is made again, within a second at first and within a minute later.
Ctrl-C and SIGTERM save the transmissions that are still open and end the
recorder. Only one recorder at a time can use a recordings directory.

Recording and ctl need Unix sockets and do not work on Windows. The other
commands do.

Results go to stdout, events and errors to stderr. A filter in the environment
variable RUST_LOG, such as stargazer=debug,warn, replaces the choice of
--verbose. The exit code is 0 on success, 1 after a failure and 2 for a wrong
command line.";

/// The arguments of the program.
#[derive(Debug, Parser)]
#[command(version, about, long_about = LONG_ABOUT)]
struct Args {
    /// Read the settings from this TOML file.
    #[arg(long, value_name = "FILE", default_value = "stargazer.toml")]
    config: PathBuf,
    /// Print debug events, too.
    #[arg(long)]
    verbose: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

/// What Stargazer does instead of recording.
#[derive(Debug, Subcommand)]
enum Cmd {
    /// Collect who is heard on which reflector
    ///
    /// Reads the website DPLUSMON of NJ6N, which shows the latest transmissions
    /// that gateways reported to it, and adds the new ones to
    /// DIR/dplusmon/activity.jsonl. The website learns your callsign.
    ///
    /// Runs until Ctrl-C or SIGTERM, or until the archive cannot be written. After
    /// a failed poll it waits longer, up to 16 times the interval. A warning says
    /// when transmissions may have been missed between two polls. Run only one
    /// survey for a directory.
    #[command(verbatim_doc_comment)]
    Survey {
        /// Keep the collection in this directory.
        #[arg(long, value_name = "DIR", default_value = "survey")]
        out: PathBuf,
        /// Seconds from one poll to the next, at least 30.
        #[arg(
            long,
            value_name = "SECONDS",
            default_value_t = 60,
            value_parser = clap::value_parser!(u64).range(MIN_INTERVAL_SECS..)
        )]
        interval: u64,
        /// Poll once and exit, with code 1 if the poll failed.
        #[arg(long)]
        once: bool,
        /// Your callsign, if not the one in the settings file.
        #[arg(long, value_name = "CALLSIGN")]
        operator: Option<RoutingCallsign>,
        /// End when the collection would have more transmissions than this. All
        /// of them are kept in memory.
        #[arg(long, value_name = "COUNT", default_value = "1000000")]
        max_seen: NonZeroUsize,
        /// Accept pages of at most this many bytes.
        #[arg(long, value_name = "BYTES", default_value = "1048576")]
        max_response_bytes: NonZeroUsize,
        /// Accept lines in the collection of at most this many bytes.
        #[arg(long, value_name = "BYTES", default_value = "1048576")]
        max_line_bytes: NonZeroUsize,
    },
    /// Rank the modules of reflectors by their activity
    ///
    /// Prints a table from the collection of the survey, the busiest module
    /// first: how many transmissions it had, from how many stations, and when the
    /// last one was.
    #[command(verbatim_doc_comment)]
    Report {
        /// The directory of the survey.
        #[arg(long, value_name = "DIR", default_value = "survey")]
        out: PathBuf,
        /// Count the transmissions of this many hours until now.
        #[arg(long, value_name = "HOURS", default_value_t = 24)]
        window_hours: u64,
        /// Accept lines in the collection of at most this many bytes.
        #[arg(long, value_name = "BYTES", default_value = "1048576")]
        max_line_bytes: NonZeroUsize,
    },
    /// Download the recordings that reflectors publish
    ///
    /// A REF reflector can publish the transmissions of a day on its dashboard,
    /// each as audio (.mp3), notes (.txt) and packet log (.dvrec). Of one that is
    /// recorded here, too, this downloads the audio and the notes, and the packet
    /// log if frames are missing here. Of any other one it downloads all files.
    ///
    /// They go to DIR/TARGET/DATE/published, where harvest.jsonl says from where
    /// each file came. A file that is there is not downloaded again.
    ///
    /// Prints a line for each target: how many transmissions are published, how
    /// many are recorded here, how many match, how many are only published
    /// (salvage) and only recorded (local-only), and what became of the files.
    ///
    /// The server learns your callsign. Its robots.txt is followed, downloads are
    /// two seconds apart, and three failed ones in a row end the run for a
    /// target. The line for the target then has the reason, and the exit code is
    /// still 0. The next run tries again.
    #[command(verbatim_doc_comment)]
    Harvest {
        /// The recordings directory.
        #[arg(long, value_name = "DIR", default_value = "recordings")]
        recordings: PathBuf,
        /// The day in UTC, as YYYY-MM-DD, if not today.
        #[arg(long, value_parser = parse_date)]
        date: Option<chrono::NaiveDate>,
        /// Only this reflector and module, such as REF030-C. Can be repeated.
        /// Without it, all with a directory in DIR and a known dashboard.
        #[arg(long)]
        target: Vec<TargetKey>,
        /// The dashboard of the reflector, if not
        /// `https://refNNN.dstargateway.org:8443/`.
        #[arg(long, value_name = "URL")]
        base_url: Option<DashboardUrl>,
        /// Try at most this many downloads for each target.
        #[arg(long, value_name = "COUNT")]
        limit: Option<NonZeroUsize>,
        /// Compare and print, but download and write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Your callsign, if not the one in the settings file.
        #[arg(long, value_name = "CALLSIGN")]
        operator: Option<RoutingCallsign>,
    },
    /// Make recordings from downloaded packet logs
    ///
    /// Reads the .dvrec files that `harvest` downloaded, and saves a recording for
    /// each transmission that has none here. A recording that is there stays as it
    /// is, also if frames are missing from it.
    ///
    /// Prints how many logs were imported, had a recording already, had no voice
    /// (after a short press of the PTT key) and failed. An event names each log
    /// that failed; the exit code is 0 all the same.
    #[command(verbatim_doc_comment)]
    ImportDvrec {
        /// The recordings directory.
        #[arg(long, value_name = "DIR", default_value = "recordings")]
        recordings: PathBuf,
        /// Do not import a log with more seconds of audio than this.
        #[arg(long, value_name = "SECONDS", default_value = "3600")]
        max_capture_seconds: NonZeroU64,
        /// Do not import a log with more bytes than this.
        #[arg(long, value_name = "BYTES", default_value = "67108864")]
        max_input_bytes: NonZeroUsize,
    },
    /// Control the running recorder
    ///
    /// The recorder is the one that uses the recordings directory of the settings
    /// file. If it refuses the command, its words are the error, and the exit code
    /// is 1.
    #[command(verbatim_doc_comment)]
    Ctl {
        #[command(subcommand)]
        action: CtlAction,
    },
    /// Export the speech model of a recording for machine learning
    ///
    /// Writes 170 numbers for each 20 ms of the transmission: the pitch in hertz,
    /// the number of harmonics, then 56 strengths, 56 voiced flags and 56 flags
    /// for the harmonics that exist. Each is a 32-bit float, low byte first, and
    /// the file has nothing else. Lost frames are filled in as in the audio. OUT
    /// must not exist.
    #[command(verbatim_doc_comment)]
    Features {
        /// The `.ambe` file of a recording.
        input: PathBuf,
        /// The new file.
        out: PathBuf,
    },
}

/// What `stargazer ctl` asks the recorder for.
#[derive(Debug, Subcommand)]
enum CtlAction {
    /// List the targets and what each one does
    ///
    /// A target is running when it has a link or tries to make one. The others are
    /// starting, stopping or disabled.
    #[command(verbatim_doc_comment)]
    Status,
    /// Stop recording a target
    ///
    /// Its open recordings are saved and its link is closed. It stays disabled,
    /// also after a restart of the recorder, until it is enabled.
    #[command(verbatim_doc_comment)]
    Disable {
        /// The reflector and its module, such as `REF030-C`.
        target: TargetKey,
    },
    /// Record a disabled target again
    #[command(verbatim_doc_comment)]
    Enable {
        /// The reflector and its module, such as `REF030-C`.
        target: TargetKey,
    },
    /// Read the settings file again
    ///
    /// Starts and stops targets as the file says. The other settings need a
    /// restart of the recorder. If the file has an error, nothing changes.
    #[command(verbatim_doc_comment)]
    Reload,
}

/// Read the day of `--date`.
fn parse_date(s: &str) -> Result<chrono::NaiveDate, String> {
    s.parse().map_err(|e| format!("{e}; a day is YYYY-MM-DD"))
}

fn main() -> Exit {
    cli_console::run(|args| -> CommandResult { Runtime::new()?.block_on(run(args)) })
}

async fn run(args: Args) -> CommandResult {
    let filter = if args.verbose { "debug" } else { "info" };
    let _log = Logging::on_stderr(filter).start(env!("CARGO_PKG_NAME"));

    match args.cmd {
        None => record(&args.config).await,
        Some(Cmd::Survey {
            out,
            interval,
            once,
            operator,
            max_seen,
            max_response_bytes,
            max_line_bytes,
        }) => {
            let operator = resolve_operator(operator, &args.config)?;
            let limits = SurveyLimits::new(max_seen)
                .with_response_bytes(max_response_bytes)
                .with_line_bytes(max_line_bytes);
            survey(&out, interval, once, limits, operator).await
        }
        Some(Cmd::Report {
            out,
            window_hours,
            max_line_bytes,
        }) => report(&out, window_hours, max_line_bytes),
        Some(Cmd::Features { input, out }) => {
            let frames = stargazer::features::export_file(&input, &out)?;
            tracing::info!(frames, out = %out.display(), "features exported");
            Ok(())
        }
        Some(Cmd::Harvest {
            recordings,
            date,
            target,
            base_url,
            limit,
            dry_run,
            operator,
        }) => {
            let operator = resolve_operator(operator, &args.config)?;
            let mut options = HarvestOptions::new(operator).with_dry_run(dry_run);
            if let Some(base) = base_url {
                options = options.with_base_url(base);
            }
            if let Some(maximum) = limit {
                options = options.with_limit(maximum);
            }
            harvest(&recordings, date, &target, options).await
        }
        Some(Cmd::ImportDvrec {
            recordings,
            max_capture_seconds,
            max_input_bytes,
        }) => {
            let capture = stargazer::capture::CaptureDurationLimit::new(max_capture_seconds.get())?;
            import_dvrec(
                &recordings,
                stargazer::dvrec::ImportLimits::new(max_input_bytes, capture),
            )
        }
        Some(Cmd::Ctl { action }) => ctl(&args.config, action).await,
    }
}

/// The callsign that a server learns: the option, or that of the recorder.
fn resolve_operator(
    explicit: Option<RoutingCallsign>,
    config_path: &std::path::Path,
) -> CommandResult<RoutingCallsign> {
    if let Some(operator) = explicit {
        return Ok(operator);
    }
    let config = Config::load(config_path)
        .map_err(|error| format!("give your callsign with --operator, or: {error}"))?;
    Ok(config.callsign())
}

/// Make recordings from packet logs. A log that fails is no error: it stays on
/// the disk, and every later run would fail, too.
fn import_dvrec(
    recordings: &std::path::Path,
    limits: stargazer::dvrec::ImportLimits,
) -> CommandResult {
    let writer = stargazer::writer::Writer::new(recordings.to_path_buf(), true);
    let summary = stargazer::dvrec::import_tree(recordings, &writer, limits)
        .map_err(|error| format!("cannot import from {}: {error}", recordings.display()))?;
    aprintln!(
        "imported {} · already recorded {} · without voice {} · failed {}",
        summary.imported,
        summary.skipped_existing,
        summary.skipped_voiceless,
        summary.failed
    );
    Ok(())
}

/// Send a command to the running recorder and print its answer.
#[cfg(unix)]
async fn ctl(config_path: &std::path::Path, action: CtlAction) -> CommandResult {
    use stargazer::control::{Command, request, socket_path};

    let socket = socket_path(Config::load(config_path)?.recordings_dir())?;
    let command = match action {
        CtlAction::Status => Command::Status,
        CtlAction::Disable { target } => Command::Disable(target),
        CtlAction::Enable { target } => Command::Enable(target),
        CtlAction::Reload => Command::Reload,
    };
    let answer = request(&socket, &command).await?;
    aprintln!("{answer}");
    Ok(())
}

#[cfg(not(unix))]
fn ctl(_config_path: &std::path::Path, _action: CtlAction) -> std::future::Ready<CommandResult> {
    std::future::ready(Err(
        "ctl needs Unix sockets, which this system does not have".into(),
    ))
}

/// Record the targets of the settings file until a signal comes.
#[cfg(unix)]
async fn record(config_path: &std::path::Path) -> CommandResult {
    use stargazer::control::{DISABLED_FILE, socket_path};

    let config = Config::load(config_path)?;
    let socket = socket_path(config.recordings_dir())?;
    durable_file::create_directories(config.recordings_dir(), Access::Standard)?;
    let _instance_lock = claim_instance(config.recordings_dir()).map_err(|error| {
        format!(
            "cannot lock {}, perhaps because another recorder uses it: {error}",
            config.recordings_dir().display()
        )
    })?;
    tracing::info!(
        targets = config.targets().len(),
        recordings_dir = %config.recordings_dir().display(),
        max_capture_seconds = config.capture_limit().as_seconds(),
        max_concurrent_captures = config.concurrent_capture_limit().get(),
        "stargazer recording"
    );

    let writer = Arc::new(stargazer::writer::Writer::new(
        config.recordings_dir().to_owned(),
        config.write_wav(),
    ));
    let disabled = config.recordings_dir().join(DISABLED_FILE);
    let mut coordinator = Coordinator::new(config, config_path.to_path_buf(), writer)
        .map_err(|error| format!("{}: {error}", disabled.display()))?;
    let mut signals = EndSignals::new()?;
    let listener = bind_control_socket(&socket)
        .await
        .map_err(|error| format!("control socket {}: {error}", socket.display()))?;
    coordinator.spawn_initial();
    let (request_tx, mut request_rx) = mpsc::channel(16);
    let server = tokio::spawn(stargazer::control::serve_socket(listener, request_tx));
    tracing::info!(socket = %socket.display(), "control socket ready (`stargazer ctl status`)");

    // A command that is being carried out is not waited for: what it has
    // changed stays, and the end stops the targets all at once.
    tokio::select! {
        signal = signals.recv() => tracing::info!(%signal, "stopping"),
        () = carry_out(&mut coordinator, &mut request_rx) => {}
    }

    let mut failures = Vec::new();
    drop(request_rx);
    match server.await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => failures.push(error.to_string()),
        Err(error) => failures.push(format!("control socket: {error}")),
    }
    log_completions(&coordinator.shutdown_all().await);
    if let Err(error) = std::fs::remove_file(&socket) {
        failures.push(format!("cannot remove {}: {error}", socket.display()));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; ").into())
    }
}

/// Carry out the commands that come, and start targets again whose task has
/// ended, until no more command can come.
#[cfg(unix)]
async fn carry_out(coordinator: &mut Coordinator, requests: &mut mpsc::Receiver<CommandRequest>) {
    let mut reconcile = tokio::time::interval(Duration::from_millis(250));
    loop {
        tokio::select! {
            request = requests.recv() => {
                let Some(CommandRequest { command, reply }) = request else { return };
                let response = coordinator.handle(command).await;
                log_completions(&response.completions);
                let _delivered = reply.send(response.answer);
            }
            _tick = reconcile.tick() => log_completions(&coordinator.reconcile().await),
        }
    }
}

#[cfg(unix)]
fn claim_instance(directory: &std::path::Path) -> std::io::Result<LockedFile> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(".recorder.lock"))?;
    LockedFile::new(file)
}

#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
enum ControlStartupError {
    #[error("cannot tell whether a recorder uses it: {0}")]
    Probe(#[from] stargazer::control::ProbeError),
    #[error("a recorder uses it already")]
    Occupied,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

#[cfg(unix)]
async fn bind_control_socket(
    path: &std::path::Path,
) -> Result<tokio::net::UnixListener, ControlStartupError> {
    if stargazer::control::recorder_already_running(path).await? {
        return Err(ControlStartupError::Occupied);
    }
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error.into());
    }
    Ok(tokio::net::UnixListener::bind(path)?)
}

#[cfg(not(unix))]
fn record(_config_path: &std::path::Path) -> std::future::Ready<CommandResult> {
    std::future::ready(Err(
        "recording needs Unix sockets, which this system does not have".into(),
    ))
}

#[cfg(unix)]
fn log_completions(completions: &[stargazer::control::TargetCompletion]) {
    for completion in completions {
        match &completion.result {
            Ok(summary) => {
                if let Some(error) = summary.last_failure() {
                    tracing::warn!(target = %completion.target, %error, written = summary.recordings_written(), failed_writes = summary.failed_writes(), "a target has ended after failures; this is the last one");
                }
            }
            Err(error) => {
                tracing::error!(target = %completion.target, %error, "a target has ended with a failure");
            }
        }
    }
}

/// Collect what the website shows, in one poll or until a signal comes.
async fn survey(
    out: &std::path::Path,
    interval: u64,
    once: bool,
    limits: SurveyLimits,
    operator: RoutingCallsign,
) -> CommandResult {
    let interval = Duration::from_secs(interval);
    if interval
        .checked_mul(16)
        .and_then(|duration| tokio::time::Instant::now().checked_add(duration))
        .is_none()
    {
        return Err("--interval is too long".into());
    }
    let mut surveyor = Surveyor::new(out, limits, operator)?;
    let mut signals = EndSignals::new()?;
    tracing::info!(
        archive = %out.display(),
        interval_s = interval.as_secs(),
        seeded_events = surveyor.total_seen(),
        "polling DPLUSMON"
    );

    // The polls wait only for the website and for the time of the next one, so
    // a signal cuts off nothing that they write.
    tokio::select! {
        signal = signals.recv() => {
            if once {
                return Err(format!("ended before the poll was complete: {signal}").into());
            }
            tracing::info!(%signal, "survey stopped");
            Ok(())
        }
        result = poll_website(&mut surveyor, interval, once) => result,
    }
}

/// Poll the website once, or until the archive cannot be written.
async fn poll_website(surveyor: &mut Surveyor, interval: Duration, once: bool) -> CommandResult {
    let mut consecutive_errors: u32 = 0;
    loop {
        let rec = surveyor.poll_once().await?;
        if let Some(error) = rec.error() {
            if once {
                return Err(format!("the poll failed: {error}").into());
            }
            consecutive_errors = consecutive_errors.saturating_add(1);
            tracing::warn!(%error, consecutive = consecutive_errors, "poll failed");
        } else {
            consecutive_errors = 0;
            tracing::info!(
                rows = rec.rows,
                new = rec.new_events,
                total = surveyor.total_seen(),
                gap_risk = rec.gap_risk,
                "poll ok"
            );
            if rec.gap_risk {
                tracing::warn!(
                    "the page shows only new transmissions; others before them may be missing"
                );
            }
        }
        if once {
            return Ok(());
        }
        let factor = 1u32 << consecutive_errors.min(4);
        let next = interval
            .checked_mul(factor)
            .and_then(|duration| tokio::time::Instant::now().checked_add(duration))
            .ok_or("the time of the next poll is out of range")?;
        tokio::time::sleep_until(next).await;
    }
}

/// Download what the targets published on a day.
async fn harvest(
    recordings: &std::path::Path,
    date: Option<chrono::NaiveDate>,
    targets: &[TargetKey],
    options: HarvestOptions,
) -> CommandResult {
    use stargazer::harvest::Harvester;

    let date = date.unwrap_or_else(|| chrono::Utc::now().date_naive());
    let has_base_override = options.base_url().is_some();
    let mut harvester = Harvester::new(options)?;

    let mut names = if targets.is_empty() {
        discover_targets(recordings, has_base_override)
            .map_err(|error| format!("cannot read {}: {error}", recordings.display()))?
    } else {
        targets.to_vec()
    };
    names.sort();
    names.dedup();
    if names.is_empty() {
        tracing::warn!(
            dir = %recordings.display(),
            "without --target there must be a directory of a REF reflector, such as REF030-C"
        );
        return Ok(());
    }

    let mut hard_failures = 0usize;
    for name in &names {
        match harvester.harvest_dir(recordings, name, date).await {
            Err(e) => {
                hard_failures += 1;
                tracing::error!(target = %name, error = %e, "harvest failed");
            }
            Ok(rec) => print_harvest_run(&rec),
        }
    }
    if hard_failures > 0 {
        return Err(format!("{hard_failures} of {} targets failed", names.len()).into());
    }
    Ok(())
}

/// The targets that have a directory and whose dashboard is known.
fn discover_targets(
    recordings: &std::path::Path,
    has_base_override: bool,
) -> std::io::Result<Vec<TargetKey>> {
    let mut targets = Vec::new();
    for entry in std::fs::read_dir(recordings)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Ok(target) = name.parse::<TargetKey>() else {
            continue;
        };
        if has_base_override || DashboardUrl::for_reflector(target.reflector()).is_some() {
            targets.push(target);
        } else {
            tracing::info!(%target, "skipped, since its dashboard is not known without --base-url");
        }
    }
    Ok(targets)
}

/// Print what a run fetched for one target.
fn print_harvest_run(rec: &stargazer::harvest::RunRecord) {
    aprintln!("{} {}: {}", rec.target, rec.date, harvest_result(rec));
}

/// What a run found and did, in one line.
fn harvest_result(rec: &stargazer::harvest::RunRecord) -> String {
    if rec.http_status == Some(404) {
        return "nothing published".to_owned();
    }
    if let Some(error) = rec.error()
        && rec.planned == 0
    {
        return format!("nothing fetched: {error}");
    }
    let pct = rec
        .matched
        .saturating_mul(100)
        .checked_div(rec.published_tx)
        .unwrap_or(0);
    let found = format!(
        "published {} · local {} · matched {} ({pct}%) · salvage {} · local-only {}",
        rec.published_tx, rec.local_recordings, rec.matched, rec.published_only, rec.local_only,
    );
    let fetched = if rec.dry_run {
        format!("dry run, would fetch {}", rec.planned)
    } else {
        format!(
            "downloaded {} · failed {} · already had {}",
            rec.downloaded, rec.failed, rec.skipped_existing,
        )
    };
    let limited = if rec.truncated {
        " · truncated by --limit"
    } else {
        ""
    };
    let ended = rec
        .error()
        .map_or_else(String::new, |error| format!("; {error}"));
    format!("{found}; {fetched}{limited}{ended}")
}

/// Print the ranking of the modules.
fn report(out: &std::path::Path, window_hours: u64, maximum_line: NonZeroUsize) -> CommandResult {
    let archive = stargazer::survey::Archive::new(out);
    let events = archive.events(maximum_line)?;
    let since = i64::try_from(window_hours)
        .ok()
        .and_then(chrono::TimeDelta::try_hours)
        .and_then(|window| chrono::Utc::now().checked_sub_signed(window))
        .ok_or("--window-hours is too long")?;
    let mut ranking = ActivityRanking::new(since);
    let mut count = 0usize;
    for event in events {
        ranking.observe(&event?);
        count = count.saturating_add(1);
    }
    let ranked = ranking.into_rows();

    aprintln!("DPLUS voice activity: last {window_hours}h ({count} events archived)");
    aprintln!("REFLECTOR  MODULE TRANSMISSIONS  STATIONS  LAST HEARD (UTC)");
    for row in &ranked {
        aprintln!(
            "{:<10} {:<6} {:>13} {:>9}  {}",
            row.reflector,
            row.module,
            row.transmissions,
            row.distinct_callsigns,
            row.last_heard.format("%Y-%m-%d %H:%M:%S")
        );
    }
    if ranked.is_empty() {
        aprintln!("(no reflector activity in window; is the survey running?)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn command_line_rejects_unsafe_targets_and_invalid_http_options() {
        for arguments in [
            vec!["stargazer", "harvest", "--target", "../..-C"],
            vec!["stargazer", "harvest", "--base-url", "file:///tmp/captures"],
            vec!["stargazer", "harvest", "--limit", "0"],
            vec!["stargazer", "survey", "--max-seen", "0"],
            vec!["stargazer", "survey", "--interval", "29"],
            vec!["stargazer", "survey", "--operator", "TOOLONGCALL"],
        ] {
            assert!(Args::try_parse_from(&arguments).is_err(), "{arguments:?}");
        }
    }

    #[test]
    fn a_harvest_says_what_it_fetched_and_why_it_ended() -> TestResult {
        let run = |error: Option<&str>, planned: usize, downloaded: usize, failed: usize| {
            serde_json::from_value::<stargazer::harvest::RunRecord>(serde_json::json!({
                "run_at": "2026-07-11T20:00:00Z",
                "target": "REF030-C",
                "date": "2026-07-11",
                "listing_url": "http://127.0.0.1/streams/2026/07/11/",
                "http_status": if planned == 0 { None } else { Some(200) },
                "published_tx": 4,
                "local_recordings": 2,
                "local_skipped": 0,
                "matched": 1,
                "published_only": 3,
                "local_only": 1,
                "planned": planned,
                "downloaded": downloaded,
                "failed": failed,
                "skipped_existing": 0,
                "truncated": false,
                "dry_run": false,
                "error": error,
            }))
        };
        assert_eq!(
            harvest_result(&run(None, 5, 5, 0)?),
            "published 4 · local 2 · matched 1 (25%) · salvage 3 · local-only 1; \
             downloaded 5 · failed 0 · already had 0",
            "a complete run"
        );
        assert_eq!(
            harvest_result(&run(Some("stopped after three"), 9, 2, 3)?),
            "published 4 · local 2 · matched 1 (25%) · salvage 3 · local-only 1; \
             downloaded 2 · failed 3 · already had 0; stopped after three",
            "a run that ended early keeps its counts"
        );
        assert_eq!(
            harvest_result(&run(Some("robots.txt: HTTP 503"), 0, 0, 0)?),
            "nothing fetched: robots.txt: HTTP 503",
            "a run without a listing"
        );
        Ok(())
    }

    #[test]
    fn readme_commands_parse() -> Result<(), String> {
        cli_console::testing::parse_commands::<Args>(include_str!("../README.md")).map(drop)
    }

    #[cfg(unix)]
    #[test]
    fn recorder_directory_lock_prevents_a_second_instance() -> TestResult {
        let directory = tempfile::tempdir()?;
        let first = claim_instance(directory.path())?;
        assert!(claim_instance(directory.path()).is_err());
        drop(first);
        let _replacement = claim_instance(directory.path())?;
        Ok(())
    }

    #[tokio::test]
    async fn unrepresentable_poll_and_report_windows_fail_before_network_io() -> TestResult {
        let directory = tempfile::tempdir()?;
        let limits = SurveyLimits::new(NonZeroUsize::new(100).ok_or("limit")?);
        let operator = "N0CALL".parse()?;
        let result = survey(directory.path(), u64::MAX, true, limits, operator).await;
        assert!(
            matches!(&result, Err(error) if error.to_string() == "--interval is too long"),
            "{result:?}"
        );
        let result = report(directory.path(), u64::MAX, limits.line_bytes());
        assert!(
            matches!(&result, Err(error) if error.to_string() == "--window-hours is too long"),
            "{result:?}"
        );
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
        Ok(())
    }
}
