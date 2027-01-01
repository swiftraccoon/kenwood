//! Reading GSA and GSV sentences.

use nmea_codec::{
    Constellation, DimensionChoice, FixDimensions, Gsa, Gsv, NmeaError, RawSentence, Sentence,
    SentenceField,
};
use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;
use thiserror as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn gsa(line: impl AsRef<[u8]>) -> Result<Gsa, Box<dyn std::error::Error>> {
    match Sentence::parse(line)? {
        Sentence::Gsa(gsa) => Ok(gsa),
        other => Err(format!("no GSA: {other}").into()),
    }
}

fn gsv(line: impl AsRef<[u8]>) -> Result<Gsv, Box<dyn std::error::Error>> {
    match Sentence::parse(line)? {
        Sentence::Gsv(gsv) => Ok(gsv),
        other => Err(format!("no GSV: {other}").into()),
    }
}

/// The sentence with `body`, checksum included.
fn framed(body: &str) -> Result<String, NmeaError> {
    RawSentence::new(body).map(|raw| raw.to_string())
}

/// What is wrong with the sentence with `body`.
fn refused(body: &str) -> Result<NmeaError, Box<dyn std::error::Error>> {
    let result = Sentence::parse(framed(body)?);
    result.err().ok_or_else(|| format!("{body} is read").into())
}

/// A satellite of a GSV sentence: its number, elevation, azimuth and signal.
type Satellite = (u16, Option<i8>, Option<u16>, Option<u8>);

fn satellites(gsv: &Gsv) -> Vec<Satellite> {
    let satellites = gsv.satellites().iter();
    satellites
        .map(|satellite| {
            (
                satellite.number(),
                satellite.elevation_degrees(),
                satellite.azimuth_degrees(),
                satellite.snr_db(),
            )
        })
        .collect()
}

#[test]
fn a_gsa_sentence_is_read() -> TestResult {
    let line = "$GNGSA,A,3,80,71,73,79,69,,,,,,,,1.83,1.09,1.47*17";
    let gsa = gsa(line)?;
    assert_eq!(gsa.raw().as_str(), line);
    assert_eq!(gsa.choice(), Some(DimensionChoice::Automatic));
    assert_eq!(gsa.dimensions(), FixDimensions::Three);
    assert_eq!(gsa.satellites(), [80, 71, 73, 79, 69]);
    assert_eq!(gsa.pdop(), Some(1.83));
    assert_eq!(gsa.hdop(), Some(1.09));
    assert_eq!(gsa.vdop(), Some(1.47));
    assert_eq!(gsa.constellation(), None, "GN is any of them");
    Ok(())
}

#[test]
fn the_places_of_a_gsa_sentence_are_filled_in_any_order() -> TestResult {
    let gaps = gsa("$GPGSA,A,3,04,05,,09,12,,,24,,,,,2.5,1.3,2.1*39")?;
    assert_eq!(gaps.satellites(), [4, 5, 9, 12, 24]);
    let full = gsa(framed(
        "GNGSA,M,2,01,02,03,04,05,06,07,08,09,10,11,312,9.9,8.8,7.7,3",
    )?)?;
    assert_eq!(
        full.satellites(),
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 312],
        "all twelve places"
    );
    assert_eq!(full.choice(), Some(DimensionChoice::Manual));
    assert_eq!(full.dimensions(), FixDimensions::Two);
    Ok(())
}

#[test]
fn a_receiver_without_a_fix_uses_no_satellite() -> TestResult {
    let counted = gsa(framed("GNGSA,A,1,,,,,,,,,,,,,99.99,99.99,99.99,1")?)?;
    assert_eq!(counted.pdop(), Some(99.99));
    let empty = gsa(framed("GPGSA,,,,,,,,,,,,,,,,,")?)?;
    assert_eq!(empty.choice(), None);
    assert_eq!(
        (empty.pdop(), empty.hdop(), empty.vdop()),
        (None, None, None)
    );
    for gsa in [counted, empty] {
        assert_eq!(gsa.dimensions(), FixDimensions::NoFix);
        assert!(gsa.satellites().is_empty(), "{gsa:?}");
    }
    Ok(())
}

#[test]
fn a_sentence_names_the_system_of_its_satellites() -> TestResult {
    for (id, talkers, system, name) in [
        (1, ["GP", "GP"], Constellation::Gps, "GPS"),
        (2, ["GL", "GL"], Constellation::Glonass, "GLONASS"),
        (3, ["GA", "GA"], Constellation::Galileo, "Galileo"),
        (4, ["GB", "BD"], Constellation::BeiDou, "BeiDou"),
        (5, ["GQ", "QZ"], Constellation::Qzss, "QZSS"),
        (6, ["GI", "GI"], Constellation::NavIc, "NavIC"),
    ] {
        assert_eq!(system.to_string(), name);
        let by_id = gsa(framed(&format!("GNGSA,A,3,05,,,,,,,,,,,,1,1,1,{id}"))?)?;
        assert_eq!(by_id.constellation(), Some(system), "ID {id}");
        for talker in talkers {
            let used = gsa(framed(&format!("{talker}GSA,A,3,05,,,,,,,,,,,,1,1,1"))?)?;
            assert_eq!(used.constellation(), Some(system), "{talker}GSA");
            let in_view = gsv(framed(&format!("{talker}GSV,1,1,00"))?)?;
            assert_eq!(in_view.constellation(), Some(system), "{talker}GSV");
        }
    }
    let system = |body: &str| gsa(framed(body)?).map(|gsa| gsa.constellation());
    assert_eq!(
        system("GPGSA,A,3,05,,,,,,,,,,,,1,1,1,3")?,
        Some(Constellation::Galileo),
        "the ID decides"
    );
    assert_eq!(
        system("GPGSA,A,3,05,,,,,,,,,,,,1,1,1,F")?,
        Some(Constellation::Gps),
        "nobody knows this ID"
    );
    assert_eq!(system("GNGSA,A,3,05,,,,,,,,,,,,1,1,1,0")?, None);
    assert_eq!(gsv(framed("GNGSV,1,1,00")?)?.constellation(), None);
    Ok(())
}

#[test]
fn a_group_of_gsv_sentences_has_all_satellites_in_view() -> TestResult {
    let mut found = Vec::new();
    for (line, number) in [
        (
            "$GPGSV,3,1,11,03,03,111,00,04,15,270,00,06,01,010,00,13,06,292,00*74",
            1,
        ),
        (
            "$GPGSV,3,2,11,14,25,170,00,16,57,208,39,18,67,296,40,19,40,246,00*74",
            2,
        ),
        (
            "$GPGSV,3,3,11,22,42,067,42,24,14,311,43,27,05,244,00,,,,*4D",
            3,
        ),
    ] {
        let gsv = gsv(line)?;
        assert_eq!(gsv.raw().as_str(), line);
        assert_eq!((gsv.sentence_count(), gsv.sentence_number()), (3, number));
        assert_eq!(gsv.satellites_in_view(), Some(11));
        assert_eq!(gsv.constellation(), Some(Constellation::Gps));
        assert_eq!(gsv.signal_id(), None);
        found.extend(satellites(&gsv));
    }
    let all = |number, elevation, azimuth, snr| (number, Some(elevation), Some(azimuth), Some(snr));
    assert_eq!(
        found,
        [
            all(3, 3, 111, 0),
            all(4, 15, 270, 0),
            all(6, 1, 10, 0),
            all(13, 6, 292, 0),
            all(14, 25, 170, 0),
            all(16, 57, 208, 39),
            all(18, 67, 296, 40),
            all(19, 40, 246, 0),
            all(22, 42, 67, 42),
            all(24, 14, 311, 43),
            all(27, 5, 244, 0),
        ]
    );
    Ok(())
}

#[test]
fn a_satellite_can_lack_its_place_or_its_signal() -> TestResult {
    for (line, expected) in [
        ("$GLGSV,3,3,09,88,07,028,*51", (88, Some(7), Some(28), None)),
        (
            &framed("GPGSV,1,1,01,05,45,180")?,
            (5, Some(45), Some(180), None),
        ),
        (&framed("GPGSV,1,1,01,05,45")?, (5, Some(45), None, None)),
        (
            &framed("GAGSV,1,1,01,301,-90,000,99")?,
            (301, Some(-90), Some(0), Some(99)),
        ),
        (
            &framed("GAGSV,1,1,01,336,90,359,,7")?,
            (336, Some(90), Some(359), None),
        ),
        (
            &framed("GAGSV,1,1,01,02,,,40,7")?,
            (2, None, None, Some(40)),
        ),
    ] {
        assert_eq!(satellites(&gsv(line)?), [expected], "{line}");
    }
    let none = gsv("$GPGSV,1,1,00*79")?;
    assert_eq!(none.satellites_in_view(), Some(0));
    assert!(none.satellites().is_empty(), "{none:?}");
    assert_eq!(gsv(framed("GPGSV,1,1,")?)?.satellites_in_view(), None);
    Ok(())
}

#[test]
fn a_gsv_sentence_can_name_its_signal() -> TestResult {
    // The examples of the u-blox F10 interface description, section 2.7.15.
    for (line, count, signal) in [
        (
            "$GPGSV,3,1,09,09,,,17,10,,,40,12,,,49,13,,,35,1*6F",
            4,
            Some(1),
        ),
        ("$GPGSV,3,3,09,25,,,40,1*6E", 1, Some(1)),
        ("$GPGSV,1,1,01,03,05,218,,0*59", 1, Some(0)),
        ("$GAGSV,1,1,00,2*76", 0, Some(2)),
        (&framed("GBGSV,1,1,01,03,05,218,,B")?, 1, Some(11)),
        (&framed("GPGSV,1,1,01,03,05,218,,")?, 1, None),
    ] {
        let gsv = gsv(line)?;
        assert_eq!(gsv.satellites().len(), count, "{line}");
        assert_eq!(gsv.signal_id(), signal, "{line}");
    }
    Ok(())
}

#[test]
fn a_field_that_cannot_be_read_is_an_error() -> TestResult {
    for (body, field) in [
        ("GPGSA,X,3,,,,,,,,,,,,,,,", SentenceField::DimensionChoice),
        ("GPGSA,A,0,,,,,,,,,,,,,,,", SentenceField::FixDimensions),
        ("GPGSA,A,4,,,,,,,,,,,,,,,", SentenceField::FixDimensions),
        ("GPGSA,A,3,G4,,,,,,,,,,,,,,", SentenceField::SatelliteNumber),
        (
            "GPGSA,A,3,,,,,,,,,,,,65536,,,",
            SentenceField::SatelliteNumber,
        ),
        ("GPGSA,A,3,,,,,,,,,,,,,-1,,", SentenceField::Pdop),
        ("GPGSA,A,3,,,,,,,,,,,,,,x,", SentenceField::Hdop),
        ("GPGSA,A,3,,,,,,,,,,,,,,,1.", SentenceField::Vdop),
        ("GPGSA,A,3,,,,,,,,,,,,,,,,G", SentenceField::SystemId),
        ("GPGSA,A,3,,,,,,,,,,,,,,,,01", SentenceField::SystemId),
        ("GPGSV,,1,00", SentenceField::SentenceCount),
        ("GPGSV,1,,00", SentenceField::SentenceNumber),
        ("GPGSV,1,-1,00", SentenceField::SentenceNumber),
        ("GPGSV,1,1,256", SentenceField::Satellites),
        ("GPGSV,1,1,01,,45,180,32", SentenceField::SatelliteNumber),
        ("GPGSV,1,1,01,05,91,180,32", SentenceField::Elevation),
        ("GPGSV,1,1,01,05,-91,180,32", SentenceField::Elevation),
        ("GPGSV,1,1,01,05,--5,180,32", SentenceField::Elevation),
        ("GPGSV,1,1,01,05,-,180,32", SentenceField::Elevation),
        ("GPGSV,1,1,01,05,45,360,32", SentenceField::Azimuth),
        ("GPGSV,1,1,01,05,45,-1,32", SentenceField::Azimuth),
        ("GPGSV,1,1,01,05,45,180,100", SentenceField::Snr),
        ("GPGSV,1,1,01,05,45,180,32,G", SentenceField::SignalId),
        ("GPGSV,1,1,00,10", SentenceField::SignalId),
    ] {
        let error = refused(body)?;
        assert!(
            matches!(error, NmeaError::Field { field: found, .. } if found == field),
            "{body}: {error:?}"
        );
    }
    for (body, text) in [
        ("GPGSA,A,3", "a GSA sentence has 2 fields, fewer than 17"),
        ("GPGSV,1,1", "a GSV sentence has 2 fields, fewer than 3"),
        (
            "GPGSV,1,1,01,05,45,360,32",
            "a GSV sentence cannot have the azimuth \"360\"",
        ),
        (
            "GPGSA,A,4,,,,,,,,,,,,,,,",
            "a GSA sentence cannot have the dimensions of the fix \"4\"",
        ),
    ] {
        assert_eq!(refused(body)?.to_string(), text);
    }
    Ok(())
}

#[test]
fn the_dimensions_of_a_fix_are_shown_as_receivers_show_them() {
    for (dimensions, text) in [
        (FixDimensions::NoFix, "no fix"),
        (FixDimensions::Two, "2D"),
        (FixDimensions::Three, "3D"),
    ] {
        assert_eq!(dimensions.to_string(), text);
    }
}

/// A field that is empty for `None`.
fn field<T>(value: Option<T>, text: impl FnOnce(T) -> String) -> String {
    value.map(text).unwrap_or_default()
}

proptest! {
    #[test]
    fn the_satellites_of_a_gsv_sentence_come_back(
        expected in vec(
            (
                0..=999_u16,
                option::of(-90..=90_i8),
                option::of(0..=359_u16),
                option::of(0..=99_u8),
            ),
            0..=4,
        ),
        signal in option::of(0..=15_u8),
    ) {
        let mut fields = vec![format!("GQGSV,1,1,{:02}", expected.len())];
        for (number, elevation, azimuth, snr) in &expected {
            fields.push(format!("{number:02}"));
            fields.push(field(*elevation, |degrees| format!("{degrees:02}")));
            fields.push(field(*azimuth, |degrees| format!("{degrees:03}")));
            fields.push(field(*snr, |decibels| format!("{decibels:02}")));
        }
        fields.extend(signal.map(|id| format!("{id:X}")));
        let to_test_err = |error: Box<dyn std::error::Error>| TestCaseError::fail(error.to_string());
        let line = framed(&fields.join(",")).map_err(|error| to_test_err(error.into()))?;
        let gsv = gsv(line).map_err(to_test_err)?;
        prop_assert_eq!(satellites(&gsv), expected);
        prop_assert_eq!(gsv.signal_id(), signal);
    }
}
