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

#[test]
fn decodes_each_entry_and_the_zero_based_selection() -> TestResult {
    let entries = list_bytes(b"KQ4NIT\0\0HOME", b"N0CALL\0\0\0\0\0\0");
    let list = MyCallsignList::read(&holding(Profile::PmOff, 1, &entries)?, Profile::PmOff)?;
    assert_eq!(
        list.entry(DstarSlot::new(1)?),
        &DstarCallsignEntry::new(
            DstarSlot::new(1)?,
            DstarCallsignText {
                callsign: "KQ4NIT".into(),
                memo: "HOME".into()
            }
        )?
    );
    assert_eq!(
        list.entry(DstarSlot::new(2)?),
        &DstarCallsignEntry::new(
            DstarSlot::new(2)?,
            DstarCallsignText {
                callsign: "N0CALL".into(),
                memo: "".into()
            }
        )?
    );
    for slot in 3..=6 {
        let slot = DstarSlot::new(slot)?;
        assert_eq!(list.entry(slot), &DstarCallsignEntry::empty(slot));
    }
    assert_eq!(list.selected(), DstarSlot::new(2)?);
    let slots = list.entries().each_ref().map(|entry| entry.slot.as_raw());
    assert_eq!(slots, [1, 2, 3, 4, 5, 6]);
    Ok(())
}

#[test]
fn each_profile_has_its_own_list() -> TestResult {
    let entries = list_bytes(b"W1AW\0\0\0\0\0\0\0\0", &[0; 12]);
    let memory = holding(Profile::Pm3, 0, &entries)?;
    let list = MyCallsignList::read(&memory, Profile::Pm3)?;
    assert_eq!(list.entry(DstarSlot::new(1)?).callsign(), "W1AW");
    assert!(
        MyCallsignList::read(&memory, Profile::PmOff).is_err(),
        "PM Off's erased list is not decoded from PM3's bytes"
    );
    Ok(())
}

#[test]
fn erased_padded_or_unsendable_text_and_an_out_of_range_selection_are_refused() -> TestResult {
    for second in [
        *b"\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF",
        *b"AB\0C\0\0\0\0\0\0\0\0",
        *b"KQ4,NIT\0\0\0\0\0",
        *b"KQ4NIT\0\0H\0M\0",
    ] {
        let memory = holding(Profile::PmOff, 0, &list_bytes(&[0; 12], &second))?;
        let result = MyCallsignList::read(&memory, Profile::PmOff);
        assert!(
            matches!(
                &result,
                Err(MyCallsignError::Entry { slot, source: ValidationError::InvalidCallsignText { .. } })
                    if slot.as_raw() == 2
            ),
            "{second:?}: {result:?}"
        );
    }
    for selected in [6, 0xFF] {
        let memory = holding(Profile::PmOff, selected, &[0; 72])?;
        assert_eq!(
            MyCallsignList::read(&memory, Profile::PmOff),
            Err(MyCallsignError::Selection { stored: selected })
        );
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
        DstarSlot::new(1)?,
        "nothing else has to be read"
    );
    assert_eq!(
        MyCallsignList::read(&memory, Profile::PmOff),
        Err(MyCallsignError::NotRead(NotRead { region: pm_off }))
    );
    Ok(())
}
