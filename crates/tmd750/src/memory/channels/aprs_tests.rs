use super::*;
use crate::memory::channels::{flag_region, name_region, record_region};
use crate::memory::configuration::fixture;
use crate::types::{ChannelName, OperatingMode};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The APRS channel of a new radio of type `K`: 144.390 MHz with a step of 12.5
/// kHz, and the other step 0.
const FLAGS: [u8; 4] = [0x01, 0x00, 0x23, 0xFF];
const HEAD: [u8; 10] = [0x70, 0x37, 0x9B, 0x08, 0, 0, 0, 0, 0x60, 0];

#[test]
fn another_frequency_and_step_change_five_bytes() -> TestResult {
    let mut before = fixture::standard(0x42)?;
    before.put(0x3134, &FLAGS)?;
    before.put(0xF778, &[0; 40])?;
    before.put(0xF778, &HEAD)?;
    before.put(0x1_44D0, b"APRS Channel\0\0\0\0")?;
    let mut channels = Channels::read(&before)?;
    let europe = Frequency::new(144_800_000)?;
    channels.set_aprs_channel(europe, StepSize::Hz5000)?;
    channels.set_name(PhysicalChannel::APRS, ChannelName::new("Europe")?);
    let mut after = before.clone();
    channels.store(&mut after)?;

    let mut expected = before;
    expected.put(0xF778, &[0x00, 0x79, 0xA1, 0x08])?;
    expected.put(0xF778 + 8, &[0x20])?;
    expected.put(0x1_44D0, b"Europe\0\0\0\0\0\0\0\0\0\0")?;
    assert!(after == expected, "the flags and the other bytes stay");
    let entry = channels.entry(PhysicalChannel::APRS)?;
    let record = entry.record().ok_or("the APRS channel")?;
    assert_eq!(record.receive_frequency, europe);
    assert_eq!(record.receive_step, StepSize::Hz5000);
    assert_eq!(record.transmit_step, StepSize::Hz1000, "stays");
    assert_eq!(record.mode.mode(), OperatingMode::Fm);
    assert_eq!(entry.to_string(), "APRS: 144.800000 MHz FM \"Europe\"");
    Ok(())
}

#[test]
fn only_frequencies_with_a_known_code_are_stored() -> TestResult {
    let mut memory = fixture::standard(0x42)?;
    memory.put(0x3134, &FLAGS)?;
    let mut channels = Channels::read(&memory)?;
    let before = channels.clone();
    for hz in [108_000_000, 135_999_999, 174_000_000, 432_500_000] {
        let frequency = Frequency::new(hz)?;
        let refused = channels.set_aprs_channel(frequency, StepSize::Hz5000);
        let expected = ChannelsError::VhfFrequency {
            channel: CurrentMemorySelector::Aprs,
            frequency,
        };
        assert_eq!(refused, Err(expected), "{hz} Hz");
    }
    assert_eq!(channels, before, "nothing was changed");
    for hz in [136_000_000, 173_999_999] {
        channels.set_aprs_channel(Frequency::new(hz)?, StepSize::Hz5000)?;
    }
    Ok(())
}

#[test]
fn a_radio_without_an_aprs_channel_is_an_error() -> TestResult {
    let mut memory = fixture::standard(0x42)?;
    memory.put(0x3134, &[0xFF, 0x00, 0x23, 0xFF])?;
    let mut channels = Channels::read(&memory)?;
    let refused = channels.set_aprs_channel(Frequency::new(144_390_000)?, StepSize::Hz5000);
    let channel = PhysicalChannel::APRS;
    assert_eq!(refused, Err(ChannelsError::Empty { channel }));
    Ok(())
}

#[test]
fn the_channel_is_where_the_radio_has_it() {
    let slot = PhysicalChannel::APRS.index();
    let places = [flag_region(slot), record_region(slot), name_region(slot)];
    let places = places.map(crate::types::Region::start);
    assert_eq!(places, [0x3134, 0xF778, 0x1_44D0]);
}
