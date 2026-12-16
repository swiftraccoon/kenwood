//! Local CSV imports and selective FM corrections.

use kenwood_thd75::memory::repeaterbook::{Correction, CsvLine, MatchStatus, RepeaterBook};

use super::{Arc, AutomationError, MemoryBook, MemoryPreview, RegularChannel, invalid};

/// A parsed local export bound to the exact radio snapshot used for matching.
#[derive(Debug, uniffi::Object)]
pub struct RepeaterDirectory {
    book: Arc<MemoryBook>,
    export: RepeaterBook,
}

/// A source row. Non-importable rows remain visible for review.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryRow {
    /// One-based physical line of this record.
    pub line: u64,
    /// Repeater call.
    pub call: String,
    /// Location, county and state from the export.
    pub place: String,
    /// Repeater output MHz.
    pub output: String,
    /// Repeater input MHz.
    pub input: String,
    /// Uplink and downlink signaling.
    pub tones: String,
    /// Listed operating modes.
    pub modes: String,
    /// Whether the model supports importing this as a new FM channel.
    pub importable: bool,
}

/// An FM channel matched by name and output to exactly one source record.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryDifference {
    /// Programmed radio slot.
    pub number: u16,
    /// Unique matching physical CSV line.
    pub line: u64,
    /// Current effective input MHz if it can be computed.
    pub input: Option<String>,
    /// Current effective uplink and downlink signaling.
    pub tones: String,
    /// True when the input differs from the selected row.
    pub input_differs: bool,
    /// True when specified signaling differs from the selected row.
    pub tone_differs: bool,
}

/// Candidate mapping for bulk import. The destination must be empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryPlacement {
    /// One-based physical line of a parsed record.
    pub line: u64,
    /// Regular channel number.
    pub number: u16,
}

/// Subset of a matching repeater row to correct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DirectoryFields {
    /// Correct the effective transmit frequency.
    Input,
    /// Correct only signaling specified by the export.
    Tone,
    /// Correct input and specified signaling.
    Both,
}

/// A single selected correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryCorrection {
    /// Programmed regular channel number.
    pub number: u16,
    /// Fields to include in the preview.
    pub fields: DirectoryFields,
}

fn index(line: CsvLine) -> u64 {
    u64::try_from(line.get()).unwrap_or_else(|_| unreachable!("physical line within CSV input"))
}

#[uniffi::export]
impl MemoryBook {
    /// Parse an eleven-column UTF-8 `RepeaterBook` export without I/O.
    ///
    /// # Errors
    ///
    /// Rejects invalid records or headers.
    pub fn repeaters(
        self: Arc<Self>,
        csv: &str,
    ) -> Result<Arc<RepeaterDirectory>, AutomationError> {
        let export = RepeaterBook::parse(csv).map_err(invalid)?;
        Ok(Arc::new(RepeaterDirectory { book: self, export }))
    }
}

#[uniffi::export]
impl RepeaterDirectory {
    /// Return every CSV row in source order.
    #[must_use]
    pub fn rows(&self) -> Vec<DirectoryRow> {
        self.export
            .rows()
            .iter()
            .map(|row| DirectoryRow {
                line: index(row.line()),
                call: row.call().to_owned(),
                place: [row.location(), row.county(), row.state()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", "),
                output: format!("{:.6}", row.output().as_mhz()),
                input: format!("{:.6}", row.input().as_mhz()),
                tones: format!("{} / {}", row.uplink(), row.downlink()),
                modes: row.modes().to_owned(),
                importable: row.importable(),
            })
            .collect()
    }

    /// Return only unique FM matches with differing input or specified tones.
    ///
    /// # Errors
    ///
    /// Rejects undecodable radio channels.
    pub fn corrections(&self) -> Result<Vec<DirectoryDifference>, AutomationError> {
        let matches = self.export.compare(&self.book.image).map_err(invalid)?;
        Ok(matches
            .into_iter()
            .filter(|item| {
                item.status() == MatchStatus::Unique
                    && (item.input_differs() || item.tone_differs())
            })
            .filter_map(|item| {
                Some(DirectoryDifference {
                    number: item.channel().as_raw(),
                    line: index(item.line()?),
                    input: item.input().map(|freq| format!("{:.6}", freq.as_mhz())),
                    tones: format!("{} / {}", item.uplink(), item.downlink()),
                    input_differs: item.input_differs(),
                    tone_differs: item.tone_differs(),
                })
            })
            .collect())
    }

    /// Plan the selected CSV lines as new FM channels.
    ///
    /// # Errors
    ///
    /// Rejects missing or unsupported lines, invalid or occupied slots,
    /// repeated destinations and an empty batch. No partial plan is returned.
    pub fn preview_import(
        &self,
        selected: Vec<DirectoryPlacement>,
    ) -> Result<Arc<MemoryPreview>, AutomationError> {
        let mut placements = Vec::with_capacity(selected.len());
        for item in selected {
            let line =
                CsvLine::new(usize::try_from(item.line).map_err(invalid)?).map_err(invalid)?;
            placements.push((line, RegularChannel::new(item.number).map_err(invalid)?));
        }
        self.book.preview(
            self.export
                .import(&self.book.image, &placements)
                .map_err(invalid)?,
        )
    }

    /// Plan only the selected input or signaling differences.
    ///
    /// # Errors
    ///
    /// Rejects unavailable, repeated or ambiguous slots, unrepresentable
    /// changes and batches with no differences.
    pub fn preview_corrections(
        &self,
        selected: Vec<DirectoryCorrection>,
    ) -> Result<Arc<MemoryPreview>, AutomationError> {
        let mut corrections = Vec::with_capacity(selected.len());
        for item in selected {
            let fields = match item.fields {
                DirectoryFields::Input => Correction::Input,
                DirectoryFields::Tone => Correction::Tone,
                DirectoryFields::Both => Correction::Both,
            };
            corrections.push((RegularChannel::new(item.number).map_err(invalid)?, fields));
        }
        self.book.preview(
            self.export
                .correct(&self.book.image, &corrections)
                .map_err(invalid)?,
        )
    }
}
