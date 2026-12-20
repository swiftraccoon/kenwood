use super::*;
use crate::memory::configuration::fixture::filled;
use crate::types::Address;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Slot 0 of a stored position: `HOME`, 2026-10-19 12:34:56 UTC, byte 15
/// with the program's upper nibble and fix field 1, 35°41.9700' N,
/// 139°46.2400' E, altitude 40, symbol `/-`, bytes 30 and 31 `FF`.
const HOME: [u8; POSITION_RECORD_SIZE] = [
    b'H', b'O', b'M', b'E', 0, 0, 0, 0, 0, 26, 10, 19, 12, 34, 56, 0xF1, 35, 41, 0xE4, 0x25, 139,
    46, 0x60, 0x09, 40, 0, 0, 0, b'/', b'-', 0xFF, 0xFF,
];

/// A position memory without positions, as firmware 1.02 stores it, with
/// `records` in their slots and `order` where the order begins. `0xFF` in
/// `order` is a place without a position.
fn memory(
    records: &[(u32, [u8; POSITION_RECORD_SIZE])],
    order: &[u8],
) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = filled(&PositionMemory::regions(), 0xFF)?;
    for slot in 0..100 {
        memory.put(0x4_C000 + 32 * slot, &EMPTY_SLOT)?;
    }
    for (slot, record) in records {
        memory.put(0x4_C000 + 32 * slot, record)?;
    }
    memory.put(0x4_CF00, order)?;
    Ok(memory)
}

fn home() -> Result<StoredPosition, Box<dyn std::error::Error>> {
    Ok(StoredPosition::new(
        StoredText::new("HOME")?,
        PositionTime::new(2026, 10, 19, 12, 34, 56)?,
        Latitude::new(LatitudeHemisphere::North, Coordinate::new(35, 41, 9700)?)?,
        Longitude::new(LongitudeHemisphere::East, Coordinate::new(139, 46, 2400)?)?,
        40,
        PositionSymbol::new(b'/', b'-')?,
    ))
}

#[test]
fn an_empty_memory_lists_no_positions() -> TestResult {
    let empty = memory(&[], &[0xFF])?;
    let positions = PositionMemory::read(&empty)?;
    assert!(positions.is_empty(), "{positions:?}");
    let mut stored = empty.clone();
    positions.store(&mut stored)?;
    assert_eq!(stored, empty);
    Ok(())
}

#[test]
fn positions_that_were_not_read_are_neither_read_nor_stored() -> TestResult {
    let mut slots = filled(&[POSITION_MEMORY[0]], 0xFF)?;
    let before = slots.clone();
    let refused = Err(PositionMemoryError::NotRead(NotRead { region: ORDER }));
    assert_eq!(PositionMemory::read(&slots).map(drop), refused);
    let positions = PositionMemory::from_entries(vec![home()?])?;
    assert_eq!(positions.store(&mut slots), refused);
    assert_eq!(slots, before, "nothing is stored by halves");
    Ok(())
}

#[test]
fn a_stored_position_decodes_and_reencodes_its_bytes() -> TestResult {
    let positions = PositionMemory::read(&memory(&[(0, HOME)], &[0])?)?;
    assert_eq!(positions.len(), 1);
    let entry = positions.get(0).ok_or("one entry")?;
    assert_eq!(entry.name.to_string(), "HOME");
    assert_eq!(entry.time.to_string(), "2026-10-19 12:34:56 UTC");
    assert_eq!(entry.gps_fix.get(), 1);
    assert!((entry.latitude.degrees() - 35.6995).abs() < 1e-9);
    assert!((entry.longitude.degrees() - 139.770_666_666_666_7).abs() < 1e-9);
    assert_eq!(entry.altitude, 40);
    assert_eq!(entry.symbol.to_string(), "/-");
    assert_eq!(entry.to_bytes(), HOME);
    let mut fix_zero = HOME;
    fix_zero[15] = 0xF0;
    assert_eq!(home()?.to_bytes(), fix_zero);

    let mut south_west = HOME;
    south_west[15] = 0xFC;
    let decoded = StoredPosition::from_bytes(south_west)?;
    assert_eq!(decoded.latitude.hemisphere(), LatitudeHemisphere::South);
    assert_eq!(decoded.longitude.hemisphere(), LongitudeHemisphere::West);
    assert_eq!((decoded.gps_fix.get(), decoded.flag_bits.get()), (0, 0xF));
    assert_eq!(decoded.to_bytes(), south_west);
    Ok(())
}

#[test]
fn packed_position_fields_reject_truncation_and_preserve_full_stored_altitudes() -> TestResult {
    for raw in 0..=u8::MAX {
        assert_eq!(GpsFixBits::new(raw).is_ok(), raw <= 3, "GPS bits {raw}");
        assert_eq!(
            PositionFlagBits::new(raw).is_ok(),
            raw <= 15,
            "flag bits {raw}"
        );
    }
    for altitude in [i32::MIN, i32::MAX] {
        let mut position = home()?;
        position.gps_fix = GpsFixBits::new(3)?;
        position.flag_bits = PositionFlagBits::new(15)?;
        position.altitude = altitude;
        assert_eq!(StoredPosition::from_bytes(position.to_bytes())?, position);
    }
    Ok(())
}

#[test]
fn the_index_page_orders_the_positions() -> TestResult {
    let mut second = HOME;
    second[0] = b'W';
    let stored = memory(&[(3, HOME), (7, second)], &[7, 0xFF, 3])?;
    let names: Vec<String> = PositionMemory::read(&stored)?
        .iter()
        .map(|entry| entry.name.to_string())
        .collect();
    assert_eq!(names, ["WOME", "HOME"]);
    Ok(())
}

#[test]
fn a_write_stores_the_positions_compactly_in_order() -> TestResult {
    let mut second = HOME;
    second[0] = b'W';
    let mut before = memory(&[(3, HOME), (7, second)], &[7, 3])?;
    let kept = b"no known meaning";
    before.put(0x4_CC80, kept)?;
    before.put(0x4_CF64, kept)?;
    let mut positions = PositionMemory::read(&before)?;
    positions.push(home()?)?;
    let mut after = before.clone();
    positions.store(&mut after)?;
    let mut fresh_home = HOME;
    fresh_home[15] = 0xF0;
    let mut expected = memory(&[(0, second), (1, HOME), (2, fresh_home)], &[0, 1, 2])?;
    expected.put(0x4_CC80, kept)?;
    expected.put(0x4_CF64, kept)?;
    assert_eq!(after, expected);
    assert_eq!(PositionMemory::read(&after)?, positions);
    let pages: Vec<Address> = before
        .replacements(&after)?
        .iter()
        .map(|replacement| replacement.page().address())
        .collect();
    assert_eq!(pages, [Address::new(0x4_C000)?, Address::new(0x4_CF00)?]);
    Ok(())
}

#[test]
fn the_memory_holds_one_hundred_positions() -> TestResult {
    let mut other = home()?;
    other.name = StoredText::new("LAST")?;
    let mut entries = vec![home()?; POSITION_MEMORY_ENTRIES - 1];
    entries.push(other.clone());
    let mut positions = PositionMemory::from_entries(entries)?;
    let mut full = memory(&[], &[0xFF])?;
    positions.store(&mut full)?;
    assert_eq!(PositionMemory::read(&full)?, positions);
    assert_eq!(full.stored(0x4_CC60, 4)?, b"LAST");
    assert_eq!(full.stored(0x4_CF63, 2)?, [99, 0xFF]);

    assert_eq!(positions.push(home()?), Err(PositionMemoryError::Full));
    let too_many = PositionMemory::from_entries(vec![home()?; POSITION_MEMORY_ENTRIES + 1]);
    assert_eq!(too_many, Err(PositionMemoryError::Full));
    assert_eq!(positions.remove(99)?, other);
    assert_eq!(positions.get_mut(99), None);
    let no_entry = |index| PositionMemoryError::NoEntry { index };
    assert_eq!(positions.remove(99), Err(no_entry(99)));
    assert_eq!(positions.remove(0)?, home()?);
    assert_eq!(positions.insert(99, home()?), Err(no_entry(99)));
    positions.insert(0, other.clone())?;
    assert_eq!(positions.iter().position(|entry| *entry == other), Some(0));
    Ok(())
}

#[test]
fn malformed_indexes_and_records_are_refused() -> TestResult {
    let read = |records: &[(u32, [u8; POSITION_RECORD_SIZE])], order: &[u8]| {
        PositionMemory::read(&memory(records, order)?)
            .map_err(|error| -> Box<dyn std::error::Error> { error.into() })
    };
    let refused = |result: Result<PositionMemory, Box<dyn std::error::Error>>, expected: &str| {
        assert!(
            matches!(&result, Err(error) if error.to_string().contains(expected)),
            "{expected}: {result:?}"
        );
    };
    refused(read(&[], &[100]), "slot 100");
    refused(read(&[(0, HOME)], &[0, 0]), "listed twice");
    refused(read(&[], &[5]), "slot 5 is empty");
    let mut month = HOME;
    month[10] = 13;
    refused(read(&[(0, month)], &[0]), "time");
    let mut minutes = HOME;
    minutes[17] = 60;
    refused(read(&[(0, minutes)], &[0]), "position minutes");
    let mut symbol = HOME;
    symbol[29] = 0x7F;
    refused(read(&[(0, symbol)], &[0]), "symbol");
    assert!(PositionTime::new(2026, 2, 29, 0, 0, 0).is_err());
    let leap_day = PositionTime::new(2028, 2, 29, 0, 0, 0)?;
    assert_eq!(leap_day.to_string(), "2028-02-29 00:00:00 UTC");
    assert!(PositionTime::new(2100, 1, 1, 0, 0, 0).is_err());
    Ok(())
}
