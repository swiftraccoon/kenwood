// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Collects who was heard on which reflector, from the website DPLUSMON of
//! NJ6N, and ranks the reflectors by it.
//!
//! The website shows the latest transmissions that gateways reported to it. A
//! [`Surveyor`] reads the page now and then and adds the new ones to an
//! [`Archive`]; an [`ActivityRanking`] counts them. A transmission is missing
//! if its gateway does not report there, or if so many followed that the page
//! no longer shows it at the next poll.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead as _, Read as _, Seek as _};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use dstar_gateway_core::RoutingCallsign;
use durable_file::{Access, LockedFile};
use serde::{Deserialize, Serialize};

use crate::http::HttpResponse;

/// The page with the transmissions of all stations and gateways.
const FEED_URL: &str = "https://nj6n.com/dplusmon/query-dplusdb.php?mycall=&gateway=";

/// The least time from the start of one poll to the next, in seconds, to spare
/// the website.
pub const MIN_INTERVAL_SECS: u64 = 30;

/// How much a survey reads and remembers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SurveyLimits {
    max_seen: NonZeroUsize,
    response_bytes: NonZeroUsize,
    line_bytes: NonZeroUsize,
}

impl SurveyLimits {
    /// Remember at most `max_seen` different transmissions, and accept pages and
    /// lines of at most 1 MiB.
    #[must_use]
    pub const fn new(max_seen: NonZeroUsize) -> Self {
        Self {
            max_seen,
            response_bytes: const { NonZeroUsize::new(1_048_576).unwrap() },
            line_bytes: const { NonZeroUsize::new(1_048_576).unwrap() },
        }
    }

    /// Accept pages of at most this many bytes.
    #[must_use]
    pub const fn with_response_bytes(mut self, maximum: NonZeroUsize) -> Self {
        self.response_bytes = maximum;
        self
    }

    /// Read and write lines of at most this many bytes, without the line end.
    #[must_use]
    pub const fn with_line_bytes(mut self, maximum: NonZeroUsize) -> Self {
        self.line_bytes = maximum;
        self
    }

    /// How many different transmissions a [`Surveyor`] remembers. It holds all
    /// that its archive has in memory, and fails when there are more.
    #[must_use]
    pub const fn max_seen(self) -> NonZeroUsize {
        self.max_seen
    }

    /// How long a page of the website may be, in bytes.
    #[must_use]
    pub const fn response_bytes(self) -> NonZeroUsize {
        self.response_bytes
    }

    /// How long a line of the archive may be, in bytes.
    #[must_use]
    pub const fn line_bytes(self) -> NonZeroUsize {
        self.line_bytes
    }
}

/// What tells one transmission from another: its time, the gateway, the station
/// and RPT1.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ActivityKey {
    timestamp: DateTime<Utc>,
    gateway: String,
    mycall: String,
    rpt1: String,
}

/// A transmission, as the website shows it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActivityEvent {
    /// When it was.
    pub ts: DateTime<Utc>,
    /// The gateway that reported it, a reflector or a repeater.
    pub gateway: String,
    /// The station, with the note after its callsign if it sent one.
    pub mycall: String,
    /// The destination of the call.
    pub urcall: String,
    /// The reflector over which it went, such as `REF030`.
    pub reflector: Option<String>,
    /// The module of the reflector.
    pub module: Option<char>,
    /// The repeater that received it.
    pub rpt1: String,
    /// The repeater or gateway to which it was sent.
    pub rpt2: String,
    /// The first poll that saw it.
    pub polled_at: DateTime<Utc>,
}

impl ActivityEvent {
    /// What tells this transmission from others.
    #[must_use]
    pub fn key(&self) -> ActivityKey {
        ActivityKey {
            timestamp: self.ts,
            gateway: self.gateway.clone(),
            mycall: self.mycall.clone(),
            rpt1: self.rpt1.clone(),
        }
    }
}

/// What one poll of the website brought.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PollRecord {
    /// When the poll began.
    pub polled_at: DateTime<Utc>,
    /// The HTTP status of the answer. `None` if none came.
    pub http_status: Option<u16>,
    /// The length of the page in bytes.
    pub bytes: usize,
    /// How many transmissions the page shows.
    pub rows: usize,
    /// How many rows of the page were not understood.
    pub parse_skips: usize,
    /// How many transmissions were not known from earlier polls.
    pub new_events: usize,
    /// The time of the oldest transmission on the page.
    pub window_oldest: Option<DateTime<Utc>>,
    /// The time of the newest transmission on the page.
    pub window_newest: Option<DateTime<Utc>>,
    /// Whether all transmissions on the page are newer than the newest one
    /// known before. Others between them may have been missed.
    pub gap_risk: bool,
    error: Option<String>,
    #[serde(skip)]
    failure: Option<std::sync::Arc<PollFailure>>,
}

impl PollRecord {
    /// Why the poll failed, in words.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Why the poll failed. `None` for a record that was read from a file; it
    /// has [`Self::error`] only.
    #[must_use]
    pub fn failure(&self) -> Option<&PollFailure> {
        self.failure.as_deref()
    }
}

/// Why a poll brought no transmissions.
#[derive(Debug, thiserror::Error)]
pub enum PollFailure {
    /// No complete answer came.
    #[error(transparent)]
    Fetch(crate::FetchError),
    /// The website answered with a status that is no success.
    #[error("HTTP {0}")]
    HttpStatus(reqwest::StatusCode),
}

/// The text of a cell without tags, with the entities that the page uses.
fn strip_tags(cell: &str) -> String {
    let mut out = String::with_capacity(cell.len());
    let mut in_tag = false;
    for c in cell.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

/// The texts of the `<td>` cells in a row.
fn row_cells(row: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut rest = row;
    while let Some(start) = rest.find("<td") {
        let Some(open_end) = rest.get(start..).and_then(|s| s.find('>')) else {
            break;
        };
        let content_start = start + open_end + 1;
        let Some(len) = rest.get(content_start..).and_then(|s| s.find("</td>")) else {
            break;
        };
        if let Some(cell) = rest.get(content_start..content_start + len) {
            cells.push(strip_tags(cell));
        }
        rest = rest.get(content_start + len + 5..).unwrap_or("");
    }
    cells
}

/// A time of the page, such as `2026-07-11 18:03:05 UTC`.
fn parse_feed_ts(s: &str) -> Option<DateTime<Utc>> {
    let trimmed = s.trim().trim_end_matches(" UTC");
    chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|naive| naive.and_utc())
}

/// The name and the module in a cell such as `REF030 C`.
fn split_reflector(cell: &str) -> (Option<String>, Option<char>) {
    let t = cell.trim();
    if t.is_empty() {
        return (None, None);
    }
    let mut parts = t.split_whitespace();
    let name = parts.next().map(str::to_string);
    let module = parts.next().and_then(|m| {
        let mut chars = m.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        }
    });
    (name, module)
}

/// What a page of the website has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFeed {
    /// The transmissions in the order of the page, the newest first.
    pub events: Vec<ActivityEvent>,
    /// How many rows do not have seven cells and a time.
    pub parse_skips: usize,
}

impl ParsedFeed {
    /// Read a page that came at `polled_at`.
    ///
    /// The cells of a row are the time, the gateway, the station, the
    /// destination, the reflector with its module, RPT1 and RPT2.
    #[must_use]
    pub fn from_html(html: &str, polled_at: DateTime<Utc>) -> Self {
        let mut events = Vec::new();
        let mut parse_skips = 0usize;
        for row in html.split("<tr>").skip(1) {
            let cells = row_cells(row);
            if cells.is_empty() {
                continue; // The headings are in <th> cells.
            }
            if cells.len() != 7 {
                parse_skips += 1;
                continue;
            }
            let Some(ts) = parse_feed_ts(cells.first().map_or("", String::as_str)) else {
                parse_skips += 1;
                continue;
            };
            let cell = |i: usize| cells.get(i).cloned().unwrap_or_default();
            let (reflector, module) = split_reflector(&cell(4));
            events.push(ActivityEvent {
                ts,
                gateway: cell(1),
                mycall: cell(2),
                urcall: cell(3),
                reflector,
                module,
                rpt1: cell(5),
                rpt2: cell(6),
                polled_at,
            });
        }
        Self {
            events,
            parse_skips,
        }
    }
}

/// The files of a survey, in the directory `dplusmon` below its base.
///
/// | File | Content |
/// | --- | --- |
/// | `activity.jsonl` | a JSON object for each transmission, an [`ActivityEvent`] |
/// | `polls.jsonl` | a JSON object for each poll, a [`PollRecord`] |
/// | `raw/2026-01-02/20260102T030405Z.html` | the page of each poll, by the UTC time of the poll |
///
/// The first two have one object in each line. A line is added under a lock on
/// the file, and is on the disk when the call returns. One that could not be
/// written completely is removed again.
///
/// The calls block until the disk has done its work.
#[derive(Debug, Clone)]
pub struct Archive {
    base: PathBuf,
}

impl Archive {
    /// The archive below `base`. Nothing is read or written yet.
    #[must_use]
    pub fn new(base: &Path) -> Self {
        Self {
            base: base.join("dplusmon"),
        }
    }

    /// The path of the transmissions.
    #[must_use]
    pub fn activity_path(&self) -> PathBuf {
        self.base.join("activity.jsonl")
    }

    /// The path of the polls.
    #[must_use]
    pub fn polls_path(&self) -> PathBuf {
        self.base.join("polls.jsonl")
    }

    /// The path of the page that came at `polled_at`.
    #[must_use]
    pub fn raw_path(&self, polled_at: DateTime<Utc>) -> PathBuf {
        self.base
            .join("raw")
            .join(polled_at.format("%Y-%m-%d").to_string())
            .join(format!("{}.html", polled_at.format("%Y%m%dT%H%M%SZ")))
    }

    /// Save a page and return its path, which has a number at the end when
    /// another page has the name.
    ///
    /// # Errors
    ///
    /// Returns [`ArchiveError::Save`] when the file could not be saved, and
    /// [`ArchiveError::NameExhausted`] when 1000 names are taken.
    pub fn store_raw(
        &self,
        polled_at: DateTime<Utc>,
        body: &[u8],
    ) -> Result<PathBuf, ArchiveError> {
        let nominal = self.raw_path(polled_at);
        if let Some(directory) = nominal.parent() {
            durable_file::create_directories(directory, Access::Standard)?;
        }
        let stem = polled_at.format("%Y%m%dT%H%M%SZ").to_string();
        for name in recorder_core::numbered_names(&stem) {
            let path = nominal.with_file_name(format!("{name}.html"));
            match durable_file::create_new(&path, body, Access::Standard) {
                Ok(()) => return Ok(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(ArchiveError::NameExhausted(nominal))
    }

    fn append_line(
        path: &Path,
        value: &impl Serialize,
        maximum: NonZeroUsize,
    ) -> Result<(), ArchiveError> {
        let mut line = BoundedLine {
            bytes: Vec::new(),
            maximum,
            exceeded: false,
        };
        if let Err(source) = serde_json::to_writer(&mut line, value) {
            return Err(if line.exceeded {
                ArchiveError::LineTooLong {
                    path: path.to_owned(),
                    maximum,
                }
            } else {
                ArchiveError::Serialize {
                    path: path.to_owned(),
                    source,
                }
            });
        }
        append_bytes(path, &line.bytes, io::Write::write_all)
    }

    /// Add a transmission, as a line of at most `maximum` bytes.
    ///
    /// # Errors
    ///
    /// Returns an [`ArchiveError`] when the line was not added.
    pub fn append_event(
        &self,
        event: &ActivityEvent,
        maximum: NonZeroUsize,
    ) -> Result<(), ArchiveError> {
        Self::append_line(&self.activity_path(), event, maximum)
    }

    /// Add a poll, as a line of at most `maximum` bytes.
    ///
    /// # Errors
    ///
    /// Returns an [`ArchiveError`] when the line was not added.
    pub fn append_poll(
        &self,
        poll: &PollRecord,
        maximum: NonZeroUsize,
    ) -> Result<(), ArchiveError> {
        Self::append_line(&self.polls_path(), poll, maximum)
    }

    /// Read the transmissions that the archive has now, one line of at most
    /// `maximum` bytes at a time. Those that are added later are not read. An
    /// archive that does not exist has none.
    ///
    /// # Errors
    ///
    /// Returns an [`ArchiveError`] when the file cannot be read or is just being
    /// written. The iterator returns an [`EventReadError`] for a line that it
    /// cannot read.
    pub fn events(&self, maximum: NonZeroUsize) -> Result<EventLines, ArchiveError> {
        let path = self.activity_path();
        let reader = match File::open(&path) {
            Ok(file) => {
                file.try_lock_shared()
                    .map_err(|source| ArchiveError::Lock {
                        path: path.clone(),
                        source: source.into(),
                    })?;
                let length = file.metadata().map_err(archive_io(&path))?.len();
                file.unlock().map_err(archive_io(&path))?;
                Some(io::BufReader::new(file.take(length)))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(source) => return Err(ArchiveError::Io { path, source }),
        };
        Ok(EventLines {
            path,
            reader,
            maximum,
            line: 0,
            finished: false,
        })
    }
}

/// Why an archive was not read or written.
#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    /// The system reports an error. Nothing was added.
    #[error("{}: {source}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// What the system reports.
        #[source]
        source: io::Error,
    },
    /// Another program has the file locked. This is not waited for.
    #[error("{} is in use: {source}", path.display())]
    Lock {
        /// The file.
        path: PathBuf,
        /// What the system reports.
        #[source]
        source: io::Error,
    },
    /// The value has no JSON form.
    #[error("{}: {source}", path.display())]
    Serialize {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        #[source]
        source: serde_json::Error,
    },
    /// The line is longer than allowed.
    #[error("{}: a line has more than {maximum} bytes", path.display())]
    LineTooLong {
        /// The file.
        path: PathBuf,
        /// How long a line may be.
        maximum: NonZeroUsize,
    },
    /// The file ends in the middle of a line. Nothing is added until somebody
    /// has completed or removed it.
    #[error("{} ends in the middle of a line", _0.display())]
    Unterminated(PathBuf),
    /// The line was written in part, and what is there of it could not be
    /// removed.
    #[error(
        "{}: a line was not written ({write}), and its beginning not removed ({rollback})",
        path.display()
    )]
    Rollback {
        /// The file.
        path: PathBuf,
        /// Why the line was not written.
        #[source]
        write: io::Error,
        /// Why its beginning was not removed.
        rollback: io::Error,
    },
    /// A page was not saved, or a file not created.
    #[error(transparent)]
    Save(#[from] durable_file::Error),
    /// 1000 pages have the name with this time.
    #[error("there is no free name for {}", _0.display())]
    NameExhausted(PathBuf),
}

fn archive_io(path: &Path) -> impl FnOnce(io::Error) -> ArchiveError + '_ {
    |source| ArchiveError::Io {
        path: path.to_owned(),
        source,
    }
}

struct BoundedLine {
    bytes: Vec<u8>,
    maximum: NonZeroUsize,
    exceeded: bool,
}

impl io::Write for BoundedLine {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self
            .bytes
            .len()
            .checked_add(bytes.len())
            .is_none_or(|len| len > self.maximum.get())
        {
            self.exceeded = true;
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the line is too long",
            ));
        }
        self.bytes
            .try_reserve(bytes.len())
            .map_err(io::Error::other)?;
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Add a line to a log. `write` gets the text together with the line break, so
/// that a program which is killed does not leave one without the other.
fn append_bytes(
    path: &Path,
    text: &[u8],
    mut write: impl FnMut(&mut File, &[u8]) -> io::Result<()>,
) -> Result<(), ArchiveError> {
    crate::writer::create_log(path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(archive_io(path))?;
    let mut file = LockedFile::new(file).map_err(|source| ArchiveError::Lock {
        path: path.to_owned(),
        source,
    })?;
    let original = file.seek(io::SeekFrom::End(0)).map_err(archive_io(path))?;
    if original != 0 {
        let _position = file.seek(io::SeekFrom::End(-1)).map_err(archive_io(path))?;
        let mut tail = [0];
        file.read_exact(&mut tail).map_err(archive_io(path))?;
        if tail != *b"\n" {
            return Err(ArchiveError::Unterminated(path.to_owned()));
        }
    }
    let line = [text, b"\n"].concat();
    let result = write(&mut file, &line).and_then(|()| file.sync_all());
    if let Err(write) = result {
        if let Err(rollback) = file.set_len(original).and_then(|()| file.sync_all()) {
            return Err(ArchiveError::Rollback {
                path: path.to_owned(),
                write,
                rollback,
            });
        }
        return Err(ArchiveError::Io {
            path: path.to_owned(),
            source: write,
        });
    }
    Ok(())
}

/// A line of the archive that could not be read.
#[derive(Debug, thiserror::Error)]
#[error("{}, line {line}: {reason}", path.display())]
pub struct EventReadError {
    path: PathBuf,
    line: u64,
    #[source]
    reason: EventReadReason,
}

impl EventReadError {
    /// The file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// The number of the line. The first is 1.
    #[must_use]
    pub const fn line(&self) -> u64 {
        self.line
    }
    /// What is wrong.
    #[must_use]
    pub const fn reason(&self) -> &EventReadReason {
        &self.reason
    }
}

/// Why a line of the archive could not be read.
#[derive(Debug, thiserror::Error)]
pub enum EventReadReason {
    /// The system reports an error.
    #[error("{0}")]
    Io(#[source] io::Error),
    /// There is not enough memory for the line.
    #[error("no memory for the line: {0}")]
    Allocation(#[source] std::collections::TryReserveError),
    /// The line is no [`ActivityEvent`]. The lines after it can still be read.
    #[error("{0}")]
    Json(#[source] serde_json::Error),
    /// The line is longer than allowed.
    #[error("the line has more than {maximum} bytes")]
    TooLong {
        /// How long a line may be.
        maximum: NonZeroUsize,
    },
    /// The file ends in the middle of the line.
    #[error("the file ends in the middle of the line")]
    Unterminated,
}

/// The transmissions of an [`Archive`]. After an error, other than
/// [`EventReadReason::Json`], no more follow.
#[derive(Debug)]
pub struct EventLines {
    path: PathBuf,
    reader: Option<io::BufReader<io::Take<File>>>,
    maximum: NonZeroUsize,
    line: u64,
    finished: bool,
}

impl Iterator for EventLines {
    type Item = Result<ActivityEvent, EventReadError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let reader = self.reader.as_mut()?;
        let mut bytes = Vec::new();
        let result = loop {
            let available = match reader.fill_buf() {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.finished = true;
                    break Err(EventReadReason::Io(error));
                }
            };
            if available.is_empty() {
                self.finished = true;
                if bytes.is_empty() {
                    return None;
                }
                break Err(EventReadReason::Unterminated);
            }
            let newline = available.iter().position(|byte| *byte == b'\n');
            let count = newline.unwrap_or(available.len());
            if bytes
                .len()
                .checked_add(count)
                .is_none_or(|len| len > self.maximum.get())
            {
                self.finished = true;
                break Err(EventReadReason::TooLong {
                    maximum: self.maximum,
                });
            }
            if let Err(error) = bytes.try_reserve(count) {
                self.finished = true;
                break Err(EventReadReason::Allocation(error));
            }
            bytes.extend_from_slice(available.get(..count).unwrap_or_default());
            reader.consume(count + usize::from(newline.is_some()));
            if newline.is_some() {
                break serde_json::from_slice(&bytes).map_err(EventReadReason::Json);
            }
        };
        self.line = self.line.saturating_add(1);
        Some(result.map_err(|reason| EventReadError {
            path: self.path.clone(),
            line: self.line,
            reason,
        }))
    }
}

impl std::iter::FusedIterator for EventLines {}

/// Why a survey cannot go on.
#[derive(Debug, thiserror::Error)]
pub enum SurveyError {
    /// The HTTP client could not be made.
    #[error("HTTP client: {0}")]
    Client(#[source] reqwest::Error),
    /// The address of the website is no URL.
    #[error("address of the website: {0}")]
    Endpoint(#[source] <reqwest::Url as std::str::FromStr>::Err),
    /// The archive could not be read or written.
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    /// The archive has a damaged line.
    #[error(transparent)]
    Event(#[from] EventReadError),
    /// The archive has as many transmissions as [`SurveyLimits::max_seen`]
    /// allows, and another one came.
    #[error("the archive has {maximum} transmissions, as many as the limit allows")]
    SeenLimit {
        /// The limit.
        maximum: NonZeroUsize,
    },
    /// The last poll began less than [`MIN_INTERVAL_SECS`] ago.
    #[error("the next poll has to wait for {retry_after:?}")]
    TooSoon {
        /// How long to wait.
        retry_after: Duration,
    },
    /// The clock of this system cannot hold the time of the next poll.
    #[error("the time of the next poll is out of range")]
    Deadline,
    /// There is not enough memory for the transmissions.
    #[error("no memory for the transmissions: {0}")]
    Allocation(#[source] std::collections::TryReserveError),
}

/// Reads the website and adds what is new to an [`Archive`].
///
/// It knows the transmissions of its archive only as it was when it began, so
/// two surveyors would write the same transmissions twice.
///
/// ```no_run
/// use std::num::NonZeroUsize;
/// use std::path::Path;
///
/// use stargazer::survey::{SurveyLimits, Surveyor};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let limits = SurveyLimits::new(NonZeroUsize::new(1_000_000).ok_or("zero")?);
/// let operator = "N0CALL".parse()?;
/// let mut survey = Surveyor::new(Path::new("survey"), limits, operator)?;
/// let poll = survey.poll_once().await?;
/// println!("{} new transmissions, error: {:?}", poll.new_events, poll.error());
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Surveyor {
    client: reqwest::Client,
    archive: Archive,
    seen: HashSet<ActivityKey>,
    last_newest: Option<DateTime<Utc>>,
    limits: SurveyLimits,
    next_poll: Option<tokio::time::Instant>,
    endpoint: reqwest::Url,
}

impl Surveyor {
    /// Read which transmissions the archive below `base` has. The website learns
    /// the callsign `operator` with each request.
    ///
    /// # Errors
    ///
    /// Returns a [`SurveyError`] when the archive cannot be read, has a damaged
    /// line, or has more transmissions than the limit.
    pub fn new(
        base: &Path,
        limits: SurveyLimits,
        operator: RoutingCallsign,
    ) -> Result<Self, SurveyError> {
        let archive = Archive::new(base);
        let mut seen = HashSet::new();
        let mut last_newest = None;
        for ev in archive.events(limits.line_bytes)? {
            let ev = ev?;
            if last_newest.is_none_or(|n| ev.ts > n) {
                last_newest = Some(ev.ts);
            }
            let key = ev.key();
            if !seen.contains(&key) {
                reserve_identity(&mut seen, limits.max_seen)?;
                let _inserted = seen.insert(key);
            }
        }
        let agent = format!(
            "stargazer-survey/{} (operator {operator})",
            env!("CARGO_PKG_VERSION")
        );
        let client =
            crate::http::client(&agent, Duration::from_secs(15)).map_err(SurveyError::Client)?;
        Ok(Self {
            client,
            archive,
            seen,
            last_newest,
            limits,
            next_poll: None,
            endpoint: FEED_URL.parse().map_err(SurveyError::Endpoint)?,
        })
    }

    /// How many different transmissions the archive has.
    #[must_use]
    pub fn total_seen(&self) -> usize {
        self.seen.len()
    }

    /// Read the page once: save it, add the new transmissions, then the
    /// [`PollRecord`] that is also returned.
    ///
    /// A failure of the network or of the website is no error; the record has
    /// it. An answer must come within 15 seconds. The writes to the archive
    /// block the thread.
    ///
    /// If this call is cancelled, the archive has no record of the poll, and the
    /// next one must wait all the same.
    ///
    /// # Errors
    ///
    /// Returns [`SurveyError::TooSoon`] less than [`MIN_INTERVAL_SECS`] after the
    /// start of the last poll, and another [`SurveyError`] when the archive
    /// cannot take the result.
    pub async fn poll_once(&mut self) -> Result<PollRecord, SurveyError> {
        self.reserve_poll(tokio::time::Instant::now())?;
        let polled_at = Utc::now();
        let mut record = PollRecord {
            polled_at,
            http_status: None,
            bytes: 0,
            rows: 0,
            parse_skips: 0,
            new_events: 0,
            window_oldest: None,
            window_newest: None,
            gap_risk: false,
            error: None,
            failure: None,
        };

        match self.fetch().await {
            Err(e) => {
                record.error = Some(e.to_string());
                record.failure = Some(std::sync::Arc::new(PollFailure::Fetch(e)));
            }
            Ok(HttpResponse { status, body }) => {
                record.http_status = Some(status.as_u16());
                record.bytes = body.len();
                let _raw_path = self.archive.store_raw(polled_at, &body)?;
                if status.is_success() {
                    let parsed = ParsedFeed::from_html(&String::from_utf8_lossy(&body), polled_at);
                    record.rows = parsed.events.len();
                    record.parse_skips = parsed.parse_skips;
                    record.window_oldest = parsed.events.iter().map(|e| e.ts).min();
                    record.window_newest = parsed.events.iter().map(|e| e.ts).max();
                    record.gap_risk = self.last_newest.is_some_and(|prev| {
                        !parsed.events.is_empty() && parsed.events.iter().all(|e| e.ts > prev)
                    });

                    record.new_events = self.commit_events(&parsed.events)?;
                    if let Some(newest) = record.window_newest
                        && self.last_newest.is_none_or(|n| newest > n)
                    {
                        self.last_newest = Some(newest);
                    }
                } else {
                    let failure = PollFailure::HttpStatus(status);
                    record.error = Some(failure.to_string());
                    record.failure = Some(std::sync::Arc::new(failure));
                }
            }
        }

        self.archive.append_poll(&record, self.limits.line_bytes)?;
        Ok(record)
    }

    fn reserve_poll(&mut self, now: tokio::time::Instant) -> Result<(), SurveyError> {
        if let Some(deadline) = self.next_poll
            && now < deadline
        {
            return Err(SurveyError::TooSoon {
                retry_after: deadline - now,
            });
        }
        self.next_poll = Some(
            now.checked_add(Duration::from_secs(MIN_INTERVAL_SECS))
                .ok_or(SurveyError::Deadline)?,
        );
        Ok(())
    }

    fn commit_events(&mut self, events: &[ActivityEvent]) -> Result<usize, SurveyError> {
        let mut committed = 0;
        for event in events {
            let key = event.key();
            if self.seen.contains(&key) {
                continue;
            }
            reserve_identity(&mut self.seen, self.limits.max_seen)?;
            self.archive.append_event(event, self.limits.line_bytes)?;
            let _inserted = self.seen.insert(key);
            self.last_newest = Some(
                self.last_newest
                    .map_or(event.ts, |previous| previous.max(event.ts)),
            );
            committed += 1;
        }
        Ok(committed)
    }

    async fn fetch(&self) -> Result<HttpResponse, crate::FetchError> {
        crate::http::fetch(
            &self.client,
            self.endpoint.clone(),
            self.limits.response_bytes,
        )
        .await
    }
}

fn reserve_identity(
    seen: &mut HashSet<ActivityKey>,
    maximum: NonZeroUsize,
) -> Result<(), SurveyError> {
    if seen.len() >= maximum.get() {
        return Err(SurveyError::SeenLimit { maximum });
    }
    seen.try_reserve(1).map_err(SurveyError::Allocation)
}

/// How busy a module of a reflector was.
#[derive(Debug, Clone, Serialize)]
pub struct ReflectorActivity {
    /// The reflector, such as `REF001`.
    pub reflector: String,
    /// The module.
    pub module: char,
    /// How many transmissions there were.
    pub transmissions: usize,
    /// How many different stations sent them. The note after a callsign does
    /// not count.
    pub distinct_callsigns: usize,
    /// When the last one was.
    pub last_heard: DateTime<Utc>,
}

#[derive(Debug)]
struct Tally {
    transmissions: usize,
    callsigns: HashSet<String>,
    last_heard: DateTime<Utc>,
}

/// Counts the transmissions of each module since a moment.
///
/// ```no_run
/// use std::num::NonZeroUsize;
/// use std::path::Path;
///
/// use chrono::{TimeDelta, Utc};
/// use stargazer::survey::{ActivityRanking, Archive};
///
/// let mut ranking = ActivityRanking::new(Utc::now() - TimeDelta::hours(24));
/// let line_limit = NonZeroUsize::new(1 << 20).ok_or("zero")?;
/// for event in Archive::new(Path::new("survey")).events(line_limit)? {
///     ranking.observe(&event?);
/// }
/// for row in ranking.into_rows() {
///     println!("{} {}: {}", row.reflector, row.module, row.transmissions);
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct ActivityRanking {
    since: DateTime<Utc>,
    per: HashMap<(String, char), Tally>,
}

impl ActivityRanking {
    /// Count transmissions at `since` and later.
    #[must_use]
    pub fn new(since: DateTime<Utc>) -> Self {
        Self {
            since,
            per: HashMap::new(),
        }
    }

    /// Count a transmission, unless it is too old or has no reflector or module.
    pub fn observe(&mut self, event: &ActivityEvent) {
        if event.ts < self.since {
            return;
        }
        let (Some(reflector), Some(module)) = (event.reflector.as_ref(), event.module) else {
            return;
        };
        let callsign = event
            .mycall
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned();
        let tally = self
            .per
            .entry((reflector.clone(), module))
            .or_insert_with(|| Tally {
                transmissions: 0,
                callsigns: HashSet::new(),
                last_heard: event.ts,
            });
        tally.transmissions = tally.transmissions.saturating_add(1);
        let _inserted = tally.callsigns.insert(callsign);
        tally.last_heard = tally.last_heard.max(event.ts);
    }

    /// The modules, the busiest first, and those with as many transmissions by
    /// name.
    #[must_use]
    pub fn into_rows(self) -> Vec<ReflectorActivity> {
        let mut rows: Vec<_> = self
            .per
            .into_iter()
            .map(|((reflector, module), tally)| ReflectorActivity {
                reflector,
                module,
                transmissions: tally.transmissions,
                distinct_callsigns: tally.callsigns.len(),
                last_heard: tally.last_heard,
            })
            .collect();
        rows.sort_by(|a, b| {
            b.transmissions
                .cmp(&a.transmissions)
                .then_with(|| a.reflector.cmp(&b.reflector))
                .then_with(|| a.module.cmp(&b.module))
        });
        rows
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn rank_activity(events: &[ActivityEvent], since: DateTime<Utc>) -> Vec<ReflectorActivity> {
        let mut ranking = ActivityRanking::new(since);
        for event in events {
            ranking.observe(event);
        }
        ranking.into_rows()
    }

    /// Rows covering reflector routing, a local gateway and a note suffix.
    const FIXTURE: &str = concat!(
        "<table><caption>dplus Last Heard</caption>",
        "<tr><th>Date / Time</th><th>Gateway</th><th>MyCall</th><th>UrCall</th>",
        "<th>Reflector</th><th>RPT1</th><th>RPT2</th></tr>",
        "<tr><td class=odd><center>2026-07-11 03:51:34 UTC</center></td>",
        "<td class=odd><a href=\"?gateway=REF030\">REF030</a></td>",
        "<td class=odd><a class='TS1' href=\"http://qrz.com/db/W1AW\">W1AW</a></td>",
        "<td class=odd>CQCQCQ</td><td class=odd>REF030 C</td>",
        "<td class=odd>W1AW   C</td><td class=odd>REF030 C</td></tr>",
        "<tr><td class=even><center>2026-07-11 03:51:30 UTC</center></td>",
        "<td class=even><a href=\"?gateway=W1TEST\">W1TEST</a></td>",
        "<td class=even><a class='TS1' href=\"http://qrz.com/db/N0CALL\">N0CALL (ID52)</a></td>",
        "<td class=even>CQCQCQ</td><td class=even></td>",
        "<td class=even>W1TEST C</td><td class=even>W1TEST G</td></tr>",
        "<tr><td class=odd><center>2026-07-11 03:51:16 UTC</center></td>",
        "<td class=odd><a href=\"?gateway=REF004\">REF004</a></td>",
        "<td class=odd><a class='TS1' href=\"http://qrz.com/db/N0CALL\">N0CALL</a></td>",
        "<td class=odd>CQCQCQ</td><td class=odd>REF004 C</td>",
        "<td class=odd>N0CALL B</td><td class=odd>REF004 C</td></tr>",
        "</table>"
    );

    fn t0() -> DateTime<Utc> {
        DateTime::<Utc>::UNIX_EPOCH
    }

    #[test]
    fn parses_feed_rows() -> TestResult {
        let parsed = ParsedFeed::from_html(FIXTURE, t0());
        assert_eq!(parsed.events.len(), 3, "the header row is no event");
        assert_eq!(parsed.parse_skips, 0, "every row is read");

        let first = parsed.events.first().ok_or("row 0")?;
        assert_eq!(first.gateway, "REF030", "the gateway");
        assert_eq!(first.mycall, "W1AW", "the station");
        assert_eq!(first.reflector.as_deref(), Some("REF030"), "the reflector");
        assert_eq!(first.module, Some('C'), "the module");
        assert_eq!(
            first.ts.to_rfc3339(),
            "2026-07-11T03:51:34+00:00",
            "the time"
        );

        let local = parsed.events.get(1).ok_or("row 1")?;
        assert_eq!(local.gateway, "W1TEST", "the gateway");
        assert_eq!(local.mycall, "N0CALL (ID52)", "the station with its note");
        assert!(local.reflector.is_none(), "local traffic");
        assert!(local.module.is_none(), "local traffic");
        Ok(())
    }

    #[test]
    fn strip_tags_handles_nested_markup_and_entities() {
        for (markup, text) in [
            ("<center>2026</center>", "2026"),
            ("<a href=\"x\">W1AW</a>", "W1AW"),
            ("A&nbsp;B &amp; C", "A B & C"),
        ] {
            assert_eq!(strip_tags(markup), text, "{markup}");
        }
    }

    #[test]
    fn split_reflector_variants() {
        assert_eq!(
            split_reflector("REF030 C"),
            (Some("REF030".to_string()), Some('C'))
        );
        assert_eq!(split_reflector("  "), (None, None));
        assert_eq!(
            split_reflector("REF030"),
            (Some("REF030".to_string()), None)
        );
    }

    #[test]
    fn dedupe_key_is_stable_across_polls() {
        let a = ParsedFeed::from_html(FIXTURE, t0());
        let b = ParsedFeed::from_html(
            FIXTURE,
            DateTime::<Utc>::UNIX_EPOCH + chrono::TimeDelta::seconds(60),
        );
        let ka: Vec<ActivityKey> = a.events.iter().map(ActivityEvent::key).collect();
        let kb: Vec<ActivityKey> = b.events.iter().map(ActivityEvent::key).collect();
        assert_eq!(ka, kb, "the time of the poll does not count");
    }

    #[test]
    fn ranking_counts_and_sorts() -> TestResult {
        let parsed = ParsedFeed::from_html(FIXTURE, t0());
        let ranked = rank_activity(&parsed.events, t0());
        assert_eq!(ranked.len(), 2, "local traffic does not count");
        let top = ranked.first().ok_or("top")?;
        assert_eq!(top.transmissions, 1);
        assert_eq!(top.distinct_callsigns, 1);
        assert_eq!(top.reflector, "REF004", "equally busy ones by name");
        Ok(())
    }

    #[test]
    fn ranking_respects_window() {
        let parsed = ParsedFeed::from_html(FIXTURE, t0());
        let future = DateTime::<Utc>::UNIX_EPOCH + chrono::TimeDelta::days(30_000);
        assert!(rank_activity(&parsed.events, future).is_empty());
    }

    #[test]
    fn archive_roundtrip_and_dedupe_seed() -> TestResult {
        let dir = tempfile::tempdir()?;
        let archive = Archive::new(dir.path());
        let parsed = ParsedFeed::from_html(FIXTURE, t0());
        let maximum = NonZeroUsize::new(4096).ok_or("maximum")?;
        for event in &parsed.events {
            archive.append_event(event, maximum)?;
        }
        let loaded = archive.events(maximum)?.collect::<Result<Vec<_>, _>>()?;
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded, parsed.events);
        Ok(())
    }

    #[test]
    fn raw_path_is_date_partitioned() {
        let archive = Archive::new(Path::new("survey"));
        let ts = parse_feed_ts("2026-07-11 03:51:34 UTC");
        assert!(ts.is_some());
        if let Some(ts) = ts {
            let p = archive.raw_path(ts);
            assert!(
                p.ends_with("dplusmon/raw/2026-07-11/20260711T035134Z.html"),
                "got {p:?}"
            );
        }
    }

    const fn limits() -> SurveyLimits {
        SurveyLimits::new(const { NonZeroUsize::new(100).unwrap() })
    }

    fn surveyor(base: &Path) -> Result<Surveyor, Box<dyn std::error::Error>> {
        Ok(Surveyor::new(base, limits(), "N0CALL".parse()?)?)
    }

    #[test]
    fn event_identity_preserves_boundaries_and_timestamp_precision() -> TestResult {
        let parsed = ParsedFeed::from_html(FIXTURE, t0());
        let mut left = parsed.events.first().ok_or("event")?.clone();
        let mut right = left.clone();
        left.gateway = "A|B".to_owned();
        left.mycall = "C".to_owned();
        right.gateway = "A".to_owned();
        right.mycall = "B|C".to_owned();
        assert_ne!(left.key(), right.key());
        right = left.clone();
        right.ts += chrono::TimeDelta::nanoseconds(1);
        assert_ne!(left.key(), right.key());
        Ok(())
    }

    #[test]
    fn a_line_and_its_end_are_written_in_one_piece() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("activity.jsonl");
        let mut pieces = Vec::new();
        append_bytes(&path, b"first", |file, bytes| {
            pieces.push(bytes.to_vec());
            file.write_all(bytes)
        })?;
        assert_eq!(pieces, [b"first\n"], "what is written at once");
        assert_eq!(std::fs::read(&path)?, b"first\n", "and nothing else");
        Ok(())
    }

    #[test]
    fn failed_append_rolls_back_bytes_and_can_be_retried() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("activity.jsonl");
        append_bytes(&path, b"first", io::Write::write_all)?;
        let before = std::fs::read(&path)?;
        let result = append_bytes(&path, b"second", |file, bytes| {
            file.write_all(bytes.get(..3).ok_or_else(|| io::Error::other("prefix"))?)?;
            Err(io::Error::other("injected write failure"))
        });
        assert!(matches!(result, Err(ArchiveError::Io { .. })), "{result:?}");
        assert_eq!(std::fs::read(&path)?, before);
        append_bytes(&path, b"second", io::Write::write_all)?;
        assert_eq!(std::fs::read(&path)?, b"first\nsecond\n");
        Ok(())
    }

    #[test]
    fn seen_state_changes_only_after_committed_append_and_deduplicates_batch() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut poller = surveyor(directory.path())?;
        let events = ParsedFeed::from_html(FIXTURE, t0()).events;
        let event = events.first().ok_or("event")?;
        std::fs::create_dir_all(poller.archive.activity_path())?;
        assert!(poller.commit_events(std::slice::from_ref(event)).is_err());
        assert_eq!(poller.total_seen(), 0);
        std::fs::remove_dir(poller.archive.activity_path())?;
        assert_eq!(poller.commit_events(&[event.clone(), event.clone()])?, 1);
        assert_eq!(poller.total_seen(), 1);
        assert_eq!(
            poller
                .archive
                .events(limits().line_bytes)?
                .collect::<Result<Vec<_>, _>>()?,
            vec![event.clone()]
        );
        Ok(())
    }

    #[test]
    fn archive_lines_report_json_length_tail_and_lock_failures() -> TestResult {
        let directory = tempfile::tempdir()?;
        let archive = Archive::new(directory.path());
        let event = ParsedFeed::from_html(FIXTURE, t0())
            .events
            .into_iter()
            .next()
            .ok_or("event")?;
        archive.append_event(&event, limits().line_bytes)?;
        let file = LockedFile::new(File::open(archive.activity_path())?)?;
        assert!(matches!(
            archive.append_event(&event, limits().line_bytes),
            Err(ArchiveError::Lock { .. })
        ));
        drop(file);
        let mut contents = b"invalid JSON\n".to_vec();
        contents.extend_from_slice(&serde_json::to_vec(&event)?);
        contents.push(b'\n');
        std::fs::write(archive.activity_path(), &contents)?;
        let mut lines = archive.events(limits().line_bytes)?;
        let first = lines.next().ok_or("line one")?;
        assert!(
            matches!(
                first,
                Err(EventReadError {
                    line: 1,
                    reason: EventReadReason::Json(_),
                    ..
                })
            ),
            "{first:?}"
        );
        assert_eq!(lines.next().ok_or("line two")??, event);
        assert!(lines.next().is_none());
        std::fs::write(archive.activity_path(), serde_json::to_vec(&event)?)?;
        assert!(matches!(
            archive.events(limits().line_bytes)?.next(),
            Some(Err(EventReadError {
                reason: EventReadReason::Unterminated,
                ..
            }))
        ));
        assert!(matches!(
            archive.append_event(&event, limits().line_bytes),
            Err(ArchiveError::Unterminated(_))
        ));
        let tiny = NonZeroUsize::new(2).ok_or("tiny")?;
        assert!(matches!(
            archive.events(tiny)?.next(),
            Some(Err(EventReadError {
                reason: EventReadReason::TooLong { .. },
                ..
            }))
        ));
        assert!(matches!(
            archive.append_event(&event, tiny),
            Err(ArchiveError::LineTooLong { .. })
        ));
        Ok(())
    }

    #[test]
    fn raw_snapshots_never_replace_same_timestamp_and_readers_have_fixed_snapshot() -> TestResult {
        let directory = tempfile::tempdir()?;
        let archive = Archive::new(directory.path());
        let first = archive.store_raw(t0(), b"first")?;
        let second = archive.store_raw(t0(), b"second")?;
        assert_ne!(first, second);
        assert_eq!(std::fs::read(first)?, b"first");
        assert_eq!(std::fs::read(second)?, b"second");
        let events = ParsedFeed::from_html(FIXTURE, t0()).events;
        let first = events.first().ok_or("event")?;
        archive.append_event(first, limits().line_bytes)?;
        let snapshot = archive.events(limits().line_bytes)?;
        archive.append_event(events.get(1).ok_or("second event")?, limits().line_bytes)?;
        assert_eq!(
            snapshot.collect::<Result<Vec<_>, _>>()?,
            vec![first.clone()]
        );
        Ok(())
    }

    #[test]
    fn poll_floor_is_committed_before_network_work_and_identity_bound_is_exact() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut poller = surveyor(directory.path())?;
        let start = tokio::time::Instant::now();
        poller.reserve_poll(start)?;
        assert!(matches!(
            poller.reserve_poll(start + Duration::from_secs(29)),
            Err(SurveyError::TooSoon { .. })
        ));
        poller.reserve_poll(start + Duration::from_secs(30))?;
        poller.limits = SurveyLimits::new(NonZeroUsize::new(2).ok_or("limit")?);
        let events = ParsedFeed::from_html(FIXTURE, t0()).events;
        assert!(matches!(
            poller.commit_events(&events),
            Err(SurveyError::SeenLimit { .. })
        ));
        assert_eq!(poller.total_seen(), 2);
        assert_eq!(
            poller
                .archive
                .events(limits().line_bytes)?
                .collect::<Result<Vec<_>, _>>()?
                .len(),
            2
        );
        poller.limits = limits();
        assert_eq!(poller.commit_events(&events)?, 1);
        assert_eq!(poller.total_seen(), 3);
        Ok(())
    }
}
