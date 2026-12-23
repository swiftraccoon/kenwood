//! Messages, bulletins and acknowledgements (APRS 1.0.1 chapter 14).

use ax25_codec::Ax25Address;
use checked_newtype::{
    checked_integer_traits, checked_string_traits, checked_text_traits, checked_value_traits,
    forward_formats,
};

use crate::error::AprsError;
use crate::packet::MessageKind;
use crate::query::AprsQuery;
use crate::text::{decode_wire_ascii, free_text, without_line_end};
use crate::{AprsWireTextField, MessageAddressee, MessageId};

/// What is wrong with the addressee or another part of a message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MessageValueError {
    /// The number of a bulletin is above 9.
    #[error("bulletin number must be 0 through 9; got {0}")]
    InvalidBulletinNumber(u8),
    /// The letter of an announcement is not `A` to `Z`.
    #[error("announcement selector must be A through Z; got {0:?}")]
    InvalidAnnouncementLetter(char),
    /// The name of a group does not have one to five ASCII characters, or has a
    /// space.
    #[error("bulletin group must contain one through five visible ASCII characters")]
    InvalidBulletinGroup,
    /// The addressee of a message to a station is that of a bulletin.
    #[error("direct messages require a non-bulletin addressee")]
    ExpectedDirectAddressee,
    /// The addressee of a bulletin is that of a station.
    #[error("bulletins require a bulletin or announcement addressee")]
    ExpectedBulletinAddressee,
    /// The addressee is not a text that it can be.
    #[error("invalid message destination: {0}")]
    Addressee(#[from] crate::AprsTextError),
}

/// The number of a bulletin, 0 to 9.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BulletinNumber(u8);

impl BulletinNumber {
    /// Make a number.
    ///
    /// # Errors
    ///
    /// Returns [`MessageValueError::InvalidBulletinNumber`] above 9.
    pub const fn new(value: u8) -> Result<Self, MessageValueError> {
        if value > 9 {
            return Err(MessageValueError::InvalidBulletinNumber(value));
        }
        Ok(Self(value))
    }

    /// Return the number.
    #[must_use]
    pub const fn value(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(BulletinNumber, u8, value, MessageValueError);
forward_formats!(BulletinNumber, value: Display);

/// The letter of an announcement, `A` to `Z`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AnnouncementLetter(char);

impl AnnouncementLetter {
    /// Make a letter.
    ///
    /// # Errors
    ///
    /// Returns [`MessageValueError::InvalidAnnouncementLetter`] for any other
    /// character.
    pub const fn new(value: char) -> Result<Self, MessageValueError> {
        if !value.is_ascii_uppercase() {
            return Err(MessageValueError::InvalidAnnouncementLetter(value));
        }
        Ok(Self(value))
    }

    /// Return the letter.
    #[must_use]
    pub const fn value(self) -> char {
        self.0
    }
}

checked_value_traits!(AnnouncementLetter, char, value, MessageValueError);
forward_formats!(AnnouncementLetter, value: Display);

/// The name of a group in the addressee of a bulletin: `WX` in `BLN4WX`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BulletinGroup(String);

impl BulletinGroup {
    /// Make a name of one to five ASCII characters without spaces.
    ///
    /// # Errors
    ///
    /// Returns [`MessageValueError::InvalidBulletinGroup`] for any other text.
    pub fn new(value: &str) -> Result<Self, MessageValueError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), MessageValueError> {
        if !(1..=5).contains(&value.len()) || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(MessageValueError::InvalidBulletinGroup);
        }
        Ok(())
    }

    /// Return the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(BulletinGroup, MessageValueError);

/// The addressee of a message that is no bulletin: a station with its SSID, or
/// a name such as `CQ`.
///
/// It also names the sender of a received message, to whom an answer goes. A
/// station on the Internet can have a name that is no [`Ax25Address`], such as
/// `N0CALL-WX` (APRS 1.2, chapter 17).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DirectMessageAddressee(MessageAddressee);

impl DirectMessageAddressee {
    /// Make an addressee.
    ///
    /// # Errors
    ///
    /// Returns [`MessageValueError::Addressee`] for a text that a
    /// [`MessageAddressee`] cannot be, and
    /// [`MessageValueError::ExpectedDirectAddressee`] for that of a bulletin.
    pub fn new(value: &str) -> Result<Self, MessageValueError> {
        MessageAddressee::new(value)?.try_into()
    }

    /// Return the addressee as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Return the addressee as one of any message.
    #[must_use]
    pub const fn addressee(&self) -> &MessageAddressee {
        &self.0
    }
}

impl TryFrom<MessageAddressee> for DirectMessageAddressee {
    type Error = MessageValueError;
    fn try_from(value: MessageAddressee) -> Result<Self, Self::Error> {
        if is_bulletin_addressee(value.as_str()) {
            return Err(MessageValueError::ExpectedDirectAddressee);
        }
        Ok(Self(value))
    }
}

/// Names the station with this address.
///
/// # Errors
///
/// Returns [`MessageValueError::ExpectedDirectAddressee`] for an address that
/// is the name of a bulletin, such as `BLN1`.
impl TryFrom<&Ax25Address> for DirectMessageAddressee {
    type Error = MessageValueError;
    fn try_from(station: &Ax25Address) -> Result<Self, Self::Error> {
        Self::new(&station.to_string())
    }
}

impl From<DirectMessageAddressee> for MessageAddressee {
    fn from(value: DirectMessageAddressee) -> Self {
        value.0
    }
}

checked_text_traits!(DirectMessageAddressee, MessageValueError);

/// The addressee of a bulletin or announcement, for example `BLN1`, `BLN4WX`,
/// `BLNA` or `NWS-WARN`. [`MessageKind`] has the forms.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BulletinAddressee(MessageAddressee);

impl BulletinAddressee {
    /// Make an addressee.
    ///
    /// # Errors
    ///
    /// Returns [`MessageValueError::Addressee`] for a text that a
    /// [`MessageAddressee`] cannot be, and
    /// [`MessageValueError::ExpectedBulletinAddressee`] for one that is not of a
    /// bulletin.
    pub fn new(value: &str) -> Result<Self, MessageValueError> {
        MessageAddressee::new(value)?.try_into()
    }

    /// Return the addressee as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Return the addressee as one of any message.
    #[must_use]
    pub const fn addressee(&self) -> &MessageAddressee {
        &self.0
    }
}

impl TryFrom<MessageAddressee> for BulletinAddressee {
    type Error = MessageValueError;
    fn try_from(value: MessageAddressee) -> Result<Self, Self::Error> {
        if !is_bulletin_addressee(value.as_str()) {
            return Err(MessageValueError::ExpectedBulletinAddressee);
        }
        Ok(Self(value))
    }
}

impl From<BulletinAddressee> for MessageAddressee {
    fn from(value: BulletinAddressee) -> Self {
        value.0
    }
}

checked_text_traits!(BulletinAddressee, MessageValueError);

/// The answer to a message: `ack` or `rej` and the ID of the message.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MessageControl {
    /// The addressee has received the message with this ID.
    Acknowledgement(MessageId),
    /// The addressee refuses the message with this ID.
    Rejection(MessageId),
}

impl MessageControl {
    /// Read an answer from the text of a message, or return `None` for any other
    /// text. Spaces behind the ID do not matter.
    ///
    /// [`AprsMessage::control`] also checks that the message can be an answer.
    #[must_use]
    pub fn from_text(text: &str) -> Option<Self> {
        let trimmed = text.trim_end_matches(' ');
        trimmed.strip_prefix("ack").map_or_else(
            || {
                trimmed
                    .strip_prefix("rej")
                    .and_then(|id| MessageId::new(id).ok())
                    .map(Self::Rejection)
            },
            |id| MessageId::new(id).ok().map(Self::Acknowledgement),
        )
    }

    /// Return the ID of the message that is answered.
    #[must_use]
    pub const fn message_id(&self) -> &MessageId {
        match self {
            Self::Acknowledgement(id) | Self::Rejection(id) => id,
        }
    }

    /// Return whether it is an acknowledgement.
    #[must_use]
    pub const fn is_ack(&self) -> bool {
        matches!(self, Self::Acknowledgement(_))
    }
}

/// A received message: one to a station, a bulletin, or an acknowledgement.
///
/// To send messages and to acknowledge the received ones, use an
/// [`AprsMessenger`](crate::AprsMessenger).
///
/// ```
/// use aprs::AprsMessage;
///
/// let message = AprsMessage::from_bytes(b":N0CALL-7 :Hello{42")?;
/// assert!(message.is_to(&"N0CALL-7".parse()?));
/// assert_eq!(message.text(), "Hello");
/// assert_eq!(message.message_id().map(ToString::to_string), Some("42".to_owned()));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsMessage {
    addressee: MessageAddressee,
    text: String,
    message_id: Option<MessageId>,
    reply_ack: Option<MessageId>,
}

impl AprsMessage {
    /// Return whom the message is for.
    #[must_use]
    pub const fn addressee(&self) -> &MessageAddressee {
        &self.addressee
    }
    /// Return the text without the ID.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
    /// Return the ID. The sender of a message with one waits for an
    /// acknowledgement.
    #[must_use]
    pub const fn message_id(&self) -> Option<&MessageId> {
        self.message_id.as_ref()
    }
    /// Return the ID of an earlier message that this one acknowledges, besides
    /// being a message itself (APRS 1.2).
    #[must_use]
    pub const fn reply_ack(&self) -> Option<&MessageId> {
        self.reply_ack.as_ref()
    }
    /// Return whether the message is for `station` alone, which a bulletin is
    /// not.
    ///
    /// The SSIDs have to agree. The case of the letters does not matter.
    #[must_use]
    pub fn is_to(&self, station: &Ax25Address) -> bool {
        let addressee = self.addressee.as_str();
        !is_bulletin_addressee(addressee) && addressee.eq_ignore_ascii_case(&station.to_string())
    }
    /// Return the acknowledgement or rejection that the message is, or `None`
    /// for every other message.
    ///
    /// A message with an ID of its own is not one, and neither is a bulletin.
    #[must_use]
    pub fn control(&self) -> Option<MessageControl> {
        let is_plain = self.message_id.is_none() && self.reply_ack.is_none();
        (is_plain && !is_bulletin_addressee(self.addressee.as_str()))
            .then(|| MessageControl::from_text(&self.text))
            .flatten()
    }

    /// Return the query to one station that the message is, or `None` for every
    /// other message.
    ///
    /// APRS gives a query no ID. One with an ID is a query all the same, and its
    /// sender waits for the acknowledgement as well.
    ///
    /// ```
    /// use aprs::{AprsMessage, AprsQuery};
    ///
    /// let message = AprsMessage::from_bytes(b":N0CALL-7 :?APRSP")?;
    /// assert_eq!(message.query(), Some(AprsQuery::Position));
    /// # Ok::<(), aprs::AprsError>(())
    /// ```
    #[must_use]
    pub fn query(&self) -> Option<AprsQuery> {
        if is_bulletin_addressee(self.addressee.as_str()) {
            return None;
        }
        AprsQuery::from_bytes(self.text.as_bytes()).ok()
    }

    /// Read the information of a message: a colon, nine characters of
    /// addressee, a colon and the text.
    ///
    /// The end of a message to a station can be more than text:
    ///
    /// | End | Means |
    /// |---|---|
    /// | `{12` | the ID is `12` |
    /// | `{12}` | the same, and the sender can read the next form (APRS 1.2) |
    /// | `{12}7` | the ID is `12`, and the message acknowledges the one with ID `7` |
    ///
    /// An ID has one to five letters and digits. Any other end stays in the
    /// text, and so does every end of a bulletin.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] without the colons and for an
    /// addressee that is empty or has a space inside or a control character, and
    /// [`AprsError::InvalidTextByte`] for one that is not ASCII.
    pub fn from_bytes(info: &[u8]) -> Result<Self, AprsError> {
        parse_aprs_message(info)
    }
    /// Return whether the message is one to a station, a bulletin, or an
    /// acknowledgement.
    #[must_use]
    pub fn kind(&self) -> MessageKind {
        // The addressee of a bulletin decides whatever the text says: a
        // bulletin with the text `ack123` acknowledges nothing.
        bulletin_kind_from_addressee(self.addressee.as_str()).unwrap_or_else(|| {
            if self.control().is_some() {
                MessageKind::AckRej
            } else {
                MessageKind::Direct
            }
        })
    }
}

/// The kind of bulletin that an addressee stands for, or `None` for a station.
fn bulletin_kind_from_addressee(addr: &str) -> Option<MessageKind> {
    if addr.starts_with("NWS-")
        || addr.starts_with("SKY-")
        || addr.starts_with("CWA-")
        || addr.starts_with("BOM-")
    {
        return Some(MessageKind::NwsBulletin);
    }

    let rest = addr.strip_prefix("BLN")?;
    if rest.len() == 1
        && let Some(byte) = rest.bytes().next()
    {
        if byte.is_ascii_digit() {
            return Some(MessageKind::Bulletin {
                number: BulletinNumber::new(byte - b'0').ok()?,
            });
        }
        if byte.is_ascii_uppercase() {
            return Some(MessageKind::Announcement {
                letter: AnnouncementLetter::new(char::from(byte)).ok()?,
            });
        }
    }
    if (2..=6).contains(&rest.len()) {
        let number = BulletinNumber::new(rest.bytes().next()?.checked_sub(b'0')?).ok()?;
        let group = BulletinGroup::new(rest.get(1..)?).ok()?;
        return Some(MessageKind::GroupBulletin { number, group });
    }
    None
}

pub(crate) fn parse_aprs_message(info: &[u8]) -> Result<AprsMessage, AprsError> {
    let info = without_line_end(info);
    if info.first() != Some(&b':') {
        return Err(AprsError::InvalidFormat);
    }

    let addressee_raw = info.get(1..10).ok_or(AprsError::InvalidFormat)?;
    let addressee = MessageAddressee::new(
        decode_wire_ascii(AprsWireTextField::MessageAddressee, addressee_raw)?
            .trim_end_matches(' '),
    )
    .map_err(|_| AprsError::InvalidFormat)?;

    if info.get(10) != Some(&b':') {
        return Err(AprsError::InvalidFormat);
    }

    let body = free_text(info.get(11..).unwrap_or(&[]));
    // In a bulletin, `{` is an ordinary character (APRS 1.0.1 chapter 14):
    // `AR_ASHLEY,{S9JbA`.
    let parsed = if is_bulletin_addressee(addressee.as_str()) {
        ParsedMessageBody {
            text: &body,
            message_id: None,
            reply_ack: None,
        }
    } else {
        parse_message_trailer(&body)
    };

    Ok(AprsMessage {
        addressee,
        text: parsed.text.to_owned(),
        message_id: parsed.message_id.map(MessageId::new).transpose()?,
        reply_ack: parsed.reply_ack.map(MessageId::new).transpose()?,
    })
}

fn is_bulletin_addressee(addressee: &str) -> bool {
    bulletin_kind_from_addressee(addressee).is_some()
}

#[derive(Debug, Clone, Copy)]
struct ParsedMessageBody<'text> {
    text: &'text str,
    message_id: Option<&'text str>,
    reply_ack: Option<&'text str>,
}

/// Divide a text from the ID and the acknowledgement at its end, whose forms
/// are listed at [`AprsMessage::from_bytes`].
fn parse_message_trailer(body: &str) -> ParsedMessageBody<'_> {
    let plain = ParsedMessageBody {
        text: body,
        message_id: None,
        reply_ack: None,
    };
    let Some(brace_idx) = body.rfind('{') else {
        return plain;
    };
    let Some(after_brace) = body.get(brace_idx + 1..) else {
        return plain;
    };
    let Some(prefix) = body.get(..brace_idx) else {
        return plain;
    };

    if let Some(close_idx) = after_brace.find('}') {
        let mm = after_brace.get(..close_idx).unwrap_or("");
        let aa = after_brace.get(close_idx + 1..).unwrap_or("");
        if (1..=5).contains(&mm.len()) && mm.bytes().all(|b| b.is_ascii_alphanumeric()) {
            if aa.is_empty() {
                return ParsedMessageBody {
                    text: prefix,
                    message_id: Some(mm),
                    reply_ack: None,
                };
            }
            if (1..=5).contains(&aa.len()) && aa.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return ParsedMessageBody {
                    text: prefix,
                    message_id: Some(mm),
                    reply_ack: Some(aa),
                };
            }
        }
    }

    if (1..=5).contains(&after_brace.len())
        && after_brace.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return ParsedMessageBody {
            text: prefix,
            message_id: Some(after_brace),
            reply_ack: None,
        };
    }

    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn parse_message_basic() -> TestResult {
        let info = b":N0CALL   :Hello World{123";
        let msg = parse_aprs_message(info)?;
        assert_eq!(msg.addressee().as_str(), "N0CALL");
        assert_eq!(msg.text, "Hello World");
        assert_eq!(msg.message_id().map(MessageId::as_str), Some("123"));
        Ok(())
    }

    #[test]
    fn parse_message_no_id() -> TestResult {
        let info = b":N0TEST   :Test message";
        let msg = parse_aprs_message(info)?;
        assert_eq!(
            msg.addressee().as_str(),
            "N0TEST",
            "the padding is not part of the name"
        );
        assert_eq!(msg.text, "Test message", "text of the message");
        assert_eq!(msg.message_id, None, "no ID follows the text");
        Ok(())
    }

    #[test]
    fn parse_bulletin_keeps_brace_suffix_as_literal_text() -> TestResult {
        let msg = parse_aprs_message(b":NWS-WARN :AR_ASHLEY,{S9JbA")?;
        assert_eq!(msg.kind(), MessageKind::NwsBulletin);
        assert_eq!(msg.text, "AR_ASHLEY,{S9JbA");
        assert_eq!(msg.message_id, None);
        assert_eq!(msg.reply_ack, None);

        let announcement = parse_aprs_message(b":BLNA     :VERSION {A1")?;
        assert_eq!(
            announcement.kind(),
            MessageKind::Announcement {
                letter: AnnouncementLetter::new('A')?
            }
        );
        assert_eq!(announcement.text, "VERSION {A1");
        assert_eq!(announcement.message_id, None);

        let control_like = parse_aprs_message(b":BLN3     :ack123")?;
        assert_eq!(
            control_like.kind(),
            MessageKind::Bulletin {
                number: BulletinNumber::new(3)?
            },
            "a bulletin addressee takes precedence over ack-like body text"
        );
        Ok(())
    }

    #[test]
    fn parse_message_ack() -> TestResult {
        let info = b":N0CALL   :ack123";
        let msg = parse_aprs_message(info)?;
        assert_eq!(msg.text, "ack123");
        Ok(())
    }

    #[test]
    fn parse_message_too_short() {
        assert!(
            parse_aprs_message(b":SHORT:hi").is_err(),
            "short input rejected",
        );
    }

    #[test]
    fn parse_message_rejects_non_ascii_addressee_without_replacement() -> TestResult {
        let mut info = b":N0CALL   :Hello".to_vec();
        *info
            .get_mut(1)
            .ok_or("static message fixture must contain its first addressee byte")? = 0xFF;

        assert_eq!(
            parse_aprs_message(&info),
            Err(AprsError::InvalidTextByte {
                field: AprsWireTextField::MessageAddressee,
                index: 0,
                byte: 0xFF,
            }),
        );
        Ok(())
    }

    #[test]
    fn parse_message_does_not_misinterpret_brace_in_text() -> TestResult {
        // Six letters are too many for an ID.
        let info = b":N0CALL   :reply {sooner}";
        let msg = parse_aprs_message(info)?;
        assert_eq!(msg.text, "reply {sooner}");
        assert_eq!(msg.message_id, None);
        Ok(())
    }

    #[test]
    fn parse_message_trailing_braced_word_is_advertisement() -> TestResult {
        // Nothing tells this word from an ID.
        let info = b":N0CALL   :reply {soon}";
        let msg = parse_aprs_message(info)?;
        assert_eq!(msg.text, "reply ");
        assert_eq!(msg.message_id().map(MessageId::as_str), Some("soon"));
        assert_eq!(msg.reply_ack, None);
        Ok(())
    }

    #[test]
    fn parse_message_accepts_valid_id_with_text_containing_brace() -> TestResult {
        let info = b":N0CALL   :json {foo}{42";
        let msg = parse_aprs_message(info)?;
        assert_eq!(msg.text, "json {foo}");
        assert_eq!(msg.message_id().map(MessageId::as_str), Some("42"));
        Ok(())
    }

    #[test]
    fn parse_message_reply_ack() -> TestResult {
        let info = b":N0CALL   :Hello back{3}7";
        let msg = parse_aprs_message(info)?;
        assert_eq!(msg.text, "Hello back");
        assert_eq!(msg.message_id().map(MessageId::as_str), Some("3"));
        assert_eq!(msg.reply_ack().map(MessageId::as_str), Some("7"));
        Ok(())
    }

    #[test]
    fn parse_message_plain_id_no_reply_ack() -> TestResult {
        let info = b":N0CALL   :Hello{3";
        let msg = parse_aprs_message(info)?;
        assert_eq!(msg.text, "Hello");
        assert_eq!(msg.message_id().map(MessageId::as_str), Some("3"));
        assert_eq!(msg.reply_ack, None);
        Ok(())
    }

    #[test]
    fn parse_message_reply_ack_advertisement() -> TestResult {
        // The closing brace says that the sender understands an
        // acknowledgement in a reply (APRS 1.2).
        let info = b":N0CALL   :hi{05}";
        let msg = parse_aprs_message(info)?;
        assert_eq!(msg.text, "hi");
        assert_eq!(msg.message_id().map(MessageId::as_str), Some("05"));
        assert_eq!(msg.reply_ack, None);
        Ok(())
    }

    #[test]
    fn parse_message_reply_ack_invalid_trailing_junk_stays_text() -> TestResult {
        // `xx!` is no ID.
        let info = b":N0CALL   :hi{05}xx!";
        let msg = parse_aprs_message(info)?;
        assert_eq!(msg.text, "hi{05}xx!");
        assert_eq!(msg.message_id, None);
        assert_eq!(msg.reply_ack, None);
        Ok(())
    }

    #[test]
    fn message_kind_direct() -> TestResult {
        let msg = AprsMessage::from_bytes(b":N0CALL   :hello")?;
        assert_eq!(msg.kind(), MessageKind::Direct);
        Ok(())
    }

    #[test]
    fn message_kind_numeric_bulletin() -> TestResult {
        let msg = AprsMessage::from_bytes(b":BLN3     :event update")?;
        assert_eq!(
            msg.kind(),
            MessageKind::Bulletin {
                number: BulletinNumber::new(3)?
            }
        );
        Ok(())
    }

    #[test]
    fn message_kind_group_bulletin() -> TestResult {
        let msg = AprsMessage::from_bytes(b":BLN4WX   :weather watch")?;
        assert_eq!(
            msg.kind(),
            MessageKind::GroupBulletin {
                number: BulletinNumber::new(4)?,
                group: BulletinGroup::new("WX")?,
            }
        );
        Ok(())
    }

    #[test]
    fn message_kind_announcement() -> TestResult {
        for letter in 'A'..='Z' {
            let msg = AprsMessage::from_bytes(
                format!(":BLN{letter}     :evening net at 8pm").as_bytes(),
            )?;
            assert_eq!(
                msg.kind(),
                MessageKind::Announcement {
                    letter: AnnouncementLetter::new(letter)?
                },
                "BLN{letter} should classify as Announcement",
            );
        }
        Ok(())
    }

    #[test]
    fn group_bulletin_accepts_five_group_bytes_and_keeps_literal_braces() -> TestResult {
        let msg = AprsMessage::from_bytes(b":BLN4ABCDE:wx watch{A1")?;
        assert_eq!(
            msg.kind(),
            MessageKind::GroupBulletin {
                number: BulletinNumber::new(4)?,
                group: BulletinGroup::new("ABCDE")?,
            },
        );
        assert_eq!(msg.text(), "wx watch{A1");
        assert_eq!(msg.message_id(), None);
        assert_eq!(
            AprsMessage::from_bytes(b":BLNWX    :weather")?.kind(),
            MessageKind::Direct
        );
        assert!(BulletinGroup::new("ABCDEF").is_err());
        assert_eq!(BulletinGroup::new("WX_!")?.as_str(), "WX_!");
        let owned = String::from("WX_!");
        let allocation = owned.as_ptr();
        let group = BulletinGroup::try_from(owned)?;
        assert_eq!(
            group.as_str().as_ptr(),
            allocation,
            "owned conversion copied the group"
        );
        assert!(BulletinGroup::try_from(String::from("ABCDEF")).is_err());
        Ok(())
    }

    #[test]
    fn message_kind_nws_bulletin() -> TestResult {
        let msg = AprsMessage::from_bytes(b":NWS-TOR  :tornado warning")?;
        assert_eq!(msg.kind(), MessageKind::NwsBulletin);
        Ok(())
    }

    #[test]
    fn an_acknowledgement_has_no_id_of_its_own() -> TestResult {
        let id = MessageId::new("42")?;
        for (info, control) in [
            (
                ":N0CALL   :ack42",
                Some(MessageControl::Acknowledgement(id.clone())),
            ),
            (":N0CALL   :rej42", Some(MessageControl::Rejection(id))),
            (":N0CALL   :ack42{99", None),
            (":N0CALL   :ack42{99}1", None),
            (":N0CALL   :acknowledged", None),
        ] {
            let message = AprsMessage::from_bytes(info.as_bytes())?;
            let kind = if control.is_some() {
                MessageKind::AckRej
            } else {
                MessageKind::Direct
            };
            assert_eq!(message.kind(), kind, "{info}");
            assert_eq!(message.control(), control, "{info}");
        }
        assert_eq!(
            AprsMessage::from_bytes(b":BLN1     :ack42")?.control(),
            None,
            "a bulletin acknowledges nothing"
        );
        Ok(())
    }

    #[test]
    fn a_query_to_a_station_is_the_text_of_a_message() -> TestResult {
        for (info, query) in [
            (
                ":W1AW     :?APRSHN0CALL   ",
                Some(AprsQuery::Heard("N0CALL".parse()?)),
            ),
            (":W1AW     :?APRSP\r", Some(AprsQuery::Position)),
            (":W1AW     :?PING?{12", Some(AprsQuery::Ping)),
            (":W1AW     :APRSP", None),
            (":W1AW     :Is it you?", None),
            (":BLN1     :?APRSP", None),
        ] {
            let message = AprsMessage::from_bytes(info.as_bytes())?;
            assert_eq!(message.query(), query, "{}", info.escape_debug());
        }
        Ok(())
    }

    #[test]
    fn a_message_is_to_its_addressee_alone() -> TestResult {
        let station = Ax25Address::new("N0CALL", 7)?;
        for (info, expected) in [
            (":N0CALL-7 :text{1", true),
            (":n0call-7 :ack1", true),
            (":N0CALL   :text", false),
            (":N0CALL-70:text", false),
        ] {
            let message = AprsMessage::from_bytes(info.as_bytes())?;
            assert_eq!(message.is_to(&station), expected, "{info}");
        }
        let bulletin = AprsMessage::from_bytes(b":BLN1     :text")?;
        assert!(
            !bulletin.is_to(&Ax25Address::new("BLN1", 0)?),
            "a bulletin is for every station"
        );
        Ok(())
    }

    #[test]
    fn an_addressee_is_that_of_a_station_or_of_a_bulletin() {
        assert_eq!(
            DirectMessageAddressee::new("BLN4ABCDE"),
            Err(MessageValueError::ExpectedDirectAddressee)
        );
        assert_eq!(
            BulletinAddressee::new("N0CALL"),
            Err(MessageValueError::ExpectedBulletinAddressee)
        );
        assert!(BulletinNumber::new(10).is_err());
        assert!(AnnouncementLetter::new('a').is_err());
        assert!(AnnouncementLetter::new('É').is_err());
    }

    #[test]
    fn a_received_text_can_be_longer_than_one_to_send() -> TestResult {
        let text = "x".repeat(200);
        for (addressee, end, id) in [
            ("N0CALL", "{12345", Some("12345")),
            ("BLN1", "", None),
            ("NWS-WARN", "", None),
        ] {
            let info = format!(":{addressee:<9}:{text}{end}");
            let message = AprsMessage::from_bytes(info.as_bytes())?;
            assert_eq!(message.text(), text, "{info}");
            assert_eq!(message.message_id().map(MessageId::as_str), id, "{info}");
        }
        Ok(())
    }

    #[test]
    fn classify_ack_rej_ack_numeric() -> TestResult {
        for id in ["42", "1", "12345", "ABC"] {
            let control =
                MessageControl::from_text(&format!("ack{id}")).ok_or("ack not recognized")?;
            assert!(control.is_ack());
            assert_eq!(control.message_id().as_str(), id);
        }
        Ok(())
    }

    #[test]
    fn classify_ack_rej_rej() -> TestResult {
        for id in ["42", "1"] {
            let control =
                MessageControl::from_text(&format!("rej{id}")).ok_or("rej not recognized")?;
            assert!(!control.is_ack());
            assert_eq!(control.message_id().as_str(), id);
        }
        Ok(())
    }

    #[test]
    fn classify_ack_rej_rejects_non_control() {
        assert_eq!(MessageControl::from_text("acknowledge receipt"), None);
        assert_eq!(MessageControl::from_text("rejection letter"), None);
        assert_eq!(MessageControl::from_text("ack with space"), None);
    }

    #[test]
    fn classify_ack_rej_rejects_overlong_id() {
        assert_eq!(MessageControl::from_text("ack123456"), None);
    }

    #[test]
    fn classify_ack_rej_rejects_empty_id() {
        assert_eq!(MessageControl::from_text("ack"), None);
        assert_eq!(MessageControl::from_text("rej"), None);
    }

    #[test]
    fn classify_ack_rej_rejects_non_alnum() {
        assert_eq!(MessageControl::from_text("ack-12"), None);
        assert_eq!(MessageControl::from_text("ack 42"), None);
    }

    #[test]
    fn classify_ack_rej_strips_trailing_whitespace() -> TestResult {
        assert_eq!(
            MessageControl::from_text("ack42  "),
            Some(MessageControl::Acknowledgement(MessageId::new("42")?))
        );
        Ok(())
    }
}
