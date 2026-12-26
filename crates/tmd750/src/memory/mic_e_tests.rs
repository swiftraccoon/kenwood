use super::*;
use crate::memory::configuration::fixture::{filled, standard};
use crate::types::Address;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A standard backup of `0x42` whose three tables hold `fill`.
fn tables_of(fill: u8) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = standard(0x42)?;
    memory.put(0x800, &[fill; 0xF0])?;
    Ok(memory)
}

#[test]
fn the_tables_fill_the_page_at_0x800_with_five_entries_each() -> TestResult {
    let mut memory = filled(&[Region::new(0x800, 0x900)?], 0)?;
    let entry = MicETypeCode::new('Q', "Test")?;
    for (family, position, address) in [
        (MicEFamily::KenwoodHandheld, 0, 0x800),
        (MicEFamily::KenwoodHandheld, 4, 0x840),
        (MicEFamily::KenwoodMobile, 0, 0x850),
        (MicEFamily::Yaesu, 0, 0x8A0),
        (MicEFamily::Yaesu, 4, 0x8E0),
    ] {
        let mut tables = MicETypeCodeTables::default();
        tables.set(family, position, entry)?;
        tables.store(&mut memory)?;
        let mut expected = filled(&[Region::new(0x800, 0x900)?], 0)?;
        expected.put(address, &entry.to_bytes())?;
        assert_eq!(memory, expected, "{family} {position}");
        assert_eq!(MicETypeCodeTables::read(&memory)?, tables);
    }
    assert_eq!(MicEFamily::KenwoodHandheld.to_string(), "Kenwood handheld");
    Ok(())
}

#[test]
fn tables_that_were_not_read_are_neither_read_nor_stored() -> TestResult {
    let mut memory = filled(&[Region::new(0x900, 0xA00)?], 0)?;
    let refused = Err(MicETypeCodeError::NotRead(NotRead { region: TABLES }));
    assert_eq!(MicETypeCodeTables::read(&memory).map(drop), refused);
    assert_eq!(MicETypeCodeTables::default().store(&mut memory), refused);
    Ok(())
}

#[test]
fn an_entry_round_trips_through_its_stored_form() -> TestResult {
    let entry = MicETypeCode::new('*', "TM-D750")?;
    let bytes = entry.to_bytes();
    assert_eq!(
        bytes,
        [
            b'*', b'T', b'M', b'-', b'D', b'7', b'5', b'0', 0, 0, 0, 0, 0, 0, 0, 0
        ]
    );
    assert_eq!(MicETypeCode::from_bytes(bytes)?, Some(entry));
    assert_eq!(entry.code(), '*');
    assert_eq!(entry.model(), "TM-D750");
    assert_eq!(entry.to_string(), "* \"TM-D750\"");
    let full = MicETypeCode::new('~', "Fifteen bytes!!")?;
    assert_eq!(MicETypeCode::from_bytes(full.to_bytes())?, Some(full));
    Ok(())
}

#[test]
fn an_entry_of_zeros_or_of_ff_is_unused_and_other_shapes_are_refused() -> TestResult {
    for fill in [0, 0xFF] {
        assert_eq!(MicETypeCode::from_bytes([fill; MIC_E_ENTRY_SIZE])?, None);
    }
    let mut nameless_code = [0; MIC_E_ENTRY_SIZE];
    nameless_code[1] = b'A';
    let mut gap = MicETypeCode::new('A', "BC")?.to_bytes();
    gap[5] = b'D';
    let mut control = MicETypeCode::new('A', "BC")?.to_bytes();
    control[2] = 0x07;
    let mut nearly_erased = [0xFF; MIC_E_ENTRY_SIZE];
    nearly_erased[15] = 0;
    for bytes in [nameless_code, gap, control, nearly_erased] {
        assert_eq!(
            MicETypeCode::from_bytes(bytes),
            Err(MicETypeCodeError::Malformed { bytes })
        );
    }
    Ok(())
}

#[test]
fn new_takes_printable_ascii_only() {
    for code in [' ', '\u{7F}', 'é'] {
        assert_eq!(
            MicETypeCode::new(code, "X"),
            Err(MicETypeCodeError::InvalidCode { code })
        );
    }
    for model in ["Sixteen bytes!!!", "Ünï", "tab\there"] {
        assert_eq!(
            MicETypeCode::new('A', model),
            Err(MicETypeCodeError::InvalidModel {
                model: model.to_owned()
            })
        );
    }
    assert!(MicETypeCode::new('A', "").is_ok());
}

#[test]
fn an_edit_of_tables_that_were_never_written_leaves_the_other_entries_alone() -> TestResult {
    let before = tables_of(0xFF)?;
    let mut tables = MicETypeCodeTables::read(&before)?;
    for family in MicEFamily::ALL {
        assert_eq!(tables.table(family), [None; 5], "{family}");
    }
    tables.clear(MicEFamily::Yaesu, 0)?;
    let mut after = before.clone();
    tables.store(&mut after)?;
    assert_eq!(after, before, "it was unused before");
    let added = MicETypeCode::new('*', "TM-D750")?;
    tables.set(MicEFamily::KenwoodMobile, 0, added)?;
    tables.store(&mut after)?;
    let mut expected = before;
    expected.put(0x850, &added.to_bytes())?;
    assert_eq!(after, expected);
    Ok(())
}

#[test]
fn a_cleared_entry_is_stored_as_zeros() -> TestResult {
    let mut before = tables_of(0xFF)?;
    before.put(0x860, &MicETypeCode::new('_', "FT-99")?.to_bytes())?;
    let mut tables = MicETypeCodeTables::read(&before)?;
    tables.clear(MicEFamily::KenwoodMobile, 1)?;
    let mut after = before.clone();
    tables.store(&mut after)?;
    let mut expected = before;
    expected.put(0x860, &[0; MIC_E_ENTRY_SIZE])?;
    assert_eq!(after, expected);
    Ok(())
}

#[test]
fn an_edit_rewrites_only_its_entry_in_the_page() -> TestResult {
    let mut before = tables_of(0)?;
    let stored = MicETypeCode::new('_', "FT-99")?;
    before.put(0x8C0, &stored.to_bytes())?;
    let mut tables = MicETypeCodeTables::read(&before)?;
    assert_eq!(tables.get(MicEFamily::Yaesu, 2), Some(stored));
    assert_eq!(tables.get(MicEFamily::Yaesu, 1), None);
    let mut after = before.clone();
    tables.store(&mut after)?;
    assert_eq!(after, before);
    let added = MicETypeCode::new('*', "TM-D750")?;
    tables.set(MicEFamily::KenwoodMobile, 4, added)?;
    tables.store(&mut after)?;
    let mut expected = before.clone();
    expected.put(0x890, &added.to_bytes())?;
    assert_eq!(after, expected);
    let pages: Vec<Address> = before
        .replacements(&after)?
        .iter()
        .map(|replacement| replacement.page().address())
        .collect();
    assert_eq!(pages, [Address::new(0x800)?]);
    tables.clear(MicEFamily::KenwoodMobile, 4)?;
    tables.store(&mut after)?;
    assert_eq!(after, before, "the entry was unused before");
    let too_far = Err(MicETypeCodeError::PositionOutOfRange { position: 5 });
    assert_eq!(tables.clear(MicEFamily::Yaesu, 5), too_far);
    assert_eq!(tables.set(MicEFamily::Yaesu, 5, added), too_far);
    Ok(())
}

#[test]
fn an_entry_that_cannot_be_read_does_not_hide_the_others() -> TestResult {
    let mut before = tables_of(0)?;
    let good = MicETypeCode::new('_', "FT-99")?;
    before.put(0x860, &[0x07; MIC_E_ENTRY_SIZE])?;
    before.put(0x870, &good.to_bytes())?;
    let mut tables = MicETypeCodeTables::read(&before)?;
    let mobile = MicEFamily::KenwoodMobile;
    assert_eq!(tables.table(mobile), [None, None, Some(good), None, None]);
    let unreadable: Vec<MicETypeCodeError> = tables.unreadable().collect();
    let malformed = MicETypeCodeError::Entry {
        family: mobile,
        position: 1,
        source: Box::new(MicETypeCodeError::Malformed {
            bytes: [0x07; MIC_E_ENTRY_SIZE],
        }),
    };
    assert_eq!(unreadable, [malformed]);

    let mut after = before.clone();
    tables.set(mobile, 4, good)?;
    tables.store(&mut after)?;
    let mut expected = before.clone();
    expected.put(0x890, &good.to_bytes())?;
    assert_eq!(after, expected, "the bad entry keeps its bytes");
    tables.clear(mobile, 1)?;
    assert_eq!(tables.unreadable().next(), None);
    tables.store(&mut after)?;
    assert_eq!(after.stored(0x860, 16)?, [0; 16]);
    Ok(())
}
