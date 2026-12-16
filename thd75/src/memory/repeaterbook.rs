//! Import `RepeaterBook` CSV exports and preview changes to FM memories.
//!
//! [`RepeaterBook::compare`] matches a whole callsign and output frequency.
//! [`RepeaterBook::correct`] updates only selected input frequencies or
//! signaling fields. [`RepeaterBook::import`] maps specific CSV lines to
//! empty slots. Both operations return an offline [`ChannelPlan`]. Inspect
//! [`ChannelPlan::changes`] before applying it to an image or a radio.
//!
//! ```
//! use kenwood_thd75::memory::repeaterbook::{AccessTone, RepeaterBook};
//!
//! let book = RepeaterBook::parse(concat!(
//!     "Output Freq,Input Freq,Offset,Uplink Tone,Downlink Tone,Call,",
//!     "Location,County,State,Modes,Digital Access\n",
//!     "145.100000,144.50000,-,100.0,,W1AW,Example,,,FM ,\n",
//! ))?;
//! let row = book.rows().first().ok_or("empty export")?;
//! assert_eq!(row.input().as_hz(), 144_500_000);
//! assert_eq!(row.downlink(), AccessTone::Unknown);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::collections::BTreeSet;
use std::fmt;

use super::backup::ChannelChange;
use super::channel_plan::{ChannelDraft, ChannelPlan, ChannelPlanError};
use super::{ChannelEntry, MemoryError, MemoryImage};
use crate::error::ValidationError;
use crate::types::{
    ChannelDisplayName, ChannelMode, Frequency, MemoryChannelBand, RegularChannel, ShiftDirection,
    StoredChannel,
};

mod csv;
mod signaling;
pub use signaling::AccessTone;

#[cfg(test)]
mod tests;

/// A physical data line in a CSV file whose header occupies line one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CsvLine(usize);

impl CsvLine {
    /// Validate a one-based data line number.
    ///
    /// # Errors
    ///
    /// Returns [`BookError::InvalidLine`] for 0 or 1.
    pub const fn new(line: usize) -> Result<Self, BookError> {
        if line < 2 {
            return Err(BookError::InvalidLine { line });
        }
        Ok(Self(line))
    }

    /// First physical line of the selected CSV record.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

impl fmt::Display for CsvLine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// A CSV, selection or channel validation error. Failed plans leave the image intact.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BookError {
    /// The export is missing its eleven-column header.
    #[error("expected the RepeaterBook header from Output Freq through Digital Access")]
    Header,
    /// A data record contains invalid syntax or an invalid field.
    #[error("CSV line {line} has invalid {field}")]
    Field {
        /// First physical line of the record.
        line: CsvLine,
        /// Column or structural rule that failed validation.
        field: &'static str,
    },
    /// A selection points before the first data record.
    #[error("CSV line {line} is before the first data row")]
    InvalidLine {
        /// Rejected input.
        line: usize,
    },
    /// A selected data line is absent from this export.
    #[error("CSV line {line} is missing from this export")]
    Missing {
        /// Selected line.
        line: CsvLine,
    },
    /// A batch contains two operations for one slot.
    #[error("channel {channel} was selected more than once")]
    Duplicate {
        /// Repeated destination.
        channel: RegularChannel,
    },
    /// Existing memory has no single matching FM record.
    #[error("channel {channel} needs one matching FM row, found {status:?}")]
    Match {
        /// Channel selected for correction.
        channel: RegularChannel,
        /// Outcome of the FM callsign and frequency comparison.
        status: MatchStatus,
    },
    /// This operation cannot encode the requested settings.
    #[error("CSV line {line} cannot be used, {reason}")]
    Unsupported {
        /// Selected row.
        line: CsvLine,
        /// Setting or pair of settings that prevents the operation.
        reason: &'static str,
    },
    /// A slot cannot be decoded from the supplied image.
    #[error(transparent)]
    Memory(#[from] MemoryError),
    /// An individual slot cannot be created or edited.
    #[error(transparent)]
    Plan(#[from] ChannelPlanError),
    /// A typed channel field failed validation.
    #[error(transparent)]
    Validation(#[from] ValidationError),
}

/// How the programmed channel relates to this export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchStatus {
    /// Exactly one FM-capable row has this callsign and output frequency.
    Unique,
    /// No FM row matches both fields.
    Unmatched,
    /// Multiple FM rows match both fields, even if the data is identical.
    Ambiguous,
    /// The stored mode is outside the FM comparison.
    NotFm,
}

/// Which differences to apply to a uniquely matched channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Correction {
    /// Repeater input frequency, including the shift or split selection.
    Input,
    /// Effective uplink and downlink tones specified by the export.
    Tone,
    /// Both the repeater input and the specified tones.
    Both,
}

/// An eleven-column export with the source order and line numbers intact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepeaterBook {
    rows: Vec<RepeaterRow>,
}

/// One validated row. Frequencies are stored in hertz, even though the
/// CSV represents them in decimal MHz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepeaterRow {
    line: CsvLine,
    output: Frequency,
    input: Frequency,
    split: bool,
    uplink: AccessTone,
    downlink: AccessTone,
    call: ChannelDisplayName,
    location: String,
    county: String,
    state: String,
    modes: String,
    digital_access: String,
}

impl RepeaterRow {
    /// Physical line used for explicit import selections.
    #[must_use]
    pub const fn line(&self) -> CsvLine {
        self.line
    }

    /// Repeater callsign after trimming surrounding whitespace.
    #[must_use]
    pub fn call(&self) -> &str {
        self.call.as_str()
    }

    /// Repeater output, the radio's receive frequency.
    #[must_use]
    pub const fn output(&self) -> Frequency {
        self.output
    }

    /// Repeater input, the radio's transmit frequency.
    #[must_use]
    pub const fn input(&self) -> Frequency {
        self.input
    }

    /// Signaling expected by the repeater.
    #[must_use]
    pub const fn uplink(&self) -> AccessTone {
        self.uplink
    }

    /// Signaling sent by the repeater.
    #[must_use]
    pub const fn downlink(&self) -> AccessTone {
        self.downlink
    }

    /// Location text with CSV quoting decoded.
    #[must_use]
    pub fn location(&self) -> &str {
        &self.location
    }

    /// County text, possibly empty.
    #[must_use]
    pub fn county(&self) -> &str {
        &self.county
    }

    /// State text, possibly empty.
    #[must_use]
    pub fn state(&self) -> &str {
        &self.state
    }

    /// Mode tokens in their original order.
    #[must_use]
    pub fn modes(&self) -> &str {
        &self.modes
    }

    /// Digital access metadata, retained for display.
    #[must_use]
    pub fn digital_access(&self) -> &str {
        &self.digital_access
    }

    /// Whether the mode list includes the exact token `FM`.
    #[must_use]
    pub fn supports_fm(&self) -> bool {
        self.modes
            .split_ascii_whitespace()
            .any(|mode| mode.eq_ignore_ascii_case("FM"))
    }

    /// Whether a fresh FM slot can represent this row, ignoring occupancy.
    #[must_use]
    pub fn importable(&self) -> bool {
        self.import_band().is_ok() && signaling::encoding(self.uplink, self.downlink).is_some()
    }

    const fn unsupported(&self, reason: &'static str) -> BookError {
        BookError::Unsupported {
            line: self.line,
            reason,
        }
    }

    fn import_band(&self) -> Result<MemoryChannelBand, BookError> {
        if !self.supports_fm() {
            return Err(self.unsupported("the mode list lacks FM"));
        }
        band(self.output)
            .filter(|value| Some(*value) == band(self.input))
            .ok_or_else(|| self.unsupported("select an input and output in one supported FM band"))
    }

    fn set_input(&self, record: &mut StoredChannel) {
        use std::cmp::Ordering;
        record.split = self.split;
        if self.split {
            record.shift = ShiftDirection::Simplex;
            record.transmit_offset_or_frequency = self.input;
        } else {
            let input = self.input.as_hz();
            let output = self.output.as_hz();
            record.shift = match input.cmp(&output) {
                Ordering::Greater => ShiftDirection::Plus,
                Ordering::Less => ShiftDirection::Minus,
                Ordering::Equal => ShiftDirection::Simplex,
            };
            record.transmit_offset_or_frequency = Frequency::new(input.abs_diff(output));
        }
    }

    fn entry(&self, number: RegularChannel) -> Result<ChannelEntry, BookError> {
        let mut draft =
            ChannelDraft::new(number, self.call.clone(), self.output, self.import_band()?)?;
        self.set_input(&mut draft.record);
        self.set_tones(&mut draft.record)?;
        Ok(draft.into_entry()?)
    }
}

const fn band(frequency: Frequency) -> Option<MemoryChannelBand> {
    match frequency.as_hz() {
        50_000_000..=54_000_000 => Some(MemoryChannelBand::Band50MHz),
        144_000_000..=148_000_000 => Some(MemoryChannelBand::Vhf),
        220_000_000..=225_000_000 => Some(MemoryChannelBand::Band220),
        420_000_000..=450_000_000 => Some(MemoryChannelBand::Uhf),
        _ => None,
    }
}

/// Effective programmed input and signaling, with differences only for
/// uniquely matched FM rows. Blank CSV tones leave that direction unchecked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Comparison {
    channel: RegularChannel,
    status: MatchStatus,
    line: Option<CsvLine>,
    input: Option<Frequency>,
    uplink: AccessTone,
    downlink: AccessTone,
    input_differs: bool,
    tone_differs: bool,
}

impl Comparison {
    /// Programmed memory slot.
    #[must_use]
    pub const fn channel(&self) -> RegularChannel {
        self.channel
    }

    /// Uniqueness of the callsign, frequency and mode match.
    #[must_use]
    pub const fn status(&self) -> MatchStatus {
        self.status
    }

    /// Matching CSV record, present only for a unique match.
    #[must_use]
    pub const fn line(&self) -> Option<CsvLine> {
        self.line
    }

    /// Effective transmit frequency. An overflowing shift or invalid
    /// split marker produces `None`.
    #[must_use]
    pub const fn input(&self) -> Option<Frequency> {
        self.input
    }

    /// Active transmit signaling, including cross-tone selection.
    #[must_use]
    pub const fn uplink(&self) -> AccessTone {
        self.uplink
    }

    /// Active receive signaling, including cross-tone selection.
    #[must_use]
    pub const fn downlink(&self) -> AccessTone {
        self.downlink
    }

    /// Whether a unique match has a different or missing programmed input.
    #[must_use]
    pub const fn input_differs(&self) -> bool {
        self.input_differs
    }

    /// Whether any specified tone differs from the active channel signaling.
    #[must_use]
    pub const fn tone_differs(&self) -> bool {
        self.tone_differs
    }
}

fn frequencies(record: &StoredChannel) -> (Option<Frequency>, Option<Frequency>) {
    let output = record.receive_frequency;
    let value = record.transmit_offset_or_frequency;
    let input = if record.split {
        Some(value)
    } else {
        match record.shift {
            ShiftDirection::Simplex => Some(output),
            ShiftDirection::Plus => output.checked_add_hz(value.as_hz()),
            ShiftDirection::Minus => output.checked_sub_hz(value.as_hz()),
            ShiftDirection::Minus7Point6MHz => output.checked_sub_hz(7_600_000),
        }
    }
    .filter(|frequency| !matches!(frequency.as_hz(), 0 | u32::MAX));
    if record.reverse {
        (input, Some(output))
    } else {
        (Some(output), input)
    }
}

impl RepeaterBook {
    /// Parsed records in source order, including digital-only rows.
    #[must_use]
    pub fn rows(&self) -> &[RepeaterRow] {
        &self.rows
    }

    /// Find a data record by its first physical line.
    #[must_use]
    pub fn row(&self, line: CsvLine) -> Option<&RepeaterRow> {
        let index = self
            .rows
            .binary_search_by_key(&line, RepeaterRow::line)
            .ok()?;
        self.rows.get(index)
    }

    /// Compare every programmed slot in channel order. Only FM channels
    /// match FM-capable rows, using the entire trimmed, case-insensitive
    /// callsign and the exact effective output in Hz.
    ///
    /// # Errors
    ///
    /// Returns [`BookError::Memory`] if any channel fails to decode.
    pub fn compare(&self, image: &MemoryImage) -> Result<Vec<Comparison>, BookError> {
        image
            .channels()
            .all()?
            .iter()
            .map(|entry| {
                let draft = ChannelDraft::from_entry(entry)?;
                Ok(self.inspect(&draft))
            })
            .collect()
    }

    fn inspect(&self, draft: &ChannelDraft) -> Comparison {
        let record = &draft.record;
        let (output, input) = frequencies(record);
        let (uplink, downlink) = AccessTone::effective(record);
        let mut candidates = self.rows.iter().filter(|row| {
            Some(row.output) == output
                && row.call().eq_ignore_ascii_case(draft.name.as_str().trim())
                && row.supports_fm()
        });
        let (status, matched) = if record.mode == ChannelMode::Fm {
            match (candidates.next(), candidates.next()) {
                (Some(row), None) => (MatchStatus::Unique, Some(row)),
                (None, _) => (MatchStatus::Unmatched, None),
                (Some(_), Some(_)) => (MatchStatus::Ambiguous, None),
            }
        } else {
            (MatchStatus::NotFm, None)
        };
        Comparison {
            channel: draft.number,
            status,
            line: matched.map(RepeaterRow::line),
            input,
            uplink,
            downlink,
            input_differs: matched.is_some_and(|row| Some(row.input) != input),
            tone_differs: matched
                .is_some_and(|row| row.uplink.differs(uplink) || row.downlink.differs(downlink)),
        }
    }

    /// Plan changes for the selected programmed slots. Unspecified tones
    /// retain the active value in that direction. A matching field keeps its
    /// original encoding, including a split that equals a listed offset.
    ///
    /// # Errors
    ///
    /// Fails on repeated, empty, malformed, ambiguous or unmatched slots,
    /// a reversed channel needing adjustment, an input outside the supported
    /// bands or a signaling pair the radio cannot encode.
    pub fn correct(
        &self,
        image: &MemoryImage,
        selected: &[(RegularChannel, Correction)],
    ) -> Result<ChannelPlan, BookError> {
        let mut changes = Vec::with_capacity(selected.len());
        let mut seen = BTreeSet::new();
        for &(channel, correction) in selected {
            if !seen.insert(channel) {
                return Err(BookError::Duplicate { channel });
            }
            let before = image.channels().get(channel)?;
            let mut draft = ChannelDraft::from_entry(&before)?;
            let check = self.inspect(&draft);
            let row = check
                .line
                .and_then(|line| self.row(line))
                .ok_or(BookError::Match {
                    channel,
                    status: check.status,
                })?;
            let input = check.input_differs && correction != Correction::Tone;
            let tone = check.tone_differs && correction != Correction::Input;
            if draft.record.reverse && (input || tone) {
                return Err(row.unsupported("turn off reverse before correcting this channel"));
            }
            if input {
                let _band = row.import_band()?;
                row.set_input(&mut draft.record);
            }
            if tone {
                row.set_tones(&mut draft.record)?;
            }
            let after = draft.into_entry()?.preserving_opaque_bits(&before)?;
            changes.push(ChannelChange::new(before, after));
        }
        changes.sort_unstable_by_key(|change| change.before().number());
        Ok(ChannelPlan::plan(image, changes)?)
    }

    /// Plan a batch of explicit CSV line and vacant channel pairs. Each
    /// new FM memory uses the callsign as its name and the defaults of
    /// [`ChannelDraft::new`]. Unspecified signaling starts off. Automatic
    /// band selection requires both frequencies in one of 50–54, 144–148,
    /// 220–225 or 420–450 MHz. These intervals select memory flags only.
    ///
    /// # Errors
    ///
    /// Returns an error for a missing or unsupported row, a malformed slot
    /// or an occupied or repeated destination. The batch produces one plan
    /// only when every selection succeeds.
    pub fn import(
        &self,
        image: &MemoryImage,
        selected: &[(CsvLine, RegularChannel)],
    ) -> Result<ChannelPlan, BookError> {
        let mut changes = Vec::with_capacity(selected.len());
        let mut seen = BTreeSet::new();
        for &(line, channel) in selected {
            if !seen.insert(channel) {
                return Err(BookError::Duplicate { channel });
            }
            let row = self.row(line).ok_or(BookError::Missing { line })?;
            let before = image.channels().get(channel)?;
            if before.is_programmed() {
                return Err(ChannelPlanError::Occupied(channel).into());
            }
            changes.push(ChannelChange::new(before, row.entry(channel)?));
        }
        changes.sort_unstable_by_key(|change| change.before().number());
        Ok(ChannelPlan::plan(image, changes)?)
    }
}
