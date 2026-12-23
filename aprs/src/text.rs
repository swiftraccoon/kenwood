//! The texts that packets to send can have, and how the texts of received ones
//! are read. A text to send that does not fit is an error, never cut or
//! changed.

use std::fmt;

use ax25_codec::MAX_INFORMATION_LEN;
use checked_newtype::checked_string_traits;
use thiserror::Error;

use crate::error::AprsError;
use crate::telemetry::TelemetryChannel;
use crate::units::MessageId;

/// The text that an [`AprsTextError`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AprsTextField {
    /// A [`MessageAddressee`].
    MessageAddressee,
    /// A [`MessageText`].
    MessageText,
    /// A [`BulletinText`].
    BulletinText,
    /// A [`StatusText`].
    StatusText,
    /// A [`TimestampedStatusText`].
    TimestampedStatusText,
    /// A [`WeatherComment`].
    WeatherComment,
    /// A [`PositionReportText`].
    PositionReportText,
    /// A [`CompressedPositionText`].
    CompressedPositionText,
    /// A [`MiceStatusText`].
    MiceStatusText,
    /// An [`ObjectName`].
    ObjectName,
    /// An [`ItemName`].
    ItemName,
    /// A [`TelemetryComment`](crate::TelemetryComment).
    TelemetryComment,
    /// The name or the unit of a channel in
    /// [`TelemetryLabels`](crate::TelemetryLabels).
    TelemetryDefinition(TelemetryChannel),
    /// A [`TelemetryProjectTitle`](crate::TelemetryProjectTitle).
    TelemetryProjectTitle,
}

impl fmt::Display for AprsTextField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MessageAddressee => "APRS message addressee",
            Self::MessageText => "APRS message text",
            Self::BulletinText => "APRS bulletin text",
            Self::StatusText => "APRS status text",
            Self::TimestampedStatusText => "APRS timestamped status text",
            Self::WeatherComment => "APRS weather comment",
            Self::PositionReportText => "APRS position-report text",
            Self::CompressedPositionText => "APRS compressed-position text",
            Self::MiceStatusText => "APRS Mic-E status text",
            Self::ObjectName => "APRS object name",
            Self::ItemName => "APRS item name",
            Self::TelemetryComment => "APRS telemetry comment",
            Self::TelemetryDefinition(channel) => {
                return write!(f, "APRS telemetry definition field {channel}");
            }
            Self::TelemetryProjectTitle => "APRS telemetry project title",
        })
    }
}

/// What is wrong with a text. Every `index` counts bytes from 0.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum AprsTextError {
    /// The text is empty and must not be.
    #[error("{field} must not be empty")]
    Empty {
        /// Which text it is.
        field: AprsTextField,
    },

    /// The text is too short.
    #[error("{field} is {actual} bytes; minimum is {minimum} bytes")]
    TooShort {
        /// Which text it is.
        field: AprsTextField,
        /// The bytes that it needs.
        minimum: usize,
        /// The bytes that it has.
        actual: usize,
    },

    /// The text is too long.
    #[error("{field} is {actual} bytes; maximum is {maximum} bytes")]
    TooLong {
        /// Which text it is.
        field: AprsTextField,
        /// The bytes that it can have.
        maximum: usize,
        /// The bytes that it has.
        actual: usize,
    },

    /// A character is not ASCII.
    #[error("{field} contains non-ASCII character {character:?} at byte index {index}")]
    NonAscii {
        /// Which text it is.
        field: AprsTextField,
        /// Where the character begins.
        index: usize,
        /// The character.
        character: char,
    },

    /// A byte is a control character.
    #[error("{field} contains non-printable ASCII byte {byte:#04X} at byte index {index}")]
    NonPrintableAscii {
        /// Which text it is.
        field: AprsTextField,
        /// Where the byte is.
        index: usize,
        /// The byte.
        byte: u8,
    },

    /// A character has another meaning at this place of a packet.
    #[error("{field} contains reserved character {character:?} at byte index {index}")]
    ReservedCharacter {
        /// Which text it is.
        field: AprsTextField,
        /// Where the character is.
        index: usize,
        /// The character.
        character: char,
    },

    /// The addressee of a message has a space.
    #[error(
        "APRS message addressee contains padding space at byte index {index}; provide the unpadded value"
    )]
    AmbiguousAddresseePadding {
        /// Where the space is.
        index: usize,
    },

    /// The name of an object ends in a space.
    #[error(
        "APRS object name ends with ambiguous padding space at byte index {index}; remove trailing spaces"
    )]
    AmbiguousObjectNamePadding {
        /// Where the last space is.
        index: usize,
    },
}

/// Whom a message is for: one to nine ASCII characters without spaces. That is
/// a station with its SSID, a group such as `CQ` or `ALL`, or a bulletin such
/// as `BLN1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageAddressee(String);

impl MessageAddressee {
    /// The most bytes that an addressee can have.
    pub const MAX_LEN: usize = 9;

    /// Make an addressee.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_printable_ascii(value, AprsTextField::MessageAddressee, Self::MAX_LEN, false)?;

        if let Some(index) = value.bytes().position(|byte| byte == b' ') {
            return Err(AprsTextError::AmbiguousAddresseePadding { index });
        }
        Ok(())
    }

    /// Return the addressee as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text of a message to a station: up to 67 printable ASCII characters
/// without `|`, `~` and `{`. The `{` begins the ID of the message.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageText(String);

impl MessageText {
    /// The most bytes that a text can have.
    pub const MAX_LEN: usize = 67;

    /// Make a text.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_text(value, AprsTextField::MessageText, Self::MAX_LEN, b"|~{")
    }

    /// Make the text that acknowledges a message, `ack` and its ID.
    #[must_use]
    pub fn acknowledgement(message_id: &MessageId) -> Self {
        Self(format!("ack{message_id}"))
    }

    /// Make the text that refuses a message, `rej` and its ID.
    #[must_use]
    pub fn rejection(message_id: &MessageId) -> Self {
        Self(format!("rej{message_id}"))
    }

    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text of a bulletin or announcement: up to 67 printable ASCII characters
/// without `|` and `~`. It can have a `{`, since a bulletin has no ID.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BulletinText(String);

impl BulletinText {
    /// The most bytes that a text can have.
    pub const MAX_LEN: usize = 67;

    /// Make a text.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_text(value, AprsTextField::BulletinText, Self::MAX_LEN, b"|~")
    }

    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text of a status without a time: up to 62 printable ASCII characters
/// without `|` and `~`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StatusText(String);

impl StatusText {
    /// The most bytes that a text can have.
    pub const MAX_LEN: usize = 62;

    /// Make a text.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_text(value, AprsTextField::StatusText, Self::MAX_LEN, b"|~")
    }

    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text of a status with a time: up to 55 printable ASCII characters
/// without `|` and `~`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TimestampedStatusText(String);

impl TimestampedStatusText {
    /// The most bytes that a text can have.
    pub const MAX_LEN: usize = 55;

    /// Make a text.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_text(
            value,
            AprsTextField::TimestampedStatusText,
            Self::MAX_LEN,
            b"|~",
        )
    }

    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text behind a weather report without a position, often the kind of the
/// station: printable ASCII of any length.
///
/// It does not begin with `c`, `s`, `g`, `t`, `r`, `p`, `P`, `h`, `b`, `L`, `l`
/// or `#`, which begin a [measurement](crate::AprsWeather).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WeatherComment(String);

impl WeatherComment {
    /// Make a comment.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_printable_ascii(value, AprsTextField::WeatherComment, usize::MAX, true)?;
        if let Some(&byte) = value.as_bytes().first()
            && matches!(
                byte,
                b'c' | b's' | b'g' | b't' | b'r' | b'p' | b'P' | b'h' | b'b' | b'L' | b'l' | b'#'
            )
        {
            return Err(AprsTextError::ReservedCharacter {
                field: AprsTextField::WeatherComment,
                index: 0,
                character: char::from(byte),
            });
        }
        Ok(())
    }

    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text behind a position in degrees and minutes, also in an object or
/// item: up to 43 printable ASCII characters without `|` and `~`.
///
/// It can begin with values that receivers read, such as `088/036` for the
/// course and speed ([`AprsDataExtension`](crate::AprsDataExtension)).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PositionReportText(String);

impl PositionReportText {
    /// The most bytes that a text can have.
    pub const MAX_LEN: usize = 43;

    /// Make a text.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_text(
            value,
            AprsTextField::PositionReportText,
            Self::MAX_LEN,
            b"|~",
        )
    }

    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text behind a compressed position: up to 40 printable ASCII characters
/// without `|` and `~`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CompressedPositionText(String);

impl CompressedPositionText {
    /// The most bytes that a text can have.
    pub const MAX_LEN: usize = 40;

    /// Make a text.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_text(
            value,
            AprsTextField::CompressedPositionText,
            Self::MAX_LEN,
            b"|~",
        )
    }

    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text of a Mic-E report: up to 247 printable ASCII characters without `|`
/// and `~`. It does not begin with `` ` `` or `'`, which receivers can take for
/// telemetry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MiceStatusText(String);

impl MiceStatusText {
    /// The most bytes that a text can have: the nine bytes in front of it fill
    /// up [`MAX_INFORMATION_LEN`].
    pub const MAX_LEN: usize = MAX_INFORMATION_LEN - 9;

    /// Make a text.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_text(value, AprsTextField::MiceStatusText, Self::MAX_LEN, b"|~")?;
        if let Some(character @ ('`' | '\'')) = value.chars().next() {
            return Err(AprsTextError::ReservedCharacter {
                field: AprsTextField::MiceStatusText,
                index: 0,
                character,
            });
        }
        Ok(())
    }

    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The name of an object: one to nine printable ASCII characters, the last one
/// no space. `Fire` and `FIRE` are two objects.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectName(String);

impl ObjectName {
    /// The most bytes that a name can have.
    pub const MAX_LEN: usize = 9;

    /// Make a name.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_printable_ascii(value, AprsTextField::ObjectName, Self::MAX_LEN, false)?;
        if value.ends_with(' ') {
            return Err(AprsTextError::AmbiguousObjectNamePadding {
                index: value.len() - 1,
            });
        }
        Ok(())
    }

    /// Return the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The name of an item: three to nine printable ASCII characters without `!`
/// and `_`, which end the name in the packet.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemName(String);

impl ItemName {
    /// The fewest bytes that a name can have.
    pub const MIN_LEN: usize = 3;
    /// The most bytes that a name can have.
    pub const MAX_LEN: usize = 9;

    /// Make a name.
    ///
    /// # Errors
    ///
    /// Returns [`AprsTextError`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, AprsTextError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), AprsTextError> {
        validate_text(value, AprsTextField::ItemName, Self::MAX_LEN, b"!_")?;
        if value.len() < Self::MIN_LEN {
            return Err(AprsTextError::TooShort {
                field: AprsTextField::ItemName,
                minimum: Self::MIN_LEN,
                actual: value.len(),
            });
        }
        Ok(())
    }

    /// Return the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(MessageAddressee, AprsTextError);
checked_string_traits!(MessageText, AprsTextError);
checked_string_traits!(BulletinText, AprsTextError);
checked_string_traits!(StatusText, AprsTextError);
checked_string_traits!(TimestampedStatusText, AprsTextError);
checked_string_traits!(WeatherComment, AprsTextError);
checked_string_traits!(PositionReportText, AprsTextError);
checked_string_traits!(CompressedPositionText, AprsTextError);
checked_string_traits!(MiceStatusText, AprsTextError);
checked_string_traits!(ObjectName, AprsTextError);
checked_string_traits!(ItemName, AprsTextError);

/// Return the information of a packet without the line end that many modems
/// add. The reader of every report begins with this.
pub(crate) const fn without_line_end(mut information: &[u8]) -> &[u8] {
    while let [rest @ .., b'\r' | b'\n'] = information {
        information = rest;
    }
    information
}

/// Read the [free text](crate::AprsData#free-text) in a received report.
pub(crate) fn free_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace(char::is_control, "\u{FFFD}")
}

/// Read a part of a received packet that has a meaning, which is ASCII.
pub(crate) fn decode_wire_ascii(
    field: crate::AprsWireTextField,
    bytes: &[u8],
) -> Result<&str, AprsError> {
    if let Some((index, byte)) = bytes
        .iter()
        .copied()
        .enumerate()
        .find(|(_, byte)| !byte.is_ascii())
    {
        return Err(AprsError::InvalidTextByte { field, index, byte });
    }

    std::str::from_utf8(bytes).map_err(|_| AprsError::InvalidFormat)
}

/// Check for printable ASCII of a certain length.
pub(crate) fn validate_printable_ascii(
    value: &str,
    field: AprsTextField,
    maximum: usize,
    allow_empty: bool,
) -> Result<(), AprsTextError> {
    if !allow_empty && value.is_empty() {
        return Err(AprsTextError::Empty { field });
    }

    if let Some((index, character)) = value
        .char_indices()
        .find(|(_, character)| !character.is_ascii())
    {
        return Err(AprsTextError::NonAscii {
            field,
            index,
            character,
        });
    }

    if value.len() > maximum {
        return Err(AprsTextError::TooLong {
            field,
            maximum,
            actual: value.len(),
        });
    }

    if let Some((index, byte)) = value
        .bytes()
        .enumerate()
        .find(|(_, byte)| !(b' '..=b'~').contains(byte))
    {
        return Err(AprsTextError::NonPrintableAscii { field, index, byte });
    }

    Ok(())
}

/// Check a text that may be empty for printable ASCII, for its length, and for
/// characters that have another meaning in its place.
pub(crate) fn validate_text(
    value: &str,
    field: AprsTextField,
    maximum: usize,
    reserved: &[u8],
) -> Result<(), AprsTextError> {
    validate_printable_ascii(value, field, maximum, true)?;
    if let Some((index, byte)) = value
        .bytes()
        .enumerate()
        .find(|(_, byte)| reserved.contains(byte))
    {
        return Err(AprsTextError::ReservedCharacter {
            field,
            index,
            character: char::from(byte),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn an_addressee_can_be_a_station_a_group_or_a_bulletin() -> TestResult {
        for value in [
            "N0CALL-15",
            "ALL",
            "QST",
            "CQ",
            "BLN3",
            "BLNQ",
            "BLN4WX",
            "NWS-WARN",
            "EMAIL",
        ] {
            assert_eq!(MessageAddressee::new(value)?.as_str(), value);
        }
        Ok(())
    }

    #[test]
    fn addressee_enforces_width_and_unpadded_form() -> TestResult {
        assert_eq!(MessageAddressee::new("123456789")?.as_str(), "123456789");
        assert_eq!(
            MessageAddressee::new(""),
            Err(AprsTextError::Empty {
                field: AprsTextField::MessageAddressee,
            })
        );
        assert_eq!(
            MessageAddressee::new("1234567890"),
            Err(AprsTextError::TooLong {
                field: AprsTextField::MessageAddressee,
                maximum: 9,
                actual: 10,
            })
        );
        for (value, index) in [(" N0CALL", 0), ("N0 CALL", 2), ("N0CALL ", 6)] {
            assert_eq!(
                MessageAddressee::new(value),
                Err(AprsTextError::AmbiguousAddresseePadding { index })
            );
        }
        Ok(())
    }

    #[test]
    fn message_text_enforces_aprs_character_and_length_rules() -> TestResult {
        assert_eq!(MessageText::new("")?.as_str(), "");
        let maximum = "x".repeat(MessageText::MAX_LEN);
        assert_eq!(MessageText::new(&maximum)?.as_str(), maximum);

        let too_long = "x".repeat(MessageText::MAX_LEN + 1);
        assert_eq!(
            MessageText::new(&too_long),
            Err(AprsTextError::TooLong {
                field: AprsTextField::MessageText,
                maximum: 67,
                actual: 68,
            })
        );

        for character in ['|', '~', '{'] {
            let value = format!("ok{character}");
            assert_eq!(
                MessageText::new(&value),
                Err(AprsTextError::ReservedCharacter {
                    field: AprsTextField::MessageText,
                    index: 2,
                    character,
                })
            );
        }

        assert_eq!(MessageText::new("?APRSHN0CALL")?.as_str(), "?APRSHN0CALL");
        assert_eq!(
            MessageText::new("closing } is text")?.as_str(),
            "closing } is text"
        );
        Ok(())
    }

    #[test]
    fn an_acknowledgement_and_a_rejection_end_with_the_id() -> TestResult {
        let shortest = MessageId::new("1")?;
        assert_eq!(MessageText::acknowledgement(&shortest).as_str(), "ack1");
        assert_eq!(MessageText::rejection(&shortest).as_str(), "rej1");

        let longest = MessageId::new("A1234")?;
        assert_eq!(MessageText::acknowledgement(&longest).as_str(), "ackA1234");
        assert_eq!(MessageText::rejection(&longest).as_str(), "rejA1234");
        Ok(())
    }

    #[test]
    fn bulletin_text_allows_brace_but_keeps_channel_delimiters_reserved() -> TestResult {
        assert_eq!(
            BulletinText::new("AR_ASHLEY,{S9JbA")?.as_str(),
            "AR_ASHLEY,{S9JbA"
        );
        let maximum = "b".repeat(BulletinText::MAX_LEN);
        assert_eq!(BulletinText::new(&maximum)?.as_str(), maximum);

        for character in ['|', '~'] {
            let value = format!("ok{character}");
            assert_eq!(
                BulletinText::new(&value),
                Err(AprsTextError::ReservedCharacter {
                    field: AprsTextField::BulletinText,
                    index: 2,
                    character,
                })
            );
        }
        Ok(())
    }

    #[test]
    fn status_text_enforces_untimestamped_rules() -> TestResult {
        assert_eq!(StatusText::new("")?.as_str(), "");
        let maximum = "s".repeat(StatusText::MAX_LEN);
        assert_eq!(StatusText::new(&maximum)?.as_str(), maximum);

        let too_long = "s".repeat(StatusText::MAX_LEN + 1);
        assert_eq!(
            StatusText::new(&too_long),
            Err(AprsTextError::TooLong {
                field: AprsTextField::StatusText,
                maximum: 62,
                actual: 63,
            })
        );
        for character in ['|', '~'] {
            let value = format!("ok{character}");
            assert_eq!(
                StatusText::new(&value),
                Err(AprsTextError::ReservedCharacter {
                    field: AprsTextField::StatusText,
                    index: 2,
                    character,
                })
            );
        }
        assert_eq!(
            StatusText::new("object {active}")?.as_str(),
            "object {active}"
        );
        Ok(())
    }

    #[test]
    fn timestamped_status_text_enforces_reduced_wire_limit() -> TestResult {
        assert_eq!(TimestampedStatusText::new("")?.as_str(), "");
        let maximum = "s".repeat(TimestampedStatusText::MAX_LEN);
        assert_eq!(TimestampedStatusText::new(&maximum)?.as_str(), maximum);

        let too_long = "s".repeat(TimestampedStatusText::MAX_LEN + 1);
        assert_eq!(
            TimestampedStatusText::new(&too_long),
            Err(AprsTextError::TooLong {
                field: AprsTextField::TimestampedStatusText,
                maximum: 55,
                actual: 56,
            })
        );
        for character in ['|', '~'] {
            let value = format!("ok{character}");
            assert_eq!(
                TimestampedStatusText::new(&value),
                Err(AprsTextError::ReservedCharacter {
                    field: AprsTextField::TimestampedStatusText,
                    index: 2,
                    character,
                })
            );
        }
        Ok(())
    }

    #[test]
    fn weather_comment_preserves_printable_ascii_and_allows_empty() -> TestResult {
        assert_eq!(WeatherComment::new("")?.as_str(), "");
        assert_eq!(
            WeatherComment::new("Davis VP2 | {station} ~")?.as_str(),
            "Davis VP2 | {station} ~",
        );
        assert_eq!(
            WeatherComment::new("bad\n"),
            Err(AprsTextError::NonPrintableAscii {
                field: AprsTextField::WeatherComment,
                index: 3,
                byte: b'\n',
            }),
        );
        assert_eq!(
            WeatherComment::new("Aé"),
            Err(AprsTextError::NonAscii {
                field: AprsTextField::WeatherComment,
                index: 1,
                character: 'é',
            }),
        );
        for character in ['c', 's', 'g', 't', 'r', 'p', 'P', 'h', 'b', 'L', 'l', '#'] {
            let value = format!("{character}omment");
            assert_eq!(
                WeatherComment::new(&value),
                Err(AprsTextError::ReservedCharacter {
                    field: AprsTextField::WeatherComment,
                    index: 0,
                    character,
                }),
            );
        }
        Ok(())
    }

    #[test]
    fn the_text_of_a_position_report_has_a_greatest_length() -> TestResult {
        assert_eq!(PositionReportText::new("")?.as_str(), "");

        let maximum = "x".repeat(PositionReportText::MAX_LEN);
        assert_eq!(PositionReportText::new(&maximum)?.as_str(), maximum);

        let too_long = "x".repeat(PositionReportText::MAX_LEN + 1);
        assert_eq!(
            PositionReportText::new(&too_long),
            Err(AprsTextError::TooLong {
                field: AprsTextField::PositionReportText,
                maximum: PositionReportText::MAX_LEN,
                actual: PositionReportText::MAX_LEN + 1,
            })
        );
        Ok(())
    }

    #[test]
    fn position_report_text_rejects_unrepresentable_characters() {
        for (value, index, byte) in [
            ("bad\r", 3, b'\r'),
            ("bad\n", 3, b'\n'),
            ("bad\u{7f}", 3, 0x7F),
        ] {
            assert_eq!(
                PositionReportText::new(value),
                Err(AprsTextError::NonPrintableAscii {
                    field: AprsTextField::PositionReportText,
                    index,
                    byte,
                })
            );
        }

        assert_eq!(
            PositionReportText::new("Aé"),
            Err(AprsTextError::NonAscii {
                field: AprsTextField::PositionReportText,
                index: 1,
                character: 'é',
            })
        );

        for character in ['|', '~'] {
            let value = format!("ok{character}");
            assert_eq!(
                PositionReportText::new(&value),
                Err(AprsTextError::ReservedCharacter {
                    field: AprsTextField::PositionReportText,
                    index: 2,
                    character,
                })
            );
        }
    }

    #[test]
    fn compressed_position_text_enforces_40_byte_capacity_without_truncation() -> TestResult {
        assert_eq!(CompressedPositionText::new("")?.as_str(), "");
        assert_eq!(
            CompressedPositionText::new("exact text, {unchanged}")?.as_str(),
            "exact text, {unchanged}",
        );

        let maximum = "c".repeat(CompressedPositionText::MAX_LEN);
        assert_eq!(CompressedPositionText::new(&maximum)?.as_str(), maximum);

        let too_long = "c".repeat(CompressedPositionText::MAX_LEN + 1);
        assert_eq!(
            CompressedPositionText::new(&too_long),
            Err(AprsTextError::TooLong {
                field: AprsTextField::CompressedPositionText,
                maximum: 40,
                actual: 41,
            })
        );
        Ok(())
    }

    #[test]
    fn compressed_position_text_rejects_unrepresentable_or_reserved_text() {
        assert_eq!(
            CompressedPositionText::new("bad\n"),
            Err(AprsTextError::NonPrintableAscii {
                field: AprsTextField::CompressedPositionText,
                index: 3,
                byte: b'\n',
            })
        );
        assert_eq!(
            CompressedPositionText::new("Aé"),
            Err(AprsTextError::NonAscii {
                field: AprsTextField::CompressedPositionText,
                index: 1,
                character: 'é',
            })
        );
        for character in ['|', '~'] {
            let value = format!("ok{character}");
            assert_eq!(
                CompressedPositionText::new(&value),
                Err(AprsTextError::ReservedCharacter {
                    field: AprsTextField::CompressedPositionText,
                    index: 2,
                    character,
                })
            );
        }
    }

    #[test]
    fn mice_status_text_enforces_247_byte_capacity_without_truncation() -> TestResult {
        assert_eq!(MiceStatusText::new("")?.as_str(), "");
        assert_eq!(
            MiceStatusText::new("status, exactly {as supplied}")?.as_str(),
            "status, exactly {as supplied}",
        );

        let maximum = "m".repeat(MiceStatusText::MAX_LEN);
        assert_eq!(MiceStatusText::new(&maximum)?.as_str(), maximum);

        let too_long = "m".repeat(MiceStatusText::MAX_LEN + 1);
        assert_eq!(
            MiceStatusText::new(&too_long),
            Err(AprsTextError::TooLong {
                field: AprsTextField::MiceStatusText,
                maximum: 247,
                actual: 248,
            })
        );
        Ok(())
    }

    #[test]
    fn mice_status_text_rejects_forbidden_prefixes_and_reserved_text() -> TestResult {
        for character in ['`', '\''] {
            assert_eq!(
                MiceStatusText::new(&format!("{character}telemetry")),
                Err(AprsTextError::ReservedCharacter {
                    field: AprsTextField::MiceStatusText,
                    index: 0,
                    character,
                })
            );
        }
        assert_eq!(
            MiceStatusText::new(",ordinary status")?.as_str(),
            ",ordinary status"
        );
        assert_eq!(
            MiceStatusText::new("\x1dstatus"),
            Err(AprsTextError::NonPrintableAscii {
                field: AprsTextField::MiceStatusText,
                index: 0,
                byte: 0x1d,
            })
        );
        assert_eq!(
            MiceStatusText::new("Aé"),
            Err(AprsTextError::NonAscii {
                field: AprsTextField::MiceStatusText,
                index: 1,
                character: 'é',
            })
        );
        for character in ['|', '~'] {
            let value = format!("ok{character}");
            assert_eq!(
                MiceStatusText::new(&value),
                Err(AprsTextError::ReservedCharacter {
                    field: AprsTextField::MiceStatusText,
                    index: 2,
                    character,
                })
            );
        }
        Ok(())
    }

    #[test]
    fn object_name_accepts_printable_ascii_and_enforces_width() -> TestResult {
        assert_eq!(ObjectName::new("A")?.as_str(), "A");
        assert_eq!(ObjectName::new("FIRE BASE")?.as_str(), "FIRE BASE");
        assert_eq!(ObjectName::new("|~{*_")?.as_str(), "|~{*_");
        assert_eq!(
            ObjectName::new(""),
            Err(AprsTextError::Empty {
                field: AprsTextField::ObjectName,
            })
        );
        assert_eq!(
            ObjectName::new("1234567890"),
            Err(AprsTextError::TooLong {
                field: AprsTextField::ObjectName,
                maximum: 9,
                actual: 10,
            })
        );
        for value in ["ABC ", "         "] {
            assert_eq!(
                ObjectName::new(value),
                Err(AprsTextError::AmbiguousObjectNamePadding {
                    index: value.len() - 1,
                })
            );
        }
        Ok(())
    }

    #[test]
    fn item_name_accepts_three_to_nine_printable_ascii_bytes() -> TestResult {
        assert_eq!(ItemName::new("ABC")?.as_str(), "ABC");
        assert_eq!(ItemName::new("FIRE BASE")?.as_str(), "FIRE BASE");
        assert_eq!(ItemName::new("A B")?.as_str(), "A B");

        for value in ["", "A", "AB"] {
            assert_eq!(
                ItemName::new(value),
                Err(AprsTextError::TooShort {
                    field: AprsTextField::ItemName,
                    minimum: 3,
                    actual: value.len(),
                })
            );
        }
        assert_eq!(
            ItemName::new("1234567890"),
            Err(AprsTextError::TooLong {
                field: AprsTextField::ItemName,
                maximum: 9,
                actual: 10,
            })
        );
        Ok(())
    }

    #[test]
    fn item_name_rejects_delimiters_and_non_printable_text() {
        for (value, index, character) in [("A!B", 1, '!'), ("AB_", 2, '_')] {
            assert_eq!(
                ItemName::new(value),
                Err(AprsTextError::ReservedCharacter {
                    field: AprsTextField::ItemName,
                    index,
                    character,
                })
            );
        }
        assert_eq!(
            ItemName::new("A\tB"),
            Err(AprsTextError::NonPrintableAscii {
                field: AprsTextField::ItemName,
                index: 1,
                byte: b'\t',
            })
        );
        assert_eq!(
            ItemName::new("ABé"),
            Err(AprsTextError::NonAscii {
                field: AprsTextField::ItemName,
                index: 2,
                character: 'é',
            })
        );
    }

    #[test]
    fn every_type_rejects_unicode_and_control_bytes_precisely() {
        assert_eq!(
            MessageText::new("Aé"),
            Err(AprsTextError::NonAscii {
                field: AprsTextField::MessageText,
                index: 1,
                character: 'é',
            })
        );
        assert_eq!(
            StatusText::new("ok\n"),
            Err(AprsTextError::NonPrintableAscii {
                field: AprsTextField::StatusText,
                index: 2,
                byte: b'\n',
            })
        );
        assert_eq!(
            TimestampedStatusText::new("Aé"),
            Err(AprsTextError::NonAscii {
                field: AprsTextField::TimestampedStatusText,
                index: 1,
                character: 'é',
            })
        );
        assert_eq!(
            ObjectName::new("A\u{7f}"),
            Err(AprsTextError::NonPrintableAscii {
                field: AprsTextField::ObjectName,
                index: 1,
                byte: 0x7f,
            })
        );
        assert!(matches!(
            MessageAddressee::new("N0C\tALL"),
            Err(AprsTextError::NonPrintableAscii {
                field: AprsTextField::MessageAddressee,
                index: 3,
                byte: b'\t',
            })
        ));
    }

    #[test]
    fn a_text_converts_from_and_to_a_string() -> TestResult {
        let addressee = MessageAddressee::try_from("BLN4WX")?;
        assert_eq!(addressee.to_string(), "BLN4WX");
        assert_eq!(addressee.as_ref(), "BLN4WX");

        let text = MessageText::try_from(String::from("hello"))?;
        assert_eq!(text.to_string(), "hello");
        let owned: String = text.into();
        assert_eq!(owned, "hello");

        let item = ItemName::try_from(String::from("FIRE 1"))?;
        assert_eq!(item.to_string(), "FIRE 1");
        let owned: String = item.into();
        assert_eq!(owned, "FIRE 1");
        Ok(())
    }
}
