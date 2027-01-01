//! Reading GGA, RMC and other sentences.

use nmea_codec::{
    FixKind, Gga, NavigationStatus, NmeaError, RawSentence, Rmc, RmcStatus, Sentence, SentenceField,
};
use proptest as _;
use thiserror as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The sentences that most descriptions of NMEA 0183 show.
const GGA: &str = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";
const RMC: &str = "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A";

fn gga(line: impl AsRef<[u8]>) -> Result<Gga, Box<dyn std::error::Error>> {
    match Sentence::parse(line)? {
        Sentence::Gga(gga) => Ok(gga),
        other => Err(format!("no GGA: {other}").into()),
    }
}

fn rmc(line: impl AsRef<[u8]>) -> Result<Rmc, Box<dyn std::error::Error>> {
    match Sentence::parse(line)? {
        Sentence::Rmc(rmc) => Ok(rmc),
        other => Err(format!("no RMC: {other}").into()),
    }
}

/// The sentence with `body`, checksum included.
fn framed(body: &str) -> Result<String, NmeaError> {
    RawSentence::new(body).map(|raw| raw.to_string())
}

/// The field for which the sentence with `body` is refused.
fn refused(body: &str) -> Result<SentenceField, Box<dyn std::error::Error>> {
    match Sentence::parse(framed(body)?) {
        Err(NmeaError::Field { field, .. }) => Ok(field),
        other => Err(format!("{body}: {other:?}").into()),
    }
}

#[test]
fn a_gga_sentence_is_read() -> TestResult {
    let gga = gga(GGA)?;
    assert_eq!(gga.raw().as_str(), GGA);
    assert_eq!(gga.raw().talker(), Some("GP"));
    assert_eq!(gga.time().ok_or("a time")?.to_string(), "12:35:19");
    assert_eq!(
        gga.position().ok_or("a position")?.to_string(),
        "48.117300, 11.516667"
    );
    assert_eq!(gga.kind(), FixKind::Autonomous);
    assert_eq!(gga.satellites(), Some(8));
    assert_eq!(gga.hdop(), Some(0.9));
    assert_eq!(gga.altitude_meters(), Some(545.4));
    assert_eq!(gga.geoid_separation_meters(), Some(46.9));
    assert_eq!(gga.differential_age_seconds(), None);
    assert_eq!(gga.differential_station(), None);
    assert!(gga.has_fix(), "{gga:?}");
    Ok(())
}

#[test]
fn an_rmc_sentence_is_read() -> TestResult {
    let rmc = rmc(RMC)?;
    assert_eq!(rmc.raw().as_str(), RMC);
    assert_eq!(rmc.time().ok_or("a time")?.to_string(), "12:35:19");
    assert_eq!(rmc.status(), RmcStatus::Active);
    assert_eq!(
        rmc.position().ok_or("a position")?.to_string(),
        "48.117300, 11.516667"
    );
    assert_eq!(rmc.speed_knots(), Some(22.4));
    assert_eq!(rmc.course_degrees(), Some(84.4));
    assert_eq!(rmc.date().ok_or("a date")?.to_string(), "1994-03-23");
    assert_eq!(rmc.variation_degrees(), Some(-3.1));
    assert_eq!(rmc.kind(), None, "it came with version 2.3");
    assert_eq!(rmc.navigation_status(), None, "it came with version 4.1");
    assert!(rmc.has_fix(), "{rmc:?}");
    Ok(())
}

#[test]
fn fields_of_newer_versions_and_corrections_are_read() -> TestResult {
    let rmc = rmc(framed(
        "GNRMC,143025.50,A,4030.1234,S,06015.5678,W,0.021,,181026,5.2,E,R,S",
    )?)?;
    assert_eq!(
        rmc.position().ok_or("a position")?.to_string(),
        "-40.502057, -60.259463"
    );
    assert_eq!(rmc.time().ok_or("a time")?.millisecond(), 500);
    assert_eq!(rmc.course_degrees(), None, "it stands still");
    assert_eq!(rmc.variation_degrees(), Some(5.2));
    assert_eq!(rmc.kind(), Some(FixKind::RtkFixed));
    assert_eq!(rmc.navigation_status(), Some(NavigationStatus::Safe));
    let gga = gga(framed(
        "GNGGA,143025,4030.1234,N,06015.5678,W,2,18,0.8,-12.5,M,-31.2,M,1.5,0042",
    )?)?;
    assert_eq!(gga.kind(), FixKind::Differential);
    assert_eq!(gga.altitude_meters(), Some(-12.5));
    assert_eq!(gga.geoid_separation_meters(), Some(-31.2));
    assert_eq!(gga.differential_age_seconds(), Some(1.5));
    assert_eq!(gga.differential_station(), Some(42));
    Ok(())
}

#[test]
fn a_receiver_without_a_fix_leaves_fields_empty() -> TestResult {
    for line in ["$GPRMC,,V,,,,,,,,,,N*53", "$GNRMC,,V,,,,,,,,,,N*4D"] {
        let rmc = rmc(line)?;
        assert_eq!(rmc.status(), RmcStatus::Void);
        assert_eq!(rmc.kind(), Some(FixKind::NoFix));
        assert_eq!((rmc.time(), rmc.date(), rmc.position()), (None, None, None));
        assert_eq!((rmc.speed_knots(), rmc.course_degrees()), (None, None));
        assert!(!rmc.has_fix(), "{line}");
    }
    let all_empty = gga(framed("GPGGA,,,,,,,,,,,,,,")?)?;
    let empty = gga("$GPGGA,,,,,,0,,,,,,,,*66")?;
    assert_eq!((empty.satellites(), empty.hdop()), (None, None));
    let counted = gga("$GNGGA,,,,,,0,00,99.99,,,,,,*56")?;
    assert_eq!(
        (counted.satellites(), counted.hdop()),
        (Some(0), Some(99.99))
    );
    for gga in [all_empty, empty, counted] {
        assert_eq!(gga.kind(), FixKind::NoFix);
        assert_eq!((gga.time(), gga.position()), (None, None));
        assert_eq!(gga.altitude_meters(), None);
        assert!(!gga.has_fix(), "{gga:?}");
    }
    Ok(())
}

#[test]
fn a_digit_and_a_letter_name_the_same_kind_of_fix() -> TestResult {
    for (digit, letter, kind, words) in [
        (0, 'N', FixKind::NoFix, "no fix"),
        (1, 'A', FixKind::Autonomous, "autonomous"),
        (2, 'D', FixKind::Differential, "differential"),
        (3, 'P', FixKind::Precise, "precise"),
        (4, 'R', FixKind::RtkFixed, "RTK fixed"),
        (5, 'F', FixKind::RtkFloat, "RTK float"),
        (6, 'E', FixKind::Estimated, "estimated"),
        (7, 'M', FixKind::Manual, "manual"),
        (8, 'S', FixKind::Simulated, "simulated"),
    ] {
        let by_digit = gga(framed(&format!(
            "GPGGA,120000,0100.0,N,00200.0,E,{digit},08,1.0,,,,,,"
        ))?)?;
        let by_letter = rmc(framed(&format!(
            "GPRMC,120000,A,0100.0,N,00200.0,E,,,010126,,,{letter}"
        ))?)?;
        assert_eq!((by_digit.kind(), by_letter.kind()), (kind, Some(kind)));
        assert_eq!(
            (kind.digit(), kind.to_string().as_str()),
            (Some(digit), words)
        );
        let is_measured = (1..=5).contains(&digit);
        assert_eq!(kind.is_measured(), is_measured, "{words}");
        assert_eq!(by_digit.has_fix(), is_measured, "{words}");
        assert_eq!(by_letter.has_fix(), is_measured, "{words}");
    }
    let digit = gga(framed("GPGGA,120000,0100.0,N,00200.0,E,9,08,1.0,,,,,,")?)?;
    assert_eq!(digit.kind(), FixKind::Other('9'));
    assert_eq!(digit.kind().digit(), Some(9));
    let letter = rmc(framed("GPRMC,120000,A,0100.0,N,00200.0,E,,,010126,,,C")?)?;
    assert_eq!(letter.kind(), Some(FixKind::Other('C')));
    assert_eq!(FixKind::Other('C').digit(), None);
    assert_eq!(FixKind::Other('C').to_string(), "unknown (C)");
    assert!(!digit.has_fix() && !letter.has_fix(), "nobody knows them");
    Ok(())
}

#[test]
fn a_position_that_is_unsafe_or_void_is_no_fix() -> TestResult {
    for (status, letter, meaning, has_fix) in [
        ('A', "S", Some(NavigationStatus::Safe), true),
        ('A', "C", Some(NavigationStatus::Caution), true),
        ('A', "V", Some(NavigationStatus::NotProvided), true),
        ('A', "X", Some(NavigationStatus::Other('X')), true),
        ('A', "", None, true),
        ('A', "U", Some(NavigationStatus::Unsafe), false),
        ('V', "S", Some(NavigationStatus::Safe), false),
    ] {
        let rmc = rmc(framed(&format!(
            "GPRMC,120000,{status},0100.0,N,00200.0,E,,,010126,,,A,{letter}"
        ))?)?;
        assert_eq!(rmc.navigation_status(), meaning);
        assert_eq!(rmc.has_fix(), has_fix, "{rmc:?}");
    }
    for body in [
        "GPRMC,,A,0100.0,N,00200.0,E,,,010126,,,A",
        "GPRMC,120000,A,,,,,,,010126,,,A",
    ] {
        assert!(!rmc(framed(body)?)?.has_fix(), "{body}");
    }
    for body in [
        "GPGGA,,0100.0,N,00200.0,E,1,08,1.0,,,,,,",
        "GPGGA,120000,,,,,1,08,1.0,,,,,,",
    ] {
        assert!(!gga(framed(body)?)?.has_fix(), "{body}");
    }
    Ok(())
}

#[test]
fn a_time_of_day_has_a_fraction_or_none() -> TestResult {
    let time = |text: &str| -> Result<_, Box<dyn std::error::Error>> {
        let rmc = rmc(framed(&format!("GPRMC,{text},V,,,,,,,,,"))?)?;
        rmc.time().ok_or_else(|| text.into())
    };
    for (text, millisecond) in [
        ("235960", 0),
        ("235960.5", 500),
        ("235960.25", 250),
        ("235960.007", 7),
        ("235960.123987", 123),
    ] {
        let time = time(text)?;
        assert_eq!((time.hour(), time.minute(), time.second()), (23, 59, 60));
        assert_eq!(time.millisecond(), millisecond, "{text}");
    }
    assert!(time("000000")? < time("000000.001")?, "times have an order");
    for text in [
        "240000", "236000", "235961", "23596", "2359600", "235960.", "235960.x", "+10203", "1:2:03",
    ] {
        let field = refused(&format!("GPRMC,{text},V,,,,,,,,,"))?;
        assert_eq!(field, SentenceField::Time, "{text}");
    }
    Ok(())
}

#[test]
fn a_date_is_a_day_of_its_month() -> TestResult {
    let body = |date: &str| format!("GPRMC,,V,,,,,,,{date},,");
    for (text, shown) in [
        ("290224", "2024-02-29"),
        ("290200", "2000-02-29"),
        ("300426", "2026-04-30"),
        ("311279", "2079-12-31"),
        ("060180", "1980-01-06"),
    ] {
        let date = rmc(framed(&body(text))?)?.date().ok_or("a date")?;
        assert_eq!(date.to_string(), shown);
        let parts = format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day());
        assert_eq!(parts, shown);
    }
    for text in [
        "310224", "290223", "290299", "310426", "300226", "000126", "011326", "010026", "01012026",
        "0101", "1/1/26",
    ] {
        assert_eq!(refused(&body(text))?, SentenceField::Date, "{text}");
    }
    Ok(())
}

#[test]
fn positions_reach_the_poles_and_the_date_line() -> TestResult {
    for (body, shown) in [
        (
            "GPRMC,,V,9000.000,S,18000.000,W,,,,,",
            "-90.000000, -180.000000",
        ),
        ("GPRMC,,V,0000,N,00000,E,,,,,", "0.000000, 0.000000"),
        (
            "GPRMC,,V,0000.0001,S,17959.9999,E,,,,,",
            "-0.000002, 179.999998",
        ),
    ] {
        let position = rmc(framed(body)?)?.position().ok_or("a position")?;
        assert_eq!(position.to_string(), shown);
    }
    for (latitude, longitude, field) in [
        ("9000.001,N", "00000.0,E", SentenceField::Latitude),
        ("4860.0,N", "00000.0,E", SentenceField::Latitude),
        ("48-0.0,N", "00000.0,E", SentenceField::Latitude),
        ("487.038,N", "00000.0,E", SentenceField::Latitude),
        ("04807.038,N", "00000.0,E", SentenceField::Latitude),
        ("4807.,N", "00000.0,E", SentenceField::Latitude),
        (",N", "00000.0,E", SentenceField::Latitude),
        ("4807.0,E", "00000.0,E", SentenceField::LatitudeHemisphere),
        ("4807.0,", "00000.0,E", SentenceField::LatitudeHemisphere),
        ("4807.0,N", "18000.001,E", SentenceField::Longitude),
        ("4807.0,N", "0131.0,E", SentenceField::Longitude),
        ("4807.0,N", ",", SentenceField::Longitude),
        ("4807.0,N", "00000.0,N", SentenceField::LongitudeHemisphere),
    ] {
        let body = format!("GPRMC,,V,{latitude},{longitude},,,,,");
        assert_eq!(refused(&body)?, field, "{body}");
    }
    Ok(())
}

#[test]
fn a_field_that_cannot_be_read_is_an_error() -> TestResult {
    for (body, field) in [
        ("GPRMC,,X,,,,,,,,,", SentenceField::Status),
        ("GPRMC,,V,,,,,-0.1,,,,", SentenceField::Speed),
        ("GPRMC,,V,,,,,1e3,,,,", SentenceField::Speed),
        ("GPRMC,,V,,,,,,360,,,", SentenceField::Course),
        ("GPRMC,,V,,,,,,NaN,,,", SentenceField::Course),
        ("GPRMC,,V,,,,,,,,180.1,E", SentenceField::Variation),
        ("GPRMC,,V,,,,,,,,3.1,", SentenceField::VariationDirection),
        ("GPRMC,,V,,,,,,,,3.1,N", SentenceField::VariationDirection),
        ("GPRMC,,V,,,,,,,,,,a", SentenceField::FixKind),
        ("GPRMC,,V,,,,,,,,,,AA", SentenceField::FixKind),
        ("GPRMC,,V,,,,,,,,,,N,1", SentenceField::NavigationStatus),
        ("GPGGA,,,,,,A,,,,,,,,", SentenceField::FixKind),
        ("GPGGA,,,,,,10,,,,,,,,", SentenceField::FixKind),
        ("GPGGA,,,,,,1,256,,,,,,,", SentenceField::Satellites),
        ("GPGGA,,,,,,1,+8,,,,,,,", SentenceField::Satellites),
        ("GPGGA,,,,,,1,,inf,,,,,,", SentenceField::Hdop),
        ("GPGGA,,,,,,1,,-0.1,,,,,,", SentenceField::Hdop),
        ("GPGGA,,,,,,1,,,.5,M,,,,", SentenceField::Altitude),
        ("GPGGA,,,,,,1,,,--5,M,,,,", SentenceField::Altitude),
        ("GPGGA,,,,,,1,,,545.4,F,,,,", SentenceField::AltitudeUnit),
        ("GPGGA,,,,,,1,,,545.4,,,,,", SentenceField::AltitudeUnit),
        ("GPGGA,,,,,,1,,,,,4 6,M,,", SentenceField::GeoidSeparation),
        ("GPGGA,,,,,,1,,,,,46.9,F,,", SentenceField::GeoidUnit),
        ("GPGGA,,,,,,1,,,,,,,new,", SentenceField::DifferentialAge),
        ("GPGGA,,,,,,1,,,,,,,,-1", SentenceField::DifferentialStation),
    ] {
        assert_eq!(refused(body)?, field, "{body}");
    }
    let too_few = Sentence::parse(framed("GPGGA,120000,1")?);
    assert_eq!(
        too_few.err().ok_or("two fields are enough")?.to_string(),
        "a GGA sentence has 2 fields, fewer than 14"
    );
    let wrong = Sentence::parse(framed("GPRMC,250000,V,,,,,,,,,")?);
    assert_eq!(
        wrong.err().ok_or("25 o'clock")?.to_string(),
        "an RMC sentence cannot have the time \"250000\""
    );
    Ok(())
}

#[test]
fn another_sentence_keeps_its_fields() -> TestResult {
    let line = "$GPGLL,4807.038,N,01131.000,E,,A*28";
    let Sentence::Other(raw) = Sentence::parse(line)? else {
        return Err("GLL is decoded".into());
    };
    assert_eq!((raw.talker(), raw.formatter()), (Some("GP"), "GLL"));
    assert_eq!(raw.body(), "GPGLL,4807.038,N,01131.000,E,,A");
    let fields: Vec<&str> = raw.fields().collect();
    assert_eq!(fields, ["4807.038", "N", "01131.000", "E", "", "A"]);
    assert_eq!(RawSentence::parse("$GPVTG,,T,,M*4B")?.fields().count(), 4);
    assert_eq!(RawSentence::new("GPTXT")?.fields().count(), 0);
    Ok(())
}

#[test]
fn a_sentence_of_a_manufacturer_is_no_standard_sentence() -> TestResult {
    for address in ["PGRME", "PGRMC", "PPGGA", "PXWPL", "PGRMC1", "PMTK"] {
        let raw = RawSentence::new(&format!("{address},1"))?;
        assert_eq!(raw.talker(), None, "{address}");
        assert_eq!(Some(raw.formatter()), address.get(1..), "{address}");
        let sentence = Sentence::try_from(raw.clone())?;
        assert_eq!(sentence, Sentence::Other(raw), "{address}");
    }
    Ok(())
}

#[test]
fn the_text_and_its_checksum_belong_together() -> TestResult {
    assert_eq!(framed("GPGGA,,,,,,0,,,,,,,,")?, "$GPGGA,,,,,,0,,,,,,,,*66");
    let lower_case = GGA.replace("*47", "*4a").replace("545.4", "545.9");
    assert_eq!(gga(&lower_case)?.altitude_meters(), Some(545.9));
    assert_eq!(gga(&lower_case)?.raw().to_string(), lower_case);
    let changed = RawSentence::parse(GGA.replace("*47", "*48"));
    let error = changed.err().ok_or("a wrong checksum")?;
    assert!(
        matches!(
            error,
            NmeaError::Checksum {
                stated: 0x48,
                computed: 0x47,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "{:?} has the checksum 48 instead of 47",
            GGA.replace("*47", "*48")
        )
    );
    Ok(())
}

#[test]
fn a_line_that_is_no_sentence_is_an_error() -> TestResult {
    for line in [
        b"".as_slice(),
        b"$",
        b"GPGGA,123519*47",
        b"$GPGGA,123519",
        b"$GPGGA,123519*4",
        b"$GPGGA,123519*G7",
        b"$GPGGA,123519*+7",
        b"$GPGGA,123519*471",
        b"$GPGGA,12\xC3\xA9519*47",
        b"$GPGGA,12\x00519*47",
        b"$GPGGA,123519*47\r",
        b"!AIVDM,1,1,,A,0*00",
    ] {
        let result = Sentence::parse(line);
        assert!(
            matches!(result, Err(NmeaError::Framing { .. })),
            "{}: {result:?}",
            line.escape_ascii()
        );
    }
    let shown = Sentence::parse(b"$\x1b[2J\xFF").err().ok_or("an error")?;
    assert_eq!(
        shown.to_string(),
        r#""$\x1b[2J\xff" is not a sentence of printable ASCII from $ to a checksum"#
    );
    for body in ["PGRME,15.0*00,45.0", "GPXYZ,1*00", "PGRME,**"] {
        let result = RawSentence::new(body);
        assert!(
            matches!(result, Err(NmeaError::Framing { .. })),
            "{body}: {result:?}"
        );
    }
    for body in [
        "", "GP,1", "GPGG,1", "GPGGAX,1", "gpgga,1", "PGR,1", "GP-GA,1",
    ] {
        let result = RawSentence::new(body);
        assert!(
            matches!(result, Err(NmeaError::Address { .. })),
            "{body}: {result:?}"
        );
    }
    Ok(())
}

#[test]
fn a_sentence_leaves_room_for_its_line_end() -> TestResult {
    let longest = framed(&format!("GPXXX,{}", "A".repeat(70)))?;
    assert_eq!(longest.len() + 2, nmea_codec::MAX_SENTENCE_LENGTH);
    let longer = RawSentence::new(&format!("GPXXX,{}", "A".repeat(71)));
    assert_eq!(longer, Err(NmeaError::TooLong { length: 81 }));
    assert_eq!(
        NmeaError::TooLong { length: 81 }.to_string(),
        "a sentence of 81 bytes and its line end are longer than 82 bytes"
    );
    Ok(())
}
