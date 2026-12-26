use super::*;
use crate::memory::configuration::fixture::{filled, standard};
use crate::types::Address;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// What `memory` holds after `names` was stored in it.
fn with(memory: &Configuration, names: &RepeaterNames) -> Fixture<Configuration> {
    let mut changed = memory.clone();
    names.store(&mut changed)?;
    Ok(changed)
}

/// The first addresses of the pages that a radio is sent.
fn pages(memory: &Configuration, changed: &Configuration) -> Fixture<Vec<u32>> {
    let replacements = memory.replacements(changed)?;
    let pages = replacements.iter().map(|page| page.page().address());
    Ok(pages.map(Address::as_u32).collect())
}

#[test]
fn every_number_has_its_name() -> TestResult {
    let mut stored = standard(0xFF)?;
    for (address, name) in [
        (0x4_A000, "Asia"),
        (0x4_A000 + 5 * 16, "Oceania"),
        (0x4_A100, "Japan"),
        (0x4_A100 + 149 * 16, "Last country"),
        (0x4_AB00, "JA1 : Kanto"),
        (0x4_AB00 + 299 * 16, "\u{15a}wi\u{119}tokrzyskie"),
        (0x4_A100 + 16, ""),
    ] {
        let name = StoredText::<REPEATER_TEXT_SIZE>::new(name)?;
        stored.put(address, name.as_bytes())?;
    }
    let names = RepeaterNames::read(&stored)?;
    assert_eq!(names.region(RegionIndex::new(0)?).to_string(), "Asia");
    assert_eq!(names.region(RegionIndex::new(5)?).to_string(), "Oceania");
    let country = |index| CountryIndex::new(index).map(|index| names.country(index).to_string());
    assert_eq!(country(0)?, "Japan");
    assert_eq!(country(149)?, "Last country");
    assert_eq!([country(1)?, country(2)?], ["", ""], "NUL and 0xFF");
    let group = |index| GroupIndex::new(index).map(|index| names.group(index).to_string());
    assert_eq!(group(0)?, "JA1 : Kanto");
    assert_eq!(group(299)?, "\u{15a}wi\u{119}tokrzyskie");
    Ok(())
}

#[test]
fn a_place_is_found_by_its_names() -> TestResult {
    let mut names = RepeaterNames::new();
    names.set_region(RegionIndex::new(3)?, StoredText::new("North America")?);
    names.set_country(CountryIndex::new(9)?, StoredText::new("United States")?);
    for index in [150, 151] {
        names.set_group(GroupIndex::new(index)?, StoredText::new("Connecticut")?);
    }
    let found = names.find_region("North America");
    assert_eq!(found, Some(RegionIndex::new(3)?));
    let found = names.find_country("United States");
    assert_eq!(found, Some(CountryIndex::new(9)?));
    let found = names.find_group("Connecticut");
    assert_eq!(found, Some(GroupIndex::new(150)?), "the first one");
    for other in ["", "Connecticu", "CONNECTICUT", "Connecticut and more"] {
        assert_eq!(names.find_group(other), None, "{other:?}");
    }
    Ok(())
}

#[test]
fn a_voice_code_stands_beside_each_country_and_group() -> TestResult {
    let mut stored = standard(0xFF)?;
    for (address, code) in [
        (0x3600, *b"JPN\0"),
        (0x3600 + 4 * 149, *b"ZAF\0"),
        (0x3A00, *b"KH6L"),
        (0x3A00 + 4 * 299, *b"HB\0\0"),
        (0x3A00 + 4 * 7, [0; 4]),
        (0x3A00 + 4 * 8, *b"AB\xFF\xFF"),
        (0x3A00 + 4 * 9, *b"JP\0N"),
        (0x3A00 + 4 * 10, *b"jpn\0"),
    ] {
        stored.put(address, &code)?;
    }
    let names = RepeaterNames::read(&stored)?;
    let country = |index| CountryIndex::new(index).map(|index| names.country_voice(index));
    let codes = [country(0)?, country(149)?, country(1)?];
    assert_eq!(codes.map(|code| code.to_string()), ["JPN", "ZAF", ""]);
    assert!(country(1)?.is_empty(), "0xFF is no code");
    let group = |index| GroupIndex::new(index).map(|index| names.group_voice(index));
    let codes = [group(0)?, group(299)?, group(7)?];
    assert_eq!(codes.map(|code| code.to_string()), ["KH6L", "HB", ""]);
    let codes = [group(8)?, group(9)?, group(10)?];
    assert_eq!(codes.map(|code| code.to_string()), ["AB", "JP", ""]);
    let kept = with(&stored, &names)?;
    assert_eq!(kept, stored, "a code that is none keeps its bytes");
    Ok(())
}

#[test]
fn a_voice_code_has_uppercase_letters_and_digits() -> TestResult {
    for code in ["", "J", "JPN", "KH6L", "1234"] {
        assert_eq!(VoiceCode::new(code)?.as_str(), code);
    }
    assert_eq!(VoiceCode::new("")?, VoiceCode::EMPTY);
    for code in ["jpn", "ABCDE", "A-1", "A 1", "\u{c9}", "AB\0"] {
        let refused = RepeaterListError::InvalidVoiceCode {
            code: code.to_owned(),
        };
        assert_eq!(VoiceCode::new(code), Err(refused));
    }
    Ok(())
}

#[test]
fn a_change_reaches_the_pages_of_its_entries_alone() -> TestResult {
    let before = standard(0xFF)?;
    let mut names = RepeaterNames::read(&before)?;
    assert_eq!(with(&before, &names)?, before, "the same names");
    names.set_region(RegionIndex::new(0)?, StoredText::new("Asia")?);
    names.set_group(GroupIndex::new(299)?, StoredText::new("Last group")?);
    let after = with(&before, &names)?;
    assert_eq!(pages(&before, &after)?, [0x4_A000, 0x4_BD00]);
    assert_eq!(RepeaterNames::read(&after)?, names, "read back");

    names.set_country(CountryIndex::new(0)?, StoredText::new("Japan")?);
    names.set_country_voice(CountryIndex::new(0)?, VoiceCode::new("JPN")?);
    names.set_group_voice(GroupIndex::new(299)?, VoiceCode::new("SMP")?);
    let last = with(&after, &names)?;
    assert_eq!(pages(&after, &last)?, [0x3600, 0x3E00, 0x4_A100]);
    assert_eq!(last.stored(0x3EAC, 4)?, *b"SMP\0");
    Ok(())
}

#[test]
fn a_damaged_name_is_read_up_to_the_damage_and_keeps_its_bytes() -> TestResult {
    let mut stored = standard(0xFF)?;
    stored.put(0x4_AB00, b"Kanto\x07 \0\0\0\0\0\0\0\0")?;
    let mut names = RepeaterNames::read(&stored)?;
    let kanto = GroupIndex::new(0)?;
    assert_eq!(names.group(kanto).to_string(), "Kanto");
    assert_eq!(with(&stored, &names)?, stored);
    names.set_group(kanto, names.group(kanto));
    let mut expected = stored.clone();
    expected.put(0x4_AB00, b"Kanto\0\0\0\0\0\0\0\0\0\0\0")?;
    assert_eq!(with(&stored, &names)?, expected, "a new name is whole");
    Ok(())
}

#[test]
fn names_that_were_not_read_are_neither_read_nor_stored() -> TestResult {
    let names = RepeaterNames::read(&filled(&RepeaterNames::regions(), 0)?)?;
    assert_eq!(names, RepeaterNames::new(), "nothing else is needed");
    let others = RepeaterNames::regions();
    let (last, others) = others.split_last().ok_or("five tables")?;
    let mut most = filled(others, 0x41)?;
    let before = most.clone();
    let missing = NotRead { region: *last };
    assert_eq!(RepeaterNames::read(&most), Err(missing));
    assert_eq!(names.store(&mut most), Err(missing));
    assert_eq!(most, before, "nothing is stored by halves");
    Ok(())
}
