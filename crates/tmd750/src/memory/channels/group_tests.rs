use super::*;
use crate::memory::Configuration;
use crate::memory::configuration::fixture;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A standard configuration of `0x42` with the names that a new radio has:
/// `GRP-0` to `GRP-29`, then `Weather`.
fn default_names() -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = fixture::standard(0x42)?;
    for (address, index) in (0x1_4800..).step_by(16).zip(0..30) {
        memory.put(address, &field(&format!("GRP-{index}"))?)?;
    }
    memory.put(0x1_49E0, &field("Weather")?)?;
    Ok(memory)
}

/// The sixteen bytes that store a name.
fn field(text: &str) -> Result<[u8; 16], Box<dyn std::error::Error>> {
    Ok(ChannelNameText::new(text)?.to_field())
}

#[test]
fn there_are_thirty_groups() -> TestResult {
    let numbers: Vec<u8> = MemoryGroup::all().map(MemoryGroup::index).collect();
    assert_eq!(numbers, (0..30).collect::<Vec<u8>>(), "their numbers");
    assert_eq!(MemoryGroup::new(7)?.to_string(), "group 7", "as text");
    let refused = MemoryGroup::new(30);
    let expected = ValidationError::SettingOutOfRange {
        setting: SettingName::MemoryGroup,
        value: 30,
        max: 29,
    };
    assert_eq!(refused, Err(expected), "there is no group 30");
    Ok(())
}

#[test]
fn every_group_has_its_name() -> TestResult {
    let channels = Channels::read(&default_names()?)?;
    let fifth = channels.group_name(MemoryGroup::new(5)?);
    assert_eq!(fifth.text(), "GRP-5", "group 5");
    let names: Vec<String> = channels
        .group_names()
        .map(|(group, name)| format!("{}={}", group.index(), name.text()))
        .collect();
    let expected: Vec<String> = (0..30)
        .map(|index| format!("{index}=GRP-{index}"))
        .collect();
    assert_eq!(names, expected, "all of them");
    let weather = channels.weather_group_name();
    assert_eq!(weather.text(), "Weather", "the weather channels");
    Ok(())
}

#[test]
fn a_new_name_changes_no_other() -> TestResult {
    let before = default_names()?;
    let mut channels = Channels::read(&before)?;
    for (group, name) in [(3, "Repeaters"), (20, "Simplex 2m"), (29, "GRP-29")] {
        channels.set_group_name(MemoryGroup::new(group)?, &ChannelNameText::new(name)?);
    }
    let mut after = before.clone();
    channels.store(&mut after)?;
    let mut expected = before.clone();
    expected.put(0x1_4830, &field("Repeaters")?)?;
    expected.put(0x1_4940, &field("Simplex 2m")?)?;
    assert!(after == expected, "only the two names change");
    let pages = before.replacements(&after)?;
    let pages: Vec<u32> = pages
        .iter()
        .map(|page| page.page().address().as_u32())
        .collect();
    assert_eq!(pages, [0x1_4800, 0x1_4900], "the pages to write");
    Ok(())
}
