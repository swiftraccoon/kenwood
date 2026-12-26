// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Times and web addresses as the window shows them.

/// A time that has passed: `now` below five seconds, `M:SS` below an hour, then
/// `Hh MMm`.
pub(crate) fn relative_time(secs: u64) -> String {
    if secs < 5 {
        "now".to_owned()
    } else if secs < 3600 {
        format!("{}:{:02}", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

/// The length of a transmission, `M:SS`.
pub(crate) fn elapsed_mmss(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Date and time, `YYYYMMDD HH:MM:SS`, at this distance from UTC.
pub(crate) fn fmt_datetime(ts: time::OffsetDateTime, offset: time::UtcOffset) -> String {
    ts.to_offset(offset)
        .format(time::macros::format_description!(
            "[year][month][day] [hour]:[minute]:[second]"
        ))
        .unwrap_or_default()
}

/// The time, `HH:MM:SS`, at this distance from UTC.
pub(crate) fn fmt_time_hms(ts: time::OffsetDateTime, offset: time::UtcOffset) -> String {
    ts.to_offset(offset)
        .format(time::macros::format_description!(
            "[hour]:[minute]:[second]"
        ))
        .unwrap_or_default()
}

/// The page of a station at QRZ.com, which knows callsigns without what follows
/// a space or a `/`.
pub(crate) fn qrz_url(callsign: &str) -> String {
    let base: String = callsign
        .trim()
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '/')
        .collect();
    format!("https://www.qrz.com/db/{}", base.to_uppercase())
}

/// Seconds since `ts`, or zero if the clock was set back meanwhile.
pub(crate) fn secs_since(ts: time::OffsetDateTime) -> u64 {
    let secs = (time::OffsetDateTime::now_utc() - ts).whole_seconds();
    u64::try_from(secs.max(0)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_has_minutes_and_seconds() {
        assert_eq!(elapsed_mmss(7), "0:07");
        assert_eq!(elapsed_mmss(65), "1:05");
    }

    #[test]
    fn date_and_time_follow_the_clock() -> Result<(), Box<dyn std::error::Error>> {
        let ts = time::OffsetDateTime::from_unix_timestamp(0)?;
        assert_eq!(fmt_datetime(ts, time::UtcOffset::UTC), "19700101 00:00:00");
        let minus_five = time::UtcOffset::from_hms(-5, 0, 0)?;
        assert_eq!(
            fmt_datetime(ts, minus_five),
            "19691231 19:00:00",
            "five hours behind UTC"
        );
        let ts = time::OffsetDateTime::from_unix_timestamp(1_782_899_696)?;
        assert_eq!(fmt_datetime(ts, time::UtcOffset::UTC), "20260701 09:54:56");
        Ok(())
    }

    #[test]
    fn the_page_of_a_station_has_its_bare_callsign() {
        for (station, url) in [
            ("w1aw", "https://www.qrz.com/db/W1AW"),
            ("W1AW /D75", "https://www.qrz.com/db/W1AW"),
            ("N0CALL/P", "https://www.qrz.com/db/N0CALL"),
            ("  N0CALL  ", "https://www.qrz.com/db/N0CALL"),
        ] {
            assert_eq!(qrz_url(station), url, "{station:?}");
        }
    }

    #[test]
    fn the_time_follows_the_clock() -> Result<(), Box<dyn std::error::Error>> {
        let ts = time::OffsetDateTime::from_unix_timestamp(0)?;
        let plus_two = time::UtcOffset::from_hms(2, 0, 0)?;
        assert_eq!(fmt_time_hms(ts, plus_two), "02:00:00");
        Ok(())
    }

    #[test]
    fn a_time_that_has_passed_is_short() {
        assert_eq!(relative_time(0), "now");
        assert_eq!(relative_time(4), "now");
        assert_eq!(relative_time(12), "0:12");
        assert_eq!(relative_time(160), "2:40");
        assert_eq!(relative_time(3599), "59:59");
        assert_eq!(relative_time(3600), "1h 00m");
        assert_eq!(relative_time(4500), "1h 15m");
    }
}
