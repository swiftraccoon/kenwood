use super::*;
use crate::memory::configuration::fixture::{filled, standard};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Six entries' bytes: `first` and `second`, then four unset entries.
fn list_bytes(first: &[u8; 12], second: &[u8; 12]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(first);
    bytes.extend_from_slice(second);
    bytes.extend_from_slice(&[0; 48]);
    bytes
}

/// The memory with `selected` and `entries` in the list of `profile`, and
/// `0xFF` everywhere else.
fn holding(
    profile: Profile,
    selected: u8,
    entries: &[u8],
) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = standard(0xFF)?;
    memory.put(0x5_0003 + profile.offset(), &[selected])?;
    memory.put(0x5_0004 + profile.offset(), entries)?;
    Ok(memory)
}

/// What the entries of a list say, in order.
fn shown(list: &MyCallsignList) -> Vec<String> {
    list.iter().map(MyCallsign::to_string).collect()
}

#[test]
fn decodes_each_entry_and_the_zero_based_selection() -> TestResult {
    let entries = list_bytes(b"N0CALL\0\0HOME", b"W1AW\0\0\0\0\0\0\0\0");
    let list = MyCallsignList::read(&holding(Profile::PmOff, 1, &entries)?, Profile::PmOff)?;
    let expected = [
        "MY1 N0CALL (HOME)",
        "MY2 W1AW",
        "MY3 unset",
        "MY4 unset",
        "MY5 unset",
        "MY6 unset",
    ];
    assert_eq!(shown(&list), expected);
    let first = list.entry(DstarSlot::new(1)?).ok_or("no first entry")?;
    assert_eq!(
        (first.callsign(), first.memo()),
        ("N0CALL", "HOME".parse()?)
    );
    let slots: Vec<u8> = list.iter().map(|entry| entry.slot().as_raw()).collect();
    assert_eq!(slots, [1, 2, 3, 4, 5, 6]);
    let set: Vec<bool> = list.iter().map(MyCallsign::is_set).collect();
    assert_eq!(set, [true, true, false, false, false, false]);
    assert_eq!(list.selected(), Some(DstarSlot::new(2)?));
    assert_eq!(list.unreadable().next(), None);
    Ok(())
}

/// The menu of the radio also has the comma and letters such as `é` for a memo,
/// and stores the spaces after a callsign.
#[test]
fn an_entry_typed_at_the_radio_is_read() -> TestResult {
    for (stored, callsign, memo) in [
        (b"K1ZZ\0\0\0\0a,b\0", "K1ZZ", "a,b"),
        (b"K1ZZ\0\0\0\0Caf\xE9", "K1ZZ", "Café"),
        (b"K1ZZ    /P  ", "K1ZZ    ", "/P  "),
        (b"        \0\0\0\0", "        ", ""),
        (b"\0\0\0\0\0\0\0\0MEMO", "", "MEMO"),
    ] {
        let entries = list_bytes(stored, &[0; 12]);
        let list = MyCallsignList::read(&holding(Profile::PmOff, 0, &entries)?, Profile::PmOff)?;
        assert_eq!(list.unreadable().next(), None, "{stored:02X?}");
        let entry = list.entry(DstarSlot::new(1)?).ok_or("no entry")?;
        assert_eq!(
            (entry.callsign(), entry.memo().to_string().as_str()),
            (callsign, memo)
        );
    }
    Ok(())
}

#[test]
fn each_profile_has_its_own_list() -> TestResult {
    let entries = list_bytes(b"W1AW\0\0\0\0\0\0\0\0", &[0; 12]);
    let memory = holding(Profile::Pm3, 0, &entries)?;
    let list = MyCallsignList::read(&memory, Profile::Pm3)?;
    let first = list.entry(DstarSlot::new(1)?).map(MyCallsign::callsign);
    assert_eq!(first, Some("W1AW"), "that of PM3");
    let erased = MyCallsignList::read(&memory, Profile::PmOff)?;
    assert_eq!(erased.iter().next(), None, "PM Off has none of PM3");
    assert_eq!(erased.unreadable().count(), 7);
    Ok(())
}

#[test]
fn what_cannot_be_read_is_named_and_costs_nothing_else() -> TestResult {
    for second in [
        *b"\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF",
        *b"AB\0C\0\0\0\0\0\0\0\0",
        *b"N0CAL\xE9\0\0\0\0\0\0",
        *b"N0\rCALL\0\0\0\0\0",
        *b"N0CALL\0\0H\0M\0",
        *b"N0CALL\0\0H\rM\0",
    ] {
        let entries = list_bytes(b"W1AW\0\0\0\0HOME", &second);
        let memory = holding(Profile::PmOff, 0, &entries)?;
        let list = MyCallsignList::read(&memory, Profile::PmOff)?;
        let slots: Vec<u8> = list.iter().map(|entry| entry.slot().as_raw()).collect();
        assert_eq!(slots, [1, 3, 4, 5, 6], "{second:?}");
        let slot = DstarSlot::new(2)?;
        assert_eq!(list.entry(slot), None);
        assert_eq!(list.selected(), Some(DstarSlot::new(1)?));
        let named = MyCallsignError::Entry {
            slot,
            bytes: second,
        };
        assert!(list.unreadable().eq([named]), "{list:?}");
    }
    for selected in [6, 0xFF] {
        let memory = holding(Profile::PmOff, selected, &[0; 72])?;
        let list = MyCallsignList::read(&memory, Profile::PmOff)?;
        assert_eq!((list.selected(), list.iter().count()), (None, 6));
        let named = MyCallsignError::Selection { stored: selected };
        assert!(list.unreadable().eq([named]), "{list:?}");
    }
    Ok(())
}

#[test]
fn the_region_spans_the_selection_and_six_entries() -> TestResult {
    let pm_off = Region::new(0x5_0003, 0x5_0004 + 72)?;
    assert_eq!(MyCallsignList::regions(Profile::PmOff), [pm_off]);
    assert_eq!(
        MyCallsignList::regions(Profile::Pm5),
        [pm_off.offset_by(Profile::Pm5.offset())?]
    );
    let memory = filled(&MyCallsignList::regions(Profile::Pm5), 0)?;
    assert_eq!(
        MyCallsignList::read(&memory, Profile::Pm5)?.selected(),
        Some(DstarSlot::new(1)?),
        "nothing else has to be read"
    );
    assert_eq!(
        MyCallsignList::read(&memory, Profile::PmOff),
        Err(NotRead { region: pm_off })
    );
    Ok(())
}
