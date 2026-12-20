use super::fixtures::{AKIHABARA, BUENOS_AIRES, OZONDJISSE, REYKJAVIK, UNUSED, bytes, linked};
use super::*;
use crate::memory::configuration::fixture::{filled, standard};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

const NO_ENDS: (Option<u16>, Option<u16>) = (None, None);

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

/// A standard backup whose two lists hold `records` of `kind` at the given
/// slots, with `ends` stored for `kind` and empty ends for the other list, and
/// `FF` everywhere else.
fn memory(
    kind: RepeaterListKind,
    records: &[(u16, [u8; REPEATER_RECORD_SIZE])],
    ends: (Option<u16>, Option<u16>),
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
    memory.put(ends_address(kind), &chain::pair_bytes(ends.into()))?;
    Ok(memory)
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
    Ok(pages.map(crate::types::Address::as_u32).collect())
}

fn order(list: &RepeaterList) -> Vec<u16> {
    list.iter().map(|(slot, _)| slot.index()).collect()
}

#[test]
fn standard_iteration_preserves_list_kind_slots_and_owned_record_bytes() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let list = RepeaterList::read(&three_records(kind)?, kind)?;
    let mut borrowed = (&list).into_iter();
    assert_eq!(borrowed.len(), 3);
    let (tail, _) = borrowed.next_back().ok_or("last record")?;
    let (first, _) = borrowed.next().ok_or("first record")?;
    assert_eq!((first.kind(), tail.kind()), (kind, kind));
    assert_eq!(borrowed.len(), 1);
    let expected: Vec<_> = list
        .iter()
        .map(|(slot, record)| (slot, record.to_bytes()))
        .collect();
    let owned: Vec<_> = list
        .into_iter()
        .map(|(slot, record)| (slot, record.to_bytes()))
        .collect();
    assert_eq!(
        owned, expected,
        "ownership transfer preserves all unknown record bytes"
    );
    Ok(())
}

#[test]
fn the_geometry_matches_the_stored_tables() -> TestResult {
    let repeater = RepeaterListKind::Repeater;
    let hotspot = RepeaterListKind::Hotspot;
    assert_eq!((repeater.capacity(), hotspot.capacity()), (1500, 30));
    assert_eq!(
        (repeater.table(), repeater.ends()),
        (
            Region::new(0x2_A000, 0x4_9400)?,
            Region::new(0x4_93F0, 0x4_93F4)?
        )
    );
    assert_eq!(
        (hotspot.table(), hotspot.ends()),
        (
            Region::new(0x4_9400, 0x4_9E00)?,
            Region::new(0x4_9DF0, 0x4_9DF4)?
        )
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
        let mut stored = memory(kind, &[], (Some(index), Some(index)))?;
        stored.put(address, &linked(AKIHABARA, None, None)?)?;
        assert_eq!(
            order(&RepeaterList::read(&stored, kind)?),
            [index],
            "{kind} slot {index} is stored at {address:#X}"
        );
    }
    assert!(matches!(
        RepeaterSlot::new(repeater, 1500),
        Err(RepeaterListError::SlotOutOfRange { .. })
    ));
    assert!(RepeaterSlot::new(hotspot, 30).is_err());
    assert_eq!(RepeaterSlot::new(hotspot, 7)?.to_string(), "hotspot slot 7");
    Ok(())
}

#[test]
fn the_list_reads_in_chain_order_from_the_stored_first_slot() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let before = memory(
        kind,
        &[
            (0, linked(AKIHABARA, None, Some(1))?),
            (1, linked(REYKJAVIK, Some(0), Some(2))?),
            (2, linked(OZONDJISSE, Some(1), None)?),
        ],
        (Some(0), Some(2)),
    )?;
    assert_eq!(order(&RepeaterList::read(&before, kind)?), [0, 1, 2]);

    let reordered = memory(
        kind,
        &[
            (2, linked(AKIHABARA, None, Some(0))?),
            (0, linked(REYKJAVIK, Some(2), Some(1))?),
            (1, linked(OZONDJISSE, Some(0), None)?),
        ],
        (Some(2), Some(1)),
    )?;
    let list = RepeaterList::read(&reordered, kind)?;
    assert_eq!(
        order(&list),
        [2, 0, 1],
        "the chain, not the slot number, orders the list"
    );
    assert_eq!(list.len(), 3);
    assert_eq!(list.kind(), kind);
    let first = list.get(RepeaterSlot::new(kind, 2)?).ok_or("slot 2")?;
    assert_eq!(first.name().to_string(), "Akihabara");
    assert!(list.get(RepeaterSlot::new(kind, 3)?).is_none());
    Ok(())
}

#[test]
fn empty_lists_read_empty() -> TestResult {
    let blank = memory(RepeaterListKind::Repeater, &[], NO_ENDS)?;
    for kind in [RepeaterListKind::Repeater, RepeaterListKind::Hotspot] {
        assert!(RepeaterList::read(&blank, kind)?.is_empty());
    }
    Ok(())
}

#[test]
fn the_hotspot_list_reads_its_own_table() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let before = memory(
        kind,
        &[(29, linked(BUENOS_AIRES, None, None)?)],
        (Some(29), Some(29)),
    )?;
    assert_eq!(order(&RepeaterList::read(&before, kind)?), [29]);
    assert!(RepeaterList::read(&before, RepeaterListKind::Repeater)?.is_empty());
    Ok(())
}

#[test]
fn a_broken_chain_or_disagreeing_ends_is_refused() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let cases = [
        ("the stored first slot is empty", vec![], (Some(0), Some(0))),
        (
            "the next link reaches an empty slot",
            vec![(0, linked(AKIHABARA, None, Some(1))?)],
            (Some(0), Some(1)),
        ),
        (
            "a back link names another slot",
            vec![
                (0, linked(AKIHABARA, None, Some(1))?),
                (1, linked(REYKJAVIK, Some(5), None)?),
            ],
            (Some(0), Some(1)),
        ),
        (
            "a link leaves the table",
            vec![(0, linked(AKIHABARA, None, Some(30))?)],
            (Some(0), Some(30)),
        ),
        (
            "the chain returns to its start",
            vec![
                (0, linked(AKIHABARA, None, Some(1))?),
                (1, linked(REYKJAVIK, Some(0), Some(0))?),
            ],
            (Some(0), Some(1)),
        ),
    ];
    for (case, records, ends) in cases {
        let result = RepeaterList::read(&memory(kind, &records, ends)?, kind);
        assert!(
            matches!(result, Err(RepeaterListError::ChainBroken { .. })),
            "{case}: {result:?}"
        );
    }

    let stale_last = memory(
        kind,
        &[(0, linked(AKIHABARA, None, None)?)],
        (Some(0), Some(4)),
    )?;
    let result = RepeaterList::read(&stale_last, kind);
    assert!(
        matches!(result, Err(RepeaterListError::EndsMismatch { .. })),
        "{result:?}"
    );
    let orphan = memory(
        kind,
        &[
            (0, linked(AKIHABARA, None, None)?),
            (3, linked(REYKJAVIK, None, None)?),
        ],
        (Some(0), Some(0)),
    )?;
    let result = RepeaterList::read(&orphan, kind);
    assert!(
        matches!(result, Err(RepeaterListError::UnchainedRecord { .. })),
        "{result:?}"
    );

    let mut zone = linked(AKIHABARA, None, None)?;
    *zone.get_mut(66).ok_or("byte 66")? = 200;
    let result = RepeaterList::read(&memory(kind, &[(4, zone)], (Some(4), Some(4)))?, kind);
    assert!(
        matches!(
            &result,
            Err(RepeaterListError::Record { slot, .. }) if slot.index() == 4
        ),
        "a field error names its slot: {result:?}"
    );
    Ok(())
}

#[test]
fn the_name_tables_resolve_every_index() -> TestResult {
    let mut stored = memory(RepeaterListKind::Repeater, &[], NO_ENDS)?;
    for (address, name) in [
        (0x4_A000, "Asia"),
        (0x4_A000 + 5 * 16, "Oceania"),
        (0x4_A100, "Japan"),
        (0x4_A100 + 149 * 16, "Last country"),
        (0x4_AB00, "JA1 : Kanto"),
        (0x4_AB00 + 299 * 16, "\u{15a}wi\u{119}tokrzyskie"),
    ] {
        stored.put(
            address,
            StoredText::<REPEATER_TEXT_SIZE>::new(name)?.as_bytes(),
        )?;
    }
    stored.put(0x4_A100 + 16, &[0; 16])?;
    let names = RepeaterNames::read(&stored)?;
    assert_eq!(names.region(RegionIndex::new(0)?).to_string(), "Asia");
    assert_eq!(names.region(RegionIndex::new(5)?).to_string(), "Oceania");
    assert_eq!(names.country(CountryIndex::new(0)?).to_string(), "Japan");
    assert_eq!(
        names.country(CountryIndex::new(149)?).to_string(),
        "Last country"
    );
    assert!(names.country(CountryIndex::new(1)?).is_empty());
    assert_eq!(names.group(GroupIndex::new(0)?).to_string(), "JA1 : Kanto");
    assert_eq!(
        names.group(GroupIndex::new(299)?).to_string(),
        "\u{15a}wi\u{119}tokrzyskie"
    );
    Ok(())
}

#[test]
fn an_in_place_edit_rewrites_only_its_record_bytes() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let mut before = three_records(kind)?;
    // An empty slot may hold what the radio left there.
    let mut left = bytes(BUENOS_AIRES)?;
    *left.get_mut(75).ok_or("the state")? |= 0x10;
    before.put(address(kind, 700), &left)?;
    for index in [0, 2] {
        let slot = RepeaterSlot::new(kind, index)?;
        let mut list = RepeaterList::read(&before, kind)?;
        let record = list.get_mut(slot).ok_or("populated")?;
        let frequency = record.frequency().hertz() + 10_000;
        record.set_frequency(RepeaterFrequency::new(frequency)?);
        let after = with(&before, &list)?;
        let mut expected = before.clone();
        expected.put(address(kind, index) + 48, &frequency.to_le_bytes())?;
        assert_eq!(after, expected, "slot {index}: only the frequency changes");
        assert_eq!(pages(&before, &after)?, [0x2_A000]);
    }
    let mut list = RepeaterList::read(&before, kind)?;
    assert_eq!(list.get_mut(RepeaterSlot::new(kind, 3)?), None);
    let changed: Vec<u16> = list.iter_mut().map(|(slot, _)| slot.index()).collect();
    assert_eq!(changed, [0, 1, 2], "every record can be changed");
    Ok(())
}

#[test]
fn a_record_from_elsewhere_gets_the_links_of_its_new_place() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let before = three_records(kind)?;
    let mut list = RepeaterList::read(&before, kind)?;
    let other = RepeaterRecord::from_bytes(linked(BUENOS_AIRES, Some(9), Some(11))?)?;
    *list
        .get_mut(RepeaterSlot::new(kind, 1)?)
        .ok_or("populated")? = other.ok_or("populated")?;
    assert_eq!(
        with(&before, &list)?.stored(address(kind, 1), REPEATER_RECORD_SIZE)?,
        linked(BUENOS_AIRES, Some(0), Some(2))?
    );
    Ok(())
}

fn three_records(kind: RepeaterListKind) -> Fixture<Configuration> {
    memory(
        kind,
        &[
            (0, linked(AKIHABARA, None, Some(1))?),
            (1, linked(REYKJAVIK, Some(0), Some(2))?),
            (2, linked(OZONDJISSE, Some(1), None)?),
        ],
        (Some(0), Some(2)),
    )
}

#[test]
fn re_encoding_a_stored_list_changes_no_page() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let before = three_records(kind)?;
    let list = RepeaterList::read(&before, kind)?;
    assert_eq!(with(&before, &list)?, before);
    let rebuilt = RepeaterList::from_records(
        kind,
        list.iter().map(|(_, record)| record.clone()).collect(),
    )?;
    assert_eq!(rebuilt, list);
    assert_eq!(with(&before, &rebuilt)?, before);

    let reordered = memory(
        kind,
        &[
            (2, linked(AKIHABARA, None, Some(0))?),
            (0, linked(REYKJAVIK, Some(2), None)?),
        ],
        (Some(2), Some(0)),
    )?;
    let list = RepeaterList::read(&reordered, kind)?;
    assert_eq!(
        with(&reordered, &list)?,
        reordered,
        "a read list stores each record back in its own slot"
    );
    Ok(())
}

#[test]
fn a_rebuilt_list_is_stored_compact_in_its_new_order() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let before = three_records(kind)?;
    let list = RepeaterList::read(&before, kind)?;
    let records = [2, 0]
        .into_iter()
        .map(|index| {
            let slot = RepeaterSlot::new(kind, index)?;
            Ok(list.get(slot).ok_or("populated")?.clone())
        })
        .collect::<Fixture<Vec<_>>>()?;
    let after = with(&before, &RepeaterList::from_records(kind, records)?)?;
    assert_eq!(
        pages(&before, &after)?,
        [0x4_9400, 0x4_9D00],
        "the records page and the ends page"
    );
    let reread = RepeaterList::read(&after, kind)?;
    assert_eq!(order(&reread), [0, 1]);
    let names: Vec<String> = reread
        .iter()
        .map(|(_, record)| record.name().to_string())
        .collect();
    assert_eq!(names, ["Farm Ozondjisse", "Akihabara"]);
    let mut expected = before;
    expected.put(address(kind, 0), &linked(OZONDJISSE, None, Some(1))?)?;
    expected.put(address(kind, 1), &linked(AKIHABARA, Some(0), None)?)?;
    expected.put(address(kind, 2), &bytes(UNUSED)?)?;
    expected.put(ends_address(kind), &[0, 0, 1, 0])?;
    assert_eq!(
        after, expected,
        "only the slots and the ends change, and the freed slot takes the empty form"
    );
    Ok(())
}

#[test]
fn a_list_is_changed_by_position_and_keeps_its_order() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let names = |list: &RepeaterList| -> Vec<String> {
        list.iter()
            .map(|(_, record)| record.name().to_string())
            .collect()
    };
    let before = three_records(kind)?;
    let mut list = RepeaterList::read(&before, kind)?;
    let taken = list.remove(1)?;
    assert_eq!(names(&list), ["Akihabara", "Farm Ozondjisse"]);
    list.insert(0, taken.clone())?;
    list.push(taken)?;
    assert_eq!(
        names(&list),
        ["Reykjavik", "Akihabara", "Farm Ozondjisse", "Reykjavik"]
    );
    assert_eq!(order(&list), [0, 1, 2, 3]);
    assert_eq!(
        RepeaterList::read(&with(&before, &list)?, kind)?,
        list,
        "what was stored is read back"
    );
    let too_far = |position| RepeaterListError::NoSuchPosition {
        kind,
        position,
        count: 4,
    };
    assert_eq!(list.remove(4), Err(too_far(4)));
    let record = RepeaterRecord::from_bytes(bytes(AKIHABARA)?)?.ok_or("populated")?;
    assert_eq!(list.insert(5, record.clone()), Err(too_far(5)));
    let mut full = RepeaterList::from_records(kind, vec![record.clone(); 30])?;
    let as_it_was = full.clone();
    assert_eq!(
        full.push(record),
        Err(RepeaterListError::TooManyRecords { kind, count: 31 })
    );
    assert_eq!(full, as_it_was, "a full list stays as it was");
    Ok(())
}

#[test]
fn a_list_or_names_that_were_not_read_are_neither_read_nor_stored() -> TestResult {
    let kind = RepeaterListKind::Hotspot;
    let hotspots = filled(&RepeaterList::regions(kind), 0xFF)?;
    assert!(
        RepeaterList::read(&hotspots, kind)?.is_empty(),
        "nothing else is needed"
    );
    let mut other = hotspots;
    let list = RepeaterListKind::Repeater;
    let refused = Err(RepeaterListError::NotRead(NotRead {
        region: list.table(),
    }));
    assert_eq!(RepeaterList::read(&other, list).map(drop), refused);
    assert_eq!(RepeaterList::new(list).store(&mut other), refused);

    let names = RepeaterNames::read(&filled(&RepeaterNames::regions(), 0)?)?;
    let mut most = filled(RepeaterNames::regions().get(1..).ok_or("tables")?, 0x41)?;
    let before = most.clone();
    let refused = Err(RepeaterListError::NotRead(NotRead {
        region: COUNTRY_VOICES,
    }));
    assert_eq!(RepeaterNames::read(&most).map(drop), refused);
    assert_eq!(names.store(&mut most), refused);
    assert_eq!(most, before, "nothing is stored by halves");
    Ok(())
}

#[test]
fn a_list_beyond_its_capacity_is_refused() -> TestResult {
    let record = RepeaterRecord::from_bytes(bytes(AKIHABARA)?)?.ok_or("populated")?;
    let result = RepeaterList::from_records(RepeaterListKind::Hotspot, vec![record; 31]);
    assert!(
        matches!(
            result,
            Err(RepeaterListError::TooManyRecords { count: 31, .. })
        ),
        "{result:?}"
    );
    Ok(())
}

#[test]
fn an_emptied_list_stores_empty_slots_and_no_ends() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let before = three_records(kind)?;
    let after = with(&before, &RepeaterList::new(kind))?;
    assert!(RepeaterList::read(&after, kind)?.is_empty());
    assert_eq!(
        after,
        memory(kind, &[], NO_ENDS)?,
        "every slot holds the empty-slot form, and the ends name none"
    );
    Ok(())
}

#[test]
fn the_ends_page_keeps_its_other_padding_bytes() -> TestResult {
    let kind = RepeaterListKind::Repeater;
    let mut before = memory(kind, &[], NO_ENDS)?;
    before.put(ends_address(kind) + 4, &[0x12, 0x34, 0x56, 0x78])?;
    let record = RepeaterRecord::from_bytes(bytes(AKIHABARA)?)?.ok_or("populated")?;
    let after = with(&before, &RepeaterList::from_records(kind, vec![record])?)?;
    assert_eq!(
        after.stored(ends_address(kind), 8)?,
        [0, 0, 0, 0, 0x12, 0x34, 0x56, 0x78]
    );
    Ok(())
}

#[test]
fn voice_codes_are_read_beside_the_names() -> TestResult {
    let mut stored = memory(RepeaterListKind::Repeater, &[], NO_ENDS)?;
    for (address, code) in [
        (0x3600, *b"JPN\0"),
        (0x3600 + 4 * 149, *b"ZAF\0"),
        (0x3A00, *b"JA1\0"),
        (0x3A00 + 4 * 299, *b"HB\0\0"),
        (0x3A00 + 4 * 7, [0; 4]),
        (0x3A00 + 4 * 8, *b"AB\xFF\xFF"),
    ] {
        stored.put(address, &code)?;
    }
    let names = RepeaterNames::read(&stored)?;
    let country = |index| CountryIndex::new(index).map(|index| names.country_voice(index).as_str());
    let group = |index| GroupIndex::new(index).map(|index| names.group_voice(index).as_str());
    assert_eq!(
        [country(0)?, country(149)?, country(1)?],
        ["JPN", "ZAF", ""]
    );
    assert_eq!(
        [group(0)?, group(299)?, group(7)?, group(8)?],
        ["JA1", "HB", "", "AB"]
    );
    assert!(names.country_voice(CountryIndex::new(1)?).is_empty());
    Ok(())
}

#[test]
fn voice_codes_are_uppercase_letters_and_digits() -> TestResult {
    assert_eq!(VoiceCode::new("JPN")?.as_bytes(), b"JPN\0");
    assert_eq!(VoiceCode::new("KH6L")?.as_bytes(), b"KH6L");
    assert_eq!(VoiceCode::new("")?, VoiceCode::EMPTY);
    for code in ["jpn", "ABCDE", "A-1", "É"] {
        assert_eq!(
            VoiceCode::new(code),
            Err(RepeaterListError::InvalidVoiceCode {
                code: code.to_owned()
            })
        );
    }
    for bytes in [*b"JP\0N", [0x07, 0, 0, 0], *b"jpn\0", *b"\0\xFFAB"] {
        assert!(VoiceCode::from_bytes(bytes).is_err(), "{bytes:02X?}");
    }
    assert!(VoiceCode::from_bytes([0xFF; 4])?.is_empty());
    assert_eq!(VoiceCode::from_bytes(*b"AB\xFF\0")?.as_str(), "AB");
    Ok(())
}

#[test]
fn a_voice_code_edit_rewrites_only_its_page() -> TestResult {
    let before = memory(RepeaterListKind::Repeater, &[], NO_ENDS)?;
    let mut names = RepeaterNames::read(&before)?;
    names.set_country_voice(CountryIndex::new(0)?, VoiceCode::new("USA")?);
    names.set_group_voice(GroupIndex::new(299)?, VoiceCode::new("SMP")?);
    let mut after = before.clone();
    names.store(&mut after)?;
    assert_eq!(pages(&before, &after)?, [0x3600, 0x3E00]);
    let reread = RepeaterNames::read(&after)?;
    assert_eq!(reread, names);
    assert_eq!(reread.group_voice(GroupIndex::new(299)?).as_str(), "SMP");
    Ok(())
}

#[test]
fn renamed_table_entries_rewrite_only_their_pages() -> TestResult {
    let before = memory(RepeaterListKind::Repeater, &[], NO_ENDS)?;
    let mut names = RepeaterNames::read(&before)?;
    names.set_region(RegionIndex::new(0)?, StoredText::new("Asia")?);
    names.set_group(GroupIndex::new(299)?, StoredText::new("Last group")?);
    let mut after = before.clone();
    names.store(&mut after)?;
    assert_eq!(pages(&before, &after)?, [0x4_A000, 0x4_BD00]);
    let reread = RepeaterNames::read(&after)?;
    assert_eq!(reread, names);
    assert_eq!(
        reread.group(GroupIndex::new(299)?).to_string(),
        "Last group"
    );
    let mut unchanged = before.clone();
    RepeaterNames::read(&before)?.store(&mut unchanged)?;
    assert_eq!(unchanged, before, "the same names change nothing");
    Ok(())
}
