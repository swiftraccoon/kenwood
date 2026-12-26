use std::fmt::Debug;

use kenwood_card::{Encoding, Row, Table};
use proptest::prelude::*;

use super::*;
use crate::memory::callsign_list::CALLSIGN_LIST_CAPACITY;
use crate::memory::configuration::fixture;
use crate::memory::repeater_list::fixtures::{
    AKIHABARA, BUENOS_AIRES, HAMACYO, OZONDJISSE, REYKJAVIK, bytes,
};
use crate::memory::repeater_list::{CountryIndex, GroupIndex, RegionIndex, VoiceCode};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// Records of a stored repeater list, each with the cells that the radio
/// exported for it in the columns that the hotspot list has too.
const EXPORTED: [(&str, &str); 5] = [
    (
        AKIHABARA,
        "JP1YLA A\tJP1YLA G\tOff\tAkihabara\tTokyo\t434.32\t+\t5\tDigital\tOff\tOff\tApprox.\t35\t41.97\tN\t139\t46.24\tE\t+09:00\tJPN\tJA1\t",
    ),
    (
        HAMACYO,
        "JP1YIU A\tJP1YIU G\tOff\tHamacyo\tTokyo\t434.4\t+\t5\tDigital\tOff\tOff\tExact\t35\t41.2\tN\t139\t47.47\tE\t+09:00\tJPN\tJA1\t",
    ),
    (
        OZONDJISSE,
        "V53DV  C\tV53DV  G\tOff\tFarm Ozondjisse\tErongo\t145.6\t-\t0.6\tDigital\tOff\tOff\tApprox.\t21\t12.95\tS\t16\t17.64\tE\t+01:00\tNAM\tNAM\t",
    ),
    (
        REYKJAVIK,
        "TF3RPI B\tTF3RPI G\tOff\tReykjavik\tCapital\t439.95\t-\t5\tDigital\tOff\tOff\tApprox.\t63\t58.71\tN\t21\t38.02\tW\t+01:00\tISL\tISL\t",
    ),
    (
        BUENOS_AIRES,
        "LU3AOC B\tLU3AOC G\tOff\tBuenos Aires\tBuenos Aires\t434.95\t+\t5\tDigital\tOff\tOff\tApprox.\t34\t36.22\tS\t58\t22.86\tW\t-03:00\tARG\tARG\t",
    ),
];

/// The row of [`AKIHABARA`] in the hotspot list.
const HOTSPOT: &str = EXPORTED[0].1;
/// The row of [`AKIHABARA`] in the repeater list.
const REPEATER: &str = "1\tAsia\t1\tJapan\t1\tJA1 : Kanto\tJP1YLA A\tJP1YLA G\tOff\tAkihabara\tTokyo\t434.32\t+\t5\tDigital\tOff\tOff\tApprox.\t35\t41.97\tN\t139\t46.24\tE\t+09:00\tOn\tOn\tOn\tJPN\tJA1\t";

fn entry(name: &str, callsign: &str, memo: &str) -> Fixture<CallsignEntry> {
    Ok(CallsignEntry::new(
        StoredText::new(name)?,
        StoredCallsign::new(callsign)?,
        StoredText::new(memo)?,
    )?)
}

fn record(hex: &str) -> Fixture<RepeaterRecord> {
    record_with(hex, 0, &[])
}

/// The record that `hex` spells, with these bytes at `offset`.
fn record_with(hex: &str, offset: usize, replacement: &[u8]) -> Fixture<RepeaterRecord> {
    let mut stored = bytes(hex)?;
    let place = stored.get_mut(offset..offset + replacement.len());
    place
        .ok_or("inside the record")?
        .copy_from_slice(replacement);
    RepeaterRecord::from_bytes(stored)?.ok_or_else(|| "a record".into())
}

/// The names and voice codes of the places where the records stand.
fn names() -> Fixture<RepeaterNames> {
    let mut names = RepeaterNames::read(&fixture::standard(0xFF)?)?;
    names.set_region(RegionIndex::new(0)?, StoredText::new("Asia")?);
    names.set_country(CountryIndex::new(0)?, StoredText::new("Japan")?);
    names.set_group(GroupIndex::new(0)?, StoredText::new("JA1 : Kanto")?);
    for (country, code) in [(0, "JPN"), (10, "NAM"), (30, "ISL"), (60, "ARG")] {
        names.set_country_voice(CountryIndex::new(country)?, VoiceCode::new(code)?);
    }
    for (group, code) in [(0, "JA1"), (20, "NAM"), (71, "ISL"), (199, "ARG")] {
        names.set_group_voice(GroupIndex::new(group)?, VoiceCode::new(code)?);
    }
    Ok(names)
}

/// The rows of a file with the header of the list `empty` and these lines.
fn read<R: Row>(mut empty: Table<R>, lines: &[&str]) -> Fixture<Vec<R>> {
    empty.set_encoding(Encoding::Utf8);
    let mut file = empty.to_bytes()?;
    for line in lines {
        file.extend(line.as_bytes());
        file.extend(b"\r\n");
    }
    Ok(Table::parse(&file)?.into_rows())
}

fn hotspot_row(line: &str) -> Fixture<card::HotspotRow> {
    let rows = read(card::HotspotList::new(Vec::new())?, &[line])?;
    rows.into_iter().next().ok_or_else(|| "a row".into())
}

fn repeater_row(line: &str) -> Fixture<card::RepeaterRow> {
    let rows = read(card::RepeaterList::new(Vec::new()), &[line])?;
    rows.into_iter().next().ok_or_else(|| "a row".into())
}

/// `line` with other texts in the cells of these places.
fn changed(line: &str, cells: &[(usize, &str)]) -> String {
    let mut texts: Vec<&str> = line.split('\t').collect();
    for (place, text) in cells {
        if let Some(cell) = texts.get_mut(*place) {
            *cell = text;
        }
    }
    texts.join("\t")
}

/// The places of the bytes that differ between the records.
fn changed_bytes(before: &RepeaterRecord, after: &RepeaterRecord) -> Vec<usize> {
    let (before, after) = (before.to_bytes(), after.to_bytes());
    let bytes = before.iter().zip(&after).enumerate();
    bytes
        .filter(|(_, (before, after))| before != after)
        .map(|(place, _)| place)
        .collect()
}

#[test]
fn a_callsign_list_goes_into_a_file_and_back() -> TestResult {
    let list = CallsignList::from_entries(vec![
        entry("REF001 C", "REF001CL", "Link reflector 1 C")?,
        entry("J\u{fc}rgen", "N0CALL", "")?,
        entry("", "CQCQCQ", "Thirty-two characters of memo!!!")?,
        entry("\u{15a}wi\u{119}to", "W1 B", "")?,
        entry("", "", "")?,
    ])?;
    let mut file = list.to_card()?;
    assert_eq!(file.encoding(), Encoding::Utf16Le, "as the radio writes it");
    assert_eq!(CallsignList::from_card(&file)?, list, "read back");
    assert_eq!(
        card_callsigns::CallsignList::try_from(&list)?,
        file,
        "by the trait"
    );
    assert_eq!(CallsignList::try_from(&file)?, list, "back by the trait");
    file.set_encoding(Encoding::Utf8);
    assert_eq!(
        String::from_utf8(file.to_bytes()?)?,
        "Name\tCallsign\tMemo\r\n\
         REF001 C\tREF001CL\tLink reflector 1 C\r\n\
         J\u{fc}rgen\tN0CALL\t\r\n\
         \tCQCQCQ\tThirty-two characters of memo!!!\r\n\
         \u{15a}wi\u{119}to\tW1 B\t\r\n\
         \t\t\r\n",
        "a row for each entry"
    );
    Ok(())
}

#[test]
fn callsign_rows_have_the_order_of_the_display_and_fill_the_slots_from_0() -> TestResult {
    let mut memory = fixture::standard(0xFF)?;
    // The first entry is in slot 7, and the second in slot 3.
    for (slot, name, links) in [
        (7, "First", [0xFF, 0xFF, 3, 0]),
        (3, "Second", [7, 0, 0xFF, 0xFF]),
    ] {
        let mut stored = entry(name, "W1AW", "")?.to_bytes();
        *stored.last_chunk_mut().ok_or("the links")? = links;
        memory.put(0x2_5000 + 64 * slot, &stored)?;
    }
    memory.put(0x4_93F4, &[7, 0, 3, 0])?;
    let list = CallsignList::read(&memory)?;
    let file = list.to_card()?;
    let names: Vec<&str> = file.rows().iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["First", "Second"], "the order of the display");
    let stored = CallsignList::from_card(&file)?;
    let slots: Vec<(u16, String)> = stored
        .iter()
        .map(|(slot, entry)| (slot.index(), entry.name().to_string()))
        .collect();
    let expected = [(0, "First".to_owned()), (1, "Second".to_owned())];
    assert_eq!(slots, expected, "the slots from 0 on");
    Ok(())
}

#[test]
fn a_callsign_row_that_the_radio_cannot_store_is_refused_with_its_line() -> TestResult {
    let at_most_8 = "a callsign of at most 8 characters";
    for (line, column, text, expected) in [
        (
            "Seventeen letters\tW1AW\t",
            "Name",
            "Seventeen letters",
            IN_16_BYTES,
        ),
        ("\u{200}\tW1AW\t", "Name", "\u{200}", IN_16_BYTES),
        ("A\tN0CALL/P9\t", "Callsign", "N0CALL/P9", at_most_8),
        ("A\tN0\u{e9}\t", "Callsign", "N0\u{e9}", at_most_8),
        ("A\tW1AW\t\u{200}", "Memo", "\u{200}", IN_32_BYTES),
        ("\"A\"\tW1AW\t", "Name", "A", WITHOUT_QUOTES),
        ("A\tW1\"AW\t", "Callsign", "W1\"AW", WITHOUT_QUOTES),
        (
            "A\tW1AW\t\"5\"\" long\"",
            "Memo",
            "5\" long",
            WITHOUT_QUOTES,
        ),
        ("A\"\tN0CALL/P9\t", "Name", "A\"", WITHOUT_QUOTES),
    ] {
        let file = format!("Name\tCallsign\tMemo\r\nClub\tN0CALL\t\r\n{line}\r\n");
        let list = card_callsigns::CallsignList::parse(file.as_bytes())?;
        let refused = Unrecognized {
            line: 3,
            column,
            text: text.to_owned(),
            expected,
        };
        assert_eq!(
            CallsignList::from_card(&list),
            Err(refused.into()),
            "{line:?}"
        );
    }
    Ok(())
}

#[test]
fn an_entry_with_a_double_quote_is_refused_with_its_line() -> TestResult {
    for (quoted, column, text) in [
        (entry("Say \"hi\"", "N0CALL", "")?, "Name", "Say \"hi\""),
        (entry("A", "N0\"CALL", "")?, "Callsign", "N0\"CALL"),
        (entry("A", "N0CALL", "5\"")?, "Memo", "5\""),
    ] {
        let list = CallsignList::from_entries(vec![entry("Club", "W1AW", "")?, quoted])?;
        let refused = Unrecognized {
            line: 3,
            column,
            text: text.to_owned(),
            expected: WITHOUT_QUOTES,
        };
        assert_eq!(list.to_card(), Err(refused.into()), "{text}");
    }
    Ok(())
}

#[test]
fn the_memory_has_a_slot_for_every_row_of_a_full_file() -> TestResult {
    let row = CallsignRow {
        name: ListText::default(),
        callsign: Field::new("W1AW".parse()?),
        memo: ListText::default(),
    };
    let full = usize::from(CALLSIGN_LIST_CAPACITY);
    let file = card_callsigns::CallsignList::new(vec![row; full])?;
    assert_eq!(CallsignList::from_card(&file)?.len(), full, "callsigns");

    let names = names()?;
    let hotspots = RepeaterListKind::Hotspot;
    let full = usize::from(hotspots.capacity());
    let list = RepeaterList::from_records(hotspots, vec![record(AKIHABARA)?; full])?;
    assert_eq!(list.to_hotspot_list(&names)?.rows().len(), full, "hotspots");
    Ok(())
}

#[test]
fn a_record_has_the_row_that_the_radio_exported() -> TestResult {
    let names = names()?;
    for (hex, line) in EXPORTED {
        let row = record(hex)?.to_hotspot_row(&names)?;
        assert_eq!(row, hotspot_row(line)?, "{line}");
        let list = card::HotspotList::new(vec![row])?;
        list.check()?;
    }
    Ok(())
}

#[test]
fn hotspot_rows_have_the_order_of_the_list() -> TestResult {
    let names = names()?;
    let kind = RepeaterListKind::Hotspot;
    let list = RepeaterList::from_records(kind, vec![record(OZONDJISSE)?, record(AKIHABARA)?])?;
    let rows = list.to_hotspot_list(&names)?.into_rows();
    let order: Vec<&str> = rows.iter().map(|row| row.repeater.name.as_str()).collect();
    assert_eq!(
        order,
        ["Farm Ozondjisse", "Akihabara"],
        "the order of the chain"
    );

    let unlike = record_with(AKIHABARA, 74, &[1])?;
    let list = RepeaterList::from_records(kind, vec![record(OZONDJISSE)?, unlike])?;
    let refused = list.to_hotspot_list(&names);
    let expected = CardRowError::Record {
        slot: RepeaterSlot::new(kind, 1)?,
        source: Box::new(CardRowError::UnobservedByte {
            offset: 74,
            value: 1,
        }),
    };
    assert_eq!(refused, Err(expected), "the slot is named");

    let [repeater, hotspot] = [RepeaterListKind::Repeater, kind];
    let refused = RepeaterList::new(repeater).to_hotspot_list(&names);
    assert_eq!(refused, Err(CardRowError::OtherList { kind: repeater }));
    let refused = RepeaterList::new(hotspot).to_repeater_list(&names);
    assert_eq!(refused, Err(CardRowError::OtherList { kind: hotspot }));
    Ok(())
}

#[test]
fn a_repeater_list_goes_into_a_file() -> TestResult {
    let names = names()?;
    let kind = RepeaterListKind::Repeater;
    let list = RepeaterList::from_records(kind, vec![record(BUENOS_AIRES)?, record(AKIHABARA)?])?;
    let file = list.to_repeater_list(&names)?;
    let expected =
        [record(BUENOS_AIRES)?, record(AKIHABARA)?].map(|record| record.to_repeater_row(&names));
    let expected = expected.into_iter().collect::<Result<Vec<_>, _>>()?;
    assert_eq!(file.rows(), expected, "in the order of the list");
    assert_eq!(file.encoding(), Encoding::Utf16Le, "as the radio writes it");
    Ok(())
}

#[test]
fn a_record_unlike_the_exported_ones_has_no_row_and_takes_none() -> TestResult {
    let names = names()?;
    let row = hotspot_row(HOTSPOT)?;
    for (offset, value) in [
        (64, 0xF2),
        (64, 0xE3),
        (68, 0x00),
        (69, 0xFE),
        (74, 0x01),
        (75, 0xEF),
        (75, 0xCE),
    ] {
        let mut unlike = record_with(AKIHABARA, offset, &[value])?;
        let refused = CardRowError::UnobservedByte { offset, value };
        let case = format!("byte {offset} with {value:#04X}");
        assert_eq!(
            unlike.to_hotspot_row(&names),
            Err(refused.clone()),
            "{case}"
        );
        assert_eq!(
            unlike.to_repeater_row(&names),
            Err(refused.clone()),
            "{case}"
        );
        let before = unlike.clone();
        assert_eq!(
            unlike.apply_hotspot_row(&row, &names),
            Err(refused),
            "{case}"
        );
        assert_eq!(unlike, before, "{case}: nothing is stored");
    }
    for (offset, value) in [(64, 0xF7), (64, 0xFB), (75, 0xE0), (75, 0xE2)] {
        let like = record_with(AKIHABARA, offset, &[value])?;
        let row = like.to_hotspot_row(&names);
        assert!(row.is_ok(), "sides and models may differ: {row:?}");
    }
    for (offset, value) in [(65, 0), (65, 3), (67, 0), (67, 3)] {
        let mut unnamed = record_with(AKIHABARA, offset, &[value])?;
        let refused = CardRowError::UnobservedByte { offset, value };
        assert_eq!(
            unnamed.to_hotspot_row(&names),
            Err(refused),
            "byte {offset}"
        );
        unnamed.apply_hotspot_row(&row, &names)?;
        assert_eq!(unnamed, record(AKIHABARA)?, "the row has this value");
    }
    Ok(())
}

#[test]
fn a_record_without_a_place_has_no_row_and_takes_none() -> TestResult {
    let names = names()?;
    let row = repeater_row(REPEATER)?;
    for (offset, none, place) in [
        (70, &[0xFF][..], "world region"),
        (71, &[0xFF], "country"),
        (72, &[0xFF, 0xFF], "group"),
    ] {
        let mut nowhere = record_with(AKIHABARA, offset, none)?;
        let refused = CardRowError::NoPlace { place };
        assert_eq!(
            nowhere.to_repeater_row(&names),
            Err(refused.clone()),
            "{place}"
        );
        let before = nowhere.clone();
        assert_eq!(
            nowhere.apply_repeater_row(&row, &names),
            Err(refused.clone()),
            "{place}"
        );
        assert_eq!(nowhere, before, "{place}: nothing is stored");
        // The hotspot list has no column for the world region.
        let hotspot = nowhere.to_hotspot_row(&names);
        assert_eq!(
            hotspot.err(),
            (place != "world region").then_some(refused),
            "{place}"
        );
    }
    Ok(())
}

#[test]
fn a_text_with_a_double_quote_has_no_row() -> TestResult {
    let names = names()?;
    for (offset, column, text) in [
        (0, "Name", "Aki\"abara"),
        (16, "Sub Name", "Aki\"o"),
        (32, "Callsign", "Aki\"LA A"),
        (40, "Gateway", "Aki\"LA G"),
    ] {
        let quoted = record_with(AKIHABARA, offset, b"Aki\"")?;
        let refused = CardRowError::Cell {
            column,
            text: text.to_owned(),
            expected: WITHOUT_QUOTES,
        };
        let row = quoted.to_hotspot_row(&names);
        assert_eq!(row.map(|row| row.repeater), Err(refused), "{column}");
    }
    let mut names = names;
    names.set_region(RegionIndex::new(0)?, StoredText::new("\"Asia\"")?);
    let refused = CardRowError::Cell {
        column: "World Region",
        text: "\"Asia\"".to_owned(),
        expected: WITHOUT_QUOTES,
    };
    let row = record(AKIHABARA)?.to_repeater_row(&names);
    assert_eq!(row, Err(refused), "the name of a place");
    Ok(())
}

#[test]
fn a_row_changes_the_bytes_of_its_columns_only() -> TestResult {
    let names = names()?;
    let row = hotspot_row(
        "N0CALL B\tN0CALL G\tOff\tHilltop\tNewington\t441.7\t-\t1.6\tDigital\tOff\tOff\tExact\t41\t30\tS\t72\t15.5\tW\t-05:00\tJPN\tJA1\t",
    )?;
    let before = record(AKIHABARA)?;
    let mut after = before.clone();
    after.apply_hotspot_row(&row, &names)?;
    assert_eq!(
        after.to_hotspot_row(&names)?,
        row,
        "the record holds the row"
    );
    assert_eq!(after.callsign().text(), "N0CALL B", "callsign");
    assert_eq!(after.gateway().text(), "N0CALL G", "gateway");
    assert_eq!(after.name().to_string(), "Hilltop", "name");
    assert_eq!(after.sub_name().to_string(), "Newington", "sub name");
    assert_eq!(after.frequency().hertz(), 441_700_000, "frequency");
    assert_eq!(after.offset().hertz(), 1_600_000, "offset");
    assert_eq!(after.shift(), RepeaterShift::Minus, "shift");
    assert_eq!(after.utc_offset().minutes(), -300, "time zone");
    let position = RepeaterPosition {
        accuracy: PositionAccuracy::Exact,
        latitude: Latitude::new(LatitudeHemisphere::South, Coordinate::new(41, 30, 0)?)?,
        longitude: Longitude::new(LongitudeHemisphere::West, Coordinate::new(72, 15, 5000)?)?,
    };
    assert_eq!(after.position(), position, "position");
    let written = changed_bytes(&before, &after);
    assert!(
        written.iter().all(|place| *place < 68),
        "bytes 68 to 79 have no column: {written:?}"
    );
    Ok(())
}

#[test]
fn a_repeater_row_has_the_places_and_models_of_its_record() -> TestResult {
    let names = names()?;
    let row = record(AKIHABARA)?.to_repeater_row(&names)?;
    assert_eq!(row, repeater_row(REPEATER)?, "the row of the record");
    card::RepeaterList::new(vec![row]).check()?;
    let row = record(BUENOS_AIRES)?.to_repeater_row(&names)?;
    let numbers = [&row.world_region, &row.country, &row.group].map(|place| place.number.text());
    assert_eq!(numbers, ["5", "61", "200"], "one more than the indexes");
    let models = record(HAMACYO)?.to_repeater_row(&names)?.models;
    let cells = [&models.th_d74a, &models.th_d74e, &models.th_d74].map(Field::text);
    assert_eq!(cells, ["On", "Off", "On"], "the models of the record");
    Ok(())
}

#[test]
fn a_repeater_row_changes_the_models_too() -> TestResult {
    let names = names()?;
    // A number can be written with a zero in front.
    let line = changed(
        REPEATER,
        &[(0, "01"), (9, "Akiba"), (25, "Off"), (27, "Off")],
    );
    let mut stored = record(AKIHABARA)?;
    stored.apply_repeater_row(&repeater_row(&line)?, &names)?;
    let expected = RepeaterModels {
        th_d74a: false,
        th_d74e: true,
        th_d74: false,
    };
    assert_eq!(stored.models(), expected, "models");
    assert_eq!(stored.name().to_string(), "Akiba", "name");
    let mut models_only = record(AKIHABARA)?;
    models_only.set_models(expected);
    let name = changed_bytes(&models_only, &stored);
    assert_eq!(name, [3, 5, 6, 7, 8], "nothing but the models and the name");
    Ok(())
}

#[test]
fn a_row_for_another_place_is_refused() -> TestResult {
    let names = names()?;
    for (place, column, text, record_text) in [
        (0, "Wn", "2", "1"),
        (1, "World Region", "ISL", "Asia"),
        (2, "Cn", "2", "1"),
        (3, "Country", "ISL", "Japan"),
        (4, "Gn", "2", "1"),
        (5, "Group", "ISL", "JA1 : Kanto"),
        (28, "Aux 1", "ISL", "JPN"),
        (29, "Aux 2", "ISL", "JA1"),
    ] {
        let line = changed(REPEATER, &[(place, text), (9, "Akiba"), (26, "Off")]);
        let mut stored = record(AKIHABARA)?;
        let refused = CardRowError::OtherPlace {
            column,
            row: text.to_owned(),
            record: record_text.to_owned(),
        };
        let result = stored.apply_repeater_row(&repeater_row(&line)?, &names);
        assert_eq!(result, Err(refused), "{column}");
        assert_eq!(stored, record(AKIHABARA)?, "{column}: nothing is stored");
    }
    Ok(())
}

#[test]
fn a_cell_that_a_record_cannot_hold_is_refused() -> TestResult {
    let names = names()?;
    let callsign = "a callsign of at most 8 characters";
    let megahertz = "megahertz, such as `434.32`";
    let zone = "an offset from UTC in quarters of an hour, such as `+09:00`";
    for (place, text, column, expected) in [
        (2, "x", "Cn", "a number from 1 to 65535"),
        (6, "JP1YLA AB", "Callsign", callsign),
        (6, "JP1\"", "Callsign", WITHOUT_QUOTES),
        (7, "JP1\u{e9}", "Gateway", callsign),
        (8, "On", "Lockout", "`Off`"),
        (9, "Akihabara Station", "Name", IN_16_BYTES),
        (10, "To\"kyo", "Sub Name", WITHOUT_QUOTES),
        (10, "\u{100}", "Sub Name", IN_16_BYTES),
        (11, "448.", "Frequency", megahertz),
        (11, "", "Frequency", megahertz),
        (12, "Off", "Shift", "`+` or `-`"),
        (12, "up", "Shift", "`+` or `-`"),
        (13, "0,6", "Offset", megahertz),
        (14, "Analog", "Mode", "`Digital`"),
        (15, "88.5", "Uplink Tone", "`Off`"),
        (16, "On", "Downlink Tone", "`Off`"),
        (17, "Invalid", "Position", "`Approx.` or `Exact`"),
        (18, "91", "Lat DD", "at most 90 degrees, with the minutes"),
        (18, "90", "Lat DD", "at most 90 degrees, with the minutes"),
        (19, "60", "Lat MM.mm", "minutes below 60, such as `41.97`"),
        (20, "n", "N/S", "`N` or `S`"),
        (
            21,
            "180",
            "Lon DDD",
            "at most 180 degrees, with the minutes",
        ),
        (21, "181", "Lon DDD", "whole degrees, up to 90 or 180"),
        (
            22,
            "46.12345",
            "Lon MM.mm",
            "minutes below 60, such as `41.97`",
        ),
        (23, "East", "E/W", "`E` or `W`"),
        (24, "+09:10", "Time Zone", zone),
        (24, "9:00", "Time Zone", zone),
        (25, "Yes", "TH-D74A", "`Off` or `On`"),
        (26, "", "TH-D74E", "`Off` or `On`"),
        (27, "on", "TH-D74", "`Off` or `On`"),
        (30, "x", "Aux 3", "nothing"),
    ] {
        let line = changed(REPEATER, &[(place, text)]);
        let mut stored = record(HAMACYO)?;
        let refused = CardRowError::Cell {
            column,
            text: text.to_owned(),
            expected,
        };
        let result = stored.apply_repeater_row(&repeater_row(&line)?, &names);
        assert_eq!(result, Err(refused), "{column} {text:?}");
        assert_eq!(stored, record(HAMACYO)?, "{column}: nothing is stored");
    }
    Ok(())
}

fn to_test_err(error: impl Debug) -> TestCaseError {
    TestCaseError::fail(format!("{error:?}"))
}

/// Text that is stored in up to 16 bytes, without a double quote.
fn arb_text() -> impl Strategy<Value = StoredText<16>> {
    let character = prop_oneof![0x20_u32..0x7F, 0xA0_u32..=0xFF, 0x101_u32..=0x1FF];
    let character = character.prop_filter_map("no quote", |code| {
        char::from_u32(code).filter(|character| *character != '"')
    });
    let text = proptest::collection::vec(character, 0..=16);
    text.prop_filter_map("16 bytes", |text| {
        StoredText::new(&text.into_iter().collect::<String>()).ok()
    })
}

fn arb_callsign() -> impl Strategy<Value = StoredCallsign> {
    "[ !#-~]{0,8}".prop_filter_map("a callsign", |text| StoredCallsign::new(&text).ok())
}

fn arb_megahertz() -> impl Strategy<Value = RepeaterFrequency> {
    (0..u32::MAX).prop_filter_map("a frequency", |hertz| RepeaterFrequency::new(hertz).ok())
}

fn arb_position() -> impl Strategy<Value = RepeaterPosition> {
    let accuracy = prop_oneof![
        Just(PositionAccuracy::Approximate),
        Just(PositionAccuracy::Exact)
    ];
    let north = prop_oneof![
        Just(LatitudeHemisphere::North),
        Just(LatitudeHemisphere::South)
    ];
    let east = prop_oneof![
        Just(LongitudeHemisphere::East),
        Just(LongitudeHemisphere::West)
    ];
    let angle = |degrees: u8| (0..=degrees, 0..60_u8, 0..10_000_u16);
    let angles = (north, angle(90), east, angle(180));
    (accuracy, angles).prop_filter_map("a position", |(accuracy, angles)| {
        let (north, (degrees, minutes, parts), east, (east_degrees, east_minutes, east_parts)) =
            angles;
        let latitude = Coordinate::new(degrees, minutes, parts).ok()?;
        let longitude = Coordinate::new(east_degrees, east_minutes, east_parts).ok()?;
        Some(RepeaterPosition {
            accuracy,
            latitude: Latitude::new(north, latitude).ok()?,
            longitude: Longitude::new(east, longitude).ok()?,
        })
    })
}

/// A record in the place of [`AKIHABARA`], with any value that a column has.
fn arb_record() -> impl Strategy<Value = RepeaterRecord> {
    let shift = prop_oneof![Just(RepeaterShift::Minus), Just(RepeaterShift::Plus)];
    let zone = (-56_i16..=56).prop_filter_map("a time zone", |quarters| {
        UtcOffset::from_minutes(quarters * 15).ok()
    });
    let texts = (arb_text(), arb_text(), arb_callsign(), arb_callsign());
    let numbers = (arb_megahertz(), arb_megahertz(), shift, zone);
    let models = any::<[bool; 3]>();
    (texts, numbers, arb_position(), models).prop_filter_map(
        "a record",
        |(texts, numbers, position, [th_d74a, th_d74e, th_d74])| {
            let (name, sub_name, callsign, gateway) = texts;
            let (frequency, offset, shift, zone) = numbers;
            let mut record = record(AKIHABARA).ok()?;
            record.set_name(name);
            record.set_sub_name(sub_name);
            record.set_callsign(callsign).ok()?;
            record.set_gateway(gateway).ok()?;
            record.set_frequency(frequency);
            record.set_offset(offset);
            record.set_shift(shift);
            record.set_position(position);
            record.set_utc_offset(zone);
            record.set_models(RepeaterModels {
                th_d74a,
                th_d74e,
                th_d74,
            });
            Some(record)
        },
    )
}

proptest! {
    #[test]
    fn what_a_record_holds_goes_through_a_file(original in arb_record()) {
        let names = names().map_err(to_test_err)?;
        let row = original.to_repeater_row(&names).map_err(to_test_err)?;
        let file = card::RepeaterList::new(vec![row]).to_bytes().map_err(to_test_err)?;
        let read = card::RepeaterList::parse(&file).map_err(to_test_err)?;
        let mut stored = record(AKIHABARA).map_err(to_test_err)?;
        for row in read.rows() {
            stored.apply_repeater_row(row, &names).map_err(to_test_err)?;
        }
        prop_assert_eq!(&stored, &original, "from the repeater list");

        let row = original.to_hotspot_row(&names).map_err(to_test_err)?;
        let mut stored = record(AKIHABARA).map_err(to_test_err)?;
        stored.apply_hotspot_row(&row, &names).map_err(to_test_err)?;
        stored.set_models(original.models());
        prop_assert_eq!(stored, original, "from the hotspot list");
    }
}
