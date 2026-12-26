use super::*;
use crate::PageReplacement;
use crate::memory::configuration::fixture::{filled, standard};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A standard backup of `0x42` whose memories are all zero, as a radio without
/// stored channels holds them.
fn empty_memories() -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = standard(0x42)?;
    memory.put(0x40, &[0; 0xA0])?;
    memory.put(0x100, &[0; 0xA0])?;
    memory.put(0x200, &[0; 0xA0])?;
    Ok(memory)
}

fn channel(index: u8) -> Result<DtmfChannel, DtmfMemoryError> {
    DtmfChannel::new(index)
}

/// The channels that `memory` holds, stored in it again after `change`.
fn changed(
    memory: &Configuration,
    change: impl FnOnce(&mut DtmfMemories),
) -> Result<Configuration, DtmfMemoryError> {
    let mut memories = DtmfMemories::read(memory)?;
    change(&mut memories);
    let mut after = memory.clone();
    memories.store(&mut after)?;
    Ok(after)
}

/// The pages that a radio is sent to hold `after`: address and length.
fn pages(
    before: &Configuration,
    after: &Configuration,
) -> Result<Vec<(u32, usize)>, Box<dyn std::error::Error>> {
    let replacements = before.replacements(after)?;
    let pages = replacements.iter().map(PageReplacement::page);
    Ok(pages
        .map(|page| (page.address().as_u32(), page.len()))
        .collect())
}

#[test]
fn the_memories_sit_at_the_programs_addresses() -> TestResult {
    let before = empty_memories()?;
    let [first, last] = [channel(0)?, channel(9)?];
    let long = DtmfMemoryEntry::new("Sixteen bytes!!!", "0123456789ABCD*#")?;
    let short = EchoLinkMemoryEntry::new("Eight by", "12345678")?;
    for (channel, code, name) in [(first, 0x40, 0x100), (last, 0xD0, 0x190)] {
        let mut expected = before.clone();
        expected.put(code, b"0123456789ABCD*#")?;
        expected.put(name, b"Sixteen bytes!!!")?;
        let after = changed(&before, |memories| memories.set_dtmf(channel, long))?;
        assert_eq!(after, expected, "DTMF {channel}");
    }
    for (channel, code, name) in [(first, 0x200, 0x250), (last, 0x248, 0x298)] {
        let mut expected = before.clone();
        expected.put(code, b"12345678")?;
        expected.put(name, b"Eight by")?;
        let after = changed(&before, |memories| memories.set_echolink(channel, short))?;
        assert_eq!(after, expected, "EchoLink {channel}");
    }
    assert_eq!(
        DtmfMemoryKind::ALL.map(|kind| kind.to_string()),
        ["DTMF memory", "EchoLink memory"]
    );
    Ok(())
}

#[test]
fn memories_that_were_not_read_are_neither_read_nor_stored() -> TestResult {
    let regions = DtmfMemories::regions();
    let mut most = filled(regions.get(..3).ok_or("four regions")?, 0)?;
    let before = most.clone();
    let refused = Err(DtmfMemoryError::NotRead(NotRead {
        region: DtmfMemoryKind::EchoLink.names(),
    }));
    assert_eq!(DtmfMemories::read(&most).map(drop), refused);
    let mut memories = DtmfMemories::default();
    memories.set_dtmf(channel(0)?, DtmfMemoryEntry::new("Home", "1")?);
    assert_eq!(memories.store(&mut most), refused);
    assert_eq!(most, before, "nothing is stored by halves");
    memories.store(&mut filled(&regions, 0)?)?;
    Ok(())
}

#[test]
fn channels_are_ch0_to_ch9() -> TestResult {
    let indexes: Vec<u8> = DtmfChannel::ALL
        .into_iter()
        .map(DtmfChannel::index)
        .collect();
    assert_eq!(indexes, (0..10).collect::<Vec<u8>>());
    assert_eq!(channel(9)?.to_string(), "CH9");
    assert_eq!(
        DtmfChannel::new(10),
        Err(DtmfMemoryError::ChannelOutOfRange { channel: 10 })
    );
    Ok(())
}

#[test]
fn an_entry_round_trips_through_its_stored_form() -> TestResult {
    let entry = DtmfMemoryEntry::new("Home", "*12 3#")?;
    assert_eq!(entry.name_bytes(), b"Home\0\0\0\0\0\0\0\0\0\0\0\0");
    assert_eq!(entry.code_bytes(), b"*12 3#\0\0\0\0\0\0\0\0\0\0");
    assert_eq!(
        DtmfMemoryEntry::from_bytes(*entry.name_bytes(), *entry.code_bytes())?,
        Some(entry)
    );
    assert_eq!([entry.name(), entry.code()], ["Home", "*12 3#"]);
    assert_eq!(entry.to_string(), "\"*12 3#\" \"Home\"");
    let full = DtmfMemoryEntry::new("Sixteen bytes!!!", "0123456789ABCD*#")?;
    assert_eq!(
        DtmfMemoryEntry::from_bytes(*full.name_bytes(), *full.code_bytes())?,
        Some(full)
    );
    let node = EchoLinkMemoryEntry::new("W1AW-L", "12345678")?;
    assert_eq!(node.code_bytes(), b"12345678");
    Ok(())
}

#[test]
fn a_channel_needs_a_name_or_a_code() -> TestResult {
    assert_eq!(DtmfMemoryEntry::new("", ""), Err(DtmfMemoryError::Empty));
    let unnamed = DtmfMemoryEntry::new("", "911")?;
    assert_eq!([unnamed.name(), unnamed.code()], ["", "911"]);
    assert_eq!(
        DtmfMemoryEntry::from_bytes([0; 16], *unnamed.code_bytes())?,
        Some(unnamed)
    );
    let codeless = EchoLinkMemoryEntry::new("NET", "")?;
    assert_eq!(
        EchoLinkMemoryEntry::from_bytes(*codeless.name_bytes(), [0; 8])?,
        Some(codeless)
    );
    assert_eq!(DtmfMemoryEntry::from_bytes([0; 16], [0; 16])?, None);
    Ok(())
}

#[test]
fn new_takes_dtmf_digits_and_printable_names_that_fit() {
    for code in ["12a", "E", "1-2", "123456789", "\u{7F}"] {
        assert_eq!(
            EchoLinkMemoryEntry::new("X", code),
            Err(DtmfMemoryError::InvalidCode {
                code: code.to_owned(),
                capacity: 8
            })
        );
    }
    for name in ["Nine byte", "Ünï", "tab\there"] {
        assert_eq!(
            EchoLinkMemoryEntry::new(name, "1"),
            Err(DtmfMemoryError::InvalidName {
                name: name.to_owned(),
                capacity: 8
            })
        );
    }
    assert!(DtmfMemoryEntry::new("Nine byte", "123456789").is_ok());
    assert!(DtmfMemoryEntry::new("~ Lower case ok", "#").is_ok());
}

#[test]
fn stored_fields_must_be_zero_filled_text_of_their_character_set() -> TestResult {
    let named = DtmfMemoryEntry::new("AB", "12")?;
    let mut gap = *named.name_bytes();
    gap[3] = b'C';
    let mut lowercase = *named.code_bytes();
    lowercase[0] = b'a';
    let mut control = *named.name_bytes();
    control[1] = 0x07;
    for (name, code) in [
        (gap, *named.code_bytes()),
        (*named.name_bytes(), lowercase),
        (control, *named.code_bytes()),
        ([0xFF; 16], [0; 16]),
        ([0; 16], [0xFF; 16]),
    ] {
        assert!(
            matches!(
                DtmfMemoryEntry::from_bytes(name, code),
                Err(DtmfMemoryError::Malformed { .. })
            ),
            "{name:02X?} {code:02X?}"
        );
    }
    Ok(())
}

#[test]
fn read_places_each_stored_channel_and_an_edit_rewrites_only_its_fields() -> TestResult {
    let mut before = empty_memories()?;
    before.put(0x70, b"5551212")?;
    before.put(0x130, b"Office")?;
    before.put(0x248, b"9999")?;
    before.put(0x298, b"TEST")?;
    let memories = DtmfMemories::read(&before)?;
    assert_eq!(
        memories.dtmf(channel(3)?),
        Some(&DtmfMemoryEntry::new("Office", "5551212")?)
    );
    assert_eq!(
        memories.echolink(channel(9)?),
        Some(&EchoLinkMemoryEntry::new("TEST", "9999")?)
    );
    let unused = DtmfChannel::ALL
        .iter()
        .filter(|&&slot| memories.dtmf(slot).is_none() && memories.echolink(slot).is_none())
        .count();
    assert_eq!(unused, 8);
    assert_eq!(changed(&before, |_| {})?, before);

    let node = EchoLinkMemoryEntry::new("K", "7")?;
    let first = channel(0)?;
    let after = changed(&before, |memories| memories.set_echolink(first, node))?;
    let mut expected = before.clone();
    expected.put(0x200, b"7")?;
    expected.put(0x250, b"K")?;
    assert_eq!(after, expected);
    assert_eq!(pages(&before, &after)?, [(0x200, 256)]);

    let entry = DtmfMemoryEntry::new("Z", "0")?;
    let last = channel(9)?;
    let after = changed(&before, |memories| memories.set_dtmf(last, entry))?;
    let mut expected = before.clone();
    expected.put(0xD0, b"0")?;
    expected.put(0x190, b"Z")?;
    assert_eq!(after, expected);
    assert_eq!(pages(&before, &after)?, [(0x38, 200), (0x100, 160)]);

    let office = channel(3)?;
    let after = changed(&before, |memories| {
        memories.clear(DtmfMemoryKind::Dtmf, office);
        memories.clear(DtmfMemoryKind::EchoLink, last);
    })?;
    assert_eq!(after, empty_memories()?, "a cleared channel is all zero");
    Ok(())
}

#[test]
fn a_malformed_stored_channel_names_its_memory_and_channel() -> TestResult {
    let mut memory = empty_memories()?;
    memory.put(0x220, b"12x")?;
    let read = DtmfMemories::read(&memory);
    assert!(
        matches!(
            read,
            Err(DtmfMemoryError::Entry {
                kind: DtmfMemoryKind::EchoLink,
                channel: DtmfChannel(4),
                ..
            })
        ),
        "{read:?}"
    );
    Ok(())
}
