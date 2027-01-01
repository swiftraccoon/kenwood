// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The targets of a running recorder, and the commands that change them.
//!
//! [`Coordinator`] starts and stops the targets. On Unix, [`serve_socket`]
//! takes commands for it from a socket in the recordings directory, and
//! [`request`] sends one. A client sends one line of at most 128 bytes. The
//! first line of the answer is `ok` or `error`, and its text follows. At most
//! 32 clients are served at a time, each for at most ten seconds. A command
//! that the recorder has begun goes on when its client is gone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use durable_file::Access;
use tokio::sync::watch;
#[cfg(unix)]
use tokio::sync::{mpsc, oneshot};

use crate::config::{Config, ConfigError, Target, TargetKey};
use crate::session::TargetSummary;
use crate::writer::Writer;

/// The name of the file in the recordings directory that lists the disabled
/// targets, one in each line, such as `REF030-C`.
pub const DISABLED_FILE: &str = ".disabled-targets";
/// The name of the control socket in the recordings directory.
#[cfg(unix)]
const SOCKET_FILE: &str = ".stargazer-ctl.sock";
const DRAIN_TIMEOUT: Duration = Duration::from_secs(6);
#[cfg(unix)]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(unix)]
const MAX_COMMAND_BYTES: usize = 128;
#[cfg(unix)]
const MAX_ANSWER_BYTES: u64 = 1 << 20;
#[cfg(unix)]
const MAX_CLIENTS: usize = 32;

/// A command to the running recorder.
///
/// Its text is what [`request`] sends: `status`, `disable REF030-C`,
/// `enable REF030-C` or `reload`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// List the targets and what each one does.
    Status,
    /// Stop a target. It stays off, also after a restart, until it is enabled.
    Disable(TargetKey),
    /// Record a disabled target again.
    Enable(TargetKey),
    /// Read the settings file again, and start and stop targets as it says.
    Reload,
}
impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status => f.write_str("status"),
            Self::Disable(target) => write!(f, "disable {target}"),
            Self::Enable(target) => write!(f, "enable {target}"),
            Self::Reload => f.write_str("reload"),
        }
    }
}

/// Why a text is no [`Command`].
#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    /// There is no such command, or it has another number of arguments.
    #[error("the commands are: status, disable TARGET, enable TARGET, reload")]
    Usage,
    /// The argument is no target.
    #[error(transparent)]
    Target(ConfigError),
}
impl FromStr for Command {
    type Err = CommandError;
    fn from_str(line: &str) -> Result<Self, Self::Err> {
        let mut words = line.split_whitespace();
        let verb = words.next().unwrap_or_default();
        let argument = words.next();
        if words.next().is_some() {
            return Err(CommandError::Usage);
        }
        match (verb.to_ascii_lowercase().as_str(), argument) {
            ("status", None) => Ok(Self::Status),
            ("reload", None) => Ok(Self::Reload),
            ("disable", Some(target)) => {
                Ok(Self::Disable(target.parse().map_err(CommandError::Target)?))
            }
            ("enable", Some(target)) => {
                Ok(Self::Enable(target.parse().map_err(CommandError::Target)?))
            }
            _ => Err(CommandError::Usage),
        }
    }
}

fn load_disabled(path: &Path) -> std::io::Result<BTreeSet<TargetKey>> {
    use std::io::{BufRead as _, Read as _};
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => return Err(error),
    };
    let mut reader = std::io::BufReader::new(file);
    let mut disabled = BTreeSet::new();
    loop {
        let mut line = Vec::new();
        let _count = reader.by_ref().take(12).read_until(b'\n', &mut line)?;
        if line.is_empty() {
            break;
        }
        if line.len() == 12 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "a line is too long for a target",
            ));
        }
        let text = std::str::from_utf8(&line)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?
            .trim();
        if text.is_empty() {
            continue;
        }
        let target = text
            .parse()
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let _present = disabled.insert(target);
    }
    Ok(disabled)
}

fn save_disabled(path: &Path, disabled: &BTreeSet<TargetKey>) -> Result<(), durable_file::Error> {
    use std::fmt::Write as _;
    let mut body = String::new();
    for target in disabled {
        let _written = writeln!(body, "{target}");
    }
    durable_file::replace(path, body, Access::Standard)
}

/// A target that has stopped, and what it did.
#[derive(Debug)]
pub struct TargetCompletion {
    /// The target.
    pub target: TargetKey,
    /// What it saved and what failed, or that its task panicked.
    pub result: Result<TargetSummary, tokio::task::JoinError>,
}

/// What the recorder answers to a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The command was carried out. The text says what is so now.
    Done(String),
    /// The command was refused, or a part of it failed. The text says why, and
    /// what was done all the same.
    Failed(String),
}

#[cfg(unix)]
impl Answer {
    /// The answer as it goes through the socket.
    fn to_message(&self) -> String {
        match self {
            Self::Done(text) => format!("ok\n{text}\n"),
            Self::Failed(text) => format!("error\n{text}\n"),
        }
    }

    /// Read what came through the socket. `None` for a part of an answer.
    fn from_message(message: &str) -> Option<Self> {
        let (word, text) = message.strip_suffix('\n')?.split_once('\n')?;
        match word {
            "ok" => Some(Self::Done(text.to_owned())),
            "error" => Some(Self::Failed(text.to_owned())),
            _ => None,
        }
    }
}

/// The answer to a command, and the targets that stopped before it was given.
#[derive(Debug)]
pub struct CommandResponse {
    /// The answer for the one who sent the command.
    pub answer: Answer,
    /// The targets that have stopped since the last command.
    pub completions: Vec<TargetCompletion>,
}

#[derive(Debug)]
struct RunningTarget {
    target: Target,
    shutdown: watch::Sender<bool>,
    join: tokio::task::JoinHandle<TargetSummary>,
    /// Whether it was told to stop.
    retiring: bool,
}

/// Runs the targets of the settings, each in a task, and carries out commands.
///
/// Call [`Self::reconcile`] every now and then: it starts a target whose old
/// task needed long to stop. End with [`Self::shutdown_all`]. Dropping tells
/// the targets to stop, but does not wait until their recordings are saved.
///
/// ```no_run
/// use std::path::Path;
/// use std::sync::Arc;
///
/// use stargazer::config::Config;
/// use stargazer::control::Coordinator;
/// use stargazer::writer::Writer;
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let settings = Path::new("stargazer.toml");
/// let config = Config::load(settings)?;
/// let writer = Writer::new(config.recordings_dir().to_owned(), config.write_wav());
/// let mut recorder = Coordinator::new(config, settings.to_owned(), Arc::new(writer))?;
/// recorder.spawn_initial();
/// tokio::signal::ctrl_c().await?;
/// for stopped in recorder.shutdown_all().await {
///     println!("{}: {} recordings", stopped.target, stopped.result?.recordings_written());
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Coordinator {
    config: Config,
    config_path: PathBuf,
    writer: Arc<Writer>,
    running: BTreeMap<TargetKey, RunningTarget>,
    disabled: BTreeSet<TargetKey>,
    completions: Vec<TargetCompletion>,
    stopping: bool,
}

impl Coordinator {
    /// Prepare the targets of `config` and read which of them are disabled.
    ///
    /// `config_path` is the settings file that [`Command::Reload`] reads.
    ///
    /// # Errors
    ///
    /// Returns an error when [`DISABLED_FILE`] exists and cannot be read, or has
    /// a line that is no target.
    pub fn new(config: Config, config_path: PathBuf, writer: Arc<Writer>) -> std::io::Result<Self> {
        let disabled = load_disabled(&config.recordings_dir.join(DISABLED_FILE))?;
        Ok(Self {
            config,
            config_path,
            writer,
            running: BTreeMap::new(),
            disabled,
            completions: Vec::new(),
            stopping: false,
        })
    }
    /// Start all targets that are neither disabled nor running. Needs a Tokio
    /// runtime.
    pub fn spawn_initial(&mut self) {
        let keys: Vec<_> = self.config.targets.iter().map(Target::key).collect();
        for key in keys {
            self.spawn_target(&key);
        }
    }
    /// How many targets are running or still stopping.
    #[must_use]
    pub fn running_len(&self) -> usize {
        self.running.len()
    }
    /// Whether a target was told to stop and has not ended yet.
    #[must_use]
    pub fn is_retiring(&self, key: &TargetKey) -> bool {
        self.running.get(key).is_some_and(|target| target.retiring)
    }

    fn spawn_target(&mut self, key: &TargetKey) {
        if self.stopping || self.disabled.contains(key) || self.running.contains_key(key) {
            return;
        }
        let Some(target) = self
            .config
            .targets
            .iter()
            .find(|target| target.key() == *key)
            .cloned()
        else {
            return;
        };
        let (shutdown, receiver) = watch::channel(false);
        let join = tokio::spawn(crate::session::record_target(
            target.clone(),
            self.config.callsign,
            self.config.local_module,
            self.config.capture_limit,
            self.config.concurrent_capture_limit,
            self.writer.clone(),
            receiver,
        ));
        let _previous = self.running.insert(
            key.clone(),
            RunningTarget {
                target,
                shutdown,
                join,
                retiring: false,
            },
        );
    }

    async fn stop_target(&mut self, key: &TargetKey) {
        let Some(running) = self.running.get_mut(key) else {
            return;
        };
        running.retiring = true;
        let _delivered = running.shutdown.send(true);
        let _ended_in_time = tokio::time::timeout(DRAIN_TIMEOUT, self.join(key)).await;
    }

    /// Wait for the end of a task and keep its result. The task stays in
    /// `running` until then, also when this call is cancelled.
    async fn join(&mut self, key: &TargetKey) {
        let Some(running) = self.running.get_mut(key) else {
            return;
        };
        let result = (&mut running.join).await;
        let _joined = self.running.remove(key);
        self.completions.push(TargetCompletion {
            target: key.clone(),
            result,
        });
    }

    /// Return the targets that have ended since the last call, and start those
    /// that waited for the end of their old task. Does not wait for a target.
    pub async fn reconcile(&mut self) -> Vec<TargetCompletion> {
        self.collect_finished().await;
        std::mem::take(&mut self.completions)
    }

    async fn collect_finished(&mut self) {
        let keys: Vec<_> = self
            .running
            .iter()
            .filter(|(_, target)| target.join.is_finished())
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            self.join(&key).await;
        }
        self.spawn_initial();
    }

    /// Carry out a command.
    ///
    /// Disabling a target and removing one from the settings waits up to six
    /// seconds for its end, until its recordings are saved and the link is
    /// closed. A target that needs longer ends later, and starts again only
    /// then. What the command has changed stays so if this call is cancelled.
    pub async fn handle(&mut self, command: Command) -> CommandResponse {
        self.collect_finished().await;
        let answer = match command {
            Command::Status => Answer::Done(self.status_text()),
            Command::Disable(target) => self.disable(&target).await,
            Command::Enable(target) => self.enable(&target),
            Command::Reload => self.reload().await,
        };
        CommandResponse {
            answer,
            completions: std::mem::take(&mut self.completions),
        }
    }

    async fn disable(&mut self, key: &TargetKey) -> Answer {
        if !self.is_configured(key) && !self.running.contains_key(key) {
            return unknown_target(key);
        }
        let _inserted = self.disabled.insert(key.clone());
        let saved = self.save_disabled();
        self.stop_target(key).await;
        let state = if self.is_retiring(key) {
            "is disabled and still stopping"
        } else {
            "is disabled"
        };
        switched(key, state, saved)
    }

    fn enable(&mut self, key: &TargetKey) -> Answer {
        if !self.is_configured(key) {
            return unknown_target(key);
        }
        let _removed = self.disabled.remove(key);
        let saved = self.save_disabled();
        self.spawn_target(key);
        let state = if self.is_retiring(key) {
            "is enabled and starts when it has stopped"
        } else {
            "is enabled"
        };
        switched(key, state, saved)
    }

    fn is_configured(&self, key: &TargetKey) -> bool {
        self.config
            .targets
            .iter()
            .any(|target| target.key() == *key)
    }

    fn save_disabled(&self) -> Result<(), durable_file::Error> {
        save_disabled(
            &self.config.recordings_dir.join(DISABLED_FILE),
            &self.disabled,
        )
    }

    fn status_text(&self) -> String {
        let mut keys: BTreeSet<_> = self.config.targets.iter().map(Target::key).collect();
        keys.extend(self.running.keys().cloned());
        keys.into_iter()
            .map(|key| {
                let state = if self.is_retiring(&key) {
                    "stopping"
                } else if self.disabled.contains(&key) {
                    "disabled"
                } else if self.running.contains_key(&key) {
                    "running"
                } else {
                    "starting"
                };
                format!("{key} {state}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn reload(&mut self) -> Answer {
        let new = match Config::load(&self.config_path) {
            Ok(config) => config,
            Err(error) => {
                return Answer::Failed(format!("the targets stay as they are: {error}"));
            }
        };
        let mut notes = Vec::new();
        if new.callsign != self.config.callsign
            || new.local_module != self.config.local_module
            || new.recordings_dir != self.config.recordings_dir
            || new.write_wav != self.config.write_wav
            || new.capture_limit != self.config.capture_limit
            || new.concurrent_capture_limit != self.config.concurrent_capture_limit
        {
            notes.push("the other changes need a restart of the recorder".to_owned());
        }
        self.config.targets = new.targets;
        let stop: Vec<_> = self
            .running
            .iter()
            .filter(|(_, running)| !self.config.targets.contains(&running.target))
            .map(|(key, _)| key.clone())
            .collect();
        for key in stop {
            self.stop_target(&key).await;
            notes.push(if self.is_retiring(&key) {
                format!("stopping {key}")
            } else {
                format!("stopped {key}")
            });
        }
        let start: Vec<_> = self
            .config
            .targets
            .iter()
            .map(Target::key)
            .filter(|key| !self.running.contains_key(key) && !self.disabled.contains(key))
            .collect();
        for key in start {
            self.spawn_target(&key);
            notes.push(format!("started {key}"));
        }
        if notes.is_empty() {
            notes.push("no target changed".to_owned());
        }
        Answer::Done(format!("reloaded: {}", notes.join("; ")))
    }

    /// Stop all targets, and wait until their recordings are saved and their
    /// links closed. No target starts after this.
    ///
    /// There is no time limit, since a slow disk may need long. If this call is
    /// cancelled, a second one waits for the rest.
    pub async fn shutdown_all(&mut self) -> Vec<TargetCompletion> {
        self.stopping = true;
        for target in self.running.values_mut() {
            target.retiring = true;
            let _delivered = target.shutdown.send(true);
        }
        let keys: Vec<_> = self.running.keys().cloned().collect();
        for key in keys {
            self.join(&key).await;
        }
        std::mem::take(&mut self.completions)
    }
}
impl Drop for Coordinator {
    fn drop(&mut self) {
        for target in self.running.values() {
            let _delivered = target.shutdown.send(true);
        }
    }
}

fn unknown_target(key: &TargetKey) -> Answer {
    Answer::Failed(format!(
        "the recorder has no target {key}; `stargazer ctl status` lists its targets"
    ))
}

/// The answer for a target that was switched on or off. A failed save is a
/// failure, since the target is switched back at the next start.
fn switched(key: &TargetKey, state: &str, saved: Result<(), durable_file::Error>) -> Answer {
    match saved {
        Ok(()) => Answer::Done(format!("{key} {state}")),
        Err(error) => Answer::Failed(format!(
            "{key} {state}, but only until the recorder restarts: {error}"
        )),
    }
}

/// A recordings directory with too long a path for the control socket in it.
#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
#[error(
    "recordings_dir {} is {excess} bytes too long, since systems limit the path of \
     the control socket in it; choose a shorter one",
    directory.display()
)]
pub struct DirectoryTooLong {
    directory: PathBuf,
    excess: usize,
}

/// The path of the control socket in a recordings directory.
///
/// # Errors
///
/// Returns an error if the path is longer than the system allows for a socket,
/// which is 103 bytes on macOS and 107 bytes on Linux.
#[cfg(unix)]
pub fn socket_path(recordings_dir: &Path) -> Result<PathBuf, DirectoryTooLong> {
    use std::os::unix::net::SocketAddr;

    let path = recordings_dir.join(SOCKET_FILE);
    let length = path.as_os_str().len();
    // The standard library knows the limit of the system, but does not tell it.
    let excess = (0..length)
        .take_while(|excess| SocketAddr::from_pathname("x".repeat(length - excess)).is_err())
        .count();
    if excess == 0 {
        return Ok(path);
    }
    Err(DirectoryTooLong {
        directory: recordings_dir.to_owned(),
        excess,
    })
}

/// A command that came through the socket.
#[cfg(unix)]
#[derive(Debug)]
pub struct CommandRequest {
    /// The command.
    pub command: Command,
    /// Where the answer goes. Its receiver is gone when the client did not wait.
    pub reply: oneshot::Sender<Answer>,
}

/// Why a command to a recorder was not carried out, or not completely.
#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
pub enum RequestError {
    /// No recorder listens at the socket, or the connection broke.
    #[error("no answer from a recorder at {}: {source}", socket.display())]
    Connection {
        /// The socket.
        socket: PathBuf,
        /// What the system reports.
        source: std::io::Error,
    },
    /// The recorder closed the connection without a complete answer, as it does
    /// when it ends or serves 32 clients already.
    #[error(
        "the recorder closed the connection without an answer; \
         `stargazer ctl status` shows the state of its targets"
    )]
    NoAnswer,
    /// The recorder did not answer within ten seconds. It may still carry the
    /// command out.
    #[error(
        "the recorder did not answer within 10 seconds; \
         `stargazer ctl status` shows the state of its targets"
    )]
    Timeout,
    /// The recorder refused the command, or a part of it failed. These are its
    /// words.
    #[error("{0}")]
    Failed(String),
}

/// Send a command to the recorder that listens at `socket`, and return its
/// answer.
///
/// # Errors
///
/// Returns [`RequestError::Failed`] when the answer is [`Answer::Failed`], and
/// another [`RequestError`] when no answer came.
#[cfg(unix)]
pub async fn request(socket: &Path, command: &Command) -> Result<String, RequestError> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let exchange = async {
        let mut stream = tokio::net::UnixStream::connect(socket).await?;
        stream.write_all(format!("{command}\n").as_bytes()).await?;
        let mut message = String::new();
        let _length = stream
            .take(MAX_ANSWER_BYTES)
            .read_to_string(&mut message)
            .await?;
        Ok(message)
    };
    let message = tokio::time::timeout(REQUEST_TIMEOUT, exchange)
        .await
        .map_err(|_elapsed| RequestError::Timeout)?
        .map_err(|source| RequestError::Connection {
            socket: socket.to_path_buf(),
            source,
        })?;
    match Answer::from_message(&message) {
        Some(Answer::Done(text)) => Ok(text),
        Some(Answer::Failed(text)) => Err(RequestError::Failed(text)),
        None => Err(RequestError::NoAnswer),
    }
}

/// Why it is not known whether a recorder listens at a socket.
#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    /// The connection did not come about within two seconds.
    #[error("no answer within two seconds")]
    Deadline,
    /// The system reports another error than a missing or a deserted socket.
    #[error("{0}")]
    Io(#[source] std::io::Error),
}

/// Whether a recorder listens at the socket `path`. Sends no command.
///
/// `false` means that the file is missing or was left over, so a new recorder
/// may remove it.
///
/// # Errors
///
/// Returns a [`ProbeError`] when it cannot tell. The socket may be in use then.
#[cfg(unix)]
pub async fn recorder_already_running(path: &Path) -> Result<bool, ProbeError> {
    match tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::UnixStream::connect(path),
    )
    .await
    {
        Ok(Ok(_stream)) => Ok(true),
        Ok(Err(error))
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(false)
        }
        Ok(Err(error)) => Err(ProbeError::Io(error)),
        Err(_) => Err(ProbeError::Deadline),
    }
}

/// Why [`serve_socket`] ended.
#[cfg(unix)]
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// The system refused a new connection eight times in a row.
    #[error("control socket: {0}")]
    Accept(#[source] std::io::Error),
    /// The task of a client panicked.
    #[error("control client: {0}")]
    Task(#[source] tokio::task::JoinError),
}

/// Take commands from the socket until the receiver of `requests` is gone.
///
/// Whoever has the receiver gives each command to [`Coordinator::handle`] and
/// sends the answer to [`CommandRequest::reply`]. Clients that still wait at
/// the end get no answer.
///
/// # Errors
///
/// Returns a [`ServerError`] when it can no longer serve clients.
#[cfg(unix)]
pub async fn serve_socket(
    listener: tokio::net::UnixListener,
    requests: mpsc::Sender<CommandRequest>,
) -> Result<(), ServerError> {
    let mut handlers = tokio::task::JoinSet::new();
    let mut accept_failures = 0_u8;
    loop {
        tokio::select! {
            biased;
            () = requests.closed() => break,
            joined = handlers.join_next(), if !handlers.is_empty() => {
                if let Some(Err(error)) = joined { return Err(ServerError::Task(error)); }
            }
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    accept_failures = 0;
                    if handlers.len() < MAX_CLIENTS {
                        let requests = requests.clone();
                        let _abort = handlers.spawn(async move { let _result = tokio::time::timeout(REQUEST_TIMEOUT, serve_client(stream, requests)).await; });
                    }
                }
                Err(error) => {
                    accept_failures += 1;
                    if accept_failures >= 8 { return Err(ServerError::Accept(error)); }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }
    handlers.abort_all();
    while handlers.join_next().await.is_some() {}
    Ok(())
}

#[cfg(unix)]
async fn serve_client(
    mut stream: tokio::net::UnixStream,
    requests: mpsc::Sender<CommandRequest>,
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut bytes = Vec::with_capacity(MAX_COMMAND_BYTES);
    let mut byte = [0];
    loop {
        if stream.read(&mut byte).await? == 0 || byte == *b"\n" {
            break;
        }
        if bytes.len() == MAX_COMMAND_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "control command exceeds 128 bytes",
            ));
        }
        bytes.push(
            *byte
                .first()
                .ok_or_else(|| std::io::Error::other("read buffer"))?,
        );
    }
    let line = std::str::from_utf8(&bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let answer = match line.parse::<Command>() {
        Err(error) => Answer::Failed(error.to_string()),
        Ok(command) => {
            let (reply, receiver) = oneshot::channel();
            let sent = requests.send(CommandRequest { command, reply }).await;
            let answer = match sent {
                Ok(()) => receiver.await.ok(),
                Err(_closed) => None,
            };
            answer.unwrap_or_else(|| Answer::Failed("the recorder is ending".to_owned()))
        }
    };
    stream.write_all(answer.to_message().as_bytes()).await?;
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(unix))]
    use tokio::sync::oneshot;
    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn config(
        path: &Path,
        recordings: &Path,
        host: &str,
        port: u16,
        reflector: &str,
    ) -> std::io::Result<()> {
        std::fs::write(
            path,
            format!(
                "callsign = \"W1AW\"\nmax_capture_seconds = 60\nmax_concurrent_captures = 4\nwrite_wav = false\nrecordings_dir = {:?}\n[[record]]\nreflector = {reflector:?}\nprotocol = \"dextra\"\nhost = {host:?}\nport = {port}\nmodules = [\"C\"]\n",
                recordings.to_string_lossy()
            ),
        )
    }

    /// A registry with the configured target `XRF001-C` and no task.
    fn one_target(directory: &Path) -> Result<(Coordinator, Target), Box<dyn std::error::Error>> {
        let path = directory.join("stargazer.toml");
        config(&path, directory, "127.0.0.1", 1, "XRF001")?;
        let writer = Arc::new(Writer::new(directory.to_path_buf(), false));
        let registry = Coordinator::new(Config::load(&path)?, path, writer)?;
        let target = registry.config.targets.first().ok_or("target")?.clone();
        Ok((registry, target))
    }

    /// Adds the running task of a target.
    fn insert(
        registry: &mut Coordinator,
        target: Target,
        join: tokio::task::JoinHandle<TargetSummary>,
    ) {
        let (shutdown, _receiver) = watch::channel(false);
        let _previous = registry.running.insert(
            target.key(),
            RunningTarget {
                target,
                shutdown,
                join,
                retiring: false,
            },
        );
    }

    #[test]
    fn commands_validate_syntax_and_path_identity() -> TestResult {
        assert_eq!(" status ".parse::<Command>()?, Command::Status);
        assert_eq!("reload".parse::<Command>()?, Command::Reload);
        assert_eq!(
            "disable ref030-c".parse::<Command>()?,
            Command::Disable("REF030-C".parse()?)
        );
        assert_eq!(
            "enable REF054-C".parse::<Command>()?,
            Command::Enable("REF054-C".parse()?)
        );
        for invalid in [
            "explode",
            "disable",
            "disable a b",
            "",
            "disable ../..-C",
            "enable CON-C",
        ] {
            assert!(invalid.parse::<Command>().is_err(), "{invalid}");
        }
        for command in [
            Command::Status,
            Command::Disable("REF030-C".parse()?),
            Command::Enable("REF030-C".parse()?),
            Command::Reload,
        ] {
            assert_eq!(
                command.to_string().parse::<Command>()?,
                command,
                "the text that is sent"
            );
        }
        Ok(())
    }

    /// The text of a refusal.
    fn refusal(response: CommandResponse) -> Result<String, Box<dyn std::error::Error>> {
        match response.answer {
            Answer::Failed(text) => Ok(text),
            Answer::Done(text) => Err(format!("this is no refusal: {text}").into()),
        }
    }

    #[tokio::test]
    async fn an_unknown_target_and_damaged_settings_are_refused() -> TestResult {
        let directory = tempfile::tempdir()?;
        std::fs::write(directory.path().join(DISABLED_FILE), "XRF001-C\n")?;
        let (mut registry, target) = one_target(directory.path())?;
        for command in ["disable REF030-C", "enable REF030-C"] {
            let text = refusal(registry.handle(command.parse()?).await)?;
            assert!(
                text.starts_with("the recorder has no target REF030-C"),
                "{command}: {text}"
            );
        }

        std::fs::write(&registry.config_path, "callsign = \"")?;
        let text = refusal(registry.handle(Command::Reload).await)?;
        assert!(
            text.starts_with("the targets stay as they are: ") && text.contains("stargazer.toml"),
            "{text}"
        );
        assert_eq!(registry.config.targets, [target], "the targets stay");
        assert_eq!(registry.running_len(), 0, "the target is still disabled");
        Ok(())
    }

    #[tokio::test]
    async fn a_target_that_is_switched_only_until_the_restart_is_a_failure() -> TestResult {
        let directory = tempfile::tempdir()?;
        let (mut registry, target) = one_target(directory.path())?;
        let file = directory.path().join(DISABLED_FILE);
        std::fs::create_dir(&file)?;
        let text = refusal(registry.handle(Command::Disable(target.key())).await)?;
        assert!(
            text.starts_with("XRF001-C is disabled, but only until the recorder restarts: "),
            "{text}"
        );
        assert_eq!(registry.running_len(), 0, "the target has stopped");

        std::fs::remove_dir(&file)?;
        let answer = registry.handle(Command::Disable(target.key())).await.answer;
        assert_eq!(
            answer,
            Answer::Done("XRF001-C is disabled".to_owned()),
            "the file can be written again"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn an_answer_goes_through_the_socket_as_it_is() {
        for answer in [
            Answer::Done("REF030-C running\nREF030-D disabled".to_owned()),
            Answer::Failed("two\nlines".to_owned()),
            Answer::Done(String::new()),
        ] {
            let message = answer.to_message();
            assert_eq!(
                Answer::from_message(&message),
                Some(answer),
                "read again: {message:?}"
            );
        }
        for message in ["", "ok", "ok\n", "error\ncut", "REF030-C running\n\n"] {
            assert_eq!(Answer::from_message(message), None, "{message:?}");
        }
    }

    #[tokio::test]
    async fn coordinator_disable_enable_and_endpoint_reload_join_old_tasks() -> TestResult {
        let directory = tempfile::tempdir()?;
        let recordings = directory.path().join("recordings");
        std::fs::create_dir_all(&recordings)?;
        let path = directory.path().join("stargazer.toml");
        config(&path, &recordings, "127.0.0.1", 1, "XRF001")?;
        let mut registry = Coordinator::new(
            Config::load(&path)?,
            path.clone(),
            Arc::new(Writer::new(recordings.clone(), false)),
        )?;
        registry.spawn_initial();
        assert_eq!(registry.running_len(), 1);
        let key = "XRF001-C".parse::<TargetKey>()?;
        let response = registry.handle(Command::Disable(key.clone())).await;
        assert_eq!(
            response.answer,
            Answer::Done("XRF001-C is disabled".to_owned()),
            "the target has stopped"
        );
        assert_eq!(registry.running_len(), 0);
        assert_eq!(response.completions.len(), 1);
        assert!(load_disabled(&recordings.join(DISABLED_FILE))?.contains(&key));
        let _enabled = registry.handle(Command::Enable(key.clone())).await;
        assert_eq!(registry.running_len(), 1);
        assert!(!load_disabled(&recordings.join(DISABLED_FILE))?.contains(&key));
        config(&path, &recordings, "127.0.0.2", 2, "XRF001")?;
        let response = registry.handle(Command::Reload).await;
        assert_eq!(
            response.completions.len(),
            1,
            "a target with another address starts again"
        );
        assert_eq!(
            registry
                .running
                .get(&key)
                .ok_or("replacement")?
                .target
                .endpoint()
                .port
                .get(),
            2
        );
        config(&path, &recordings, "127.0.0.1", 1, "XRF002")?;
        let response = registry.handle(Command::Reload).await;
        assert_eq!(
            response.answer,
            Answer::Done("reloaded: stopped XRF001-C; started XRF002-C".to_owned()),
            "another target"
        );
        let completed = registry.shutdown_all().await;
        assert_eq!(completed.len(), 1);
        assert!(completed.iter().all(|entry| entry.result.is_ok()));
        assert_eq!(registry.running_len(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn an_ended_task_is_reported_and_its_target_starts_again() -> TestResult {
        let directory = tempfile::tempdir()?;
        let (mut registry, target) = one_target(directory.path())?;
        let key = target.key();
        let join = tokio::spawn(async { TargetSummary::default() });
        while !join.is_finished() {
            tokio::task::yield_now().await;
        }
        insert(&mut registry, target, join);
        let ended = registry.reconcile().await;
        assert!(
            matches!(ended.as_slice(), [TargetCompletion { target, result: Ok(_) }] if *target == key),
            "{ended:?}"
        );
        assert!(registry.running.contains_key(&key), "the target runs again");
        let stopped = registry.shutdown_all().await;
        assert_eq!(stopped.len(), 1, "{stopped:?}");
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_retirement_keeps_handle_and_prevents_replacement() -> TestResult {
        let directory = tempfile::tempdir()?;
        let (mut registry, target) = one_target(directory.path())?;
        let key = target.key();
        let (release, released) = oneshot::channel();
        let join = tokio::spawn(async move {
            let _released = released.await;
            TargetSummary::default()
        });
        insert(&mut registry, target, join);
        assert!(
            tokio::time::timeout(
                Duration::from_millis(1),
                registry.handle(Command::Disable(key.clone()))
            )
            .await
            .is_err()
        );
        assert!(registry.is_retiring(&key));
        let response = registry.handle(Command::Enable(key.clone())).await;
        assert_eq!(
            response.answer,
            Answer::Done("XRF001-C is enabled and starts when it has stopped".to_owned()),
            "the task has not ended"
        );
        assert_eq!(registry.running_len(), 1);
        let mut shutdown = Box::pin(registry.shutdown_all());
        assert!(
            tokio::time::timeout(Duration::from_millis(1), &mut shutdown)
                .await
                .is_err()
        );
        drop(shutdown);
        assert_eq!(registry.running_len(), 1);
        let _delivered = release.send(());
        let completed = registry.shutdown_all().await;
        assert_eq!(completed.len(), 1);
        assert!(completed.first().ok_or("completion")?.result.is_ok());
        assert_eq!(registry.running_len(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_shutdown_retains_already_joined_outcomes() -> TestResult {
        let directory = tempfile::tempdir()?;
        let (mut registry, first) = one_target(directory.path())?;
        let second = Target::new(
            crate::config::ReflectorName::new("XRF002")?,
            first.protocol().kind(),
            first.endpoint().clone(),
            first.module(),
        )?;
        let (release, released) = oneshot::channel();
        let first_join = tokio::spawn(async { TargetSummary::default() });
        let second_join = tokio::spawn(async move {
            let _released = released.await;
            TargetSummary::default()
        });
        insert(&mut registry, first, first_join);
        insert(&mut registry, second, second_join);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), registry.shutdown_all())
                .await
                .is_err()
        );
        assert_eq!(registry.completions.len(), 1);
        assert_eq!(registry.running_len(), 1);
        let _delivered = release.send(());
        let completed = registry.shutdown_all().await;
        assert_eq!(
            completed.len(),
            2,
            "the target that had stopped before the first call was cancelled is still reported"
        );
        Ok(())
    }

    #[test]
    fn disabled_set_roundtrips_and_rejects_malformed_input() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(DISABLED_FILE);
        assert!(load_disabled(&path)?.is_empty());
        let disabled = ["REF030-C".parse()?, "REF068-B".parse()?]
            .into_iter()
            .collect();
        save_disabled(&path, &disabled)?;
        assert_eq!(load_disabled(&path)?, disabled);
        save_disabled(&path, &BTreeSet::new())?;
        assert!(load_disabled(&path)?.is_empty());
        std::fs::write(&path, "../..-C\n")?;
        assert!(load_disabled(&path).is_err());
        std::fs::write(&path, "X".repeat(1_000_000))?;
        assert!(load_disabled(&path).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_is_refused_exactly_if_the_system_refuses_the_socket() -> TestResult {
        let directory = tempfile::tempdir()?;
        let named = |length: usize| directory.path().join("x".repeat(length));
        let longest = (1..200)
            .take_while(|length| socket_path(&named(*length)).is_ok())
            .last()
            .ok_or("no directory is short enough")?;
        std::fs::create_dir(named(longest))?;
        let _socket = std::os::unix::net::UnixListener::bind(socket_path(&named(longest))?)?;

        std::fs::create_dir(named(longest + 1))?;
        let refused = std::os::unix::net::UnixListener::bind(named(longest + 1).join(SOCKET_FILE));
        assert!(refused.is_err(), "one byte more: {refused:?}");
        for excess in [1, 30] {
            let refused = socket_path(&named(longest + excess));
            assert!(
                matches!(&refused, Err(error) if error.excess == excess),
                "{excess} bytes more: {refused:?}"
            );
        }

        let sample = socket_path(Path::new(&"x".repeat(83)));
        assert!(sample.is_ok(), "the sample settings say 83: {sample:?}");
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_recorder_that_says_nothing_has_not_answered() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = socket_path(directory.path())?;
        let result = request(&path, &Command::Status).await;
        assert!(
            matches!(&result, Err(RequestError::Connection { socket, .. }) if *socket == path),
            "nobody listens: {result:?}"
        );
        let listener = tokio::net::UnixListener::bind(&path)?;
        let (result, accepted) = tokio::join!(request(&path, &Command::Status), async {
            let (mut stream, _address) = listener.accept().await?;
            tokio::io::AsyncReadExt::read_u8(&mut stream).await
        });
        assert_eq!(accepted?, b's', "the command came");
        assert!(
            matches!(
                result,
                Err(RequestError::NoAnswer | RequestError::Connection { .. })
            ),
            "the connection was closed: {result:?}"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn socket_roundtrip_and_occupied_listener_probe_are_bounded() -> TestResult {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let directory = tempfile::tempdir()?;
        let path = socket_path(directory.path())?;
        assert!(!recorder_already_running(&path).await?);
        let listener = tokio::net::UnixListener::bind(&path)?;
        assert!(
            recorder_already_running(&path).await?,
            "a recorder that does not answer yet is there, too"
        );
        let (sender, mut receiver) = mpsc::channel::<CommandRequest>(4);
        let server = tokio::spawn(serve_socket(listener, sender));
        let responder = tokio::spawn(async move {
            while let Some(request) = receiver.recv().await {
                let text = format!("got {:?}", request.command);
                let _delivered = request.reply.send(Answer::Done(text));
            }
        });
        let answer = request(&path, &Command::Disable("REF030-C".parse()?)).await?;
        assert!(answer.contains("Disable"), "{answer}");
        let mut stream = tokio::net::UnixStream::connect(&path).await?;
        stream.write_all(b"explode\n").await?;
        let mut response = String::new();
        let _count = stream.read_to_string(&mut response).await?;
        assert!(
            response.starts_with("error\nthe commands are: "),
            "{response}"
        );
        let mut stream = tokio::net::UnixStream::connect(&path).await?;
        stream.write_all(&[b'x'; MAX_COMMAND_BYTES + 1]).await?;
        let mut byte = [0];
        assert!(matches!(stream.read(&mut byte).await, Ok(0) | Err(_)));
        responder.abort();
        let _cancelled = responder.await;
        assert!(server.await?.is_ok());
        assert!(!recorder_already_running(&path).await?);
        Ok(())
    }
}
