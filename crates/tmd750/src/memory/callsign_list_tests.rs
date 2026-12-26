use super::*;
use crate::memory::configuration::fixture::{filled, standard, whole};
use crate::types::Address;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// Where the slots of the first and last entry are stored, behind those of the
/// repeater list.
const ENDS_ADDRESS: u32 = 0x4_93F4;

/// Where `slot` is stored.
fn address(slot: u16) -> u32 {
    0x2_5000 + 64 * u32::from(slot)
}

fn slot(index: u16) -> Result<CallsignSlot, CallsignListError> {
    CallsignSlot::new(index)
}

fn entry(name: &str, callsign: &str, memo: &str) -> Fixture<CallsignEntry> {
    Ok(CallsignEntry::new(
        StoredText::new(name)?,
        DstarCallsign::new(callsign)?,
        StoredText::new(memo)?,
    ))
}

/// The stored form of two slots; `None` is `FFFF`.
fn slots(first: Option<u16>, second: Option<u16>) -> [u8; 4] {
    let [a, b] = first.unwrap_or(u16::MAX).to_le_bytes();
    let [c, d] = second.unwrap_or(u16::MAX).to_le_bytes();
    [a, b, c, d]
}

/// The bytes of an entry between these slots.
fn linked(entry: &CallsignEntry, before: Option<u16>, after: Option<u16>) -> Fixture<[u8; 64]> {
    let mut stored = entry.to_bytes();
    *stored.last_chunk_mut().ok_or("the slots beside it")? = slots(before, after);
    Ok(stored)
}

/// A memory with these entries in their slots, and these first and last slots. The
/// other slots are empty, and every other byte is `5A`.
fn memory(
    entries: &[(u16, [u8; 64])],
    first: Option<u16>,
    last: Option<u16>,
) -> Fixture<Configuration> {
    let mut memory = whole(0x5A)?;
    memory.put(address(0), &EMPTY_SLOT.repeat(300))?;
    for (index, stored) in entries {
        memory.put(address(*index), stored)?;
    }
    memory.put(ENDS_ADDRESS, &slots(first, last))?;
    Ok(memory)
}

/// Headquarters in slot 2, then the club in slot 0, then the friend in slot 5.
fn three_entries() -> Fixture<Configuration> {
    let entries = [
        (
            2,
            linked(&entry("Headquarters", "W1AW", "")?, None, Some(0))?,
        ),
        (0, linked(&entry("Club", "N0CALL", "")?, Some(2), Some(5))?),
        (5, linked(&entry("Friend", "K1ABC", "")?, Some(0), None)?),
    ];
    memory(&entries, Some(2), Some(5))
}

/// What `memory` holds after `list` was stored in it.
fn with(memory: &Configuration, list: &CallsignList) -> Fixture<Configuration> {
    let mut changed = memory.clone();
    list.store(&mut changed)?;
    Ok(changed)
}

/// The slots in the order of the list, each with its callsign.
fn order(list: &CallsignList) -> Vec<(u16, String)> {
    list.iter()
        .map(|(slot, entry)| (slot.index(), entry.callsign().to_string()))
        .collect()
}

fn named(entries: &[(u16, &str)]) -> Vec<(u16, String)> {
    let entries = entries.iter();
    entries
        .map(|(slot, callsign)| (*slot, (*callsign).to_owned()))
        .collect()
}

fn faults(list: &CallsignList) -> Vec<CallsignListError> {
    list.unreadable().collect()
}

#[test]
fn entries_are_read_in_the_order_of_the_display() -> TestResult {
    let reflector = entry("REF001 C", "REF001CL", "Link reflector 1 C")?;
    let cq = entry("", "CQCQCQ", "")?;
    let friend = entry(
        "J\u{fc}rgen",
        "N0CALL /",
        "Thirty-two characters of memo!!!",
    )?;
    let entries = [
        (2, linked(&reflector, None, Some(0))?),
        (0, linked(&cq, Some(2), Some(5))?),
        (5, linked(&friend, Some(0), None)?),
    ];
    let stored = memory(&entries, Some(2), Some(5))?;
    let list = CallsignList::read(&stored)?;
    let expected = named(&[(2, "REF001CL"), (0, "CQCQCQ"), (5, "N0CALL /")]);
    assert_eq!(order(&list), expected);
    assert_eq!((list.len(), faults(&list)), (3, vec![]));
    for (index, name, memo) in [
        (2, "REF001 C", "Link reflector 1 C"),
        (5, "J\u{fc}rgen", "Thirty-two characters of memo!!!"),
    ] {
        let entry = list.get(slot(index)?).ok_or("an entry")?;
        assert_eq!(entry.name().to_string(), name);
        assert_eq!(entry.memo().to_string(), memo);
    }
    assert_eq!(list.get(slot(1)?), None);
    assert_eq!(list.find(DstarCallsign::new("CQCQCQ")?), Some(slot(0)?));
    assert_eq!(list.find(DstarCallsign::new("CQ")?), None);
    let backwards: Vec<_> = (&list).into_iter().rev().map(|(slot, _)| slot).collect();
    assert_eq!(backwards, [slot(5)?, slot(0)?, slot(2)?]);
    let borrowed: Vec<_> = list.iter().map(|(slot, it)| (slot, it.clone())).collect();
    let owned: Vec<_> = list.into_iter().collect();
    assert_eq!(owned, borrowed);
    Ok(())
}

#[test]
fn storing_a_list_that_was_not_changed_alters_no_byte() -> TestResult {
    let (one, two) = (entry("One", "W1AW", "")?, entry("Two", "K1ABC", "")?);
    let mut wrong = linked(&two, Some(0), None)?;
    *wrong.get_mut(16).ok_or("the callsign")? = b'k';
    // The radio looks neither at the slots before the entries nor at the last slot.
    let odd = [
        (4, linked(&one, Some(17), Some(9))?),
        (9, linked(&two, None, None)?),
    ];
    let broken = [
        (0, linked(&one, None, Some(1))?),
        (1, linked(&two, Some(0), Some(0))?),
        (7, wrong),
    ];
    for (entries, first, last) in [
        (&[][..], None, None),
        (&odd[..], Some(4), Some(25)),
        (&broken[..], Some(0), Some(1)),
        (&broken[..], Some(300), None),
        (&broken[..], None, None),
    ] {
        let before = memory(entries, first, last)?;
        let list = CallsignList::read(&before)?;
        assert_eq!(with(&before, &list)?, before, "from {first:?} to {last:?}");
    }
    let blank = standard(0xFF)?;
    let list = CallsignList::read(&blank)?;
    assert_eq!(list, CallsignList::new(), "0xFF in every byte is no entry");
    Ok(())
}

#[test]
fn an_entry_that_cannot_be_read_is_named_and_keeps_its_bytes() -> TestResult {
    let mut before = three_entries()?;
    before.put(address(0) + 16, b"n0call\0\0")?;
    let mut list = CallsignList::read(&before)?;
    assert_eq!(order(&list), named(&[(2, "W1AW"), (5, "K1ABC")]));
    let bytes = *b"n0call\0\0";
    let fault = CallsignListError::Entry {
        slot: slot(0)?,
        source: Box::new(CallsignListError::MalformedCallsign { bytes }),
    };
    assert_eq!(faults(&list), [fault]);
    assert_eq!(list.push(entry("New", "N0CALL B", "")?)?, slot(1)?);
    let after = with(&before, &list)?;
    assert_eq!(after.stored(address(0) + 16, 8)?, bytes, "it stays there");
    assert_eq!(after.stored(address(0) + 60, 4)?, [2, 0, 5, 0]);
    assert_eq!(list.remove(slot(0)?), None, "no entry comes back");
    assert_eq!(faults(&list), [], "but it is gone");
    let after = with(&before, &list)?;
    assert_eq!(after.stored(address(0), 64)?, EMPTY_SLOT);
    Ok(())
}

#[test]
fn a_broken_order_loses_no_entry_and_can_be_mended() -> TestResult {
    let mut before = three_entries()?;
    before.put(address(0) + 62, &300_u16.to_le_bytes())?;
    let mut list = CallsignList::read(&before)?;
    let all = named(&[(2, "W1AW"), (0, "N0CALL"), (5, "K1ABC")]);
    assert_eq!(order(&list), all);
    let broken = CallsignListError::BrokenOrder { index: 300 };
    assert_eq!(faults(&list), [broken]);
    list.mend_order();
    let mended = CallsignList::read(&with(&before, &list)?)?;
    assert_eq!((order(&mended), faults(&mended)), (all, vec![]));

    before.put(address(0) + 62, &[0xFF; 2])?;
    let missed = CallsignListError::NotInOrder { slot: slot(5)? };
    assert_eq!(faults(&CallsignList::read(&before)?), [missed]);
    Ok(())
}

#[test]
fn a_new_list_is_stored_from_the_first_slot_on() -> TestResult {
    let mut before = memory(&[], None, None)?;
    before.put(ENDS_ADDRESS - 4, &[0x00, 0x00, 0xAE, 0x05])?;
    let entries = vec![
        entry("Alpha", "W1AW", "first")?,
        entry("Bravo", "K1ABC", "")?,
    ];
    let list = CallsignList::from_entries(entries.clone())?;
    let after = with(&before, &list)?;
    let pages = before.replacements(&after)?;
    let pages: Vec<u32> = pages
        .iter()
        .map(|page| Address::as_u32(page.page().address()))
        .collect();
    assert_eq!(pages, [0x2_5000, 0x4_9300]);
    let mut expected = before.clone();
    let [alpha, bravo] = entries.as_slice() else {
        return Err("two entries".into());
    };
    expected.put(address(0), &linked(alpha, None, Some(1))?)?;
    expected.put(address(1), &linked(bravo, Some(0), None)?)?;
    expected.put(ENDS_ADDRESS, &[0, 0, 1, 0])?;
    assert_eq!(after, expected, "every other byte is kept");
    assert_eq!(CallsignList::read(&after)?, list, "read back");
    let mut list = list;
    list.clear();
    assert_eq!(with(&after, &list)?, before, "and taken out again");
    Ok(())
}

#[test]
fn entries_keep_their_slots_when_others_come_go_and_move() -> TestResult {
    let before = three_entries()?;
    let mut list = CallsignList::read(&before)?;
    let club = list.remove(slot(0)?).ok_or("an entry in slot 0")?;
    assert_eq!(club.name().to_string(), "Club");
    assert_eq!(list.remove(slot(0)?), None, "it is gone");
    assert_eq!(order(&list), named(&[(2, "W1AW"), (5, "K1ABC")]));
    let new = list.insert_before(slot(5)?, entry("New", "N0CALL B", "")?)?;
    assert_eq!(new, slot(0)?, "the first free slot");
    assert_eq!(list.push(club)?, slot(1)?);
    list.move_before(slot(5)?, slot(2)?)?;
    list.move_to_end(slot(0)?)?;
    let expected = [(5, "K1ABC"), (2, "W1AW"), (1, "N0CALL"), (0, "N0CALL B")];
    assert_eq!(order(&list), named(&expected));
    let stored = with(&before, &list)?;
    assert_eq!(CallsignList::read(&stored)?, list, "read back");

    let nothing = CallsignListError::NoEntry { slot: slot(9)? };
    let same = list.clone();
    for refused in [
        list.move_to_end(slot(9)?),
        list.move_before(slot(9)?, slot(0)?),
        list.move_before(slot(0)?, slot(9)?),
        list.replace(slot(9)?, entry("", "N0CALL C", "")?),
        list.insert_before(slot(9)?, entry("", "N0CALL C", "")?)
            .map(drop),
    ] {
        assert_eq!(refused, Err(nothing.clone()));
    }
    assert_eq!(list, same, "nothing has changed");
    Ok(())
}

#[test]
fn a_callsign_is_in_the_list_once() -> TestResult {
    let mut list = CallsignList::read(&three_entries()?)?;
    let same = list.clone();
    let again = entry("Again", "N0CALL", "")?;
    let refused = CallsignListError::DuplicateCallsign {
        callsign: again.callsign(),
        slot: slot(0)?,
    };
    assert_eq!(list.push(again.clone()), Err(refused.clone()));
    let result = list.insert_before(slot(2)?, again.clone());
    assert_eq!(result, Err(refused.clone()));
    assert_eq!(list.replace(slot(5)?, again.clone()), Err(refused.clone()));
    assert_eq!(list, same, "nothing has changed");
    let twice = vec![again.clone(), again.clone()];
    assert_eq!(CallsignList::from_entries(twice), Err(refused));

    assert_eq!(list.upsert(again.clone())?, slot(0)?, "in its place");
    assert_eq!(list.get(slot(0)?), Some(&again));
    assert_eq!(list.upsert(entry("New", "N0CALL B", "")?)?, slot(1)?);
    let expected = [(2, "W1AW"), (0, "N0CALL"), (5, "K1ABC"), (1, "N0CALL B")];
    assert_eq!(order(&list), named(&expected), "at the end");
    list.replace(slot(0)?, entry("Other", "N0CALL C", "")?)?;
    list.replace(slot(0)?, entry("Same", "N0CALL C", "")?)?;
    let replaced = list.get(slot(0)?).ok_or("an entry in slot 0")?;
    assert_eq!(replaced.name().to_string(), "Same");
    Ok(())
}

#[test]
fn a_full_list_takes_no_more() -> TestResult {
    let entries = (0..300).map(|number| entry("", &format!("N0{number:03}"), ""));
    let mut entries = entries.collect::<Fixture<Vec<_>>>()?;
    let mut full = CallsignList::from_entries(entries.clone())?;
    let same = full.clone();
    let more = entry("", "W1AW", "")?;
    assert_eq!(full.push(more.clone()), Err(CallsignListError::Full));
    assert_eq!(full.upsert(more.clone()), Err(CallsignListError::Full));
    assert_eq!(full, same, "it stays as it was");
    let present = entry("Name", "N0123", "")?;
    assert_eq!(full.upsert(present)?, slot(123)?, "a callsign that it has");
    let _removed = full.remove(slot(77)?).ok_or("an entry in slot 77")?;
    assert_eq!(full.push(more.clone())?, slot(77)?);
    entries.push(more);
    let refused = CallsignList::from_entries(entries);
    assert_eq!(refused, Err(CallsignListError::Full));
    let refused = CallsignListError::SlotOutOfRange { index: 300 };
    assert_eq!(slot(300), Err(refused));
    Ok(())
}

#[test]
fn an_entry_keeps_its_unknown_bytes_and_each_setter_changes_its_own() -> TestResult {
    type Setter = fn(&mut CallsignEntry) -> TestResult;
    let new = entry("Name", "W1AW", "memo")?;
    let mut expected = [0; 64];
    for (offset, value) in [
        (0, &b"Name"[..]),
        (16, b"W1AW"),
        (24, b"memo"),
        (56, &[0xFF, 0xFF, 0xFF, 0, 0xFF, 0xFF, 0xFF, 0xFF]),
    ] {
        expected
            .get_mut(offset..offset + value.len())
            .ok_or("inside the entry")?
            .copy_from_slice(value);
    }
    assert_eq!(new.to_bytes(), expected, "a new entry");

    expected
        .get_mut(56..59)
        .ok_or("the unknown bytes")?
        .copy_from_slice(&[0x12, 0x34, 0x56]);
    let stored = CallsignEntry::from_bytes(expected)?.ok_or("an entry")?;
    assert_eq!(stored.to_bytes(), expected, "every byte is kept");
    let setters: [(std::ops::Range<usize>, Setter); 3] = [
        (0..16, |entry| {
            entry.set_name(StoredText::new("Other")?);
            assert_eq!(entry.name().to_string(), "Other");
            Ok(())
        }),
        (16..24, |entry| {
            entry.set_callsign(DstarCallsign::new("K1ABC")?);
            assert_eq!(entry.callsign().as_str(), "K1ABC");
            Ok(())
        }),
        (24..56, |entry| {
            entry.set_memo(StoredText::new("new memo")?);
            assert_eq!(entry.memo().to_string(), "new memo");
            Ok(())
        }),
    ];
    for (field, set) in setters {
        let mut changed = stored.clone();
        set(&mut changed)?;
        let bytes = changed.to_bytes();
        let changed: Vec<usize> = (0..bytes.len())
            .filter(|&offset| bytes.get(offset) != expected.get(offset))
            .collect();
        assert!(!changed.is_empty(), "nothing changed in {field:?}");
        assert!(
            changed.iter().all(|offset| field.contains(offset)),
            "{changed:?} outside {field:?}"
        );
    }
    Ok(())
}

#[test]
fn a_slot_is_empty_unless_its_state_is_zero() -> TestResult {
    let mut stored = entry("Name", "W1AW", "")?.to_bytes();
    assert_eq!(CallsignEntry::from_bytes(EMPTY_SLOT)?, None);
    for state in [1, 0x7F, 0xFF] {
        *stored.get_mut(STATE).ok_or("the state")? = state;
        assert_eq!(CallsignEntry::from_bytes(stored)?, None, "{state:#04X}");
    }
    Ok(())
}

#[test]
fn texts_with_half_a_character_are_read_up_to_it() -> TestResult {
    let mut stored = entry("Fifteen letters", "W1AW", "Thirty-one characters of a memo")?;
    let mut bytes = stored.to_bytes();
    for offset in [15, 55] {
        *bytes.get_mut(offset).ok_or("the last byte of a text")? = 1;
    }
    let cut = CallsignEntry::from_bytes(bytes)?.ok_or("an entry")?;
    assert_eq!(cut.name().to_string(), "Fifteen letters");
    assert_eq!(cut.memo().to_string(), "Thirty-one characters of a memo");
    assert_eq!(cut.to_bytes(), bytes, "its bytes are kept");
    stored.set_name(cut.name());
    stored.set_memo(cut.memo());
    assert_ne!(stored, cut, "a new text is whole");
    for callsign in [
        *b"W1\0AW\0\0\0",
        *b"\0\0\0\0\0\0\0\0",
        *b"w1aw\0\0\0\0",
        [0xFF; 8],
    ] {
        let mut bytes = bytes;
        bytes
            .get_mut(16..24)
            .ok_or("the callsign")?
            .copy_from_slice(&callsign);
        let refused = CallsignListError::MalformedCallsign { bytes: callsign };
        assert_eq!(CallsignEntry::from_bytes(bytes), Err(refused));
    }
    Ok(())
}

#[test]
fn a_list_that_was_not_read_is_neither_read_nor_stored() -> TestResult {
    let regions = CallsignList::regions();
    assert_eq!(regions, [SLOTS, ENDS]);
    let list = CallsignList::read(&filled(&regions, 0xFF)?)?;
    assert!(list.is_empty(), "nothing else is needed");
    let mut without_ends = filled(&[SLOTS], 0x5A)?;
    let before = without_ends.clone();
    let missing = NotRead { region: ENDS };
    assert_eq!(CallsignList::read(&without_ends), Err(missing));
    assert_eq!(list.store(&mut without_ends), Err(missing));
    assert_eq!(without_ends, before, "nothing is stored by halves");
    let standard = standard(0)?;
    assert!(
        regions.into_iter().all(|region| standard.covers(region)),
        "a standard backup holds the list"
    );
    Ok(())
}
