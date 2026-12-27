use super::*;
use crate::memory::configuration::fixture::filled;
use crate::types::Address;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Record = [u8; POSITION_RECORD_SIZE];

/// `HOME`, 2026-10-19 12:34:56 UTC, stored with a GPS position, 35°41.9700' N,
/// 139°46.2400' E, altitude 40, symbol `/-`.
const HOME: Record = [
    b'H', b'O', b'M', b'E', 0, 0, 0, 0, 0, 26, 10, 19, 12, 34, 56, 0xF1, 35, 41, 0xE4, 0x25, 139,
    46, 0x60, 0x09, 40, 0, 0, 0, b'/', b'-', 0xFF, 0xFF,
];
/// `HOME` with another name.
const WORK: Record = {
    let mut record = HOME;
    [record[0], record[1], record[2], record[3]] = *b"WORK";
    record
};

/// A position memory without positions, as the radio stores it, with `records`
/// in their slots and `order` where the slot numbers begin.
fn memory(
    records: &[(u32, Record)],
    order: &[u8],
) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = filled(&PositionMemory::regions(), 0xFF)?;
    for slot in 0..100 {
        memory.put(0x4_C000 + 32 * slot, &StoredPosition::UNUSED.bytes)?;
    }
    for (slot, record) in records {
        memory.put(0x4_C000 + 32 * slot, record)?;
    }
    memory.put(0x4_CF00, order)?;
    Ok(memory)
}

/// The number and the name of each position.
fn names(positions: &PositionMemory) -> Vec<(u8, String)> {
    let entries = positions.iter();
    entries
        .map(|(number, position)| (number.get(), position.name().to_string()))
        .collect()
}

fn named(expected: &[(u8, &str)]) -> Vec<(u8, String)> {
    let names = expected.iter();
    names.map(|&(number, name)| (number, name.into())).collect()
}

#[test]
fn a_stored_position_is_read_field_by_field() -> TestResult {
    let mut home = StoredPosition::from_bytes(HOME)?;
    let place = home.place().ok_or("a place")?;
    assert_eq!(home.name().to_string(), "HOME");
    assert_eq!(place.to_string(), "N 35°41.9700' E 139°46.2400'");
    assert_eq!(home.altitude_meters(), Some(40));
    let time = home.time_utc().ok_or("a time")?;
    assert_eq!(time.to_string(), "2026-10-19 12:34:56");
    assert_eq!(home.symbol().ok_or("a symbol")?.to_string(), "/-");

    home.set_name("WORK".parse()?);
    home.set_place(Place::from_degrees(-35.5, -139.75)?);
    home.set_altitude_meters(Some(-2))?;
    home.set_time_utc(None);
    home.set_symbol(PositionSymbol::PROGRAM_DEFAULT);
    let expected: Record = [
        b'W', b'O', b'R', b'K', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFD, 35, 30, 0, 0, 139, 45, 0, 0,
        0xFE, 0xFF, 0xFF, 0xFF, b'\\', b'K', 0xFF, 0xFF,
    ];
    assert_eq!(home.to_bytes(), expected);
    home.set_place(place);
    home.set_time_utc(Some(time));
    assert_eq!(home.to_bytes()[9..24], HOME[9..24], "north and east again");
    Ok(())
}

#[test]
fn a_new_position_has_what_the_official_program_stores() -> TestResult {
    let place = Place::from_degrees(-35.6995, 139.770_667)?;
    let position = StoredPosition::new("ÜBER".parse()?, place);
    let expected: Record = [
        0xDC, b'B', b'E', b'R', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xF4, 35, 41, 0xE4, 0x25, 139, 46,
        0x60, 0x09, 0x41, 0x42, 0x0F, 0, b'\\', b'K', 0xFF, 0xFF,
    ];
    assert_eq!(position.to_bytes(), expected);
    assert_eq!(position.time_utc(), None);
    assert_eq!(position.altitude_meters(), None);
    Ok(())
}

/// Records that the firmware made: a position without a GPS fix while the clock
/// was not set, and one of a station that had sent neither a position nor a
/// symbol.
#[test]
fn a_position_can_lack_everything_but_its_slot() -> TestResult {
    let mut without_time = [0; POSITION_RECORD_SIZE];
    without_time[15] = 0xF1;
    [without_time[28], without_time[29]] = *b"\\K";
    let position = StoredPosition::from_bytes(without_time)?;
    assert!(position.name().is_empty());
    assert_eq!(position.time_utc(), None);
    let place = position.place().ok_or("a place")?;
    assert_eq!(place.to_string(), "N 0°00.0000' E 0°00.0000'");
    assert_eq!(position.altitude_meters(), Some(0));

    let from_a_station: Record = [
        b'S', b'T', b'A', b'T', b'I', b'O', b'N', 0, 0, 26, 1, 1, 0, 1, 4, 0x1D, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x41, 0x42, 0x0F, 0, 0xFF, 0xFF, 0, 0,
    ];
    let mut position = StoredPosition::from_bytes(from_a_station)?;
    assert_eq!(position.place(), None);
    assert_eq!(position.altitude_meters(), None);
    assert_eq!(position.symbol(), None);
    assert!(position.time_utc().is_some());
    assert_eq!(position.to_bytes(), from_a_station);
    let mut without_symbol = from_a_station;
    [without_symbol[28], without_symbol[29]] = *b"  ";
    let nmea = StoredPosition::from_bytes(without_symbol)?;
    assert_eq!(nmea.symbol(), None, "a station that sends NMEA sentences");

    position.set_place(Place::from_degrees(1.0, 1.0)?);
    assert_eq!(position.to_bytes()[15..24], [0x11, 1, 0, 0, 0, 1, 0, 0, 0]);
    Ok(())
}

#[test]
fn the_positions_keep_their_numbers_and_their_bytes() -> TestResult {
    let mut memory = memory(&[(3, HOME), (7, WORK)], &[7, 0xFF, 3])?;
    memory.put(0x4_CC80, b"no known meaning")?;
    memory.put(0x4_CF64, b"no known meaning")?;
    memory.put(0x5_0001, &[3])?;
    let before = memory.clone();
    let mut positions = PositionMemory::read(&memory)?;
    assert_eq!(names(&positions), named(&[(1, "WORK"), (3, "HOME")]));
    assert_eq!((positions.len(), positions.is_empty()), (2, false));
    positions.store(&mut memory)?;
    assert_eq!(memory, before, "nothing was changed");

    let third = PositionNumber::new(3)?;
    let home = positions.get_mut(third).ok_or("position 3")?;
    home.set_name("AT HOME".parse()?);
    positions.store(&mut memory)?;
    let changes = before.replacements(&memory)?;
    let pages: Vec<Address> = changes
        .iter()
        .map(|change| change.page().address())
        .collect();
    assert_eq!(pages, [Address::new(0x4_C000)?], "one position, one page");
    assert_eq!(memory.stored(0x4_C000 + 3 * 32, 9)?, b"AT HOME\0\0");
    Ok(())
}

#[test]
fn a_removed_position_is_no_target_and_leaves_the_others_alone() -> TestResult {
    let mut memory = memory(&[(3, HOME), (7, WORK)], &[7, 0xFF, 3])?;
    memory.put(0x5_0001, &[3])?;
    memory.put(0x5_2001, &[7])?;
    memory.put(0x5_A001, &[3])?;
    let mut positions = PositionMemory::read(&memory)?;
    let (first, third) = (PositionNumber::new(1)?, PositionNumber::new(3)?);
    let targets =
        |positions: &PositionMemory| Profile::ALL.map(|profile| positions.target(profile));
    let (one, three) = (Some(first), Some(third));
    assert_eq!(
        targets(&positions),
        [three, one, None, None, None, three],
        "one target point for each profile"
    );

    let home = StoredPosition::from_bytes(HOME)?;
    assert_eq!(positions.remove(third), Some(home));
    assert_eq!(positions.remove(third), None, "it is gone");
    assert_eq!(targets(&positions), [None, one, None, None, None, None]);
    positions.store(&mut memory)?;
    assert_eq!(memory.stored(0x4_CF00, 4)?, [7, 0xFF, 0xFF, 0xFF]);
    assert_eq!(memory.stored(0x4_C000 + 3 * 32, 32)?, HOME, "as the radio");
    assert_eq!(memory.stored(0x5_0001, 1)?, [0xFF]);
    assert_eq!(memory.stored(0x5_2001, 1)?, [7]);
    assert_eq!(memory.stored(0x5_A001, 1)?, [0xFF]);
    Ok(())
}

#[test]
fn a_position_takes_the_first_free_number_and_a_free_slot() -> TestResult {
    let mut memory = memory(&[(0, HOME), (1, WORK)], &[1, 0xFF, 0])?;
    let mut positions = PositionMemory::read(&memory)?;
    let new = StoredPosition::new("NEW".parse()?, Place::from_degrees(1.0, 2.0)?);
    let number = positions.add(new.clone())?;
    assert_eq!(number.get(), 2);
    positions.set_target(Profile::Pm1, Some(number))?;
    let replaced = PositionNumber::new(1)?;
    positions.set_target(Profile::Pm2, Some(replaced))?;
    positions.set(replaced, new.clone());
    positions.set(PositionNumber::new(100)?, new);
    assert_eq!(
        names(&positions),
        named(&[(1, "NEW"), (2, "NEW"), (3, "HOME"), (100, "NEW")])
    );
    assert_eq!(positions.target(Profile::Pm2), Some(replaced));
    positions.store(&mut memory)?;
    assert_eq!(memory.stored(0x4_CF00, 4)?, [1, 2, 0, 0xFF]);
    assert_eq!(memory.stored(0x4_CF63, 1)?, [3]);
    assert_eq!(memory.stored(0x5_2001, 1)?, [2]);
    assert_eq!(memory.stored(0x5_4001, 1)?, [1], "the slot stays");
    assert_eq!(PositionMemory::read(&memory)?, positions);

    // A target point that was left from a position that is gone.
    memory.put(0x5_8001, &[4])?;
    let mut positions = PositionMemory::read(&memory)?;
    assert_eq!(positions.target(Profile::Pm4), None);
    let fourth = positions.add(StoredPosition::from_bytes(HOME)?)?;
    positions.store(&mut memory)?;
    assert_eq!(memory.stored(0x4_CF03, 1)?, [4]);
    assert_eq!(memory.stored(0x5_8001, 1)?, [0xFF], "not the new one");

    let _home = positions.remove(fourth).ok_or("position 4")?;
    let refused = positions.set_target(Profile::Pm1, Some(fourth));
    let empty = PositionMemoryError::Empty { number: fourth };
    assert_eq!(refused, Err(empty), "there is no such position");
    positions.set_target(Profile::Pm1, None)?;
    assert_eq!(positions.target(Profile::Pm1), None);
    Ok(())
}

#[test]
fn what_cannot_be_read_is_named_kept_and_replaceable() -> TestResult {
    let with = |index: usize, value: u8| {
        let mut record = HOME;
        if let Some(byte) = record.get_mut(index) {
            *byte = value;
        }
        record
    };
    let records = [
        (0, HOME),
        (1, with(4, 1)),
        (2, with(10, 13)),
        (3, with(17, 60)),
        (4, with(29, 0x7F)),
    ];
    let mut memory = memory(&records, &[0, 1, 2, 3, 4, 5, 100, 0])?;
    let before = memory.clone();
    let mut positions = PositionMemory::read(&memory)?;
    assert_eq!(names(&positions), named(&[(1, "HOME")]));
    let reasons: Vec<String> = positions
        .unreadable()
        .map(|reason| reason.to_string())
        .collect();
    let expected = [
        "stored position 2: ",
        "stored position 3: ",
        "stored position 4: ",
        "stored position 5: a symbol has two characters from ! to ~, not the bytes 0x2F 0x7F",
        "stored position 6: its slot is empty",
        "stored position 7: the memory names slot 100, and there are only 100",
        "stored position 8: the memory names slot 0, which a lower number has",
    ];
    assert_eq!(reasons.len(), expected.len(), "{reasons:?}");
    for (reason, expected) in reasons.iter().zip(expected) {
        assert!(reason.starts_with(expected), "{reason}");
    }
    let second = PositionNumber::new(2)?;
    assert_eq!(positions.get(second), None);
    assert_eq!(positions.get_mut(second), None);
    let refused = positions.set_target(Profile::PmOff, Some(second));
    assert!(
        matches!(refused, Err(PositionMemoryError::Entry { number, .. }) if number == second),
        "{refused:?}"
    );
    positions.store(&mut memory)?;
    assert_eq!(memory, before);

    let mut fewer = positions.clone();
    for number in 2..=8 {
        assert_eq!(fewer.remove(PositionNumber::new(number)?), None);
    }
    assert_eq!(fewer.unreadable().next(), None);
    fewer.store(&mut memory)?;
    let mut order = [0xFF; 8];
    order[0] = 0;
    assert_eq!(memory.stored(0x4_CF00, 8)?, order, "they are taken out");

    let work = StoredPosition::from_bytes(WORK)?;
    for number in 2..=8 {
        positions.set(PositionNumber::new(number)?, work.clone());
    }
    assert_eq!(positions.unreadable().next(), None);
    assert_eq!(positions.len(), 8);
    positions.store(&mut memory)?;
    assert_eq!(memory.stored(0x4_CF00, 8)?, [0, 1, 2, 3, 4, 5, 6, 7]);
    Ok(())
}

#[test]
fn there_are_one_hundred_numbers() -> TestResult {
    let mut positions = PositionMemory::default();
    let home = StoredPosition::from_bytes(HOME)?;
    for expected in 1..=100 {
        assert_eq!(positions.add(home.clone())?.get(), expected);
    }
    assert_eq!(positions.add(home), Err(PositionMemoryError::Full));
    let mut full = memory(&[], &[0xFF])?;
    positions.store(&mut full)?;
    assert_eq!(PositionMemory::read(&full)?, positions);
    assert_eq!(full.stored(0x4_CC60, 32)?, HOME, "the last slot");
    assert_eq!(full.stored(0x4_CF63, 2)?, [99, 0xFF]);
    for number in [0, 101] {
        let refused = PositionNumber::new(number);
        let out_of_range = PositionMemoryError::NumberOutOfRange { number };
        assert_eq!(refused, Err(out_of_range));
    }
    Ok(())
}

#[test]
fn an_altitude_is_from_500_meters_below_the_sea_to_15000_above() -> TestResult {
    let mut position = StoredPosition::from_bytes(HOME)?;
    for meters in [-500, 15_000] {
        position.set_altitude_meters(Some(meters))?;
        assert_eq!(position.altitude_meters(), Some(meters));
    }
    for meters in [-501, 15_001, 1_000_001] {
        let refused = position.set_altitude_meters(Some(meters));
        let out_of_range = PositionMemoryError::AltitudeOutOfRange { meters };
        assert_eq!(refused, Err(out_of_range));
    }
    assert_eq!(position.altitude_meters(), Some(15_000), "nothing changed");
    position.set_altitude_meters(None)?;
    assert_eq!(position.altitude_meters(), None);
    Ok(())
}

#[test]
fn positions_that_were_not_read_are_neither_read_nor_stored() -> TestResult {
    let regions = PositionMemory::regions();
    for (missing, region) in regions.iter().enumerate() {
        let mut others = regions.clone();
        let _missing = others.remove(missing);
        let mut memory = filled(&others, 0xFF)?;
        let before = memory.clone();
        let read = PositionMemory::read(&memory);
        assert!(
            matches!(read, Err(PositionMemoryError::NotRead(_))),
            "{region:?}: {read:?}"
        );
        let stored = PositionMemory::default().store(&mut memory);
        assert!(
            matches!(stored, Err(PositionMemoryError::NotRead(_))),
            "{region:?}: {stored:?}"
        );
        assert_eq!(memory, before, "nothing is stored by halves");
    }
    Ok(())
}
