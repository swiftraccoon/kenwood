use super::*;
use crate::error::ValidationError;
use crate::memory::Configuration;
use crate::memory::channels::{flag_region, name_region, record_region};
use crate::memory::configuration::fixture;
use crate::types::{CHANNEL_NAME_SIZE, ChannelTransmit, OffsetFrequency};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Bytes 15..40 of every CALL record read from firmware 1.02: `CQCQCQ`, two
/// `DIRECT` repeaters and digital code 0.
const TAIL: [u8; 25] = *b"CQCQCQ\0\0DIRECT\0\0DIRECT\0\0\0";

/// Flag and record bytes 0..15 read from firmware 1.02, in table order, with
/// the `FO` record CALL mode reported for each channel.
const STORED: [([u8; 4], [u8; 15], &str); 6] = [
    (
        [0x01, 0xFF, 0x22, 0xFF],
        [
            0xC0, 0xB7, 0xBB, 0x08, 0xC0, 0x27, 0x09, 0x00, 0x22, 0x01, 0x00, 0x08, 0x08, 0x00,
            0x00,
        ],
        "0146520000,0000600000,2,2,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
    ),
    (
        [0x01, 0xFF, 0x22, 0xFF],
        [
            0x00, 0x44, 0x95, 0x08, 0xC0, 0x27, 0x09, 0x00, 0x22, 0x11, 0x00, 0x08, 0x08, 0x00,
            0x00,
        ],
        "0144000000,0000600000,2,2,1,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
    ),
    (
        [0x02, 0xFF, 0x22, 0xFF],
        [
            0xE0, 0x56, 0x52, 0x0D, 0x00, 0x6A, 0x18, 0x00, 0x88, 0x01, 0x00, 0x08, 0x08, 0x00,
            0x00,
        ],
        "0223500000,0001600000,8,8,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
    ),
    (
        [0x02, 0xFF, 0x22, 0xFF],
        [
            0xC0, 0xB5, 0x4A, 0x0D, 0x00, 0x6A, 0x18, 0x00, 0x88, 0x11, 0x00, 0x08, 0x08, 0x00,
            0x00,
        ],
        "0223000000,0001600000,8,8,1,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
    ),
    (
        [0x03, 0xFF, 0x22, 0xFF],
        [
            0x80, 0x6B, 0x95, 0x1A, 0x40, 0x4B, 0x4C, 0x00, 0x99, 0x01, 0x00, 0x08, 0x08, 0x00,
            0x00,
        ],
        "0446000000,0005000000,9,9,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
    ),
    (
        [0x03, 0xFF, 0x22, 0xFF],
        [
            0x00, 0xDE, 0x39, 0x1A, 0x40, 0x4B, 0x4C, 0x00, 0x99, 0x11, 0x00, 0x08, 0x08, 0x00,
            0x00,
        ],
        "0440000000,0005000000,9,9,1,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
    ),
];

/// The names firmware 1.02 holds at name-table indexes 1136 to 1141.
const NAMES: [&str; 6] = [
    "Call VHF (FM)",
    "Call VHF (DV)",
    "Call 220M (FM)",
    "Call 220M (DV)",
    "Call UHF (FM)",
    "Call UHF (DV)",
];

fn record(head: [u8; 15]) -> [u8; CHANNEL_RECORD_SIZE] {
    let mut bytes = [0; CHANNEL_RECORD_SIZE];
    for (destination, source) in bytes.iter_mut().zip(head.into_iter().chain(TAIL)) {
        *destination = source;
    }
    bytes
}

fn name(text: &str) -> [u8; CHANNEL_NAME_SIZE] {
    let mut bytes = [0; CHANNEL_NAME_SIZE];
    for (destination, source) in bytes.iter_mut().zip(text.bytes()) {
        *destination = source;
    }
    bytes
}

/// Where a radio with firmware 1.02 has the flags, the record and the name of
/// the six channels.
const ADDRESSES: [(u32, u32, u32); 6] = [
    (0x31B0, 0xFCA0, 0x1_4700),
    (0x31B4, 0xFCC8, 0x1_4710),
    (0x31B8, 0xFD00, 0x1_4720),
    (0x31BC, 0xFD28, 0x1_4730),
    (0x31C0, 0xFD50, 0x1_4740),
    (0x31C4, 0xFD78, 0x1_4750),
];

/// A standard configuration of `0xFF` with the six CALL channels.
fn stored_channels() -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = fixture::standard(0xFF)?;
    for (((flags, records, names), (flag, head, _)), text) in
        ADDRESSES.into_iter().zip(STORED).zip(NAMES)
    {
        memory.put(flags, &flag)?;
        memory.put(records, &record(head))?;
        memory.put(names, &name(text))?;
    }
    Ok(memory)
}

/// The record that `channels` have for a CALL channel.
fn stored_record(
    channels: &Channels,
    channel: CallChannel,
) -> Result<StoredChannel, Box<dyn std::error::Error>> {
    let entry = channels.call_channel(channel)?;
    Ok(entry.record().ok_or("a stored CALL channel")?.clone())
}

/// `before` with `channels` in it, and the addresses of the pages to write.
fn stored(
    before: &Configuration,
    channels: &Channels,
) -> Result<(Configuration, Vec<u32>), Box<dyn std::error::Error>> {
    let mut after = before.clone();
    channels.store(&mut after)?;
    let pages = before.replacements(&after)?;
    let pages = pages.iter().map(|page| page.page().address().as_u32());
    Ok((after, pages.collect()))
}

#[test]
fn a_call_channel_is_where_firmware_1_02_has_it() {
    let slots = CallChannel::ALL.map(CallChannel::slot);
    assert_eq!(slots, [1132, 1133, 1134, 1135, 1136, 1137], "their slots");
    let addresses = CallChannel::ALL.map(|channel| {
        (
            flag_region(channel.slot()).start(),
            record_region(channel.slot()).start(),
            name_region(channel.name_slot()).start(),
        )
    });
    assert_eq!(addresses, ADDRESSES, "names four slots later");
    let first = CallChannel::new(CallBand::Vhf, CallMode::Fm);
    assert_eq!(first.to_string(), "CALL VHF FM", "as text");
    let second = CallChannel::new(CallBand::Band220, CallMode::Dv);
    assert_eq!(second.to_string(), "CALL 220 MHz DV", "as text");
}

#[test]
fn stored_call_channels_decode_to_what_call_mode_reports() -> TestResult {
    let channels = Channels::read(&stored_channels()?)?;
    let entries: Vec<CallChannelEntry> = channels.call_channels().collect::<Result<_, _>>()?;
    assert_eq!(entries.len(), 6, "all channels");
    for ((entry, (_, head, reported)), text) in entries.iter().zip(STORED).zip(NAMES) {
        let channel = entry.channel();
        let stored = entry.record().ok_or("a stored CALL channel")?;
        assert_eq!(stored.cat_record()?.to_wire_fields(), reported, "{channel}");
        assert_eq!(stored.to_bytes(), record(head), "{channel}, encoded again");
        assert_eq!(
            stored.mode.mode(),
            channel.mode().operating_mode(),
            "the mode of {channel}"
        );
        assert_eq!(entry.name().text(), text, "the name of {channel}");
    }
    assert_eq!(
        entries.first().ok_or("CALL VHF FM")?.to_string(),
        "CALL VHF FM: 146.520000 MHz FM \"Call VHF (FM)\"",
        "as text"
    );
    Ok(())
}

#[test]
fn the_record_of_an_empty_call_channel_is_not_decoded() -> TestResult {
    let channel = CallChannel::new(CallBand::Band220, CallMode::Fm);
    let mut memory = fixture::standard(0xFF)?;
    memory.put(0x1_4720, &[0; 16])?;
    let entry = Channels::read(&memory)?.call_channel(channel)?;
    assert_eq!(entry.record(), None, "its record is 0xFF");
    assert_eq!(entry.to_string(), "CALL 220 MHz FM: empty", "as text");

    memory.put(0x31B8, &[0x02, 0xFF, 0x22, 0xFF])?;
    let result = Channels::read(&memory)?.call_channel(channel);
    let expected = ChannelsError::CallChannel {
        channel,
        source: ValidationError::FrequencyOutOfRange { hz: u32::MAX },
    };
    assert_eq!(result, Err(expected), "stored, with a record of 0xFF");
    Ok(())
}

#[test]
fn a_changed_call_channel_changes_only_its_record() -> TestResult {
    let before = stored_channels()?;
    let mut channels = Channels::read(&before)?;
    let channel = CallChannel::new(CallBand::Uhf, CallMode::Fm);
    let mut edited = stored_record(&channels, channel)?;
    edited.receive_frequency = Frequency::new(446_100_000)?;
    edited.set_transmit(ChannelTransmit::Plus(OffsetFrequency::new(0)?));
    channels.set_call_channel(channel, &edited)?;
    let (after, pages) = stored(&before, &channels)?;
    let mut expected = before;
    expected.put(0xFD50, &edited.to_bytes())?;
    assert!(after == expected, "the flags and the name stay");
    assert_eq!(pages, [0xFD00], "the page to write");
    assert_eq!(stored_record(&channels, channel)?, edited, "read again");
    Ok(())
}

#[test]
fn a_call_channel_gets_another_name() -> TestResult {
    let before = stored_channels()?;
    let mut channels = Channels::read(&before)?;
    let channel = CallChannel::new(CallBand::Uhf, CallMode::Dv);
    channels.set_call_channel_name(channel, "Größe".parse()?);
    let (after, pages) = stored(&before, &channels)?;
    let mut expected = before;
    expected.put(0x1_4750, b"Gr\xF6\xDFe\0\0\0\0\0\0\0\0\0\0\0")?;
    assert!(after == expected, "only its name changes");
    assert_eq!(pages, [0x1_4700], "the page to write");
    assert_eq!(channels.call_channel(channel)?.name().text(), "Größe");

    channels.set_call_channel_name(channel, ChannelName::EMPTY);
    let entry = channels.call_channel(channel)?;
    assert_eq!(entry.to_string(), "CALL UHF DV: 440.000000 MHz DV");
    Ok(())
}

#[test]
fn a_call_channel_with_two_frequencies_has_no_reverse() -> TestResult {
    let mut channels = Channels::read(&stored_channels()?)?;
    let channel = CallChannel::new(CallBand::Vhf, CallMode::Fm);
    let mut record = stored_record(&channels, channel)?;
    record.set_reverse(true)?;
    channels.set_call_channel(channel, &record)?;
    let stored = stored_record(&channels, channel)?;
    assert!(stored.reverse(), "with an offset");

    // Another program can store both.
    let mut bytes = record.to_bytes();
    bytes[4..8].copy_from_slice(&147_000_000_u32.to_le_bytes());
    bytes[10] |= 1 << 2;
    let split = StoredChannel::from_bytes(&bytes)?;
    assert!(split.split() && split.reverse(), "{split:?}");
    channels.set_call_channel(channel, &split)?;
    let stored = stored_record(&channels, channel)?;
    assert!(!stored.reverse(), "with a frequency of its own");
    assert_eq!(stored.transmit(), split.transmit());
    assert_eq!(stored.receive_frequency, split.receive_frequency);
    Ok(())
}

#[test]
fn call_channels_lie_on_two_pages() -> TestResult {
    let before = stored_channels()?;
    let mut channels = Channels::read(&before)?;
    let vhf = CallChannel::new(CallBand::Vhf, CallMode::Fm);
    let uhf = CallChannel::new(CallBand::Uhf, CallMode::Dv);
    for (channel, hz) in [(uhf, 441_000_000), (vhf, 146_550_000)] {
        let mut record = stored_record(&channels, channel)?;
        record.receive_frequency = Frequency::new(hz)?;
        channels.set_call_channel(channel, &record)?;
    }
    let (_after, pages) = stored(&before, &channels)?;
    assert_eq!(pages, [0xFC00, 0xFD00], "in address order");
    Ok(())
}

#[test]
fn an_unchanged_record_needs_no_page() -> TestResult {
    let before = stored_channels()?;
    let mut channels = Channels::read(&before)?;
    let channel = CallChannel::new(CallBand::Band220, CallMode::Dv);
    let record = stored_record(&channels, channel)?;
    channels.set_call_channel(channel, &record)?;
    let (_after, pages) = stored(&before, &channels)?;
    assert_eq!(pages, [0; 0], "the same record");
    Ok(())
}

#[test]
fn a_call_channel_keeps_its_band_and_its_mode() -> TestResult {
    let mut channels = Channels::read(&stored_channels()?)?;
    let vhf = CallChannel::new(CallBand::Vhf, CallMode::Fm);
    let mut record = stored_record(&channels, vhf)?;
    for (hz, is_accepted) in [
        (135_995_000, false),
        (136_000_000, true),
        (173_995_000, true),
        (174_000_000, false),
        (223_500_000, false),
    ] {
        let frequency = Frequency::new(hz)?;
        record.receive_frequency = frequency;
        let result = channels.set_call_channel(vhf, &record);
        let refused = ChannelsError::CallFrequency {
            channel: vhf,
            frequency,
        };
        let expected = if is_accepted { Ok(()) } else { Err(refused) };
        assert_eq!(result, expected, "{hz} Hz");
    }
    let refused = channels
        .set_call_channel(vhf, &record)
        .map_err(|error| error.to_string());
    assert_eq!(
        refused,
        Err(
            "CALL VHF FM: receive frequency 223500000 Hz is outside 136000000..174000000 Hz".into()
        ),
        "the text"
    );

    let dv = CallChannel::new(CallBand::Uhf, CallMode::Dv);
    let mut analog = stored_record(&channels, dv)?;
    analog.mode = OperatingMode::Fm.try_into()?;
    let refused = ChannelsError::CallMode {
        channel: dv,
        mode: OperatingMode::Fm,
    };
    assert_eq!(
        refused.to_string(),
        "CALL UHF DV holds DV records, not FM",
        "the text"
    );
    assert_eq!(channels.set_call_channel(dv, &analog), Err(refused), "FM");
    Ok(())
}

#[test]
fn an_empty_call_channel_is_not_changed() -> TestResult {
    let mut memory = stored_channels()?;
    let channel = CallChannel::new(CallBand::Band220, CallMode::Fm);
    let record = stored_record(&Channels::read(&memory)?, channel)?;
    memory.put(0x31B8, &[0xFF; 4])?;
    let mut channels = Channels::read(&memory)?;
    let refused = channels.set_call_channel(channel, &record);
    let expected = ChannelsError::CallChannelEmpty { channel };
    assert_eq!(refused, Err(expected), "it has no flags for a record");
    assert_eq!(channels, Channels::read(&memory)?, "nothing was changed");
    Ok(())
}
