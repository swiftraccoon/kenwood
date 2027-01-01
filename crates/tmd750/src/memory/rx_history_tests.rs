use super::*;
use crate::file::{D750File, D750Header, D750Layout};
use crate::memory::configuration::fixture::{filled, standard, whole};
use crate::types::{ClockComponents, Coordinate, LatitudeHemisphere, LongitudeHemisphere};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// An empty slot, as in a new radio.
const EMPTY: &str = "ffffffffffffffff000000000000000000000000000000000000000000000000000000000000000000000000ffffffffffff0000000000000000000000000000000000000000ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
/// `N0CALL` calls `CQCQCQ` through `W1AW   B` and `W1AW   G` at
/// 2026-09-13 13:37:11, with no suffix and no message, through the DV Gateway.
const PLAIN: &str = "7f000000ffffffff4e3043414c4c2020202020204351435143512020573141572020204257314157202020471a090d0d250b20202020202020202020202020202020202020200000000000ff00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
/// `N0CALL` with the suffix `D750` calls `CQCQCQ` directly at 2026-09-21
/// 23:05:36 on 145.670 MHz, with a message of twenty characters.
const MESSAGE: &str = "7f00000070bfae084e3043414c4c2020443735304351435143512020444952454354202044495245435420201a091517052454657374206d65737361676520323020636861720000000000ff00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
/// `W1AW` with the suffix `ID52` calls directly, with no message and the
/// comment `DMR 00000, DStar Test007`, which a carriage return ends.
const COMMENT: &str = "7f000000ffffffff5731415720202020494435324351435143512020444952454354202044495245435420201a090d0d251f20202020202020202020202020202020202020200000000000ff00444d522030303030302c20445374617220546573743030370d0000000000000000000000000000000000000000000000000000";
/// The position of a call without one.
const NO_POSITION: &str = "41420f00ffffffffffffffffffffffff000000000000000000000000000000000000000000000000000000000000000000000000ff000000ffffffffffffffff";
/// 47 degrees 12.34 minutes north and 8 degrees 25.67 minutes east at 9 meters
/// below the sea, sent at 12:34:00, with the comment `Test position text`.
const BELOW_THE_SEA: &str = "f7ffffff2f0c480d08192c1affffffff004a4e343746450000000c22005465737420706f736974696f6e20746578742020002f3e03000000ffffffffffffffff";
/// The same place at 305 meters with the course 90 degrees and 36 knots, sent
/// at 01:23:45, with a comment that a carriage return ends.
const ON_THE_ROAD: &str = "310100002f0c480d08192c1a5a002400004a4e3437464500000001172d206f6e2074686520726f61640d00000000000000002f3e07000400ffffffffffffffff";
/// 33 degrees 45.5 minutes south and 71 degrees 12.25 minutes west, without an
/// altitude, a course or a time.
const SOUTH_WEST: &str = "41420f00212d8813470cc409ffffffff30464634364a460000000000006f62696c650d0000000000000000000000000000002f2d03000000ffffffffffffffff";
/// 33 degrees 45.5 minutes south and 151 degrees 12.25 minutes east at 37
/// meters from the sentences of a GPS receiver, sent at 2026-09-03 01:23:45.
const FROM_NMEA: &str = "25000000212d8813970cc4095a000c0020514635364f461a090301172d0000000000000000000000000000000000000000000000ff000000ffffffffffffffff";
/// A record of 68 bytes, which the table of a radio had behind its last call.
const OLD_FORM: &str = "41420f00ffffffffffffffffffffffff00000000000000000000000000000000000000000000000000000000000000000000000000000000ffffffffffffffffff000000";

type Record = [u8; RX_HISTORY_RECORD_SIZE];
type Position = [u8; RX_POSITION_RECORD_SIZE];

fn hex(text: &str) -> Fixture<Vec<u8>> {
    let digits = text.as_bytes().as_chunks::<2>().0.iter();
    digits
        .map(|pair| Ok(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?))
        .collect()
}

fn array<const N: usize>(text: &str) -> Fixture<[u8; N]> {
    let bytes = hex(text)?.try_into();
    bytes.map_err(|bytes: Vec<u8>| format!("{} bytes in place of {N}", bytes.len()).into())
}

/// A call with this record and this position.
fn call(record: &str, position: &str) -> Fixture<ReceivedCall> {
    Ok(ReceivedCall {
        record: array(record)?,
        position: array(position)?,
    })
}

/// The call of `record`, received at 2026-09-13 13:37 and this second.
fn at(record: &str, second: u8) -> Fixture<Record> {
    let mut record: Record = array(record)?;
    let time = record.get_mut(44..50).ok_or("the time")?;
    time.copy_from_slice(&[26, 9, 13, 13, 37, second]);
    Ok(record)
}

/// A memory whose history has these calls in these slots, each with its
/// position. The other slots are as in a new radio, and the table of the
/// positions has records of another form there.
fn memory(calls: &[(usize, Record, Position)]) -> Fixture<Configuration> {
    let mut memory = whole(0x5A)?;
    let [records, positions] = RX_HISTORY;
    let empty: Record = array(EMPTY)?;
    let mut old: Vec<u8> = hex(OLD_FORM)?.repeat(94);
    old.resize(positions.len() as usize, 0xFF);
    memory.bytes_mut(positions)?.copy_from_slice(&old);
    let (slots, _none) = memory.bytes_mut(records)?.as_chunks_mut();
    slots.fill(empty);
    for (slot, record, position) in calls {
        let (slots, _none) = memory.bytes_mut(records)?.as_chunks_mut();
        *slots.get_mut(*slot).ok_or("a slot of the calls")? = *record;
        let (slots, _none) = memory.bytes_mut(positions)?.as_chunks_mut();
        *slots.get_mut(*slot).ok_or("a slot of the positions")? = *position;
    }
    Ok(memory)
}

/// What the two tables have in `slot`.
fn slot(memory: &Configuration, slot: usize) -> Fixture<(Record, Position)> {
    let [records, positions] = RX_HISTORY;
    let (records, _none) = memory.bytes(records)?.as_chunks();
    let (positions, _none) = memory.bytes(positions)?.as_chunks();
    let record = records.get(slot).ok_or("a slot of the calls")?;
    Ok((
        *record,
        *positions.get(slot).ok_or("a slot of the positions")?,
    ))
}

#[test]
fn a_call_gives_its_fields_without_the_filling() -> TestResult {
    let plain = call(PLAIN, NO_POSITION)?;
    assert_eq!(plain.my_callsign(), StoredCallsign::new("N0CALL")?);
    assert_eq!(plain.my_suffix(), "");
    assert_eq!(plain.ur_callsign(), StoredCallsign::new("CQCQCQ")?);
    assert_eq!(plain.rpt1_callsign(), StoredCallsign::new("W1AW   B")?);
    assert_eq!(plain.rpt2_callsign(), StoredCallsign::new("W1AW   G")?);
    assert_eq!(plain.message(), "", "a message of spaces");
    assert_eq!(plain.comment(), "");
    assert_eq!(plain.frequency(), None, "a call through the DV Gateway");
    assert_eq!(plain.position(), None);
    assert_eq!(
        plain.received().map(RealTimeClock::components),
        Some(ClockComponents {
            year: 2026,
            month: 9,
            day: 13,
            hour: 13,
            minute: 37,
            second: 11,
        }),
        "1A 09 0D 0D 25 0B"
    );

    let message = call(MESSAGE, NO_POSITION)?;
    assert_eq!(message.my_suffix(), "D750");
    assert_eq!(message.rpt1_callsign(), StoredCallsign::DIRECT);
    assert_eq!(message.message(), "Test message 20 char");
    assert_eq!(message.message_bytes(), *b"Test message 20 char");
    assert_eq!(
        message.frequency().map(Frequency::as_hz),
        Some(145_670_000),
        "a call on a band"
    );

    let comment = call(COMMENT, NO_POSITION)?;
    assert_eq!(comment.comment(), "DMR 00000, DStar Test007");
    assert_eq!(
        comment.to_bytes(),
        (array(COMMENT)?, array(NO_POSITION)?),
        "the bytes are kept"
    );
    assert!(
        format!("{message:?}").contains("message: \"Test message 20 char\""),
        "{message:?}"
    );
    Ok(())
}

#[test]
fn a_field_without_a_sense_costs_no_call() -> TestResult {
    let changed = |offset: usize, bytes: &[u8]| -> Fixture<ReceivedCall> {
        let mut call = call(MESSAGE, NO_POSITION)?;
        let field = call.record.get_mut(offset..offset + bytes.len());
        field.ok_or("a field of the call")?.copy_from_slice(bytes);
        Ok(call)
    };
    for time in [[0xFF; 6], [26, 13, 1, 0, 0, 0], [26, 2, 29, 0, 0, 0]] {
        assert_eq!(changed(44, &time)?.received(), None, "{time:?}");
    }
    assert_eq!(
        changed(44, &[28, 2, 29, 23, 59, 59])?
            .received()
            .map(|time| time.to_string()),
        Some("2028-02-29 23:59:59".to_owned())
    );
    assert_eq!(changed(4, &[0; 4])?.frequency(), None, "0 Hz");
    let callsign = changed(8, b"N0\x80ALL\0 ")?.my_callsign();
    assert_eq!(callsign.as_bytes(), b"N0\x80ALL\0\0", "noise is kept");
    assert_eq!(
        changed(50, b"Gr\xFC\xDFe\x07\0\0aus K\xF6ln \0\0 ")?.message(),
        "Gr\u{FC}\u{DF}e\u{FFFD}\u{FFFD}\u{FFFD}aus K\u{F6}ln",
        "a byte is a character, and a control character is none"
    );
    let full = [b'x'; 42];
    assert_eq!(
        changed(77, &full)?.comment().len(),
        42,
        "a comment without a carriage return"
    );
    Ok(())
}

#[test]
fn a_position_has_its_hemispheres_and_what_the_station_sent() -> TestResult {
    let position = |record: &str| -> Fixture<RxPosition> {
        Ok(call(PLAIN, record)?.position().ok_or("a position")?)
    };
    let below = position(BELOW_THE_SEA)?;
    let north = Latitude::new(LatitudeHemisphere::North, Coordinate::new(47, 12, 3400)?)?;
    let east = Longitude::new(LongitudeHemisphere::East, Coordinate::new(8, 25, 6700)?)?;
    let car = PositionSymbol::new(b'/', b'>')?;
    assert_eq!(
        below,
        RxPosition {
            latitude: north,
            longitude: east,
            altitude_meters: Some(-9),
            course_degrees: None,
            speed_knots: None,
            sent: RxPositionTime::from_stored([0, 0, 0, 12, 34, 0]),
            symbol: Some(car),
            locator: "JN47FE".to_owned(),
        }
    );
    let road = position(ON_THE_ROAD)?;
    assert_eq!((road.latitude, road.longitude), (north, east));
    assert_eq!(road.altitude_meters, Some(305));
    assert_eq!(road.course_degrees, Some(90));
    assert_eq!(road.speed_knots, Some(36));
    assert_eq!(
        road.sent.map(|sent| sent.to_string()).as_deref(),
        Some("01:23:45 UTC"),
        "a time without a date"
    );

    let south_west = position(SOUTH_WEST)?;
    let south = Latitude::new(LatitudeHemisphere::South, Coordinate::new(33, 45, 5000)?)?;
    assert_eq!(south_west.latitude, south);
    assert_eq!(
        south_west.longitude,
        Longitude::new(LongitudeHemisphere::West, Coordinate::new(71, 12, 2500)?)?
    );
    assert_eq!(south_west.altitude_meters, None);
    assert_eq!(south_west.sent, None);

    let nmea = position(FROM_NMEA)?;
    assert_eq!(nmea.latitude, south);
    assert_eq!(nmea.longitude.hemisphere(), LongitudeHemisphere::East);
    assert_eq!(nmea.symbol, None, "NMEA has no symbol");
    let sent = nmea.sent.ok_or("a time")?;
    assert_eq!(sent.date(), Some((2026, 9, 3)));
    assert_eq!((sent.hour(), sent.minute(), sent.second()), (1, 23, 45));
    assert_eq!(sent.to_string(), "2026-09-03 01:23:45 UTC");
    Ok(())
}

#[test]
fn a_time_is_checked_and_a_date_alone_is_midnight() {
    let stored = RxPositionTime::from_stored;
    assert_eq!(stored([0; 6]), None, "no time");
    assert_eq!(stored([0, 0, 0, 24, 0, 1]), None);
    assert_eq!(stored([0, 0, 0, 0, 60, 0]), None);
    assert_eq!(stored([26, 9, 3, 0, 0, 60]), None);
    let midnight = stored([26, 9, 3, 0, 0, 0]);
    assert_eq!(midnight.and_then(RxPositionTime::date), Some((2026, 9, 3)));
    let wrong_date = stored([26, 13, 3, 1, 2, 3]);
    assert_eq!(
        wrong_date.map(|time| (time.date(), time.hour())),
        Some((None, 1)),
        "the time stays"
    );
}

#[test]
fn no_position_costs_a_call() -> TestResult {
    let old: Position = {
        let old = hex(OLD_FORM)?;
        old.get(..RX_POSITION_RECORD_SIZE)
            .ok_or("64 of 68 bytes")?
            .try_into()?
    };
    let mut degrees: Position = array(ON_THE_ROAD)?;
    *degrees.get_mut(4).ok_or("the latitude")? = 91;
    let calls = [old, degrees, [0xFF; 64], [0x5A; 64]].into_iter();
    let calls: Vec<(usize, Record, Position)> = calls
        .enumerate()
        .map(|(slot, position)| Ok((slot, array(PLAIN)?, position)))
        .collect::<Fixture<_>>()?;
    let history = RxHistory::read(&memory(&calls)?)?;
    assert_eq!(history.len(), 4);
    for call in history.iter() {
        assert_eq!(call.position(), None, "{call:?}");
    }
    Ok(())
}

#[test]
fn a_slot_holds_a_call_if_it_begins_with_7f() -> TestResult {
    let deleted = [0xFF; RX_HISTORY_RECORD_SIZE];
    let mut other: Record = array(PLAIN)?;
    *other.first_mut().ok_or("the first byte")? = 0x7E;
    let history = RxHistory::read(&memory(&[
        (1, array(MESSAGE)?, array(NO_POSITION)?),
        (2, deleted, [0xFF; 64]),
        (3, other, array(NO_POSITION)?),
        (99, array(COMMENT)?, array(ON_THE_ROAD)?),
    ])?)?;
    assert_eq!(history.len(), 2, "{history:?}");
    assert_eq!(history.get(0), Some(&call(MESSAGE, NO_POSITION)?));
    assert_eq!(history.get(1), Some(&call(COMMENT, ON_THE_ROAD)?));
    assert_eq!(history.get(2), None);
    assert!(RxHistory::read(&memory(&[])?)?.is_empty(), "a new radio");
    Ok(())
}

#[test]
fn the_calls_are_listed_as_at_the_radio() -> TestResult {
    let none: Position = array(NO_POSITION)?;
    let mut unset: Record = array(PLAIN)?;
    let time = unset.get_mut(44..50).ok_or("the time")?;
    time.fill(0xFF);
    let calls = [
        (0, at(PLAIN, 20)?, none),
        (1, at(COMMENT, 40)?, none),
        (2, at(PLAIN, 10)?, none),
        (3, unset, none),
        (4, at(PLAIN, 40)?, none),
    ];
    let history = RxHistory::read(&memory(&calls)?)?;
    let listed: Vec<Record> = history.iter().map(|call| call.record).collect();
    let in_order = [3, 1, 4, 0, 2].map(|slot| calls.get(slot).map(|(_, record, _)| *record));
    assert_eq!(
        listed.iter().copied().map(Some).collect::<Vec<_>>(),
        in_order,
        "the one without a time, then the newest first, in the order of the slots in one second"
    );
    let newest = history.newest().map(|call| call.record);
    assert_eq!(newest, Some(at(COMMENT, 40)?), "it has a time");
    Ok(())
}

#[test]
fn a_list_without_a_time_has_no_newest_call() -> TestResult {
    let none: Position = array(NO_POSITION)?;
    let with_time = |time: [u8; 6]| -> Fixture<Record> {
        let mut record: Record = array(PLAIN)?;
        let stored = record.get_mut(44..50).ok_or("the time")?;
        stored.copy_from_slice(&time);
        Ok(record)
    };
    assert_eq!(RxHistory::default().newest(), None, "an empty list");
    let unset = with_time([0xFF; 6])?;
    let no_month = with_time([26, 13, 1, 0, 0, 0])?;
    let calls = [(0, unset, none), (1, no_month, none)];
    let history = RxHistory::read(&memory(&calls)?)?;
    assert_eq!(history.len(), 2);
    assert_eq!(history.newest(), None, "nothing tells their order");
    Ok(())
}

#[test]
fn an_unchanged_list_alters_no_byte() -> TestResult {
    let gap = [
        (0, at(PLAIN, 1)?, array(ON_THE_ROAD)?),
        (4, at(MESSAGE, 2)?, array(NO_POSITION)?),
    ];
    for calls in [&gap[..], &[]] {
        let mut stored = memory(calls)?;
        let before = stored.clone();
        RxHistory::read(&stored)?.store(&mut stored)?;
        assert_eq!(stored, before, "{} calls", calls.len());
    }
    Ok(())
}

#[test]
fn a_removed_call_leaves_no_gap() -> TestResult {
    let calls = [
        (0, at(PLAIN, 30)?, array(ON_THE_ROAD)?),
        (1, at(MESSAGE, 10)?, array(NO_POSITION)?),
        (2, at(COMMENT, 20)?, array(BELOW_THE_SEA)?),
    ];
    let [first, second, third] = calls;
    let mut stored = memory(&calls)?;
    let before = stored.clone();
    let mut history = RxHistory::read(&stored)?;
    let removed = history.remove(2).ok_or("the oldest call")?;
    assert_eq!(removed.to_bytes(), (second.1, second.2), "of 10 seconds");
    assert_eq!(history.remove(2), None, "past the end");
    history.store(&mut stored)?;

    assert_eq!(slot(&stored, 0)?, (first.1, first.2));
    assert_eq!(slot(&stored, 1)?, (third.1, third.2), "it moved up");
    assert_eq!(
        slot(&stored, 2)?,
        ([0xFF; 128], [0xFF; 64]),
        "as when a call is deleted at the radio"
    );
    for empty in 3..RX_HISTORY_CAPACITY {
        assert_eq!(slot(&stored, empty)?, slot(&before, empty)?, "slot {empty}");
    }
    assert_eq!(RxHistory::read(&stored)?.len(), 2);

    history.clear();
    history.store(&mut stored)?;
    for freed in 0..3 {
        assert_eq!(slot(&stored, freed)?, ([0xFF; 128], [0xFF; 64]));
    }
    assert!(RxHistory::read(&stored)?.is_empty(), "no call is left");
    let [records, positions] = RX_HISTORY;
    for region in before.regions() {
        assert!(stored.covers(region), "{region:?}");
    }
    let outside = |memory: &Configuration| -> Fixture<Vec<u8>> {
        let around = [
            Region::new(0, records.start())?,
            Region::new(records.end(), positions.start())?,
            Region::new(positions.end(), 0x3_0000)?,
        ];
        let parts: Vec<&[u8]> = around
            .into_iter()
            .map(|region| memory.bytes(region))
            .collect::<Result<_, _>>()?;
        Ok(parts.concat())
    };
    assert_eq!(outside(&stored)?, outside(&before)?, "nothing else changed");
    Ok(())
}

#[test]
fn a_list_replaces_that_of_another_memory() -> TestResult {
    let none: Position = array(NO_POSITION)?;
    let history = RxHistory::read(&memory(&[(5, at(MESSAGE, 1)?, none)])?)?;
    let mut other = memory(&[
        (0, at(PLAIN, 2)?, none),
        (1, at(PLAIN, 3)?, none),
        (2, at(PLAIN, 4)?, none),
    ])?;
    history.store(&mut other)?;
    let stored = RxHistory::read(&other)?;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored.get(0), history.get(0));
    assert_eq!(slot(&other, 2)?, ([0xFF; 128], [0xFF; 64]), "a freed slot");
    Ok(())
}

#[test]
fn both_forms_of_a_file_hold_the_history() -> TestResult {
    let calls = [
        (0, array(PLAIN)?, array(NO_POSITION)?),
        (16, array(COMMENT)?, array(BELOW_THE_SEA)?),
    ];
    let expected = RxHistory::read(&memory(&calls)?)?;
    assert_eq!(expected.len(), 2);
    for layout in [D750Layout::Radio, D750Layout::Program] {
        let memory = memory(&calls)?;
        let header = D750Header::new(layout, memory.identity())?;
        let bytes = memory.stored(0, layout.image_size())?;
        let file = D750File::new(header, bytes.to_vec())?;
        assert_eq!(
            RxHistory::read(&Configuration::from_d750(&file)?)?,
            expected,
            "{layout:?}"
        );
    }
    Ok(())
}

#[test]
fn the_calls_and_their_positions_have_to_be_read() -> TestResult {
    let [records, positions] = RX_HISTORY;
    assert_eq!(RxHistory::regions(), [records, positions]);
    assert_eq!(
        RxHistory::read(&standard(0x42)?),
        Err(NotRead { region: records }),
        "a standard backup does not hold the history"
    );
    let mut half = filled(&[records], 0xFF)?;
    let missing = NotRead { region: positions };
    assert_eq!(RxHistory::read(&half), Err(missing));
    let before = half.clone();
    assert_eq!(RxHistory::default().store(&mut half), Err(missing));
    assert_eq!(half, before, "nothing was stored");
    assert!(RxHistory::read(&filled(&RxHistory::regions(), 0xFF)?)?.is_empty());
    assert_eq!(
        (records.len() as usize, positions.len() as usize),
        (
            RX_HISTORY_CAPACITY * RX_HISTORY_RECORD_SIZE,
            RX_HISTORY_CAPACITY * RX_POSITION_RECORD_SIZE
        ),
        "a slot for each call"
    );
    Ok(())
}
