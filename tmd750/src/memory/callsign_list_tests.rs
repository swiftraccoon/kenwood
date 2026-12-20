use super::*;
use crate::memory::configuration::fixture::{filled, standard, whole};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// The page with the ends of this list, behind those of the repeater list.
const ENDS_PAGE: u32 = 0x4_9300;

/// Where `slot` is stored.
fn address(slot: u16) -> u32 {
    0x2_5000 + 64 * u32::from(slot)
}

/// A memory with the empty-slot form in every slot and no ends; every other
/// byte is `5A`.
fn empty_list() -> Fixture<Configuration> {
    let mut memory = whole(0x5A)?;
    memory.put(address(0), &EMPTY_SLOT.repeat(300))?;
    memory.put(0x4_93F4, &[0xFF; 4])?;
    Ok(memory)
}

/// What `memory` holds after `list` was stored in it.
fn with(memory: &Configuration, list: &CallsignList) -> Fixture<Configuration> {
    let mut changed = memory.clone();
    list.store(&mut changed)?;
    Ok(changed)
}

fn entry(name: &str, callsign: &str, memo: &str) -> Fixture<CallsignEntry> {
    Ok(CallsignEntry::new(
        StoredText::new(name)?,
        StoredCallsign::new(callsign)?,
        StoredText::new(memo)?,
    )?)
}

fn linked(entry: &CallsignEntry, previous: Option<u16>, next: Option<u16>) -> [u8; 64] {
    let mut linked = entry.clone();
    linked.set_links([previous, next]);
    linked.to_bytes()
}

/// A memory with `entries` in their slots and `ends`.
fn stored(entries: &[(u16, [u8; 64])], ends: [Option<u16>; 2]) -> Fixture<Configuration> {
    let mut memory = empty_list()?;
    for (index, bytes) in entries {
        memory.put(address(*index), bytes)?;
    }
    memory.put(0x4_93F4, &chain::pair_bytes(ends))?;
    Ok(memory)
}

#[test]
fn standard_iteration_preserves_slots_order_and_owned_entry_bytes() -> TestResult {
    let first = entry("FIRST", "N0CALL", "one")?;
    let second = entry("SECOND", "N1CALL", "two")?;
    let list = CallsignList::try_from(vec![first, second])?;
    let mut borrowed = (&list).into_iter();
    assert_eq!(borrowed.len(), 2);
    assert_eq!(borrowed.next_back().map(|(slot, _)| slot.index()), Some(1));
    assert_eq!(borrowed.next().map(|(slot, _)| slot.index()), Some(0));
    assert_eq!(borrowed.len(), 0);
    assert_eq!(borrowed.next(), None);
    assert_eq!(borrowed.next_back(), None);
    let expected: Vec<_> = list
        .iter()
        .map(|(slot, entry)| (slot, entry.to_bytes()))
        .collect();
    let owned: Vec<_> = list
        .into_iter()
        .map(|(slot, entry)| (slot, entry.to_bytes()))
        .collect();
    assert_eq!(
        owned, expected,
        "consuming iteration must preserve checked chain bytes"
    );
    Ok(())
}

#[test]
fn an_empty_table_reads_as_an_empty_list_and_stores_unchanged() -> TestResult {
    let memory = stored(&[], [None, None])?;
    let list = CallsignList::read(&memory)?;
    assert!(list.is_empty(), "no slot holds an entry");
    assert_eq!(list, CallsignList::new());
    assert_eq!(
        with(&memory, &list)?,
        memory,
        "an empty list has the radio's own form"
    );
    Ok(())
}

#[test]
fn entries_decode_in_chain_order_with_their_fields() -> TestResult {
    let reflector = entry("REF001 C", "REF001CL", "Link reflector 1 C")?;
    let cq = entry("CQ", "CQCQCQ", "")?;
    let friend = entry("Jürgen", "DL1ABC", "Thirty-two characters of memo!!!")?;
    let memory = stored(
        &[
            (2, linked(&reflector, None, Some(0))),
            (0, linked(&cq, Some(2), Some(5))),
            (5, linked(&friend, Some(0), None)),
        ],
        [Some(2), Some(5)],
    )?;
    let decoded = CallsignList::read(&memory)?;
    let order: Vec<u16> = decoded.iter().map(|(slot, _)| slot.index()).collect();
    assert_eq!(order, [2, 0, 5], "display order follows the chain");
    let head = decoded.get(CallsignSlot::new(2)?).ok_or("slot 2")?;
    assert_eq!(head.name().to_string(), "REF001 C");
    assert_eq!(head.callsign().text(), "REF001CL");
    assert_eq!(head.memo().to_string(), "Link reflector 1 C");
    let tail = decoded.get(CallsignSlot::new(5)?).ok_or("slot 5")?;
    assert_eq!(tail.name().to_string(), "Jürgen");
    assert_eq!(tail.memo().to_string(), "Thirty-two characters of memo!!!");
    assert_eq!(
        with(&memory, &decoded)?,
        memory,
        "a list that was not changed is stored as it was"
    );
    Ok(())
}

#[test]
fn a_chain_that_misses_or_misnames_a_slot_is_refused() -> TestResult {
    let one = entry("One", "W1AW", "")?;
    let two = entry("Two", "K1ABC", "")?;
    let cases = [
        (
            stored(&[(0, linked(&one, None, Some(1)))], [Some(0), Some(0)])?,
            CallsignListError::ChainBroken { index: 1 },
        ),
        (
            stored(
                &[
                    (0, linked(&one, None, Some(1))),
                    (1, linked(&two, Some(3), None)),
                ],
                [Some(0), Some(1)],
            )?,
            CallsignListError::ChainBroken { index: 1 },
        ),
        (
            stored(
                &[
                    (0, linked(&one, Some(1), Some(1))),
                    (1, linked(&two, Some(0), Some(0))),
                ],
                [Some(0), Some(1)],
            )?,
            CallsignListError::ChainBroken { index: 0 },
        ),
        (
            stored(&[(0, linked(&one, None, Some(300)))], [Some(0), Some(0)])?,
            CallsignListError::ChainBroken { index: 300 },
        ),
        (
            stored(
                &[
                    (0, linked(&one, None, Some(1))),
                    (1, linked(&two, Some(0), None)),
                ],
                [Some(0), Some(0)],
            )?,
            CallsignListError::EndsMismatch {
                chain: Some(1),
                stored: Some(0),
            },
        ),
        (
            stored(
                &[(0, linked(&one, None, None)), (7, linked(&two, None, None))],
                [Some(0), Some(0)],
            )?,
            CallsignListError::UnchainedEntry { index: 7 },
        ),
    ];
    for (memory, expected) in cases {
        assert_eq!(CallsignList::read(&memory), Err(expected));
    }
    Ok(())
}

#[test]
fn a_stored_list_is_compact_from_slot_zero_and_keeps_every_other_byte() -> TestResult {
    let mut before = empty_list()?;
    before.put(ENDS_PAGE + 0xF0, &[0x00, 0x00, 0xAE, 0x05])?;
    let entries = vec![
        entry("Alpha", "W1AW", "first")?,
        entry("Bravo", "K1ABC", "")?,
    ];
    let list = CallsignList::from_entries(entries.clone())?;
    let after = with(&before, &list)?;
    let pages: Vec<u32> = before
        .replacements(&after)?
        .iter()
        .map(|replacement| replacement.page().address().as_u32())
        .collect();
    assert_eq!(pages, [address(0), ENDS_PAGE]);
    let reread = CallsignList::read(&after)?;
    assert_eq!(reread, list);
    let decoded: Vec<(u16, StoredCallsign)> = reread
        .iter()
        .map(|(slot, stored)| (slot.index(), stored.callsign()))
        .collect();
    let expected: Vec<(u16, StoredCallsign)> = (0..)
        .zip(entries.iter().map(CallsignEntry::callsign))
        .collect();
    assert_eq!(decoded, expected);
    assert_eq!(
        after.stored(ENDS_PAGE + 0xF0, 8)?,
        [0x00, 0x00, 0xAE, 0x05, 0x00, 0x00, 0x01, 0x00],
        "the repeater ends before the callsign ends are kept"
    );
    let mut expected = before.clone();
    expected.put(
        address(0),
        &linked(entries.first().ok_or("Alpha")?, None, Some(1)),
    )?;
    expected.put(
        address(1),
        &linked(entries.last().ok_or("Bravo")?, Some(0), None),
    )?;
    expected.put(ENDS_PAGE + 0xF4, &[0, 0, 1, 0])?;
    assert_eq!(after, expected, "every other byte is kept");
    assert_eq!(
        with(&after, &CallsignList::new())?,
        before,
        "clearing restores"
    );
    Ok(())
}

#[test]
fn a_list_is_changed_by_position_and_keeps_its_order() -> TestResult {
    let callsigns = |list: &CallsignList| -> Vec<String> {
        list.iter()
            .map(|(_, entry)| entry.callsign().text())
            .collect()
    };
    // The third slot is first in the list.
    let mut list = CallsignList::read(&stored(
        &[
            (2, linked(&entry("Two", "K1ABC", "")?, None, Some(0))),
            (0, linked(&entry("Zero", "W1AW", "")?, Some(2), None)),
        ],
        [Some(2), Some(0)],
    )?)?;
    list.insert(1, entry("Between", "N0CALL", "")?)?;
    list.push(entry("Last", "CQCQCQ", "")?)?;
    assert_eq!(callsigns(&list), ["K1ABC", "N0CALL", "W1AW", "CQCQCQ"]);
    assert_eq!(list.remove(0)?.callsign().text(), "K1ABC");
    assert_eq!(callsigns(&list), ["N0CALL", "W1AW", "CQCQCQ"]);
    let slots: Vec<_> = list.iter().map(|(slot, _)| slot.index()).collect();
    assert_eq!(
        slots,
        [0, 1, 2],
        "a changed list lies in the slots from 0 on"
    );
    let memo = StoredText::new("ARRL")?;
    list.get_mut(CallsignSlot::new(1)?)
        .ok_or("slot 1")?
        .set_memo(memo);
    assert_eq!(
        CallsignList::read(&with(&empty_list()?, &list)?)?,
        list,
        "what was stored is read back"
    );
    let too_far = |position| CallsignListError::NoSuchPosition { position, count: 3 };
    assert_eq!(list.remove(3), Err(too_far(3)));
    assert_eq!(
        list.insert(4, entry("Too far", "W1AW", "")?),
        Err(too_far(4))
    );
    let mut full = CallsignList::from_entries(vec![entry("Name", "W1AW", "")?; 300])?;
    let before = full.clone();
    assert_eq!(
        full.push(entry("One more", "W1AW", "")?),
        Err(CallsignListError::TooManyEntries { count: 301 })
    );
    assert_eq!(full, before, "a full list stays as it was");
    Ok(())
}

#[test]
fn a_list_that_was_not_read_is_neither_read_nor_stored() -> TestResult {
    let [slots, ends] = [SLOTS, ENDS];
    assert_eq!(CallsignList::regions(), [slots, ends]);
    let _list = CallsignList::read(&filled(&CallsignList::regions(), 0xFF)?)
        .map_err(|error| format!("nothing else is needed: {error}"))?;
    let mut without_ends = filled(&[slots], 0x5A)?;
    let before = without_ends.clone();
    assert_eq!(
        CallsignList::read(&without_ends),
        Err(CallsignListError::NotRead(NotRead { region: ends }))
    );
    assert_eq!(
        CallsignList::new().store(&mut without_ends),
        Err(CallsignListError::NotRead(NotRead { region: ends }))
    );
    assert_eq!(without_ends, before, "nothing is stored by halves");
    assert!(
        CallsignList::regions()
            .into_iter()
            .all(|region| standard(0).is_ok_and(|memory| memory.covers(region))),
        "a standard backup holds the list"
    );
    Ok(())
}

#[test]
fn an_entry_keeps_its_unnamed_bytes_and_each_setter_its_own_field() -> TestResult {
    let mut bytes = linked(&entry("Name", "W1AW", "memo")?, None, None);
    bytes
        .get_mut(56..59)
        .ok_or("the unknown bytes")?
        .copy_from_slice(&[0x12, 0x34, 0x56]);
    let mut stored = CallsignEntry::from_bytes(bytes)?.ok_or("an entry")?;
    assert_eq!(stored.to_bytes(), bytes, "every byte is kept");
    stored.set_memo(StoredText::new("new memo")?);
    let changed: Vec<usize> = stored
        .to_bytes()
        .iter()
        .zip(bytes)
        .enumerate()
        .filter(|(_, (after, before))| *after != before)
        .map(|(offset, _)| offset)
        .collect();
    assert!(
        changed.iter().all(|offset| (24..56).contains(offset)),
        "{changed:?}"
    );
    let fresh = entry("Name", "W1AW", "memo")?.to_bytes();
    assert_eq!(
        fresh.get(56..64),
        Some(&[0xFF, 0xFF, 0xFF, 0, 0xFF, 0xFF, 0xFF, 0xFF][..]),
        "a new entry takes the empty form's unnamed bytes and a zero state byte"
    );
    Ok(())
}

#[test]
fn malformed_entries_empty_slots_and_overfull_lists_are_refused() -> TestResult {
    assert_eq!(CallsignEntry::from_bytes(EMPTY_SLOT)?, None);
    let with_bytes = |offset: usize, bytes: &[u8]| -> Fixture<[u8; 64]> {
        let mut stored = linked(&entry("Name", "W1AW", "")?, None, None);
        stored
            .get_mut(offset..offset + bytes.len())
            .ok_or("inside the entry")?
            .copy_from_slice(bytes);
        Ok(stored)
    };
    let bad_name = CallsignEntry::from_bytes(with_bytes(0, b"tab\t")?);
    assert!(
        matches!(
            bad_name,
            Err(CallsignListError::Text(StoredTextError::Malformed { .. }))
        ),
        "{bad_name:?}"
    );
    let bad_callsign = with_bytes(16, b"W1\0AW")?;
    let refused = CallsignEntry::from_bytes(bad_callsign);
    assert!(
        matches!(refused, Err(CallsignListError::MalformedCallsign { .. })),
        "{refused:?}"
    );
    let refused = CallsignList::read(&stored(&[(4, bad_callsign)], [Some(4), Some(4)])?);
    assert!(
        matches!(&refused, Err(CallsignListError::Entry { slot, .. }) if slot.index() == 4),
        "{refused:?}"
    );
    let overfull = vec![entry("Name", "W1AW", "")?; 301];
    assert_eq!(
        CallsignList::from_entries(overfull),
        Err(CallsignListError::TooManyEntries { count: 301 })
    );
    assert_eq!(
        CallsignSlot::new(300),
        Err(CallsignListError::SlotOutOfRange { index: 300 })
    );
    Ok(())
}
