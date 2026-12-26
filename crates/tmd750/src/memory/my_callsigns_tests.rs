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

fn entry(slot: u8, callsign: &str, memo: &str) -> Result<DstarCallsignEntry, ValidationError> {
    let text = DstarCallsignText {
        callsign: callsign.into(),
        memo: memo.into(),
    };
    DstarCallsignEntry::new(DstarSlot::new(slot)?, text)
}

#[test]
fn decodes_each_entry_and_the_zero_based_selection() -> TestResult {
    let entries = list_bytes(b"N0CALL\0\0HOME", b"W1AW\0\0\0\0\0\0\0\0");
    let list = MyCallsignList::read(&holding(Profile::PmOff, 1, &entries)?, Profile::PmOff)?;
    let expected = [
        entry(1, "N0CALL", "HOME")?,
        entry(2, "W1AW", "")?,
        entry(3, "", "")?,
        entry(4, "", "")?,
        entry(5, "", "")?,
        entry(6, "", "")?,
    ];
    assert!(list.iter().eq(&expected), "{list:?}");
    for expected in &expected {
        assert_eq!(list.entry(expected.slot), Some(expected));
    }
    assert_eq!(list.selected(), Some(DstarSlot::new(2)?));
    assert_eq!(list.unreadable().next(), None);
    Ok(())
}

#[test]
fn each_profile_has_its_own_list() -> TestResult {
    let entries = list_bytes(b"W1AW\0\0\0\0\0\0\0\0", &[0; 12]);
    let memory = holding(Profile::Pm3, 0, &entries)?;
    let list = MyCallsignList::read(&memory, Profile::Pm3)?;
    assert_eq!(
        list.entry(DstarSlot::new(1)?),
        Some(&entry(1, "W1AW", "")?),
        "that of PM3"
    );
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
        *b"N0,CALL\0\0\0\0\0",
        *b"N0CALL\0\0H\0M\0",
    ] {
        let entries = list_bytes(b"W1AW\0\0\0\0HOME", &second);
        let memory = holding(Profile::PmOff, 0, &entries)?;
        let list = MyCallsignList::read(&memory, Profile::PmOff)?;
        let slots: Vec<_> = list.iter().map(|entry| entry.slot.as_raw()).collect();
        assert_eq!(slots, [1, 3, 4, 5, 6], "{second:?}");
        assert_eq!(list.entry(DstarSlot::new(2)?), None);
        assert_eq!(list.selected(), Some(DstarSlot::new(1)?));
        let unreadable: Vec<_> = list.unreadable().collect();
        assert!(
            matches!(
                unreadable.as_slice(),
                [MyCallsignError::Entry { slot, source: ValidationError::InvalidCallsignText { .. } }]
                    if slot.as_raw() == 2
            ),
            "{second:?}: {unreadable:?}"
        );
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
