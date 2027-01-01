//! Reads what a station announces.

use super::{
    CtcssTone, DStarRepeater, DcsCode, FmTone, FmWidth, FrequencyInfo, NominalRange,
    RepeaterOffset, RepeaterShift, VoiceFrequency, VoiceMode,
};
use crate::position::AprsPosition;

impl FrequencyInfo {
    /// Read a status text or a comment that begins with a frequency, or return
    /// `None` for any other text.
    ///
    /// The fields behind the frequency can have any order and any number of
    /// spaces between them. The free text begins with what is no field, or a
    /// second one of its kind. A tone that does not exist is passed over, and so
    /// is the baud rate that a packet station has in its place.
    ///
    /// ```
    /// use aprs::frequency::{FrequencyInfo, RepeaterShift};
    ///
    /// let info = FrequencyInfo::from_text("146.40 MHz T067 +100 Repeater").ok_or("none")?;
    /// assert_eq!(info.frequency.kilohertz(), 146_400);
    /// let Some(RepeaterShift::Plus(Some(offset))) = info.shift else {
    ///     return Err("an offset was expected".into());
    /// };
    /// assert_eq!(offset.kilohertz(), 1000);
    ///
    /// assert_eq!(FrequencyInfo::from_text("Listening on 146.52 MHz"), None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn from_text(text: &str) -> Option<Self> {
        let (frequency, rest) = split_frequency(text.trim_start_matches(DELIMITERS), "MHz")?;
        let mut info = Self::new(frequency);
        info.read_fields(rest);
        Some(info)
    }

    /// Read what an object or item announces. Its name can begin with the
    /// frequency on which it transmits.
    pub(crate) fn from_report(name: &str, report: &AprsPosition) -> Option<Self> {
        let comment = report.free_comment();
        let announced = Self::from_text(comment);
        let Some(frequency) = frequency_in_name(name) else {
            return announced;
        };
        let mut info = announced.unwrap_or_else(|| {
            let mut info = Self::new(frequency);
            info.read_fields(comment);
            info
        });
        // With a frequency in both, the one in the comment is where it listens.
        if info.frequency != frequency {
            info.receive = Some(info.frequency);
            info.frequency = frequency;
        }
        Some(info)
    }

    fn read_fields(&mut self, mut text: &str) {
        while let Some((field, rest)) = Field::read(text) {
            match field {
                Field::Mode(mode) if self.mode.is_none() => self.mode = Some(mode),
                Field::Shift(shift) if self.shift.is_none() => self.shift = Some(shift),
                Field::Range(range) if self.range.is_none() => self.range = Some(range),
                Field::Receive(frequency) if self.receive.is_none() => {
                    self.receive = Some(frequency);
                }
                Field::Unknown => {}
                _ => return,
            }
            text = rest;
        }
    }
}

/// What can stand in front of a frequency or a field.
const DELIMITERS: [char; 2] = [' ', '/'];

/// One of the fields behind a frequency.
enum Field {
    Mode(VoiceMode),
    Shift(RepeaterShift),
    Range(NominalRange),
    Receive(VoiceFrequency),
    /// A tone that does not exist, or a baud rate.
    Unknown,
}

impl Field {
    /// Read the field at the start of a text, and return what is behind it.
    fn read(text: &str) -> Option<(Self, &str)> {
        let text = text.trim_start_matches(DELIMITERS);
        Self::read_whole(text).or_else(|| Self::read_sign(text))
    }

    /// Read any field but a sign alone.
    fn read_whole(text: &str) -> Option<(Self, &str)> {
        let (field, rest) = if let Some(rest) = text.strip_prefix("D-STAR") {
            let (repeater, rest) = rest
                .strip_prefix('>')
                .and_then(DStarRepeater::read)
                .filter(|(_, rest)| is_end(rest))
                .map_or((None, rest), |(repeater, rest)| (Some(repeater), rest));
            (Self::Mode(VoiceMode::DStar(repeater)), rest)
        } else if let Some((frequency, rest)) = split_frequency(text, "rx") {
            (Self::Receive(frequency), rest)
        } else {
            let characters = text.as_bytes().first_chunk()?;
            (Self::from_characters(*characters)?, text.get(4..)?)
        };
        is_end(rest).then_some((field, rest))
    }

    /// Read `+` or `-` without an offset. In front of free text it is a dash.
    fn read_sign(text: &str) -> Option<(Self, &str)> {
        let (sign, rest) = text.split_at_checked(1)?;
        let shift = match sign {
            "+" => RepeaterShift::Plus(None),
            "-" => RepeaterShift::Minus(None),
            _ => return None,
        };
        let next = rest.trim_start_matches(' ');
        let is_shift = next.is_empty() || (next != rest && Self::read_whole(next).is_some());
        is_shift.then_some((Self::Shift(shift), rest))
    }

    /// Read one of the fields that have four characters.
    fn from_characters([first, rest @ ..]: [u8; 4]) -> Option<Self> {
        let tone = match (first, number(&rest)) {
            (b'+', Some(steps)) => return Some(Self::Shift(shift(RepeaterShift::Plus, steps))),
            (b'-', Some(steps)) => return Some(Self::Shift(shift(RepeaterShift::Minus, steps))),
            (b'R' | b'r', _) => return range(rest).map(Self::Range),
            (b'T' | b't', None) if rest.eq_ignore_ascii_case(b"off") => Some(FmTone::Off),
            (b'T' | b't', Some(hertz)) => CtcssTone::from_hertz(hertz).map(FmTone::Tone),
            (b'C' | b'c', Some(hertz)) => CtcssTone::from_hertz(hertz).map(FmTone::Ctcss),
            (b'D' | b'd', Some(code)) => DcsCode::new(code).ok().map(FmTone::Dcs),
            // The narrow form begins with the letter l.
            (b'1' | b'l', Some(750)) => Some(FmTone::Burst),
            (b'0'..=b'9', Some(_)) => None,
            _ => return None,
        };
        let width = if first.is_ascii_lowercase() {
            FmWidth::Narrow
        } else {
            FmWidth::Wide
        };
        Some(tone.map_or(Self::Unknown, |tone| {
            Self::Mode(VoiceMode::Fm { tone, width })
        }))
    }
}

/// The shift by so many steps of 10 kHz. None is on the same frequency.
fn shift(direction: fn(Option<RepeaterOffset>) -> RepeaterShift, steps: u16) -> RepeaterShift {
    RepeaterOffset::from_kilohertz(10 * u32::from(steps))
        .map_or(RepeaterShift::Simplex, |offset| direction(Some(offset)))
}

/// Read the two digits and the unit of a range.
fn range([tens, ones, unit]: [u8; 3]) -> Option<NominalRange> {
    let distance = u8::try_from(number(&[tens, ones])?).ok()?;
    match unit {
        b'm' | b'M' => NominalRange::from_miles(distance).ok(),
        b'k' | b'K' => NominalRange::from_kilometers(distance).ok(),
        _ => None,
    }
}

/// Read `FFF.FFF` or `FFF.FF ` with the unit behind it, in any case.
fn split_frequency<'text>(text: &'text str, unit: &str) -> Option<(VoiceFrequency, &'text str)> {
    let frequency = VoiceFrequency::from_digits(*text.as_bytes().first_chunk()?)?;
    let (found, rest) = text.get(7..)?.split_at_checked(unit.len())?;
    found
        .eq_ignore_ascii_case(unit)
        .then_some((frequency, rest))
}

/// Read the frequency at the start of the name of an object: `146.94-W1`,
/// `146.94abc`, `147.105-W` or `147.105ab`. The characters behind it only tell
/// the object from others.
fn frequency_in_name(name: &str) -> Option<VoiceFrequency> {
    let mut digits = [b' '; 7];
    for (digit, byte) in digits.iter_mut().zip(name.bytes()) {
        *digit = byte;
    }
    let [.., last] = &mut digits;
    if !last.is_ascii_digit() {
        *last = b' ';
    }
    VoiceFrequency::from_digits(digits)
}

/// Whether a field can end in front of `rest`.
fn is_end(rest: &str) -> bool {
    !rest.starts_with(|next: char| next.is_ascii_alphanumeric())
}

/// The number that decimal digits make.
fn number(digits: &[u8]) -> Option<u16> {
    digits.iter().try_fold(0_u16, |number, digit| {
        let digit = u16::try_from(char::from(*digit).to_digit(10)?).ok()?;
        number.checked_mul(10)?.checked_add(digit)
    })
}

/// The text of a comment behind the values that it can begin with: a data
/// extension of seven characters, and the altitude.
pub(crate) fn behind_extension(comment: &str) -> &str {
    let text = match comment.split_at_checked(7) {
        Some((extension, text)) if is_extension(extension) => text,
        _ => comment,
    };
    text.strip_prefix("/A=")
        .and_then(|text| text.get(6..))
        .unwrap_or(text)
}

/// Whether seven characters are the values of an antenna, a range, or a course
/// and speed, which dots or spaces fill if they are not known.
fn is_extension(text: &str) -> bool {
    let is_value = |text: &str| {
        text.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'.' | b' '))
    };
    match text.split_at_checked(3) {
        Some(("PHG" | "DFS" | "RNG", _)) => true,
        Some((course, speed)) => is_value(course) && speed.strip_prefix('/').is_some_and(is_value),
        None => false,
    }
}

/// The text of a Mic-E comment behind the character that stands for the kind of
/// the radio, and the altitude (APRS 1.2, chapter 10).
pub(crate) fn behind_mice_type(comment: &str) -> &str {
    let text = comment
        .strip_prefix([' ', '>', ']', '`', '\''])
        .unwrap_or(comment);
    match text.split_at_checked(4) {
        Some((altitude, text)) if altitude.ends_with('}') => text,
        _ => text,
    }
}
