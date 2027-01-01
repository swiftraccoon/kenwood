//! Reading the CSV file.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::Path;

use super::{
    AccessTone, BookError, ChannelDisplayName, CsvLine, Frequency, RepeaterBook, RepeaterRow,
};
use crate::types::ToneCode;

/// The largest file that is read, in bytes.
const MAX_FILE_SIZE: u64 = 8 * 1024 * 1024;

/// The names of the columns.
const HEADER: [&str; 11] = [
    "Output Freq",
    "Input Freq",
    "Offset",
    "Uplink Tone",
    "Downlink Tone",
    "Call",
    "Location",
    "County",
    "State",
    "Modes",
    "Digital Access",
];

impl RepeaterBook {
    /// Reads an export from a disk, as [`parse`](Self::parse) does.
    ///
    /// # Errors
    ///
    /// [`BookError::Read`] if the file cannot be read, [`BookError::TooLong`] if it
    /// is larger than 8 MiB, and the errors of [`parse`](Self::parse).
    pub fn open(path: impl AsRef<Path>) -> Result<Self, BookError> {
        let path = path.as_ref();
        let unreadable = |source| BookError::Read {
            path: path.to_owned(),
            source,
        };
        let mut csv = Vec::new();
        let size = File::open(path)
            .and_then(|file| file.take(MAX_FILE_SIZE + 1).read_to_end(&mut csv))
            .map_err(unreadable)?;
        if !u64::try_from(size).is_ok_and(|size| size <= MAX_FILE_SIZE) {
            return Err(BookError::TooLong {
                path: path.to_owned(),
            });
        }
        let csv = str::from_utf8(&csv)
            .map_err(|error| unreadable(io::Error::new(io::ErrorKind::InvalidData, error)))?;
        Self::parse(csv)
    }

    /// Reads the text of an export. The [module](super) lists its columns.
    ///
    /// ```rust
    /// use kenwood_thd75::memory::repeaterbook::{AccessTone, RepeaterBook};
    ///
    /// let book = RepeaterBook::parse(concat!(
    ///     "Output Freq,Input Freq,Offset,Uplink Tone,Downlink Tone,Call,",
    ///     "Location,County,State,Modes,Digital Access\n",
    ///     "145.100000,144.50000,-,100.0,,W1AW,Example,,,FM ,\n",
    /// ))?;
    /// let repeater = book.rows().first().ok_or("no repeater")?;
    /// assert_eq!(repeater.input().as_hz(), 144_500_000);
    /// assert_eq!(repeater.downlink(), AccessTone::Unknown);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// The text may begin with a byte order mark. Lines end with LF or CRLF, and
    /// empty ones are skipped. A column may stand in quotes and then hold commas,
    /// line breaks and doubled quotes.
    ///
    /// # Errors
    ///
    /// [`BookError::Header`] for another header, [`BookError::Field`] for the first
    /// wrong row.
    pub fn parse(csv: &str) -> Result<Self, BookError> {
        let mut lines = csv
            .strip_prefix('\u{feff}')
            .unwrap_or(csv)
            .lines()
            .enumerate();
        let (_, header) = lines.next().ok_or(BookError::Header)?;
        if fields(header, &mut std::iter::empty()).ok_or(BookError::Header)? != HEADER {
            return Err(BookError::Header);
        }
        let mut rows = Vec::new();
        while let Some((index, text)) = lines.next() {
            if text.trim().is_empty() {
                continue;
            }
            let line = CsvLine::new(index + 1)?;
            let values = fields(text, &mut lines).ok_or(BookError::Field {
                line,
                field: "column count or quoting",
            })?;
            rows.push(RepeaterRow::parse(line, values)?);
        }
        Ok(Self { rows })
    }
}

impl RepeaterRow {
    fn parse(line: CsvLine, fields: [String; 11]) -> Result<Self, BookError> {
        let [
            output,
            input,
            offset,
            uplink,
            downlink,
            call,
            location,
            county,
            state,
            modes,
            digital_access,
        ] = fields;
        let invalid = |field| BookError::Field { line, field };
        let output = frequency(&output).ok_or_else(|| invalid("Output Freq"))?;
        let input = frequency(&input).ok_or_else(|| invalid("Input Freq"))?;
        let split = match offset.as_str() {
            "+" if input > output => false,
            "-" if input < output => false,
            "" | "0" if input == output => false,
            "s" | "S" => true,
            _ => return Err(invalid("Offset")),
        };
        let uplink = AccessTone::parse(&uplink).ok_or_else(|| invalid("Uplink Tone"))?;
        let downlink = AccessTone::parse(&downlink).ok_or_else(|| invalid("Downlink Tone"))?;
        if downlink == AccessTone::Analog(ToneCode::TONE_1750HZ) {
            return Err(invalid("Downlink Tone"));
        }
        if !call.bytes().any(|byte| byte.is_ascii_alphanumeric())
            || !call
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-'))
        {
            return Err(invalid("Call"));
        }
        let call = ChannelDisplayName::new(&call).map_err(|_| invalid("Call"))?;
        if modes.is_empty() || modes.contains(char::is_control) {
            return Err(invalid("Modes"));
        }
        Ok(Self {
            line,
            output,
            input,
            split,
            uplink,
            downlink,
            call,
            location,
            county,
            state,
            modes,
            digital_access,
        })
    }
}

/// Reads MHz with up to six decimals.
fn frequency(text: &str) -> Option<Frequency> {
    let (whole, fraction) = match text.split_once('.') {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (text, ""),
    };
    if fraction.len() > 6
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let mhz = whole.parse::<u32>().ok()?.checked_mul(1_000_000)?;
    let mut hz = 0;
    for byte in fraction.bytes().chain(std::iter::repeat(b'0')).take(6) {
        hz = hz * 10 + u32::from(byte - b'0');
    }
    match mhz.checked_add(hz)? {
        0 | u32::MAX => None,
        value => Some(Frequency::new(value)),
    }
}

/// The columns of a row, which goes on in the next lines if a quote is open.
fn fields<'a>(
    first: &'a str,
    lines: &mut impl Iterator<Item = (usize, &'a str)>,
) -> Option<[String; 11]> {
    let mut columns = Vec::with_capacity(HEADER.len());
    let mut text = first;
    let mut field = String::new();
    let mut quoted = false;
    let mut closed = false;
    loop {
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '"' if quoted && chars.next_if_eq(&'"').is_some() => field.push('"'),
                '"' if quoted => {
                    quoted = false;
                    closed = true;
                }
                '"' if !closed && field.is_empty() => quoted = true,
                ',' if !quoted => {
                    if columns.len() >= HEADER.len() - 1 {
                        return None;
                    }
                    columns.push(field.trim().to_owned());
                    field.clear();
                    closed = false;
                }
                '"' | '\0' | '\r' => return None,
                _ if closed => return None,
                _ => field.push(ch),
            }
        }
        if !quoted {
            columns.push(field.trim().to_owned());
            return columns.try_into().ok();
        }
        field.push('\n');
        (_, text) = lines.next()?;
    }
}
