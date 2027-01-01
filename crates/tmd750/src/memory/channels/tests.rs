use proptest::option;
use proptest::prelude::*;

use super::*;
use crate::memory::configuration::fixture;
use crate::memory::repeater_list::RepeaterListKind;
use crate::protocol::channel::parse_memory_channel;
use crate::types::{
    ChannelRepeater, ChannelTone, ChannelTransmit, CrossTone, DcsCode, DigitalCode, DigitalSquelch,
    OffsetFrequency, PHYSICAL_CHANNEL_COUNT, RepeaterRoute, SelectableMode, ShiftDirection,
    StepSize, StoredCallsign, StoredTone, ToneCode, ToneMode, TransmitSetting, Tuning, UrCallsign,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A 223.500 MHz DV record with a scan lockout, as the command `ME` writes it.
const RECORD: &str = "996,0223500000,0001600000,8,8,1,0,0,1,0,0,0,2,20,20,050,0,W1AW/XYZ,2,07,1";

/// The bytes that the radio stores for [`RECORD`].
const STORED_RECORD: [u8; 40] =
    *b"\xE0\x56\x52\x0D\x00\x6A\x18\x00\x88\x18\x22\x14\x14\x32\x0EW1AW/XYZDIRECT\0\0DIRECT\0\0\x07";

/// The bytes of a DV channel that uses the repeater W1AW B and its gateway,
/// with a transmit frequency of its own, reverse and unknown bits. `ME` cannot
/// store it.
const REPEATER_RECORD: [u8; 40] =
    *b"\xE0\x56\x52\x0D\x60\xE3\x5F\x0D\x88\x1B\x2C\x14\x14\x32\x06W1AW/XYZW1AW   BW1AW   G\x07";

fn record() -> Result<CatMemoryChannelRecord, Box<dyn std::error::Error>> {
    let (_address, record) = parse_memory_channel(RECORD)?;
    Ok(record)
}

/// [`RECORD`] without its lockout.
fn unlocked() -> Result<CatMemoryChannelRecord, Box<dyn std::error::Error>> {
    let mut record = record()?;
    record.scan_lockout = false;
    Ok(record)
}

/// [`RECORD`] as the radio stores it.
fn stored() -> Result<StoredChannel, Box<dyn std::error::Error>> {
    Ok(StoredChannel::from_cat_record(&record()?)?)
}

/// The channels without groups and lockouts: two limits for Program Scan and
/// the priority channel.
fn without_lockout() -> Result<[MemoryChannelAddress; 3], ValidationError> {
    Ok([
        MemoryChannelAddress::program_scan_lower(0)?,
        MemoryChannelAddress::program_scan_upper(49)?,
        MemoryChannelAddress::Priority,
    ])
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
    channels.set(regular(6)?, record()?)?;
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
        channels.set(regular(990)?, record()?)?;
        Ok(())
    })?;
    let mut expected = before;
    expected.put(0x2F78, &[0x02, 0x01])?;
    expected.put(0xE500, &STORED_RECORD)?;
    assert!(after == expected, "the group and the name stay");
    assert_eq!(pages, [0x2F00, 0xE500], "the pages to write");
    Ok(())
}

/// It is on in an empty channel. FM turns it off, and narrow FM on.
#[test]
fn dv_and_am_leave_the_bit_for_narrow_fm_as_it_was_in_the_channel() -> TestResult {
    use OperatingMode::{Am, Dv, Fm, Nfm};

    let mut channels = Channels::read(&empty_channels()?)?;
    let address = regular(40)?;
    let mut record = record()?;
    for (before, after, is_on) in [
        (None, Fm, false),
        (None, Nfm, true),
        (None, Dv, true),
        (None, Am, true),
        (Some(Fm), Nfm, true),
        (Some(Fm), Dv, false),
        (Some(Fm), Am, false),
        (Some(Nfm), Fm, false),
        (Some(Nfm), Dv, true),
        (Some(Nfm), Am, true),
    ] {
        channels.clear(address);
        for mode in before.into_iter().chain([after]) {
            record.channel.mode = mode;
            channels.set(address, record.clone())?;
        }
        let entry = channels.entry(address)?;
        let stored = entry.record().ok_or("the channel is stored")?;
        assert_eq!(stored.narrow_fm, is_on, "{after} over {before:?}");
    }
    Ok(())
}

#[test]
fn an_edit_preserves_the_route_repeaters_and_unknown_bits() -> TestResult {
    let mut before = empty_channels()?;
    let address = regular(996)?;
    let start = record_region(996).start();
    // The code for 223.5 MHz is 2.
    before.put(flag_region(996).start(), &[0x42, 1, 9, 0xAB])?;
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

    let (after, _pages) = changed(&after, |channels| {
        let edit = ChannelEdit {
            frequency: Some(Frequency::from_mhz_str("223.5")?),
            ..ChannelEdit::default()
        };
        channels.edit(address, &edit)?;
        Ok(())
    })?;
    expected.put(flag_region(996).start(), &[2])?;
    assert!(after == expected, "a frequency brings its code");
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
        source: Some(stored()?),
        frequency: Some(Frequency::from_mhz_str("146.940")?),
        transmit: Some(ChannelTransmit::Minus(offset)),
        mode: Some(OperatingMode::Fm),
        tone: Some(ChannelTone::ToneDcs(tone, dcs)),
        name: Some("Club".parse()?),
        group: Some(MemoryGroup::new(29)?),
        ..ChannelEdit::default()
    };
    channels.edit(address, &edit)?;
    let entry = channels.entry(address)?;
    let stored = entry.record().ok_or("empty")?;
    assert_eq!(entry.name().text(), "Club", "the name");
    assert_eq!(entry.flag().group(), 29, "the group");
    assert!(!entry.flag().scan_lockout(), "scan the channel");
    assert_eq!(
        entry.flag().band(),
        Some(BandCode::for_frequency(stored.receive_frequency)),
        "the code of the new frequency"
    );
    assert_eq!(stored.mode.mode(), OperatingMode::Fm, "the mode");
    assert!(!stored.narrow_fm, "FM");
    assert_eq!(stored.shift(), ShiftDirection::Minus, "the shift");
    assert_eq!(stored.transmit(), TransmitSetting::Offset(offset), "offset");
    assert_eq!(stored.tone_mode, ToneMode::CrossTone, "the signaling");
    assert_eq!(
        stored.cross_tone.combination(),
        Some(CrossTone::ToneDcs),
        "the combination"
    );
    assert_eq!(
        (stored.tone, stored.dcs_code),
        (tone.into(), dcs),
        "the codes"
    );

    let transmit = Frequency::from_mhz_str("446.100")?;
    channels.edit(
        address,
        &ChannelEdit {
            transmit: Some(ChannelTransmit::Split(transmit)),
            transmit_step: Some(StepSize::Hz12500),
            tone: Some(ChannelTone::Off),
            name: Some(ChannelName::EMPTY),
            ..ChannelEdit::default()
        },
    )?;
    let entry = channels.entry(address)?;
    let stored = entry.record().ok_or("empty")?;
    assert_eq!(stored.shift(), ShiftDirection::Simplex, "no shift");
    assert_eq!(stored.transmit(), TransmitSetting::Split(transmit), "split");
    assert_eq!(stored.transmit_step, StepSize::Hz12500, "the step");
    assert_eq!(stored.tone_mode, ToneMode::Off, "no signaling");
    assert_eq!(stored.tone, tone.into(), "the inactive code stays");
    assert_eq!(entry.name().text(), "", "no name");
    assert_eq!(entry.flag().group(), 29, "the group stays");
    Ok(())
}

/// It becomes the channel that [`Channels::set`] stores for the same frequency
/// and mode, with everything else that the edit names.
#[test]
fn an_edit_with_a_frequency_fills_an_empty_channel() -> TestResult {
    let frequency = Frequency::from_mhz_str("146.940")?;
    let offset = OffsetFrequency::from_mhz_str("0.6")?;
    let tone = ToneCode::from_hz_str("100.0")?;
    let address = regular(40)?;
    let empty = Channels::read(&empty_channels()?)?;
    for (mode, selected) in [
        (None, SelectableMode::Fm),
        (Some(OperatingMode::Nfm), SelectableMode::Nfm),
        (Some(OperatingMode::Dv), SelectableMode::Dv),
        (Some(OperatingMode::Am), SelectableMode::Am),
    ] {
        let mut expected = empty.clone();
        expected.set(address, Tuning::new(frequency, selected))?;
        let mut edited = empty.clone();
        let edit = ChannelEdit {
            frequency: Some(frequency),
            mode,
            ..ChannelEdit::default()
        };
        edited.edit(address, &edit)?;
        assert_eq!(edited, expected, "{mode:?} and nothing else");

        expected.set(
            address,
            Tuning::new(frequency, selected)
                .transmit(ChannelTransmit::Minus(offset))
                .tone(ChannelTone::Tone(tone)),
        )?;
        expected.set_name(address, "Club".parse()?);
        expected.set_group(address, MemoryGroup::new(12)?)?;
        let mut edited = empty.clone();
        let edit = ChannelEdit {
            transmit: Some(ChannelTransmit::Minus(offset)),
            tone: Some(ChannelTone::Tone(tone)),
            name: Some("Club".parse()?),
            group: Some(MemoryGroup::new(12)?),
            ..edit
        };
        edited.edit(address, &edit)?;
        assert_eq!(edited, expected, "{mode:?} with the rest");
    }

    let mut channels = empty;
    let refused = channels.edit(address, &ChannelEdit::default());
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err("channel 040 is empty; store a frequency in it first".to_owned()),
        "an edit without a frequency"
    );
    Ok(())
}

/// The bit for narrow FM, which is on in the source, is off in a channel in DR
/// mode.
#[test]
fn an_edit_stores_a_dstar_channel_with_its_repeater() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let address = regular(41)?;
    let (repeater, gateway) = (
        StoredCallsign::new("W1AW   B")?,
        StoredCallsign::new("W1AW   G")?,
    );
    let other = StoredCallsign::new("W1AW   C")?;
    let direct = StoredCallsign::DIRECT;
    let list = StoredTone::List(RepeaterListKind::Repeater);
    for (mode, choice, rpt1, rpt2, route) in [
        (
            OperatingMode::Dv,
            ChannelRepeater::Gateway { repeater, gateway },
            repeater,
            gateway,
            RepeaterRoute::InterZone,
        ),
        (
            OperatingMode::Dv,
            ChannelRepeater::Repeater(repeater),
            repeater,
            repeater,
            RepeaterRoute::Repeater,
        ),
        (
            OperatingMode::Dr,
            ChannelRepeater::IntraZone { repeater, other },
            repeater,
            other,
            RepeaterRoute::IntraZone,
        ),
        (
            OperatingMode::Dv,
            ChannelRepeater::Direct,
            direct,
            direct,
            RepeaterRoute::DirectInput,
        ),
    ] {
        let edit = ChannelEdit {
            source: Some(StoredChannel {
                tone: list,
                ..stored()?
            }),
            mode: Some(mode),
            repeater: Some(choice),
            ..ChannelEdit::default()
        };
        channels.edit(address, &edit)?;
        let entry = channels.entry(address)?;
        let record = entry.record().ok_or("empty")?;
        assert_eq!(record.mode.mode(), mode, "{choice:?}: the mode");
        assert_eq!(
            record.narrow_fm,
            mode == OperatingMode::Dv,
            "{choice:?}: the bit for narrow FM"
        );
        assert_eq!(
            (record.rpt1, record.rpt2, record.route),
            (rpt1, rpt2, route),
            "{choice:?}: the repeaters"
        );
        assert_eq!(
            record.tone.list(),
            Some(RepeaterListKind::Repeater),
            "{choice:?}: the list of the source stays"
        );
    }
    Ok(())
}

/// A channel in DR mode has the kind of its destination in the place of the
/// cross tone. The radio shows the destination by it.
#[test]
fn an_edit_gives_a_destination_its_kind() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let address = regular(41)?;
    let repeater = StoredCallsign::new("W1AW   B")?;
    let gateway = StoredCallsign::new("W1AW   G")?;
    let calls = |text: &str| -> Result<ChannelEdit, ValidationError> {
        Ok(ChannelEdit {
            ur_call: Some(UrCallsign::new(text)?),
            ..ChannelEdit::default()
        })
    };
    let link = ChannelEdit {
        source: Some(stored()?),
        mode: Some(OperatingMode::Dr),
        repeater: Some(ChannelRepeater::Gateway { repeater, gateway }),
        ..calls("REF030CL")?
    };
    let local = ChannelEdit {
        repeater: Some(ChannelRepeater::Repeater(repeater)),
        ..ChannelEdit::default()
    };
    let voice = ChannelEdit {
        mode: Some(OperatingMode::Dv),
        repeater: Some(ChannelRepeater::Gateway { repeater, gateway }),
        ..calls("       E")?
    };
    let analog = ChannelEdit {
        mode: Some(OperatingMode::Fm),
        tone: Some(ChannelTone::DcsOff(DcsCode::new(0)?)),
        ..ChannelEdit::default()
    };
    for (edit, kind, what) in [
        (link, 0xA, "a link"),
        (calls("W1AW")?, 0x8, "a station"),
        (calls("CQCQCQ")?, 0x9, "a call by the gateway"),
        (local, 0x8, "the same by the repeater alone"),
        (voice, 0xC, "the echo test in DV mode"),
        (analog, 0x0, "the cross tone of an analog channel"),
        (calls("REF030CL")?, 0x0, "which a destination leaves alone"),
    ] {
        channels.edit(address, &edit)?;
        let entry = channels.entry(address)?;
        let record = entry.record().ok_or("empty")?;
        assert_eq!(record.cross_tone.as_raw(), kind, "{what}");
    }
    Ok(())
}

#[test]
fn a_channel_in_dr_mode_needs_a_repeater() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let address = regular(41)?;
    let dr = ChannelEdit {
        source: Some(stored()?),
        mode: Some(OperatingMode::Dr),
        ..ChannelEdit::default()
    };
    let channel = PhysicalChannel::from(address);
    let refused = Err(ChannelsError::NoRepeater { channel });
    let before = channels.clone();
    assert_eq!(channels.edit(address, &dr), refused, "RPT1 is DIRECT");
    let blank = ChannelEdit {
        repeater: Some(ChannelRepeater::Repeater(StoredCallsign::new("        ")?)),
        ..dr.clone()
    };
    assert_eq!(channels.edit(address, &blank), refused, "RPT1 is empty");
    assert_eq!(channels, before, "nothing changed");

    let named = ChannelEdit {
        repeater: Some(ChannelRepeater::Repeater(StoredCallsign::new("W1AW   B")?)),
        ..dr
    };
    channels.edit(address, &named)?;
    let mode = ChannelEdit {
        mode: Some(OperatingMode::Dr),
        ..ChannelEdit::default()
    };
    channels.edit(address, &mode)?;
    let entry = channels.entry(address)?;
    let record = entry.record().ok_or("empty")?;
    assert_eq!(
        record.rpt1.text(),
        "W1AW   B",
        "the stored record has a repeater already"
    );
    Ok(())
}

/// The two frequencies have different codes: one is below 216 MHz, the other
/// one above.
#[test]
fn reverse_in_an_edit_exchanges_the_frequencies() -> TestResult {
    let new = ChannelEdit {
        frequency: Some(Frequency::new(216_500_000)?),
        transmit: Some(ChannelTransmit::Minus(OffsetFrequency::new(1_600_000)?)),
        ..ChannelEdit::default()
    };
    let reverse = |reverse| ChannelEdit {
        reverse: Some(reverse),
        ..ChannelEdit::default()
    };
    let new_and_reversed = ChannelEdit {
        reverse: Some(true),
        ..new.clone()
    };
    let shift_and_reverse = ChannelEdit {
        frequency: None,
        ..new_and_reversed.clone()
    };
    let frequency_and_reverse = ChannelEdit {
        transmit: None,
        ..new_and_reversed.clone()
    };
    let shift = ChannelEdit {
        frequency: None,
        ..new.clone()
    };
    let frequency = ChannelEdit {
        frequency: Some(Frequency::new(220_000_000)?),
        ..ChannelEdit::default()
    };
    let normal = (216_500_000, 214_900_000, false, 0x02);
    let reversed = (214_900_000, 216_500_000, true, 0x06);

    let mut channels = Channels::read(&empty_channels()?)?;
    let address = regular(40)?;
    for (edit, expected) in [
        (&new, normal),
        (&reverse(false), normal),
        (&reverse(true), reversed),
        (&reverse(true), reversed),
        (&reverse(false), normal),
        // The frequency and the offset in an edit with reverse are those without it,
        // so the same edit leads to the same channel again.
        (&new_and_reversed, reversed),
        (&new_and_reversed, reversed),
        (&shift_and_reverse, reversed),
        (&frequency_and_reverse, reversed),
        // A new frequency alone keeps reverse, as the tuning knob does.
        (&frequency, (220_000_000, 221_600_000, true, 0x02)),
        // Whoever says where to transmit switches reverse off.
        (&shift, (220_000_000, 218_400_000, false, 0x02)),
    ] {
        channels.edit(address, edit)?;
        let entry = channels.entry(address)?;
        let record = entry.record().ok_or("empty")?;
        let place = (
            record.receive_frequency.as_hz(),
            record.transmit_frequency()?.as_hz(),
            record.reverse(),
            entry.flag().band().ok_or("no code")?.as_raw(),
        );
        assert_eq!(place, expected, "{edit:?}");
    }
    Ok(())
}

/// Any frequency that a band can have.
fn any_frequency() -> impl Strategy<Value = Frequency> {
    (Frequency::MIN_HZ..=Frequency::MAX_HZ)
        .prop_filter_map("frequency", |hz| Frequency::new(hz).ok())
}

/// Any edit of where a channel receives and transmits.
fn any_places() -> impl Strategy<Value = ChannelEdit> {
    let offset = || {
        (0..=OffsetFrequency::MAX_HZ).prop_filter_map("offset", |hz| OffsetFrequency::new(hz).ok())
    };
    let transmit = prop_oneof![
        Just(ChannelTransmit::Simplex),
        offset().prop_map(ChannelTransmit::Plus),
        offset().prop_map(ChannelTransmit::Minus),
        any_frequency().prop_map(ChannelTransmit::Split),
    ];
    let named = (
        option::of(any_frequency()),
        option::of(transmit),
        option::of(any::<bool>()),
    );
    named.prop_map(|(frequency, transmit, reverse)| ChannelEdit {
        frequency,
        transmit,
        reverse,
        ..ChannelEdit::default()
    })
}

/// Where a channel receives and transmits after an edit, and whether reverse is
/// on, worked out in hertz from where it was. `None` when it cannot be there.
fn places_after(
    before: &StoredChannel,
    edit: &ChannelEdit,
) -> Option<(Frequency, Frequency, bool)> {
    let hz = |frequency: Frequency| i64::from(frequency.as_hz());
    let received = hz(before.receive_frequency);
    let sent = hz(before.transmit_frequency().ok()?);
    // Both without reverse.
    let (input, output) = if before.reverse() {
        (received, sent)
    } else {
        (sent, received)
    };
    let (distance, own) = match edit.transmit {
        None if before.split() => (0, Some(input)),
        None => (input - output, None),
        Some(ChannelTransmit::Simplex) => (0, None),
        Some(ChannelTransmit::Plus(offset)) => (i64::from(offset.as_hz()), None),
        Some(ChannelTransmit::Minus(offset)) => (-i64::from(offset.as_hz()), None),
        Some(ChannelTransmit::Split(frequency)) => (0, Some(hz(frequency))),
    };
    let reverse = edit
        .reverse
        .unwrap_or_else(|| before.reverse() && edit.transmit.is_none());
    if reverse && own.is_some() {
        return None;
    }
    let output = match edit.frequency.map(hz) {
        // Alone, it is the frequency that the channel receives from now on.
        Some(frequency) if reverse && edit.reverse.is_none() => frequency - distance,
        Some(frequency) => frequency,
        None if reverse || edit.reverse.is_some() => output,
        // Reverse goes off, and the channel goes on receiving where it does.
        None => received,
    };
    let frequency = |hz| Frequency::new(u32::try_from(hz).ok()?).ok();
    let input = frequency(own.unwrap_or(output + distance))?;
    let output = frequency(output)?;
    Some(if reverse {
        (input, output, true)
    } else {
        (output, input, false)
    })
}

#[test]
fn every_edit_of_the_frequencies_leads_where_it_says() -> TestResult {
    let empty = Channels::read(&empty_channels()?)?;
    let address = regular(40)?;
    proptest!(|(at in any_frequency(), first in any_places(), edit in any_places())| {
        let mut channels = empty.clone();
        let first = ChannelEdit { frequency: Some(at), ..first };
        prop_assume!(channels.edit(address, &first).is_ok());
        let before = channels.clone();
        let entry = before.entry(address)?;
        let record = entry.record().ok_or_else(|| TestCaseError::fail("empty"))?;
        let expected = places_after(record, &edit);

        let result = channels.edit(address, &edit);
        prop_assert_eq!(result.is_ok(), expected.is_some(), "{:?}", result);
        if expected.is_none() {
            prop_assert!(channels == before, "a refused edit changed something");
            return Ok(());
        }
        let entry = channels.entry(address)?;
        let record = entry.record().ok_or_else(|| TestCaseError::fail("empty"))?;
        let (received, sent) = (record.receive_frequency, record.transmit_frequency()?);
        prop_assert_eq!(Some((received, sent, record.reverse())), expected);
        prop_assert_eq!(entry.flag().band(), Some(BandCode::for_frequency(received)));

        let once = channels.clone();
        channels.edit(address, &edit)?;
        prop_assert!(channels == once, "the same edit leads elsewhere");
    });
    Ok(())
}

#[test]
fn a_channel_with_two_frequencies_refuses_reverse() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let address = regular(40)?;
    let split = ChannelEdit {
        source: Some(stored()?),
        transmit: Some(ChannelTransmit::Split(Frequency::from_mhz_str("224.5")?)),
        ..ChannelEdit::default()
    };
    channels.edit(address, &split)?;
    let before = channels.clone();
    for edit in [
        ChannelEdit {
            reverse: Some(true),
            ..split
        },
        ChannelEdit {
            reverse: Some(true),
            ..ChannelEdit::default()
        },
        // This one has the flag already, and would lose it in the channel.
        ChannelEdit {
            source: Some(StoredChannel::from_bytes(&REPEATER_RECORD)?),
            reverse: Some(true),
            ..ChannelEdit::default()
        },
    ] {
        let refused = channels.edit(address, &edit);
        assert_eq!(
            refused,
            Err(ChannelsError::Channel {
                channel: PhysicalChannel::from(address),
                source: ValidationError::SplitHasNoReverse,
            }),
            "{edit:?}"
        );
        assert_eq!(channels, before, "nothing changed");
    }
    let off = ChannelEdit {
        reverse: Some(false),
        ..ChannelEdit::default()
    };
    channels.edit(address, &off)?;
    assert_eq!(channels, before, "it is off already");
    assert_eq!(
        ValidationError::SplitHasNoReverse.to_string(),
        "a channel with a transmit frequency of its own has no reverse; exchange its two \
         frequencies instead"
    );
    Ok(())
}

/// What the radio changes in a channel that it stores, an edit changes too.
#[test]
fn an_edit_leaves_out_what_the_radio_does_not_keep() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let address = regular(40)?;
    let reversed = StoredChannel::from_bytes(&REPEATER_RECORD)?;
    assert!(reversed.split() && reversed.reverse(), "{reversed:?}");
    let edit = ChannelEdit {
        source: Some(reversed.clone()),
        ur_call: Some(UrCallsign::new("")?),
        ..ChannelEdit::default()
    };
    channels.edit(address, &edit)?;
    let entry = channels.entry(address)?;
    let record = entry.record().ok_or("empty")?;
    assert!(!record.reverse(), "a split channel has no reverse");
    assert_eq!(
        (record.receive_frequency, record.transmit_frequency()?),
        (reversed.receive_frequency, reversed.transmit_frequency()?),
        "both frequencies stay"
    );
    assert_eq!(
        record.ur_call,
        StoredCallsign::CQCQCQ,
        "an empty URCALL is CQCQCQ"
    );

    let simplex = ChannelEdit {
        transmit: Some(ChannelTransmit::Simplex),
        reverse: Some(true),
        ..ChannelEdit::default()
    };
    channels.edit(address, &simplex)?;
    let entry = channels.entry(address)?;
    let record = entry.record().ok_or("empty")?;
    assert!(record.reverse(), "another channel has it");
    assert_eq!(
        record.transmit(),
        TransmitSetting::Offset(OffsetFrequency::new(0)?),
        "the transmit frequency is no offset"
    );
    Ok(())
}

#[test]
fn a_source_leaves_the_lockout_the_name_and_the_group() -> TestResult {
    let mut memory = empty_channels()?;
    // The record in the slot cannot be read.
    memory.put(flag_region(40).start(), &[0x05, 0x01, 12, 0x00])?;
    memory.put(name_region(40).start(), b"Old name\0\0\0\0\0\0\0\0")?;
    let address = regular(40)?;
    let edit = ChannelEdit {
        source: Some(stored()?),
        ..ChannelEdit::default()
    };
    let (after, _pages) = changed(&memory, |channels| {
        assert!(channels.entry(address).is_err(), "it cannot be read");
        channels.edit(address, &edit)?;
        Ok(())
    })?;
    let mut expected = memory;
    expected.put(flag_region(40).start(), &[0x02])?;
    expected.put(record_region(40).start(), &STORED_RECORD)?;
    assert!(after == expected, "only the code and the record change");
    Ok(())
}

#[test]
fn refused_channel_edits_change_nothing() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let before = channels.clone();
    let address = regular(40)?;
    let mut edit = ChannelEdit {
        group: Some(MemoryGroup::new(1)?),
        name: Some("Club".parse()?),
        ..ChannelEdit::default()
    };
    assert!(
        matches!(
            channels.edit(address, &edit),
            Err(ChannelsError::Empty { .. })
        ),
        "no record"
    );
    edit.source = Some(stored()?);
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
    assert_eq!(channels, before, "nothing changed");
    Ok(())
}

#[test]
fn a_channel_is_copied_with_its_repeaters() -> TestResult {
    let mut before = empty_channels()?;
    before.put(flag_region(996).start(), &[2, 1, 9, 0xAB])?;
    before.put(record_region(996).start(), &REPEATER_RECORD)?;
    let (after, pages) = changed(&before, |channels| {
        let entry = channels.entry(regular(996)?)?;
        let record = entry.record().ok_or("empty")?;
        channels.set_record(regular(7)?, record, entry.flag().scan_lockout())?;
        Ok(())
    })?;
    let mut expected = before;
    expected.put(flag_region(7).start(), &[2, 1])?;
    expected.put(record_region(7).start(), &REPEATER_RECORD)?;
    // The radio keeps no reverse in a channel with a transmit frequency.
    expected.put(record_region(7).start() + 10, &[0x24])?;
    assert!(after == expected, "the callsigns, the route and all bits");
    assert_eq!(pages, [0x2000, 0x4100], "the pages to write");
    Ok(())
}

#[test]
fn a_lockout_is_refused_where_there_is_none() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let lock = ChannelEdit {
        source: Some(stored()?),
        scan_lockout: Some(true),
        ..ChannelEdit::default()
    };
    for address in without_lockout()? {
        let before = channels.clone();
        let channel = PhysicalChannel::from(address);
        let refused = Err(ChannelsError::NoLockout { channel });
        assert_eq!(channels.set(address, record()?), refused, "{channel}: set");
        assert_eq!(
            channels.set_record(address, &stored()?, true),
            refused,
            "{channel}: set_record"
        );
        assert_eq!(channels.edit(address, &lock), refused, "{channel}: edit");
        assert_eq!(channels, before, "{channel}: nothing changed");
        channels.set_record(address, &stored()?, false)?;
        let entry = channels.entry(address)?;
        assert!(entry.record().is_some(), "{channel}: stored without one");
    }
    let error = ChannelsError::NoLockout {
        channel: PhysicalChannel::PRIORITY,
    };
    assert_eq!(
        error.to_string(),
        "channel Pri has no scan lockout; only 000 to 999 have one",
        "the message"
    );
    channels.set(regular(990)?, record()?)?;
    assert!(
        channels.entry(regular(990)?)?.flag().scan_lockout(),
        "a regular channel has one"
    );
    Ok(())
}

#[test]
fn the_priority_channel_is_stored_like_the_others() -> TestResult {
    let before = empty_channels()?;
    let (after, pages) = changed(&before, |channels| {
        channels.set(MemoryChannelAddress::Priority, unlocked()?)?;
        Ok(())
    })?;
    let mut expected = before;
    expected.put(0x3130, &[0x02, 0x00])?;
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
fn a_cleared_channel_returns_to_the_group_of_its_digit() -> TestResult {
    let mut before = empty_channels()?;
    let limit = MemoryChannelAddress::program_scan_upper(3)?;
    let slot = PhysicalChannel::from(limit).index();
    before.put(flag_region(712).start(), &[0x05, 0x01, 17, 0x00])?;
    before.put(record_region(712).start(), &STORED_RECORD)?;
    before.put(flag_region(slot).start(), &[0x05, 0x00, 10, 0x00])?;
    before.put(record_region(slot).start(), &STORED_RECORD)?;
    let (after, _pages) = changed(&before, |channels| {
        channels.clear(regular(712)?);
        channels.clear(limit);
        Ok(())
    })?;
    assert_eq!(
        after.stored(flag_region(712).start(), 4)?,
        [0xFF, 0x00, 7, 0x00],
        "channel 712"
    );
    assert_eq!(
        after.stored(flag_region(slot).start(), 4)?,
        [0xFF, 0x00, 10, 0x00],
        "the group of a limit stays"
    );
    Ok(())
}

#[test]
fn a_group_is_cleared_with_its_names() -> TestResult {
    let mut before = empty_channels()?;
    // Channel 003 cannot be read, and 004 is empty.
    for (slot, flags) in [
        (2, [0x05, 0x00, 17, 0x00]),
        (3, [0x05, 0x01, 17, 0x00]),
        (4, [0xFF, 0x00, 17, 0xFF]),
        (5, [0x05, 0x00, 0, 0x00]),
        (999, [0x05, 0x00, 17, 0x00]),
        (1000, [0x05, 0x00, 17, 0x00]),
    ] {
        before.put(flag_region(slot).start(), &flags)?;
        if slot != 3 {
            before.put(record_region(slot).start(), &STORED_RECORD)?;
        }
        before.put(name_region(slot).start(), b"Channel\0\0\0\0\0\0\0\0\0")?;
    }
    let mut channels = Channels::read(&before)?;
    let group = MemoryGroup::new(17)?;
    assert_eq!(channels.clear_group(group), 3, "002, 003 and 999");
    let mut after = before.clone();
    channels.store(&mut after)?;
    let mut expected = before;
    for (slot, group) in [(2, 0), (3, 0), (999, 9)] {
        expected.put(flag_region(slot).start(), &[0xFF, 0x00, group])?;
        expected.put(record_region(slot).start(), &EMPTY_CHANNEL_RECORD)?;
        expected.put(name_region(slot).start(), &[0; 16])?;
    }
    assert!(after == expected, "the other channels and the names stay");
    assert_eq!(channels.clear_group(group), 0, "the group is empty now");
    Ok(())
}

#[test]
fn a_mode_that_a_record_has_no_room_for_is_refused() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let before = channels.clone();
    let mut record = record()?;
    record.channel.mode = OperatingMode::from(16);
    let refused = channels.set(regular(990)?, record);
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
    let (after, pages) = changed(&before, |channels| {
        channels.set_name(regular(0)?, "Repeater 1".parse()?);
        channels.set_name(regular(15)?, "Simplex".parse()?);
        channels.set_name(regular(17)?, "Kept".parse()?);
        channels.set_name(regular(18)?, ChannelName::EMPTY);
        channels.set_name(regular(999)?, ChannelName::EMPTY);
        channels.set_name(PhysicalChannel::APRS, "APRS".parse()?);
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
fn names_with_other_characters_are_read_and_written() -> TestResult {
    let mut before = empty_channels()?;
    before.put(0x1_0000, b"Z\xFCrich\0\0\0\0\0\0\0\0\0\0")?;
    // The second letter is a control character.
    let broken = b"Z\x02rich\0\0\0\0\0\0\0\0\0\0";
    before.put(0x1_0010, broken)?;
    let (after, pages) = changed(&before, |channels| {
        let name = channels.entry(regular(0)?)?.name();
        assert_eq!(name.text(), "Zürich", "a name from the radio");
        assert_eq!(
            channels.entry(regular(1)?)?.name().text(),
            "Z\u{FFFD}rich",
            "a byte that is no text"
        );
        channels.set_name(regular(2)?, name);
        channels.set_name(regular(3)?, "Łódź".parse()?);
        channels.set_name(regular(4)?, channels.entry(regular(1)?)?.name());
        Ok(())
    })?;
    let mut expected = before;
    expected.put(0x1_0020, b"Z\xFCrich\0\0\0\0\0\0\0\0\0\0")?;
    expected.put(0x1_0030, b"\x01A\xF3d\x01z\0\0\0\0\0\0\0\0\0\0")?;
    expected.put(0x1_0040, broken)?;
    assert!(after == expected, "copied names have the same bytes");
    assert_eq!(pages, [0x1_0000], "the page to write");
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
    channels.set(regular(7)?, record()?)?;
    channels.set_group(channel, group)?;
    assert_eq!(channels.entry(channel)?.flag().group(), 3, "once stored");
    Ok(())
}

#[test]
fn the_later_of_two_changes_counts() -> TestResult {
    let mut channels = Channels::read(&empty_channels()?)?;
    let address = regular(40)?;
    channels.set(address, record()?)?;
    channels.set_name(address, "One".parse()?);
    channels.set_name(address, "Two".parse()?);
    assert_eq!(channels.entry(address)?.name().text(), "Two", "the name");
    channels.clear(address);
    let entry = channels.entry(address)?;
    assert_eq!(entry.record(), None, "stored and cleared");
    assert_eq!(entry.name().text(), "", "without a name");
    Ok(())
}
