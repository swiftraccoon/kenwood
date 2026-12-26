//! Recorded exchanges on a serial line, and a model of the command server
//! `ex5240-head`.
//!
//! A [`CaptureLog`] holds requests with their responses and is saved as JSON
//! Lines. A [`ReplayResponder`] answers from it.
//!
//! A [`FakeHeadServer`] answers the commands of `ex5240-head`, a program of the
//! operation panel; [`tmd750_panel::head`] describes them. Its answers are made
//! up and do not show what a radio answers.

use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tmd750_fw::hex;
use tmd750_panel::head::{
    AccessWidth, AudioRoute, Command, DumpSize, Location, Memory, Reply, SdFile,
};

use crate::error::{EmuError, Result};
use crate::util::MAX_RECORD_BYTES;

const DEFAULT_SD_DATA: &str = "0123456789abcdefghijklmnopqrstuvwxyz!\"#$";
const MEMORY_DUMP_VALUES_PER_LINE: usize = 16;

/// Length in bytes that a command line, a recorded request, a label and a value
/// of [`SdCard`] can have: 64 KiB.
pub const MAX_LINE_BYTES: usize = 64 * 1024;
/// Length in bytes that a recorded response can have: 512 KiB.
pub const MAX_RESPONSE_BYTES: usize = 512 * 1024;

fn validate_line_value(text: &str) -> Result<()> {
    if text.len() > MAX_LINE_BYTES {
        return Err(EmuError::InvalidCapture {
            reason: format!("line value exceeds {MAX_LINE_BYTES} bytes"),
        });
    }
    if text.contains(['\r', '\n', ',']) {
        return Err(EmuError::InvalidCapture {
            reason: "line value contains CR, LF or comma".to_owned(),
        });
    }
    Ok(())
}

fn memory_range_error(address: u32, length: usize) -> EmuError {
    EmuError::InvalidPlan {
        reason: format!(
            "memory range at {address:#010x} with length {length} exceeds the 32-bit address space"
        ),
    }
}

fn validate_memory_range(address: u32, length: usize) -> Result<()> {
    if length == 0 {
        return Ok(());
    }
    let last_offset = u32::try_from(length - 1).map_err(|_| memory_range_error(address, length))?;
    let _last = address
        .checked_add(last_offset)
        .ok_or_else(|| memory_range_error(address, length))?;
    Ok(())
}

fn checked_memory_address(address: u32, offset: usize, length: usize) -> Result<u32> {
    let offset = u32::try_from(offset).map_err(|_| memory_range_error(address, length))?;
    address
        .checked_add(offset)
        .ok_or_else(|| memory_range_error(address, length))
}

/// One request with its response.
///
/// In JSON it is an object with `request_hex`, `response_hex` and, if there is
/// one, `label`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialExchange {
    label: Option<String>,
    request_hex: String,
    response_hex: String,
}

impl SerialExchange {
    /// Take the bytes of a request and of its response.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidCapture`] for a request or a label longer than
    /// [`MAX_LINE_BYTES`], and for a response longer than
    /// [`MAX_RESPONSE_BYTES`].
    pub fn new(label: Option<String>, request: &[u8], response: &[u8]) -> Result<Self> {
        Self::check_lengths(label.as_deref(), request.len(), response.len())?;
        Ok(Self {
            label,
            request_hex: hex::encode(request),
            response_hex: hex::encode(response),
        })
    }

    /// Name of the exchange for a reader. It has no effect.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// The request as hexadecimal digits.
    #[must_use]
    pub fn request_hex(&self) -> &str {
        &self.request_hex
    }

    /// The response as hexadecimal digits.
    #[must_use]
    pub fn response_hex(&self) -> &str {
        &self.response_hex
    }

    /// The bytes of the request.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidHex`] when the digits are malformed.
    pub fn request(&self) -> Result<Vec<u8>> {
        Ok(hex::decode(&self.request_hex)?)
    }

    /// The bytes of the response.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidHex`] when the digits are malformed.
    pub fn response(&self) -> Result<Vec<u8>> {
        Ok(hex::decode(&self.response_hex)?)
    }

    /// Check the digits and the lengths.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidHex`] when the digits are malformed, and the
    /// errors of [`Self::new`].
    pub fn validate(&self) -> Result<()> {
        Self::check_lengths(
            self.label(),
            self.request_hex.len().div_ceil(2),
            self.response_hex.len().div_ceil(2),
        )?;
        let _request = self.request()?;
        let _response = self.response()?;
        Ok(())
    }

    fn check_lengths(label: Option<&str>, request: usize, response: usize) -> Result<()> {
        if label.is_some_and(|text| text.len() > MAX_LINE_BYTES) {
            return Err(EmuError::InvalidCapture {
                reason: format!("capture label exceeds {MAX_LINE_BYTES} bytes"),
            });
        }
        if request > MAX_LINE_BYTES {
            return Err(EmuError::InvalidCapture {
                reason: format!("capture request exceeds {MAX_LINE_BYTES} bytes"),
            });
        }
        if response > MAX_RESPONSE_BYTES {
            return Err(EmuError::InvalidCapture {
                reason: format!("capture response exceeds {MAX_RESPONSE_BYTES} bytes"),
            });
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct SerialExchangeRef<'a> {
    label: Option<&'a str>,
    request_hex: &'a str,
    response_hex: &'a str,
}

#[derive(Deserialize)]
struct SerialExchangeRaw {
    label: Option<String>,
    request_hex: String,
    response_hex: String,
}

impl Serialize for SerialExchange {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate().map_err(serde::ser::Error::custom)?;
        SerialExchangeRef {
            label: self.label.as_deref(),
            request_hex: &self.request_hex,
            response_hex: &self.response_hex,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SerialExchange {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = SerialExchangeRaw::deserialize(deserializer)?;
        let exchange = Self {
            label: raw.label,
            request_hex: raw.request_hex,
            response_hex: raw.response_hex,
        };
        exchange.validate().map_err(serde::de::Error::custom)?;
        Ok(exchange)
    }
}

fn record_too_large() -> EmuError {
    EmuError::InvalidCapture {
        reason: "capture exceeds 16 MiB".to_owned(),
    }
}

/// Exchanges in their order. As JSON Lines, one exchange in a line, they have
/// at most 16 MiB.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptureLog {
    exchanges: Vec<SerialExchange>,
    encoded_bytes: u64,
}

impl CaptureLog {
    /// A log without exchanges.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            exchanges: Vec::new(),
            encoded_bytes: 0,
        }
    }

    /// Append an exchange.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidCapture`] when the log would have more than
    /// 16 MiB, and [`EmuError::Json`] when the exchange cannot be written as
    /// JSON. The log stays as it was.
    pub fn push(&mut self, exchange: SerialExchange) -> Result<()> {
        let line = serde_json::to_vec(&exchange)?;
        let length = u64::try_from(line.len()).unwrap_or(u64::MAX);
        let next = self.encoded_bytes.saturating_add(length).saturating_add(1);
        if next > MAX_RECORD_BYTES {
            return Err(record_too_large());
        }
        self.exchanges.push(exchange);
        self.encoded_bytes = next;
        Ok(())
    }

    /// The exchanges.
    #[must_use]
    pub fn exchanges(&self) -> &[SerialExchange] {
        &self.exchanges
    }

    /// The log as JSON Lines.
    ///
    /// # Errors
    /// Returns [`EmuError::Json`] when an exchange cannot be written as JSON.
    pub fn to_jsonl(&self) -> Result<String> {
        let mut output = String::new();
        for exchange in &self.exchanges {
            let line = serde_json::to_string(exchange)?;
            output.push_str(&line);
            output.push('\n');
        }
        Ok(output)
    }

    /// Parse JSON Lines. Empty lines are ignored.
    ///
    /// # Errors
    /// Returns [`EmuError::Json`] when a line is no exchange,
    /// [`EmuError::InvalidHex`] when its digits are malformed, and
    /// [`EmuError::InvalidCapture`] when `text` has more than 16 MiB or a part of
    /// an exchange is too long.
    pub fn from_jsonl(text: &str) -> Result<Self> {
        if u64::try_from(text.len()).unwrap_or(u64::MAX) > MAX_RECORD_BYTES {
            return Err(record_too_large());
        }
        let mut log = Self::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let raw: SerialExchangeRaw = serde_json::from_str(trimmed)?;
            let exchange = SerialExchange {
                label: raw.label,
                request_hex: raw.request_hex,
                response_hex: raw.response_hex,
            };
            exchange.validate()?;
            log.push(exchange)?;
        }
        Ok(log)
    }

    /// Write the log to a new file.
    ///
    /// The file gets its name when it is complete and on the disk.
    ///
    /// # Errors
    /// Returns [`EmuError::Save`] when the file exists or cannot be written, and
    /// the errors of [`Self::to_jsonl`].
    pub fn write_to_file(&self, path: &Path) -> Result<()> {
        let text = self.to_jsonl()?;
        crate::util::save_record(path, &text)
    }

    /// Read a file that [`Self::write_to_file`] wrote.
    ///
    /// # Errors
    /// Returns [`EmuError::Io`] when the file cannot be opened,
    /// [`EmuError::Stream`] when it cannot be read or is no UTF-8 text, and the
    /// errors of [`Self::from_jsonl`].
    pub fn read_from_file(path: &Path) -> Result<Self> {
        let text = crate::util::read_record(path)?;
        Self::from_jsonl(&text)
    }
}

/// Which recorded exchange a [`ReplayResponder`] can answer with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplayMode {
    /// The next one only.
    #[default]
    Strict,
    /// The first one from the next on that has the request. Those before it are
    /// skipped.
    Search,
}

/// A recorded response, and how many exchanges were skipped to reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayMatch<'a> {
    response: &'a [u8],
    skipped: usize,
}

impl<'a> ReplayMatch<'a> {
    /// The bytes of the response.
    #[must_use]
    pub const fn response(&self) -> &'a [u8] {
        self.response
    }

    /// Number of exchanges that were skipped.
    #[must_use]
    pub const fn skipped(&self) -> usize {
        self.skipped
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RecordedExchange {
    request: Vec<u8>,
    response: Vec<u8>,
}

/// Answers requests with the responses of a recording, in its order.
///
/// A request that does not fit gets no answer and leaves the responder where it
/// is. A clone goes on alone from the same place; the recording itself is not
/// copied.
///
/// ```
/// use tmd750_emu::{CaptureLog, ReplayResponder, SerialExchange};
///
/// let mut log = CaptureLog::new();
/// log.push(SerialExchange::new(None, b"ping", b"pong")?)?;
/// let mut peer = ReplayResponder::new(&log)?;
/// assert!(peer.respond_match(b"out of order").is_err());
/// assert_eq!(peer.respond_match(b"ping")?.response(), b"pong");
/// // An error here would tell that exchanges are left.
/// peer.finish()?;
/// # Ok::<(), tmd750_emu::EmuError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayResponder {
    exchanges: Arc<[RecordedExchange]>,
    cursor: usize,
    mode: ReplayMode,
    last_skipped: usize,
}

#[derive(Serialize)]
struct ReplayResponderRef<'a> {
    exchanges: &'a [RecordedExchange],
    cursor: usize,
    mode: ReplayMode,
    last_skipped: usize,
}

#[derive(Deserialize)]
struct ReplayResponderRaw {
    exchanges: Vec<RecordedExchange>,
    cursor: usize,
    #[serde(default)]
    mode: ReplayMode,
    #[serde(default)]
    last_skipped: usize,
}

impl Serialize for ReplayResponder {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate().map_err(serde::ser::Error::custom)?;
        ReplayResponderRef {
            exchanges: self.exchanges.as_ref(),
            cursor: self.cursor,
            mode: self.mode,
            last_skipped: self.last_skipped,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ReplayResponder {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = ReplayResponderRaw::deserialize(deserializer)?;
        let responder = Self {
            exchanges: Arc::from(raw.exchanges),
            cursor: raw.cursor,
            mode: raw.mode,
            last_skipped: raw.last_skipped,
        };
        responder.validate().map_err(serde::de::Error::custom)?;
        Ok(responder)
    }
}

impl ReplayResponder {
    pub(crate) fn matches_recording(&self, other: &Self) -> bool {
        self.mode == other.mode && self.exchanges == other.exchanges
    }

    #[cfg(test)]
    pub(crate) fn shares_recording(&self, other: &Self) -> bool {
        std::ptr::eq(
            self.exchanges.as_ref().as_ptr(),
            other.exchanges.as_ref().as_ptr(),
        )
    }

    pub(crate) fn valid_cursor(&self) -> bool {
        self.cursor <= self.exchanges.len()
            && match self.mode {
                ReplayMode::Strict => self.last_skipped == 0,
                ReplayMode::Search => self.last_skipped <= self.cursor,
            }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.cursor > self.exchanges.len() {
            return Err(EmuError::InvalidCapture {
                reason: format!(
                    "replay cursor {} exceeds {} exchanges",
                    self.cursor,
                    self.exchanges.len()
                ),
            });
        }
        match self.mode {
            ReplayMode::Strict if self.last_skipped != 0 => {
                return Err(EmuError::InvalidCapture {
                    reason: format!(
                        "strict replay requires zero skipped exchanges, found {}",
                        self.last_skipped
                    ),
                });
            }
            ReplayMode::Search if self.last_skipped > self.cursor => {
                return Err(EmuError::InvalidCapture {
                    reason: format!(
                        "replay skipped count {} exceeds cursor {}",
                        self.last_skipped, self.cursor
                    ),
                });
            }
            _ => {}
        }
        for (index, exchange) in self.exchanges.iter().enumerate() {
            if exchange.request.len() > MAX_LINE_BYTES {
                return Err(EmuError::InvalidCapture {
                    reason: format!("recorded request {index} exceeds {MAX_LINE_BYTES} bytes"),
                });
            }
            if exchange.response.len() > MAX_RESPONSE_BYTES {
                return Err(EmuError::InvalidCapture {
                    reason: format!("recorded response {index} exceeds {MAX_RESPONSE_BYTES} bytes"),
                });
            }
        }
        Ok(())
    }

    /// Answer from `log` with [`ReplayMode::Strict`].
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidHex`] and [`EmuError::InvalidCapture`] for an
    /// exchange that [`SerialExchange::validate`] refuses.
    pub fn new(log: &CaptureLog) -> Result<Self> {
        let mut exchanges = Vec::with_capacity(log.exchanges().len());
        for exchange in log.exchanges() {
            exchanges.push(RecordedExchange {
                request: exchange.request()?,
                response: exchange.response()?,
            });
        }
        let responder = Self {
            exchanges: Arc::from(exchanges),
            cursor: 0,
            mode: ReplayMode::Strict,
            last_skipped: 0,
        };
        responder.validate()?;
        Ok(responder)
    }

    /// Answer from `log` with `mode`.
    ///
    /// # Errors
    /// Returns the errors of [`Self::new`].
    pub fn with_mode(log: &CaptureLog, mode: ReplayMode) -> Result<Self> {
        let mut responder = Self::new(log)?;
        responder.set_mode(mode);
        Ok(responder)
    }

    /// The mode.
    #[must_use]
    pub const fn mode(&self) -> ReplayMode {
        self.mode
    }

    /// Change the mode. [`Self::last_skipped`] is zero then.
    pub const fn set_mode(&mut self, mode: ReplayMode) {
        self.mode = mode;
        self.last_skipped = 0;
    }

    /// Index of the next exchange, from zero.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// Number of exchanges that the last answer skipped. Always zero with
    /// [`ReplayMode::Strict`].
    #[must_use]
    pub const fn last_skipped(&self) -> usize {
        self.last_skipped
    }

    /// The recorded response to `request`, or `None` when no exchange fits.
    pub fn respond(&mut self, request: &[u8]) -> Option<&[u8]> {
        let Some((found, skipped)) = self.preview_match(request) else {
            self.last_skipped = 0;
            return None;
        };
        self.commit_match(found, skipped);
        self.response_at(found)
    }

    /// The recorded response to `request`, and how many exchanges it skipped.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidCapture`] when no exchange fits. It shows the
    /// request and, with [`ReplayMode::Strict`], the one that was expected.
    pub fn respond_match(&mut self, request: &[u8]) -> Result<ReplayMatch<'_>> {
        let Some((found, skipped)) = self.preview_match(request) else {
            self.last_skipped = 0;
            return Err(self.match_error(request));
        };
        self.commit_match(found, skipped);
        let response = self
            .response_at(found)
            .ok_or_else(|| EmuError::InvalidCapture {
                reason: format!("matched exchange {found} is missing"),
            })?;
        Ok(ReplayMatch { response, skipped })
    }

    pub(crate) fn preview_match_response(
        &mut self,
        request: &[u8],
    ) -> Result<(usize, usize, &[u8])> {
        let Some((found, skipped)) = self.preview_match(request) else {
            self.last_skipped = 0;
            return Err(self.match_error(request));
        };
        let response = self
            .response_at(found)
            .ok_or_else(|| EmuError::InvalidCapture {
                reason: format!("matched exchange {found} is missing"),
            })?;
        Ok((found, skipped, response))
    }

    pub(crate) const fn commit_match(&mut self, index: usize, skipped: usize) {
        self.cursor = index.saturating_add(1);
        self.last_skipped = skipped;
    }

    /// Number of exchanges that are left.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.exchanges.len().saturating_sub(self.cursor)
    }

    /// Whether no exchange is left.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.valid_cursor() && self.cursor == self.exchanges.len()
    }

    /// Begin again with the first exchange.
    pub const fn reset(&mut self) {
        self.cursor = 0;
        self.last_skipped = 0;
    }

    /// Check at the end that every exchange was used or skipped.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidCapture`] when exchanges are left.
    pub fn finish(&self) -> Result<()> {
        if !self.valid_cursor() {
            return Err(EmuError::InvalidCapture {
                reason: format!(
                    "invalid replay cursor {} or skipped count {} for {} exchanges",
                    self.cursor,
                    self.last_skipped,
                    self.exchanges.len()
                ),
            });
        }
        let remaining = self.exchanges.len() - self.cursor;
        if remaining == 0 {
            Ok(())
        } else {
            Err(EmuError::InvalidCapture {
                reason: format!("{remaining} unconsumed exchange(s) at finish"),
            })
        }
    }

    fn preview_match(&self, request: &[u8]) -> Option<(usize, usize)> {
        match self.mode {
            ReplayMode::Strict => {
                let recorded = self.exchanges.get(self.cursor)?;
                if recorded.request.as_slice() == request {
                    Some((self.cursor, 0))
                } else {
                    None
                }
            }
            ReplayMode::Search => self
                .exchanges
                .iter()
                .enumerate()
                .skip(self.cursor)
                .find(|(_, exchange)| exchange.request.as_slice() == request)
                .map(|(index, _)| (index, index.saturating_sub(self.cursor))),
        }
    }

    fn response_at(&self, index: usize) -> Option<&[u8]> {
        self.exchanges
            .get(index)
            .map(|exchange| exchange.response.as_slice())
    }

    fn match_error(&self, request: &[u8]) -> EmuError {
        let reason = match self.mode {
            ReplayMode::Strict if self.cursor >= self.exchanges.len() => {
                "unexpected extra request after the last exchange".to_owned()
            }
            ReplayMode::Strict => {
                let cursor = self.cursor;
                let expected = self
                    .exchanges
                    .get(cursor)
                    .map_or_else(String::new, |exchange| hex::encode(&exchange.request));
                format!(
                    "request mismatch at exchange {cursor}: expected {expected}, got {}",
                    hex::encode(request)
                )
            }
            ReplayMode::Search => {
                format!(
                    "no recorded exchange matches request {}",
                    hex::encode(request)
                )
            }
        };
        EmuError::InvalidCapture { reason }
    }
}

/// A little-endian memory of 4 GiB that stores only bytes other than zero.
///
/// A clone shares the bytes until one of the two is written. In JSON it is a
/// list of addresses and values, and the last value of an address counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SparseMemory {
    bytes: Arc<BTreeMap<u32, u8>>,
}

impl SparseMemory {
    /// A memory full of zeros.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Read one byte.
    #[must_use]
    pub fn read_byte(&self, address: u32) -> u8 {
        self.bytes.get(&address).copied().unwrap_or(0)
    }

    /// Write one byte.
    pub fn write_byte(&mut self, address: u32, value: u8) {
        let bytes = Arc::make_mut(&mut self.bytes);
        if value == 0 {
            let _removed = bytes.remove(&address);
        } else {
            let _previous = bytes.insert(address, value);
        }
    }

    /// Read one value.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when the value goes past the last
    /// address.
    pub fn read(&self, address: u32, width: AccessWidth) -> Result<u32> {
        let length = width.bytes();
        validate_memory_range(address, length)?;
        let mut bytes = [0_u8; 4];
        for (index, slot) in bytes.iter_mut().take(length).enumerate() {
            let element_address = checked_memory_address(address, index, length)?;
            *slot = self.read_byte(element_address);
        }
        Ok(u32::from_le_bytes(bytes))
    }

    /// Write the lowest bytes of `value`, as many as `width` has.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when they go past the last address.
    /// Nothing is written then.
    pub fn write(&mut self, address: u32, width: AccessWidth, value: u32) -> Result<()> {
        let length = width.bytes();
        validate_memory_range(address, length)?;
        let bytes = value.to_le_bytes();
        for (index, byte) in bytes.iter().take(length).enumerate() {
            let element_address = checked_memory_address(address, index, length)?;
            self.write_byte(element_address, *byte);
        }
        Ok(())
    }

    /// Read `length` bytes.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when they go past the last address.
    pub fn read_bytes(&self, address: u32, length: usize) -> Result<Vec<u8>> {
        validate_memory_range(address, length)?;
        let mut output = Vec::with_capacity(length);
        for index in 0..length {
            let element_address = checked_memory_address(address, index, length)?;
            output.push(self.read_byte(element_address));
        }
        Ok(output)
    }

    /// Write bytes.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when they go past the last address.
    /// Nothing is written then.
    pub fn write_bytes(&mut self, address: u32, bytes: &[u8]) -> Result<()> {
        validate_memory_range(address, bytes.len())?;
        for (index, byte) in bytes.iter().enumerate() {
            let element_address = checked_memory_address(address, index, bytes.len())?;
            self.write_byte(element_address, *byte);
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct SparseEntry {
    address: u32,
    value: u8,
}

impl Serialize for SparseMemory {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let entries: Vec<SparseEntry> = self
            .bytes
            .iter()
            .map(|(&address, &value)| SparseEntry { address, value })
            .collect();
        entries.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SparseMemory {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let entries = Vec::<SparseEntry>::deserialize(deserializer)?;
        let mut bytes = BTreeMap::new();
        for entry in entries {
            if entry.value == 0 {
                let _removed = bytes.remove(&entry.address);
            } else {
                let _previous = bytes.insert(entry.address, entry.value);
            }
        }
        Ok(Self {
            bytes: Arc::new(bytes),
        })
    }
}

/// The ten test files on the microSD card of a [`HeadState`], and whether the
/// card is mounted. The files can be read and written in either case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdCard {
    mounted: bool,
    files: [String; 10],
}

impl Default for SdCard {
    fn default() -> Self {
        Self {
            mounted: false,
            files: std::array::from_fn(|_| DEFAULT_SD_DATA.to_owned()),
        }
    }
}

#[derive(Serialize)]
struct SdCardRef<'a> {
    mounted: bool,
    files: &'a [String; 10],
}

#[derive(Deserialize)]
struct SdCardRaw {
    mounted: bool,
    files: [String; 10],
}

impl Serialize for SdCard {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate().map_err(serde::ser::Error::custom)?;
        SdCardRef {
            mounted: self.mounted,
            files: &self.files,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SdCard {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = SdCardRaw::deserialize(deserializer)?;
        let card = Self {
            mounted: raw.mounted,
            files: raw.files,
        };
        card.validate().map_err(serde::de::Error::custom)?;
        Ok(card)
    }
}

impl SdCard {
    /// A card that is not mounted, with the same test text in all ten files.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the card is mounted.
    #[must_use]
    pub const fn mounted(&self) -> bool {
        self.mounted
    }

    /// The contents of the ten files.
    #[must_use]
    pub const fn files(&self) -> &[String; 10] {
        &self.files
    }

    /// Mount the card.
    pub const fn mount(&mut self) {
        self.mounted = true;
    }

    /// Unmount the card.
    pub const fn unmount(&mut self) {
        self.mounted = false;
    }

    /// The content of a file.
    #[must_use]
    pub fn read(&self, slot: SdFile) -> &str {
        let index = usize::from(slot.get().saturating_sub(1));
        self.files.get(index).map_or("", String::as_str)
    }

    /// Replace the content of a file.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidCapture`] when `data` cannot stand in a reply:
    /// it is longer than [`MAX_LINE_BYTES`], or has a line end or a comma.
    pub fn write(&mut self, slot: SdFile, data: &str) -> Result<()> {
        validate_line_value(data)?;
        let index = usize::from(slot.get().saturating_sub(1));
        let entry = self
            .files
            .get_mut(index)
            .ok_or_else(|| EmuError::InvalidCapture {
                reason: format!("SD slot {} is outside 1..=10", slot.get()),
            })?;
        data.clone_into(entry);
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<()> {
        for (index, file) in self.files.iter().enumerate() {
            validate_line_value(file).map_err(|error| EmuError::InvalidCapture {
                reason: format!("SD slot {}: {error}", index.saturating_add(1)),
            })?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct AudioState {
    route: u8,
    volume: u8,
}

impl AudioState {
    fn validate(self) -> Result<()> {
        let _route = AudioRoute::new(self.route)?;
        Ok(())
    }
}

/// What a [`FakeHeadServer`] remembers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadState {
    panel_memory: SparseMemory,
    sd: SdCard,
    panel_version: String,
    audio: Option<AudioState>,
    exited: bool,
}

impl Default for HeadState {
    fn default() -> Self {
        Self {
            panel_memory: SparseMemory::new(),
            sd: SdCard::new(),
            panel_version: "1.02.000".to_owned(),
            audio: None,
            exited: false,
        }
    }
}

#[derive(Serialize)]
struct HeadStateRef<'a> {
    panel_memory: &'a SparseMemory,
    sd: &'a SdCard,
    panel_version: &'a str,
    audio: Option<AudioState>,
    exited: bool,
}

#[derive(Deserialize)]
struct HeadStateRaw {
    panel_memory: SparseMemory,
    sd: SdCard,
    panel_version: String,
    audio: Option<AudioState>,
    exited: bool,
}

impl Serialize for HeadState {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate().map_err(serde::ser::Error::custom)?;
        HeadStateRef {
            panel_memory: &self.panel_memory,
            sd: &self.sd,
            panel_version: &self.panel_version,
            audio: self.audio,
            exited: self.exited,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for HeadState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = HeadStateRaw::deserialize(deserializer)?;
        let state = Self {
            panel_memory: raw.panel_memory,
            sd: raw.sd,
            panel_version: raw.panel_version,
            audio: raw.audio,
            exited: raw.exited,
        };
        state.validate().map_err(serde::de::Error::custom)?;
        Ok(state)
    }
}

impl HeadState {
    /// Version `1.02.000`, a memory full of zeros and a new [`SdCard`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The memory that `memd`, `memr` and `memw` use.
    #[must_use]
    pub const fn panel_memory(&self) -> &SparseMemory {
        &self.panel_memory
    }

    /// The memory, to change it.
    pub const fn panel_memory_mut(&mut self) -> &mut SparseMemory {
        &mut self.panel_memory
    }

    /// The contents of the ten files on the card.
    #[must_use]
    pub const fn sd_files(&self) -> &[String; 10] {
        self.sd.files()
    }

    /// The card.
    #[must_use]
    pub const fn sd_card(&self) -> &SdCard {
        &self.sd
    }

    /// The card, to change it.
    pub const fn sd_card_mut(&mut self) -> &mut SdCard {
        &mut self.sd
    }

    /// Whether the card is mounted.
    #[must_use]
    pub const fn sd_mounted(&self) -> bool {
        self.sd.mounted()
    }

    /// Whether the command `exit` was given.
    #[must_use]
    pub const fn exited(&self) -> bool {
        self.exited
    }

    /// Set the version that `cpuping` answers.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidCapture`] when `version` is longer than
    /// [`MAX_LINE_BYTES`], or has a line end or a comma.
    pub fn set_panel_version(&mut self, version: impl Into<String>) -> Result<()> {
        let version = version.into();
        validate_line_value(&version)?;
        self.panel_version = version;
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<()> {
        validate_line_value(&self.panel_version)?;
        self.sd.validate()?;
        if let Some(audio) = self.audio {
            audio.validate()?;
        }
        Ok(())
    }
}

/// A model of the command server `ex5240-head`.
///
/// It differs from the program in the radio in these points at least:
///
/// - It writes no prompt. The program writes `> ` before and after each line of
///   a reply.
/// - `sdwrite` puts the text `data-N` into a file, and `sdread` and `sdwrite`
///   work without a mounted card.
/// - `memd` leaves out a rest that is shorter than a value.
/// - The GPS commands do nothing.
///
/// ```
/// use tmd750_emu::{FakeHeadServer, HeadState};
///
/// let mut head = FakeHeadServer::new(HeadState::new());
/// for line in head.handle_line("cpuping p")? {
///     println!("{line}");
/// }
/// # Ok::<(), tmd750_emu::EmuError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FakeHeadServer {
    state: HeadState,
}

impl FakeHeadServer {
    /// A server that begins with `state`.
    #[must_use]
    pub const fn new(state: HeadState) -> Self {
        Self { state }
    }

    /// What the server remembers.
    #[must_use]
    pub const fn state(&self) -> &HeadState {
        &self.state
    }

    /// What the server remembers, to change it.
    pub const fn state_mut(&mut self) -> &mut HeadState {
        &mut self.state
    }

    /// Do one command and return the lines of the reply, without line ends. It
    /// works after `exit` too, which has no reply.
    ///
    /// # Errors
    /// Returns [`EmuError::HeadProtocol`] when `line` is no command, and
    /// [`EmuError::InvalidPlan`] when a memory command goes past the last
    /// address.
    pub fn handle_line(&mut self, line: &str) -> Result<Vec<String>> {
        let command: Command = line.parse()?;
        let data = match &command {
            Command::Ping => Some(format!("V{}", self.state.panel_version)),
            Command::MemDump { location, size } => {
                return self.dump_lines(&command, *location, *size);
            }
            Command::MemRead { location, count } => {
                let values = self.read_values(*location, usize::from(count.get()))?;
                let memory = Memory {
                    address: location.address(),
                    values,
                };
                Some(memory.to_data(location.width()))
            }
            Command::MemWrite { location, value } => {
                let memory = &mut self.state.panel_memory;
                memory.write(location.address(), location.width(), *value)?;
                None
            }
            Command::SdMount => {
                self.state.sd.mount();
                None
            }
            Command::SdUnmount => {
                self.state.sd.unmount();
                None
            }
            Command::SdRead { file } => Some(self.state.sd.read(*file).to_owned()),
            Command::SdWrite { file, data } => {
                self.state.sd.write(*file, &format!("data-{data}"))?;
                None
            }
            Command::GpsStart { .. }
            | Command::GpsReceive { .. }
            | Command::GpsStop { .. }
            | Command::GpsCommand { .. } => None,
            Command::Audio { route, volume } => {
                self.state.audio = Some(AudioState {
                    route: route.get(),
                    volume: *volume,
                });
                None
            }
            Command::Exit => {
                self.state.exited = true;
                return Ok(Vec::new());
            }
        };
        Ok(vec![Reply::done(&command, data).to_string()])
    }

    /// Do the commands of `reader`, one in a line, and write the replies with
    /// CR LF, until `exit` or the end of the input.
    ///
    /// # Errors
    /// Returns the errors of [`Self::handle_line`],
    /// [`EmuError::InvalidCapture`] for a line that is longer than
    /// [`MAX_LINE_BYTES`] with its end or is no UTF-8, and
    /// [`EmuError::Stream`] when reading or writing fails.
    pub fn serve(&mut self, mut reader: impl BufRead, mut writer: impl Write) -> Result<()> {
        while let Some(line) = read_line_bounded(&mut reader)? {
            let replies = self.handle_line(line.trim_end_matches(['\r', '\n']))?;
            for reply in replies {
                writer.write_all(reply.as_bytes())?;
                writer.write_all(b"\r\n")?;
            }
            if self.state.exited {
                break;
            }
        }
        Ok(())
    }

    /// The lines of a memory dump. Every line but the last is a part.
    fn dump_lines(
        &self,
        command: &Command,
        location: Location,
        size: DumpSize,
    ) -> Result<Vec<String>> {
        let width = location.width();
        let length = usize::try_from(size.get()).map_err(|_| EmuError::InvalidPlan {
            reason: format!("memd size {size} exceeds usize"),
        })?;
        let values = self.read_values(location, length / width.bytes())?;
        let mut lines = Vec::new();
        for (index, chunk) in values.chunks(MEMORY_DUMP_VALUES_PER_LINE).enumerate() {
            let offset = index * MEMORY_DUMP_VALUES_PER_LINE * width.bytes();
            let memory = Memory {
                address: checked_memory_address(location.address(), offset, length)?,
                values: chunk.to_vec(),
            };
            lines.push(memory.to_data(width));
        }
        let last = lines.pop().unwrap_or_else(|| {
            let nothing = Memory {
                address: location.address(),
                values: Vec::new(),
            };
            nothing.to_data(width)
        });
        let parts = lines.into_iter().map(|data| Reply::Part {
            command: command.name().to_owned(),
            data,
        });
        Ok(parts
            .chain([Reply::done(command, Some(last))])
            .map(|reply| reply.to_string())
            .collect())
    }

    fn read_values(&self, location: Location, count: usize) -> Result<Vec<u32>> {
        let (address, width) = (location.address(), location.width());
        let total_length = count
            .checked_mul(width.bytes())
            .ok_or_else(|| memory_range_error(address, count))?;
        validate_memory_range(address, total_length)?;
        let mut values = Vec::with_capacity(count);
        for index in 0..count {
            let offset = index
                .checked_mul(width.bytes())
                .ok_or_else(|| memory_range_error(address, total_length))?;
            let element_address = checked_memory_address(address, offset, total_length)?;
            values.push(self.state.panel_memory.read(element_address, width)?);
        }
        Ok(values)
    }
}

fn read_line_bounded(reader: &mut impl BufRead) -> Result<Option<String>> {
    let mut bytes = Vec::new();
    let limit =
        u64::try_from(MAX_LINE_BYTES.saturating_add(1)).map_err(|_| EmuError::InvalidCapture {
            reason: "serial line limit exceeds u64".to_owned(),
        })?;
    let read = reader.by_ref().take(limit).read_until(b'\n', &mut bytes)?;
    if read == 0 {
        return Ok(None);
    }
    if bytes.len() > MAX_LINE_BYTES {
        return Err(EmuError::InvalidCapture {
            reason: format!("serial line exceeds {MAX_LINE_BYTES} bytes"),
        });
    }
    let line = String::from_utf8(bytes).map_err(|error| EmuError::InvalidCapture {
        reason: format!("serial line is not UTF-8: {error}"),
    })?;
    Ok(Some(line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn replay_responder_strict_mismatch_and_finish() -> TestResult {
        let mut log = CaptureLog::new();
        log.push(SerialExchange::new(None, b"ping", b"pong")?)?;
        log.push(SerialExchange::new(None, b"status", b"ok")?)?;
        let mut responder = ReplayResponder::new(&log)?;
        assert_eq!(responder.mode(), ReplayMode::Strict, "default mode");
        assert_eq!(responder.respond(b"status"), None, "strict mismatch");
        assert_eq!(responder.remaining(), 2, "mismatch does not advance");
        assert_eq!(
            responder.respond(b"ping"),
            Some(b"pong".as_slice()),
            "strict match"
        );
        assert_eq!(responder.remaining(), 1, "match advances");
        assert!(
            matches!(responder.finish(), Err(EmuError::InvalidCapture { .. })),
            "unconsumed finish error"
        );
        let matched = responder.respond_match(b"status")?;
        assert_eq!(matched.response(), b"ok".as_slice(), "matched response");
        assert_eq!(matched.skipped(), 0, "strict skipped");
        responder.finish()?;
        assert_eq!(responder.respond(b"extra"), None, "extra request");
        assert!(
            matches!(
                responder.respond_match(b"extra"),
                Err(EmuError::InvalidCapture { .. })
            ),
            "extra request error"
        );
        Ok(())
    }

    #[test]
    fn replay_responder_search_reports_skipped() -> TestResult {
        let mut log = CaptureLog::new();
        log.push(SerialExchange::new(None, b"a", b"1")?)?;
        log.push(SerialExchange::new(None, b"b", b"2")?)?;
        log.push(SerialExchange::new(None, b"c", b"3")?)?;
        let mut responder = ReplayResponder::with_mode(&log, ReplayMode::Search)?;
        let matched = responder.respond_match(b"c")?;
        assert_eq!(matched.response(), b"3".as_slice(), "search response");
        assert_eq!(matched.skipped(), 2, "search skipped");
        assert_eq!(responder.last_skipped(), 2, "last skipped");
        assert_eq!(responder.remaining(), 0, "search consumes through match");
        responder.finish()?;
        responder.reset();
        assert_eq!(
            responder.respond(b"b"),
            Some(b"2".as_slice()),
            "search respond"
        );
        assert_eq!(responder.last_skipped(), 1, "respond skipped");
        assert_eq!(responder.remaining(), 1, "remaining after search");
        assert_eq!(responder.respond(b"missing"), None, "search miss");
        assert_eq!(responder.remaining(), 1, "search miss does not advance");
        Ok(())
    }

    #[test]
    fn sparse_memory_clone_is_copy_on_write_and_round_trips() -> TestResult {
        let mut memory = SparseMemory::new();
        memory.write_byte(0x1000, 0x78);
        let mut clone = memory.clone();
        assert_eq!(clone.read_byte(0x1000), 0x78, "clone reads original");
        clone.write_byte(0x1000, 0x21);
        assert_eq!(memory.read_byte(0x1000), 0x78, "original unchanged");
        let json = serde_json::to_string(&memory)?;
        let parsed: SparseMemory = serde_json::from_str(&json)?;
        assert_eq!(parsed, memory, "sparse memory JSON round trip");
        Ok(())
    }

    #[test]
    fn sparse_memory_duplicate_zero_unsorted_and_range_bounds() -> TestResult {
        let duplicate_zero = r#"[{"address":12,"value":88},{"address":12,"value":0}]"#;
        let memory: SparseMemory = serde_json::from_str(duplicate_zero)?;
        assert_eq!(
            memory.read_byte(12),
            0,
            "zero entry clears duplicate address"
        );
        assert_eq!(
            serde_json::to_string(&memory)?,
            "[]",
            "cleared memory serializes empty"
        );

        let duplicate_last = r#"[{"address":12,"value":88},{"address":12,"value":99}]"#;
        let memory: SparseMemory = serde_json::from_str(duplicate_last)?;
        assert_eq!(memory.read_byte(12), 99, "last duplicate value wins");

        let unsorted =
            r#"[{"address":20,"value":2},{"address":10,"value":1},{"address":15,"value":0}]"#;
        let memory: SparseMemory = serde_json::from_str(unsorted)?;
        assert_eq!(memory.read_byte(10), 1, "unsorted entry 10");
        assert_eq!(memory.read_byte(20), 2, "unsorted entry 20");
        assert_eq!(memory.read_byte(15), 0, "zero entry stays zero");
        assert_eq!(
            serde_json::to_string(&memory)?,
            r#"[{"address":10,"value":1},{"address":20,"value":2}]"#,
            "serialization is sorted and omits zero values"
        );

        let mut memory = SparseMemory::new();
        memory.write_bytes(u32::MAX - 1, &[1, 2])?;
        assert_eq!(
            memory.read_bytes(u32::MAX - 1, 2)?,
            vec![1, 2],
            "run ending at the last address"
        );
        assert!(
            matches!(
                memory.read_bytes(u32::MAX, 2),
                Err(EmuError::InvalidPlan { .. })
            ),
            "read run crossing address space rejected"
        );
        assert!(
            matches!(
                memory.write_bytes(u32::MAX, &[7, 8]),
                Err(EmuError::InvalidPlan { .. })
            ),
            "write run crossing address space rejected"
        );
        assert_eq!(
            memory.read_byte(u32::MAX),
            2,
            "failed write leaves memory unchanged"
        );
        assert!(
            matches!(
                memory.read(u32::MAX, AccessWidth::Bits16),
                Err(EmuError::InvalidPlan { .. })
            ),
            "value read crossing address space rejected"
        );
        assert!(
            matches!(
                memory.write(u32::MAX, AccessWidth::Bits16, 0x1234),
                Err(EmuError::InvalidPlan { .. })
            ),
            "value write crossing address space rejected"
        );
        assert_eq!(
            memory.read_bytes(u32::MAX, 1)?,
            vec![2],
            "single byte at the last address"
        );
        assert_eq!(memory.read_bytes(0, 0)?, Vec::<u8>::new(), "empty run");
        Ok(())
    }

    #[test]
    fn sd_card_validates_slots_and_line_values() -> TestResult {
        let slot = SdFile::new(1)?;
        let mut card = SdCard::new();
        card.write(slot, "")?;
        assert_eq!(
            card.read(slot),
            "",
            "empty value is valid and distinct from an invalid slot"
        );
        card.write(slot, "data-2")?;
        assert_eq!(card.read(slot), "data-2", "slot value updated");
        assert!(
            matches!(
                card.write(slot, "a,b"),
                Err(EmuError::InvalidCapture { .. })
            ),
            "comma rejected"
        );
        assert!(
            matches!(
                card.write(slot, "a\nb"),
                Err(EmuError::InvalidCapture { .. })
            ),
            "LF rejected"
        );
        assert!(
            matches!(
                card.write(slot, "a\rb"),
                Err(EmuError::InvalidCapture { .. })
            ),
            "CR rejected"
        );
        let long = "a".repeat(MAX_LINE_BYTES + 1);
        assert!(
            matches!(
                card.write(slot, &long),
                Err(EmuError::InvalidCapture { .. })
            ),
            "long line value rejected"
        );
        let json = serde_json::to_string(&card)?;
        let parsed: SdCard = serde_json::from_str(&json)?;
        assert_eq!(parsed, card, "SD card round trip");
        let invalid = r#"{"mounted":false,"files":["a,b","","","","","","","","",""]}"#;
        assert!(
            serde_json::from_str::<SdCard>(invalid).is_err(),
            "invalid slot value rejected on decode"
        );
        let invalid_head = r#"{"panel_memory":[],"sd":{"mounted":false,"files":["","","","","","","","","",""]},"panel_version":"1.0\n2","audio":null,"exited":false}"#;
        assert!(
            serde_json::from_str::<HeadState>(invalid_head).is_err(),
            "invalid panel version rejected on decode"
        );
        let invalid_audio = r#"{"panel_memory":[],"sd":{"mounted":false,"files":["","","","","","","","","",""]},"panel_version":"1.0","audio":{"route":7,"volume":1},"exited":false}"#;
        assert!(
            serde_json::from_str::<HeadState>(invalid_audio).is_err(),
            "invalid audio route rejected on decode"
        );
        Ok(())
    }

    #[test]
    fn fake_head_server_mounted_unmounted_after_exit_and_line_bounds() -> TestResult {
        let mut server = FakeHeadServer::new(HeadState::default());
        let _write = server.handle_line("sdwrite p 1 2")?;
        let read = server.handle_line("sdread p 1")?;
        assert_eq!(
            read.first().map(String::as_str),
            Some("sdread_r OK,P,data-2"),
            "unmounted write and read"
        );
        let _mount = server.handle_line("sdmnt p")?;
        assert!(server.state().sd_mounted(), "mounted");
        let _write = server.handle_line("sdwrite p 1 3")?;
        let read = server.handle_line("sdread p 1")?;
        assert_eq!(
            read.first().map(String::as_str),
            Some("sdread_r OK,P,data-3"),
            "mounted write and read"
        );
        let _unmount = server.handle_line("sdnmnt p")?;
        assert!(!server.state().sd_mounted(), "unmounted");
        let read = server.handle_line("sdread p 1")?;
        assert_eq!(
            read.first().map(String::as_str),
            Some("sdread_r OK,P,data-3"),
            "read after unmount"
        );
        let exit = server.handle_line("exit")?;
        assert!(exit.is_empty(), "exit has no reply");
        assert!(server.state().exited(), "exited flag");
        let ping = server.handle_line("cpuping p")?;
        assert_eq!(
            ping.first().map(String::as_str),
            Some("cpuping_r OK,P,V1.02.000"),
            "handle_line remains callable after exit"
        );
        let mut stream_server = FakeHeadServer::new(HeadState::default());
        let input = Cursor::new(b"exit\r\ncpuping p\r\n".to_vec());
        let mut output = Vec::new();
        stream_server.serve(input, &mut output)?;
        assert!(output.is_empty(), "serve stops after exit");
        let mut long_server = FakeHeadServer::new(HeadState::default());
        let long_line = format!("{}\r\n", "a".repeat(MAX_LINE_BYTES));
        let input = Cursor::new(long_line.into_bytes());
        let mut output = Vec::new();
        assert!(
            matches!(
                long_server.serve(input, &mut output),
                Err(EmuError::InvalidCapture { .. })
            ),
            "line over bound rejected"
        );
        Ok(())
    }

    #[test]
    fn capture_log_bounds_large_recording_and_record_limit() -> TestResult {
        let mut log = CaptureLog::new();
        let response = vec![0x5a_u8; MAX_RESPONSE_BYTES];
        log.push(SerialExchange::new(None, b"ping", &response)?)?;
        let jsonl = log.to_jsonl()?;
        let parsed = CaptureLog::from_jsonl(&jsonl)?;
        assert_eq!(parsed, log, "large bounded recording round trip");
        let mut responder = ReplayResponder::new(&parsed)?;
        let matched = responder.respond_match(b"ping")?;
        assert_eq!(
            matched.response().len(),
            MAX_RESPONSE_BYTES,
            "large response length"
        );
        responder.finish()?;

        let oversized_exchange =
            SerialExchange::new(None, b"p", &vec![0_u8; MAX_RESPONSE_BYTES + 1]);
        assert!(
            matches!(oversized_exchange, Err(EmuError::InvalidCapture { .. })),
            "response bound enforced"
        );

        let mut oversized = CaptureLog::new();
        let oversized_response = vec![0_u8; MAX_RESPONSE_BYTES];
        let per_exchange = u64::try_from(MAX_RESPONSE_BYTES * 2)? + 64;
        let count = usize::try_from(MAX_RECORD_BYTES / per_exchange)? + 1;
        for _ in 1..count {
            oversized.push(SerialExchange::new(None, b"p", &oversized_response)?)?;
        }
        let before = oversized.exchanges().len();
        assert!(
            matches!(
                oversized.push(SerialExchange::new(None, b"p", &oversized_response)?),
                Err(EmuError::InvalidCapture { .. })
            ),
            "record limit enforced"
        );
        assert_eq!(oversized.exchanges().len(), before, "no partial append");
        Ok(())
    }
}
