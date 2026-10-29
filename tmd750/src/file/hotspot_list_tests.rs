use std::ops::Range;

use super::*;
use crate::error::SettingName;
use crate::memory::MemoryImage;
use crate::memory::repeater_list::{
    REPEATER_COUNTRY_VOICE_ADDRESS, REPEATER_GROUP_VOICE_ADDRESS, REPEATER_RECORD_SIZE,
    RepeaterListError,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// The file firmware 1.02, type `K,2,1`, exported (Menu 804) for an empty
/// hotspot list.
const EMPTY_EXPORT: &str = "fffe430061006c006c007300690067006e000900470061007400650077006100790009004c006f0063006b006f007500740009004e0061006d006500090053007500620020004e0061006d00650009004600720065007100750065006e006300790009005300680069006600740009004f006600660073006500740009004d006f00640065000900550070006c0069006e006b00200054006f006e006500090044006f0077006e006c0069006e006b00200054006f006e006500090050006f0073006900740069006f006e0009004c006100740020004400440009004c006100740020004d004d002e006d006d0009004e002f00530009004c006f006e00200044004400440009004c006f006e0020004d004d002e006d006d00090045002f0057000900540069006d00650020005a006f006e0065000900410075007800200031000900410075007800200032000900410075007800200033000d000a00";

/// Stored records of a captured repeater list, each with the row the
/// radio's repeater list export held for it, less the world-region,
/// country, group and model columns: slot 0, Akihabara, north and east.
const AKIHABARA: (&str, &str) = (
    "416b6968616261726100000000000000546f6b796f00000000000000000000004a5031594c4120414a5031594c4120478032e319404b4c002329e4258b2e6009f3015c02ffff0000000000eeffff0100",
    "JP1YLA A\tJP1YLA G\tOff\tAkihabara\tTokyo\t434.32\t+\t5\tDigital\tOff\tOff\tApprox.\t35\t41.97\tN\t139\t46.24\tE\t+09:00\tJPN\tJA1\t",
);
/// Slot 1, Hamacyo: an exact position.
const HAMACYO: (&str, &str) = (
    "48616d6163796f000000000000000000546f6b796f00000000000000000000004a503159495520414a50315949552047006be419404b4c002329d0078b2f5c12f3025c02ffff0000000000ea00000200",
    "JP1YIU A\tJP1YIU G\tOff\tHamacyo\tTokyo\t434.4\t+\t5\tDigital\tOff\tOff\tExact\t35\t41.2\tN\t139\t47.47\tE\t+09:00\tJPN\tJA1\t",
);
/// Slot 97, Farm Ozondjisse: south and east, a fractional offset.
const OZONDJISSE: (&str, &str) = (
    "4661726d204f7a6f6e646a697373650045726f6e676f000000000000000000005635334456202043563533445620204700aead08c0270900150c1c2510110019f7013c01ffff010a140000ee60006200",
    "V53DV  C\tV53DV  G\tOff\tFarm Ozondjisse\tErongo\t145.6\t-\t0.6\tDigital\tOff\tOff\tApprox.\t21\t12.95\tS\t16\t17.64\tE\t+01:00\tNAM\tNAM\t",
);
/// Slot 221, Reykjavik: north and west.
const REYKJAVIK: (&str, &str) = (
    "5265796b6a6176696b000000000000004361706974616c00000000000000000054463352504920425446335250492047b01a391a404b4c003f3abc1b1526c800fb013c01ffff021e470000eedc00de00",
    "TF3RPI B\tTF3RPI G\tOff\tReykjavik\tCapital\t439.95\t-\t5\tDigital\tOff\tOff\tApprox.\t63\t58.71\tN\t21\t38.02\tW\t+01:00\tISL\tISL\t",
);
/// Slot 1410, Buenos Aires: south and west, west of UTC.
const BUENOS_AIRES: (&str, &str) = (
    "4275656e6f73204169726573000000004275656e6f73204169726573000000004c5533414f4320424c5533414f43204770cfec19404b4c00222498083a169821ff012c02ffff043cc70000ee81058305",
    "LU3AOC B\tLU3AOC G\tOff\tBuenos Aires\tBuenos Aires\t434.95\t+\t5\tDigital\tOff\tOff\tApprox.\t34\t36.22\tS\t58\t22.86\tW\t-03:00\tARG\tARG\t",
);

fn hex(text: &str) -> Fixture<Vec<u8>> {
    (0..text.len())
        .step_by(2)
        .map(|index| {
            let digits = text.get(index..index + 2).ok_or("an even digit count")?;
            Ok(u8::from_str_radix(digits, 16)?)
        })
        .collect()
}

fn stored(hex_record: &str) -> Fixture<[u8; REPEATER_RECORD_SIZE]> {
    Ok(hex(hex_record)?
        .try_into()
        .map_err(|_bytes: Vec<u8>| "a record is 80 bytes")?)
}

fn record(bytes: [u8; REPEATER_RECORD_SIZE]) -> Fixture<RepeaterRecord> {
    RepeaterRecord::from_bytes(bytes)?.ok_or_else(|| "a populated record".into())
}

/// `rows` under the header, in the list files' text form.
fn file(rows: &[&str]) -> Vec<u8> {
    let mut text = format!("{HOTSPOT_LIST_HEADER}\r\n");
    for row in rows {
        text.push_str(row);
        text.push_str("\r\n");
    }
    let mut file = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        file.extend_from_slice(&unit.to_le_bytes());
    }
    file
}

/// Name tables holding the voice codes of the fixtures' countries and
/// groups, as the captured image did.
fn names() -> Fixture<RepeaterNames> {
    let mut image = MemoryImage::blank().into_bytes();
    for (table, index, code) in [
        (REPEATER_COUNTRY_VOICE_ADDRESS, 0, b"JPN\0"),
        (REPEATER_COUNTRY_VOICE_ADDRESS, 10, b"NAM\0"),
        (REPEATER_COUNTRY_VOICE_ADDRESS, 30, b"ISL\0"),
        (REPEATER_COUNTRY_VOICE_ADDRESS, 60, b"ARG\0"),
        (REPEATER_GROUP_VOICE_ADDRESS, 0, b"JA1\0"),
        (REPEATER_GROUP_VOICE_ADDRESS, 20, b"NAM\0"),
        (REPEATER_GROUP_VOICE_ADDRESS, 71, b"ISL\0"),
        (REPEATER_GROUP_VOICE_ADDRESS, 199, b"ARG\0"),
    ] {
        let start = (table + 4 * index) as usize;
        image
            .get_mut(start..start + 4)
            .ok_or("a voice code inside the image")?
            .copy_from_slice(code);
    }
    Ok(RepeaterNames::read(&MemoryImage::from_bytes(image)?)?)
}

/// The rows of a file holding the one row `text`.
fn parsed(text: &str) -> Result<Vec<HotspotRow>, ListFileError> {
    parse_hotspot_list(&file(&[text]))
}

/// The row `text` spells.
fn row(text: &str) -> Fixture<HotspotRow> {
    Ok(parsed(text)?.into_iter().next().ok_or("one row")?)
}

/// `row` with field `index` replaced by `field`.
fn replaced(row: &str, index: usize, field: &str) -> String {
    row.split('\t')
        .enumerate()
        .map(|(position, text)| if position == index { field } else { text })
        .collect::<Vec<_>>()
        .join("\t")
}

/// The offsets at which `after` differs from `before`.
fn changed(before: &RepeaterRecord, after: &RepeaterRecord) -> Vec<usize> {
    before
        .to_bytes()
        .iter()
        .zip(after.to_bytes())
        .enumerate()
        .filter(|(_, (old, new))| **old != *new)
        .map(|(offset, _)| offset)
        .collect()
}

#[test]
fn an_empty_list_is_exactly_the_radios_export() -> TestResult {
    let exported = hex(EMPTY_EXPORT)?;
    assert_eq!(exported.len(), 350);
    assert_eq!(
        write_hotspot_list(&[])?,
        exported,
        "the header line alone, as the radio wrote it"
    );
    assert_eq!(parse_hotspot_list(&exported)?, Vec::new());
    assert_eq!(
        HOTSPOT_LIST_HEADER,
        COLUMNS.map(ListColumn::header).join("\t"),
        "the header names the columns"
    );
    let empty = RepeaterList::new(RepeaterListKind::Hotspot);
    assert_eq!(hotspot_rows(&empty, &names()?)?, Vec::new());
    Ok(())
}

#[test]
fn rows_spell_stored_records_as_the_radios_export_did() -> TestResult {
    let names = names()?;
    let fixtures = [AKIHABARA, HAMACYO, OZONDJISSE, REYKJAVIK, BUENOS_AIRES];
    let rows = fixtures
        .iter()
        .map(|(bytes, _)| Ok(HotspotRow::from_record(&record(stored(bytes)?)?, &names)?))
        .collect::<Fixture<Vec<_>>>()?;
    let written = write_hotspot_list(&rows)?;
    assert_eq!(
        written,
        file(&fixtures.map(|(_, row)| row)),
        "every column reproduces the radio's spelling"
    );
    assert_eq!(parse_hotspot_list(&written)?, rows, "the file reads back");
    let akihabara = rows.first().ok_or("a row")?;
    assert_eq!(akihabara.callsign().text(), "JP1YLA A");
    assert_eq!(akihabara.frequency().hertz(), 434_320_000);
    assert_eq!(akihabara.shift(), RepeaterShift::Plus);
    assert_eq!(akihabara.offset().hertz(), 5_000_000);
    assert_eq!(akihabara.position().accuracy, PositionAccuracy::Approximate);
    assert_eq!(akihabara.utc_offset().minutes(), 540);
    assert_eq!(
        (
            akihabara.country_voice().as_str(),
            akihabara.group_voice().as_str()
        ),
        ("JPN", "JA1")
    );
    Ok(())
}

#[test]
fn hotspot_rows_follow_the_chain_and_name_a_refused_slot() -> TestResult {
    let names = names()?;
    let kind = RepeaterListKind::Hotspot;
    let list = RepeaterList::from_records(
        kind,
        vec![
            record(stored(OZONDJISSE.0)?)?,
            record(stored(AKIHABARA.0)?)?,
        ],
    )?;
    let rows = hotspot_rows(&list, &names)?;
    let names_in_order: Vec<String> = rows.iter().map(|row| row.name().to_string()).collect();
    assert_eq!(names_in_order, ["Farm Ozondjisse", "Akihabara"]);
    let repeaters = RepeaterList::new(RepeaterListKind::Repeater);
    assert_eq!(
        hotspot_rows(&repeaters, &names),
        Err(HotspotRowError::NotHotspotList {
            kind: RepeaterListKind::Repeater
        })
    );
    let mut unobserved = stored(AKIHABARA.0)?;
    *unobserved.get_mut(74).ok_or("byte 74")? = 1;
    let list = RepeaterList::from_records(
        kind,
        vec![record(stored(OZONDJISSE.0)?)?, record(unobserved)?],
    )?;
    assert_eq!(
        hotspot_rows(&list, &names),
        Err(HotspotRowError::Record {
            slot: RepeaterSlot::new(kind, 1)?,
            source: Box::new(HotspotRowError::UnobservedByte {
                offset: 74,
                value: 1
            }),
        })
    );
    Ok(())
}

#[test]
fn a_record_outside_the_exported_state_has_no_row() -> TestResult {
    let names = names()?;
    let row_of = |offset: usize, value: &[u8]| -> Fixture<Result<HotspotRow, HotspotRowError>> {
        let mut bytes = stored(AKIHABARA.0)?;
        bytes
            .get_mut(offset..offset + value.len())
            .ok_or("inside the record")?
            .copy_from_slice(value);
        Ok(HotspotRow::from_record(&record(bytes)?, &names))
    };
    for (offset, value) in [
        (64, 0xF2),
        (64, 0xE3),
        (68, 0x00),
        (69, 0xFE),
        (74, 0x01),
        (75, 0xE3),
        (75, 0xCE),
    ] {
        assert_eq!(
            row_of(offset, &[value])?,
            Err(HotspotRowError::UnobservedByte { offset, value }),
            "byte {offset} = {value:#04X}"
        );
    }
    for (offset, value) in [(64, 0xFF), (75, 0xE0), (75, 0xE2)] {
        assert!(
            row_of(offset, &[value])?.is_ok(),
            "byte {offset} = {value:#04X} lies in the hemisphere or model bits"
        );
    }
    assert!(matches!(
        row_of(67, &[0])?,
        Err(HotspotRowError::UnnamedShift { .. })
    ));
    assert!(matches!(
        row_of(65, &[0])?,
        Err(HotspotRowError::UnnamedAccuracy { .. })
    ));
    assert_eq!(row_of(71, &[0xFF])?, Err(HotspotRowError::NoCountry));
    assert_eq!(row_of(72, &[0xFF, 0xFF])?, Err(HotspotRowError::NoGroup));
    assert_eq!(
        row_of(0, b"Aki\"")?,
        Err(HotspotRowError::Quote {
            column: ListColumn::Name
        })
    );
    Ok(())
}

#[test]
fn columns_admit_only_their_spellings() -> TestResult {
    let base = AKIHABARA.1;
    let accepted = row(base)?;
    for (index, field, column) in [
        (2, "On", ListColumn::Lockout),
        (6, "Off", ListColumn::Shift),
        (8, "DV", ListColumn::Mode),
        (9, "88.5", ListColumn::UplinkTone),
        (10, "On", ListColumn::DownlinkTone),
        (11, "Invalid", ListColumn::Position),
        (12, "+35", ListColumn::LatitudeDegrees),
        (12, "", ListColumn::LatitudeDegrees),
        (13, "41.", ListColumn::LatitudeMinutes),
        (13, "41.12345", ListColumn::LatitudeMinutes),
        (13, "141", ListColumn::LatitudeMinutes),
        (14, "n", ListColumn::LatitudeHemisphere),
        (15, "1390", ListColumn::LongitudeDegrees),
        (17, "East", ListColumn::LongitudeHemisphere),
        (18, "+9:00", ListColumn::TimeZone),
        (18, "09:00", ListColumn::TimeZone),
        (18, "+09:60", ListColumn::TimeZone),
        (21, "x", ListColumn::Aux3),
    ] {
        assert_eq!(
            parsed(&replaced(base, index, field)),
            Err(ListFileError::Field {
                line: 2,
                column,
                text: field.to_owned(),
                source: ListFieldError::Spelling,
            }),
            "{column} {field:?}"
        );
    }
    for (index, field) in [(5, "434.320"), (13, "41.9700"), (12, "035")] {
        assert_eq!(
            row(&replaced(base, index, field))?,
            accepted,
            "another spelling of the same value reads alike"
        );
    }
    Ok(())
}

#[test]
fn fields_outside_their_domains_are_refused() {
    let base = AKIHABARA.1;
    for (index, field, column, source) in [
        (
            12,
            "91",
            ListColumn::LatitudeDegrees,
            ListFieldError::Validation(ValidationError::SettingOutOfRange {
                setting: SettingName::LatitudeDegrees,
                value: 91,
                max: 90,
            }),
        ),
        (
            15,
            "181",
            ListColumn::LongitudeDegrees,
            ListFieldError::Validation(ValidationError::SettingOutOfRange {
                setting: SettingName::LongitudeDegrees,
                value: 181,
                max: 180,
            }),
        ),
        (
            13,
            "60",
            ListColumn::LatitudeMinutes,
            ListFieldError::Validation(ValidationError::SettingOutOfRange {
                setting: SettingName::PositionMinutes,
                value: 60,
                max: 59,
            }),
        ),
        (
            18,
            "+00:10",
            ListColumn::TimeZone,
            ListFieldError::Repeater(RepeaterListError::UtcOffsetOutOfRange { minutes: 10 }),
        ),
        (
            5,
            "448.",
            ListColumn::Frequency,
            ListFieldError::Repeater(RepeaterListError::InvalidMegahertzText {
                text: "448.".to_owned(),
            }),
        ),
        (
            19,
            "jpn",
            ListColumn::Aux1,
            ListFieldError::Repeater(RepeaterListError::InvalidVoiceCode {
                code: "jpn".to_owned(),
            }),
        ),
        (
            0,
            "JP1YLA AB",
            ListColumn::Callsign,
            ListFieldError::Validation(ValidationError::InvalidCallsignText {
                text: "JP1YLA AB".to_owned(),
            }),
        ),
    ] {
        assert_eq!(
            parsed(&replaced(base, index, field)),
            Err(ListFileError::Field {
                line: 2,
                column,
                text: field.to_owned(),
                source,
            }),
            "{column} {field:?}"
        );
    }
    let name = parsed(&replaced(base, 3, "Akihabara Station"));
    assert!(
        matches!(
            &name,
            Err(ListFileError::Field {
                column: ListColumn::Name,
                source: ListFieldError::Text(_),
                ..
            })
        ),
        "{name:?}"
    );
}

#[test]
fn a_row_applies_to_a_stored_record_and_keeps_every_other_byte() -> TestResult {
    let names = names()?;
    let original = record(stored(AKIHABARA.0)?)?;
    let edited_row = row(
        "JP1YLA B\tJP1YLA G\tOff\tAkiba\tChiyoda\t434.33\t-\t1.6\tDigital\tOff\tOff\tExact\t35\t41.98\tN\t139\t46.25\tE\t+09:30\tJPN\tJA1\t",
    )?;
    let mut edited = original.clone();
    edited_row.apply_to(&mut edited, &names)?;
    assert_eq!(
        HotspotRow::from_record(&edited, &names)?,
        edited_row,
        "the record holds every field of the row"
    );
    let field_bytes: [Range<usize>; 6] = [0..32, 32..40, 48..56, 56..66, 66..67, 67..68];
    assert!(
        changed(&original, &edited)
            .iter()
            .all(|offset| field_bytes.iter().any(|field| field.contains(offset))),
        "{:?}",
        changed(&original, &edited)
    );
    assert_eq!(
        (edited.previous(), edited.next()),
        (original.previous(), original.next()),
        "the links are kept"
    );
    let unchanged = original.clone();
    let mut target = original;
    let foreign = row(&replaced(&replaced(AKIHABARA.1, 5, "434.33"), 19, "USA"))?;
    assert_eq!(
        foreign.apply_to(&mut target, &names),
        Err(HotspotRowError::VoiceCode {
            column: ListColumn::Aux1,
            row: VoiceCode::new("USA")?,
            stored: VoiceCode::new("JPN")?,
        })
    );
    assert_eq!(target, unchanged, "a refused row changes nothing");
    let mut unobserved_bytes = stored(AKIHABARA.0)?;
    *unobserved_bytes.get_mut(68).ok_or("byte 68")? = 0;
    let mut unobserved = record(unobserved_bytes)?;
    assert_eq!(
        edited_row.apply_to(&mut unobserved, &names),
        Err(HotspotRowError::UnobservedByte {
            offset: 68,
            value: 0
        })
    );
    assert_eq!(
        unobserved,
        record(unobserved_bytes)?,
        "a refused row changes nothing"
    );
    Ok(())
}

#[test]
fn rows_beyond_the_lists_slots_are_refused() -> TestResult {
    let rows = vec![AKIHABARA.1; 31];
    assert_eq!(
        parse_hotspot_list(&file(&rows)),
        Err(ListFileError::TooManyRows {
            count: 31,
            capacity: 30
        })
    );
    let akihabara = row(AKIHABARA.1)?;
    assert_eq!(
        write_hotspot_list(&vec![akihabara.clone(); 31]),
        Err(ListFileError::TooManyRows {
            count: 31,
            capacity: 30
        })
    );
    assert_eq!(
        parse_hotspot_list(&write_hotspot_list(&vec![akihabara; 30])?)?.len(),
        30
    );
    Ok(())
}
