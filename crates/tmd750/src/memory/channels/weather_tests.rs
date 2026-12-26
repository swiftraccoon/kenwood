use super::*;
use crate::memory::channels::{flag_region, name_region, record_region};
use crate::memory::configuration::fixture;
use crate::types::OperatingMode;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// One weather channel as firmware 1.02 stores it.
#[derive(Clone, Copy)]
struct Stored {
    number: u8,
    flag: [u8; 4],
    /// Record bytes 0..15; bytes 15..39 are `0xFF` and byte 39 is zero.
    head: [u8; 15],
    name: &'static str,
    hz: u32,
    /// The fields `ME` reported for the channel, with the eight `0xFF` bytes
    /// of URCALL left out.
    reported: &'static str,
}

const WX_1: Stored = Stored {
    number: 1,
    flag: [0x01, 0x00, 0x20, 0x00],
    head: [
        0xF0, 0x50, 0xB0, 0x09, 0x00, 0x00, 0x00, 0x00, 0x22, 0x01, 0x10, 0x08, 0x08, 0x00, 0x70,
    ],
    name: "WX  1",
    hz: 162_550_000,
    reported: "0162550000,0000000000,2,2,0,0,0,0,1,0,0,08,08,000,7,,0,00",
};

const WX_10: Stored = Stored {
    number: 10,
    flag: [0x01, 0x00, 0x20, 0x00],
    head: [
        0xF8, 0x60, 0xBB, 0x09, 0x00, 0x00, 0x00, 0x00, 0x22, 0x01, 0x10, 0x08, 0x08, 0x00, 0x70,
    ],
    name: "WX 10",
    hz: 163_275_000,
    reported: "0163275000,0000000000,2,2,0,0,0,0,1,0,0,08,08,000,7,,0,00",
};

fn record(head: [u8; 15]) -> [u8; CHANNEL_RECORD_SIZE] {
    let mut bytes = [0xFF; CHANNEL_RECORD_SIZE];
    for (destination, source) in bytes.iter_mut().zip(head) {
        *destination = source;
    }
    if let Some(code) = bytes.last_mut() {
        *code = 0;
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

#[test]
fn all_ten_are_read_from_the_tables() -> TestResult {
    let mut memory = fixture::standard(0xFF)?;
    for index in 0..10 {
        let stored = if index == 9 { WX_10 } else { WX_1 };
        memory.put(0x3138 + 4 * index, &stored.flag)?;
        memory.put(0x1_44E0 + 16 * index, &name(stored.name))?;
        let page = (1102 + index) / 6;
        let slot = (1102 + index) % 6;
        memory.put(0x4000 + 256 * page + 40 * slot, &record(stored.head))?;
    }
    let channels = Channels::read(&memory)?;
    let entries: Vec<WeatherChannelEntry> =
        channels.weather_channels().collect::<Result<_, _>>()?;
    assert_eq!(entries.len(), 10);
    let last = channels.weather_channel(WeatherChannel::new(10)?)?;
    assert_eq!(last.to_string(), "WX 10: 163.275000 MHz");
    assert_eq!(last.name().text(), "WX 10");
    assert_eq!(
        entries.first().ok_or("WX 1")?.to_string(),
        "WX 1: 162.550000 MHz"
    );
    Ok(())
}

#[test]
fn weather_channels_follow_the_aprs_channel() -> TestResult {
    assert!(WeatherChannel::new(0).is_err());
    assert!(WeatherChannel::new(11).is_err());
    let first = WeatherChannel::new(1)?;
    let last = WeatherChannel::new(10)?;
    assert_eq!((slot(first), slot(last)), (1102, 1111));
    assert_eq!(flag_region(slot(first)).start(), 0x3138);
    assert_eq!(record_region(slot(first)).start(), 0xF7A0);
    assert_eq!(name_region(slot(first)).start(), 0x1_44E0);
    assert_eq!(record_region(slot(last)).start(), 0xF928);
    assert_eq!(WeatherChannel::all().count(), 10);
    assert_eq!(last.to_string(), "WX 10");
    Ok(())
}

#[test]
fn stored_weather_records_decode_losslessly() -> TestResult {
    for stored in [WX_1, WX_10] {
        let channel = WeatherChannel::new(stored.number)?;
        let entry = WeatherChannelEntry::from_records(
            channel,
            stored.flag,
            &record(stored.head),
            name(stored.name),
        )?;
        let decoded = entry.record().ok_or("a stored weather record")?;
        assert_eq!(decoded.receive_frequency.as_hz(), stored.hz);
        assert_eq!(decoded.mode.mode(), OperatingMode::Fm);
        assert_eq!(decoded.to_bytes(), record(stored.head));
        assert_eq!(decoded.cat_record()?.to_wire_fields(), stored.reported);
        assert_eq!(entry.flag().group(), 32);
        assert!(!entry.flag().scan_lockout());
        assert_eq!(entry.name().text(), stored.name);
    }
    let empty = WeatherChannelEntry::from_records(
        WeatherChannel::new(2)?,
        [0xFF, 0x00, 0x20, 0x00],
        &[0xFF; 40],
        [0; 16],
    )?;
    assert!(empty.record().is_none());
    assert_eq!(empty.to_string(), "WX 2: empty");
    Ok(())
}

/// A standard configuration with WX 1 and WX 10, and eight empty ones between
/// them.
fn two_channels() -> Result<crate::memory::Configuration, Box<dyn std::error::Error>> {
    let mut memory = fixture::standard(0xFF)?;
    for stored in [WX_1, WX_10] {
        let slot = slot(WeatherChannel::new(stored.number)?);
        memory.put(flag_region(slot).start(), &stored.flag)?;
        memory.put(record_region(slot).start(), &record(stored.head))?;
        memory.put(name_region(slot).start(), &name(stored.name))?;
    }
    Ok(memory)
}

#[test]
fn a_changed_weather_channel_keeps_its_other_bytes() -> TestResult {
    let before = two_channels()?;
    let mut channels = Channels::read(&before)?;
    let last = WeatherChannel::new(10)?;
    channels.set_weather_channel(last, Frequency::new(162_400_000)?, StepSize::Hz25000)?;
    channels.set_weather_channel_name(last, "NOAA".parse()?);
    channels.set_weather_lockout(last, true)?;
    let mut after = before.clone();
    channels.store(&mut after)?;
    let mut expected = before;
    expected.put(0x3138 + 36 + 1, &[1])?;
    expected.put(0xF928, &[0x00, 0x07, 0xAE, 0x09])?;
    expected.put(0xF928 + 8, &[0x92])?;
    expected.put(0x1_44E0 + 144, &name("NOAA"))?;
    assert!(after == expected, "nothing else changes");
    let entry = channels.weather_channel(last)?;
    assert_eq!(entry.to_string(), "WX 10: 162.400000 MHz lockout");
    assert_eq!(entry.name().text(), "NOAA");
    channels.set_weather_lockout(last, false)?;
    let entry = channels.weather_channel(last)?;
    assert!(!entry.flag().scan_lockout(), "scanned again");
    Ok(())
}

#[test]
fn a_weather_channel_is_changed_only_when_it_is_stored_and_to_vhf() -> TestResult {
    let mut channels = Channels::read(&two_channels()?)?;
    let before = channels.clone();
    let empty = WeatherChannel::new(2)?;
    let error = ChannelsError::WeatherChannelEmpty { channel: empty };
    let frequency = Frequency::new(162_400_000)?;
    assert_eq!(
        channels.set_weather_channel(empty, frequency, StepSize::Hz5000),
        Err(error.clone())
    );
    assert_eq!(channels.set_weather_lockout(empty, true), Err(error));
    let first = WeatherChannel::new(1)?;
    let frequency = Frequency::new(446_000_000)?;
    let refused = channels.set_weather_channel(first, frequency, StepSize::Hz5000);
    let expected = ChannelsError::VhfFrequency {
        channel: CurrentMemorySelector::Weather(first),
        frequency,
    };
    assert_eq!(
        expected.to_string(),
        "WX 1: receive frequency 446.000000 MHz is outside 136 to 174 MHz"
    );
    assert_eq!(refused, Err(expected));
    assert_eq!(channels, before, "nothing was changed");
    Ok(())
}

#[test]
fn an_error_names_the_weather_channel() -> TestResult {
    let mut memory = fixture::standard(0xFF)?;
    memory.put(0x3138 + 8, &WX_1.flag)?;
    let channel = WeatherChannel::new(3)?;
    let result = Channels::read(&memory)?.weather_channel(channel);
    let expected = ChannelsError::WeatherChannel {
        channel,
        source: ValidationError::FrequencyOutOfRange { hz: u32::MAX },
    };
    assert_eq!(result, Err(expected.clone()), "a record of 0xFF");
    assert_eq!(
        expected.to_string(),
        "WX 3: frequency 4294967295 Hz is outside 108-524 MHz"
    );
    Ok(())
}
