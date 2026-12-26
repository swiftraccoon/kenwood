//! Memories from a `RepeaterBook` export.

use kenwood_thd75::memory::repeaterbook::{Correction, CsvLine, MatchStatus, RepeaterBook};

use super::{Arc, AutomationError, MemoryBook, MemoryPreview, RegularChannel, invalid};

/// The repeaters of a `RepeaterBook` export, beside the memories of a radio.
#[derive(Debug, uniffi::Object)]
pub struct RepeaterDirectory {
    book: Arc<MemoryBook>,
    export: RepeaterBook,
}

/// A repeater of the export.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryRow {
    /// Line of the file where it begins, counted from 1.
    pub line: u64,
    /// Callsign.
    pub call: String,
    /// Place, county and state.
    pub place: String,
    /// Frequency on which the repeater transmits, in MHz.
    pub output: String,
    /// Frequency on which the repeater receives, in MHz.
    pub input: String,
    /// Signaling to the repeater and from it.
    pub tones: String,
    /// Modes that the export lists.
    pub modes: String,
    /// Whether it can become an FM memory.
    pub importable: bool,
}

/// An FM memory that differs from the one repeater with its name and receive
/// frequency.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryDifference {
    /// Number of the memory.
    pub number: u16,
    /// Line of the repeater in the file.
    pub line: u64,
    /// Transmit frequency of the memory in MHz, if it can be computed.
    pub input: Option<String>,
    /// Signaling of the memory for transmitting and receiving.
    pub tones: String,
    /// Whether the transmit frequency differs.
    pub input_differs: bool,
    /// Whether signaling that the export names differs.
    pub tone_differs: bool,
}

/// A repeater to import, and the memory for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryPlacement {
    /// Line of the repeater in the file.
    pub line: u64,
    /// Number of an empty memory.
    pub number: u16,
}

/// What to correct in a memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DirectoryFields {
    /// The transmit frequency.
    Input,
    /// The signaling that the export names.
    Tone,
    /// Both.
    Both,
}

/// A memory to correct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryCorrection {
    /// Number of the memory.
    pub number: u16,
    /// What to correct.
    pub fields: DirectoryFields,
}

fn index(line: CsvLine) -> u64 {
    u64::try_from(line.get()).unwrap_or_else(|_| unreachable!("physical line within CSV input"))
}

#[uniffi::export]
impl MemoryBook {
    /// Read a `RepeaterBook` export: the text of a CSV file with eleven columns.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if the header or a line is
    /// wrong.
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
    /// Return all repeaters in the order of the file.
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

    /// Return the FM memories whose transmit frequency or signaling differs from
    /// the export.
    ///
    /// A memory is compared with the repeater that has its name as callsign and its
    /// receive frequency as output. It is left out if there is none or more than
    /// one.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if a memory cannot be decoded.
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

    /// Preview repeaters as new FM memories.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if `selected` is empty, a line
    /// is no repeater that can be imported, or a memory is not empty or given
    /// twice.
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

    /// Preview corrections of memories.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if a memory is given twice,
    /// has no single matching repeater or has reverse on, or if nothing would
    /// change.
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
