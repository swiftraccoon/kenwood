use super::*;
use crate::file::{ConfigHeader, STARTUP_SCREEN_START};
use crate::protocol::mcp::regions::menu_regions;
use crate::radio::Identity;
use crate::types::{FirmwareIdentity, IMAGE_LENGTH, Page, RadioModel, RadioType};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// The empty-slot form, as the radio's export held it in slots 17 to 99.
const EMPTY: &str = "ffffffffffffffff000000000000000000000000000000000000000000000000000000000000000000000000ffffffffffff0000000000000000000000000000000000000000ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
/// `N0CALL` calling `CQCQCQ` through `W1AW   B` and `W1AW   G` at
/// 2026-09-13 13:37:11, with no suffix or message.
const PLAIN: &str = "7f000000ffffffff4e3043414c4c2020202020204351435143512020573141572020204257314157202020471a090d0d250b20202020202020202020202020202020202020200000000000ff00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
/// `N0CALL` with suffix `D750` calling `CQCQCQ` direct at 2026-09-21
/// 23:05:36 with a twenty-character message.
const MESSAGE: &str = "7f000000ffffffff4e3043414c4c2020443735304351435143512020444952454354202044495245435420201a091517052454657374206d65737361676520323020636861720000000000ff00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
/// `W1AW` with suffix `ID52` direct, with the trailer form a position-sending
/// station leaves: an empty message field and the sender's text
/// `DMR 00000, DStar Test007` plus a carriage return at bytes 77 to 101.
const TAGGED: &str = "7f000000ffffffff5731415720202020494435324351435143512020444952454354202044495245435420201a090d0d251f20202020202020202020202020202020202020200000000000ff00444d522030303030302c20445374617220546573743030370d0000000000000000000000000000000000000000000000000000";
/// The received-position record of a call that carried no position.
const NO_POSITION_HEX: &str = "41420f00ffffffffffffffffffffffff000000000000000000000000000000000000000000000000000000000000000000000000ff000000ffffffffffffffff";
/// An invented position, 47 degrees 12.3400 minutes and 8 degrees 25.6700
/// minutes, locator `JN47FE`, text `Test position text`, symbol `/>`, and
/// `0C 22 00` in bytes 26 to 28.
const POSITION: &str = "f7ffffff2f0c480d08192c1affffffff004a4e343746450000000c22005465737420706f736974696f6e20746578742020002f3e03000000ffffffffffffffff";
/// One record of the 68-byte layout the table held past the records firmware
/// 1.02 wrote.
const LEGACY: &str = "41420f00ffffffffffffffffffffffff00000000000000000000000000000000000000000000000000000000000000000000000000000000ffffffffffffffffff000000";

/// The bytes `hex` spells.
fn hex_bytes(hex: &str) -> Fixture<Vec<u8>> {
    (0..hex.len())
        .step_by(2)
        .map(|index| {
            let digits = hex.get(index..index + 2).ok_or("an even digit count")?;
            Ok(u8::from_str_radix(digits, 16)?)
        })
        .collect()
}

/// The record bytes `hex` spells.
fn bytes(hex: &str) -> Fixture<[u8; RX_HISTORY_RECORD_SIZE]> {
    Ok(hex_bytes(hex)?
        .try_into()
        .map_err(|_raw: Vec<u8>| "a record is 128 bytes")?)
}

/// The received-position record bytes `hex` spells.
fn position_bytes(hex: &str) -> Fixture<[u8; RX_POSITION_RECORD_SIZE]> {
    Ok(hex_bytes(hex)?
        .try_into()
        .map_err(|_raw: Vec<u8>| "a received-position record is 64 bytes")?)
}

/// The populated record `hex` spells.
fn record(hex: &str) -> Fixture<RxHistoryRecord> {
    RxHistoryRecord::from_bytes(bytes(hex)?)?.ok_or_else(|| "a populated record".into())
}

/// The position `bytes` hold.
fn position(bytes: [u8; RX_POSITION_RECORD_SIZE]) -> Fixture<RxPosition> {
    RxPosition::from_bytes(bytes)?.ok_or_else(|| "a position".into())
}

/// The history's slots, each empty except `records`.
fn table(records: &[(u8, [u8; RX_HISTORY_RECORD_SIZE])]) -> Fixture<Vec<u8>> {
    let mut table = EMPTY_SLOT.repeat(usize::from(RX_HISTORY_CAPACITY));
    for (slot, record) in records {
        let start = usize::from(*slot) * RX_HISTORY_RECORD_SIZE;
        table
            .get_mut(start..start + RX_HISTORY_RECORD_SIZE)
            .ok_or("a slot inside the table")?
            .copy_from_slice(record);
    }
    Ok(table)
}

/// The received-position table: records of the 68-byte layout and an `FF`
/// tail, overwritten with the no-position form in each slot of `records` and
/// then with `carried`.
fn positions(
    records: &[(u8, [u8; RX_HISTORY_RECORD_SIZE])],
    carried: &[(u8, [u8; RX_POSITION_RECORD_SIZE])],
) -> Fixture<Vec<u8>> {
    let mut table = hex_bytes(LEGACY)?.repeat(94);
    table.extend_from_slice(&[0xFF; 8]);
    let no_position = position_bytes(NO_POSITION_HEX)?;
    let written = records
        .iter()
        .map(|(slot, _)| (*slot, no_position))
        .chain(carried.iter().copied());
    for (slot, record) in written {
        let start = usize::from(slot) * RX_POSITION_RECORD_SIZE;
        table
            .get_mut(start..start + RX_POSITION_RECORD_SIZE)
            .ok_or("a slot inside the table")?
            .copy_from_slice(&record);
    }
    Ok(table)
}

/// An image holding `history` and `positions` at their addresses and `5A`
/// elsewhere.
fn image(history: &[u8], positions: &[u8]) -> Fixture<MemoryImage> {
    let mut image = vec![0x5A; IMAGE_LENGTH];
    for (address, table) in [
        (RX_HISTORY_ADDRESS, history),
        (RX_POSITION_ADDRESS, positions),
    ] {
        let start = address as usize;
        image
            .get_mut(start..start + table.len())
            .ok_or("the table inside the image")?
            .copy_from_slice(table);
    }
    Ok(MemoryImage::from_bytes(image)?)
}

/// An image holding `records`, the no-position form for each, and `carried`.
fn stored(
    records: &[(u8, [u8; RX_HISTORY_RECORD_SIZE])],
    carried: &[(u8, [u8; RX_POSITION_RECORD_SIZE])],
) -> Fixture<MemoryImage> {
    image(&table(records)?, &positions(records, carried)?)
}

fn identity() -> Fixture<Identity> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.02")?,
        radio_type: RadioType::new("K,2,1")?,
    })
}

#[test]
fn a_record_decodes_every_field() -> TestResult {
    let plain = record(PLAIN)?;
    assert_eq!(plain.my_callsign(), "N0CALL  ");
    assert_eq!(plain.my_suffix(), "    ");
    assert_eq!(plain.ur_callsign(), "CQCQCQ  ");
    assert_eq!(plain.rpt1_callsign(), "W1AW   B");
    assert_eq!(plain.rpt2_callsign(), "W1AW   G");
    assert_eq!(
        plain.message(),
        " ".repeat(20),
        "an empty message is spaces"
    );
    assert_eq!(
        plain.received().components(),
        ClockComponents {
            year: 2026,
            month: 9,
            day: 13,
            hour: 13,
            minute: 37,
            second: 11,
        },
        "1A 09 0D 0D 25 0B is 2026-09-13 13:37:11"
    );
    let message = record(MESSAGE)?;
    assert_eq!(message.my_suffix(), "D750");
    assert_eq!(message.rpt1_callsign(), "DIRECT  ");
    assert_eq!(message.rpt2_callsign(), "DIRECT  ");
    assert_eq!(message.message(), "Test message 20 char");
    assert_eq!(message.received().to_string(), "2026-09-21 23:05:36");
    for field in RxHistoryField::ALL {
        assert_eq!(
            message.text(field).len(),
            field.range().len(),
            "{field} keeps its padding"
        );
    }
    Ok(())
}

#[test]
fn the_empty_slot_form_holds_no_record() -> TestResult {
    assert_eq!(bytes(EMPTY)?, EMPTY_SLOT, "the empty form is the radio's");
    assert_eq!(RxHistoryRecord::from_bytes(EMPTY_SLOT)?, None);
    let erased = RxHistoryRecord::from_bytes([0xFF; RX_HISTORY_RECORD_SIZE]);
    assert!(
        matches!(erased, Err(RxHistoryError::MalformedText { .. })),
        "an erased slot is not the empty form: {erased:?}"
    );
    Ok(())
}

#[test]
fn a_record_keeps_its_unnamed_bytes() -> TestResult {
    let tagged = record(TAGGED)?;
    assert_eq!(tagged.to_bytes(), bytes(TAGGED)?, "every byte is kept");
    assert_eq!(
        tagged.to_bytes().get(77..80),
        Some(b"DMR".as_slice()),
        "the trailer's text is carried, not decoded"
    );
    assert_eq!(tagged.my_callsign(), "W1AW    ");
    assert_eq!(tagged.my_suffix(), "ID52");
    let mut prefix = bytes(PLAIN)?;
    prefix
        .get_mut(..8)
        .ok_or("the prefix")?
        .copy_from_slice(&[0x12; 8]);
    assert_eq!(
        RxHistoryRecord::from_bytes(prefix)?.map(|stored| stored.to_bytes()),
        Some(prefix),
        "bytes 0 to 7 are opaque"
    );
    Ok(())
}

#[test]
fn text_outside_printable_ascii_is_refused() -> TestResult {
    for field in RxHistoryField::ALL {
        for byte in [0x00, 0x09, 0x0D, 0x7F, 0x80, 0xFF] {
            let mut raw = bytes(MESSAGE)?;
            *raw.get_mut(field.range().end - 1).ok_or("the field")? = byte;
            let result = RxHistoryRecord::from_bytes(raw);
            assert!(
                matches!(
                    &result,
                    Err(RxHistoryError::MalformedText { field: refused, bytes })
                        if *refused == field && bytes.last() == Some(&byte)
                ),
                "{field} byte {byte:#04X}: {result:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn clock_bytes_outside_the_calendar_are_refused() -> TestResult {
    for time in [
        [100, 1, 1, 0, 0, 0],
        [26, 0, 1, 0, 0, 0],
        [26, 13, 1, 0, 0, 0],
        [26, 2, 29, 0, 0, 0],
        [26, 4, 31, 0, 0, 0],
        [26, 9, 0, 0, 0, 0],
        [26, 9, 13, 24, 0, 0],
        [26, 9, 13, 13, 60, 0],
        [26, 9, 13, 13, 37, 60],
        [0xFF; 6],
    ] {
        let mut raw = bytes(PLAIN)?;
        raw.get_mut(TIME).ok_or("the time")?.copy_from_slice(&time);
        let result = RxHistoryRecord::from_bytes(raw);
        assert!(
            matches!(&result, Err(RxHistoryError::InvalidTime { bytes, .. }) if *bytes == time),
            "{time:?}: {result:?}"
        );
    }
    for (time, text) in [
        ([28, 2, 29, 23, 59, 59], "2028-02-29 23:59:59"),
        ([0, 1, 1, 0, 0, 0], "2000-01-01 00:00:00"),
        ([99, 12, 31, 23, 59, 59], "2099-12-31 23:59:59"),
    ] {
        let mut raw = bytes(PLAIN)?;
        raw.get_mut(TIME).ok_or("the time")?.copy_from_slice(&time);
        assert_eq!(
            RxHistoryRecord::from_bytes(raw)?.map(|stored| stored.received().to_string()),
            Some(text.to_owned()),
            "the year counts from 2000"
        );
    }
    Ok(())
}

#[test]
fn the_history_lists_its_records_in_slot_order() -> TestResult {
    let history = RxHistory::read(&stored(
        &[
            (0, bytes(PLAIN)?),
            (1, bytes(MESSAGE)?),
            (2, bytes(TAGGED)?),
            (99, bytes(PLAIN)?),
        ],
        &[],
    )?)?;
    assert_eq!(history.len(), 4);
    assert!(!history.is_empty(), "four slots hold records");
    let slots: Vec<u8> = history.iter().map(|(slot, _)| slot.index()).collect();
    assert_eq!(slots, [0, 1, 2, 99], "records are listed in slot order");
    assert_eq!(history.get(RxHistorySlot::new(1)?), Some(&record(MESSAGE)?));
    assert_eq!(
        history.get(RxHistorySlot::new(3)?),
        None,
        "an empty slot holds no record"
    );
    let mut borrowed = (&history).into_iter();
    assert_eq!(borrowed.len(), 4);
    assert_eq!(borrowed.next_back().map(|(slot, _)| slot.index()), Some(99));
    assert_eq!(borrowed.next().map(|(slot, _)| slot.index()), Some(0));
    let owned: Vec<(RxHistorySlot, RxHistoryRecord)> = history.clone().into_iter().collect();
    assert_eq!(
        owned
            .last()
            .map(|(slot, record)| (slot.index(), record.to_bytes())),
        Some((99, bytes(PLAIN)?)),
        "ownership transfer keeps every record byte"
    );
    let empty = RxHistory::read(&stored(&[], &[])?)?;
    assert!(
        empty.is_empty(),
        "the empty form in every slot is no record"
    );
    assert_eq!(empty, RxHistory::default());
    Ok(())
}

#[test]
fn a_refused_record_names_its_slot() -> TestResult {
    let mut malformed = bytes(PLAIN)?;
    *malformed.get_mut(50).ok_or("the message")? = 0x00;
    let result = RxHistory::read(&stored(&[(0, bytes(PLAIN)?), (4, malformed)], &[])?);
    assert!(
        matches!(
            &result,
            Err(RxHistoryError::Record { slot, source })
                if slot.index() == 4
                    && matches!(**source, RxHistoryError::MalformedText { field: RxHistoryField::Message, .. })
        ),
        "{result:?}"
    );
    let erased = RxHistory::read(&stored(&[(7, [0xFF; RX_HISTORY_RECORD_SIZE])], &[])?);
    assert!(
        matches!(&erased, Err(RxHistoryError::Record { slot, .. }) if slot.index() == 7),
        "an erased slot is refused, not skipped: {erased:?}"
    );
    Ok(())
}

#[test]
fn both_file_layouts_hold_the_history() -> TestResult {
    let records = [(0, bytes(PLAIN)?), (16, bytes(TAGGED)?)];
    let carried = [(16, position_bytes(POSITION)?)];
    let expected = RxHistory::read(&stored(&records, &carried)?)?;
    assert_eq!(expected.len(), 2);
    assert!(
        expected.position(RxHistorySlot::new(16)?).is_some(),
        "the position is read from the file"
    );
    let radio_type = RadioType::new("K,2,1")?;
    for header in [
        ConfigHeader::for_radio_export(&radio_type, &FirmwareIdentity::new("1.02")?)?,
        ConfigHeader::for_mcp_d750(&radio_type)?,
    ] {
        let mut file_image = stored(&records, &carried)?.into_bytes();
        file_image.truncate(header.layout().image_bytes());
        let file = RadioConfig::new(header, file_image)?;
        assert_eq!(
            RxHistory::from_d750(&file)?,
            expected,
            "the {:?} layout holds the history",
            file.layout()
        );
    }
    Ok(())
}

/// The pages of `region` holding `table`.
fn pages(region: Region, table: &[u8]) -> Fixture<Vec<(Page, Vec<u8>)>> {
    region
        .pages()
        .into_iter()
        .map(|page| {
            let start = (page.address().as_u32() - region.start()) as usize;
            Ok((
                page,
                table
                    .get(start..start + page.len())
                    .ok_or("a page")?
                    .to_vec(),
            ))
        })
        .collect()
}

#[test]
fn a_capture_must_hold_the_history_and_its_positions() -> TestResult {
    let standard: Vec<(Page, Vec<u8>)> = menu_regions()
        .into_iter()
        .flat_map(Region::pages)
        .map(|page| (page, vec![0x42; page.len()]))
        .collect();
    let backup = Configuration::from_pages(identity()?, standard.clone())?;
    assert_eq!(
        RxHistory::from_configuration(&backup),
        Err(RxHistoryError::Uncovered {
            start: 0x2_0000,
            end: 0x2_3200
        }),
        "a standard backup does not hold the history"
    );
    let records = [(5, bytes(MESSAGE)?)];
    let history_pages = pages(RX_HISTORY_REGION, &table(&records)?)?;
    let position_pages = pages(
        RX_POSITION_REGION,
        &positions(&records, &[(5, position_bytes(POSITION)?)])?,
    )?;
    let radio = identity()?;
    let capture = |history: &[(Page, Vec<u8>)], positions: &[(Page, Vec<u8>)]| {
        Configuration::from_pages(
            radio.clone(),
            standard.iter().chain(history).chain(positions).cloned(),
        )
    };
    let history = RxHistory::from_configuration(&capture(&history_pages, &position_pages)?)?;
    assert_eq!(
        history
            .iter()
            .map(|(slot, record)| (slot.index(), record.message()))
            .collect::<Vec<_>>(),
        [(5, "Test message 20 char")]
    );
    assert_eq!(
        history
            .position(RxHistorySlot::new(5)?)
            .map(RxPosition::locator),
        Some("JN47FE")
    );
    assert_eq!(
        RxHistory::from_configuration(&capture(&history_pages, &[])?),
        Err(RxHistoryError::Uncovered {
            start: 0x2_3400,
            end: 0x2_4D00
        }),
        "the position table must be read too"
    );
    assert!(
        matches!(
            RxHistory::from_configuration(&capture(
                history_pages.get(1..).ok_or("pages")?,
                &position_pages
            )?),
            Err(RxHistoryError::Uncovered { .. })
        ),
        "every byte of the history must be read"
    );
    Ok(())
}

#[test]
fn slots_and_the_regions_bound_the_tables() -> TestResult {
    assert_eq!(
        RxHistorySlot::new(100),
        Err(RxHistoryError::SlotOutOfRange { index: 100 })
    );
    assert_eq!(RxHistorySlot::new(0)?.address(), RX_HISTORY_ADDRESS);
    assert_eq!(RxHistorySlot::new(99)?.address(), 0x2_3180);
    assert_eq!(
        RxHistorySlot::try_from(42)?.to_string(),
        "RX history slot 42"
    );
    assert_eq!(u8::from(RxHistorySlot::new(7)?), 7);
    assert_eq!(RX_HISTORY_REGION.start(), RX_HISTORY_ADDRESS);
    assert_eq!(
        RX_HISTORY_REGION.len(),
        u32::from(RX_HISTORY_CAPACITY) * RECORD_SIZE_U32,
        "the region spans every slot"
    );
    assert_eq!(
        TABLE_SIZE,
        usize::from(RX_HISTORY_CAPACITY) * RX_HISTORY_RECORD_SIZE
    );
    assert_eq!(RX_POSITION_REGION.start(), RX_POSITION_ADDRESS);
    assert_eq!(
        POSITION_TABLE_SIZE,
        usize::from(RX_HISTORY_CAPACITY) * RX_POSITION_RECORD_SIZE,
        "the position table holds one record per slot"
    );
    assert_eq!(RX_POSITION_REGION.len() as usize, POSITION_TABLE_SIZE);
    assert!(
        RX_HISTORY_REGION.end() <= RX_POSITION_REGION.start(),
        "the tables do not overlap"
    );
    assert!(
        RX_POSITION_REGION.end() as usize <= STARTUP_SCREEN_START,
        "the short file layout holds both tables"
    );
    for table in [RX_HISTORY_REGION, RX_POSITION_REGION] {
        assert!(
            menu_regions()
                .iter()
                .all(|region| region.end() <= table.start() || table.end() <= region.start()),
            "no standard region overlaps {table:?}"
        );
    }
    Ok(())
}

#[test]
fn a_position_record_decodes_its_fields_and_keeps_its_bytes() -> TestResult {
    let raw = position_bytes(POSITION)?;
    let carried = position(raw)?;
    assert_eq!(carried.latitude(), Coordinate::new(47, 12, 3400)?);
    assert_eq!(carried.longitude(), Coordinate::new(8, 25, 6700)?);
    assert_eq!(carried.locator(), "JN47FE");
    assert_eq!(carried.text(), "Test position text  ");
    assert_eq!(carried.symbol(), PositionSymbol::new(b'/', b'>')?);
    assert_eq!(carried.to_bytes(), raw, "every byte is kept");
    let mut opaque = raw;
    for offset in [12, 16, 23, 26, 27, 28, 52, 55] {
        *opaque.get_mut(offset).ok_or("an opaque byte")? = 0x5A;
    }
    assert_eq!(
        position(opaque)?.to_bytes(),
        opaque,
        "bytes 12 to 16, 23 to 28 and 52 to 55 are carried, not decoded"
    );
    assert_eq!(
        RxPosition::from_bytes(position_bytes(NO_POSITION_HEX)?)?,
        None,
        "the no-position form holds no position"
    );
    Ok(())
}

#[test]
fn the_locator_must_be_the_positions_in_some_hemisphere() -> TestResult {
    let raw = position_bytes(POSITION)?;
    let with_locator = |locator: &[u8; 6]| -> Fixture<[u8; RX_POSITION_RECORD_SIZE]> {
        let mut changed = raw;
        changed
            .get_mut(LOCATOR)
            .ok_or("the locator")?
            .copy_from_slice(locator);
        Ok(changed)
    };
    for other_hemisphere in [b"IN57SE", b"JE42FT", b"IE52ST"] {
        assert!(
            RxPosition::from_bytes(with_locator(other_hemisphere)?)?.is_some(),
            "the stored values identify no hemisphere, so {other_hemisphere:?} is theirs too"
        );
    }
    for wrong in [b"JN47FF", b"JN46FE", b"jn47fe", b"PM95TQ"] {
        assert_eq!(
            RxPosition::from_bytes(with_locator(wrong)?),
            Err(RxHistoryError::LocatorMismatch { locator: *wrong }),
            "the stored values do not reproduce {wrong:?}"
        );
    }
    let mut moved = raw;
    *moved.get_mut(5).ok_or("the latitude minutes")? = 15;
    assert_eq!(
        RxPosition::from_bytes(moved),
        Err(RxHistoryError::LocatorMismatch {
            locator: *b"JN47FE"
        }),
        "a latitude in another subsquare does not reproduce the stored locator"
    );
    Ok(())
}

#[test]
fn locators_follow_the_maidenhead_grid() -> TestResult {
    let at = |latitude: (u8, u8, u16), longitude: (u8, u8, u16), south, west| -> Fixture<_> {
        Ok(maidenhead(
            Coordinate::new(latitude.0, latitude.1, latitude.2)?,
            Coordinate::new(longitude.0, longitude.1, longitude.2)?,
            south,
            west,
        ))
    };
    for (south, west) in [(false, false), (false, true), (true, false), (true, true)] {
        assert_eq!(
            at((0, 0, 0), (0, 0, 0), south, west)?,
            Some(*b"JJ00AA"),
            "zero lies at the corner of field JJ"
        );
    }
    for (south, west, locator) in [
        (false, false, b"KK00AA"),
        (false, true, b"IK00AA"),
        (true, false, b"KI00AA"),
        (true, true, b"II00AA"),
    ] {
        assert_eq!(at((10, 0, 0), (20, 0, 0), south, west)?, Some(*locator));
    }
    assert_eq!(
        at((47, 12, 3400), (8, 25, 6700), false, false)?,
        Some(*b"JN47FE")
    );
    assert_eq!(
        at((90, 0, 0), (0, 0, 0), false, false)?,
        None,
        "the north pole"
    );
    assert_eq!(
        at((0, 0, 0), (180, 0, 0), false, false)?,
        None,
        "180 degrees east"
    );
    assert_eq!(at((90, 0, 0), (180, 0, 0), true, true)?, Some(*b"AA00AA"));
    Ok(())
}

#[test]
fn position_fields_outside_their_domains_are_refused() -> TestResult {
    let raw = position_bytes(POSITION)?;
    let changed =
        |offset: usize, value: &[u8]| -> Fixture<Result<Option<RxPosition>, RxHistoryError>> {
            let mut bytes = raw;
            bytes
                .get_mut(offset..offset + value.len())
                .ok_or("inside the record")?
                .copy_from_slice(value);
            Ok(RxPosition::from_bytes(bytes))
        };
    for (offset, value) in [
        (0, &[0xF6][..]),
        (3, &[0x00]),
        (49, &[0x20]),
        (56, &[0x00]),
        (63, &[0xFE]),
    ] {
        assert!(
            matches!(
                changed(offset, value)?,
                Err(RxHistoryError::UnknownPositionForm { .. })
            ),
            "byte {offset} = {value:02X?} leaves both forms"
        );
    }
    let mut almost_none = position_bytes(NO_POSITION_HEX)?;
    *almost_none.get_mut(20).ok_or("byte 20")? = 1;
    assert!(
        matches!(
            RxPosition::from_bytes(almost_none),
            Err(RxHistoryError::UnknownPositionForm { .. })
        ),
        "the no-position form is matched whole"
    );
    for (offset, value) in [(4, 91), (5, 60), (8, 181), (9, 60)] {
        assert!(
            matches!(
                changed(offset, &[value])?,
                Err(RxHistoryError::PositionCoordinate { .. })
            ),
            "byte {offset} = {value}"
        );
    }
    assert!(
        matches!(
            changed(6, &[0x10, 0x27])?,
            Err(RxHistoryError::PositionCoordinate { .. })
        ),
        "ten thousand ten-thousandths of a minute"
    );
    for byte in [0x00, 0x09, 0x7F, 0xFF] {
        assert_eq!(
            changed(48, &[byte])?,
            Err(RxHistoryError::MalformedPositionText {
                bytes: [b"Test position text ".as_slice(), &[byte]].concat()
            }),
            "text byte {byte:#04X}"
        );
    }
    for symbol in [*b" >", [b'/', 0x00]] {
        assert_eq!(
            changed(50, &symbol)?,
            Err(RxHistoryError::MalformedSymbol { bytes: symbol })
        );
    }
    Ok(())
}

#[test]
fn only_the_records_slots_are_read_in_the_position_table() -> TestResult {
    let records = [
        (0, bytes(PLAIN)?),
        (1, bytes(TAGGED)?),
        (2, bytes(MESSAGE)?),
    ];
    let history = RxHistory::read(&stored(&records, &[(1, position_bytes(POSITION)?)])?)?;
    assert_eq!(
        history.len(),
        3,
        "the 68-byte records after slot 2 are never decoded"
    );
    assert_eq!(
        history
            .position(RxHistorySlot::new(1)?)
            .map(RxPosition::to_bytes),
        Some(position_bytes(POSITION)?)
    );
    for slot in [0, 2, 3, 99] {
        assert_eq!(
            history.position(RxHistorySlot::new(slot)?),
            None,
            "slot {slot} carried no position or holds no record"
        );
    }
    let legacy: [u8; RX_POSITION_RECORD_SIZE] = hex_bytes(LEGACY)?
        .get(..RX_POSITION_RECORD_SIZE)
        .ok_or("a legacy prefix")?
        .try_into()?;
    let refused = RxHistory::read(&stored(&records, &[(2, legacy)])?);
    assert!(
        matches!(
            &refused,
            Err(RxHistoryError::Record { slot, source })
                if slot.index() == 2
                    && matches!(**source, RxHistoryError::UnknownPositionForm { .. })
        ),
        "a record's slot must hold one of the two forms: {refused:?}"
    );
    Ok(())
}
