use super::*;
use crate::memory::configuration::fixture;
use crate::protocol::channel::parse_memory_channel;
use crate::types::{
    ChannelTone, ChannelTransmit, CrossTone, DcsCode, DigitalCode, DigitalSquelch, OffsetFrequency,
    PHYSICAL_CHANNEL_COUNT, SelectableMode, ShiftDirection, StepSize, ToneCode, ToneMode,
    TransmitSetting, UrCallsign,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A 223.500 MHz DV record with a scan lockout, as the command `ME` writes it.
const RECORD: &str = "996,0223500000,0001600000,8,8,1,0,0,1,0,0,0,2,20,20,050,0,W1AW/XYZ,2,07,1";

/// The bytes that the radio stores for [`RECORD`].
const STORED_RECORD: [u8; 40] =
    *b"\xE0\x56\x52\x0D\x00\x6A\x18\x00\x88\x18\x22\x14\x14\x32\x0EW1AW/XYZDIRECT\0\0DIRECT\0\0\x07";

fn record() -> Result<CatMemoryChannelRecord, Box<dyn std::error::Error>> {
    let (_address, record) = parse_memory_channel(RECORD)?;
    Ok(record)
}

/// A standard configuration of `0x42` whose memory channels, limits for Program
/// Scan and priority channel are empty as firmware 1.02 has them: the empty
/// code, no lockout, the group that the channel has at first, `0xFF`, the empty
/// record and no name.
fn empty_channels() -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = fixture::standard(0x42)?;
    for slot in 0..=1100_u16 {
        let group = match slot {
            0..=999 => u8::try_from(slot / 100)?,
            1100 => 31,
            _ => 30,
        };
        memory.put(flag_region(slot).start(), &[0xFF, 0x00, group, 0xFF])?;
        memory.put(record_region(slot).start(), &EMPTY_CHANNEL_RECORD)?;
        memory.put(name_region(slot).start(), &[0; 16])?;
    }
    Ok(memory)
}

/// What `change` makes of `before`, and the addresses of the pages to write.
fn changed(
    before: &Configuration,
    change: impl FnOnce(&mut Channels) -> TestResult,
) -> Result<(Configuration, Vec<u32>), Box<dyn std::error::Error>> {
    let mut channels = Channels::read(before)?;
    change(&mut channels)?;
    let mut after = before.clone();
    channels.store(&mut after)?;
    let pages = before.replacements(&after)?;
    let pages = pages.iter().map(|page| page.page().address().as_u32());
    let mut pages: Vec<u32> = pages.collect();
    pages.sort_unstable();
    Ok((after, pages))
}

fn regular(number: u16) -> Result<MemoryChannelAddress, ValidationError> {
    MemoryChannelAddress::regular(number)
}

#[test]
fn a_slot_is_where_firmware_1_02_has_it() -> TestResult {
    for (slot, flags, record, name) in [
        (0, 0x2000, 0x4000, 0x1_0000),
        (998, 0x2F98, 0xE650, 0x1_3E60),
        (999, 0x2F9C, 0xE678, 0x1_3E70),
        (1101, 0x3134, 0xF778, 0x1_44D0),
        (1137, 0x31C4, 0xFD78, 0x1_4710),
    ] {
        assert_eq!(flag_region(slot).start(), flags, "flags of slot {slot}");
        assert_eq!(record_region(slot).start(), record, "record of {slot}");
        assert_eq!(name_region(slot).start(), name, "name of slot {slot}");
    }
    let regions = [
        Region::new(0x2000, 0x2000 + 4 * 1138)?,
        Region::new(0x4000, 0xFD78 + 40)?,
        Region::new(0x1_0000, 0x1_0000 + 16 * 1183)?,
    ];
    assert_eq!(Channels::regions(), regions, "the three tables");
    Ok(())
}

#[test]
fn stored_channels_are_found_and_decoded() -> TestResult {
    let mut memory = empty_channels()?;
    let text = "997,0446000000,0005000000,9,9,0,0,1,0,0,1,0,1,12,15,010,3,W1AW,1,42,0";
    let (_address, cat) = parse_memory_channel(text)?;
    memory.put(flag_region(997).start(), &[0x08, 0x00, 0x09, 0x00])?;
    let stored = StoredChannel::from_cat_record(&cat)?.to_bytes();
    memory.put(record_region(997).start(), &stored)?;
    memory.put(name_region(997).start(), b"Test UHF\0\0\0\0\0\0\0\0")?;
    memory.put(flag_region(1101).start(), &[0xFF, 0x00, 35, 0xFF])?;

    let channels = Channels::read(&memory)?;
    let programmed: Vec<_> = channels.programmed().collect::<Result<_, _>>()?;
    let [entry] = programmed.as_slice() else {
        return Err(format!("one channel is stored: {programmed:?}").into());
    };
    assert_eq!(entry.channel().index(), 997, "its slot");
    assert_eq!(entry.name().text(), "Test UHF", "its name");
    assert_eq!(entry.flag().group(), 9, "its group");
    let record = entry.record().ok_or("the channel is stored")?;
    assert_eq!(record.cat_record()?, cat.channel, "its record");
    assert_eq!(
        entry.to_string(),
        "997: 446.000000 MHz FM \"Test UHF\"",
        "as text"
    );
    assert_eq!(
        channels.entry(regular(997)?)?,
        *entry,
        "the same by address"
    );
    let empty = channels.entry(regular(0)?)?;
    assert_eq!(empty.record(), None, "channel 000 is empty");
    assert_eq!(
        channels.entries().count(),
        usize::from(PHYSICAL_CHANNEL_COUNT),
        "stored and empty ones"
    );
    assert_eq!(format!("{channels:?}"), "Channels { stored: 37, .. }");
    Ok(())
}

#[test]
fn a_channel_that_cannot_be_decoded_does_not_hide_the_others() -> TestResult {
    let mut memory = empty_channels()?;
    memory.put(flag_region(1101).start(), &[0xFF, 0x00, 35, 0xFF])?;
    memory.put(flag_region(5).start(), &[0x05])?;
    let mut channels = Channels::read(&memory)?;
    channels.set(regular(6)?, &record()?)?;
    let programmed: Vec<_> = channels.programmed().collect();
    let [broken, stored] = programmed.as_slice() else {
        return Err(format!("two channels are stored: {programmed:?}").into());
    };
    let Err(error) = broken else {
        return Err(format!("the empty record is no channel: {broken:?}").into());
    };
    assert_eq!(
        error.to_string(),
        "channel 005: frequency 4294967295 Hz is outside 108-524 MHz",
        "the error names the channel"
    );
    assert!(stored.is_ok(), "the next one: {stored:?}");
    Ok(())
}

#[test]
fn channels_that_were_not_read_are_an_error() -> TestResult {
    let [flags, records, names] = <[Region; 3]>::try_from(Channels::regions())
        .map_err(|regions| format!("three tables, not {regions:?}"))?;
    let empty = Channels::read(&empty_channels()?)?;
    for (missing, others) in [
        (flags, [records, names]),
        (records, [flags, names]),
        (names, [flags, records]),
    ] {
        let mut memory = fixture::filled(&others, 0)?;
        let before = memory.clone();
        let expected = Err(ChannelsError::NotRead(NotRead { region: missing }));
        assert_eq!(
            Channels::read(&memory),
            expected,
            "read without {missing:?}"
        );
        assert_eq!(
            empty.store(&mut memory),
            expected.map(|_: Channels| ()),
            "stored without {missing:?}"
        );
        assert_eq!(memory, before, "nothing was stored");
    }
    Ok(())
}

#[test]
fn a_store_replaces_the_tables_and_nothing_else() -> TestResult {
    let mut source = fixture::whole(0)?;
    let bytes = source.bytes_mut(Region::new(0, 0x2_0000)?)?;
    for (place, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::try_from(place * 7 % 251)?;
    }
    let mut memory = fixture::whole(0xFF)?;
    Channels::read(&source)?.store(&mut memory)?;
    let mut expected = fixture::whole(0xFF)?;
    for slot in 0..1138 {
        for place in [flag_region(slot), record_region(slot)] {
            expected.put(place.start(), source.bytes(place)?)?;
        }
    }
    for slot in 0..1183 {
        let place = name_region(slot);
        expected.put(place.start(), source.bytes(place)?)?;
    }
    assert!(memory == expected, "a byte outside the slots was changed");
    Ok(())
}

#[test]
fn a_stored_channel_has_the_code_lockout_and_record_that_me_stores() -> TestResult {
    let mut before = empty_channels()?;
    before.put(0x2F78 + 2, &[12])?;
    before.put(0x1_3DE0, b"Simplex\0\0\0\0\0\0\0\0\0")?;
    let (after, pages) = changed(&before, |channels| {
        channels.set(regular(990)?, &record()?)?;
        Ok(())
    })?;
    let mut expected = before;
    expected.put(0x2F78, &[0x02, 0x01])?;
    expected.put(0xE500, &STORED_RECORD)?;
    assert!(after == expected, "the group and the name stay");
    assert_eq!(pages, [0x2F00, 0xE500], "the pages to write");
    Ok(())
}

#[test]
fn an_edit_preserves_the_route_repeaters_and_unknown_bits() -> TestResult {
    let mut before = empty_channels()?;
    let address = regular(996)?;
    let start = record_region(996).start();
    before.put(flag_region(996).start(), &[2, 1, 9, 0xAB])?;
    before.put(start, &STORED_RECORD)?;
    before.put(start + 9, &[0x1B])?;
    before.put(start + 14, &[0x06])?;
    before.put(start + 23, b"W1AW   BW1AW   G")?;
    let (after, pages) = changed(&before, |channels| {
        let edit = ChannelEdit {
            ur_call: Some(UrCallsign::new("CQCQCQ")?),
            digital_squelch: Some(DigitalSquelch::Code),
            digital_code: Some(DigitalCode::new(42)?),
            ..ChannelEdit::default()
        };
        channels.edit(address, &edit)?;
        Ok(())
    })?;
    let mut expected = before;
    expected.put(start + 14, b"\x05CQCQCQ\0\0")?;
    expected.put(start + 39, &[42])?;
    assert!(after == expected, "only URCALL, squelch and code changed");
    assert_eq!(pages, [0xE600]);
    Ok(())
}

#[test]
fn an_edit_can_program_a_repeater_and_change_it_to_a_split() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let address = regular(40)?;
    let offset = OffsetFrequency::new(600_000)?;
    let tone = ToneCode::from_decihertz(885).ok_or("88.5 Hz")?;
    let dcs = DcsCode::from_code(23).ok_or("D023")?;
    let edit = ChannelEdit {
        source: Some(record()?),
        frequency: Some(Frequency::from_mhz_str("146.940")?),
        transmit: Some(ChannelTransmit::Minus(offset)),
        mode: Some(SelectableMode::Fm),
        tone: Some(ChannelTone::ToneDcs(tone, dcs)),
        scan_lockout: Some(false),
        name: Some(ChannelNameEdit::Set(ChannelNameText::new("Club")?)),
        group: Some(MemoryGroup::new(29)?),
        ..ChannelEdit::default()
    };
    channels.edit(address, &edit)?;
    let entry = channels.entry(address)?;
    let stored = entry.record().ok_or("empty")?;
    assert_eq!(entry.name().text(), "Club");
    assert_eq!(entry.flag().group(), 29);
    assert!(!entry.flag().scan_lockout(), "scan the channel");
    assert_eq!(
        entry.flag().band(),
        Some(BandCode::for_frequency(stored.receive_frequency))
    );
    assert_eq!(stored.mode.mode(), OperatingMode::Fm);
    assert!(!stored.mode_flag, "FM");
    assert_eq!(stored.shift, ShiftDirection::Minus);
    assert_eq!(stored.transmit, TransmitSetting::Offset(offset));
    assert_eq!(stored.tone_mode, ToneMode::CrossTone);
    assert_eq!(stored.cross_tone.combination(), Some(CrossTone::ToneDcs));
    assert_eq!((stored.tone_code, stored.dcs_code), (tone, dcs));

    let transmit = Frequency::from_mhz_str("446.100")?;
    channels.edit(
        address,
        &ChannelEdit {
            transmit: Some(ChannelTransmit::Split(transmit)),
            transmit_step: Some(StepSize::Hz12500),
            tone: Some(ChannelTone::Off),
            name: Some(ChannelNameEdit::Clear),
            ..ChannelEdit::default()
        },
    )?;
    let entry = channels.entry(address)?;
    let stored = entry.record().ok_or("empty")?;
    assert_eq!(stored.shift, ShiftDirection::Simplex);
    assert_eq!(stored.transmit, TransmitSetting::Split(transmit));
    assert_eq!(stored.transmit_step, StepSize::Hz12500);
    assert_eq!(stored.tone_mode, ToneMode::Off);
    assert_eq!(stored.tone_code, tone, "the inactive code stays");
    assert_eq!(entry.name().text(), "");
    assert_eq!(entry.flag().group(), 29);
    Ok(())
}

#[test]
fn refused_channel_edits_change_nothing() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let before = channels.clone();
    let address = regular(40)?;
    let mut edit = ChannelEdit {
        group: Some(MemoryGroup::new(1)?),
        name: Some(ChannelNameEdit::Set(ChannelNameText::new("Club")?)),
        ..ChannelEdit::default()
    };
    assert!(
        matches!(
            channels.edit(address, &edit),
            Err(ChannelsError::Empty { .. })
        ),
        "no record"
    );
    edit.source = Some(record()?);
    assert!(
        matches!(
            channels.edit(MemoryChannelAddress::Priority, &edit),
            Err(ChannelsError::GroupFixed { .. })
        ),
        "fixed group"
    );
    edit.frequency = Some(Frequency::new(Frequency::MAX_HZ)?);
    edit.transmit = Some(ChannelTransmit::Plus(OffsetFrequency::new(1)?));
    assert!(
        matches!(
            channels.edit(address, &edit),
            Err(ChannelsError::Channel {
                source: ValidationError::FrequencyOutOfRange { .. },
                ..
            })
        ),
        "above the last frequency"
    );
    assert_eq!(channels, before);
    Ok(())
}

#[test]
fn the_priority_channel_is_stored_like_the_others() -> TestResult {
    let before = empty_channels()?;
    let (after, pages) = changed(&before, |channels| {
        channels.set(MemoryChannelAddress::Priority, &record()?)?;
        Ok(())
    })?;
    let mut expected = before;
    expected.put(0x3130, &[0x02, 0x01])?;
    expected.put(0xF750, &STORED_RECORD)?;
    assert!(after == expected, "only its flags and its record change");
    assert_eq!(pages, [0x3100, 0xF700], "the pages to write");
    Ok(())
}

#[test]
fn a_cleared_channel_is_what_me_leaves() -> TestResult {
    let empty = empty_channels()?;
    let mut before = empty.clone();
    before.put(0x2F8C, &[0x02, 0x01, 0x09, 0x00])?;
    before.put(0xE5C8, &STORED_RECORD)?;
    before.put(0x1_3E30, b"Repeater\0\0\0\0\0\0\0\0")?;
    let clear = |channels: &mut Channels| {
        channels.clear(regular(995)?);
        Ok(())
    };
    let (after, pages) = changed(&before, clear)?;
    let mut expected = before;
    expected.put(0x2F8C, &[0xFF, 0x00])?;
    expected.put(0xE5C8, &EMPTY_CHANNEL_RECORD)?;
    expected.put(0x1_3E30, &[0; 16])?;
    assert!(after == expected, "the group and the last flag stay");
    assert_eq!(pages, [0x2F00, 0xE500, 0x1_3E00], "the pages to write");

    let (_after, pages) = changed(&empty, clear)?;
    assert_eq!(pages, [0; 0], "an empty channel stays as it is");
    Ok(())
}

#[test]
fn a_mode_that_a_record_has_no_room_for_is_refused() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let before = channels.clone();
    let mut record = record()?;
    record.channel.mode = OperatingMode::from(16);
    let refused = channels.set(regular(990)?, &record);
    assert!(
        matches!(
            refused,
            Err(ChannelsError::Channel {
                channel,
                source: ValidationError::PackedValueOutOfRange { .. },
            }) if channel.index() == 990
        ),
        "{refused:?}"
    );
    assert_eq!(channels, before, "the channels stay as they were");
    Ok(())
}

#[test]
fn names_are_set_and_removed() -> TestResult {
    let mut before = empty_channels()?;
    before.put(0x1_00F0, b"Old\0\0\0\0\0\0\0\0\0\0\0\0\0")?;
    before.put(0x1_0110, b"Kept\0\0\0\0\0\0\0\0\0\0\0\0")?;
    before.put(0x1_3E70, b"Repeater 1\0\0\0\0\0\0")?;
    let (first, second) = (
        ChannelNameText::new("Repeater 1")?,
        ChannelNameText::new("Simplex")?,
    );
    let (kept, aprs) = (ChannelNameText::new("Kept")?, ChannelNameText::new("APRS")?);
    let (after, pages) = changed(&before, |channels| {
        channels.set_name(regular(0)?, &first);
        channels.set_name(regular(15)?, &second);
        channels.set_name(regular(17)?, &kept);
        channels.clear_name(regular(18)?);
        channels.clear_name(regular(999)?);
        channels.set_name(PhysicalChannel::APRS, &aprs);
        Ok(())
    })?;
    let mut expected = before;
    expected.put(0x1_0000, b"Repeater 1\0\0\0\0\0\0")?;
    expected.put(0x1_00F0, b"Simplex\0\0\0\0\0\0\0\0\0")?;
    expected.put(0x1_3E70, &[0; 16])?;
    expected.put(0x1_44D0, b"APRS\0\0\0\0\0\0\0\0\0\0\0\0")?;
    assert!(after == expected, "the other names stay");
    assert_eq!(
        pages,
        [0x1_0000, 0x1_3E00, 0x1_4400],
        "a name that stays needs no page"
    );
    Ok(())
}

#[test]
fn stored_channels_move_to_another_group() -> TestResult {
    let mut before = empty_channels()?;
    before.put(0x2014, &[0x05, 0x00, 0x00, 0x00])?;
    before.put(0x2F8C, &[0x08, 0x00, 0x09, 0x00])?;
    let (after, pages) = changed(&before, |channels| {
        channels.set_group(regular(5)?, MemoryGroup::new(12)?)?;
        channels.set_group(regular(995)?, MemoryGroup::new(29)?)?;
        Ok(())
    })?;
    let mut expected = before.clone();
    expected.put(0x2016, &[12])?;
    expected.put(0x2F8E, &[29])?;
    assert!(after == expected, "only the groups change");
    assert_eq!(pages, [0x2000, 0x2F00], "the pages to write");

    let (_after, pages) = changed(&before, |channels| {
        channels.set_group(regular(995)?, MemoryGroup::new(9)?)?;
        Ok(())
    })?;
    assert_eq!(pages, [0; 0], "channel 995 is in group 9 already");
    Ok(())
}

#[test]
fn only_stored_memory_channels_have_a_group_to_change() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let group = MemoryGroup::new(3)?;
    for channel in [
        PhysicalChannel::from(MemoryChannelAddress::program_scan_lower(0)?),
        PhysicalChannel::PRIORITY,
        PhysicalChannel::APRS,
    ] {
        let refused = channels.set_group(channel, group);
        assert_eq!(
            refused,
            Err(ChannelsError::GroupFixed { channel }),
            "{channel} has a group of its own"
        );
    }
    let channel = PhysicalChannel::new(7)?;
    let refused = channels.set_group(channel, group);
    assert_eq!(refused, Err(ChannelsError::Empty { channel }), "empty");
    channels.set(regular(7)?, &record()?)?;
    channels.set_group(channel, group)?;
    assert_eq!(channels.entry(channel)?.flag().group(), 3, "once stored");
    Ok(())
}

#[test]
fn the_later_of_two_changes_counts() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let address = regular(40)?;
    channels.set(address, &record()?)?;
    channels.set_name(address, &ChannelNameText::new("One")?);
    channels.set_name(address, &ChannelNameText::new("Two")?);
    assert_eq!(channels.entry(address)?.name().text(), "Two", "the name");
    channels.clear(address);
    let entry = channels.entry(address)?;
    assert_eq!(entry.record(), None, "stored and cleared");
    assert_eq!(entry.name().text(), "", "without a name");
    Ok(())
}
