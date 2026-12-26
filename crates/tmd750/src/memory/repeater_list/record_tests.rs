use std::ops::Range;

use super::*;
use crate::memory::repeater_list::RepeaterArea;
use crate::memory::repeater_list::fixtures::{
    AKIHABARA, BUENOS_AIRES, OZONDJISSE, REYKJAVIK, UNUSED, bytes, linked,
};
use crate::types::Coordinate;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

fn record(hex: &str) -> Fixture<RepeaterRecord> {
    RepeaterRecord::from_bytes(bytes(hex)?)?.ok_or_else(|| "a record".into())
}

/// The bytes that `hex` spells, with others at `offset`.
fn bytes_with(hex: &str, offset: usize, others: &[u8]) -> Fixture<[u8; REPEATER_RECORD_SIZE]> {
    let mut stored = bytes(hex)?;
    stored
        .get_mut(offset..offset + others.len())
        .ok_or("inside the record")?
        .copy_from_slice(others);
    Ok(stored)
}

/// The record that `hex` spells, with other bytes at `offset`.
fn record_with(hex: &str, offset: usize, others: &[u8]) -> Fixture<RepeaterRecord> {
    RepeaterRecord::from_bytes(bytes_with(hex, offset, others)?)?.ok_or_else(|| "a record".into())
}

fn place(region: u8, country: u8, group: u16) -> Result<RepeaterPlace, RepeaterListError> {
    Ok(RepeaterPlace {
        region: RegionIndex::new(region)?,
        country: CountryIndex::new(country)?,
        group: GroupIndex::new(group)?,
    })
}

/// Assert that `after` differs from `before`, and only in the bytes of `field`.
fn assert_confined(before: &RepeaterRecord, after: &RepeaterRecord, field: Range<usize>) {
    let (before, after) = (before.to_bytes(), after.to_bytes());
    let changed: Vec<usize> = (0..before.len())
        .filter(|&offset| before.get(offset) != after.get(offset))
        .collect();
    assert!(!changed.is_empty(), "nothing changed in {field:?}");
    assert!(
        changed.iter().all(|offset| field.contains(offset)),
        "{changed:?} outside {field:?}"
    );
}

#[test]
fn every_field_of_a_stored_repeater_is_read() -> TestResult {
    let akihabara = record(AKIHABARA)?;
    assert_eq!(akihabara.name().to_string(), "Akihabara");
    assert_eq!(akihabara.sub_name().to_string(), "Tokyo");
    assert_eq!(akihabara.callsign().as_str(), "JP1YLA A");
    assert_eq!(akihabara.gateway(), Some("JP1YLA G".parse()?));
    assert_eq!(akihabara.frequency().as_hz(), 434_320_000);
    assert_eq!(akihabara.frequency().to_string(), "434.320000 MHz");
    assert_eq!(akihabara.offset().as_hz(), 5_000_000);
    assert_eq!(akihabara.shift(), RepeaterShift::Plus);
    assert_eq!(akihabara.mode(), RepeaterMode::Digital);
    let position = akihabara.position().ok_or("a position")?;
    assert_eq!(position.accuracy, PositionAccuracy::Approximate);
    let coordinates = [
        position.latitude.coordinate(),
        position.longitude.coordinate(),
    ];
    let expected = [
        Coordinate::new(35, 41, 9700)?,
        Coordinate::new(139, 46, 2400)?,
    ];
    assert_eq!(coordinates, expected);
    assert_eq!(akihabara.utc_offset().minutes(), 540);
    assert_eq!(akihabara.utc_offset().to_string(), "+09:00");
    assert_eq!(akihabara.place(), Some(place(0, 0, 0)?));
    assert!(!akihabara.is_locked_out(), "the DR scan stops at it");
    assert_eq!(akihabara.models(), RepeaterModels::ALL);

    let buenos_aires = record(BUENOS_AIRES)?;
    assert_eq!(buenos_aires.frequency().as_hz(), 434_950_000);
    assert_eq!(buenos_aires.shift(), RepeaterShift::Plus);
    assert_eq!(buenos_aires.utc_offset().to_string(), "-03:00");
    assert_eq!(buenos_aires.place(), Some(place(4, 60, 199)?));

    let ozondjisse = record(OZONDJISSE)?;
    assert_eq!(ozondjisse.name().to_string(), "Farm Ozondjisse");
    assert_eq!(ozondjisse.callsign().as_str(), "V53DV  C");
    assert_eq!(ozondjisse.frequency().as_hz(), 145_600_000);
    assert_eq!(ozondjisse.offset().as_hz(), 600_000);
    assert_eq!(ozondjisse.shift(), RepeaterShift::Minus);
    Ok(())
}

#[test]
fn two_bits_name_the_south_and_the_west() -> TestResult {
    for (hex, latitude, longitude) in [
        (AKIHABARA, 35.6995, 139.7707),
        (REYKJAVIK, 63.9785, -21.6337),
        (OZONDJISSE, -21.2158, 16.2940),
        (BUENOS_AIRES, -34.6037, -58.3810),
    ] {
        let position = record(hex)?.position().ok_or("a position")?;
        let found = [position.latitude.degrees(), position.longitude.degrees()];
        let near = found
            .into_iter()
            .zip([latitude, longitude])
            .all(|(found, expected): (f64, f64)| (found - expected).abs() < 1e-4);
        assert!(near, "{found:?} is not {latitude} {longitude}");
    }
    Ok(())
}

#[test]
fn a_record_keeps_every_byte_but_the_slots_beside_it() -> TestResult {
    for hex in [AKIHABARA, REYKJAVIK, OZONDJISSE, BUENOS_AIRES] {
        assert_eq!(record(hex)?.to_bytes(), linked(hex, None, None)?);
    }
    // Bytes and bits without a known meaning, and a name behind its NUL.
    for (offset, others) in [
        (12, &b"X"[..]),
        (64, &[0xF7]),
        (64, &[0x00]),
        (68, &[0x12, 0x34]),
        (75, &[0x0E]),
        (75, &[0xC1]),
    ] {
        let mut expected = bytes_with(AKIHABARA, offset, others)?;
        *expected.last_chunk_mut().ok_or("the links")? = NO_LINKS;
        let stored = record_with(AKIHABARA, offset, others)?;
        assert_eq!(stored.to_bytes(), expected, "{others:02X?} at {offset}");
    }
    Ok(())
}

#[test]
fn a_bit_marks_an_empty_slot_whatever_else_it_holds() -> TestResult {
    assert_eq!(RepeaterRecord::from_bytes(bytes(UNUSED)?)?, None);
    assert_eq!(EMPTY_SLOT, bytes(UNUSED)?, "the form that the radio leaves");
    let marked = bytes_with(AKIHABARA, 75, &[0xFE])?;
    assert_eq!(RepeaterRecord::from_bytes(marked)?, None);
    // Such a slot can have anything else in it.
    assert_eq!(RepeaterRecord::from_bytes([0xFF; 80])?, None);
    Ok(())
}

#[test]
fn a_field_that_is_none_is_named() -> TestResult {
    let unknown = |field, value| RepeaterListError::UnknownValue { field, value };
    let nowhere = |table, index, count| RepeaterListError::IndexOutOfRange {
        table,
        index,
        count,
    };
    let malformed = |field, bytes| RepeaterListError::MalformedCallsign { field, bytes };
    for (offset, others, expected) in [
        (33, &[7][..], malformed("callsign", *b"J\x071YLA A")),
        (32, &[0; 8], malformed("callsign", [0; 8])),
        (32, &[0xFF; 8], malformed("callsign", [0xFF; 8])),
        (40, b"jp", malformed("gateway", *b"jp1YLA G")),
        (
            48,
            &29_995_u32.to_le_bytes(),
            RepeaterListError::Frequency { hertz: 29_995 },
        ),
        (
            48,
            &434_321_000_u32.to_le_bytes(),
            RepeaterListError::Frequency { hertz: 434_321_000 },
        ),
        (
            52,
            &1_000_u32.to_le_bytes(),
            RepeaterListError::Offset { hertz: 1_000 },
        ),
        (
            52,
            &60_000_000_u32.to_le_bytes(),
            RepeaterListError::OffsetTooLarge {
                offset: RepeaterOffset::new(60_000_000)?,
                frequency: RepeaterFrequency::new(434_320_000)?,
            },
        ),
        (65, &[3], unknown("accuracy of the position", 3)),
        (66, &[113], unknown("time zone", 113)),
        (67, &[3], unknown("shift", 3)),
        (70, &[6], nowhere("world region", 6, 6)),
        (71, &[150], nowhere("country", 150, 150)),
        (72, &[0x2C, 0x01], nowhere("group", 300, 300)),
        (74, &[3], unknown("mode", 3)),
    ] {
        let result = RepeaterRecord::from_bytes(bytes_with(AKIHABARA, offset, others)?);
        assert_eq!(result, Err(expected), "{others:02X?} at {offset}");
    }
    for (offset, others) in [
        (56, &[91][..]),
        (57, &[60]),
        (58, &[0x10, 0x27]),
        (60, &[181]),
        (56, &[90, 1, 0, 0]),
        (56, &[0xFF; 8]),
    ] {
        let result = RepeaterRecord::from_bytes(bytes_with(AKIHABARA, offset, others)?);
        assert!(
            matches!(result, Err(RepeaterListError::Position(_))),
            "{others:02X?} at {offset}: {result:?}"
        );
    }
    let pole = record_with(AKIHABARA, 56, &[90, 0, 0, 0])?;
    let pole = pole.position().ok_or("a position")?;
    assert!(pole.latitude.degrees() > 89.99, "{pole:?}");
    Ok(())
}

#[test]
fn a_repeater_can_lack_its_gateway_position_and_place() -> TestResult {
    for none in [[0; 8], [b' '; 8], *b"  \0\0\0\0\0\0"] {
        assert_eq!(record_with(AKIHABARA, 40, &none)?.gateway(), None);
    }
    // Without an accuracy there is no position, whatever the coordinates hold.
    assert!(record(AKIHABARA)?.position().is_some(), "with one");
    assert_eq!(record_with(AKIHABARA, 65, &[0])?.position(), None);
    let mut stored = bytes_with(AKIHABARA, 56, &[0xFF; 8])?;
    *stored.get_mut(65).ok_or("the accuracy")? = 0;
    let without = RepeaterRecord::from_bytes(stored)?.ok_or("a record")?;
    assert_eq!(without.position(), None);

    for others in [&[0xFF][..], &[0, 0xFF], &[0, 0, 0xFF, 0xFF], &[0xFF; 4]] {
        let nowhere = record_with(AKIHABARA, 70, others)?;
        assert_eq!(nowhere.place(), None, "{others:02X?}");
    }
    Ok(())
}

#[test]
fn a_name_can_end_with_half_a_character() -> TestResult {
    // An import at the radio cuts a name after 16 bytes.
    let cut = record_with(AKIHABARA, 0, b"Gmina Pas\x01B\x01\x19k-\x01")?;
    assert_eq!(cut.name().to_string(), "Gmina Pas\u{142}\u{119}k-");
    let mut edited = cut.clone();
    edited.set_sub_name(StoredText::new("Tokio")?);
    assert_confined(&cut, &edited, 16..32);
    edited.set_name(cut.name());
    assert_eq!(edited.to_bytes().get(15), Some(&0), "a new name is whole");
    Ok(())
}

#[test]
fn a_hotspot_needs_a_callsign_and_a_frequency_alone() -> TestResult {
    let frequency = RepeaterFrequency::from_mhz_str("433.6125")?;
    let hotspot = RepeaterRecord::hotspot(DstarCallsign::with_module("W1AW", 'B')?, frequency);
    // What the radio stores for `W1AW   B ... Off ... 433.6125 Off 0 Digital Off Off
    // Invalid ... +00:00` in a list file.
    let mut expected = [0; REPEATER_RECORD_SIZE];
    for (offset, value) in [
        (32, &b"W1AW   B"[..]),
        (48, &433_612_500_u32.to_le_bytes()),
        (56, &[0xFF; 8]),
        (64, &[0xF3, 0, 56, 0]),
        (68, &[0xFF; 6]),
        (74, &[0, 0xEE]),
        (76, &[0xFF; 4]),
    ] {
        expected
            .get_mut(offset..offset + value.len())
            .ok_or("inside the record")?
            .copy_from_slice(value);
    }
    assert_eq!(hotspot.to_bytes(), expected);
    assert_eq!(hotspot.callsign().as_str(), "W1AW   B");
    assert_eq!(hotspot.frequency(), frequency);
    assert!(hotspot.name().is_empty() && hotspot.sub_name().is_empty());
    assert_eq!(hotspot.gateway(), None);
    assert_eq!(hotspot.shift(), RepeaterShift::Off);
    assert_eq!(hotspot.offset(), RepeaterOffset::ZERO);
    assert_eq!(hotspot.mode(), RepeaterMode::Digital);
    assert_eq!(hotspot.position(), None);
    assert_eq!(hotspot.utc_offset(), UtcOffset::UTC);
    assert_eq!(hotspot.place(), None);
    assert!(!hotspot.is_locked_out());
    let stored = RepeaterRecord::from_bytes(hotspot.to_bytes())?;
    assert_eq!(stored, Some(hotspot), "read back");
    Ok(())
}

#[test]
fn a_repeater_has_a_shift_and_a_place_too() -> TestResult {
    let callsign = DstarCallsign::with_module("W1AW", 'C')?;
    let frequency = RepeaterFrequency::from_mhz_str("145.25")?;
    let place = place(3, 9, 150)?;
    let repeater =
        |offset| RepeaterRecord::repeater(callsign, frequency, RepeaterShift::Minus, offset, place);
    let stored = repeater(RepeaterOffset::from_mhz_str("0.6")?)?;
    assert_eq!(stored.offset().as_hz(), 600_000);
    assert_eq!(stored.shift(), RepeaterShift::Minus);
    assert_eq!(stored.place(), Some(place));
    assert_eq!(
        RepeaterRecord::from_bytes(stored.to_bytes())?,
        Some(stored),
        "read back"
    );
    let offset = RepeaterOffset::from_mhz_str("60")?;
    let refused = RepeaterListError::OffsetTooLarge { offset, frequency };
    assert_eq!(repeater(offset), Err(refused));
    Ok(())
}

#[test]
fn each_setter_changes_its_own_bytes_only() -> TestResult {
    type Setter = fn(&mut RepeaterRecord) -> TestResult;
    let original = record(AKIHABARA)?;
    let setters: [(Range<usize>, Setter); 13] = [
        (0..16, |record| {
            record.set_name(StoredText::new("Akiba")?);
            assert_eq!(record.name().to_string(), "Akiba");
            Ok(())
        }),
        (16..32, |record| {
            record.set_sub_name(StoredText::new("Chiyoda")?);
            assert_eq!(record.sub_name().to_string(), "Chiyoda");
            Ok(())
        }),
        (32..40, |record| {
            record.set_callsign(DstarCallsign::new("W1AW")?);
            assert_eq!(record.callsign().as_str(), "W1AW");
            Ok(())
        }),
        (40..48, |record| {
            record.set_gateway(Some(DstarCallsign::DIRECT));
            assert_eq!(record.gateway(), Some(DstarCallsign::DIRECT));
            record.set_gateway(None);
            assert_eq!(record.gateway(), None);
            Ok(())
        }),
        (48..52, |record| {
            record.set_frequency(RepeaterFrequency::new(434_330_000)?)?;
            assert_eq!(record.frequency().as_hz(), 434_330_000);
            Ok(())
        }),
        (52..56, |record| {
            record.set_offset(RepeaterOffset::new(9_400_000)?)?;
            assert_eq!(record.offset().as_hz(), 9_400_000);
            Ok(())
        }),
        (66..67, |record| {
            record.set_utc_offset(UtcOffset::from_minutes(-570)?);
            assert_eq!(record.utc_offset().to_string(), "-09:30");
            Ok(())
        }),
        (67..68, |record| {
            for shift in [
                RepeaterShift::Plus,
                RepeaterShift::Minus,
                RepeaterShift::Off,
            ] {
                record.set_shift(shift);
                assert_eq!(record.shift(), shift);
            }
            Ok(())
        }),
        (70..74, |record| {
            let last = place(5, 149, 299)?;
            record.set_place(Some(last));
            assert_eq!(record.place(), Some(last));
            Ok(())
        }),
        (70..74, |record| {
            record.set_place(None);
            assert_eq!(record.place(), None);
            Ok(())
        }),
        (74..75, |record| {
            for mode in [
                RepeaterMode::Digital,
                RepeaterMode::Fm,
                RepeaterMode::FmNarrow,
            ] {
                record.set_mode(mode);
                assert_eq!(record.mode(), mode);
            }
            Ok(())
        }),
        (75..76, |record| {
            record.set_locked_out(true);
            assert!(record.is_locked_out(), "locked out");
            assert_eq!(record.models(), RepeaterModels::ALL);
            Ok(())
        }),
        (75..76, |record| {
            record.set_models(RepeaterModels::default());
            assert_eq!(record.models(), RepeaterModels::default());
            assert!(!record.is_locked_out(), "still not locked out");
            Ok(())
        }),
    ];
    for (field, set) in setters {
        let mut changed = original.clone();
        set(&mut changed)?;
        assert_confined(&original, &changed, field);
        let read = RepeaterRecord::from_bytes(changed.to_bytes())?;
        assert_eq!(read, Some(changed), "it is a record still");
    }
    Ok(())
}

#[test]
fn a_new_position_keeps_the_other_bits_beside_the_hemispheres() -> TestResult {
    let position = RepeaterPosition {
        accuracy: PositionAccuracy::Exact,
        latitude: Latitude::new(LatitudeHemisphere::South, Coordinate::new(10, 5, 100)?)?,
        longitude: Longitude::new(LongitudeHemisphere::West, Coordinate::new(20, 6, 200)?)?,
    };
    let original = record(AKIHABARA)?;
    let mut edited = original.clone();
    edited.set_position(Some(position));
    assert_confined(&original, &edited, 56..66);
    assert_eq!(edited.position(), Some(position));
    let hemispheres = |record: &RepeaterRecord| record.to_bytes().get(64).copied();
    assert_eq!(hemispheres(&original), Some(0xF3), "north and east");
    assert_eq!(hemispheres(&edited), Some(0xFF), "south and west");
    edited.set_position(original.position());
    assert_eq!(edited, original, "taken back");

    edited.set_position(None);
    assert_eq!(edited.position(), None);
    assert_confined(&original, &edited, 56..66);
    let stored = edited.to_bytes();
    assert_eq!(
        stored.get(56..66),
        Some(&b"\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xF3\0"[..])
    );
    Ok(())
}

#[test]
fn the_models_and_the_lockout_are_bits_of_one_byte() -> TestResult {
    // The other bits are kept, whatever they are.
    for others in [0xE0, 0x20, 0x00] {
        let none = record_with(AKIHABARA, 75, &[others])?;
        assert_eq!(none.models(), RepeaterModels::default(), "{others:#04X}");
        assert!(!none.is_locked_out(), "{others:#04X}");
        for ([th_d74a, th_d74e, th_d74], bits) in [
            ([true, false, false], 0x08),
            ([false, true, false], 0x04),
            ([false, false, true], 0x02),
            ([true, true, true], 0x0E),
        ] {
            let models = RepeaterModels {
                th_d74a,
                th_d74e,
                th_d74,
            };
            let mut edited = none.clone();
            edited.set_models(models);
            edited.set_locked_out(true);
            let expected = record_with(AKIHABARA, 75, &[others | bits | 1])?;
            assert_eq!(edited, expected, "{models:?}");
            assert_eq!(edited.models(), models, "read back");
            edited.set_locked_out(false);
            edited.set_models(RepeaterModels::default());
            assert_eq!(edited, none, "{models:?} taken back");
        }
    }
    Ok(())
}

#[test]
fn an_offset_fits_the_frequency() -> TestResult {
    let megahertz = RepeaterOffset::from_mhz_str;
    let mut record = RepeaterRecord::hotspot(
        DstarCallsign::DIRECT,
        RepeaterFrequency::from_mhz_str("1292")?,
    );
    let wide = megahertz("99.995")?;
    record.set_offset(wide)?;
    let before = record.clone();
    let narrow = RepeaterFrequency::from_mhz_str("499.995")?;
    let refused = RepeaterListError::OffsetTooLarge {
        offset: wide,
        frequency: narrow,
    };
    assert_eq!(record.set_frequency(narrow), Err(refused));
    assert_eq!(record, before, "a refused value changes nothing");

    record.set_offset(RepeaterOffset::ZERO)?;
    record.set_frequency(narrow)?;
    record.set_offset(megahertz("59.995")?)?;
    let result = record.set_offset(megahertz("60")?);
    assert!(
        matches!(result, Err(RepeaterListError::OffsetTooLarge { .. })),
        "{result:?}"
    );
    assert_eq!(record.offset(), megahertz("59.995")?);
    let from_500 = RepeaterFrequency::from_mhz_str("500")?;
    assert_eq!(from_500.max_offset(), wide);
    Ok(())
}

#[test]
fn a_frequency_and_an_offset_are_on_a_step_of_the_radio() -> TestResult {
    for hertz in [30_000, 145_000_000, 145_006_250, 145_012_500, 1_399_995_000] {
        assert_eq!(RepeaterFrequency::new(hertz)?.as_hz(), hertz);
    }
    for hertz in [0, 25_000, 145_001_000, 145_008_333, 1_400_000_000, u32::MAX] {
        let refused = RepeaterListError::Frequency { hertz };
        assert_eq!(RepeaterFrequency::new(hertz), Err(refused));
    }
    for hertz in [0, 5_000, 6_250, 99_995_000] {
        assert_eq!(RepeaterOffset::new(hertz)?.as_hz(), hertz);
    }
    for hertz in [1, 4_999, 100_000_000] {
        let refused = RepeaterListError::Offset { hertz };
        assert_eq!(RepeaterOffset::new(hertz), Err(refused));
    }
    for (text, hertz) in [("448.380", 448_380_000), ("1291", 1_291_000_000)] {
        assert_eq!(RepeaterFrequency::from_mhz_str(text)?.as_hz(), hertz);
    }
    for text in ["448.38 MHz", "5000", "-1", "448.", "448.1234567", ""] {
        let refused = Err(RepeaterListError::InvalidMegahertzText {
            text: text.to_owned(),
        });
        assert_eq!(RepeaterFrequency::from_mhz_str(text), refused);
        assert_eq!(
            RepeaterOffset::from_mhz_str(text),
            Err(RepeaterListError::InvalidMegahertzText {
                text: text.to_owned(),
            })
        );
    }
    assert_eq!(
        RepeaterOffset::from_mhz_str("0.6")?.to_string(),
        "0.600000 MHz"
    );
    Ok(())
}

#[test]
fn a_time_zone_is_quarters_of_an_hour() -> TestResult {
    for (minutes, text) in [
        (-840, "-14:00"),
        (-570, "-09:30"),
        (0, "+00:00"),
        (345, "+05:45"),
        (840, "+14:00"),
    ] {
        let zone = UtcOffset::from_minutes(minutes)?;
        assert_eq!((zone.minutes(), zone.to_string().as_str()), (minutes, text));
    }
    assert_eq!(UtcOffset::default(), UtcOffset::from_minutes(0)?);
    for minutes in [-855, 7, 845, 855, i16::MIN, i16::MAX] {
        let refused = RepeaterListError::UtcOffsetOutOfRange { minutes };
        assert_eq!(UtcOffset::from_minutes(minutes), Err(refused));
    }
    Ok(())
}

#[test]
fn an_area_is_a_part_of_the_one_above_it() -> TestResult {
    let (asia, japan) = (RegionIndex::new(0)?, CountryIndex::new(0)?);
    let kanto = place(0, 0, 0)?;
    for (area, inside, outside) in [
        (
            RepeaterArea::Region(asia),
            vec![kanto, place(0, 5, 80)?],
            vec![place(1, 0, 0)?],
        ),
        (
            RepeaterArea::Country(asia, japan),
            vec![kanto, place(0, 0, 9)?],
            vec![place(0, 1, 0)?, place(1, 0, 0)?],
        ),
        (
            RepeaterArea::Group(kanto),
            vec![kanto],
            vec![place(0, 0, 1)?, place(0, 1, 0)?, place(1, 0, 0)?],
        ),
    ] {
        assert!(inside.into_iter().all(|it| area.contains(it)), "{area:?}");
        assert!(!outside.into_iter().any(|it| area.contains(it)), "{area:?}");
    }
    Ok(())
}
