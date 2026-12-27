use super::fixtures::{
    AKIHABARA, BUENOS_AIRES, HAMACYO, OZONDJISSE, REYKJAVIK, UNUSED, bytes, linked, slots,
};
use super::*;
use crate::memory::StoredText;
use crate::memory::configuration::fixture::{filled, standard};
use crate::types::Address;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// Where `slot` of a list is stored.
fn address(kind: RepeaterListKind, slot: u16) -> u32 {
    let start = match kind {
        RepeaterListKind::Repeater => 0x2_A000,
        RepeaterListKind::Hotspot => 0x4_9400,
    };
    start + u32::from(slot / 3) * 256 + u32::from(slot % 3) * 80
}

/// Where the slots of the first and last record are stored.
fn ends_address(kind: RepeaterListKind) -> u32 {
    match kind {
        RepeaterListKind::Repeater => 0x4_93F0,
        RepeaterListKind::Hotspot => 0x4_9DF0,
    }
}

/// A standard backup whose list of `kind` has these records in these slots, and
/// these first and last slots. The other list is empty, and `FF` is everywhere
/// else.
fn memory(
    kind: RepeaterListKind,
    records: &[(u16, [u8; REPEATER_RECORD_SIZE])],
    first: Option<u16>,
    last: Option<u16>,
) -> Fixture<Configuration> {
    let mut memory = standard(0xFF)?;
    for list in [RepeaterListKind::Repeater, RepeaterListKind::Hotspot] {
        for index in 0..list.capacity() {
            memory.put(address(list, index), &bytes(UNUSED)?)?;
        }
    }
    for (index, record) in records {
        memory.put(address(kind, *index), record)?;
    }
    memory.put(ends_address(kind), &slots(first, last))?;
    Ok(memory)
}

/// Akihabara, Reykjavik and Farm Ozondjisse in the slots 0, 1 and 2.
fn three_records(kind: RepeaterListKind) -> Fixture<Configuration> {
    let records = [
        (0, linked(AKIHABARA, None, Some(1))?),
        (1, linked(REYKJAVIK, Some(0), Some(2))?),
        (2, linked(OZONDJISSE, Some(1), None)?),
    ];
    memory(kind, &records, Some(0), Some(2))
}

fn record(hex: &str) -> Fixture<RepeaterRecord> {
    RepeaterRecord::from_bytes(bytes(hex)?)?.ok_or_else(|| "a record".into())
}

/// What `memory` holds after `list` was stored in it.
fn with(memory: &Configuration, list: &RepeaterList) -> Fixture<Configuration> {
    let mut changed = memory.clone();
    list.store(&mut changed)?;
    Ok(changed)
}

/// The first addresses of the pages that a radio is sent to hold `changed`.
fn pages(memory: &Configuration, changed: &Configuration) -> Fixture<Vec<u32>> {
    let replacements = memory.replacements(changed)?;
    let pages = replacements.iter().map(|page| page.page().address());
    Ok(pages.map(Address::as_u32).collect())
}

/// The slots in the order of the list, each with the name of its record.
fn order(list: &RepeaterList) -> Vec<(u16, String)> {
    list.iter()
        .map(|(slot, record)| (slot.index(), record.name().to_string()))
        .collect()
}

fn named(records: &[(u16, &str)]) -> Vec<(u16, String)> {
    let records = records.iter();
    records
        .map(|(slot, name)| (*slot, (*name).to_owned()))
        .collect()
}

fn faults(list: &RepeaterList) -> Vec<RepeaterListError> {
    list.unreadable().collect()
}

#[test]
fn a_page_holds_three_slots() -> TestResult {
    let (repeater, hotspot) = (RepeaterListKind::Repeater, RepeaterListKind::Hotspot);
    assert_eq!((repeater.capacity(), hotspot.capacity()), (1500, 30));
    assert_eq!(
        RepeaterList::regions(repeater),
        [Region::new(0x2_A000, 0x4_9400)?]
    );
    assert_eq!(
        RepeaterList::regions(hotspot),
        [Region::new(0x4_9400, 0x4_9E00)?]
    );
    for (kind, index, address) in [
        (repeater, 0, 0x2_A000),
        (repeater, 1, 0x2_A050),
        (repeater, 2, 0x2_A0A0),
        (repeater, 3, 0x2_A100),
        (repeater, 1499, 0x4_93A0),
        (hotspot, 0, 0x4_9400),
        (hotspot, 29, 0x4_9DA0),
    ] {
        let mut stored = memory(kind, &[], Some(index), Some(index))?;
        stored.put(address, &linked(AKIHABARA, None, None)?)?;
        let list = RepeaterList::read(&stored, kind)?;
        assert_eq!(order(&list), named(&[(index, "Akihabara")]), "{address:#X}");
        let slot = list.iter().next().map(|(slot, _)| slot);
        assert_eq!(slot, Some(RepeaterSlot::new(kind, index)?));
    }
    for kind in [repeater, hotspot] {
        let index = kind.capacity();
        let refused = RepeaterListError::SlotOutOfRange { kind, index };
        assert_eq!(RepeaterSlot::new(kind, index), Err(refused));
    }
    assert_eq!(RepeaterSlot::new(hotspot, 7)?.to_string(), "hotspot slot 7");
    Ok(())
}

#[test]
fn the_list_is_read_in_the_order_of_the_display() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let records = [
        (2, linked(AKIHABARA, None, Some(0))?),
        (0, linked(REYKJAVIK, Some(2), Some(1))?),
        (1, linked(OZONDJISSE, Some(0), None)?),
    ];
    let stored = memory(kind, &records, Some(2), Some(1))?;
    let list = RepeaterList::read(&stored, kind)?;
    let expected = named(&[(2, "Akihabara"), (0, "Reykjavik"), (1, "Farm Ozondjisse")]);
    assert_eq!(order(&list), expected);
    assert_eq!((list.len(), list.kind()), (3, kind));
    assert_eq!(faults(&list), [], "nothing is wrong with it");
    let slot = |index| RepeaterSlot::new(kind, index);
    let first = list.get(slot(2)?).ok_or("slot 2")?;
    assert_eq!(first.name().to_string(), "Akihabara");
    assert_eq!(list.get(slot(3)?), None);
    let hotspot = RepeaterSlot::new(RepeaterListKind::Hotspot, 2)?;
    assert_eq!(list.get(hotspot), None, "a slot of the other list");
    let backwards: Vec<_> = (&list).into_iter().rev().map(|(slot, _)| slot).collect();
    assert_eq!(backwards, [slot(1)?, slot(0)?, slot(2)?]);
    let borrowed: Vec<_> = list.iter().map(|(slot, it)| (slot, it.clone())).collect();
    let owned: Vec<_> = list.into_iter().collect();
    assert_eq!(owned, borrowed);
    let other = RepeaterList::read(&stored, RepeaterListKind::Hotspot)?;
    assert!(other.is_empty(), "the other list has its own slots");
    Ok(())
}

#[test]
fn storing_a_list_that_was_not_changed_alters_no_byte() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let mut wrong_zone = linked(BUENOS_AIRES, Some(3), Some(8))?;
    *wrong_zone.get_mut(66).ok_or("the zone")? = 200;
    // The radio looks neither at the slots before the records nor at the last slot.
    let odd = [
        (4, linked(AKIHABARA, Some(17), Some(9))?),
        (9, linked(REYKJAVIK, None, None)?),
    ];
    let broken = [
        (0, linked(AKIHABARA, None, Some(1))?),
        (1, linked(REYKJAVIK, Some(0), Some(0))?),
        (7, wrong_zone),
    ];
    for (records, first, last) in [
        (&[][..], None, None),
        (&odd[..], Some(4), Some(25)),
        (&broken[..], Some(0), Some(1)),
        (&broken[..], Some(30), None),
        (&broken[..], None, None),
    ] {
        let before = memory(kind, records, first, last)?;
        let list = RepeaterList::read(&before, kind)?;
        assert_eq!(with(&before, &list)?, before, "from {first:?} to {last:?}");
    }
    let blank = standard(0xFF)?;
    let list = RepeaterList::read(&blank, kind)?;
    assert!(list.is_empty(), "0xFF in every byte is no record");
    assert_eq!(with(&blank, &list)?, blank);
    Ok(())
}

#[test]
fn a_record_that_cannot_be_read_is_named_and_keeps_its_bytes() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let mut wrong = linked(REYKJAVIK, Some(0), Some(2))?;
    *wrong.get_mut(66).ok_or("the zone")? = 200;
    let mut before = three_records(kind)?;
    before.put(address(kind, 1), &wrong)?;
    let mut list = RepeaterList::read(&before, kind)?;
    let others = named(&[(0, "Akihabara"), (2, "Farm Ozondjisse")]);
    assert_eq!(order(&list), others, "the others are there");
    let slot = RepeaterSlot::new(kind, 1)?;
    let fault = RepeaterListError::Record {
        slot,
        source: Box::new(RepeaterListError::UnknownValue {
            field: "time zone",
            value: 200,
        }),
    };
    assert_eq!(faults(&list), [fault]);
    let text = faults(&list)
        .iter()
        .map(ToString::to_string)
        .collect::<String>();
    assert_eq!(
        text,
        "repeater slot 1: the time zone has the unknown value 200"
    );

    // It stays between its neighbours when others come.
    let new = list.push(record(HAMACYO)?)?;
    assert_eq!(new.index(), 3, "its slot is not free");
    let after = with(&before, &list)?;
    assert_eq!(after.stored(address(kind, 1), 80)?, wrong);
    assert_eq!(list.remove(slot), None, "no record comes back");
    assert_eq!(faults(&list), [], "but it is gone");
    let after = with(&before, &list)?;
    assert_eq!(after.stored(address(kind, 1), 80)?, bytes(UNUSED)?);
    let stored = after.stored(address(kind, 0), 80)?;
    assert_eq!(stored, linked(AKIHABARA, None, Some(2))?);
    Ok(())
}

#[test]
fn a_broken_order_loses_no_record_and_a_change_mends_it() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let records = [
        (0, linked(AKIHABARA, None, Some(1))?),
        (1, linked(REYKJAVIK, Some(0), Some(30))?),
        (5, linked(OZONDJISSE, None, None)?),
    ];
    let before = memory(kind, &records, Some(0), Some(1))?;
    let mut list = RepeaterList::read(&before, kind)?;
    let all = named(&[(0, "Akihabara"), (1, "Reykjavik"), (5, "Farm Ozondjisse")]);
    assert_eq!(order(&list), all);
    let broken = RepeaterListError::BrokenOrder { kind, index: 30 };
    assert_eq!(faults(&list), [broken]);
    list.mend_order();
    let mended = RepeaterList::read(&with(&before, &list)?, kind)?;
    assert_eq!(faults(&mended), []);
    assert_eq!(order(&mended), all);

    // Without the bad slot number the last record is missed.
    let mut before = before;
    before.put(address(kind, 1) + 78, &[0xFF; 2])?;
    let missed = RepeaterList::read(&before, kind)?;
    let slot = RepeaterSlot::new(kind, 5)?;
    assert_eq!(faults(&missed), [RepeaterListError::NotInOrder { slot }]);
    assert_eq!(order(&missed), all, "it comes last");
    Ok(())
}

#[test]
fn a_changed_field_alters_its_own_bytes_only() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let mut before = three_records(kind)?;
    // An empty slot can hold what the radio left there.
    let mut left = bytes(BUENOS_AIRES)?;
    *left.get_mut(75).ok_or("the state")? |= 0x10;
    before.put(address(kind, 700), &left)?;
    for index in [0, 2] {
        let slot = RepeaterSlot::new(kind, index)?;
        let mut list = RepeaterList::read(&before, kind)?;
        let record = list.get_mut(slot).ok_or("a record")?;
        let hertz = record.frequency().as_hz() + 10_000;
        record.set_frequency(RepeaterFrequency::new(hertz)?)?;
        let after = with(&before, &list)?;
        let mut expected = before.clone();
        expected.put(address(kind, index) + 48, &hertz.to_le_bytes())?;
        assert_eq!(after, expected, "slot {index}: only the frequency changes");
        assert_eq!(pages(&before, &after)?, [0x2_A000]);
    }
    let mut list = RepeaterList::read(&before, kind)?;
    assert_eq!(list.get_mut(RepeaterSlot::new(kind, 3)?), None);
    for (_, record) in list.iter_mut() {
        record.set_locked_out(true);
    }
    assert!(list.iter().all(|(_, record)| record.is_locked_out()));
    Ok(())
}

#[test]
fn records_keep_their_slots_when_others_come_go_and_move() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let slot = |index| RepeaterSlot::new(kind, index);
    let before = three_records(kind)?;
    let mut list = RepeaterList::read(&before, kind)?;
    let taken = list.remove(slot(1)?).ok_or("a record in slot 1")?;
    assert_eq!(taken.name().to_string(), "Reykjavik");
    assert_eq!(list.remove(slot(1)?), None, "it is gone");
    let left = named(&[(0, "Akihabara"), (2, "Farm Ozondjisse")]);
    assert_eq!(order(&list), left);
    let after = with(&before, &list)?;
    let mut expected = before.clone();
    expected.put(address(kind, 0), &linked(AKIHABARA, None, Some(2))?)?;
    expected.put(address(kind, 1), &bytes(UNUSED)?)?;
    expected.put(address(kind, 2), &linked(OZONDJISSE, Some(0), None)?)?;
    assert_eq!(after, expected, "the slots beside it, and its own");

    assert_eq!(list.insert_before(slot(0)?, record(HAMACYO)?)?, slot(1)?);
    assert_eq!(list.push(record(BUENOS_AIRES)?)?, slot(3)?);
    list.move_before(slot(2)?, slot(1)?)?;
    list.move_to_end(slot(0)?)?;
    let expected = named(&[
        (2, "Farm Ozondjisse"),
        (1, "Hamacyo"),
        (3, "Buenos Aires"),
        (0, "Akihabara"),
    ]);
    assert_eq!(order(&list), expected);
    let stored = with(&before, &list)?;
    assert_eq!(RepeaterList::read(&stored, kind)?, list, "read back");
    assert_eq!(stored.stored(ends_address(kind), 4)?, [2, 0, 0, 0]);

    let nothing = |slot| Err(RepeaterListError::NoRecord { kind, slot });
    let same = list.clone();
    assert_eq!(list.move_to_end(slot(9)?), nothing(slot(9)?));
    assert_eq!(list.move_before(slot(9)?, slot(0)?), nothing(slot(9)?));
    assert_eq!(list.move_before(slot(0)?, slot(9)?), nothing(slot(9)?));
    let repeater = RepeaterSlot::new(RepeaterListKind::Repeater, 0)?;
    let refused = list.insert_before(repeater, record(HAMACYO)?);
    assert_eq!(refused, nothing(repeater).map(|()| repeater));
    assert_eq!(list.remove(repeater), None, "a slot of the other list");
    assert_eq!(list, same, "nothing has changed");
    Ok(())
}

#[test]
fn a_full_list_takes_no_more() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let record = record(AKIHABARA)?;
    let mut full = RepeaterList::from_records(kind, vec![record.clone(); 30])?;
    let before = full.clone();
    let refused = RepeaterListError::Full { kind };
    assert_eq!(full.push(record.clone()), Err(refused.clone()));
    assert_eq!(full, before, "it stays as it was");
    let too_many = RepeaterList::from_records(kind, vec![record.clone(); 31]);
    assert_eq!(too_many, Err(refused));
    let slot = RepeaterSlot::new(kind, 12)?;
    let _removed = full.remove(slot).ok_or("a record in slot 12")?;
    assert_eq!(full.push(record)?, slot, "the free slot is used again");
    Ok(())
}

#[test]
fn a_new_list_is_stored_from_the_first_slot_on() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let mut before = three_records(kind)?;
    before.put(ends_address(kind) + 4, &[0x12, 0x34, 0x56, 0x78])?;
    let records = vec![record(OZONDJISSE)?, record(AKIHABARA)?];
    let mut list = RepeaterList::from_records(kind, records)?;
    let after = with(&before, &list)?;
    let mut expected = before.clone();
    expected.put(address(kind, 0), &linked(OZONDJISSE, None, Some(1))?)?;
    expected.put(address(kind, 1), &linked(AKIHABARA, Some(0), None)?)?;
    expected.put(address(kind, 2), &bytes(UNUSED)?)?;
    expected.put(ends_address(kind), &[0, 0, 1, 0])?;
    assert_eq!(after, expected, "every other byte is kept");
    assert_eq!(pages(&before, &after)?, [0x2_A000, 0x4_9300]);

    list.clear();
    assert_eq!(list, RepeaterList::new(kind));
    let mut expected = memory(kind, &[], None, None)?;
    expected.put(ends_address(kind) + 4, &[0x12, 0x34, 0x56, 0x78])?;
    assert_eq!(with(&after, &list)?, expected, "no record is left");
    Ok(())
}

#[test]
fn an_area_is_locked_out_with_one_call() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let mut nowhere = record(HAMACYO)?;
    nowhere.set_place(None);
    let hexes = [AKIHABARA, HAMACYO, REYKJAVIK, OZONDJISSE];
    let mut records = hexes.map(record).into_iter().collect::<Fixture<Vec<_>>>()?;
    records.push(nowhere);
    let mut list = RepeaterList::from_records(kind, records)?;
    let japan = record(AKIHABARA)?.place().ok_or("a place")?;
    let locked_out = |list: &RepeaterList| -> Vec<u16> {
        let locked_out = list.iter().filter(|(_, record)| record.is_locked_out());
        locked_out.map(|(slot, _)| slot.index()).collect()
    };
    let before = list.clone();
    for area in [
        RepeaterArea::Region(japan.region),
        RepeaterArea::Country(japan.region, japan.country),
        RepeaterArea::Group(japan),
    ] {
        assert_eq!(list.set_locked_out(area, true), 2, "{area:?}");
        assert_eq!(locked_out(&list), [0, 1], "{area:?}");
        assert_eq!(list.set_locked_out(area, false), 2, "{area:?}");
        assert_eq!(list, before, "{area:?}: taken back");
    }
    let iceland = record(REYKJAVIK)?.place().ok_or("a place")?;
    assert_eq!(list.set_locked_out(RepeaterArea::Group(iceland), true), 1);
    assert_eq!(locked_out(&list), [2]);
    let nobody = RepeaterArea::Country(iceland.region, japan.country);
    assert_eq!(list.set_locked_out(nobody, true), 0);
    Ok(())
}

#[test]
fn the_nearest_repeaters_come_first() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let mut somewhere = record(HAMACYO)?;
    somewhere.set_position(None);
    let hexes = [BUENOS_AIRES, HAMACYO, REYKJAVIK, OZONDJISSE, AKIHABARA];
    let mut records = hexes.map(record).into_iter().collect::<Fixture<Vec<_>>>()?;
    records.insert(1, somewhere);
    let list = RepeaterList::from_records(kind, records)?;
    let nearest = |latitude, longitude| -> Fixture<Vec<(u16, f64)>> {
        let here = Position::from(Place::from_degrees(latitude, longitude)?);
        let nearest = list.nearest_to(here);
        for near in &nearest {
            assert_eq!(list.get(near.slot), Some(near.record), "{}", near.slot);
        }
        let nearest = nearest.iter();
        Ok(nearest
            .map(|near| (near.slot.index(), near.kilometers.round()))
            .collect())
    };
    // From Tokyo and from Cape Town. The record in slot 1 has no position.
    assert_eq!(
        nearest(35.6812, 139.7671)?,
        [
            (5, 2.0),
            (2, 2.0),
            (3, 8_813.0),
            (4, 14_339.0),
            (0, 18_363.0)
        ]
    );
    assert_eq!(
        nearest(-33.9249, 18.4241)?,
        [
            (4, 1_429.0),
            (0, 6_870.0),
            (3, 11_440.0),
            (5, 14_739.0),
            (2, 14_740.0)
        ]
    );
    let here = Position::new(0.0, 0.0)?;
    assert_eq!(RepeaterList::new(kind).nearest_to(here), []);
    Ok(())
}

#[test]
fn a_list_that_was_not_read_is_neither_read_nor_stored() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let hotspots = filled(&RepeaterList::regions(kind), 0xFF)?;
    let list = RepeaterList::read(&hotspots, kind)?;
    assert!(list.is_empty(), "nothing else is needed");
    let other = RepeaterListKind::Repeater;
    let missing = NotRead {
        region: Region::new(0x2_A000, 0x4_9400)?,
    };
    assert_eq!(RepeaterList::read(&hotspots, other), Err(missing));
    let mut memory = hotspots.clone();
    let mut list = RepeaterList::new(other);
    let mut hotspot = record(AKIHABARA)?;
    hotspot.set_name(StoredText::EMPTY);
    let _slot = list.push(hotspot)?;
    assert_eq!(list.store(&mut memory), Err(missing));
    assert_eq!(memory, hotspots, "it stays as it was");
    Ok(())
}
