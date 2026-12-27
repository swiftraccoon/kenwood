use std::fmt::Debug;

use kenwood_card::{Encoding, Row, Table};
use proptest::prelude::*;

use super::*;
use crate::memory::callsign_list::CALLSIGN_LIST_CAPACITY;
use crate::memory::configuration::fixture::{filled, standard};
use crate::memory::repeater_list::RepeaterSlot;
use crate::memory::repeater_list::fixtures::{
    AKIHABARA, BUENOS_AIRES, HAMACYO, OZONDJISSE, REYKJAVIK, bytes,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// The first line of the file that the radio writes for the repeater list.
const HEADER: &str = "Wn\tWorld Region\tCn\tCountry\tGn\tGroup\tCallsign\tGateway\tLockout\tName\tSub Name\tFrequency\tShift\tOffset\tMode\tUplink Tone\tDownlink Tone\tPosition\tLat DD\tLat MM.mm\tN/S\tLon DDD\tLon MM.mm\tE/W\tTime Zone\tTH-D74A\tTH-D74E\tTH-D74\tAux 1\tAux 2\tAux 3";

/// Repeaters of a stored list, each with the line that the radio exported for
/// it.
const EXPORTED: [(&str, &str); 5] = [
    (
        AKIHABARA,
        "1\tAsia\t1\tJapan\t1\tJA1 : Kanto\tJP1YLA A\tJP1YLA G\tOff\tAkihabara\tTokyo\t434.32\t+\t5\tDigital\tOff\tOff\tApprox.\t35\t41.97\tN\t139\t46.24\tE\t+09:00\tOn\tOn\tOn\tJPN\tJA1\t",
    ),
    (
        HAMACYO,
        "1\tAsia\t1\tJapan\t1\tJA1 : Kanto\tJP1YIU A\tJP1YIU G\tOff\tHamacyo\tTokyo\t434.4\t+\t5\tDigital\tOff\tOff\tExact\t35\t41.2\tN\t139\t47.47\tE\t+09:00\tOn\tOff\tOn\tJPN\tJA1\t",
    ),
    (
        OZONDJISSE,
        "2\tAfrica\t11\tNamibia\t21\tNamibia\tV53DV  C\tV53DV  G\tOff\tFarm Ozondjisse\tErongo\t145.6\t-\t0.6\tDigital\tOff\tOff\tApprox.\t21\t12.95\tS\t16\t17.64\tE\t+01:00\tOn\tOn\tOn\tNAM\tNAM\t",
    ),
    (
        REYKJAVIK,
        "3\tEurope\t31\tIceland\t72\tIceland\tTF3RPI B\tTF3RPI G\tOff\tReykjavik\tCapital\t439.95\t-\t5\tDigital\tOff\tOff\tApprox.\t63\t58.71\tN\t21\t38.02\tW\t+01:00\tOn\tOn\tOn\tISL\tISL\t",
    ),
    (
        BUENOS_AIRES,
        "5\tSouth America\t61\tArgentina\t200\tArgentina\tLU3AOC B\tLU3AOC G\tOff\tBuenos Aires\tBuenos Aires\t434.95\t+\t5\tDigital\tOff\tOff\tApprox.\t34\t36.22\tS\t58\t22.86\tW\t-03:00\tOn\tOn\tOn\tARG\tARG\t",
    ),
];

/// The line of [`AKIHABARA`].
const LINE: &str = EXPORTED[0].1;

fn record(hex: &str) -> Fixture<RepeaterRecord> {
    record_with(hex, 0, &[])
}

/// The record that `hex` spells, with other bytes at `offset`.
fn record_with(hex: &str, offset: usize, others: &[u8]) -> Fixture<RepeaterRecord> {
    let mut stored = bytes(hex)?;
    stored
        .get_mut(offset..offset + others.len())
        .ok_or("inside the record")?
        .copy_from_slice(others);
    RepeaterRecord::from_bytes(stored)?.ok_or_else(|| "a record".into())
}

/// The names and voice codes of the places where the exported repeaters are.
fn names() -> Fixture<RepeaterNames> {
    let mut names = RepeaterNames::new();
    for (region, name) in [
        (0, "Asia"),
        (1, "Africa"),
        (2, "Europe"),
        (4, "South America"),
    ] {
        names.set_region(RegionIndex::new(region)?, StoredText::new(name)?);
    }
    for (country, name, code) in [
        (0, "Japan", "JPN"),
        (10, "Namibia", "NAM"),
        (30, "Iceland", "ISL"),
        (60, "Argentina", "ARG"),
    ] {
        let country = CountryIndex::new(country)?;
        names.set_country(country, StoredText::new(name)?);
        names.set_country_voice(country, VoiceCode::new(code)?);
    }
    for (group, name, code) in [
        (0, "JA1 : Kanto", "JA1"),
        (20, "Namibia", "NAM"),
        (71, "Iceland", "ISL"),
        (199, "Argentina", "ARG"),
    ] {
        let group = GroupIndex::new(group)?;
        names.set_group(group, StoredText::new(name)?);
        names.set_group_voice(group, VoiceCode::new(code)?);
    }
    Ok(names)
}

fn entry(name: &str, callsign: &str, memo: &str) -> Fixture<CallsignEntry> {
    Ok(CallsignEntry::new(
        StoredText::new(name)?,
        DstarCallsign::new(callsign)?,
        StoredText::new(memo)?,
    ))
}

/// The file with the header of the list `empty` and these lines.
fn file_of<R: Row>(mut empty: Table<R>, lines: &[&str]) -> Fixture<Table<R>> {
    empty.set_encoding(Encoding::Utf8);
    let mut file = empty.to_bytes()?;
    for line in lines {
        file.extend(line.as_bytes());
        file.extend(b"\r\n");
    }
    Ok(Table::parse(&file)?)
}

fn repeaters(lines: &[&str]) -> Fixture<card::RepeaterList> {
    file_of(card::RepeaterList::new(Vec::new()), lines)
}

fn hotspots(lines: &[&str]) -> Fixture<card::HotspotList> {
    file_of(card::HotspotList::new(Vec::new())?, lines)
}

fn callsigns(lines: &[&str]) -> Fixture<card_callsigns::CallsignList> {
    file_of(card_callsigns::CallsignList::new(Vec::new())?, lines)
}

/// The lines of a file below the first one.
fn lines<R: Row + Clone>(file: &Table<R>) -> Fixture<Vec<String>> {
    let mut file = file.clone();
    file.set_encoding(Encoding::Utf8);
    let text = String::from_utf8(file.to_bytes()?)?;
    Ok(text.lines().skip(1).map(str::to_owned).collect())
}

/// `line` with other texts in the cells of these columns, counted from 0.
fn changed(line: &str, cells: &[(usize, &str)]) -> String {
    let mut texts: Vec<&str> = line.split('\t').collect();
    for (column, text) in cells {
        if let Some(cell) = texts.get_mut(*column) {
            *cell = text;
        }
    }
    texts.join("\t")
}

/// The line of a repeater in a list of hotspots, which has neither its place
/// nor its models, and nothing in the `Aux` columns.
fn hotspot_line(line: &str) -> String {
    let cells: Vec<&str> = line.split('\t').skip(6).take(19).collect();
    format!("{}\t\t\t", cells.join("\t"))
}

fn imported_repeaters(memory: &Configuration) -> Result<RepeaterList, NotRead> {
    RepeaterList::read(memory, RepeaterListKind::Repeater)
}

fn imported_hotspots(memory: &Configuration) -> Result<RepeaterList, NotRead> {
    RepeaterList::read(memory, RepeaterListKind::Hotspot)
}

#[test]
fn a_file_of_repeaters_has_the_bytes_of_the_radios_own() -> TestResult {
    let records = EXPORTED.into_iter().map(|(hex, _)| record(hex));
    let records = records.collect::<Fixture<Vec<_>>>()?;
    let list = RepeaterList::from_records(RepeaterListKind::Repeater, records)?;
    let file = list.to_repeater_list(&names()?)?;
    file.check()?;
    // UTF-16 with a byte-order mark, and CR LF behind every line.
    let mut text = "\u{feff}".to_owned();
    for line in std::iter::once(HEADER).chain(EXPORTED.map(|(_, line)| line)) {
        text.push_str(line);
        text.push_str("\r\n");
    }
    let expected: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(file.to_bytes()?, expected);

    let mut memory = standard(0xFF)?;
    let import = memory.import_repeaters(&Table::parse(&expected)?)?;
    let all = ListImport {
        stored: 5,
        ..ListImport::default()
    };
    assert_eq!(import, all);
    assert_eq!(imported_repeaters(&memory)?, list, "every byte is back");
    assert_eq!(RepeaterNames::read(&memory)?, names()?);
    Ok(())
}

#[test]
fn a_line_of_a_hotspot_says_nothing_of_a_place() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let mut records = Vec::new();
    let mut expected = Vec::new();
    for (hex, line) in EXPORTED {
        records.push(record(hex)?);
        expected.push(hotspot_line(line));
    }
    let file = RepeaterList::from_records(kind, records.clone())?.to_hotspot_list()?;
    file.check()?;
    assert_eq!(file.encoding(), Encoding::Utf16Le, "as the radio writes it");
    assert_eq!(lines(&file)?, expected);

    for record in &mut records {
        record.set_place(None);
        record.set_models(RepeaterModels::ALL);
    }
    let list = RepeaterList::from_records(kind, records)?;
    assert_eq!(lines(&list.to_hotspot_list()?)?, expected, "nor needs one");
    let mut memory = standard(0xFF)?;
    let import = memory.import_hotspots(&file)?;
    assert_eq!((import.stored, import.skipped), (5, vec![]));
    assert_eq!(imported_hotspots(&memory)?, list);
    Ok(())
}

#[test]
fn every_value_that_a_record_can_have_has_its_cell() -> TestResult {
    let nowhere = [
        (17, "Invalid"),
        (18, ""),
        (19, ""),
        (20, ""),
        (21, ""),
        (22, ""),
        (23, ""),
    ];
    for (offset, others, cells) in [
        (0, &b"Aki\""[..], &[(9, "Aki\"abara")][..]),
        (0, &[0], &[(9, "")]),
        (40, &[0; 8], &[(7, "")]),
        (40, b"DIRECT  ", &[(7, "DIRECT  ")]),
        (48, &433_612_500_u32.to_le_bytes(), &[(11, "433.6125")]),
        (52, &[0; 4], &[(13, "0")]),
        (57, &[7], &[(19, "7.97")]),
        (58, &9_999_u16.to_le_bytes(), &[(19, "41.99")]),
        (58, &100_u16.to_le_bytes(), &[(19, "41.01")]),
        (58, &99_u16.to_le_bytes(), &[(19, "41")]),
        (64, &[0xF7], &[(20, "S")]),
        (64, &[0xFB], &[(23, "W")]),
        (65, &[0], &nowhere),
        (65, &[2], &[(17, "Exact")]),
        (66, &[36], &[(24, "-05:00")]),
        (67, &[0], &[(12, "Off")]),
        (67, &[1], &[(12, "-")]),
        (74, &[1], &[(14, "FM")]),
        (74, &[2], &[(14, "FM-N")]),
        (75, &[0xEF], &[(8, "On")]),
        (75, &[0xE8], &[(26, "Off"), (27, "Off")]),
    ] {
        let record = record_with(AKIHABARA, offset, others)?;
        let row = record.to_repeater_row(&names()?)?;
        let file = card::RepeaterList::new(vec![row]);
        file.check()?;
        let expected = changed(LINE, cells);
        assert_eq!(
            lines(&file)?,
            [expected.as_str()],
            "{others:02X?} at {offset}"
        );
        let row = record.to_hotspot_row();
        let file = card::HotspotList::new(vec![row])?;
        assert_eq!(lines(&file)?, [hotspot_line(&expected)]);
    }
    Ok(())
}

#[test]
fn a_row_is_stored_with_the_bytes_that_the_radio_gives_it() -> TestResult {
    let line = "N0CALL B\t\tOn\tHilltop\tNewington\t441.7\t-\t1.6\tFM\tOff\tOff\tExact\t41\t30\tS\t72\t15.5\tW\t-05:00\t\t\t";
    let mut memory = standard(0xFF)?;
    assert_eq!(memory.import_hotspots(&hotspots(&[line])?)?.stored, 1);
    let mut expected = [0; 80];
    for (offset, value) in [
        (0, &b"Hilltop"[..]),
        (16, b"Newington"),
        (32, b"N0CALL B"),
        (48, &441_700_000_u32.to_le_bytes()),
        (52, &1_600_000_u32.to_le_bytes()),
        (56, &[41, 30, 0, 0, 72, 15, 0x88, 0x13]),
        (64, &[0xFF, 2, 36, 1]),
        (68, &[0xFF; 6]),
        (74, &[1, 0xEF]),
        (76, &[0xFF; 4]),
    ] {
        expected
            .get_mut(offset..offset + value.len())
            .ok_or("inside the record")?
            .copy_from_slice(value);
    }
    assert_eq!(memory.stored(0x4_9400, 80)?, expected);
    assert_eq!(memory.stored(0x4_9DF0, 4)?, [0; 4], "first and last");
    Ok(())
}

#[test]
fn values_are_cut_and_rounded_as_the_radio_does() -> TestResult {
    for (column, text, stored) in [
        (9, "Seventeen letters", "Seventeen letter"),
        (9, "Fifteen letters\u{119}", "Fifteen letters"),
        (10, "\"Tokyo\"", "\"Tokyo\""),
        (10, "T\u{14d}ky\u{101}\0", "T\u{14d}ky\u{101}"),
        (6, "JP1YLA  ", "JP1YLA"),
        (7, " ", ""),
        (11, "0.03", "0.03"),
        (11, "0.030001", "0.03"),
        (11, "00145.0", "145"),
        (11, "145.0025", "145"),
        (11, "145.00251", "145.005"),
        (11, "145.0031", "145.005"),
        (11, "145.005625", "145.005"),
        (11, "145.0062", "145.00625"),
        (11, "145.01125", "145.01"),
        (11, "145.0113", "145.0125"),
        (11, "1399.995", "1399.995"),
        (13, "0.0025", "0"),
        (13, "0.0031", "0.005"),
        (13, "59.995", "59.995"),
        (15, "88.5", "Off"),
        (16, "On", "Off"),
        (18, "9", "9"),
        (19, "41.9799", "41.97"),
        (24, "+09:14", "+09:00"),
        (24, "-09:59", "-09:45"),
        (24, "+14:00", "+14:00"),
        (30, "x", ""),
    ] {
        let file = repeaters(&[&changed(LINE, &[(column, text)])])?;
        let row = file.rows().first().ok_or("a row")?;
        let row = RepeaterRecord::from_repeater_row(row)?.to_repeater_row(&names()?)?;
        let expected = changed(LINE, &[(column, stored)]);
        let lines = lines(&card::RepeaterList::new(vec![row]))?;
        assert_eq!(lines, [expected], "{text:?} in column {column}");
    }
    // Which offsets there are depends on the frequency after it was rounded.
    let line = changed(LINE, &[(11, "499.998"), (13, "99.995")]);
    let row = repeaters(&[&line])?.into_rows();
    let stored = RepeaterRecord::from_repeater_row(row.first().ok_or("a row")?)?;
    assert_eq!(stored.frequency().as_hz(), 500_000_000);
    assert_eq!(stored.offset().as_hz(), 99_995_000);
    // A row with `Invalid` has no position, whatever its other cells hold.
    let line = changed(LINE, &[(17, "Invalid"), (18, "x"), (23, "")]);
    let row = repeaters(&[&line])?.into_rows();
    let stored = RepeaterRecord::from_repeater_row(row.first().ok_or("a row")?)?;
    assert_eq!(stored.position(), None);
    Ok(())
}

#[test]
fn a_row_with_a_wrong_cell_is_skipped_and_named() -> TestResult {
    let callsign = "1 to 8 of `A` to `Z`, `0` to `9`, `/` and space";
    let latin = "characters up to U+01FF, without U+0100 and control characters";
    let megahertz = "a frequency in megahertz, such as `434.32`";
    let range = "a frequency from 0.03 to 1399.995 MHz";
    let voice = "at most 4 of `A` to `Z` and `0` to `9`";
    let zone = "an offset from UTC, such as `+09:00`";
    for (place, text, column, expected) in [
        (0, "7", "Wn", "a number from 1 to 6"),
        (0, "0", "Wn", "a number from 1 to 6"),
        (1, "\u{4e9c}", "World Region", latin),
        (2, "151", "Cn", "a number from 1 to 150"),
        (2, "257", "Cn", "a number from 1 to 150"),
        (3, "\u{65e5}\u{672c}", "Country", latin),
        (4, "301", "Gn", "a number from 1 to 300"),
        (4, "x", "Gn", "a number from 1 to 300"),
        (5, "\u{95a2}\u{6771}", "Group", latin),
        (6, "", "Callsign", callsign),
        (6, "jp1yla A", "Callsign", callsign),
        (6, "JP1YLA-A", "Callsign", callsign),
        (6, "JP1YLA AB", "Callsign", callsign),
        (7, "JP1\u{e9}", "Gateway", callsign),
        (8, "on", "Lockout", "`Off` or `On`"),
        (9, "\u{100}", "Name", latin),
        (10, "\u{6771}\u{4eac}", "Sub Name", latin),
        (11, "", "Frequency", megahertz),
        (11, "448.", "Frequency", megahertz),
        (11, "0.029999", "Frequency", range),
        (11, "1399.995001", "Frequency", range),
        (12, "up", "Shift", "`Off`, `+` or `-`"),
        (13, "0,6", "Offset", "an offset in megahertz, such as `0.6`"),
        (
            13,
            "59.995001",
            "Offset",
            "an offset up to 59.995 MHz, or 99.995 MHz from 500 MHz on",
        ),
        (14, "Analog", "Mode", "`Digital`, `FM` or `FM-N`"),
        (17, "", "Position", "`Invalid`, `Approx.` or `Exact`"),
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
        (22, "", "Lon MM.mm", "minutes below 60, such as `41.97`"),
        (23, "East", "E/W", "`E` or `W`"),
        (24, "09:00", "Time Zone", zone),
        (26, "Yes", "TH-D74E", "`Off` or `On`"),
        (27, "", "TH-D74", "`Off` or `On`"),
        (28, "jpn", "Aux 1", voice),
        (29, "KANTO", "Aux 2", voice),
    ] {
        let wrong = changed(LINE, &[(place, text)]);
        let [_, (hex, other), ..] = EXPORTED;
        let mut memory = standard(0xFF)?;
        let import = memory.import_repeaters(&repeaters(&[other, &wrong, other])?)?;
        let skipped = Unrecognized {
            line: 3,
            column,
            text: text.to_owned(),
            expected,
        };
        assert_eq!(import.skipped, [skipped], "{column} {text:?}");
        assert_eq!((import.stored, import.for_other_radios), (2, 0));
        let list = imported_repeaters(&memory)?;
        let twice = vec![record(hex)?; 2];
        assert_eq!(list, RepeaterList::from_records(list.kind(), twice)?);
    }
    Ok(())
}

#[test]
fn an_import_replaces_the_repeaters_and_the_names_of_their_places() -> TestResult {
    let mut memory = standard(0xFF)?;
    let [(akihabara, first), .., (_, argentina)] = EXPORTED;
    let old = memory.import_repeaters(&repeaters(&[argentina, first])?)?;
    assert_eq!(old.stored, 2);

    // The first row that is stored names its place, with an empty text too.
    let others = [
        (1, "ASIA"),
        (3, "Nippon"),
        (5, "Kanto"),
        (28, "J"),
        (29, "KAN"),
    ];
    let other = changed(first, &others);
    let skipped = changed(&other, &[(6, "")]);
    let for_others = changed(&other, &[(25, "Off")]);
    let nameless = changed(first, &[(3, ""), (29, "")]);
    let lines = [&skipped, &for_others, &nameless, &other].map(String::as_str);
    let import = memory.import_repeaters(&repeaters(&lines)?)?;
    assert_eq!((import.stored, import.for_other_radios), (2, 1));
    let mut expected = RepeaterNames::new();
    expected.set_region(RegionIndex::new(0)?, StoredText::new("Asia")?);
    expected.set_country_voice(CountryIndex::new(0)?, VoiceCode::new("JPN")?);
    expected.set_group(GroupIndex::new(0)?, StoredText::new("JA1 : Kanto")?);
    assert_eq!(RepeaterNames::read(&memory)?, expected, "no other is left");
    let list = imported_repeaters(&memory)?;
    let twice = vec![record(akihabara)?; 2];
    assert_eq!(list, RepeaterList::from_records(list.kind(), twice)?);
    Ok(())
}

#[test]
fn rows_for_the_radios_of_another_market_are_left_out() -> TestResult {
    for (radio_type, market) in [
        ("K,2,1", Market::Americas),
        ("E,2,1", Market::Europe),
        ("J,2,1", Market::Other),
        ("M,2,1", Market::Other),
        ("k,2,1", Market::Other),
    ] {
        let radio_type = RadioType::new(radio_type)?;
        assert_eq!(list_market(&radio_type), market, "{radio_type:?}");
    }
    let [(akihabara, first), .., (_, argentina)] = EXPORTED;
    let models = |off: &[usize]| -> String {
        let cells: Vec<_> = off.iter().map(|column| (*column, "Off")).collect();
        changed(first, &cells)
    };
    // The memory is that of a radio of type K.
    let lines = [
        models(&[25]),
        models(&[26, 27]),
        models(&[25, 26, 27]),
        changed(argentina, &[(25, "Off"), (6, "")]),
    ];
    let lines = lines.each_ref().map(String::as_str);
    let mut memory = standard(0xFF)?;
    let import = memory.import_repeaters(&repeaters(&lines)?)?;
    assert_eq!((import.stored, import.for_other_radios), (1, 3));
    assert_eq!(import.skipped, [], "a wrong cell does not matter there");
    let list = imported_repeaters(&memory)?;
    let (_, stored) = list.iter().next().ok_or("a repeater")?;
    let mut expected = record(akihabara)?;
    expected.set_models(RepeaterModels {
        th_d74a: true,
        ..RepeaterModels::default()
    });
    assert_eq!(*stored, expected);
    let names = RepeaterNames::read(&memory)?;
    assert_eq!(names.find_country("Argentina"), None, "nor their places");
    Ok(())
}

#[test]
fn a_callsign_list_goes_into_a_file_and_back() -> TestResult {
    let entries = [
        ("REF001 C", "REF001CL", "Link reflector 1 C"),
        ("J\u{fc}rgen", "N0CALL", ""),
        ("", "CQCQCQ", "Thirty-two characters of memo!!!"),
        ("\u{15a}wi\u{119}to", "W1 B", "Say \"hi\""),
        ("\"Club\"", "W1AW", "\""),
    ];
    let list = entries.map(|(name, callsign, memo)| entry(name, callsign, memo));
    let list = list.into_iter().collect::<Fixture<Vec<_>>>()?;
    let list = CallsignList::from_entries(list)?;
    let file = list.to_card()?;
    assert_eq!(file.encoding(), Encoding::Utf16Le, "as the radio writes it");
    let expected = entries.map(|(name, callsign, memo)| format!("{name}\t{callsign}\t{memo}"));
    assert_eq!(lines(&file)?, expected, "a line for each entry");

    let mut memory = standard(0xFF)?;
    let import = memory.import_callsigns(&Table::parse(&file.to_bytes()?)?)?;
    assert_eq!((import.stored, import.skipped), (5, vec![]));
    assert_eq!(CallsignList::read(&memory)?, list, "read back");
    Ok(())
}

#[test]
fn a_file_has_the_order_of_the_display_and_fills_the_slots_from_0() -> TestResult {
    let mut memory = standard(0xFF)?;
    // The first entry is in slot 7, and the second in slot 3.
    for (slot, callsign, links) in [
        (7, "W1AW", [0xFF, 0xFF, 3, 0]),
        (3, "K1ABC", [7, 0, 0xFF, 0xFF]),
    ] {
        let mut stored = entry("", callsign, "")?.to_bytes();
        *stored.last_chunk_mut().ok_or("the links")? = links;
        memory.put(0x2_5000 + 64 * slot, &stored)?;
    }
    memory.put(0x4_93F4, &[7, 0, 3, 0])?;
    let file = CallsignList::read(&memory)?.to_card()?;
    assert_eq!(lines(&file)?, ["\tW1AW\t", "\tK1ABC\t"]);
    assert_eq!(memory.import_callsigns(&file)?.stored, 2);
    let stored = CallsignList::read(&memory)?;
    let slots: Vec<_> = stored
        .iter()
        .map(|(slot, entry)| (slot.index(), entry.callsign().to_string()))
        .collect();
    assert_eq!(slots, [(0, "W1AW".to_owned()), (1, "K1ABC".to_owned())]);
    Ok(())
}

#[test]
fn callsign_rows_are_cut_or_skipped_and_can_repeat_a_callsign() -> TestResult {
    let file = callsigns(&[
        "Seventeen letters\tW1AW  \tThirty-three characters of a memo",
        "Again\tW1AW\t",
        "\u{200}\tK1ABC\t",
        "A\tn0call\t",
        "A\t\t",
        "A\tN0CALL/P9\t",
        "A\tN0CALL\t\u{200}",
    ])?;
    let mut memory = standard(0xFF)?;
    let import = memory.import_callsigns(&file)?;
    assert_eq!(import.stored, 2);
    let named = import.skipped.iter();
    let named = named.map(|cell| (cell.line, cell.column, cell.text.as_str()));
    let expected = [
        (4, "Name", "\u{200}"),
        (5, "Callsign", "n0call"),
        (6, "Callsign", ""),
        (7, "Callsign", "N0CALL/P9"),
        (8, "Memo", "\u{200}"),
    ];
    assert!(named.eq(expected), "{:?}", import.skipped);
    let list = CallsignList::read(&memory)?;
    let stored = lines(&list.to_card()?)?;
    let cut = "Seventeen letter\tW1AW\tThirty-three characters of a mem";
    assert_eq!(stored, [cut, "Again\tW1AW\t"]);
    Ok(())
}

#[test]
fn a_full_file_fits() -> TestResult {
    let mut memory = standard(0xFF)?;
    let callsign = ["\tW1AW\t"; CALLSIGN_LIST_CAPACITY as usize];
    let import = memory.import_callsigns(&callsigns(&callsign)?)?;
    assert_eq!(import.stored, 300);
    let list = CallsignList::read(&memory)?;
    assert_eq!(list.to_card()?.rows().len(), 300);

    let line = hotspot_line(LINE);
    let import = memory.import_hotspots(&hotspots(&[line.as_str(); 30])?)?;
    assert_eq!(import.stored, 30);
    let list = imported_hotspots(&memory)?;
    assert_eq!(list.to_hotspot_list()?.rows().len(), 30);

    let mut file = repeaters(&vec![LINE; 1500])?;
    assert_eq!(memory.import_repeaters(&file)?.stored, 1500);
    let mut rows = file.rows().to_vec();
    rows.extend_from_slice(repeaters(&[LINE])?.rows());
    file.set_rows(rows)?;
    let before = memory.clone();
    let refused = memory.import_repeaters(&file);
    let too_many = RepeaterImportError::TooManyRows { rows: 1501 };
    assert_eq!(refused, Err(too_many));
    assert_eq!(memory, before, "nothing is stored");
    Ok(())
}

#[test]
fn a_list_that_was_not_read_is_not_imported() -> TestResult {
    let mut memory = filled(&RepeaterList::regions(RepeaterListKind::Repeater), 0xFF)?;
    let before = memory.clone();
    let result = memory.import_repeaters(&repeaters(&[LINE])?);
    assert!(
        matches!(result, Err(RepeaterImportError::NotRead(_))),
        "without the names: {result:?}"
    );
    let result = memory.import_hotspots(&hotspots(&[&hotspot_line(LINE)])?);
    assert!(result.is_err(), "{result:?}");
    let result = memory.import_callsigns(&callsigns(&["\tW1AW\t"])?);
    assert!(result.is_err(), "{result:?}");
    assert_eq!(memory, before, "nothing is stored");
    let mut memory = filled(&RepeaterNames::regions(), 0xFF)?;
    let before = memory.clone();
    let result = memory.import_repeaters(&repeaters(&[LINE])?);
    assert!(
        matches!(result, Err(RepeaterImportError::NotRead(_))),
        "without the list: {result:?}"
    );
    assert_eq!(memory, before, "nothing is stored");
    Ok(())
}

#[test]
fn a_record_that_has_no_row_is_named() -> TestResult {
    let mut memory = standard(0xFF)?;
    let kind = RepeaterListKind::Repeater;
    let mut nowhere = record(HAMACYO)?;
    nowhere.set_place(None);
    let list = RepeaterList::from_records(kind, vec![record(AKIHABARA)?, nowhere])?;
    let slot = RepeaterSlot::new(kind, 1)?;
    let refused = RepeaterListError::Record {
        slot,
        source: Box::new(RepeaterListError::NoPlace),
    };
    assert_eq!(list.to_repeater_list(&names()?), Err(refused));

    // One that cannot be read is not left out in silence.
    list.store(&mut memory)?;
    memory.put(0x2_A050 + 66, &[200])?;
    let mut damaged = imported_repeaters(&memory)?;
    let refused = damaged.unreadable().next().ok_or("an unreadable record")?;
    assert_eq!(damaged.to_repeater_list(&names()?), Err(refused));
    assert_eq!(damaged.remove(slot), None);
    assert_eq!(lines(&damaged.to_repeater_list(&names()?)?)?, [LINE]);

    let entries = vec![entry("", "W1AW", "")?, entry("", "K1ABC", "")?];
    CallsignList::from_entries(entries)?.store(&mut memory)?;
    memory.put(0x2_5010, b"w")?;
    let list = CallsignList::read(&memory)?;
    let refused = list.unreadable().next().ok_or("an unreadable entry")?;
    assert_eq!(list.to_card(), Err(refused));

    let hotspot = RepeaterListKind::Hotspot;
    let refused = RepeaterList::new(kind).to_hotspot_list();
    assert_eq!(refused, Err(RepeaterListError::OtherList { kind }));
    let refused = RepeaterList::new(hotspot).to_repeater_list(&names()?);
    assert_eq!(refused, Err(RepeaterListError::OtherList { kind: hotspot }));
    Ok(())
}

fn to_test_err(error: impl Debug) -> TestCaseError {
    TestCaseError::fail(format!("{error:?}"))
}

fn arb_text() -> impl Strategy<Value = StoredText<16>> {
    let character = prop_oneof![0x20_u32..0x7F, 0xA0_u32..=0xFF, 0x101_u32..=0x1FF];
    let character = character.prop_filter_map("a character", char::from_u32);
    let text = proptest::collection::vec(character, 0..=16);
    text.prop_filter_map("16 bytes", |text| {
        StoredText::cut(&text.into_iter().collect::<String>())
    })
}

fn arb_callsign() -> impl Strategy<Value = DstarCallsign> {
    "[A-Z0-9/ ]{0,7}[A-Z0-9/]".prop_filter_map("a callsign", |text| text.parse().ok())
}

/// A frequency on a step, with an offset that a repeater on it can have.
fn arb_frequencies() -> impl Strategy<Value = (RepeaterFrequency, RepeaterOffset)> {
    let hertz = RepeaterFrequency::MIN_HZ..=RepeaterFrequency::MAX_HZ;
    let frequency = hertz.prop_filter_map("a frequency", |hertz| {
        RepeaterFrequency::new(nearest_step(hertz)).ok()
    });
    frequency.prop_flat_map(|frequency| {
        let offset = (0..=frequency.max_offset().as_hz()).prop_filter_map("an offset", |hertz| {
            RepeaterOffset::new(nearest_step(hertz)).ok()
        });
        (Just(frequency), offset)
    })
}

/// A position with hundredths of minutes, as a file has it.
fn arb_position() -> impl Strategy<Value = RepeaterPosition> {
    let accuracy = prop_oneof![
        Just(PositionAccuracy::Approximate),
        Just(PositionAccuracy::Exact)
    ];
    let angle = |degrees: u8| (0..degrees, 0..60_u8, 0..100_u16);
    let sides = any::<(bool, bool)>();
    (accuracy, sides, angle(90), angle(180)).prop_filter_map(
        "a position",
        |(accuracy, (south, west), latitude, longitude)| {
            let coordinate = |(degrees, minutes, hundredths): (u8, u8, u16)| {
                Coordinate::new(degrees, minutes, hundredths * 100).ok()
            };
            let latitude = coordinate(latitude)?.to_stored();
            let longitude = coordinate(longitude)?.to_stored();
            Some(RepeaterPosition {
                accuracy,
                latitude: Latitude::try_from_stored(south, latitude).ok()?,
                longitude: Longitude::try_from_stored(west, longitude).ok()?,
            })
        },
    )
}

fn arb_place() -> impl Strategy<Value = RepeaterPlace> {
    let place = (
        0..RegionIndex::COUNT,
        0..CountryIndex::COUNT,
        0..GroupIndex::COUNT,
    );
    place.prop_filter_map("a place", |(region, country, group)| {
        Some(RepeaterPlace {
            region: RegionIndex::new(region).ok()?,
            country: CountryIndex::new(country).ok()?,
            group: GroupIndex::new(group).ok()?,
        })
    })
}

/// Any repeater that a radio can take from a file.
fn arb_repeater() -> impl Strategy<Value = RepeaterRecord> {
    let shift = prop_oneof![
        Just(RepeaterShift::Off),
        Just(RepeaterShift::Minus),
        Just(RepeaterShift::Plus)
    ];
    let mode = prop_oneof![
        Just(RepeaterMode::Digital),
        Just(RepeaterMode::Fm),
        Just(RepeaterMode::FmNarrow)
    ];
    let zone = (-56_i16..=56).prop_filter_map("a time zone", |quarters| {
        UtcOffset::from_minutes(quarters * 15).ok()
    });
    let position = proptest::option::of(arb_position());
    let gateway = proptest::option::of(arb_callsign());
    let texts = (arb_text(), arb_text(), arb_callsign(), gateway);
    let values = (arb_frequencies(), shift, mode, position, zone, arb_place());
    (texts, values, any::<[bool; 3]>()).prop_filter_map(
        "a repeater",
        |(texts, values, [locked_out, th_d74e, th_d74])| {
            let (name, sub_name, callsign, gateway) = texts;
            let ((frequency, offset), shift, mode, position, zone, place) = values;
            let record = RepeaterRecord::repeater(callsign, frequency, shift, offset, place);
            let mut record = record.ok()?;
            record.set_name(name);
            record.set_sub_name(sub_name);
            record.set_gateway(gateway);
            record.set_mode(mode);
            record.set_position(position);
            record.set_utc_offset(zone);
            record.set_locked_out(locked_out);
            record.set_models(RepeaterModels {
                th_d74a: true,
                th_d74e,
                th_d74,
            });
            Some(record)
        },
    )
}

proptest! {
    #[test]
    fn what_a_repeater_holds_goes_through_a_file(repeater in arb_repeater()) {
        let row = repeater.to_repeater_row(&RepeaterNames::new()).map_err(to_test_err)?;
        let file = card::RepeaterList::new(vec![row]);
        file.check().map_err(to_test_err)?;
        let file = file.to_bytes().map_err(to_test_err)?;
        let read = card::RepeaterList::parse(&file).map_err(to_test_err)?.into_rows();
        let stored = read.iter().map(RepeaterRecord::from_repeater_row);
        let stored = stored.collect::<Result<Vec<_>, _>>().map_err(to_test_err)?;
        prop_assert_eq!(stored, vec![repeater.clone()], "from a list of repeaters");

        let file = card::HotspotList::new(vec![repeater.to_hotspot_row()]).map_err(to_test_err)?;
        file.check().map_err(to_test_err)?;
        let file = file.to_bytes().map_err(to_test_err)?;
        let read = card::HotspotList::parse(&file).map_err(to_test_err)?.into_rows();
        let stored = read.iter().map(RepeaterRecord::from_hotspot_row);
        let stored = stored.collect::<Result<Vec<_>, _>>().map_err(to_test_err)?;
        let mut hotspot = repeater;
        hotspot.set_place(None);
        hotspot.set_models(RepeaterModels::ALL);
        prop_assert_eq!(stored, vec![hotspot], "from a list of hotspots");
    }
}
