//! Waypoints as the TM-D750 and other devices send them.

use nmea_codec::{NmeaError, Sentence, Waypoint};
use proptest as _;
use thiserror as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn waypoint(line: &str) -> Result<Waypoint, Box<dyn std::error::Error>> {
    match Sentence::parse(line)? {
        Sentence::Waypoint(waypoint) => Ok(waypoint),
        other => Err(format!("no waypoint: {other:?}").into()),
    }
}

/// `body` in its frame, with the checksum that the radio gives it.
fn framed(body: &str) -> String {
    let covered = body.split('*').next().unwrap_or_default();
    let checksum = covered.bytes().fold(0, |sum, byte| sum ^ byte);
    format!("${body}*{checksum:02X}")
}

#[test]
fn each_format_tells_what_it_holds() -> TestResult {
    let nmea = waypoint("$GPWPL,3903.50,N,07201.75,W,CALL-7*4B")?;
    let magellan = waypoint("$PMGNWPL,3903.50,N,07201.75,W,000376,M,CALL-7,,,*2B")?;
    let kenwood =
        waypoint("$PKWDWPL,050004,A,3903.50,N,07201.75,W,36,88,010126,000376,CALL-7,/>*2A")?;
    for received in [&nmea, &magellan, &kenwood] {
        assert_eq!(received.name(), "CALL-7");
        assert_eq!(received.position().to_string(), "39.058333, -72.029167");
    }
    assert_eq!(nmea.altitude_meters(), None);
    assert_eq!(magellan.altitude_meters(), Some(376.0));
    assert_eq!(magellan.symbol(), None);
    assert_eq!(kenwood.altitude_meters(), Some(376.0));
    assert_eq!(kenwood.speed_knots(), Some(36.0));
    assert_eq!(kenwood.course_degrees(), Some(88.0));
    assert_eq!(kenwood.symbol(), Some(('/', '>')));
    assert_eq!(kenwood.time().ok_or("a time")?.to_string(), "05:00:04");
    assert_eq!(kenwood.date().ok_or("a date")?.to_string(), "2026-01-01");
    Ok(())
}

#[test]
fn what_a_packet_lacks_is_absent() -> TestResult {
    let magellan = waypoint("$PMGNWPL,3903.50,N,07201.75,W,,CALL-7,,,*48")?;
    assert_eq!(
        (magellan.name(), magellan.altitude_meters()),
        ("CALL-7", None)
    );
    let kenwood = waypoint(&framed(
        "PKWDWPL,050004,V,3903.50,S,07201.75,E,,,010126,,CALL-7,/-",
    ))?;
    assert_eq!(kenwood.position().to_string(), "-39.058333, 72.029167");
    assert_eq!(kenwood.altitude_meters(), None);
    assert_eq!(kenwood.speed_knots(), None);
    assert_eq!(kenwood.course_degrees(), None);
    Ok(())
}

#[test]
fn separators_in_a_name_or_a_symbol_belong_to_it() -> TestResult {
    for (line, name, symbol) in [
        ("$GPWPL,3903.50,N,07201.75,W,test,5   *7C", "test,5", None),
        ("$GPWPL,3903.50,N,07201.75,W,te*t6    *42", "te*t6", None),
        (
            "$PMGNWPL,3903.50,N,07201.75,W,,test,5   ,,,*7F",
            "test,5",
            None,
        ),
        (
            "$PMGNWPL,3903.50,N,07201.75,W,,te*t6    ,,,*6D",
            "te*t6",
            None,
        ),
        (
            "$PKWDWPL,050004,V,3903.50,N,07201.75,W,,,010126,,test,5   ,/>*0D",
            "test,5",
            Some(('/', '>')),
        ),
        (
            "$PKWDWPL,050004,V,3903.50,N,07201.75,W,,,010126,,N0CALL-12,/,*62",
            "N0CALL-12",
            Some(('/', ',')),
        ),
        (
            "$PKWDWPL,050004,V,3903.50,N,07201.75,W,,,010126,,N0CALL-12,/**4E",
            "N0CALL-12",
            Some(('/', '*')),
        ),
    ] {
        let received = waypoint(line)?;
        assert_eq!(
            (received.name(), received.symbol()),
            (name, symbol),
            "{line}"
        );
    }
    Ok(())
}

#[test]
fn altitudes_below_the_sea_are_read_as_the_radio_writes_them() -> TestResult {
    for (written, meters) in [
        ("030480", 30_480.0),
        ("000000", 0.0),
        ("00000-", -3.0),
        ("0000-0", -30.0),
        ("000/00", -100.0),
        ("000,00", -400.0),
        ("000*00", -600.0),
        ("00-0,(", -3_048.0),
    ] {
        let kenwood = waypoint(&framed(&format!(
            "PKWDWPL,050007,V,3903.50,N,07201.75,W,,,010126,{written},ALL-12,/>"
        )))?;
        let magellan = waypoint(&framed(&format!(
            "PMGNWPL,3903.50,N,07201.75,W,{written},M,N0CALL-12,,,"
        )))?;
        assert_eq!(kenwood.altitude_meters(), Some(meters), "{written}");
        assert_eq!(kenwood.name(), "ALL-12", "{written}");
        assert_eq!(magellan.altitude_meters(), Some(meters), "{written}");
        assert_eq!(magellan.name(), "N0CALL-12", "{written}");
    }
    Ok(())
}

#[test]
fn a_decimal_altitude_a_unit_and_a_comment_of_another_device_are_read() -> TestResult {
    let feet = waypoint(&framed(
        "PMGNWPL,3903.5000,N,07201.7500,W,1000,F,HOME,back at noon,a",
    ))?;
    assert_eq!(feet.name(), "HOME");
    assert_eq!(feet.altitude_meters(), Some(304.8));
    let meters = waypoint(&framed(
        "PKWDWPL,150803,V,3903.50,N,07201.75,W,,,190326,1234.5,HOME,/-",
    ))?;
    assert_eq!(meters.altitude_meters(), Some(1234.5));
    Ok(())
}

#[test]
fn hidden_digits_are_zeros() -> TestResult {
    let received = waypoint("$GPWPL,39  .  ,N,072  .  ,W,ALL-12*39")?;
    assert_eq!(received.position().to_string(), "39.000000, -72.000000");
    Ok(())
}

#[test]
fn a_line_that_is_no_waypoint_is_refused() {
    for body in [
        "GPWPL",
        "GPWPL,3903.50,N,07201.75",
        "GPWPL,,,,,HOME",
        "GPWPL,9903.50,N,07201.75,W,HOME",
        "PMGNWPL,3903.50,N,07201.75,W",
        "PMGNWPL,3903.50,N,07201.75,W,000376,CALL-7,,,",
        "PMGNWPL,3903.50,N,07201.75,W,high,M,CALL-7,,,",
        "PKWDWPL,050004,V,3903.50,N,07201.75,W,,,010126,",
        "PKWDWPL,050004,V,3903.50,N,07201.75,W,,,010126,,CALL-7",
        "PKWDWPL,250004,V,3903.50,N,07201.75,W,,,010126,,CALL-7,/>",
    ] {
        let result = Sentence::parse(framed(body));
        assert!(
            matches!(
                result,
                Err(NmeaError::Field { .. } | NmeaError::FieldCount { .. })
            ),
            "{body}: {result:?}"
        );
    }
    for line in [
        "$GPWPL,3903.50,N,07201.75,W,CALL-7*4C",
        "$GPWPL,3903.50,N,07201.75,W,CALL-7",
    ] {
        let result = Sentence::parse(line);
        assert!(
            matches!(
                result,
                Err(NmeaError::Checksum { .. } | NmeaError::Framing { .. })
            ),
            "{line}: {result:?}"
        );
    }
}
