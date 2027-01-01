//! Objects and items (APRS 1.2, chapter 11).

use crate::error::AprsError;
use crate::frequency::FrequencyInfo;
use crate::packet::AprsReportTimestamp;
use crate::position::AprsPosition;
use crate::text::{ItemName, ObjectName, decode_wire_ascii, without_line_end};

/// A received object report, information that begins with `;`.
///
/// An object can be something without a radio of its own, for example a
/// hurricane, a runner or the place of an event. To send one, use an
/// [`ObjectReport`](crate::ObjectReport).
///
/// ```
/// use aprs::AprsObject;
///
/// let object = AprsObject::from_bytes(b";EVENT    *092345z4903.50N/07201.75W-Start")?;
/// assert_eq!(object.name.as_str(), "EVENT");
/// assert!(object.state.is_live());
/// assert_eq!(object.report.comment(), "Start");
/// # Ok::<(), aprs::AprsError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsObject {
    /// The name, without the spaces that fill it up to nine characters.
    pub name: ObjectName,
    /// Whether the object is there or withdrawn.
    pub state: ReportState,
    /// The time of the observation.
    pub timestamp: AprsReportTimestamp,
    /// Where the object is, its symbol and comment.
    pub report: AprsPosition,
}

/// Whether an object or item is there or withdrawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReportState {
    /// It is there.
    Live,
    /// Its sender withdraws it, so that maps no longer show it.
    Killed,
}

impl ReportState {
    /// Return whether the object or item is there.
    #[must_use]
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }
}

impl AprsObject {
    /// Read the information of an object report, from its `;`.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] without a `;`, a whole name and a
    /// `*` or `_` behind it, [`AprsError::InvalidObjectName`],
    /// [`AprsError::InvalidTimestamp`], [`AprsError::InvalidTextByte`], or an
    /// error of the position as [`AprsPosition::from_bytes`] has them.
    pub fn from_bytes(info: &[u8]) -> Result<Self, AprsError> {
        parse_aprs_object(info)
    }
    /// Return the frequency that the name or the comment announces.
    ///
    /// If both have one, the object transmits on that in its name and listens on
    /// the other.
    ///
    /// ```
    /// use aprs::AprsObject;
    ///
    /// let object = AprsObject::from_bytes(b";146.94-W1*111111z4903.50N/07201.75WrT107 R25m Net")?;
    /// let info = object.frequency().ok_or("no frequency")?;
    /// assert_eq!(info.frequency.kilohertz(), 146_940);
    /// assert_eq!(info.to_string(), "146.940MHz T107 R25m");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn frequency(&self) -> Option<FrequencyInfo> {
        FrequencyInfo::from_report(self.name.as_str(), &self.report)
    }
}

/// A received item report, information that begins with `)`.
///
/// An item is like an [object](AprsObject) without a time. To send one, use an
/// [`ItemReport`](crate::ItemReport).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsItem {
    /// The name.
    pub name: ItemName,
    /// Whether the item is there or withdrawn.
    pub state: ReportState,
    /// Where the item is, its symbol and comment.
    pub report: AprsPosition,
}

impl AprsItem {
    /// Read the information of an item report, from its `)`.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] without a `)`, a name of three to
    /// nine printable characters and a `!` or `_` behind it, or an error of the
    /// position as [`AprsPosition::from_bytes`] has them.
    pub fn from_bytes(info: &[u8]) -> Result<Self, AprsError> {
        parse_aprs_item(info)
    }
    /// Return the frequency that the name or the comment announces, as
    /// [`AprsObject::frequency`] does.
    #[must_use]
    pub fn frequency(&self) -> Option<FrequencyInfo> {
        FrequencyInfo::from_report(self.name.as_str(), &self.report)
    }
}

/// Read an object report, `;NAME     *DDHHMMz` and a position.
pub(crate) fn parse_aprs_object(info: &[u8]) -> Result<AprsObject, AprsError> {
    let info = without_line_end(info);
    if info.first() != Some(&b';') {
        return Err(AprsError::InvalidFormat);
    }
    let name_bytes = info.get(1..10).ok_or(AprsError::InvalidFormat)?;
    let flag = *info.get(10).ok_or(AprsError::InvalidFormat)?;
    let state = match flag {
        b'*' => ReportState::Live,
        b'_' => ReportState::Killed,
        _ => return Err(AprsError::InvalidFormat),
    };

    let name_wire = decode_wire_ascii(crate::AprsWireTextField::ObjectName, name_bytes)?;
    let name =
        ObjectName::new(name_wire.trim_end_matches(' ')).map_err(AprsError::InvalidObjectName)?;

    let pos_body = info.get(11..).ok_or(AprsError::InvalidFormat)?;
    let ts_bytes = pos_body.get(..7).ok_or(AprsError::InvalidFormat)?;
    let timestamp =
        decode_wire_ascii(crate::AprsWireTextField::ObjectTimestamp, ts_bytes)?.parse()?;
    let pos_data = pos_body.get(7..).ok_or(AprsError::InvalidFormat)?;

    Ok(AprsObject {
        name,
        state,
        timestamp,
        report: AprsPosition::from_body(pos_data)?,
    })
}

/// Read an item report, `)NAME!` or `)NAME_` and a position. The name has 3 to
/// 9 characters.
pub(crate) fn parse_aprs_item(info: &[u8]) -> Result<AprsItem, AprsError> {
    let body = without_line_end(info)
        .strip_prefix(b")")
        .ok_or(AprsError::InvalidFormat)?;

    let search_len = std::cmp::min(body.len(), ItemName::MAX_LEN + 1);
    let search = body.get(..search_len).ok_or(AprsError::InvalidFormat)?;
    let terminator_pos = search
        .iter()
        .position(|&b| b == b'!' || b == b'_')
        .ok_or(AprsError::InvalidFormat)?;

    if terminator_pos < 3 {
        return Err(AprsError::InvalidFormat);
    }

    let term_byte = *body.get(terminator_pos).ok_or(AprsError::InvalidFormat)?;
    let state = if term_byte == b'!' {
        ReportState::Live
    } else {
        ReportState::Killed
    };
    let name_bytes = body.get(..terminator_pos).ok_or(AprsError::InvalidFormat)?;
    if name_bytes.iter().any(|&b| !(0x20..=0x7E).contains(&b)) {
        return Err(AprsError::InvalidFormat);
    }
    let name =
        ItemName::new(std::str::from_utf8(name_bytes).map_err(|_| AprsError::InvalidFormat)?)
            .map_err(|_| AprsError::InvalidFormat)?;
    let pos_data = body
        .get(terminator_pos + 1..)
        .ok_or(AprsError::InvalidFormat)?;

    Ok(AprsItem {
        name,
        state,
        report: AprsPosition::from_body(pos_data)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn parse_object_live() -> TestResult {
        let info = b";TORNADO  *092345z4903.50N/07201.75W-Tornado warning";
        let obj = parse_aprs_object(info)?;
        assert_eq!(
            obj.name.as_str(),
            "TORNADO",
            "the padding is not part of the name"
        );
        assert!(obj.state.is_live(), "an asterisk means live");
        assert_eq!(obj.timestamp.to_string(), "092345z", "time of the object");
        assert_eq!(
            obj.report.position().to_string(),
            "49.058333, -72.029167",
            "position of the object"
        );
        assert_eq!(
            obj.report.comment(),
            "Tornado warning",
            "comment of the object"
        );
        Ok(())
    }

    #[test]
    fn parse_object_killed() -> TestResult {
        let info = b";MARATHON _092345z4903.50N/07201.75W-Event over";
        let obj = parse_aprs_object(info)?;
        assert_eq!(obj.name.as_str(), "MARATHON");
        assert!(!obj.state.is_live(), "an underscore means killed");
        Ok(())
    }

    #[test]
    fn parse_object_rejects_bad_live_flag() {
        let info = b";TORNADO  X092345z4903.50N/07201.75W-";
        assert!(parse_aprs_object(info).is_err(), "bad flag must error");
    }

    #[test]
    fn parse_object_rejects_malformed_report_timestamp() {
        let info = b";TORNADO  *092345X4903.50N/07201.75W-";

        assert_eq!(
            parse_aprs_object(info),
            Err(AprsError::InvalidTimestamp(
                crate::TimestampError::UnknownSuffix,
            )),
        );
    }

    #[test]
    fn parse_object_rejects_eight_byte_weather_timestamp() {
        let info = b";TORNADO  *010112344903.50N/07201.75W-";

        assert!(
            matches!(parse_aprs_object(info), Err(AprsError::InvalidTimestamp(_))),
            "object accepted the positionless-weather MMDDHHMM timestamp",
        );
    }

    #[test]
    fn parse_object_rejects_non_ascii_name_without_replacement() -> TestResult {
        let mut info = b";TORNADO  *092345z4903.50N/07201.75W-".to_vec();
        *info
            .get_mut(1)
            .ok_or("static object fixture must contain its first name byte")? = 0xFF;

        assert_eq!(
            parse_aprs_object(&info),
            Err(AprsError::InvalidTextByte {
                field: crate::AprsWireTextField::ObjectName,
                index: 0,
                byte: 0xFF,
            }),
        );
        Ok(())
    }

    #[test]
    fn parse_item_live() -> TestResult {
        let info = b")AID#2!4903.50N/07201.75W-First aid";
        let item = parse_aprs_item(info)?;
        assert_eq!(item.name.as_str(), "AID#2");
        assert!(item.state.is_live(), "an exclamation mark means live");
        assert_eq!(
            item.report.position().to_string(),
            "49.058333, -72.029167",
            "position of the item"
        );
        assert_eq!(item.report.comment(), "First aid", "comment of the item");
        Ok(())
    }

    #[test]
    fn parse_item_killed() -> TestResult {
        let info = b")AID#2_4903.50N/07201.75W-Closed";
        let item = parse_aprs_item(info)?;
        assert!(!item.state.is_live(), "an underscore means killed");
        Ok(())
    }

    #[test]
    fn parse_item_short_name_rejected() {
        let info = b")AB!4903.50N/07201.75W-";
        assert!(
            matches!(parse_aprs_item(info), Err(AprsError::InvalidFormat)),
            "short name must be rejected",
        );
    }

    #[test]
    fn item_name_boundaries_include_the_terminal_delimiter() -> TestResult {
        for length in [3, 8, 9, 10] {
            for live in [true, false] {
                let name = "A".repeat(length);
                let delimiter = if live { '!' } else { '_' };
                let wire = format!("){name}{delimiter}4903.50N/07201.75W-");
                let parsed = parse_aprs_item(wire.as_bytes());
                if length <= ItemName::MAX_LEN {
                    let item = parsed?;
                    assert_eq!(item.name.as_str(), name);
                    assert_eq!(item.state.is_live(), live, "{wire}");
                } else {
                    assert!(parsed.is_err(), "ten-byte item name accepted");
                }
            }
        }
        Ok(())
    }
}
