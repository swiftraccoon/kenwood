//! Checking FM channels against a list from the website `RepeaterBook`, and
//! adding its repeaters as channels.
//!
//! [`RepeaterBook::open`] reads the CSV export.
//! [`compare`](RepeaterBook::compare) shows which channels differ from the
//! list, [`correct`](RepeaterBook::correct) plans the corrections and
//! [`import`](RepeaterBook::import) plans new channels. A row belongs to a
//! channel if its callsign is the name of the channel and its output is the
//! receive frequency.
//!
//! This corrects the transmit frequency of channel 42 in a backup:
//!
//! ```rust,no_run
//! use kenwood_thd75::memory::repeaterbook::{Correction, RepeaterBook};
//! use kenwood_thd75::{MemoryImage, RegularChannel};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let book = RepeaterBook::open("repeaters.csv")?;
//! let mut image = MemoryImage::open("radio.d75")?;
//! let plan = book.correct(&image, &[(RegularChannel::new(42)?, Correction::Input)])?;
//! for change in plan.changes() {
//!     println!("{:?} -> {:?}", change.before(), change.after());
//! }
//! plan.apply_to_image(&mut image)?;
//! # Ok(())
//! # }
//! ```
//!
//! [`ChannelPlan::apply`] writes the same plan to a radio.
//!
//! # The file
//!
//! The file is UTF-8 text with this header:
//!
//! ```text
//! Output Freq,Input Freq,Offset,Uplink Tone,Downlink Tone,Call,Location,County,State,Modes,Digital Access
//! ```
//!
//! | Column | Content |
//! |---|---|
//! | `Output Freq` | frequency on which the repeater sends, in MHz with up to six decimals |
//! | `Input Freq` | frequency on which it receives |
//! | `Offset` | `+` or `-`, as the input is above or below the output; empty or `0` if they are the same; `s` for an odd split |
//! | `Uplink Tone` | tone that the repeater needs, an [`AccessTone`] |
//! | `Downlink Tone` | tone that it sends, an [`AccessTone`] |
//! | `Call` | callsign: letters, digits, `/` and `-`, up to 16 characters |
//! | `Modes` | modes with spaces between them; only rows with `FM` can be compared and added |
//! | others | any text |

use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::num::ParseIntError;
use std::path::PathBuf;
use std::str::FromStr;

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

/// Number of a line in the file. The header is line 1, so the first repeater
/// stands in line 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CsvLine(usize);

impl CsvLine {
    /// Checks a number.
    ///
    /// # Errors
    ///
    /// [`BookError::InvalidLine`] for 0 and 1.
    pub const fn new(line: usize) -> Result<Self, BookError> {
        if line < 2 {
            return Err(BookError::InvalidLine { line });
        }
        Ok(Self(line))
    }

    /// The number.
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

impl FromStr for CsvLine {
    type Err = ValidationError;

    /// Reads a decimal line number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidTextValue`] for text that is no number, and for 0
    /// and 1.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = |reason: String| ValidationError::InvalidTextValue {
            name: "line number",
            value: text.to_owned(),
            detail: "must be a number from 2",
            reason,
        };
        let line = text
            .parse()
            .map_err(|error: ParseIntError| invalid(error.to_string()))?;
        Self::new(line).map_err(|error| invalid(error.to_string()))
    }
}

/// Why a list cannot be read, or a change of channels not planned.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BookError {
    /// The file cannot be read, or is no UTF-8 text.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// What the system reports.
        source: io::Error,
    },
    /// The file is larger than 8 MiB.
    #[error("{} is no list of repeaters: it is larger than 8 MiB", path.display())]
    TooLong {
        /// The file.
        path: PathBuf,
    },
    /// The first line is not the header of an export.
    #[error("expected the RepeaterBook header from Output Freq through Digital Access")]
    Header,
    /// A row has another number of columns, wrong quotes or a wrong value.
    #[error("CSV line {line} has invalid {field}")]
    Field {
        /// The line in which the row begins.
        line: CsvLine,
        /// The column, or `column count or quoting`.
        field: &'static str,
    },
    /// A line number is 0 or 1.
    #[error("CSV line {line} is before the first data row")]
    InvalidLine {
        /// The number.
        line: usize,
    },
    /// No repeater begins in this line.
    #[error("CSV line {line} is missing from this export")]
    Missing {
        /// The line.
        line: CsvLine,
    },
    /// A channel is named twice.
    #[error("channel {channel} was selected more than once")]
    Duplicate {
        /// The channel.
        channel: RegularChannel,
    },
    /// Not exactly one row belongs to the channel.
    #[error("channel {channel} needs one matching FM row, found {status:?}")]
    Match {
        /// The channel.
        channel: RegularChannel,
        /// How many rows belong to it.
        status: MatchStatus,
    },
    /// A channel cannot hold what the row says.
    #[error("CSV line {line} cannot be used, {reason}")]
    Unsupported {
        /// The line in which the row begins.
        line: CsvLine,
        /// What the channel cannot hold.
        reason: &'static str,
    },
    /// A channel in the image is malformed.
    #[error(transparent)]
    Memory(#[from] MemoryError),
    /// The change of the channels cannot be planned.
    #[error(transparent)]
    Plan(#[from] ChannelPlanError),
    /// A value of the row is not valid in a channel.
    #[error(transparent)]
    Validation(#[from] ValidationError),
}

/// How many rows belong to a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchStatus {
    /// One.
    Unique,
    /// None.
    Unmatched,
    /// Several, even if they are the same.
    Ambiguous,
    /// Not compared, because the channel has another mode than FM.
    NotFm,
}

/// What to take over from the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Correction {
    /// The transmit frequency.
    Input,
    /// The tones.
    Tone,
    /// Both.
    Both,
}

impl FromStr for Correction {
    type Err = ValidationError;

    /// Reads `input`, `tone` or `both`, in upper or lower case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        [
            ("input", Self::Input),
            ("tone", Self::Tone),
            ("both", Self::Both),
        ]
        .into_iter()
        .find_map(|(word, correction)| text.eq_ignore_ascii_case(word).then_some(correction))
        .ok_or_else(|| ValidationError::InvalidTextValue {
            name: "correction",
            value: text.to_owned(),
            detail: "must be input, tone or both",
            reason: "unrecognized word".to_owned(),
        })
    }
}

/// An export of `RepeaterBook`. The [module](self) shows how to use it and what
/// the file looks like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepeaterBook {
    rows: Vec<RepeaterRow>,
}

/// A repeater from the list.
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
    /// The line in which it begins.
    #[must_use]
    pub const fn line(&self) -> CsvLine {
        self.line
    }

    /// Its callsign.
    #[must_use]
    pub fn call(&self) -> &str {
        self.call.as_str()
    }

    /// The frequency on which it sends and the radio receives.
    #[must_use]
    pub const fn output(&self) -> Frequency {
        self.output
    }

    /// The frequency on which it receives and the radio sends.
    #[must_use]
    pub const fn input(&self) -> Frequency {
        self.input
    }

    /// The tone that it needs from the radio.
    #[must_use]
    pub const fn uplink(&self) -> AccessTone {
        self.uplink
    }

    /// The tone that it sends.
    #[must_use]
    pub const fn downlink(&self) -> AccessTone {
        self.downlink
    }

    /// Its place.
    #[must_use]
    pub fn location(&self) -> &str {
        &self.location
    }

    /// Its county, which may be empty.
    #[must_use]
    pub fn county(&self) -> &str {
        &self.county
    }

    /// Its state, which may be empty.
    #[must_use]
    pub fn state(&self) -> &str {
        &self.state
    }

    /// Its modes, with spaces between them.
    #[must_use]
    pub fn modes(&self) -> &str {
        &self.modes
    }

    /// What the list says on digital access, which may be empty.
    #[must_use]
    pub fn digital_access(&self) -> &str {
        &self.digital_access
    }

    /// Whether `FM` is one of its modes.
    #[must_use]
    pub fn supports_fm(&self) -> bool {
        self.modes
            .split_ascii_whitespace()
            .any(|mode| mode.eq_ignore_ascii_case("FM"))
    }

    /// Whether [`RepeaterBook::import`] can make a channel of it.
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

    /// The frequency range of the new channel. Input and output must stand in the
    /// same one.
    fn import_band(&self) -> Result<MemoryChannelBand, BookError> {
        if !self.supports_fm() {
            return Err(self.unsupported("the mode list lacks FM"));
        }
        band(self.output)
            .filter(|value| Some(*value) == band(self.input))
            .ok_or_else(|| self.unsupported("select an input and output in one supported FM band"))
    }

    /// Sets the offset, or the transmit frequency of an odd split.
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

    /// The new channel.
    fn entry(&self, number: RegularChannel) -> Result<ChannelEntry, BookError> {
        let mut draft =
            ChannelDraft::new(number, self.call.clone(), self.output, self.import_band()?)?;
        self.set_input(&mut draft.record);
        self.set_tones(&mut draft.record)?;
        Ok(draft.into_entry()?)
    }
}

/// The frequency range for the flag of a channel.
const fn band(frequency: Frequency) -> Option<MemoryChannelBand> {
    match frequency.as_hz() {
        50_000_000..=54_000_000 => Some(MemoryChannelBand::Band50MHz),
        144_000_000..=148_000_000 => Some(MemoryChannelBand::Vhf),
        220_000_000..=225_000_000 => Some(MemoryChannelBand::Band220),
        420_000_000..=450_000_000 => Some(MemoryChannelBand::Uhf),
        _ => None,
    }
}

/// A channel, compared with the list.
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
    /// The channel.
    #[must_use]
    pub const fn channel(&self) -> RegularChannel {
        self.channel
    }

    /// How many rows belong to it.
    #[must_use]
    pub const fn status(&self) -> MatchStatus {
        self.status
    }

    /// The row that belongs to it, or `None` if it is not exactly one.
    #[must_use]
    pub const fn line(&self) -> Option<CsvLine> {
        self.line
    }

    /// The frequency on which the channel sends, with reverse and offset, or `None`
    /// if they give none.
    #[must_use]
    pub const fn input(&self) -> Option<Frequency> {
        self.input
    }

    /// The tone that the channel sends.
    #[must_use]
    pub const fn uplink(&self) -> AccessTone {
        self.uplink
    }

    /// The tone that the channel waits for.
    #[must_use]
    pub const fn downlink(&self) -> AccessTone {
        self.downlink
    }

    /// Whether the channel sends on another frequency than the list says. `false`
    /// if no single row belongs to it.
    #[must_use]
    pub const fn input_differs(&self) -> bool {
        self.input_differs
    }

    /// Whether a tone of the list differs from that of the channel. An empty column
    /// never differs. `false` if no single row belongs to it.
    #[must_use]
    pub const fn tone_differs(&self) -> bool {
        self.tone_differs
    }
}

impl RepeaterBook {
    /// All repeaters in the order of the file, also those without FM.
    #[must_use]
    pub fn rows(&self) -> &[RepeaterRow] {
        &self.rows
    }

    /// The repeater that begins in this line.
    #[must_use]
    pub fn row(&self, line: CsvLine) -> Option<&RepeaterRow> {
        let index = self
            .rows
            .binary_search_by_key(&line, RepeaterRow::line)
            .ok()?;
        self.rows.get(index)
    }

    /// Compares all channels in use with the list, by number. A row belongs to a
    /// channel in FM if it has `FM`, if its callsign is the whole name of the
    /// channel, in upper or lower case, and if its output is the frequency on which
    /// the channel receives.
    ///
    /// # Errors
    ///
    /// [`BookError::Memory`] if a channel is malformed.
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

    /// Compares a channel.
    fn inspect(&self, draft: &ChannelDraft) -> Comparison {
        let record = &draft.record;
        let input = record.transmit_frequency().ok();
        let (uplink, downlink) = AccessTone::effective(record);
        let mut candidates = self.rows.iter().filter(|row| {
            row.output == record.receive_frequency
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

    /// Plans corrections of channels. A tone whose column is empty stays as it is,
    /// and so does everything that agrees with the list.
    ///
    /// # Errors
    ///
    /// [`BookError::Duplicate`] if a channel is named twice and
    /// [`BookError::Match`] if not exactly one row belongs to it.
    ///
    /// [`BookError::Unsupported`] if the channel has reverse on, if the frequencies
    /// of the row are not in one of the ranges of [`import`](Self::import) and if a
    /// channel cannot hold both tones: a tone only on receive, or two different DCS
    /// codes.
    ///
    /// [`BookError::Plan`] if a channel is empty, [`BookError::Memory`] if it is
    /// malformed.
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

    /// Plans new channels, each from a line of the file to an empty number.
    ///
    /// The channel has the callsign as its name, the frequencies and tones of the
    /// row, and all else as in [`ChannelDraft::new`]. An empty tone column means no
    /// tone. Input and output must both stand in one of these ranges: 50 to 54, 144
    /// to 148, 220 to 225 or 420 to 450 MHz. The ranges only choose the band of the
    /// channel; they do not say where the radio may transmit.
    ///
    /// # Errors
    ///
    /// [`BookError::Missing`] if no repeater begins in a line,
    /// [`BookError::Duplicate`] if a number is named twice and
    /// [`BookError::Unsupported`] if the row lacks `FM`, stands in none of the
    /// ranges or has tones that a channel cannot hold together.
    ///
    /// [`BookError::Plan`] if a number is in use, [`BookError::Memory`] if a
    /// channel is malformed.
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
