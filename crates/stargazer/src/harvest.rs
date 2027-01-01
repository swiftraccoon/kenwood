// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Downloads the recordings that reflectors publish on their dashboards.
//!
//! A REF reflector can list the transmissions of a day on a web page, each with
//! an `.mp3`, a `.txt` and a `.dvrec` file. [`plan`] compares the list with the
//! local recordings of that day, and a [`Harvester`] downloads what they lack.
//!
//! A published and a local transmission count as the same one if station and
//! stream ID are the same and they begin at most two minutes apart. That does
//! not prove that both have the same frames.
//!
//! The harvester is polite: it tells the server the callsign of its operator,
//! follows `robots.txt` as
//! [RFC 9309](https://www.rfc-editor.org/rfc/rfc9309.html) says, waits at least
//! two seconds between two downloads, and stops after three failed ones in a
//! row.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read as _, Write};
use std::num::NonZeroUsize;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use dstar_gateway_core::{Module, RoutingCallsign, StreamId};
use durable_file::Access;
use recorder_core::file_name_part;
use serde::{Deserialize, Serialize};

use crate::config::{ReflectorName, TargetKey};
use crate::http::HttpResponse;

/// What the server learns about this program: its version, its purpose and its
/// operator.
fn build_user_agent(operator: RoutingCallsign) -> String {
    let mut ua = concat!(
        "stargazer-harvest/",
        env!("CARGO_PKG_VERSION"),
        " (amateur radio research; pairing our own reflector captures"
    )
    .to_string();
    ua.push_str("; operator ");
    ua.push_str(&operator.to_string());
    ua.push(')');
    ua
}

/// A line `Allow` or `Disallow`.
#[derive(Debug)]
struct RobotsRule {
    pattern: Vec<u8>,
    exact: bool,
    allow: bool,
    priority: usize,
}

/// The rules of a `robots.txt` for `stargazer-harvest`, or those for all
/// programs if it does not name this one.
#[derive(Debug, Default)]
struct RobotsRules(Vec<RobotsRule>);
impl RobotsRules {
    fn new(body: &str) -> Self {
        let records = || {
            body.lines()
                .filter_map(|line| line.split('#').next()?.trim().split_once(':'))
                .map(|(key, value)| (key.trim(), value.trim()))
        };
        let specific = records().any(|(key, value)| {
            key.eq_ignore_ascii_case("user-agent")
                && value.eq_ignore_ascii_case("stargazer-harvest")
        });
        let mut applies = false;
        let mut in_rules = false;
        let mut rules = Vec::new();
        for (key, value) in records() {
            if key.eq_ignore_ascii_case("user-agent") {
                if in_rules {
                    applies = false;
                    in_rules = false;
                }
                if value.eq_ignore_ascii_case("stargazer-harvest") || (!specific && value == "*") {
                    applies = true;
                }
            } else if key.eq_ignore_ascii_case("allow") || key.eq_ignore_ascii_case("disallow") {
                in_rules = true;
                if applies && !value.is_empty() {
                    let exact = value.ends_with('$');
                    let raw = value.strip_suffix('$').unwrap_or(value);
                    let pattern = normalize_robots_path(raw, true);
                    let priority = pattern.len() + usize::from(exact);
                    rules.push(RobotsRule {
                        pattern,
                        exact,
                        priority,
                        allow: key.eq_ignore_ascii_case("allow"),
                    });
                }
            }
        }
        Self(rules)
    }

    fn disallows(&self, path: &str) -> bool {
        let path = normalize_robots_path(path, false);
        let best = self
            .0
            .iter()
            .filter(|rule| wildcard_matches(&rule.pattern, &path, rule.exact))
            .max_by_key(|rule| (rule.priority, rule.allow));
        best.is_some_and(|rule| !rule.allow)
    }
}

fn normalize_robots_path(value: &str, pattern: bool) -> Vec<u8> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut normalized = Vec::with_capacity(value.len());
    let mut bytes = value.as_bytes().iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut following = bytes.clone();
            if let (Some(high), Some(low)) = (following.next(), following.next())
                && let (Some(high), Some(low)) =
                    (char::from(high).to_digit(16), char::from(low).to_digit(16))
                && let Ok(decoded) = u8::try_from(high * 16 + low)
            {
                bytes = following;
                if decoded.is_ascii_alphanumeric() || b"-._~".contains(&decoded) {
                    normalized.push(decoded);
                } else {
                    normalized.push(b'%');
                    normalized.push(*HEX.get(usize::from(decoded >> 4)).unwrap_or(&b'0'));
                    normalized.push(*HEX.get(usize::from(decoded & 15)).unwrap_or(&b'0'));
                }
                continue;
            }
        }
        if !byte.is_ascii() || byte == b'$' || (!pattern && byte == b'*') {
            normalized.push(b'%');
            normalized.push(*HEX.get(usize::from(byte >> 4)).unwrap_or(&b'0'));
            normalized.push(*HEX.get(usize::from(byte & 15)).unwrap_or(&b'0'));
        } else {
            normalized.push(byte);
        }
    }
    normalized
}

fn wildcard_matches(pattern: &[u8], path: &[u8], exact: bool) -> bool {
    let mut pattern_offset = 0;
    let mut path_offset = 0;
    let mut star = None;
    let mut retry = 0;
    while path_offset < path.len() {
        if pattern_offset == pattern.len() && !exact {
            return true;
        }
        if pattern.get(pattern_offset) == Some(&b'*') {
            star = Some(pattern_offset);
            pattern_offset += 1;
            retry = path_offset;
        } else if pattern.get(pattern_offset) == path.get(path_offset) {
            pattern_offset += 1;
            path_offset += 1;
        } else if let Some(star) = star {
            retry += 1;
            path_offset = retry;
            pattern_offset = star + 1;
        } else {
            return false;
        }
    }
    while pattern.get(pattern_offset) == Some(&b'*') {
        pattern_offset += 1;
    }
    pattern_offset == pattern.len()
}

/// The least time between two downloads: 2 seconds.
pub const POLITE_GAP: Duration = Duration::from_secs(2);

/// After so many failed downloads in a row, a run leaves the server alone.
const MAX_CONSECUTIVE_FAILURES: usize = 3;

/// How far apart the starts of a published and a local transmission may be, if
/// they are the same one.
const MATCH_TOLERANCE_SECS: i64 = 120;

/// The kinds of files that a reflector publishes for a transmission.
const PUBLISHED_EXTENSIONS: [&str; 3] = ["dvrec", "mp3", "txt"];

/// A transmission that a reflector publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedTx {
    stem: String,
    system: String,
    module: char,
    started_at: DateTime<Utc>,
    mycall: String,
    stream_id: StreamId,
    extensions: BTreeSet<String>,
}

impl PublishedTx {
    /// The name of its files without the extension.
    #[must_use]
    pub fn stem(&self) -> &str {
        &self.stem
    }
    /// The reflector, such as `REF030`.
    #[must_use]
    pub fn system(&self) -> &str {
        &self.system
    }
    /// The module, an uppercase letter.
    #[must_use]
    pub const fn module(&self) -> char {
        self.module
    }
    /// When it began, by the clock of the reflector.
    #[must_use]
    pub const fn started_at(&self) -> DateTime<Utc> {
        self.started_at
    }
    /// The callsign of the station.
    #[must_use]
    pub fn mycall(&self) -> &str {
        &self.mycall
    }
    /// The stream ID.
    #[must_use]
    pub const fn stream_id(&self) -> StreamId {
        self.stream_id
    }
    /// The extensions of its files, some of `dvrec`, `mp3` and `txt`.
    pub fn extensions(&self) -> std::collections::btree_set::Iter<'_, String> {
        self.extensions.iter()
    }
}

/// What the metadata of a local recording says about its transmission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalRecording {
    stem: String,
    callsign: String,
    stream_id: StreamId,
    started_at: DateTime<Utc>,
    gaps: u64,
}

impl LocalRecording {
    /// The name of its files without the extension.
    #[must_use]
    pub fn stem(&self) -> &str {
        &self.stem
    }
    /// The callsign of the station as file names show it, or `UNKNOWN`.
    #[must_use]
    pub fn callsign(&self) -> &str {
        &self.callsign
    }
    /// The stream ID.
    #[must_use]
    pub const fn stream_id(&self) -> StreamId {
        self.stream_id
    }
    /// When it began, by the clock of the recorder.
    #[must_use]
    pub const fn started_at(&self) -> DateTime<Utc> {
        self.started_at
    }
    /// How many frames got lost.
    #[must_use]
    pub const fn gaps(&self) -> u64 {
        self.gaps
    }
}

/// The local recordings of a day.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LoadedLocal {
    /// The recordings by their start.
    pub recordings: Vec<LocalRecording>,
    /// How many `.json` files could not be read or are no metadata.
    pub skipped: usize,
}

/// Why a file is downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FetchReason {
    /// There is a local recording, and this is the audio of the reflector, to
    /// compare both.
    PairedAudio,
    /// There is a local recording, and this is what the reflector notes about
    /// the transmission.
    PairedSidecar,
    /// The local recording lacks frames, and this is the packet log of the
    /// reflector.
    GapFillDvrec,
    /// There is no local recording. Every file is taken.
    Salvage,
}

/// A file to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchItem {
    file_name: String,
    reason: FetchReason,
    local_stem: Option<String>,
}

impl FetchItem {
    /// The name of the file, which never leads into another directory.
    #[must_use]
    pub fn file_name(&self) -> &str {
        &self.file_name
    }
    /// Why it is wanted.
    #[must_use]
    pub const fn reason(&self) -> FetchReason {
        self.reason
    }
    /// The name of the local recording of the same transmission, without an
    /// extension.
    #[must_use]
    pub fn local_stem(&self) -> Option<&str> {
        self.local_stem.as_deref()
    }
}

/// What to download for a day, and how the lists of both sides compare.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HarvestPlan {
    /// The files, by the start of their transmissions.
    pub items: Vec<FetchItem>,
    /// How many published transmissions have a local recording.
    pub matched: usize,
    /// How many published transmissions have none.
    pub published_only: usize,
    /// How many local recordings are not published.
    pub local_only: usize,
    /// How many files are wanted, but were downloaded before.
    pub skipped_existing: usize,
}

/// Decode `%XX`. What is no such code stays as it is.
fn percent_decode(s: &str) -> String {
    const fn hex_val(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while let Some(&b) = bytes.get(i) {
        if b == b'%'
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).copied().and_then(hex_val),
                bytes.get(i + 2).copied().and_then(hex_val),
            )
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8_lossy_owned(out)
}

/// Whether a file with this name lands in the directory for which it is meant,
/// on every system.
///
/// The names come from a server that may be hostile. One with a separator, with
/// `..` or with an absolute path would be written somewhere else.
fn is_safe_basename(name: &str) -> bool {
    use std::path::Component;
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    ) && !name.ends_with([' ', '.'])
        && name.len() <= 255
        && name
            .chars()
            .all(|character| !character.is_control() && !"<>:\"/\\|?*".contains(character))
}

/// Read a name such as `REF030-C--20260102-030405.678--W1AW--1a2b.mp3`: the
/// reflector and the module, the start in UTC, the station, the stream ID and
/// the extension.
fn parse_published_name(file_name: &str) -> Option<(PublishedTx, String)> {
    let (stem, ext) = file_name.rsplit_once('.')?;
    if !PUBLISHED_EXTENSIONS.contains(&ext) {
        return None;
    }
    let segments: Vec<&str> = stem.split("--").collect();
    if segments.len() < 4 {
        return None;
    }
    let (system, module_str) = segments.first()?.rsplit_once('-')?;
    let mut module_chars = module_str.chars();
    let module = match (module_chars.next(), module_chars.next()) {
        (Some(c), None) if c.is_ascii_uppercase() => c,
        _ => return None,
    };
    if system.is_empty() {
        return None;
    }
    let started_at = chrono::NaiveDateTime::parse_from_str(segments.get(1)?, "%Y%m%d-%H%M%S%.3f")
        .ok()?
        .and_utc();
    let stream_raw = segments.last()?;
    if stream_raw.len() != 4 || !stream_raw.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    // The callsign field may have dashes.
    let mycall = segments.get(2..segments.len() - 1)?.join("--");
    if mycall.is_empty() {
        return None;
    }
    Some((
        PublishedTx {
            stem: stem.to_string(),
            system: system.to_string(),
            module,
            started_at,
            mycall,
            stream_id: StreamId::new(u16::from_str_radix(stream_raw, 16).ok()?)?,
            extensions: BTreeSet::new(),
        },
        ext.to_string(),
    ))
}

/// The transmissions on the web page of a day, by their start.
///
/// Links to anything else are ignored, and so are names that would lead into
/// another directory.
///
/// ```
/// use stargazer::harvest::parse_listing;
///
/// let page = r#"
/// <a href="/streams/2026/01/">Parent Directory</a>
/// <a href="REF030-C--20260102-030405.678--W1AW--1a2b.mp3">...</a>
/// <a href="REF030-C--20260102-030405.678--W1AW--1a2b.txt">...</a>"#;
/// for transmission in parse_listing(page) {
///     assert_eq!(transmission.mycall(), "W1AW");
///     assert!(transmission.extensions().eq(["mp3", "txt"]));
/// }
/// ```
#[must_use]
pub fn parse_listing(html: &str) -> Vec<PublishedTx> {
    let mut names: BTreeSet<String> = BTreeSet::new();
    let mut rest = html;
    while let Some(pos) = rest.find("href=\"") {
        rest = rest.get(pos + 6..).unwrap_or("");
        let Some(end) = rest.find('"') else { break };
        let href = rest.get(..end).unwrap_or("");
        // Links to directories have a '/', those that sort the page a '?'. A
        // decoded name can still have a '/', from `%2F`.
        if !href.contains('/') && !href.contains('?') {
            let decoded = percent_decode(href);
            if is_safe_basename(&decoded) {
                let _unused = names.insert(decoded);
            }
        }
        rest = rest.get(end..).unwrap_or("");
    }
    let mut by_stem: BTreeMap<String, PublishedTx> = BTreeMap::new();
    for name in &names {
        if let Some((tx, ext)) = parse_published_name(name) {
            let entry = by_stem.entry(tx.stem.clone()).or_insert(tx);
            let _unused = entry.extensions.insert(ext);
        }
    }
    let mut txs: Vec<PublishedTx> = by_stem.into_values().collect();
    txs.sort_by(|a, b| {
        a.started_at
            .cmp(&b.started_at)
            .then_with(|| a.stem.cmp(&b.stem))
    });
    txs
}

impl LoadedLocal {
    /// Read the metadata of the recordings in the directory of a day. A
    /// directory that does not exist has none.
    ///
    /// A file with more than `maximum` bytes is not read, and counts as
    /// [`Self::skipped`].
    ///
    /// # Errors
    ///
    /// Returns the error of the system when the directory cannot be read.
    pub fn from_directory(date_dir: &Path, maximum: NonZeroUsize) -> std::io::Result<Self> {
        let mut out = Self::default();
        for entry in directory_entries(date_dir)? {
            let path = entry?.path();
            if path.extension() != Some("json".as_ref()) {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                out.skipped += 1;
                continue;
            };
            let doc = read_at_most(&path, maximum)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<SidecarDoc>(&bytes).ok());
            let Some(doc) = doc else {
                out.skipped += 1;
                continue;
            };
            let Some(stream_id) = parse_stream_id(&doc.stream_id) else {
                out.skipped += 1;
                continue;
            };
            out.recordings.push(LocalRecording {
                stem: stem.to_string(),
                callsign: file_name_part(
                    &doc.header
                        .map(|header| header.my_callsign)
                        .unwrap_or_default(),
                ),
                stream_id,
                started_at: doc.started_at,
                gaps: doc.frames.map_or(0, |f| f.gaps),
            });
        }
        out.recordings.sort_by(|a, b| {
            a.started_at
                .cmp(&b.started_at)
                .then_with(|| a.stem.cmp(&b.stem))
        });
        Ok(out)
    }
}

fn parse_stream_id(text: &str) -> Option<StreamId> {
    if text.len() != 4 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    StreamId::new(u16::from_str_radix(text, 16).ok()?)
}

/// Read a file of at most `maximum` bytes. A longer one is an error.
pub(crate) fn read_at_most(path: &Path, maximum: NonZeroUsize) -> std::io::Result<Vec<u8>> {
    let limit = u64::try_from(maximum.get()).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    let length = std::fs::File::open(path)?
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if length > maximum.get() {
        let message = format!("the file has more than {maximum} bytes");
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            message,
        ));
    }
    Ok(bytes)
}

/// The part of a recording's metadata that is needed here.
#[derive(Debug, Deserialize)]
struct SidecarDoc {
    stream_id: String,
    started_at: DateTime<Utc>,
    #[serde(default)]
    frames: Option<SidecarFrames>,
    #[serde(default)]
    header: Option<SidecarHeader>,
}

#[derive(Debug, Deserialize)]
struct SidecarFrames {
    #[serde(default)]
    gaps: u64,
}

#[derive(Debug, Deserialize)]
struct SidecarHeader {
    my_callsign: String,
}

/// Compare the published transmissions of `module` with the local recordings of
/// the day, and decide what to download.
///
/// Of a transmission that is also recorded here, the audio and the notes are
/// wanted, and the packet log only if frames got lost here. Of any other, every
/// file is wanted. `existing` has the names of the files that were downloaded
/// before.
#[must_use]
pub fn plan(
    published: &[PublishedTx],
    local: &[LocalRecording],
    module: Module,
    existing: &BTreeSet<String>,
) -> HarvestPlan {
    let mut result = HarvestPlan::default();

    let mut locals_by_key: BTreeMap<(&str, u16), Vec<usize>> = BTreeMap::new();
    for (i, rec) in local.iter().enumerate() {
        locals_by_key
            .entry((rec.callsign.as_str(), rec.stream_id.get()))
            .or_default()
            .push(i);
    }

    let mut claimed = vec![false; local.len()];
    let mut pairs: Vec<(&PublishedTx, Option<&LocalRecording>)> = Vec::new();
    for tx in published.iter().filter(|t| t.module == module.as_char()) {
        let key = (file_name_part(&tx.mycall), tx.stream_id.get());
        let best = locals_by_key
            .get(&(key.0.as_str(), key.1))
            .into_iter()
            .flatten()
            .filter(|&&i| claimed.get(i).is_some_and(|c| !*c))
            .filter_map(|&i| {
                let rec = local.get(i)?;
                let skew = (rec.started_at - tx.started_at).num_seconds().abs();
                (skew <= MATCH_TOLERANCE_SECS).then_some((i, rec, skew))
            })
            .min_by_key(|&(_, _, skew)| skew);
        if let Some((i, rec, _)) = best {
            if let Some(slot) = claimed.get_mut(i) {
                *slot = true;
            }
            result.matched += 1;
            pairs.push((tx, Some(rec)));
        } else {
            result.published_only += 1;
            pairs.push((tx, None));
        }
    }
    result.local_only = claimed.iter().filter(|&&c| !c).count();

    for (tx, matched_local) in pairs {
        let wanted: Vec<(&str, FetchReason)> = matched_local.map_or_else(
            || {
                tx.extensions
                    .iter()
                    .map(|e| (e.as_str(), FetchReason::Salvage))
                    .collect()
            },
            |rec| {
                let mut w = vec![
                    ("mp3", FetchReason::PairedAudio),
                    ("txt", FetchReason::PairedSidecar),
                ];
                if rec.gaps > 0 {
                    w.push(("dvrec", FetchReason::GapFillDvrec));
                }
                w
            },
        );
        for (ext, reason) in wanted {
            if !tx.extensions.contains(ext) {
                continue; // The reflector does not publish it.
            }
            let file_name = format!("{}.{ext}", tx.stem);
            if existing.contains(&file_name) {
                result.skipped_existing += 1;
                continue;
            }
            result.items.push(FetchItem {
                file_name,
                reason,
                local_stem: matched_local.map(|rec| rec.stem.clone()),
            });
        }
    }
    result
}

/// Why a run failed. Failures of the server are no such error; the
/// [`RunRecord`] has them.
#[derive(Debug, thiserror::Error)]
pub enum HarvestError {
    /// The address of the dashboard is not known. It is known only for a
    /// reflector whose name is `REF` and a number.
    #[error("the address of the dashboard of {0} is not known; give its URL")]
    BaseUrl(TargetKey),
    /// The HTTP client could not be made.
    #[error("HTTP client: {0}")]
    Client(#[source] reqwest::Error),
    /// The local recordings could not be read, or `harvest.jsonl` not written.
    #[error("recordings: {0}")]
    Io(#[from] std::io::Error),
    /// A record has no JSON form.
    #[error("harvest.jsonl: {0}")]
    Serialize(#[from] serde_json::Error),
    /// A downloaded file was not saved, or `harvest.jsonl` not created.
    #[error(transparent)]
    Save(#[from] durable_file::Error),
    /// The clock of this system cannot hold the time of the next download.
    #[error("the time of the next download is out of range")]
    PacingDeadline,
}

/// What a run found and did.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    /// When it began.
    pub run_at: DateTime<Utc>,
    /// The reflector and its module, such as `REF030-C`.
    pub target: String,
    /// The day of the transmissions, in UTC.
    pub date: NaiveDate,
    /// The web page with the files of the day.
    pub listing_url: String,
    /// The HTTP status of the page. `None` if no answer came. 404 means that
    /// nothing was published on that day.
    pub http_status: Option<u16>,
    /// How many transmissions of the module are published.
    pub published_tx: usize,
    /// How many local recordings there are.
    pub local_recordings: usize,
    /// How many local `.json` files could not be read or are no metadata.
    pub local_skipped: usize,
    /// How many published transmissions have a local recording.
    pub matched: usize,
    /// How many published transmissions have none.
    pub published_only: usize,
    /// How many local recordings are not published.
    pub local_only: usize,
    /// How many files were to be downloaded.
    pub planned: usize,
    /// How many were downloaded.
    pub downloaded: usize,
    /// How many downloads failed. The next run tries them again.
    pub failed: usize,
    /// How many wanted files were there already.
    pub skipped_existing: usize,
    /// How many wanted files `robots.txt` forbids.
    #[serde(default)]
    pub blocked_by_robots: usize,
    /// Whether [`HarvestOptions::with_limit`] left some files for a later run.
    pub truncated: bool,
    /// Whether nothing was to be downloaded or written.
    pub dry_run: bool,
    error: Option<String>,
    #[serde(skip)]
    live_failure: Option<std::sync::Arc<HarvestFailure>>,
}

impl RunRecord {
    fn new(target: &TargetKey, date: NaiveDate, listing: &reqwest::Url, dry_run: bool) -> Self {
        Self {
            run_at: Utc::now(),
            target: target.to_string(),
            date,
            listing_url: listing.to_string(),
            http_status: None,
            published_tx: 0,
            local_recordings: 0,
            local_skipped: 0,
            matched: 0,
            published_only: 0,
            local_only: 0,
            planned: 0,
            downloaded: 0,
            failed: 0,
            skipped_existing: 0,
            blocked_by_robots: 0,
            truncated: false,
            dry_run,
            error: None,
            live_failure: None,
        }
    }

    /// Note why the run ended early.
    fn stop(&mut self, failure: HarvestFailure) {
        self.error = Some(failure.to_string());
        self.live_failure = Some(std::sync::Arc::new(failure));
    }

    /// Why the run ended early, in words. `None` if it came to its end, also
    /// when some downloads [`failed`](Self::failed).
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    /// Why the run ended early, or else why the last failed download failed.
    /// `None` for a record that was read from a file.
    #[must_use]
    pub fn failure(&self) -> Option<&HarvestFailure> {
        self.live_failure.as_deref()
    }
}

/// What a run asked the server for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FetchStage {
    /// The file `robots.txt`, which says what a program may fetch.
    Robots,
    /// The list of the files of a day.
    Listing,
    /// One file.
    Download,
}

impl std::fmt::Display for FetchStage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Robots => "robots.txt",
            Self::Listing => "listing",
            Self::Download => "download",
        })
    }
}

/// Why a run ended early, or why its last failed download failed.
#[derive(Debug, thiserror::Error)]
pub enum HarvestFailure {
    /// No complete answer came.
    #[error("{stage}: {source}")]
    Fetch {
        /// What was asked for.
        stage: FetchStage,
        /// What went wrong.
        #[source]
        source: crate::FetchError,
    },
    /// The server answered with a status that is no success.
    #[error("{stage}: HTTP {status}")]
    HttpStatus {
        /// What was asked for.
        stage: FetchStage,
        /// The status.
        status: reqwest::StatusCode,
    },
    /// The server does not want programs to read the list of files.
    #[error("robots.txt forbids the listing")]
    RobotsDisallowed,
    /// Three downloads failed in a row. The next run tries the rest again.
    #[error("stopped after three failed downloads in a row, the last with {0}")]
    DownloadBreaker(#[source] std::sync::Arc<Self>),
}

/// What became of a download.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRecord {
    /// When it began.
    pub fetched_at: DateTime<Utc>,
    /// The name of the file.
    pub file_name: String,
    /// Its address.
    pub url: String,
    /// The HTTP status of the answer. `None` if none came.
    pub http_status: Option<u16>,
    /// How many bytes were saved.
    pub bytes: usize,
    /// Why the file was wanted.
    pub reason: FetchReason,
    /// The name of the local recording of the same transmission, without an
    /// extension.
    pub local_stem: Option<String>,
    /// Why the download failed.
    pub error: Option<String>,
}

/// A line of `harvest.jsonl`, the file that says where the downloaded files
/// come from. Its field `record` is `run` or `file`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "kebab-case")]
pub enum ManifestRecord {
    /// The end of a run.
    Run(RunRecord),
    /// A download.
    File(FileRecord),
}

/// The address of a reflector's dashboard: `http` or `https`, without a user
/// name, a query or a fragment.
///
/// ```
/// use stargazer::harvest::DashboardUrl;
///
/// let known = DashboardUrl::for_reflector(&"REF030".parse()?);
/// let known = known.ok_or("REF030 has a dashboard")?;
/// assert_eq!(known.to_string(), "https://ref030.dstargateway.org:8443/");
///
/// let other: DashboardUrl = "http://127.0.0.1:8080/dashboard".parse()?;
/// assert_eq!(other.as_url().port(), Some(8080));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DashboardUrl(reqwest::Url);

/// Why a text is no address of a dashboard.
#[derive(Debug, thiserror::Error)]
pub enum DashboardUrlError {
    /// It is no URL.
    #[error("{0}")]
    Parse(#[source] <reqwest::Url as FromStr>::Err),
    /// It does not begin with `http://` or `https://` and a host.
    #[error("the address of a dashboard begins with http:// or https:// and a host")]
    Authority,
    /// It has a user name, a password, a query or a fragment.
    #[error("the address of a dashboard has no user name, no password, no ? and no #")]
    Components,
}
impl DashboardUrl {
    /// The usual address for a name of `REF` and digits. `None` for other
    /// names.
    ///
    /// Nobody is asked whether the reflector exists and has a dashboard.
    #[must_use]
    pub fn for_reflector(reflector: &ReflectorName) -> Option<Self> {
        let system = reflector.as_str();
        let digits = system.strip_prefix("REF")?;
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let url = reqwest::Url::parse(&format!(
            "https://{}.dstargateway.org:8443/",
            system.to_ascii_lowercase()
        ))
        .ok()?;
        Self::new(url).ok()
    }

    fn new(value: reqwest::Url) -> Result<Self, DashboardUrlError> {
        if !matches!(value.scheme(), "http" | "https")
            || !value.has_host()
            || value.cannot_be_a_base()
        {
            return Err(DashboardUrlError::Authority);
        }
        if !value.username().is_empty()
            || value.password().is_some()
            || value.query().is_some()
            || value.fragment().is_some()
        {
            return Err(DashboardUrlError::Components);
        }
        Ok(Self(value))
    }
    /// The address.
    #[must_use]
    pub const fn as_url(&self) -> &reqwest::Url {
        &self.0
    }

    /// The web page with the files of a day: `streams/<year>/<month>/<day>/`
    /// below this address.
    #[must_use]
    pub fn listing_url(&self, date: NaiveDate) -> reqwest::Url {
        self.streams_url(date, "")
    }

    /// The address of a file of a day.
    #[must_use]
    pub fn file_url(&self, date: NaiveDate, item: &FetchItem) -> reqwest::Url {
        self.streams_url(date, &item.file_name)
    }

    fn streams_url(&self, date: NaiveDate, last: &str) -> reqwest::Url {
        let mut url = self.0.clone();
        match url.path_segments_mut() {
            Ok(mut segments) => {
                let _segments = segments
                    .pop_if_empty()
                    .push("streams")
                    .push(&date.format("%Y").to_string())
                    .push(&date.format("%m").to_string())
                    .push(&date.format("%d").to_string())
                    .push(last);
            }
            Err(()) => {
                unreachable!("an address with http or https has a path")
            }
        }
        url
    }
}
impl FromStr for DashboardUrl {
    type Err = DashboardUrlError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value.parse().map_err(DashboardUrlError::Parse)?)
    }
}
impl std::fmt::Display for DashboardUrl {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

/// The time from the end of a download to the start of the next one, at least
/// [`POLITE_GAP`], which is also the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FetchGap(Duration);
/// Why a time between downloads is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FetchGapError {
    /// It is shorter than [`POLITE_GAP`].
    #[error("{0:?} between downloads is too short; 2 seconds are the least")]
    TooShort(Duration),
    /// The clock of this system cannot hold a time so far ahead.
    #[error("the time between downloads is too long for this system")]
    TooLarge,
}
impl FetchGap {
    /// Check a time between downloads.
    ///
    /// # Errors
    ///
    /// Returns a [`FetchGapError`] when it is too short or too long.
    pub fn new(value: Duration) -> Result<Self, FetchGapError> {
        if value < POLITE_GAP {
            return Err(FetchGapError::TooShort(value));
        }
        if std::time::Instant::now().checked_add(value).is_none() {
            return Err(FetchGapError::TooLarge);
        }
        Ok(Self(value))
    }
    /// The time.
    #[must_use]
    pub const fn duration(self) -> Duration {
        self.0
    }
}
impl Default for FetchGap {
    fn default() -> Self {
        Self(POLITE_GAP)
    }
}

/// How a [`Harvester`] works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarvestOptions {
    base_url: Option<DashboardUrl>,
    limit: Option<NonZeroUsize>,
    dry_run: bool,
    fetch_gap: FetchGap,
    operator: RoutingCallsign,
    response_limit: NonZeroUsize,
    sidecar_limit: NonZeroUsize,
}

impl HarvestOptions {
    /// Download everything that is wanted, with [`POLITE_GAP`] between two
    /// files. The server learns the callsign `operator` with each request, so
    /// that its owner knows whom to ask.
    #[must_use]
    pub fn new(operator: RoutingCallsign) -> Self {
        Self {
            base_url: None,
            limit: None,
            dry_run: false,
            fetch_gap: FetchGap::default(),
            operator,
            response_limit: const { NonZeroUsize::new(67_108_864).unwrap() },
            sidecar_limit: const { NonZeroUsize::new(1_048_576).unwrap() },
        }
    }
    /// Use this dashboard for every reflector, instead of
    /// [`DashboardUrl::for_reflector`].
    #[must_use]
    pub fn with_base_url(mut self, value: DashboardUrl) -> Self {
        self.base_url = Some(value);
        self
    }
    /// Try at most this many downloads in a run.
    #[must_use]
    pub const fn with_limit(mut self, value: NonZeroUsize) -> Self {
        self.limit = Some(value);
        self
    }
    /// Read the list of the reflector and plan, but download and write nothing.
    #[must_use]
    pub const fn with_dry_run(mut self, value: bool) -> Self {
        self.dry_run = value;
        self
    }
    /// Wait this long between downloads.
    #[must_use]
    pub const fn with_fetch_gap(mut self, value: FetchGap) -> Self {
        self.fetch_gap = value;
        self
    }
    /// Accept lists and files of at most this many bytes. Without this call it
    /// is 64 MiB.
    #[must_use]
    pub const fn with_response_limit(mut self, value: NonZeroUsize) -> Self {
        self.response_limit = value;
        self
    }
    /// Read local `.json` files of at most this many bytes. Without this call it
    /// is 1 MiB.
    #[must_use]
    pub const fn with_sidecar_limit(mut self, value: NonZeroUsize) -> Self {
        self.sidecar_limit = value;
        self
    }
    /// The time between downloads.
    #[must_use]
    pub const fn fetch_gap(&self) -> FetchGap {
        self.fetch_gap
    }
    /// The dashboard that is used for every reflector.
    #[must_use]
    pub const fn base_url(&self) -> Option<&DashboardUrl> {
        self.base_url.as_ref()
    }
}

/// Downloads published recordings, one after the other.
///
/// ```no_run
/// use std::path::Path;
///
/// use stargazer::harvest::{HarvestOptions, Harvester};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let options = HarvestOptions::new("N0CALL".parse()?);
/// let mut harvester = Harvester::new(options)?;
/// let target = "REF030-C".parse()?;
/// let day = "2026-01-02".parse()?;
/// let run = harvester.harvest_dir(Path::new("recordings"), &target, day).await?;
/// println!("{} of {} files", run.downloaded, run.planned);
/// if let Some(reason) = run.error() {
///     println!("ended early: {reason}");
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Harvester {
    client: reqwest::Client,
    base_url: Option<DashboardUrl>,
    limit: Option<usize>,
    dry_run: bool,
    fetch_gap: FetchGap,
    response_limit: NonZeroUsize,
    sidecar_limit: NonZeroUsize,
    next_download: Option<tokio::time::Instant>,
    pacing_overflow: bool,
}

/// Sets the time of the next download when this one ends, also when it is
/// cancelled.
struct DownloadPacing<'a> {
    next: &'a mut Option<tokio::time::Instant>,
    overflow: &'a mut bool,
    gap: Duration,
}
impl Drop for DownloadPacing<'_> {
    fn drop(&mut self) {
        *self.next = tokio::time::Instant::now().checked_add(self.gap);
        *self.overflow = self.next.is_none();
    }
}

impl Harvester {
    /// A harvester that gives each request 30 seconds.
    ///
    /// # Errors
    ///
    /// Returns [`HarvestError::Client`] when the HTTP client cannot be made.
    pub fn new(options: HarvestOptions) -> Result<Self, HarvestError> {
        let HarvestOptions {
            base_url,
            limit,
            dry_run,
            fetch_gap,
            operator,
            response_limit,
            sidecar_limit,
        } = options;
        let client = crate::http::client(&build_user_agent(operator), Duration::from_secs(30))
            .map_err(HarvestError::Client)?;
        Ok(Self {
            client,
            base_url,
            limit: limit.map(NonZeroUsize::get),
            dry_run,
            fetch_gap,
            response_limit,
            sidecar_limit,
            next_download: None,
            pacing_overflow: false,
        })
    }

    /// Download what the reflector published on a day, in UTC, and the local
    /// recordings lack. [`plan`] says which files that are.
    ///
    /// They are saved in `<recordings>/<target>/<date>/published`, and none is
    /// replaced. Each download adds a [`ManifestRecord`] to `harvest.jsonl` there,
    /// and so does the end of the run, unless there was nothing to download and
    /// nothing had been before.
    ///
    /// `robots.txt` is read first, up to 512,000 bytes. If the server has none
    /// (a status from 400 to 499), everything may be fetched; if it cannot be
    /// read for another reason, nothing is.
    ///
    /// A failure of the server is no error; the [`RunRecord`] has it. If this
    /// call is cancelled, the files that are complete stay, and the next download
    /// still waits its time. Local files are read and written on the thread of
    /// the caller.
    ///
    /// # Errors
    ///
    /// Returns [`HarvestError::BaseUrl`] when the dashboard is not known, and
    /// another [`HarvestError`] when local files cannot be read or written.
    pub async fn harvest_dir(
        &mut self,
        recordings: &Path,
        target: &TargetKey,
        date: NaiveDate,
    ) -> Result<RunRecord, HarvestError> {
        if self.pacing_overflow {
            return Err(HarvestError::PacingDeadline);
        }
        let system = target.reflector().as_str();
        let module = target.module();
        let base = match &self.base_url {
            Some(url) => url.clone(),
            None => DashboardUrl::for_reflector(target.reflector())
                .ok_or_else(|| HarvestError::BaseUrl(target.clone()))?,
        };
        let date_dir = recordings
            .join(target.to_string())
            .join(date.format("%Y-%m-%d").to_string());
        let published_dir = date_dir.join("published");
        let listing = base.listing_url(date);

        let mut record = RunRecord::new(target, date, &listing, self.dry_run);

        let local = LoadedLocal::from_directory(&date_dir, self.sidecar_limit)?;
        record.local_recordings = local.recordings.len();
        record.local_skipped = local.skipped;

        let robots = match self.robots_rules(&base).await {
            Ok(rules) => rules,
            Err(failure) => {
                record.stop(failure);
                return Ok(record);
            }
        };
        if robots.disallows(listing.path()) {
            record.stop(HarvestFailure::RobotsDisallowed);
            return Ok(record);
        }

        match self.fetch(listing).await {
            Err(source) => record.stop(HarvestFailure::Fetch {
                stage: FetchStage::Listing,
                source,
            }),
            Ok(HttpResponse { status, body }) => {
                record.http_status = Some(status.as_u16());
                match status {
                    // Nothing was published on that day.
                    reqwest::StatusCode::NOT_FOUND => {}
                    reqwest::StatusCode::OK => {
                        let mut published = parse_listing(&String::from_utf8_lossy(&body));
                        published.retain(|transmission| {
                            transmission.system.eq_ignore_ascii_case(system)
                        });
                        let existing = existing_files(&published_dir)?;
                        let mut plan = plan(&published, &local.recordings, module, &existing);
                        record.published_tx = plan.matched + plan.published_only;
                        record.matched = plan.matched;
                        record.published_only = plan.published_only;
                        record.local_only = plan.local_only;
                        record.skipped_existing = plan.skipped_existing;
                        let wanted = plan.items.len();
                        plan.items
                            .retain(|item| !robots.disallows(base.file_url(date, item).path()));
                        record.blocked_by_robots = wanted - plan.items.len();
                        record.planned = plan.items.len();
                        if !self.dry_run {
                            self.execute(&mut record, &plan, &base, date, &published_dir)
                                .await?;
                        }
                    }
                    other => record.stop(HarvestFailure::HttpStatus {
                        stage: FetchStage::Listing,
                        status: other,
                    }),
                }
            }
        }

        if !self.dry_run
            && (record.planned > 0 || record.skipped_existing > 0 || published_dir.exists())
        {
            append_manifest(&published_dir, &ManifestRecord::Run(record.clone()))?;
        }
        Ok(record)
    }

    async fn robots_rules(&self, base: &DashboardUrl) -> Result<RobotsRules, HarvestFailure> {
        let mut robots_url = base.as_url().clone();
        robots_url.set_path("/robots.txt");
        match crate::http::fetch(
            &self.client,
            robots_url,
            const { NonZeroUsize::new(512_000).unwrap() },
        )
        .await
        {
            Ok(response) if response.status.is_success() => {
                Ok(RobotsRules::new(&String::from_utf8_lossy(&response.body)))
            }
            Ok(response) if response.status.is_client_error() => Ok(RobotsRules::default()),
            Ok(response) => Err(HarvestFailure::HttpStatus {
                stage: FetchStage::Robots,
                status: response.status,
            }),
            Err(error) => Err(HarvestFailure::Fetch {
                stage: FetchStage::Robots,
                source: error,
            }),
        }
    }

    /// Download the planned files and note each in `harvest.jsonl`.
    async fn execute(
        &mut self,
        record: &mut RunRecord,
        plan: &HarvestPlan,
        base: &DashboardUrl,
        date: NaiveDate,
        published_dir: &Path,
    ) -> Result<(), HarvestError> {
        let take = self.limit.unwrap_or(usize::MAX);
        record.truncated = plan.items.len() > take;
        let mut consecutive_failures = 0usize;
        for item in plan.items.iter().take(take) {
            let earliest = self.next_download.unwrap_or_else(tokio::time::Instant::now);
            tokio::time::sleep_until(earliest).await;
            let url = base.file_url(date, item);
            let mut file_record = FileRecord {
                fetched_at: Utc::now(),
                file_name: item.file_name.clone(),
                url: url.to_string(),
                http_status: None,
                bytes: 0,
                reason: item.reason,
                local_stem: item.local_stem.clone(),
                error: None,
            };
            let pacing = DownloadPacing {
                next: &mut self.next_download,
                overflow: &mut self.pacing_overflow,
                gap: self.fetch_gap.duration(),
            };
            let fetched = crate::http::fetch(&self.client, url, self.response_limit).await;
            drop(pacing);
            match fetched {
                Err(error) => {
                    file_record.error = Some(error.to_string());
                    record.live_failure = Some(std::sync::Arc::new(HarvestFailure::Fetch {
                        stage: FetchStage::Download,
                        source: error,
                    }));
                    record.failed += 1;
                    consecutive_failures += 1;
                }
                Ok(HttpResponse { status, body }) => {
                    file_record.http_status = Some(status.as_u16());
                    if status == reqwest::StatusCode::OK {
                        durable_file::create_directories(published_dir, Access::Standard)?;
                        durable_file::create_new(
                            published_dir.join(&item.file_name),
                            &body,
                            Access::Standard,
                        )?;
                        file_record.bytes = body.len();
                        record.downloaded += 1;
                        consecutive_failures = 0;
                        tracing::debug!(
                            file = %item.file_name,
                            bytes = body.len(),
                            "downloaded"
                        );
                    } else {
                        file_record.error = Some(format!("HTTP {status}"));
                        record.live_failure =
                            Some(std::sync::Arc::new(HarvestFailure::HttpStatus {
                                stage: FetchStage::Download,
                                status,
                            }));
                        record.failed += 1;
                        consecutive_failures += 1;
                    }
                }
            }
            if self.pacing_overflow {
                return Err(HarvestError::PacingDeadline);
            }
            append_manifest(published_dir, &ManifestRecord::File(file_record))?;
            if consecutive_failures >= MAX_CONSECUTIVE_FAILURES
                && let Some(last) = record.live_failure.take()
            {
                record.stop(HarvestFailure::DownloadBreaker(last));
                break;
            }
        }
        Ok(())
    }

    async fn fetch(&self, url: reqwest::Url) -> Result<HttpResponse, crate::FetchError> {
        crate::http::fetch(&self.client, url, self.response_limit).await
    }
}

/// The entries of a directory. A missing directory has none.
fn directory_entries(
    directory: &Path,
) -> std::io::Result<impl Iterator<Item = std::io::Result<std::fs::DirEntry>>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    Ok(entries.into_iter().flatten())
}

/// Names of the files already in the destination directory.
fn existing_files(dir: &Path) -> std::io::Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for entry in directory_entries(dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_file()
            && let Some(name) = entry.file_name().to_str()
        {
            let _unused = out.insert(name.to_string());
        }
    }
    Ok(out)
}

/// Add a line to `harvest.jsonl`.
fn append_manifest(published_dir: &Path, record: &ManifestRecord) -> Result<(), HarvestError> {
    let path = published_dir.join("harvest.jsonl");
    crate::writer::create_log(&path)?;
    let log = std::fs::OpenOptions::new().append(true).open(path)?;
    write_record(log, record)
}

/// Write a record together with the end of its line, so that a program which is
/// killed does not leave one without the other.
fn write_record(mut log: impl Write, record: &ManifestRecord) -> Result<(), HarvestError> {
    let mut line = serde_json::to_vec(record)?;
    line.push(b'\n');
    Ok(log.write_all(&line)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Keeps what is written at once.
    #[derive(Default)]
    struct Pieces(Vec<String>);

    impl Write for &mut Pieces {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.push(String::from_utf8_lossy(bytes).into_owned());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_record_and_the_end_of_its_line_are_written_in_one_piece() -> TestResult {
        let record = ManifestRecord::File(FileRecord {
            fetched_at: DateTime::UNIX_EPOCH,
            file_name: "a.mp3".to_owned(),
            url: "http://127.0.0.1/a.mp3".to_owned(),
            http_status: Some(200),
            bytes: 3,
            reason: FetchReason::Salvage,
            local_stem: None,
            error: None,
        });
        let mut pieces = Pieces::default();
        write_record(&mut pieces, &record)?;
        let line = format!("{}\n", serde_json::to_string(&record)?);
        assert_eq!(pieces.0, [line], "what is written at once");
        Ok(())
    }

    fn robots_disallows(robots: &str, path: &str) -> bool {
        RobotsRules::new(robots).disallows(path)
    }

    /// Rows as a reflector lists them: Apache autoindex, every file linked
    /// twice (icon + name), plus the parent-directory row that must be ignored.
    const LISTING_FIXTURE: &str = concat!(
        "<html><body><h1>Index of /streams/2026/07/11</h1><table>",
        "<tr><td valign=\"top\"><a href=\"/streams/2026/07/\">",
        "<img src=\"/icons/back.gif\" alt=\"[PARENTDIR]\"/></a></td>",
        "<td><a href=\"/streams/2026/07/\">Parent Directory</a></td>",
        "<td>&nbsp;</td><td align=\"right\">  - </td></tr>",
        "<tr><td valign=\"top\"><a href=\"REF030-C--20260711-175407.594--N0CALL--e658.txt\">",
        "<img src=\"/icons/text.gif\" alt=\"[TXT]\"/></a></td>",
        "<td><a href=\"REF030-C--20260711-175407.594--N0CALL--e658.txt\">",
        "REF030-C--20260711-175407.594--N0CALL--e658.txt</a></td>",
        "<td align=\"right\">2026-07-11 17:55  </td><td align=\"right\">377 </td></tr>",
        "<tr><td valign=\"top\"><a href=\"REF030-C--20260711-175407.594--N0CALL--e658.mp3\">",
        "<img src=\"/icons/sound2.gif\" alt=\"[SND]\"/></a></td>",
        "<td><a href=\"REF030-C--20260711-175407.594--N0CALL--e658.mp3\">",
        "REF030-C--20260711-175407.594--N0CALL--e658.mp3</a></td>",
        "<td align=\"right\">2026-07-11 17:55  </td><td align=\"right\">311K</td></tr>",
        "<tr><td valign=\"top\"><a href=\"REF030-C--20260711-175407.594--N0CALL--e658.dvrec\">",
        "<img src=\"/icons/unknown.gif\" alt=\"[   ]\"/></a></td>",
        "<td><a href=\"REF030-C--20260711-175407.594--N0CALL--e658.dvrec\">",
        "REF030-C--20260711-175407.594--N0CALL--e658.dvrec</a></td>",
        "<td align=\"right\">2026-07-11 17:55  </td><td align=\"right\">334K</td></tr>",
        "<tr><td valign=\"top\"><a href=\"REF030-C--20260711-182309.487--W1AW--e11d.txt\">",
        "<img src=\"/icons/text.gif\" alt=\"[TXT]\"/></a></td>",
        "<td><a href=\"REF030-C--20260711-182309.487--W1AW--e11d.txt\">",
        "REF030-C--20260711-182309.487--W1AW--e11d.txt</a></td>",
        "<td align=\"right\">2026-07-11 18:23  </td><td align=\"right\">345 </td></tr>",
        // A transmission on module A, and one of a callsign with a space.
        "<tr><td></td><td><a href=\"REF030-A--20260711-120000.000--W1AW--0abc.mp3\">",
        "REF030-A--20260711-120000.000--W1AW--0abc.mp3</a></td></tr>",
        "<tr><td></td><td><a href=\"REF030-C--20260711-130000.250--N0CALL%20B--96da.mp3\">",
        "REF030-C--20260711-130000.250--N0CALL B--96da.mp3</a></td></tr>",
        "</table></body></html>"
    );

    fn ts(s: &str) -> Result<DateTime<Utc>, Box<dyn std::error::Error>> {
        Ok(DateTime::parse_from_rfc3339(s)?.with_timezone(&Utc))
    }

    fn published(
        stem: &str,
        module: char,
        started_at: &str,
        mycall: &str,
        stream_id: &str,
        extensions: &[&str],
    ) -> Result<PublishedTx, Box<dyn std::error::Error>> {
        Ok(PublishedTx {
            stem: stem.to_string(),
            system: "REF030".to_string(),
            module,
            started_at: ts(started_at)?,
            mycall: mycall.to_string(),
            stream_id: parse_stream_id(stream_id).ok_or("stream identifier")?,
            extensions: extensions.iter().map(ToString::to_string).collect(),
        })
    }

    fn local(
        stem: &str,
        callsign: &str,
        stream_id: &str,
        started_at: &str,
        gaps: u64,
    ) -> Result<LocalRecording, Box<dyn std::error::Error>> {
        Ok(LocalRecording {
            stem: stem.to_string(),
            callsign: callsign.to_string(),
            stream_id: parse_stream_id(stream_id).ok_or("stream identifier")?,
            started_at: ts(started_at)?,
            gaps,
        })
    }

    #[test]
    fn listing_parse_groups_extensions_by_stem() -> TestResult {
        let txs = parse_listing(LISTING_FIXTURE);
        assert_eq!(txs.len(), 4, "{txs:?}");

        let e658 = txs
            .iter()
            .find(|t| t.stream_id.get() == 0xe658)
            .ok_or("E658 missing")?;
        assert_eq!(
            e658.stem, "REF030-C--20260711-175407.594--N0CALL--e658",
            "the file name without its extension"
        );
        assert_eq!(e658.system, "REF030", "the reflector");
        assert_eq!(e658.module, 'C', "the module");
        assert_eq!(e658.mycall, "N0CALL", "the station");
        assert_eq!(
            e658.started_at.to_rfc3339(),
            "2026-07-11T17:54:07.594+00:00",
            "the start"
        );
        let exts: Vec<&str> = e658.extensions.iter().map(String::as_str).collect();
        assert_eq!(exts, ["dvrec", "mp3", "txt"], "deduped and grouped");

        let partial = txs
            .iter()
            .find(|t| t.stream_id.get() == 0xe11d)
            .ok_or("E11D missing")?;
        assert_eq!(
            partial
                .extensions
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["txt"],
            "partial publication survives"
        );
        Ok(())
    }

    #[test]
    fn listing_parse_decodes_percent_escapes() -> TestResult {
        let txs = parse_listing(LISTING_FIXTURE);
        let spaced = txs
            .iter()
            .find(|t| t.stream_id.get() == 0x96da)
            .ok_or("96DA missing")?;
        assert_eq!(spaced.mycall, "N0CALL B", "%20 decoded");
        assert_eq!(
            spaced.stem, "REF030-C--20260711-130000.250--N0CALL B--96da",
            "stem stored decoded"
        );
        Ok(())
    }

    #[test]
    fn listing_parse_is_ordered_by_start_time() {
        let stems: Vec<String> = parse_listing(LISTING_FIXTURE)
            .into_iter()
            .map(|t| t.stem)
            .collect();
        assert!(
            stems.first().is_some_and(|s| s.contains("120000")),
            "{stems:?}"
        );
        assert!(
            stems.last().is_some_and(|s| s.contains("182309")),
            "{stems:?}"
        );
    }

    #[test]
    fn listing_rejects_percent_encoded_path_traversal() {
        let hostile = concat!(
            "<a href=\"%2Ftmp%2Fpwned-C--20260711-175407.594--W1AW--e658.mp3\">x</a>",
            "<a href=\"%2E%2E%2F%2E%2E%2Fescape-C--20260711-175407.594--W1AW--e658.mp3\">y</a>",
            "<a href=\"REF030-C--20260711-175407.594--W1AW--e658.mp3\">ok</a>",
        );
        let stems: Vec<String> = parse_listing(hostile).into_iter().map(|t| t.stem).collect();
        assert_eq!(stems.len(), 1, "only the safe basename survives: {stems:?}");
        assert!(
            stems.first().is_some_and(|s| s.starts_with("REF030-C")),
            "{stems:?}"
        );
    }

    #[test]
    fn is_safe_basename_guards_separators_and_traversal() {
        assert!(is_safe_basename(
            "REF030-C--20260711-175407.594--W1AW--e658.mp3"
        ));
        assert!(!is_safe_basename("/tmp/evil.txt"));
        assert!(!is_safe_basename("../escape.txt"));
        assert!(!is_safe_basename("a/b.txt"));
        assert!(!is_safe_basename("a\\b.txt"));
        assert!(!is_safe_basename(".."));
        assert!(!is_safe_basename(""));
        assert!(is_safe_basename(
            "REF030-C--20260711-175407.594--É--e658.mp3"
        ));
        assert!(!is_safe_basename("name\n.mp3"));
    }

    #[test]
    fn existing_empty_artifacts_are_preserved_and_directory_errors_propagate() -> TestResult {
        const LIMIT: NonZeroUsize = NonZeroUsize::new(1024).unwrap();
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("empty.txt");
        std::fs::write(&path, [])?;
        let names = existing_files(directory.path())?;
        assert!(names.contains("empty.txt"), "{names:?}");
        assert!(existing_files(&path).is_err(), "a file is no directory");
        let local = LoadedLocal::from_directory(&path, LIMIT);
        assert!(local.is_err(), "a file is no directory");

        let missing = directory.path().join("missing");
        let names = existing_files(&missing)?;
        assert!(names.is_empty(), "{names:?}");
        let local = LoadedLocal::from_directory(&missing, LIMIT)?;
        assert_eq!(local.skipped, 0, "a missing directory holds nothing");
        Ok(())
    }

    #[test]
    fn published_name_rejects_malformed_variants() {
        for (name, wrong) in [
            ("REF030--20260711-175407.594--X--abcd.mp3", "no module"),
            ("REF030-C--garbage--N0CALL--e658.mp3", "no date and time"),
            (
                "REF030-C--20260711-175407.594--N0CALL--zz.mp3",
                "no stream ID of four hexadecimal digits",
            ),
            (
                "REF030-C--20260711-175407.594--N0CALL--e658.wav",
                "an unknown extension",
            ),
            ("REF030-C--20260711-175407.594--e658.mp3", "no station"),
        ] {
            assert!(parse_published_name(name).is_none(), "{name}: {wrong}");
        }
    }

    #[test]
    fn published_name_keeps_dashes_inside_mycall() -> TestResult {
        let (tx, ext) = parse_published_name("REF030-C--20260711-175407.594--A--B--e658.mp3")
            .ok_or("should parse")?;
        assert_eq!(tx.mycall, "A--B");
        assert_eq!(ext, "mp3");
        Ok(())
    }

    #[test]
    fn plan_pairs_matched_transmissions_with_audio_and_sidecar() -> TestResult {
        let p = vec![published(
            "REF030-C--20260711-175407.594--N0CALL--e658",
            'C',
            "2026-07-11T17:54:07.594Z",
            "N0CALL",
            "E658",
            &["dvrec", "mp3", "txt"],
        )?];
        let l = vec![local(
            "20260711T175407Z_N0CALL_E658",
            "N0CALL",
            "E658",
            "2026-07-11T17:54:07.608Z",
            0,
        )?];
        let plan = plan(&p, &l, Module::C, &BTreeSet::new());
        assert_eq!(plan.matched, 1);
        assert_eq!(plan.published_only, 0);
        assert_eq!(plan.local_only, 0);
        let names: Vec<(&str, FetchReason)> = plan
            .items
            .iter()
            .map(|i| (i.file_name.as_str(), i.reason))
            .collect();
        assert_eq!(
            names,
            [
                (
                    "REF030-C--20260711-175407.594--N0CALL--e658.mp3",
                    FetchReason::PairedAudio
                ),
                (
                    "REF030-C--20260711-175407.594--N0CALL--e658.txt",
                    FetchReason::PairedSidecar
                ),
            ],
            "clean capture wants audio + sidecar, not the dvrec"
        );
        assert!(
            plan.items
                .iter()
                .all(|i| i.local_stem.as_deref() == Some("20260711T175407Z_N0CALL_E658")),
            "{:?}",
            plan.items
        );
        Ok(())
    }

    #[test]
    fn plan_fetches_dvrec_for_gapped_captures() -> TestResult {
        let p = vec![published(
            "REF030-C--20260711-175407.594--N0CALL--e658",
            'C',
            "2026-07-11T17:54:07.594Z",
            "N0CALL",
            "E658",
            &["dvrec", "mp3", "txt"],
        )?];
        let l = vec![local(
            "20260711T175407Z_N0CALL_E658",
            "N0CALL",
            "E658",
            "2026-07-11T17:54:07.608Z",
            3,
        )?];
        let plan = plan(&p, &l, Module::C, &BTreeSet::new());
        assert!(
            plan.items.iter().any(|i| {
                i.reason == FetchReason::GapFillDvrec
                    && Path::new(&i.file_name).extension() == Some("dvrec".as_ref())
            }),
            "{:?}",
            plan.items
        );
        Ok(())
    }

    #[test]
    fn plan_salvages_unmatched_published_transmissions() -> TestResult {
        let p = vec![published(
            "REF030-C--20260711-180144.540--N0CALL--9485",
            'C',
            "2026-07-11T18:01:44.540Z",
            "N0CALL",
            "9485",
            &["dvrec", "mp3", "txt"],
        )?];
        let plan = plan(&p, &[], Module::C, &BTreeSet::new());
        assert_eq!(plan.matched, 0);
        assert_eq!(plan.published_only, 1);
        assert_eq!(plan.items.len(), 3, "{:?}", plan.items);
        assert!(
            plan.items
                .iter()
                .all(|i| i.reason == FetchReason::Salvage && i.local_stem.is_none()),
            "{:?}",
            plan.items
        );
        Ok(())
    }

    #[test]
    fn plan_matches_sanitized_callsigns() -> TestResult {
        // The file names of a recording have a dash where the callsign has a
        // space.
        let p = vec![published(
            "REF030-C--20260711-130000.250--N0CALL B--96da",
            'C',
            "2026-07-11T13:00:00.250Z",
            "N0CALL B",
            "96DA",
            &["mp3", "txt"],
        )?];
        let l = vec![local(
            "20260711T130000Z_N0CALL-B_96DA",
            "N0CALL-B",
            "96DA",
            "2026-07-11T13:00:00.300Z",
            0,
        )?];
        let plan = plan(&p, &l, Module::C, &BTreeSet::new());
        assert_eq!(plan.matched, 1, "{plan:?}");
        Ok(())
    }

    #[test]
    fn plan_filters_other_modules() -> TestResult {
        let p = vec![published(
            "REF030-A--20260711-120000.000--W1AW--0abc",
            'A',
            "2026-07-11T12:00:00.000Z",
            "W1AW",
            "0ABC",
            &["mp3", "txt"],
        )?];
        let plan = plan(&p, &[], Module::C, &BTreeSet::new());
        assert_eq!(plan.published_only, 0, "other module is out of scope");
        assert_eq!(plan.items, Vec::<FetchItem>::new());
        Ok(())
    }

    #[test]
    fn plan_counts_local_only_recordings() -> TestResult {
        let l = vec![local(
            "20260711T130000Z_W1AW_83BD",
            "W1AW",
            "83BD",
            "2026-07-11T13:00:00.000Z",
            0,
        )?];
        let plan = plan(&[], &l, Module::C, &BTreeSet::new());
        assert_eq!(plan.local_only, 1);
        assert_eq!(plan.items, Vec::<FetchItem>::new());
        Ok(())
    }

    #[test]
    fn plan_disambiguates_repeated_key_by_time() -> TestResult {
        // The same station used the same stream ID twice on this day.
        let p = vec![
            published(
                "REF030-C--20260711-100000.000--N0CALL--aaaa",
                'C',
                "2026-07-11T10:00:00.000Z",
                "N0CALL",
                "AAAA",
                &["mp3", "txt"],
            )?,
            published(
                "REF030-C--20260711-170000.000--N0CALL--aaaa",
                'C',
                "2026-07-11T17:00:00.000Z",
                "N0CALL",
                "AAAA",
                &["mp3", "txt"],
            )?,
        ];
        let l = vec![
            local(
                "20260711T170001Z_N0CALL_AAAA",
                "N0CALL",
                "AAAA",
                "2026-07-11T17:00:01.000Z",
                0,
            )?,
            local(
                "20260711T100001Z_N0CALL_AAAA",
                "N0CALL",
                "AAAA",
                "2026-07-11T10:00:01.000Z",
                0,
            )?,
        ];
        let plan = plan(&p, &l, Module::C, &BTreeSet::new());
        assert_eq!(plan.matched, 2);
        let morning = plan
            .items
            .iter()
            .find(|i| i.file_name.contains("100000"))
            .ok_or("morning item")?;
        assert_eq!(
            morning.local_stem.as_deref(),
            Some("20260711T100001Z_N0CALL_AAAA"),
            "nearest-in-time pairing"
        );
        Ok(())
    }

    #[test]
    fn plan_rejects_matches_beyond_tolerance() -> TestResult {
        let p = vec![published(
            "REF030-C--20260711-100000.000--N0CALL--aaaa",
            'C',
            "2026-07-11T10:00:00.000Z",
            "N0CALL",
            "AAAA",
            &["mp3"],
        )?];
        let l = vec![local(
            "20260711T110000Z_N0CALL_AAAA",
            "N0CALL",
            "AAAA",
            "2026-07-11T11:00:00.000Z",
            0,
        )?];
        let plan = plan(&p, &l, Module::C, &BTreeSet::new());
        assert_eq!(plan.matched, 0, "an hour apart is not the same tx");
        assert_eq!(plan.published_only, 1);
        assert_eq!(plan.local_only, 1);
        Ok(())
    }

    #[test]
    fn plan_skips_files_already_downloaded() -> TestResult {
        let p = vec![published(
            "REF030-C--20260711-175407.594--N0CALL--e658",
            'C',
            "2026-07-11T17:54:07.594Z",
            "N0CALL",
            "E658",
            &["mp3", "txt"],
        )?];
        let l = vec![local(
            "20260711T175407Z_N0CALL_E658",
            "N0CALL",
            "E658",
            "2026-07-11T17:54:07.608Z",
            0,
        )?];
        let existing =
            BTreeSet::from(["REF030-C--20260711-175407.594--N0CALL--e658.mp3".to_string()]);
        let plan = plan(&p, &l, Module::C, &existing);
        assert_eq!(plan.skipped_existing, 1);
        assert_eq!(plan.items.len(), 1, "{:?}", plan.items);
        assert!(
            plan.items
                .iter()
                .all(|i| Path::new(&i.file_name).extension() == Some("txt".as_ref())),
            "only the sidecar remains"
        );
        Ok(())
    }

    #[test]
    fn load_local_recordings_reads_sidecars() -> TestResult {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("20260711T175407Z_N0CALL_E658.json"),
            r#"{
              "schema": "stargazer-recording/1",
              "stream_id": "E658",
              "started_at": "2026-07-11T17:54:07.608Z",
              "frames": { "received": 3975, "expected": 3975, "gaps": 2 },
              "header": { "my_callsign": "N0CALL" }
            }"#,
        )?;
        std::fs::write(
            dir.path().join("20260711T180000Z_UNKNOWN_1234.json"),
            r#"{
              "schema": "stargazer-recording/1",
              "stream_id": "1234",
              "started_at": "2026-07-11T18:00:00.000Z",
              "frames": { "received": 10, "expected": 10, "gaps": 0 },
              "header": null
            }"#,
        )?;
        std::fs::write(dir.path().join("garbage.json"), "not json")?;
        std::fs::write(dir.path().join("note.txt"), "ignored")?;

        let loaded =
            LoadedLocal::from_directory(dir.path(), const { NonZeroUsize::new(4096).unwrap() })?;
        assert_eq!(loaded.skipped, 1, "garbage.json");
        assert_eq!(loaded.recordings.len(), 2, "{loaded:?}");
        let rec = loaded
            .recordings
            .iter()
            .find(|r| r.stream_id.get() == 0xe658)
            .ok_or("E658")?;
        assert_eq!(rec.stem, "20260711T175407Z_N0CALL_E658", "the file name");
        assert_eq!(rec.callsign, "N0CALL", "the station");
        assert_eq!(rec.gaps, 2, "the lost frames");
        assert_eq!(
            rec.started_at.to_rfc3339(),
            "2026-07-11T17:54:07.608+00:00",
            "the start"
        );
        let unknown = loaded
            .recordings
            .iter()
            .find(|r| r.stream_id.get() == 0x1234)
            .ok_or("1234")?;
        assert_eq!(unknown.callsign, "UNKNOWN", "headerless recording");
        Ok(())
    }

    #[test]
    fn pairing_metadata_rejects_invalid_stream_ids_and_bounds_sidecar_bytes() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("capture.json");
        for stream in ["0000", "10000", "xyz!"] {
            let bytes = serde_json::to_vec(
                &serde_json::json!({ "stream_id": stream, "started_at": "2026-07-11T18:00:00Z" }),
            )?;
            std::fs::write(&path, bytes)?;
            let loaded = LoadedLocal::from_directory(
                directory.path(),
                const { NonZeroUsize::new(4096).unwrap() },
            )?;
            assert_eq!(loaded.skipped, 1, "{stream}");
            assert_eq!(loaded.recordings, Vec::<LocalRecording>::new());
        }
        std::fs::write(&path, [b'x'; 33])?;
        let maximum = NonZeroUsize::new(32).ok_or("limit")?;
        assert!(read_at_most(&path, maximum).is_err());
        assert_eq!(
            read_at_most(&path, maximum.saturating_add(1))?.len(),
            33,
            "a file with as many bytes as allowed"
        );
        let loaded = LoadedLocal::from_directory(directory.path(), maximum)?;
        assert_eq!(loaded.skipped, 1);
        assert_eq!(loaded.recordings, Vec::<LocalRecording>::new());
        assert!(parse_published_name("REF030-C--20260711-180000.000--W1AW--0000.mp3").is_none());
        Ok(())
    }

    #[test]
    fn urls_derive_encode_and_partition_by_date() -> TestResult {
        let base = DashboardUrl::for_reflector(&ReflectorName::new("REF030")?)
            .ok_or("REF systems derive")?;
        assert_eq!(
            base.as_url().as_str(),
            "https://ref030.dstargateway.org:8443/",
            "lowercased shared-hosting scheme"
        );
        assert!(
            DashboardUrl::for_reflector(&ReflectorName::new("XRF757")?).is_none(),
            "non-REF needs --base-url"
        );
        assert!(
            DashboardUrl::for_reflector(&ReflectorName::new("REF999X")?).is_none(),
            "not a REFnnn name"
        );

        let date = NaiveDate::from_ymd_opt(2026, 7, 11).ok_or("date")?;
        assert_eq!(
            base.listing_url(date).as_str(),
            "https://ref030.dstargateway.org:8443/streams/2026/07/11/"
        );
        assert_eq!(
            base.file_url(
                date,
                &FetchItem {
                    file_name: "REF030-C--20260711-130000.250--N0CALL B--96da.mp3".to_owned(),
                    reason: FetchReason::Salvage,
                    local_stem: None
                }
            )
            .as_str(),
            "https://ref030.dstargateway.org:8443/streams/2026/07/11/REF030-C--20260711-130000.250--N0CALL%20B--96da.mp3",
            "space re-encoded on the way out"
        );
        Ok(())
    }

    #[test]
    fn default_pacing_and_direct_construction_enforce_the_floor() -> TestResult {
        assert_eq!(
            HarvestOptions::new("W1AW".parse()?).fetch_gap().duration(),
            Duration::from_secs(2),
            "the minimum interval is application policy"
        );
        assert!(matches!(
            FetchGap::new(Duration::ZERO),
            Err(FetchGapError::TooShort(_))
        ));
        assert!(FetchGap::new(Duration::from_millis(1999)).is_err());
        assert!(FetchGap::new(Duration::MAX).is_err());
        assert_eq!(
            FetchGap::new(Duration::from_secs(2))?.duration(),
            POLITE_GAP
        );
        for invalid in [
            "file:///tmp/recordings",
            "mailto:operator@example.org",
            "https://user@example.org/",
            "https://example.org/?query",
            "https://example.org/#fragment",
        ] {
            assert!(invalid.parse::<DashboardUrl>().is_err(), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn user_agent_identifies_tool_and_operator() -> TestResult {
        let signed = build_user_agent("N0CALL".parse()?);
        assert!(signed.starts_with("stargazer-harvest/"), "{signed}");
        assert!(signed.contains("amateur radio research"), "{signed}");
        assert!(signed.contains("operator N0CALL"), "{signed}");
        Ok(())
    }

    #[test]
    fn robots_rules_parse_and_match() {
        // Without a rule for the path, it is allowed.
        assert!(!robots_disallows("", "/streams/2026/07/11/"));
        assert!(!robots_disallows(
            "User-agent: *\nDisallow:",
            "/streams/2026/07/11/"
        ));
        assert!(!robots_disallows(
            "User-agent: *\nDisallow: /admin",
            "/streams/2026/07/11/"
        ));
        // Rules for another program do not count.
        assert!(!robots_disallows(
            "User-agent: googlebot\nDisallow: /",
            "/streams/2026/07/11/"
        ));
        // Rules for all programs do.
        assert!(robots_disallows(
            "User-agent: *\nDisallow: /streams/",
            "/streams/2026/07/11/"
        ));
        assert!(robots_disallows(
            "User-agent: *\nDisallow: /",
            "/streams/2026/07/11/"
        ));
        // So do those for this one.
        assert!(robots_disallows(
            "User-agent: stargazer-harvest\nDisallow: /",
            "/streams/2026/07/11/"
        ));
        // Case, comments and empty lines do not matter.
        assert!(robots_disallows(
            "# be nice\nUSER-AGENT: *   # everyone\n\ndisallow: /streams",
            "/streams/2026/07/11/"
        ));
        // The rules of the next program do not belong to the one before.
        assert!(!robots_disallows(
            "User-agent: *\nDisallow:\n\nUser-agent: badbot\nDisallow: /",
            "/streams/2026/07/11/"
        ));
    }

    #[test]
    fn percent_decode_handles_escapes_and_passthrough() {
        for (written, text, rule) in [
            ("N0CALL%20B", "N0CALL B", "an escape is one byte"),
            ("plain", "plain", "other text stays"),
            ("bad%2", "bad%2", "a truncated escape stays"),
            (
                "100%zz",
                "100%zz",
                "an escape without hexadecimal digits stays",
            ),
        ] {
            assert_eq!(percent_decode(written), text, "{rule}");
        }
    }

    #[test]
    fn robots_longest_allow_wildcard_anchor_encoding_and_agent_groups() {
        let rules = "User-agent: *\nDisallow: /streams/\nAllow: /streams/public/\nDisallow: /*.mp3$\nAllow: /streams/public/open.mp3$\n";
        assert!(robots_disallows(rules, "/streams/private/a.txt"));
        assert!(!robots_disallows(rules, "/streams/public/a.txt"));
        assert!(robots_disallows(rules, "/other/a.mp3"));
        assert!(!robots_disallows(rules, "/other/a.mp3.txt"));
        assert!(!robots_disallows(rules, "/streams/public/open.mp3"));
        assert!(!robots_disallows(
            "User-agent: *\nDisallow: /\nUser-agent: STARGAZER-HARVEST\nAllow: /",
            "/streams/"
        ));
        assert!(robots_disallows(
            "User-agent: stargazer-harvest\nDisallow: /streams/\nSitemap: /map\nAllow: /else/\nUser-agent: stargazer-harvest\nDisallow: /other/",
            "/other/"
        ));
        assert!(!robots_disallows(
            "User-agent: *\nDisallow: /x\nAllow: /x",
            "/x"
        ));
        assert!(robots_disallows(
            "User-agent: *\nDisallow: /caf%C3%A9/",
            "/café/a"
        ));
        assert!(robots_disallows(
            "User-agent: *\nDisallow: /foo/%62az",
            "/foo/baz"
        ));
        assert!(!robots_disallows(
            "User-agent: *\nDisallow: /foo%2Fbar",
            "/foo/bar"
        ));
        assert!(robots_disallows(
            "User-agent: *\nDisallow: /literal%2A$",
            "/literal*"
        ));
    }
}
