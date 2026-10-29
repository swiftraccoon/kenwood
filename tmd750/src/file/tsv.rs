//! The text form of the list files the radio exports to its microSD card
//! and imports from it.
//!
//! A list file is UTF-16LE text after the byte-order mark `FF FE`, every
//! line, the last included, ended by CR LF: a header line naming the
//! columns, then one row per entry with its fields separated by tabs. No
//! field holds a tab, CR or LF, which the stored forms of the lists' text
//! exclude. A field holding a double quote is refused in both directions:
//! the radio's form for one is not established. [`crate::file::callsign_list`]
//! and [`crate::file::hotspot_list`] define the two lists' columns.
//!
//! On firmware 1.02, type `K,2,1`, the radio wrote its callsign, hotspot and
//! repeater list files in this form; the repeater list's 1,455 rows held no
//! double quote.

use std::fmt;

use crate::error::ValidationError;
use crate::memory::StoredTextError;
use crate::memory::repeater_list::RepeaterListError;

#[cfg(test)]
#[path = "tsv_tests.rs"]
mod tests;

/// The bytes that begin every list file.
const BYTE_ORDER_MARK: [u8; 2] = [0xFF, 0xFE];
/// The end of every line.
const LINE_END: &str = "\r\n";

/// A column of the radio's list files; [`fmt::Display`] writes its header
/// spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListColumn {
    /// `Name`: a callsign-list entry's or a record's name.
    Name,
    /// `Callsign`: a callsign-list entry's callsign or a record's callsign.
    Callsign,
    /// `Memo`: a callsign-list entry's memo.
    Memo,
    /// `Gateway`: a record's gateway callsign.
    Gateway,
    /// `Lockout`.
    Lockout,
    /// `Sub Name`: a record's sub-name.
    SubName,
    /// `Frequency`: a record's output frequency in megahertz.
    Frequency,
    /// `Shift`: a record's offset direction.
    Shift,
    /// `Offset`: a record's input offset in megahertz.
    Offset,
    /// `Mode`.
    Mode,
    /// `Uplink Tone`.
    UplinkTone,
    /// `Downlink Tone`.
    DownlinkTone,
    /// `Position`: a record's position accuracy.
    Position,
    /// `Lat DD`: whole degrees of latitude.
    LatitudeDegrees,
    /// `Lat MM.mm`: minutes of latitude.
    LatitudeMinutes,
    /// `N/S`: the latitude's hemisphere.
    LatitudeHemisphere,
    /// `Lon DDD`: whole degrees of longitude.
    LongitudeDegrees,
    /// `Lon MM.mm`: minutes of longitude.
    LongitudeMinutes,
    /// `E/W`: the longitude's hemisphere.
    LongitudeHemisphere,
    /// `Time Zone`: a record's UTC offset.
    TimeZone,
    /// `Aux 1`.
    Aux1,
    /// `Aux 2`.
    Aux2,
    /// `Aux 3`.
    Aux3,
}

impl ListColumn {
    /// The column's header spelling.
    #[must_use]
    pub const fn header(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Callsign => "Callsign",
            Self::Memo => "Memo",
            Self::Gateway => "Gateway",
            Self::Lockout => "Lockout",
            Self::SubName => "Sub Name",
            Self::Frequency => "Frequency",
            Self::Shift => "Shift",
            Self::Offset => "Offset",
            Self::Mode => "Mode",
            Self::UplinkTone => "Uplink Tone",
            Self::DownlinkTone => "Downlink Tone",
            Self::Position => "Position",
            Self::LatitudeDegrees => "Lat DD",
            Self::LatitudeMinutes => "Lat MM.mm",
            Self::LatitudeHemisphere => "N/S",
            Self::LongitudeDegrees => "Lon DDD",
            Self::LongitudeMinutes => "Lon MM.mm",
            Self::LongitudeHemisphere => "E/W",
            Self::TimeZone => "Time Zone",
            Self::Aux1 => "Aux 1",
            Self::Aux2 => "Aux 2",
            Self::Aux3 => "Aux 3",
        }
    }
}

impl fmt::Display for ListColumn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.header())
    }
}

/// Why a list-file field was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ListFieldError {
    /// Text that is not one of the spellings the column admits.
    #[error("not a spelling the column admits")]
    Spelling,
    /// A double quote, whose form in the radio's list files is not
    /// established.
    #[error("a double quote has no established form in the radio's list files")]
    Quote,
    /// A name, sub-name or memo without a stored form.
    #[error(transparent)]
    Text(#[from] StoredTextError),
    /// A callsign or a coordinate outside its stored domain.
    #[error(transparent)]
    Validation(#[from] ValidationError),
    /// A frequency, offset, UTC offset or voice code outside its stored
    /// domain.
    #[error(transparent)]
    Repeater(#[from] RepeaterListError),
}

/// A list file the radio's text form does not admit, or a list it cannot
/// hold.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ListFileError {
    /// The file does not begin with the UTF-16LE byte-order mark `FF FE`.
    #[error("the file does not begin with the UTF-16LE byte-order mark FF FE")]
    ByteOrderMark,
    /// An odd byte count or an unpaired surrogate after the byte-order mark.
    #[error("the file is not UTF-16LE text after its byte-order mark")]
    Encoding,
    /// A line not ended by CR LF, or a CR or LF inside a line.
    #[error("line {line} does not end with CR LF")]
    LineEnding {
        /// The line, counted from 1.
        line: usize,
    },
    /// A first line other than the list's header.
    #[error("the header line is {actual:?}, not {expected:?}")]
    Header {
        /// The list's header.
        expected: &'static str,
        /// The file's first line.
        actual: String,
    },
    /// A row without the list's number of tab-separated fields.
    #[error("line {line} holds {actual} fields, not {expected}")]
    FieldCount {
        /// The line, counted from 1.
        line: usize,
        /// The list's column count.
        expected: usize,
        /// The fields the line holds.
        actual: usize,
    },
    /// A field the column refuses; on writing, `line` is the line the row
    /// would occupy.
    #[error("line {line}: the {column} field {text:?}: {source}")]
    Field {
        /// The line, counted from 1.
        line: usize,
        /// The field's column.
        column: ListColumn,
        /// The field's text.
        text: String,
        /// Why the column refuses it.
        source: ListFieldError,
    },
    /// More rows than the list holds.
    #[error("{count} rows exceed the list's {capacity} entries")]
    TooManyRows {
        /// The rows supplied.
        count: usize,
        /// The list's capacity.
        capacity: u16,
    },
}

/// One row of a list file: its line, counted from 1, and its fields.
#[derive(Debug)]
pub(super) struct Row<const N: usize> {
    pub(super) line: usize,
    pub(super) fields: [String; N],
}

impl<const N: usize> Row<N> {
    /// The refusal of `field`, the text of `column`.
    pub(super) fn refused(
        &self,
        column: ListColumn,
        field: &str,
        source: impl Into<ListFieldError>,
    ) -> ListFileError {
        ListFileError::Field {
            line: self.line,
            column,
            text: field.to_owned(),
            source: source.into(),
        }
    }
}

/// The rows of `file`, a list file headed by `header` with `columns`.
///
/// # Errors
///
/// Returns [`ListFileError::ByteOrderMark`], [`ListFileError::Encoding`],
/// [`ListFileError::LineEnding`], [`ListFileError::Header`],
/// [`ListFileError::FieldCount`], and [`ListFileError::Field`] with
/// [`ListFieldError::Quote`] for a field holding a double quote.
pub(super) fn decode<const N: usize>(
    file: &[u8],
    header: &'static str,
    columns: &[ListColumn; N],
) -> Result<Vec<Row<N>>, ListFileError> {
    let encoded = file
        .strip_prefix(BYTE_ORDER_MARK.as_slice())
        .ok_or(ListFileError::ByteOrderMark)?;
    let (pairs, odd) = encoded.as_chunks::<2>();
    if !odd.is_empty() {
        return Err(ListFileError::Encoding);
    }
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    let text = String::from_utf16(&units).map_err(|_unpaired| ListFileError::Encoding)?;
    let Some(body) = text.strip_suffix(LINE_END) else {
        return Err(if text.is_empty() {
            ListFileError::Header {
                expected: header,
                actual: String::new(),
            }
        } else {
            ListFileError::LineEnding {
                line: text.split(LINE_END).count(),
            }
        });
    };
    let mut rows = Vec::new();
    for (line, content) in (1..).zip(body.split(LINE_END)) {
        if content.contains(['\r', '\n']) {
            return Err(ListFileError::LineEnding { line });
        }
        if line == 1 {
            if content != header {
                return Err(ListFileError::Header {
                    expected: header,
                    actual: content.to_owned(),
                });
            }
            continue;
        }
        let split: Vec<&str> = content.split('\t').collect();
        let fields: [&str; N] =
            split
                .as_slice()
                .try_into()
                .map_err(|_count| ListFileError::FieldCount {
                    line,
                    expected: N,
                    actual: split.len(),
                })?;
        for (column, field) in columns.iter().zip(fields) {
            if field.contains('"') {
                return Err(ListFileError::Field {
                    line,
                    column: *column,
                    text: field.to_owned(),
                    source: ListFieldError::Quote,
                });
            }
        }
        rows.push(Row {
            line,
            fields: fields.map(str::to_owned),
        });
    }
    Ok(rows)
}

/// A list file headed by `header`, then `rows`, the fields of `columns`.
///
/// # Errors
///
/// Returns [`ListFileError::Field`] with [`ListFieldError::Quote`] for a
/// field holding a double quote.
pub(super) fn encode<const N: usize>(
    header: &str,
    columns: &[ListColumn; N],
    rows: &[[String; N]],
) -> Result<Vec<u8>, ListFileError> {
    let mut text = String::from(header);
    text.push_str(LINE_END);
    for (line, fields) in (2..).zip(rows) {
        for (column, field) in columns.iter().zip(fields) {
            if field.contains('"') {
                return Err(ListFileError::Field {
                    line,
                    column: *column,
                    text: field.clone(),
                    source: ListFieldError::Quote,
                });
            }
        }
        text.push_str(&fields.join("\t"));
        text.push_str(LINE_END);
    }
    let mut file = BYTE_ORDER_MARK.to_vec();
    for unit in text.encode_utf16() {
        file.extend_from_slice(&unit.to_le_bytes());
    }
    Ok(file)
}
