//! Strict parsing of the eleven-column decimal-MHz export.

use super::{
    AccessTone, BookError, ChannelDisplayName, CsvLine, Frequency, RepeaterBook, RepeaterRow,
};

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
    /// Parse a UTF-8 CSV export, accepting a BOM, LF or CRLF records, quoted
    /// fields, doubled quotes and embedded newlines. Frequency fields are
    /// positive decimal MHz with at most six fractional digits. The offset
    /// sign must agree with the input, or `s` must mark an absolute split.
    ///
    /// # Errors
    ///
    /// Returns [`BookError::Header`] for an absent or incompatible header,
    /// or [`BookError::Field`] on the first malformed record. No rows are
    /// returned after a parse failure.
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
        if matches!(downlink, AccessTone::Analog(code) if code.as_raw() == crate::types::ToneCode::MAX_INDEX)
        {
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
