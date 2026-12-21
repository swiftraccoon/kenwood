//! Runs a program of the host, such as QEMU, with a time limit and a limit for
//! its output.
//!
//! On Linux and macOS a program that has to be stopped is stopped together with
//! the programs that it has started, its process group. On other systems only
//! the program itself is stopped. A program that has left the group lives on,
//! and so does the thread that reads its output, until it closes the pipe.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::{EmuError, Result};

/// The time limit of [`RunLimits::default`].
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(30);
/// The limit for the output of [`RunLimits::default`]: 1 MiB.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 1_048_576;

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const DRAIN_GRACE: Duration = Duration::from_millis(500);
const READ_CHUNK_BYTES: usize = 8192;

/// When [`run_command`] stops a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunLimits {
    /// Time that the program has from its start to its end. Reading the last output
    /// can take another 500 ms, and stopping the program comes on top.
    pub deadline: Duration,
    /// Number of bytes that the program can write to its standard output and its
    /// standard error together.
    pub max_output_bytes: usize,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            deadline: DEFAULT_DEADLINE,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }
}

impl RunLimits {
    /// Take both limits.
    #[must_use]
    pub const fn new(deadline: Duration, max_output_bytes: usize) -> Self {
        Self {
            deadline,
            max_output_bytes,
        }
    }
}

/// Whether the output was read to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainStatus {
    /// It was.
    Complete,
    /// 500 ms after the end of the program, another program still held a pipe of
    /// the output open. Output can be missing.
    TimedOut,
}

/// How a program ended, and what it wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutput {
    /// Exit code, or `None` when a signal ended the program.
    pub exit_code: Option<i32>,
    /// Whether the exit code is 0, the program ended in time and the output is
    /// complete.
    pub success: bool,
    /// The standard output as text. What is no UTF-8 is replaced.
    pub stdout: String,
    /// The standard error as text. What is no UTF-8 is replaced.
    pub stderr: String,
    /// The bytes of the standard output.
    pub stdout_bytes: Vec<u8>,
    /// The bytes of the standard error.
    pub stderr_bytes: Vec<u8>,
    /// Whether the program was not at its end in time.
    pub timed_out: bool,
    /// Whether the program wrote more than it could, and the rest is missing.
    pub truncated: bool,
    /// Whether the output was read to its end.
    pub drain_status: DrainStatus,
}

/// Run a program and wait for its end.
///
/// The program gets the variables in `env` and none of the caller's, no input,
/// and the working directory of the caller if none is given. How it ended
/// stands in the [`RunOutput`]: a program that fails or has to be stopped is no
/// error of this function.
///
/// # Errors
/// Returns [`EmuError::InvalidPlan`] when `program` is empty, and
/// [`EmuError::Io`] or [`EmuError::Stream`] when the program cannot be started,
/// waited for or stopped, or when its output cannot be read.
pub fn run_command(
    program: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    working_directory: Option<&Path>,
    limits: &RunLimits,
) -> Result<RunOutput> {
    if program.as_os_str().is_empty() {
        return Err(EmuError::InvalidPlan {
            reason: "external command program is empty".to_owned(),
        });
    }
    let start = Instant::now();
    let mut command = Command::new(program);
    let _ = command.args(args);
    let _ = command.env_clear();
    let _ = command.envs(env);
    let _ = command.stdin(Stdio::null());
    let _ = command.stdout(Stdio::piped());
    let _ = command.stderr(Stdio::piped());
    if let Some(directory) = working_directory {
        let _ = command.current_dir(directory);
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::process::CommandExt;
        let _ = command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|error| EmuError::io(program, error))?;
    let readers = match spawn_readers(&mut child) {
        Ok(readers) => readers,
        Err(error) => {
            let _status = finish_child(&mut child, program, true)?;
            return Err(error);
        }
    };
    let mut capture = Capture::default();
    let result = collect(&mut child, &readers.receiver, limits, start, &mut capture);
    drop(readers.receiver);
    let terminate = match &result {
        Ok(completion) => {
            completion.failed
                || completion.timed_out
                || capture.truncated
                || completion.drain_timed_out
        }
        Err(_) => true,
    };
    let stop =
        result.as_ref().is_err() || result.as_ref().is_ok_and(|outcome| outcome.drain_timed_out);
    let exit = finish_child(&mut child, program, stop)?;
    let completion = result?;
    // A process outside the group can keep a pipe open past the drain deadline.
    if !completion.drain_timed_out {
        join_readers(readers.stdout, readers.stderr)?;
    }
    Ok(RunOutput {
        exit_code: exit.code(),
        success: exit.success() && !terminate,
        stdout: String::from_utf8_lossy(&capture.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&capture.stderr).into_owned(),
        stdout_bytes: capture.stdout,
        stderr_bytes: capture.stderr,
        timed_out: completion.timed_out,
        truncated: capture.truncated,
        drain_status: if completion.drain_timed_out {
            DrainStatus::TimedOut
        } else {
            DrainStatus::Complete
        },
    })
}

struct Readers {
    stdout: thread::JoinHandle<()>,
    stderr: thread::JoinHandle<()>,
    receiver: mpsc::Receiver<std::io::Result<Chunk>>,
}

fn spawn_readers(child: &mut Child) -> Result<Readers> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("child stdout pipe is missing"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("child stderr pipe is missing"))?;
    let (sender, receiver) = mpsc::sync_channel(8);
    let stdout_sender = sender.clone();
    let stdout = thread::Builder::new()
        .name("tmd750-emu-stdout".to_owned())
        .spawn(move || read_stream(stdout, StreamKind::Stdout, &stdout_sender))?;
    let stderr = thread::Builder::new()
        .name("tmd750-emu-stderr".to_owned())
        .spawn(move || read_stream(stderr, StreamKind::Stderr, &sender))?;
    Ok(Readers {
        stdout,
        stderr,
        receiver,
    })
}

struct Completion {
    failed: bool,
    timed_out: bool,
    drain_timed_out: bool,
}

fn collect(
    child: &mut Child,
    receiver: &mpsc::Receiver<std::io::Result<Chunk>>,
    limits: &RunLimits,
    start: Instant,
    capture: &mut Capture,
) -> Result<Completion> {
    let mut readers_done = false;
    loop {
        let status = observed_success(child)?;
        let elapsed = start.elapsed();
        let timed_out = elapsed >= limits.deadline;
        if status.is_some() || timed_out || capture.truncated {
            if status.is_none()
                && let Err(error) = stop_child(child)
            {
                let _fallback = child.kill();
                return Err(error.into());
            }
            let drain_timed_out = drain_readers(receiver, capture, limits, &mut readers_done)?;
            return Ok(Completion {
                failed: status == Some(false),
                timed_out,
                drain_timed_out,
            });
        }
        let remaining = limits.deadline.saturating_sub(elapsed).min(POLL_INTERVAL);
        if readers_done {
            thread::sleep(remaining);
            continue;
        }
        match receiver.recv_timeout(remaining) {
            Ok(chunk) => capture.push(&chunk?, limits.max_output_bytes),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => readers_done = true,
        }
    }
}

fn drain_readers(
    receiver: &mpsc::Receiver<std::io::Result<Chunk>>,
    capture: &mut Capture,
    limits: &RunLimits,
    readers_done: &mut bool,
) -> Result<bool> {
    let drain_deadline = Instant::now()
        .checked_add(DRAIN_GRACE)
        .unwrap_or_else(Instant::now);
    let mut drain_timed_out = false;
    while !*readers_done {
        let now = Instant::now();
        if now >= drain_deadline {
            drain_timed_out = true;
            break;
        }
        let remaining = drain_deadline.saturating_duration_since(now);
        match receiver.recv_timeout(remaining) {
            Ok(Ok(chunk)) => capture.push(&chunk, limits.max_output_bytes),
            Ok(Err(error)) => return Err(EmuError::Stream(error)),
            Err(RecvTimeoutError::Timeout) => {
                drain_timed_out = true;
                break;
            }
            Err(RecvTimeoutError::Disconnected) => {
                *readers_done = true;
            }
        }
    }
    Ok(drain_timed_out)
}

/// Resolve an executable path against the host `PATH` when it is a bare name.
///
/// Returns `None` when the path is missing, not a regular executable file, or
/// a bare name that no host `PATH` entry provides. On Windows an extensionless
/// name also matches the corresponding `.exe` file.
pub(crate) fn resolve_executable(program: &Path) -> Option<PathBuf> {
    if program.as_os_str().is_empty() {
        return None;
    }
    if program.is_absolute() || program.components().count() > 1 {
        return executable_candidate(program);
    }
    let path_var = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path_var) {
        let candidate = directory.join(program);
        if let Some(found) = executable_candidate(&candidate) {
            return std::path::absolute(found).ok();
        }
    }
    None
}

fn executable_candidate(path: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    if path.extension().is_none() {
        let executable = path.with_extension("exe");
        if is_executable(&executable) {
            return Some(executable);
        }
    }
    is_executable(path).then(|| path.to_path_buf())
}

#[cfg(all(windows, test))]
#[test]
fn windows_executable_suffix() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("qemu-arm.exe");
    std::fs::write(&file, [])?;
    assert_eq!(
        resolve_executable(&dir.path().join("qemu-arm")),
        Some(file.clone()),
        "implicit exe"
    );
    assert_eq!(resolve_executable(&file), Some(file), "explicit exe");
    Ok(())
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Stdout,
    Stderr,
}

#[derive(Debug)]
struct Chunk {
    kind: StreamKind,
    bytes: Vec<u8>,
}

#[derive(Debug, Default)]
struct Capture {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    total: usize,
    truncated: bool,
}

impl Capture {
    fn push(&mut self, chunk: &Chunk, max_output_bytes: usize) {
        let remaining = max_output_bytes.saturating_sub(self.total);
        let target = match chunk.kind {
            StreamKind::Stdout => &mut self.stdout,
            StreamKind::Stderr => &mut self.stderr,
        };
        if chunk.bytes.len() <= remaining {
            target.extend_from_slice(&chunk.bytes);
            self.total = self.total.saturating_add(chunk.bytes.len());
        } else {
            if let Some(prefix) = chunk.bytes.get(..remaining) {
                target.extend_from_slice(prefix);
            }
            self.total = max_output_bytes;
            self.truncated = true;
        }
    }
}

fn read_stream(
    mut reader: impl Read,
    kind: StreamKind,
    sender: &mpsc::SyncSender<std::io::Result<Chunk>>,
) {
    let mut buffer = [0_u8; READ_CHUNK_BYTES];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                let bytes = match buffer.get(..count) {
                    Some(slice) => slice.to_vec(),
                    None => break,
                };
                if sender.send(Ok(Chunk { kind, bytes })).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => {
                let _sent = sender.send(Err(error));
                break;
            }
        }
    }
}

fn join_readers(stdout: thread::JoinHandle<()>, stderr: thread::JoinHandle<()>) -> Result<()> {
    let stdout_result = stdout
        .join()
        .map_err(|_| EmuError::Stream(std::io::Error::other("stdout reader thread panicked")));
    let stderr_result = stderr
        .join()
        .map_err(|_| EmuError::Stream(std::io::Error::other("stderr reader thread panicked")));
    stdout_result.and(stderr_result)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn observed_success(child: &Child) -> std::io::Result<Option<bool>> {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let status = waitid(WaitId::Pid(Pid::from_child(child)), options)?;
    Ok(status.map(|exit| exit.exit_status() == Some(0)))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn observed_success(child: &mut Child) -> std::io::Result<Option<bool>> {
    Ok(child.try_wait()?.map(|status| status.success()))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn stop_child(child: &Child) -> std::io::Result<()> {
    use rustix::process::{Pid, Signal, kill_process_group};
    match kill_process_group(Pid::from_child(child), Signal::KILL) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        // By the time a short command's last output chunk reaches the
        // receiver, the group can have only a leader that is exiting. It
        // takes no signal then, and on a busy computer it is some time until
        // it can be waited for.
        #[cfg(target_os = "macos")]
        Err(error @ rustix::io::Errno::PERM) => {
            let start = Instant::now();
            while observed_success(child)?.is_none() {
                if start.elapsed() >= DRAIN_GRACE {
                    return Err(error.into());
                }
                thread::sleep(POLL_INTERVAL);
            }
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn stop_child(child: &mut Child) -> std::io::Result<()> {
    child.kill()
}

fn finish_child(child: &mut Child, program: &Path, terminate: bool) -> Result<ExitStatus> {
    let cleanup = if terminate { stop_child(child) } else { Ok(()) };
    if cleanup.is_err() {
        let _fallback = child.kill();
    }
    let status = child.wait().map_err(|error| EmuError::io(program, error))?;
    cleanup.map_err(|error| EmuError::io(program, error))?;
    Ok(status)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn reader_forwards_pipe_failure() -> TestResult {
        struct FailedPipe;
        impl Read for FailedPipe {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        read_stream(FailedPipe, StreamKind::Stderr, &sender);
        assert!(
            matches!(receiver.try_recv()?, Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe),
            "pipe failure is reported"
        );
        Ok(())
    }

    #[test]
    fn run_command_clears_the_environment() -> TestResult {
        let mut env = BTreeMap::new();
        let _previous = env.insert("ONLY_VALUE".to_owned(), "present".to_owned());
        let output = run_command(
            Path::new("/bin/sh"),
            &["-c".to_owned(), "env".to_owned()],
            &env,
            None,
            &RunLimits::default(),
        )?;
        assert!(output.success, "env command succeeds: {output:?}");
        assert!(
            output.stdout.contains("ONLY_VALUE=present"),
            "explicit environment is present: {}",
            output.stdout
        );
        assert!(
            !output.stdout.contains("HOME="),
            "host HOME is cleared: {}",
            output.stdout
        );
        Ok(())
    }

    #[test]
    fn run_command_classifies_exit_failure() -> TestResult {
        let output = run_command(
            Path::new("/bin/sh"),
            &["-c".to_owned(), "exit 7".to_owned()],
            &BTreeMap::new(),
            None,
            &RunLimits::default(),
        )?;
        assert_eq!(output.exit_code, Some(7), "exit code is reported");
        assert!(!output.success, "non-zero exit is a failure");
        assert!(!output.timed_out, "non-zero exit is not a timeout");
        Ok(())
    }

    #[test]
    fn run_command_enforces_the_deadline() -> TestResult {
        let output = run_command(
            Path::new("/bin/sleep"),
            &["5".to_owned()],
            &BTreeMap::new(),
            None,
            &RunLimits::new(Duration::from_millis(100), 1024),
        )?;
        assert!(output.timed_out, "sleep exceeds the deadline");
        assert!(!output.success, "timeout is a failure");
        Ok(())
    }

    #[test]
    fn run_command_limits_combined_output() -> TestResult {
        let output = run_command(
            Path::new("/bin/sh"),
            &[
                "-c".to_owned(),
                "printf '%01000d' 0; printf '%01000d' 0 >&2".to_owned(),
            ],
            &BTreeMap::new(),
            None,
            &RunLimits::new(Duration::from_secs(5), 100),
        )?;
        assert!(output.truncated, "combined output exceeds the limit");
        assert!(!output.success, "truncated output is a failure");
        assert!(
            output.stdout.len() + output.stderr.len() <= 100,
            "captured output stays within the limit"
        );
        Ok(())
    }

    #[test]
    fn output_cap_counts_raw_bytes_before_lossy_conversion() -> TestResult {
        let output = run_command(
            Path::new("/bin/sh"),
            &["-c".to_owned(), "printf '\\377'".to_owned()],
            &BTreeMap::new(),
            None,
            &RunLimits::new(Duration::from_secs(5), 1),
        )?;
        assert!(output.success, "one raw byte fits the cap: {output:?}");
        assert!(!output.truncated, "one raw byte does not exceed the cap");
        assert_eq!(output.stdout_bytes, vec![0xff], "raw byte is retained");
        assert_eq!(
            output.stdout, "\u{fffd}",
            "lossy rendering expands the byte"
        );
        let stderr = run_command(
            Path::new("/bin/sh"),
            &["-c".to_owned(), "printf '\\376' >&2".to_owned()],
            &BTreeMap::new(),
            None,
            &RunLimits::new(Duration::from_secs(5), 1),
        )?;
        assert!(stderr.success, "one raw stderr byte fits: {stderr:?}");
        assert_eq!(
            stderr.stderr_bytes,
            vec![0xfe],
            "raw stderr byte is retained"
        );
        assert_eq!(stderr.stderr, "\u{fffd}", "lossy stderr rendering");
        Ok(())
    }

    #[test]
    fn output_cap_truncates_only_beyond_limit() -> TestResult {
        let exact = run_command(
            Path::new("/bin/sh"),
            &["-c".to_owned(), "printf 'abc'".to_owned()],
            &BTreeMap::new(),
            None,
            &RunLimits::new(Duration::from_secs(5), 3),
        )?;
        assert!(exact.success, "exact cap is success: {exact:?}");
        assert!(!exact.truncated, "reaching the cap is not truncation");
        assert_eq!(exact.stdout_bytes, b"abc".to_vec(), "all bytes retained");
        let over = run_command(
            Path::new("/bin/sh"),
            &["-c".to_owned(), "printf 'abcd'".to_owned()],
            &BTreeMap::new(),
            None,
            &RunLimits::new(Duration::from_secs(5), 3),
        )?;
        assert!(!over.success, "loss beyond the cap is a failure");
        assert!(over.truncated, "loss beyond the cap sets truncated");
        assert_eq!(over.stdout_bytes, b"abc".to_vec(), "prefix retained");
        Ok(())
    }

    #[test]
    fn run_command_reports_drain_timeout_and_kills_descendants() -> TestResult {
        let output = run_command(
            Path::new("/bin/sh"),
            &["-c".to_owned(), "(/bin/sleep 5) & exit 0".to_owned()],
            &BTreeMap::new(),
            None,
            &RunLimits::new(Duration::from_secs(5), 1024),
        )?;
        assert!(
            matches!(output.drain_status, DrainStatus::TimedOut),
            "grandchild holds the pipe past the grace period: {output:?}"
        );
        assert!(!output.truncated, "drain timeout is not byte truncation");
        assert!(!output.success, "incomplete drain is a failure");
        assert!(!output.timed_out, "child exited before the deadline");
        Ok(())
    }

    #[test]
    fn run_command_timeout_kills_descendants() -> TestResult {
        let output = run_command(
            Path::new("/bin/sh"),
            &["-c".to_owned(), "/bin/sleep 5 & wait".to_owned()],
            &BTreeMap::new(),
            None,
            &RunLimits::new(Duration::from_millis(100), 1024),
        )?;
        assert!(output.timed_out, "shell exceeds the deadline: {output:?}");
        assert!(!output.success, "timeout is a failure");
        assert!(
            matches!(output.drain_status, DrainStatus::Complete),
            "group termination closes the pipes: {output:?}"
        );
        Ok(())
    }

    #[test]
    fn run_command_uses_working_directory() -> TestResult {
        let temp = tempfile::tempdir()?;
        let output = run_command(
            Path::new("/bin/pwd"),
            &[],
            &BTreeMap::new(),
            Some(temp.path()),
            &RunLimits::default(),
        )?;
        assert!(output.success, "pwd succeeds: {output:?}");
        let expected = std::fs::canonicalize(temp.path())?;
        let actual = std::fs::canonicalize(output.stdout.trim_end())?;
        assert_eq!(actual, expected, "child runs in the requested directory");
        Ok(())
    }
}
