//! Status reports (APRS 1.0.1 chapter 16).

use std::fmt;

use crate::error::AprsError;
use crate::frequency::FrequencyInfo;
use crate::packet::{AprsReportTimestamp, AprsReportTimestampFormat, MaidenheadGrid};
use crate::text::{free_text, without_line_end};
use crate::{AprsSymbol, SymbolTable};

/// The time of a status: day, hour and minute in UTC, `DDHHMMz`. The other
/// forms of an [`AprsReportTimestamp`] are not allowed there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AprsStatusTimestamp(AprsReportTimestamp);

impl AprsStatusTimestamp {
    /// Make a time.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidTimestamp`] unless `day` is 1 to 31, `hour`
    /// 0 to 23 and `minute` 0 to 59.
    pub fn day_hour_minute_utc(day: u8, hour: u8, minute: u8) -> Result<Self, AprsError> {
        AprsReportTimestamp::day_hour_minute_utc(day, hour, minute).map(Self)
    }
}

/// Writes the seven characters.
impl fmt::Display for AprsStatusTimestamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Reads the seven characters `DDHHMMz`.
///
/// # Errors
///
/// Returns [`AprsError::InvalidTimestamp`] with what is wrong.
impl core::str::FromStr for AprsStatusTimestamp {
    type Err = AprsError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse::<AprsReportTimestamp>()?.try_into()
    }
}

impl From<AprsStatusTimestamp> for AprsReportTimestamp {
    fn from(timestamp: AprsStatusTimestamp) -> Self {
        timestamp.0
    }
}

impl TryFrom<AprsReportTimestamp> for AprsStatusTimestamp {
    type Error = AprsError;

    fn try_from(timestamp: AprsReportTimestamp) -> Result<Self, Self::Error> {
        if timestamp.format() == AprsReportTimestampFormat::DayHourMinuteUtc {
            Ok(Self(timestamp))
        } else {
            Err(AprsError::InvalidTimestamp(
                crate::TimestampError::StatusFormat,
            ))
        }
    }
}

/// A received status: a text, with a time or a place in front of it.
///
/// To send one, use [`AprsFrameHeader::status`].
///
/// | Information | Time | Place | Text |
/// |---|---|---|---|
/// | `>Monitoring` | | | `Monitoring` |
/// | `>092345zNet at 20:00` | day 9, 23:45 UTC | | `Net at 20:00` |
/// | `>IO91SX/G Hill` | | `IO91SX`, symbol `/G` | `Hill` |
///
/// The direction of an antenna and its power, `^` and two characters at the
/// end, stay in the text.
///
/// [`AprsFrameHeader::status`]: crate::AprsFrameHeader::status
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsStatus {
    text: String,
    timestamp: Option<AprsStatusTimestamp>,
    grid_locator: Option<MaidenheadGrid>,
    symbol: Option<AprsSymbol>,
}

impl AprsStatus {
    /// Return the text behind the time or place.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
    /// Return the time.
    #[must_use]
    pub const fn timestamp(&self) -> Option<AprsStatusTimestamp> {
        self.timestamp
    }
    /// Return the place.
    #[must_use]
    pub const fn grid_locator(&self) -> Option<&MaidenheadGrid> {
        self.grid_locator.as_ref()
    }
    /// Return the symbol behind the place.
    #[must_use]
    pub const fn symbol(&self) -> Option<AprsSymbol> {
        self.symbol
    }
    /// Return the frequency that the text announces.
    #[must_use]
    pub fn frequency(&self) -> Option<FrequencyInfo> {
        FrequencyInfo::from_text(&self.text)
    }
    /// Read the information of a status, which begins with `>`. Spaces behind
    /// the text are left out.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] without the `>`.
    pub fn from_bytes(info: &[u8]) -> Result<Self, AprsError> {
        parse_aprs_status(info)
    }
}

pub(crate) fn parse_aprs_status(info: &[u8]) -> Result<AprsStatus, AprsError> {
    let body = without_line_end(info)
        .strip_prefix(b">")
        .ok_or(AprsError::InvalidFormat)?;
    let body = free_text(body);

    // Only this form is a time here (APRS 1.0.1 p.80). The start of
    // `120000hrs since reset` is text.
    if let Some((time, text)) = body.split_at_checked(7)
        && let Ok(timestamp) = time.parse()
    {
        return Ok(AprsStatus {
            text: text.trim_end().to_owned(),
            timestamp: Some(timestamp),
            grid_locator: None,
            symbol: None,
        });
    }
    if let Some((grid_locator, symbol, text)) = read_place(&body) {
        return Ok(AprsStatus {
            text: text.trim().to_owned(),
            timestamp: None,
            grid_locator: Some(grid_locator),
            symbol: Some(symbol),
        });
    }
    Ok(AprsStatus {
        text: body.trim_end().to_owned(),
        timestamp: None,
        grid_locator: None,
        symbol: None,
    })
}

/// Read the place at the start of a status, its symbol, and the text behind
/// them, which is empty or begins with a space (APRS 1.0.1 p.81).
///
/// Six characters that are a locator are never read as one of four and the
/// symbol `WX` or `SE`.
fn read_place(status: &str) -> Option<(MaidenheadGrid, AprsSymbol, &str)> {
    let (grid_locator, rest) = [6, 4].into_iter().find_map(|length| {
        let (grid_locator, rest) = status.split_at_checked(length)?;
        Some((MaidenheadGrid::new(grid_locator).ok()?, rest))
    })?;
    let &[table, code, ..] = rest.as_bytes() else {
        return None;
    };
    let symbol = AprsSymbol::new(SymbolTable::try_from(table).ok()?, code).ok()?;
    let text = rest.get(2..)?;
    (text.is_empty() || text.starts_with(' ')).then_some((grid_locator, symbol, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn parse_status_basic() -> TestResult {
        let info = b">Operating on 144.390";
        let status = parse_aprs_status(info)?;
        assert_eq!(status.text, "Operating on 144.390");
        assert_eq!(status.timestamp, None);
        assert_eq!(status.grid_locator, None);
        assert_eq!(status.symbol, None);
        Ok(())
    }

    #[test]
    fn parse_status_empty() -> TestResult {
        let info = b">";
        let status = parse_aprs_status(info)?;
        assert_eq!(status.text, "");
        Ok(())
    }

    #[test]
    fn parse_status_with_dhm_zulu_timestamp() -> TestResult {
        let info = b">092345zOn the air";
        let status = parse_aprs_status(info)?;
        assert_eq!(
            status.timestamp,
            Some(AprsStatusTimestamp::day_hour_minute_utc(9, 23, 45)?),
        );
        assert_eq!(status.text, "On the air");
        Ok(())
    }

    #[test]
    fn parse_status_rejects_hms_timestamp() -> TestResult {
        // A status has only the form that ends in `z` (APRS 1.0.1 p.80).
        let info = b">234517hLate-night net";
        let status = parse_aprs_status(info)?;
        assert_eq!(status.timestamp, None);
        assert_eq!(status.text, "234517hLate-night net");
        Ok(())
    }

    #[test]
    fn parse_status_rejects_dhm_local_timestamp() -> TestResult {
        let info = b">110000/Local time status";
        let status = parse_aprs_status(info)?;
        assert_eq!(status.timestamp, None);
        assert_eq!(status.text, "110000/Local time status");
        Ok(())
    }

    #[test]
    fn parse_status_hms_lookalike_freetext_not_truncated() -> TestResult {
        let info = b">120000hrs since reset";
        let status = parse_aprs_status(info)?;
        assert_eq!(status.timestamp, None);
        assert_eq!(status.text, "120000hrs since reset");
        Ok(())
    }

    #[test]
    fn parse_status_dhm_zulu_still_stripped() -> TestResult {
        let info = b">092345zReal status";
        let status = parse_aprs_status(info)?;
        assert_eq!(
            status.timestamp,
            Some(AprsStatusTimestamp::day_hour_minute_utc(9, 23, 45)?),
        );
        assert_eq!(status.text, "Real status");
        Ok(())
    }

    #[test]
    fn status_timestamp_round_trips_dhm_utc() -> TestResult {
        let timestamp = AprsStatusTimestamp::day_hour_minute_utc(9, 23, 45)?;

        assert_eq!(timestamp.to_string(), "092345z");
        assert_eq!("092345z".parse::<AprsStatusTimestamp>()?, timestamp);
        assert_eq!(
            AprsReportTimestamp::from(timestamp),
            AprsReportTimestamp::day_hour_minute_utc(9, 23, 45)?,
        );
        Ok(())
    }

    #[test]
    fn status_timestamp_rejects_other_report_formats() -> TestResult {
        let local = AprsReportTimestamp::day_hour_minute_local(11, 0, 0)?;
        let hms = AprsReportTimestamp::hour_minute_second_utc(23, 45, 17)?;

        assert!(AprsStatusTimestamp::try_from(local).is_err());
        assert!(AprsStatusTimestamp::try_from(hms).is_err());
        assert!("110000/".parse::<AprsStatusTimestamp>().is_err());
        assert!("234517h".parse::<AprsStatusTimestamp>().is_err());
        assert!("01011234".parse::<AprsStatusTimestamp>().is_err());
        Ok(())
    }

    #[test]
    fn status_timestamp_rejects_malformed_and_out_of_range_values() {
        assert!("092345X".parse::<AprsStatusTimestamp>().is_err());
        assert!("09A345z".parse::<AprsStatusTimestamp>().is_err());
        assert!(AprsStatusTimestamp::day_hour_minute_utc(0, 0, 0).is_err());
        assert!(AprsStatusTimestamp::day_hour_minute_utc(9, 24, 0).is_err());
        assert!(AprsStatusTimestamp::day_hour_minute_utc(9, 23, 60).is_err());
    }

    #[test]
    fn a_status_can_begin_with_a_place_and_its_symbol() -> TestResult {
        for (info, place, [table, code], text) in [
            // The examples of APRS 1.0.1 p.82.
            (b">IO91SX/G".as_slice(), "IO91SX", *b"/G", ""),
            (b">IO91/G", "IO91", *b"/G", ""),
            (b">IO91SX/- My house", "IO91SX", *b"/-", "My house"),
            (b">IO91SX/- ^B7", "IO91SX", *b"/-", "^B7"),
            // The other table, a character on top of a symbol, small letters.
            (b">IO91SX\\- My house", "IO91SX", *b"\\-", "My house"),
            (b">IO91SX3> Truck 3", "IO91SX", *b"3>", "Truck 3"),
            (b">IO91S# Hill", "IO91", *b"S#", "Hill"),
            (b">io91sx/G", "io91sx", *b"/G", ""),
        ] {
            let status = parse_aprs_status(info)?;
            assert_eq!(
                status.grid_locator().map(MaidenheadGrid::as_str),
                Some(place),
                "{status:?}"
            );
            let symbol = AprsSymbol::new(SymbolTable::try_from(table)?, code)?;
            assert_eq!(status.symbol(), Some(symbol), "{status:?}");
            assert_eq!(status.text(), text, "{status:?}");
        }
        Ok(())
    }

    #[test]
    fn a_place_without_a_symbol_is_text() -> TestResult {
        for text in [
            // The first two letters of a locator are A to R.
            "ZZZZZZ/G suspicious",
            "IO91SX",
            "IO91SX is the grid",
            // Not `IO91` with the symbol `WX`.
            "IO91WX station",
            "IO91SX/Go",
            "IO91/",
            "IO91SX/\u{fffd}",
        ] {
            let status = parse_aprs_status(format!(">{text}").as_bytes())?;
            assert_eq!(status.grid_locator(), None, "{status:?}");
            assert_eq!(status.symbol(), None, "{status:?}");
            assert_eq!(status.text(), text, "{status:?}");
        }
        Ok(())
    }

    #[test]
    fn parse_status_timestamp_takes_precedence_over_grid() -> TestResult {
        let info = b">092345zIO91SX is the grid";
        let status = parse_aprs_status(info)?;
        assert!(status.timestamp.is_some());
        assert_eq!(status.text, "IO91SX is the grid");
        Ok(())
    }
}
