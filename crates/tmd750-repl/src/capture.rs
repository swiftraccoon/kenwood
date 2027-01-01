//! The files that a command writes about its work with the radio, and the
//! transport that records into them.
//!
//! They hold every byte sent and received, and so callsigns, messages and
//! positions. A capture directory is always a new one; on Unix it has the mode
//! 0700 and its files 0600, on Windows both are like any other. Transcripts and
//! journals are created before the radio is opened and grow in place. The
//! report is saved whole at the end: a directory without one belongs to a
//! program that was killed or could not save it. The fields of all files are in
//! `REPORTS.md` of this crate.

use std::error::Error as StdError;
use std::fs::File;
use std::io::{self, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use durable_file::Access;
use kenwood_transport::{Transport, TransportError};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::task::JoinHandle;

#[cfg(test)]
mod recording_tests;

/// The first transcript of every capture.
const TRANSCRIPT: &str = "transcript.jsonl";

/// A recorded error: its display text plus its complete source chain.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Failure {
    /// Display text of the failed operation.
    pub(super) message: String,
    /// Backend causes ordered from the immediate source to the root cause.
    pub(super) causes: Vec<String>,
}

impl Failure {
    /// Build a `Failure` from `error`, walking `source()` to the root cause.
    pub(super) fn from_error(error: &(dyn StdError + 'static)) -> Self {
        let mut causes = Vec::new();
        let mut source = error.source();
        while let Some(cause) = source {
            causes.push(cause.to_string());
            source = cause.source();
        }
        Self {
            message: error.to_string(),
            causes,
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)?;
        let mut said = &self.message;
        for cause in &self.causes {
            // Some errors name their source in their own text.
            if !said.ends_with(cause.as_str()) {
                write!(formatter, ": {cause}")?;
            }
            said = cause;
        }
        Ok(())
    }
}

/// What wrote a capture, which the name of its default directory says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CaptureKind {
    /// An `mcp` command, except the reads over native Bluetooth.
    Mcp,
    /// `dstar start` or `dstar probe`, which write backups and no transcript.
    Dstar,
    /// A CAT session, `mcp probe` or `mcp backup` over native Bluetooth.
    NativeBluetooth,
}

impl CaptureKind {
    fn directory_name(self) -> String {
        let prefix = match self {
            Self::Mcp => "tmd750-mcp",
            Self::Dstar => "tmd750-dstar",
            Self::NativeBluetooth => "tmd750-native-bluetooth",
        };
        format!(
            "{prefix}-{}-{}",
            OffsetDateTime::now_utc().unix_timestamp_nanos(),
            std::process::id()
        )
    }
}

/// The new directory of a capture, with its first transcript.
#[derive(Debug)]
pub(super) struct Artifacts {
    /// The directory.
    pub(super) directory: PathBuf,
    /// The transcript `transcript.jsonl` in it.
    pub(super) transcript: Recorder<File>,
}

impl Artifacts {
    /// Create the directory, as [`create_directory`] does, and `transcript.jsonl`
    /// before the radio is opened.
    pub(super) fn create(
        kind: CaptureKind,
        requested: Option<&Path>,
        cancelled: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let directory = create_directory(kind, requested)?;
        let transcript = Recorder::create(&directory, TRANSCRIPT, cancelled)?;
        Ok(Self {
            directory,
            transcript,
        })
    }

    /// Create `post-exit-transcript.jsonl` for the connection opened after the
    /// MCP exit, before that connection exists.
    pub(super) fn reserve_post_exit(
        &self,
        cancelled: Arc<AtomicBool>,
    ) -> io::Result<Recorder<File>> {
        Recorder::create(&self.directory, "post-exit-transcript.jsonl", cancelled)
    }
}

/// Create the new directory of a capture, and return its path.
///
/// `requested` names a directory that does not exist yet, in one that does.
/// Without it the directory gets a name of its own under `captures/`, which is
/// created when it is missing. The error names the path.
pub(super) fn create_directory(kind: CaptureKind, requested: Option<&Path>) -> io::Result<PathBuf> {
    match requested {
        Some(path) => {
            durable_file::create_directory(path, Access::Private)?;
            Ok(path.to_owned())
        }
        None => create_default_directory(&kind.directory_name()),
    }
}

/// Create a directory `captures/<name>-<number>` with the first free number.
fn create_default_directory(name: &str) -> io::Result<PathBuf> {
    let base = Path::new("captures");
    durable_file::create_directories(base, Access::Private)?;
    for suffix in 0..1024 {
        let directory = base.join(format!("{name}-{suffix}"));
        match durable_file::create_directory(&directory, Access::Private) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not reserve a unique capture directory",
    ))
}

/// Save `report` as indented JSON in a new file that is complete as soon as it
/// has its name.
///
/// A file that exists is never overwritten. On Unix the file has the mode 0600
/// and is on the disk when this returns. The error names the path.
pub(super) fn save_report(path: &Path, report: &impl Serialize) -> io::Result<()> {
    let mut document = serde_json::to_vec_pretty(report)?;
    document.push(b'\n');
    durable_file::create_new(path, document, Access::Private)?;
    Ok(())
}

/// One recorded transport operation.
///
/// `Requested` variants are written before the operation is dispatched, so
/// they record what was attempted, not what the radio received.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Event<'a> {
    /// An open of this endpoint was dispatched at this baud.
    OpenRequested { path: &'a str, baud: NonZeroU32 },
    /// The open returned a host handle.
    OpenCompleted,
    /// The open returned no handle.
    OpenFailed { error: Failure },
    /// Bytes supplied to the transport, recorded before dispatch.
    WriteRequested { bytes: &'a [u8] },
    /// The transport accepted and flushed the entire requested write.
    WriteCompleted,
    /// The transport failed; it cannot report a partial write count.
    WriteFailed { error: Failure },
    /// Bytes actually returned from a read.
    ReadCompleted { bytes: &'a [u8] },
    /// The read failed.
    ReadFailed { error: Failure },
    /// The transport violated the read-count contract.
    InvalidReadCount { count: usize, capacity: usize },
    /// Requested serial baud change.
    BaudRequested { baud: u32 },
    /// The serial baud change succeeded.
    BaudCompleted,
    /// The serial baud change failed.
    BaudFailed { error: Failure },
    /// A close was dispatched; it sends no radio protocol request.
    CloseRequested,
    /// The close completed.
    CloseCompleted,
    /// The close failed.
    CloseFailed { error: Failure },
}

#[derive(Debug, Serialize)]
struct Record<E> {
    sequence: u64,
    utc_unix_nanoseconds: String,
    elapsed_microseconds: u128,
    event: E,
}

/// Writes one JSON line per event to `writer`.
///
/// After the first failure nothing more is recorded, and the shared flag is set
/// so that the callers send no further command. They can still close the
/// connection.
#[derive(Debug)]
pub(super) struct Recorder<W> {
    writer: W,
    started: Instant,
    events: u64,
    error: Option<Failure>,
    source: Option<Arc<io::Error>>,
    cancelled: Arc<AtomicBool>,
    filename: &'static str,
    background: BackgroundSync,
}

/// The first failure to record, which every later operation returns.
#[derive(Debug)]
struct CaptureBoundaryError {
    context: &'static str,
    source: Arc<io::Error>,
}

impl std::fmt::Display for CaptureBoundaryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.context, self.source)
    }
}

impl StdError for CaptureBoundaryError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        let cause = self
            .source
            .get_ref()
            .unwrap_or_else(|| self.source.as_ref());
        Some(cause)
    }
}

impl<W: Write> Recorder<W> {
    #[cfg(test)]
    fn new(writer: W, cancelled: Arc<AtomicBool>) -> Self {
        Self::named(writer, cancelled, TRANSCRIPT)
    }

    /// Record into `writer`, which `summary` calls `filename`.
    pub(super) fn named(writer: W, cancelled: Arc<AtomicBool>, filename: &'static str) -> Self {
        Self {
            writer,
            started: Instant::now(),
            events: 0,
            error: None,
            source: None,
            cancelled,
            filename,
            background: BackgroundSync::default(),
        }
    }

    /// Serialize `event` as one JSON line and flush it.
    pub(super) fn record(&mut self, event: impl Serialize) {
        if self.error.is_some() {
            return;
        }
        let record = Record {
            sequence: self.events,
            utc_unix_nanoseconds: OffsetDateTime::now_utc().unix_timestamp_nanos().to_string(),
            elapsed_microseconds: self.started.elapsed().as_micros(),
            event,
        };
        match self.write_record(&record) {
            Ok(()) => self.events += 1,
            Err(error) => {
                let _retained = self.fail(error);
            }
        }
    }

    pub(super) fn fail(&mut self, error: io::Error) -> io::Error {
        let kind = error.kind();
        let source = Arc::new(error);
        if self.error.is_none() {
            self.error = Some(Failure::from_error(source.as_ref()));
            self.source = Some(Arc::clone(&source));
        }
        self.cancelled.store(true, Ordering::Relaxed);
        io::Error::new(
            kind,
            CaptureBoundaryError {
                context: "capture operation failed",
                source,
            },
        )
    }

    fn write_record(&mut self, record: &impl Serialize) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(record)?;
        bytes.push(b'\n');
        self.writer.write_all(&bytes)?;
        self.writer.flush()
    }

    /// Summarize the transcript: its file, event count, and first failure.
    pub(super) fn summary(&self) -> TranscriptSummary {
        TranscriptSummary {
            file: self.filename,
            complete: self.error.is_none(),
            events: self.events,
            error: self.error.clone(),
        }
    }

    /// Return an error when any earlier record or synchronization failed.
    pub(super) fn ensure_complete(&self) -> io::Result<()> {
        self.require_complete("cannot accept an incomplete transcript")
    }

    fn require_complete(&self, context: &'static str) -> io::Result<()> {
        self.source.as_ref().map_or(Ok(()), |source| {
            Err(io::Error::new(
                source.kind(),
                CaptureBoundaryError {
                    context,
                    source: Arc::clone(source),
                },
            ))
        })
    }
}

impl Recorder<File> {
    /// Create the file `filename` in `directory` and record into it.
    ///
    /// A file that exists is never opened. On Unix the new one has the mode
    /// 0600, and its name is on the disk when this returns. The error names the
    /// path.
    pub(super) fn create(
        directory: &Path,
        filename: &'static str,
        cancelled: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let file = durable_file::create_empty(directory.join(filename), Access::Private)?;
        Ok(Self::named(file, cancelled, filename))
    }

    /// A second handle to the file, for `sync_all` while the transport that records
    /// into it is in use. It must neither write nor seek.
    pub(super) fn synchronization_handle(&self) -> io::Result<File> {
        self.ensure_complete()?;
        self.writer.try_clone()
    }

    /// Flush the writer, then `sync_all` its file.
    ///
    /// An earlier recording failure still fails this call even when the
    /// synchronization succeeds. A synchronization failure marks the transcript
    /// incomplete and sets cancellation, without replacing the first error.
    pub(super) fn synchronize(&mut self) -> io::Result<()> {
        self.synchronize_with(File::sync_all)
    }

    /// [`Self::synchronize`] while the radio is in programming mode; see
    /// [`BackgroundSync`].
    pub(super) async fn synchronize_in_background(&mut self) -> io::Result<()> {
        let result = match self.writer.try_clone() {
            Ok(file) => self.background.synchronize(file).await,
            Err(error) => Err(error),
        };
        self.synchronize_with(|_file| result)
    }

    /// Wait for a [`Self::synchronize_in_background`] whose future was dropped.
    pub(super) async fn finish_synchronization(&mut self) -> io::Result<()> {
        let result = self.background.finish().await;
        self.synchronize_with(|_file| result)
    }

    fn synchronize_with(
        &mut self,
        synchronize: impl FnOnce(&File) -> io::Result<()>,
    ) -> io::Result<()> {
        if let Err(error) = self.writer.flush().and_then(|()| synchronize(&self.writer)) {
            return Err(self.fail(error));
        }
        self.ensure_complete()
    }
}

/// `sync_all` on a thread of its own.
///
/// The radio gives up programming mode after a second without a request, and a
/// disk can take longer. The session is kept alive while this is awaited. When
/// that is not possible any more, the library drops the future that waits, and
/// the thread goes on. [`Self::finish`] returns its result then.
#[derive(Debug, Default)]
pub(super) struct BackgroundSync {
    running: Option<JoinHandle<io::Result<()>>>,
}

impl BackgroundSync {
    /// Sync `file`, after the one before.
    pub(super) async fn synchronize(&mut self, file: File) -> io::Result<()> {
        self.finish().await?;
        self.running = Some(tokio::task::spawn_blocking(move || file.sync_all()));
        self.finish().await
    }

    /// Wait for the sync that is still running, if there is one.
    pub(super) async fn finish(&mut self) -> io::Result<()> {
        let Some(running) = &mut self.running else {
            return Ok(());
        };
        let result = running.await;
        self.running = None;
        result?
    }
}

/// One transcript's file, event count, completeness and first failure.
#[derive(Clone, Debug, Serialize)]
pub(super) struct TranscriptSummary {
    file: &'static str,
    /// Whether all completed transport observations were written and flushed.
    pub(super) complete: bool,
    events: u64,
    error: Option<Failure>,
}

impl TranscriptSummary {
    /// The first recording or synchronization failure, if there was one.
    pub(super) const fn error(&self) -> Option<&Failure> {
        self.error.as_ref()
    }
}

/// What a failure to record does to the operations of the transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapturePolicy {
    /// Nothing.
    Observational,
    /// They fail, all but the close.
    Required,
}

/// A `Transport` that records every operation, adding no command or retry.
#[derive(Debug)]
pub(super) struct CaptureTransport<T, W> {
    inner: T,
    recorder: Recorder<W>,
    policy: CapturePolicy,
}

impl<T, W> CaptureTransport<T, W> {
    /// Wrap `inner`. A failure to record changes no result.
    pub(super) const fn new(inner: T, recorder: Recorder<W>) -> Self {
        Self {
            inner,
            recorder,
            policy: CapturePolicy::Observational,
        }
    }

    /// Wrap `inner` so that no operation goes unrecorded.
    ///
    /// When a request cannot be recorded, it is not sent. When a result cannot be
    /// recorded, the operation returns an error although it took place. After
    /// either, every operation but the close fails.
    pub(super) const fn required(inner: T, recorder: Recorder<W>) -> Self {
        Self {
            inner,
            recorder,
            policy: CapturePolicy::Required,
        }
    }

    fn require_capture(&self, context: &'static str) -> io::Result<()>
    where
        W: Write,
    {
        if self.policy == CapturePolicy::Required {
            self.recorder.require_complete(context)?;
        }
        Ok(())
    }

    /// Take the recorder back, dropping the wrapped transport.
    pub(super) fn into_recorder(self) -> Recorder<W> {
        self.recorder
    }
}

impl<T, W: Write> CaptureTransport<T, W> {
    /// Summarize the transcript without consuming this wrapper.
    pub(super) fn transcript_summary(&self) -> TranscriptSummary {
        self.recorder.summary()
    }

    /// Record something that did not happen on this connection, such as an
    /// exchange at another port.
    pub(super) fn record(&mut self, event: impl Serialize) {
        self.recorder.record(event);
    }
}

impl<T> CaptureTransport<T, File> {
    /// Flush the transcript and `sync_all` its file; see [`Recorder::synchronize`].
    pub(super) fn synchronize(&mut self) -> io::Result<()> {
        self.recorder.synchronize()
    }
}

impl<T: Transport, W: Write + Send + Sync> Transport for CaptureTransport<T, W> {
    fn uses_bluetooth(&self) -> bool {
        self.inner.uses_bluetooth()
    }

    fn uses_usb_serial(&self) -> bool {
        self.inner.uses_usb_serial()
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.recorder.record(Event::WriteRequested { bytes: data });
        self.require_capture("before write dispatch; write was not attempted")
            .map_err(TransportError::Write)?;
        let result = self.inner.write(data).await;
        self.recorder.record(match &result {
            Ok(()) => Event::WriteCompleted,
            Err(error) => Event::WriteFailed {
                error: Failure::from_error(error),
            },
        });
        result?;
        self.require_capture("after write dispatch; delivery was not recorded")
            .map_err(TransportError::Write)
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        self.require_capture("before read dispatch; read was not attempted")
            .map_err(TransportError::Read)?;
        let result = self.inner.read(buf).await;
        match &result {
            Ok(count) => {
                if let Some(bytes) = buf.get(..*count) {
                    self.recorder.record(Event::ReadCompleted { bytes });
                } else {
                    self.recorder.record(Event::InvalidReadCount {
                        count: *count,
                        capacity: buf.len(),
                    });
                    if self.policy == CapturePolicy::Required {
                        return Err(TransportError::Read(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "transport returned a read count beyond the buffer capacity",
                        )));
                    }
                }
            }
            Err(error) => self.recorder.record(Event::ReadFailed {
                error: Failure::from_error(error),
            }),
        }
        let count = result?;
        self.require_capture("after read dispatch; the received bytes were not recorded")
            .map_err(TransportError::Read)?;
        Ok(count)
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.recorder.record(Event::CloseRequested);
        let result = self.inner.close().await;
        self.recorder.record(match &result {
            Ok(()) => Event::CloseCompleted,
            Err(error) => Event::CloseFailed {
                error: Failure::from_error(error),
            },
        });
        result?;
        self.require_capture("after close dispatch; connection release was attempted")
            .map_err(TransportError::Disconnected)
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        self.recorder
            .record(Event::BaudRequested { baud: baud.get() });
        self.require_capture("before baud dispatch; baud change was not attempted")
            .map_err(capture_baud_error)?;
        let result = self.inner.set_baud_rate(baud);
        self.recorder.record(match &result {
            Ok(()) => Event::BaudCompleted,
            Err(error) => Event::BaudFailed {
                error: Failure::from_error(error),
            },
        });
        result?;
        self.require_capture("after baud dispatch; the baud change was not recorded")
            .map_err(capture_baud_error)
    }
}

fn capture_baud_error(source: io::Error) -> TransportError {
    TransportError::Open {
        path: "<required capture>".to_owned(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    const TEST_BAUD: NonZeroU32 = NonZeroU32::new(9600).unwrap();

    #[test]
    fn exclusive_directory_preserves_existing_capture() -> TestResult {
        let root = tempfile::tempdir()?;
        let path = root.path().join("Probe Case");
        let report = path.join("report.json");
        let cancelled = Arc::new(AtomicBool::new(false));
        let _original = Artifacts::create(CaptureKind::Mcp, Some(&path), Arc::clone(&cancelled))?;
        save_report(&report, &"original report")?;
        let again = Artifacts::create(CaptureKind::Mcp, Some(&path), cancelled);
        assert!(
            matches!(&again, Err(error) if error.kind() == io::ErrorKind::AlreadyExists),
            "an existing capture must never be reused: {again:?}"
        );
        assert_eq!(
            fs::read(report)?,
            b"\"original report\"\n",
            "a refused capture must leave the report as it was"
        );
        Ok(())
    }

    #[test]
    fn an_existing_empty_directory_is_also_rejected() -> TestResult {
        let root = tempfile::tempdir()?;
        assert!(
            Artifacts::create(
                CaptureKind::Mcp,
                Some(root.path()),
                Arc::new(AtomicBool::new(false)),
            )
            .is_err(),
            "even an empty output directory belongs to its existing owner"
        );
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn a_capture_never_overwrites_a_file() -> TestResult {
        let root = tempfile::tempdir()?;
        let path = root.path().join("report.json");
        save_report(&path, &"existing evidence")?;
        let recorder =
            Recorder::create(root.path(), "report.json", Arc::new(AtomicBool::new(false)));
        for result in [save_report(&path, &"later evidence"), recorder.map(drop)] {
            assert!(
                matches!(&result, Err(error) if error.kind() == io::ErrorKind::AlreadyExists),
                "an existing file must never be reused: {result:?}"
            );
        }
        assert_eq!(
            fs::read(path)?,
            b"\"existing evidence\"\n",
            "a refused file must leave the existing one as it was"
        );
        Ok(())
    }

    #[test]
    fn default_names_preserve_distinct_workflow_namespaces() -> TestResult {
        for (kind, prefix) in [
            (CaptureKind::Mcp, "tmd750-mcp-"),
            (CaptureKind::Dstar, "tmd750-dstar-"),
            (CaptureKind::NativeBluetooth, "tmd750-native-bluetooth-"),
        ] {
            let name = kind.directory_name();
            let suffix = name.strip_prefix(prefix).ok_or("wrong capture namespace")?;
            let (timestamp, process) = suffix.rsplit_once('-').ok_or("missing process suffix")?;
            assert!(timestamp.parse::<i128>()? > 0);
            assert_eq!(process.parse::<u32>()?, std::process::id());
        }
        Ok(())
    }

    #[test]
    fn changing_workflow_kind_cannot_reuse_an_explicit_capture() -> TestResult {
        let root = tempfile::tempdir()?;
        let path = root.path().join("Selected Diagnostic");
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut original =
            Artifacts::create(CaptureKind::Mcp, Some(&path), Arc::clone(&cancelled))?;
        assert_eq!(original.directory, path);
        save_report(&path.join("report.json"), &"diagnostic evidence")?;
        original.transcript.record(Event::OpenCompleted);
        original.transcript.synchronize()?;
        let transcript = fs::read(path.join("transcript.jsonl"))?;
        for kind in [
            CaptureKind::Mcp,
            CaptureKind::Dstar,
            CaptureKind::NativeBluetooth,
        ] {
            assert!(create_directory(kind, Some(&path)).is_err());
        }
        assert_eq!(
            fs::read(path.join("report.json"))?,
            b"\"diagnostic evidence\"\n",
            "a refused capture must leave the report as it was"
        );
        assert_eq!(fs::read(path.join("transcript.jsonl"))?, transcript);
        Ok(())
    }

    #[test]
    fn post_exit_capture_is_separate_private_and_exclusive() -> TestResult {
        let root = tempfile::tempdir()?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let artifacts = Artifacts::create(
            CaptureKind::Mcp,
            Some(&root.path().join("capture")),
            Arc::clone(&cancelled),
        )?;
        let mut post_exit = artifacts.reserve_post_exit(Arc::clone(&cancelled))?;
        post_exit.record(Event::WriteRequested { bytes: b"ID\r" });
        assert_eq!(artifacts.transcript.summary().file, "transcript.jsonl");
        assert_eq!(artifacts.transcript.summary().events, 0);
        assert_eq!(post_exit.summary().file, "post-exit-transcript.jsonl");
        assert_eq!(post_exit.summary().events, 1);
        let path = artifacts.directory.join("post-exit-transcript.jsonl");
        let evidence = fs::read(&path)?;
        assert!(
            artifacts.reserve_post_exit(cancelled).is_err(),
            "verification evidence must never be overwritten"
        );
        assert_eq!(fs::read(&path)?, evidence);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o600);
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn captures_are_private_to_the_operator() -> TestResult {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir()?;
        let capture = Artifacts::create(
            CaptureKind::Mcp,
            Some(&root.path().join("private")),
            Arc::new(AtomicBool::new(false)),
        )?;
        assert_eq!(
            fs::metadata(&capture.directory)?.permissions().mode() & 0o777,
            0o700
        );
        save_report(&capture.directory.join("report.json"), &"report")?;
        for name in ["report.json", "transcript.jsonl"] {
            assert_eq!(
                fs::metadata(capture.directory.join(name))?
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn captures_exact_bytes_and_operation_order() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        let recorder = Recorder::new(Vec::new(), Arc::new(AtomicBool::new(false)));
        let mut transport = CaptureTransport::new(mock, recorder);
        transport.write(b"ID\r").await?;
        let mut bytes = [0; 32];
        let count = transport.read(&mut bytes).await?;
        assert_eq!(bytes.get(..count), Some(b"ID TM-D750\r".as_slice()));
        transport.set_baud_rate(TEST_BAUD)?;
        transport.close().await?;
        transport.inner.assert_complete();
        let records = String::from_utf8(transport.into_recorder().writer)?;
        let parsed: Vec<serde_json::Value> = records
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
        let events: Vec<_> = parsed
            .iter()
            .filter_map(|record| record.get("event"))
            .collect();
        let kinds: Vec<_> = events
            .iter()
            .filter_map(|event| event.get("kind"))
            .collect();
        assert_eq!(
            kinds,
            [
                "write_requested",
                "write_completed",
                "read_completed",
                "baud_requested",
                "baud_completed",
                "close_requested",
                "close_completed"
            ]
        );
        assert_eq!(
            events.first().and_then(|event| event.get("bytes")),
            Some(&serde_json::json!([73, 68, 13]))
        );
        for (index, record) in parsed.iter().enumerate() {
            assert_eq!(record.get("sequence"), Some(&serde_json::json!(index)));
            assert!(
                record
                    .get("utc_unix_nanoseconds")
                    .and_then(serde_json::Value::as_str)
                    .is_some(),
                "each event requires an exact UTC timestamp"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn zero_length_reads_are_recorded_as_observations() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect_eof(b"ID\r");
        let recorder = Recorder::new(Vec::new(), Arc::new(AtomicBool::new(false)));
        let mut transport = CaptureTransport::new(mock, recorder);
        transport.write(b"ID\r").await?;
        assert_eq!(transport.read(&mut [0; 16]).await?, 0);
        transport.inner.assert_complete();
        let records = String::from_utf8(transport.into_recorder().writer)?;
        let final_record = records.lines().last().ok_or("EOF observation missing")?;
        let parsed: serde_json::Value = serde_json::from_str(final_record)?;
        assert_eq!(
            parsed.get("event"),
            Some(&serde_json::json!({"kind": "read_completed", "bytes": []}))
        );
        Ok(())
    }

    #[derive(Debug)]
    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("capture disk failure"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn capture_failure_requests_cancellation_without_interrupting_io() -> TestResult {
        let cancelled = Arc::new(AtomicBool::new(false));
        let recorder = Recorder::new(FailingWriter, Arc::clone(&cancelled));
        let mut mock = MockTransport::new();
        mock.expect(b"E", &[6]);
        let mut transport = CaptureTransport::new(mock, recorder);
        transport.write(b"E").await?;
        assert!(
            cancelled.load(Ordering::Relaxed),
            "capture failure must stop the next exchange"
        );
        let mut bytes = [0; 1];
        assert_eq!(transport.read(&mut bytes).await?, 1);
        assert_eq!(bytes, [6]);
        transport.close().await?;
        transport.inner.assert_complete();
        let summary = transport.into_recorder().summary();
        assert!(
            !summary.complete,
            "failed capture must never be reported complete"
        );
        assert_eq!(summary.events, 0);
        assert!(
            summary.error.is_some(),
            "the original disk failure must be retained"
        );
        Ok(())
    }

    #[derive(Debug)]
    struct FlushWitness {
        bytes: Vec<u8>,
        flushed: Arc<AtomicBool>,
    }

    impl Write for FlushWitness {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushed.store(true, Ordering::Relaxed);
            Ok(())
        }
    }

    #[derive(Debug)]
    struct FailedUsb {
        request_flushed: Arc<AtomicBool>,
    }

    impl Transport for FailedUsb {
        fn write(&mut self, _data: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
            std::future::poll_fn(move |_| {
                let message = if self.request_flushed.load(Ordering::Relaxed) {
                    "original USB write error"
                } else {
                    "request evidence was not flushed before dispatch"
                };
                std::task::Poll::Ready(Err(TransportError::Write(io::Error::other(message))))
            })
        }

        fn read(&mut self, _buf: &mut [u8]) -> impl Future<Output = Result<usize, TransportError>> {
            std::future::poll_fn(|_| {
                std::task::Poll::Ready(Err(TransportError::Read(io::Error::other(
                    "original USB read error",
                ))))
            })
        }

        fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
            std::future::ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn failed_transport_preserves_pre_dispatch_evidence_and_original_errors() -> TestResult {
        let flushed = Arc::new(AtomicBool::new(false));
        let recorder = Recorder::new(
            FlushWitness {
                bytes: Vec::new(),
                flushed: Arc::clone(&flushed),
            },
            Arc::new(AtomicBool::new(false)),
        );
        let mut transport = CaptureTransport::new(
            FailedUsb {
                request_flushed: flushed,
            },
            recorder,
        );
        let write = transport.write(b"ID\r").await;
        assert!(
            matches!(write, Err(TransportError::Write(ref source)) if source.to_string() == "original USB write error"),
            "request evidence must be flushed before dispatch, and the transport error preserved: {write:?}"
        );
        let read = transport.read(&mut [0; 8]).await;
        assert!(
            matches!(read, Err(TransportError::Read(ref source)) if source.to_string() == "original USB read error"),
            "the wrapper must preserve the original read error: {read:?}"
        );
        let recorder = transport.into_recorder();
        assert!(
            recorder.summary().complete,
            "serial failure is not capture failure"
        );
        let text = String::from_utf8(recorder.writer.bytes)?;
        let records: Vec<serde_json::Value> = text
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
        let kinds: Vec<_> = records
            .iter()
            .filter_map(|record| record.get("event")?.get("kind"))
            .collect();
        assert_eq!(kinds, ["write_requested", "write_failed", "read_failed"]);
        assert!(
            text.contains("original USB write error"),
            "write error cause must be captured"
        );
        assert!(
            text.contains("original USB read error"),
            "read error cause must be captured"
        );
        Ok(())
    }

    #[derive(Debug)]
    struct FlushLimitWriter {
        remaining: usize,
    }

    impl Write for FlushLimitWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            let Some(remaining) = self.remaining.checked_sub(1) else {
                return Err(io::Error::other("capture flush failure"));
            };
            self.remaining = remaining;
            Ok(())
        }
    }

    #[tokio::test]
    async fn required_capture_failure_prevents_the_first_memory_write() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let recorder = Recorder::new(FailingWriter, Arc::clone(&cancelled));
        let mut transport = CaptureTransport::required(MockTransport::new(), recorder);
        let result = transport.write(b"W\x04\xf0\x00\x01X").await;
        assert!(
            matches!(result, Err(TransportError::Write(ref source)) if source.to_string().contains("before write dispatch")),
            "a failed request capture must prevent dispatch: {result:?}"
        );
        assert_eq!(transport.inner.writes(), Vec::<Vec<u8>>::new());
        transport.inner.assert_complete();
        assert!(cancelled.load(Ordering::Relaxed));
        assert!(!transport.recorder.summary().complete);
    }

    #[tokio::test]
    async fn required_read_capture_failure_prevents_the_next_ack() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"R\x04\xf0\x00\x01", b"W\x04\xf0\x00\x01X");
        let recorder = Recorder::new(
            FlushLimitWriter { remaining: 2 },
            Arc::new(AtomicBool::new(false)),
        );
        let mut transport = CaptureTransport::required(mock, recorder);
        transport.write(b"R\x04\xf0\x00\x01").await?;
        let read = transport.read(&mut [0; 16]).await;
        assert!(
            matches!(read, Err(TransportError::Read(ref source)) if source.to_string().contains("after read dispatch")),
            "unrecorded received bytes must not look successful: {read:?}"
        );
        let ack = transport.write(&[6]).await;
        assert!(matches!(ack, Err(TransportError::Write(_))));
        assert_eq!(transport.inner.writes(), [b"R\x04\xf0\x00\x01".to_vec()]);
        transport.inner.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn required_pre_write_capture_failure_stops_traffic_after_a_successful_read() -> TestResult
    {
        let mut mock = MockTransport::new();
        mock.queue_read(&[6]);
        let recorder = Recorder::new(
            FlushLimitWriter { remaining: 1 },
            Arc::new(AtomicBool::new(false)),
        );
        let mut transport = CaptureTransport::required(mock, recorder);
        assert_eq!(transport.read(&mut [0; 1]).await?, 1);
        let write = transport.write(b"W\x04\xf0\x00\x01X").await;
        assert!(
            matches!(write, Err(TransportError::Write(ref source)) if source.to_string().contains("before write dispatch")),
            "capture can fail at a new request after prior evidence succeeded: {write:?}"
        );
        assert_eq!(transport.inner.writes(), Vec::<Vec<u8>>::new());
        Ok(())
    }

    #[tokio::test]
    async fn required_write_completion_capture_failure_is_uncertain_and_stops_retries() {
        let request = b"W\x04\xf0\x00\x01X";
        let mut mock = MockTransport::new();
        mock.expect(request, b"");
        let recorder = Recorder::new(
            FlushLimitWriter { remaining: 1 },
            Arc::new(AtomicBool::new(false)),
        );
        let mut transport = CaptureTransport::required(mock, recorder);
        let write = transport.write(request).await;
        assert!(
            matches!(write, Err(TransportError::Write(ref source)) if source.to_string().contains("after write dispatch; delivery was not recorded")),
            "a recording failure after dispatch must not imply that no write occurred: {write:?}"
        );
        assert!(transport.write(request).await.is_err());
        assert_eq!(transport.inner.writes(), [request.to_vec()]);
        transport.inner.assert_complete();
    }

    #[derive(Debug, Default)]
    struct OperationWitness {
        operations: Vec<&'static str>,
    }

    impl Transport for OperationWitness {
        fn write(&mut self, _data: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
            std::future::poll_fn(move |_| {
                self.operations.push("write");
                std::task::Poll::Ready(Ok(()))
            })
        }

        fn read(&mut self, _buf: &mut [u8]) -> impl Future<Output = Result<usize, TransportError>> {
            std::future::poll_fn(move |_| {
                self.operations.push("read");
                std::task::Poll::Ready(Ok(0))
            })
        }

        fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
            std::future::poll_fn(move |_| {
                self.operations.push("close");
                std::task::Poll::Ready(Ok(()))
            })
        }

        fn set_baud_rate(&mut self, _baud: NonZeroU32) -> Result<(), TransportError> {
            self.operations.push("baud");
            Ok(())
        }
    }

    #[tokio::test]
    async fn transport_synchronization_keeps_the_handle_without_protocol_traffic() -> TestResult {
        let root = tempfile::tempdir()?;
        let path = root.path().join(TRANSCRIPT);
        let recorder = Recorder::create(root.path(), TRANSCRIPT, Arc::new(AtomicBool::new(false)))?;
        let mut transport = CaptureTransport::required(OperationWitness::default(), recorder);
        transport.write(b"ID\r").await?;
        transport.synchronize()?;
        assert_eq!(transport.inner.operations, ["write"]);
        assert_eq!(transport.recorder.summary().events, 2);
        assert!(transport.recorder.summary().complete);
        assert_eq!(transport.read(&mut [0; 1]).await?, 0);
        transport.close().await?;
        transport.synchronize()?;
        assert_eq!(transport.inner.operations, ["write", "read", "close"]);
        assert_eq!(transport.recorder.summary().events, 5);
        let events: Vec<serde_json::Value> = fs::read_to_string(path)?
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
        assert_eq!(events.len(), 5);
        Ok(())
    }

    #[derive(Debug, thiserror::Error)]
    #[error("typed capture refusal")]
    struct TypedCaptureRefusal;

    struct RefusingCapture;

    impl Write for RefusingCapture {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                TypedCaptureRefusal,
            ))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn required_capture_preserves_the_original_typed_io_source() -> TestResult {
        let recorder = Recorder::new(RefusingCapture, Arc::new(AtomicBool::new(false)));
        let mut transport = CaptureTransport::required(OperationWitness::default(), recorder);
        let error = transport
            .write(b"ID\r")
            .await
            .err()
            .ok_or("failed capture dispatched a write")?;
        assert_eq!(transport.inner.operations, Vec::<&str>::new());
        assert!(
            matches!(&error, TransportError::Write(source) if source.kind() == io::ErrorKind::PermissionDenied)
        );
        let mut source: &(dyn StdError + 'static) = &error;
        let mut found = false;
        loop {
            found |= source.downcast_ref::<TypedCaptureRefusal>().is_some();
            let Some(next) = source.source() else {
                break;
            };
            source = next;
        }
        assert!(
            found,
            "the original typed writer failure must remain inspectable"
        );
        assert!(transport.close().await.is_err());
        assert_eq!(transport.inner.operations, ["close"]);
        Ok(())
    }

    #[tokio::test]
    async fn transport_synchronization_retains_failure_and_still_permits_close() -> TestResult {
        let root = tempfile::tempdir()?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut recorder = Recorder::create(root.path(), TRANSCRIPT, Arc::clone(&cancelled))?;
        let _retained = recorder.fail(io::Error::other("capture failure before protocol handoff"));
        let mut transport = CaptureTransport::required(OperationWitness::default(), recorder);
        assert!(transport.synchronize().is_err());
        assert!(cancelled.load(Ordering::Relaxed));
        assert!(!transport.recorder.summary().complete);
        assert!(transport.write(b"\xE0\x03\x00").await.is_err());
        assert!(transport.read(&mut [0; 1]).await.is_err());
        assert!(transport.close().await.is_err());
        assert_eq!(transport.inner.operations, ["close"]);
        assert_eq!(
            transport
                .recorder
                .summary()
                .error
                .ok_or("capture failure lost")?
                .message,
            "capture failure before protocol handoff"
        );
        Ok(())
    }

    #[tokio::test]
    async fn required_capture_failure_blocks_every_protocol_operation_but_still_closes() {
        let mut recorder = Recorder::new(FailingWriter, Arc::new(AtomicBool::new(false)));
        recorder.record(Event::WriteRequested { bytes: b"ID\r" });
        let mut transport = CaptureTransport::required(OperationWitness::default(), recorder);
        assert!(matches!(
            transport.read(&mut [0; 1]).await,
            Err(TransportError::Read(_))
        ));
        assert!(matches!(
            transport.write(b"E").await,
            Err(TransportError::Write(_))
        ));
        assert!(matches!(
            transport.set_baud_rate(TEST_BAUD),
            Err(TransportError::Open { .. })
        ));
        assert_eq!(transport.inner.operations, Vec::<&str>::new());
        let close = transport.close().await;
        assert!(matches!(close, Err(TransportError::Disconnected(_))));
        assert_eq!(transport.inner.operations, ["close"]);
    }

    struct InvalidReadCountTransport;

    impl Transport for InvalidReadCountTransport {
        fn write(&mut self, _data: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
            std::future::ready(Ok(()))
        }

        fn read(
            &mut self,
            buffer: &mut [u8],
        ) -> impl Future<Output = Result<usize, TransportError>> {
            std::future::poll_fn(move |_| std::task::Poll::Ready(Ok(buffer.len() + 1)))
        }

        fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
            std::future::ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn required_read_rejects_impossible_counts_without_changing_observational_policy()
    -> TestResult {
        for policy in [CapturePolicy::Observational, CapturePolicy::Required] {
            let mut transport = CaptureTransport {
                inner: InvalidReadCountTransport,
                recorder: Recorder::new(Vec::new(), Arc::new(AtomicBool::new(false))),
                policy,
            };
            let result = transport.read(&mut [0; 1]).await;
            match policy {
                CapturePolicy::Observational => assert_eq!(result?, 2),
                CapturePolicy::Required => assert!(matches!(
                    result,
                    Err(TransportError::Read(ref error)) if error.kind() == io::ErrorKind::InvalidData
                )),
            }
            assert!(transport.recorder.summary().complete);
            let records = String::from_utf8(transport.into_recorder().writer)?;
            assert!(records.contains("invalid_read_count"));
            assert!(!records.contains("read_completed"));
        }
        Ok(())
    }

    #[test]
    fn required_baud_capture_is_checked_before_and_after_dispatch() {
        for remaining in [0, 1] {
            let recorder = Recorder::new(
                FlushLimitWriter { remaining },
                Arc::new(AtomicBool::new(false)),
            );
            let mut transport = CaptureTransport::required(OperationWitness::default(), recorder);
            let baud = transport.set_baud_rate(TEST_BAUD);
            assert!(matches!(baud, Err(TransportError::Open { .. })));
            assert_eq!(transport.inner.operations.len(), remaining);
            assert!(transport.set_baud_rate(TEST_BAUD).is_err());
            assert_eq!(transport.inner.operations.len(), remaining);
        }
    }

    #[tokio::test]
    async fn required_capture_preserves_original_write_error_when_completion_capture_fails() {
        let recorder = Recorder::new(
            FlushLimitWriter { remaining: 1 },
            Arc::new(AtomicBool::new(false)),
        );
        let mut transport = CaptureTransport::required(
            FailedUsb {
                request_flushed: Arc::new(AtomicBool::new(true)),
            },
            recorder,
        );
        let write = transport.write(b"ID\r").await;
        assert!(
            matches!(write, Err(TransportError::Write(ref source)) if source.to_string() == "original USB write error"),
            "capture failure must not replace the original transport error: {write:?}"
        );
        assert!(!transport.recorder.summary().complete);
    }

    #[tokio::test]
    async fn required_capture_preserves_original_read_error_when_capture_also_fails() {
        let recorder = Recorder::new(FailingWriter, Arc::new(AtomicBool::new(false)));
        let mut transport = CaptureTransport::required(
            FailedUsb {
                request_flushed: Arc::new(AtomicBool::new(true)),
            },
            recorder,
        );
        let read = transport.read(&mut [0; 1]).await;
        assert!(
            matches!(read, Err(TransportError::Read(ref source)) if source.to_string() == "original USB read error"),
            "capture failure must not replace the original read error: {read:?}"
        );
        assert!(!transport.recorder.summary().complete);
    }

    #[test]
    fn transcript_synchronization_keeps_successful_named_evidence_complete() -> TestResult {
        let root = tempfile::tempdir()?;
        let path = root.path().join("trial-session.jsonl");
        let mut recorder = Recorder::create(
            root.path(),
            "trial-session.jsonl",
            Arc::new(AtomicBool::new(false)),
        )?;
        recorder.record(Event::CloseCompleted);
        recorder.synchronize()?;
        assert_eq!(recorder.summary().file, "trial-session.jsonl");
        assert_eq!(recorder.summary().events, 1);
        assert!(recorder.summary().complete);
        assert_ne!(fs::read(path)?, [0_u8; 0]);
        Ok(())
    }

    #[tokio::test]
    async fn transcript_synchronization_in_the_background_keeps_the_record() -> TestResult {
        let root = tempfile::tempdir()?;
        let mut recorder = Recorder::create(
            root.path(),
            "trial-session.jsonl",
            Arc::new(AtomicBool::new(false)),
        )?;
        recorder.record(Event::CloseCompleted);
        recorder.synchronize_in_background().await?;
        recorder.record(Event::CloseCompleted);
        assert_eq!(recorder.summary().events, 2);
        assert!(recorder.summary().complete);
        let lines = fs::read_to_string(root.path().join("trial-session.jsonl"))?;
        assert_eq!(lines.lines().count(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn transcript_synchronization_cannot_clear_a_prior_failure() -> TestResult {
        let root = tempfile::tempdir()?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut recorder =
            Recorder::create(root.path(), "trial-session.jsonl", Arc::clone(&cancelled))?;
        let _retained = recorder.fail(io::Error::other("original capture failure"));
        assert!(recorder.synchronize().is_err());
        assert!(recorder.synchronize_in_background().await.is_err());
        assert!(cancelled.load(Ordering::Relaxed));
        let summary = recorder.summary();
        assert!(!summary.complete);
        assert_eq!(
            summary.error.ok_or("original failure was lost")?.message,
            "original capture failure"
        );
        Ok(())
    }

    #[test]
    fn transcript_synchronization_failure_marks_evidence_incomplete_and_requests_cancellation()
    -> TestResult {
        let root = tempfile::tempdir()?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut recorder =
            Recorder::create(root.path(), "trial-session.jsonl", Arc::clone(&cancelled))?;
        recorder.record(Event::CloseCompleted);
        let result =
            recorder.synchronize_with(|_file| Err(io::Error::other("synchronization failure")));
        assert!(result.is_err());
        assert!(cancelled.load(Ordering::Relaxed));
        let summary = recorder.summary();
        assert!(!summary.complete);
        assert_eq!(summary.events, 1);
        assert_eq!(
            summary
                .error
                .ok_or("synchronization failure was lost")?
                .message,
            "synchronization failure"
        );
        assert!(recorder.synchronize().is_err());
        Ok(())
    }
}
