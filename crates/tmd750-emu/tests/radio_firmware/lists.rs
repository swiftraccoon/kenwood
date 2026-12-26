//! The lists that the radio stores. The library writes them in programming
//! mode, and the firmware keeps and uses them.

use std::time::Duration;

use kenwood_tmd750::memory::callsign_list::{CallsignEntry, CallsignList};
use kenwood_tmd750::memory::dtmf::{DtmfChannel, DtmfEntry, DtmfMemories};
use kenwood_tmd750::memory::gateway_destination::{GatewayDestination, GatewayDestinations};
use kenwood_tmd750::memory::mic_e::{MicEFamily, MicETypeCode, MicETypeCodeTables};
use kenwood_tmd750::memory::position::{
    PositionMemory, PositionNumber, PositionSymbol, StoredPosition,
};
use kenwood_tmd750::memory::repeater_list::{
    CountryIndex, GroupIndex, RegionIndex, RepeaterFrequency, RepeaterList, RepeaterListKind,
    RepeaterOffset, RepeaterPlace, RepeaterRecord, RepeaterShift,
};
use kenwood_tmd750::memory::vfo::VfoMemory;
use kenwood_tmd750::memory::voice_message::{
    VoiceMessageNumber, VoiceMessages, VoiceRepeat, VoiceRepeatInterval,
};
use kenwood_tmd750::memory::{CallChannel, MemoryGroup, StoredText};
use kenwood_tmd750::types::{
    Band, CatMemoryChannelRecord, ClockComponents, DstarCallsign, Frequency, MemoryChannelAddress,
    OperatingMode, Place, Profile, RealTimeClock, Region, SelectableMode, ShiftDirection,
    TransmitSetting, TuningMode,
};
use kenwood_tmd750::{Channels, Configuration, Error, ProtocolError};
use kenwood_transport::Transport;
use tmd750_emu::radio::{EmulatedRadio, Port};

use crate::channels::plain;
use crate::support::{
    Failure, Findings, TestResult, connect, differences, read_memory, received, switch_on,
    write_memory,
};

/// Change the memory, and check that the radio stores it like this.
pub(crate) async fn write<E: Into<Failure>>(
    emulated: &EmulatedRadio,
    before: &Configuration,
    change: impl FnOnce(&mut Configuration) -> Result<(), E>,
) -> Result<Configuration, Failure> {
    let mut expected = before.clone();
    change(&mut expected).map_err(Into::into)?;
    let pages = before.replacements(&expected)?;
    assert_ne!(pages.len(), 0, "there is something to write");
    let after = write_memory(emulated, &pages).await?;
    let differences = differences(&expected, &after)?;
    assert_eq!(differences, Vec::<String>::new(), "stored as written");
    Ok(after)
}

fn text<const LENGTH: usize>(text: &str) -> Result<StoredText<LENGTH>, Failure> {
    Ok(StoredText::new(text)?)
}

/// A position in the north-west, or in the south-east.
fn position(is_north_west: bool) -> Result<StoredPosition, Failure> {
    let (name, latitude, longitude, altitude) = if is_north_west {
        ("NEWINGTON", 41.7147, -72.7272, 30)
    } else {
        ("BELOW SEA", -41.7147, 72.7272, -80)
    };
    let place = Place::from_degrees(latitude, longitude)?;
    let mut position = StoredPosition::new(text(name)?, place);
    position.set_altitude_meters(Some(altitude))?;
    position.set_time_utc(Some(RealTimeClock::new(ClockComponents {
        year: 2026,
        month: 12,
        day: 22,
        hour: 13,
        minute: 14,
        second: 15,
    })?));
    position.set_symbol(PositionSymbol::new(b'/', b'-')?);
    Ok(position)
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn positions_and_target_points_are_stored_as_written() -> TestResult {
    let emulated = switch_on()?;
    let memory = read_memory(&emulated).await?;
    let mut positions = PositionMemory::read(&memory)?;
    assert!(positions.is_empty(), "a new radio has no positions");
    for profile in Profile::ALL {
        assert_eq!(positions.target(profile), None, "{profile}");
    }

    let first = positions.add(position(true)?)?;
    let last = PositionNumber::new(100)?;
    positions.set(last, position(false)?);
    positions.set_target(Profile::PmOff, Some(first))?;
    positions.set_target(Profile::Pm5, Some(last))?;
    let memory = write(&emulated, &memory, |memory| positions.store(memory)).await?;
    let mut stored = PositionMemory::read(&memory)?;
    assert_eq!(stored, positions, "two positions, two target points");

    assert_eq!(stored.remove(last), Some(position(false)?));
    let memory = write(&emulated, &memory, |memory| stored.store(memory)).await?;
    let stored = PositionMemory::read(&memory)?;
    assert_eq!(stored.len(), 1, "one is left");
    assert_eq!(stored.target(Profile::PmOff), Some(first));
    assert_eq!(stored.target(Profile::Pm5), None, "it went");
    Ok(())
}

/// Bytes that only the radio writes otherwise.
fn put(memory: &mut Configuration, address: u32, bytes: &[u8]) -> Result<(), Failure> {
    let end = address + u32::try_from(bytes.len())?;
    let region = Region::new(address, end)?;
    memory.bytes_mut(region)?.copy_from_slice(bytes);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_recorded_voice_message_keeps_its_changes() -> TestResult {
    const FOURTH: Region = Region::const_new(0x4_CE60, 0x4_CE80);
    let emulated = switch_on()?;
    let new = read_memory(&emulated).await?;
    let messages = VoiceMessages::read(&new)?;
    assert_eq!(messages.iter().count(), 0, "nothing is recorded");
    assert_eq!(messages.unreadable().count(), 0, "all four can be read");

    // As if somebody had recorded the third message, for twelve seconds. The
    // record of the fourth has a name, but nothing is recorded.
    let mut before = new.clone();
    put(&mut before, 0x4_CE40 + 17, &[12])?;
    put(&mut before, FOURTH.start(), b"LEFT OVER")?;
    let memory = write_memory(&emulated, &new.replacements(&before)?).await?;
    let mut messages = VoiceMessages::read(&memory)?;
    let numbers: Vec<_> = messages.iter().map(|(number, _)| number).collect();
    assert_eq!(numbers, [VoiceMessageNumber::Three], "the recorded one");
    let fourth = memory.bytes(FOURTH)?;
    assert_eq!(fourth, new.bytes(FOURTH)?, "the radio empties the record");

    let third = messages.get_mut(VoiceMessageNumber::Three);
    let third = third.ok_or("the third message")?;
    assert_eq!(third.length_seconds(), 12);
    third.set_name(text("CQ CONTEST")?);
    third.set_repeat(VoiceRepeat::TransmitUntilStopped);
    third.set_repeat_interval(VoiceRepeatInterval::new(60)?);
    let memory = write(&emulated, &memory, |memory| messages.store(memory)).await?;
    assert_eq!(VoiceMessages::read(&memory)?, messages, "as written");
    Ok(())
}

/// Write what `change` changes, without a look at the memory after that.
async fn change(
    emulated: &EmulatedRadio,
    memory: &mut Configuration,
    change: impl FnOnce(&mut Configuration) -> TestResult,
) -> TestResult {
    let mut changed = memory.clone();
    change(&mut changed)?;
    let pages = memory.replacements(&changed)?;
    *memory = changed;
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let _report = session
        .compare_exchange_pages(&pages, |_page| async { Ok(()) }, |_progress| async {})
        .await?;
    session.exit().await?;
    drop(radio);
    // The ports vanish when the radio starts again.
    tokio::time::sleep(Duration::from_secs(1)).await;
    Ok(())
}

/// The destination that the radio shows for the band of its DV Gateway: a digit
/// or letter for its kind, and its text.
async fn shown_destination(emulated: &EmulatedRadio, port: Port) -> Result<String, Failure> {
    let mut port = emulated.connect(port).await?;
    port.write(b"FO 0\r").await?;
    let answer = String::from_utf8(received(&mut port).await?)?;
    drop(port);
    let fields: Vec<&str> = answer.split(',').skip(15).take(2).collect();
    Ok(fields.join(" "))
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_gateway_uses_the_stored_destinations() -> TestResult {
    const PROFILE: Profile = Profile::PmOff;
    let emulated = switch_on()?;
    let mut memory = read_memory(&emulated).await?;
    let new = GatewayDestinations::read(&memory, PROFILE)?;
    let cq = GatewayDestination::Callsign("CQCQCQ".parse()?);
    assert_eq!(new.direct().as_ref(), Some(&cq), "of a new radio");
    assert_eq!(new.repeater_terminal().as_ref(), Some(&cq));

    let link = |name: &str| Ok::<_, Failure>(GatewayDestination::Link(name.parse()?));
    let call = |name: &str| Ok::<_, Failure>(GatewayDestination::Callsign(name.parse()?));
    let mut findings = Findings::default();
    for (destination, shown) in [
        (GatewayDestination::UseReflector, "9 CQCQCQ"),
        (link("REF030C")?, "A REF030CL"),
        (link("DCS001Z")?, "A DCS001ZL"),
        (link("XRF757A")?, "A XRF757AL"),
        (link("XLX000B")?, "A XLX000BL"),
        (GatewayDestination::Unlink, "B        U"),
        (GatewayDestination::EchoTest, "C        E"),
        (GatewayDestination::ReflectorInfo, "D        I"),
        (call("W1AW")?, "8 W1AW"),
        (call("/W1ABC B")?, "8 /W1ABC B"),
    ] {
        change(&emulated, &mut memory, |memory| {
            put(memory, 0x5_1000, &[1])?; // Direct Mode
            let mut destinations = GatewayDestinations::read(memory, PROFILE)?;
            destinations.set_direct(&destination);
            Ok(destinations.store(memory)?)
        })
        .await?;
        let found = shown_destination(&emulated, Port::PanelUsb).await;
        findings.equal(&destination, found, &shown.to_owned());
    }
    let stored = read_memory(&emulated).await?;
    let stored = GatewayDestinations::read(&stored, PROFILE)?;
    assert_eq!(stored, GatewayDestinations::read(&memory, PROFILE)?);

    change(&emulated, &mut memory, |memory| {
        put(memory, 0x5_1000, &[2, 0, 1])?; // Terminal Mode, Repeater TERM Mode
        let mut destinations = GatewayDestinations::read(memory, PROFILE)?;
        destinations.set_repeater_terminal(&link("REF030C")?);
        Ok(destinations.store(memory)?)
    })
    .await?;
    // The USB port of the panel is a modem now. The kind is always the same.
    let found = shown_destination(&emulated, Port::Bluetooth).await;
    findings.equal("Repeater TERM Mode", found, &"9 REF030CL".to_owned());
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn callsigns_and_codes_are_stored_as_written() -> TestResult {
    let emulated = switch_on()?;
    let memory = read_memory(&emulated).await?;

    let callsigns = CallsignList::from_entries(vec![
        CallsignEntry::new(text("One")?, DstarCallsign::new("W1AW")?, text("first")?),
        CallsignEntry::new(text("Two")?, DstarCallsign::new("K1ZZ")?, text("")?),
    ])?;
    let memory = write(&emulated, &memory, |memory| callsigns.store(memory)).await?;
    assert_eq!(CallsignList::read(&memory)?, callsigns, "callsigns");

    let mut codes = DtmfMemories::read(&memory)?;
    codes.set_dtmf(DtmfChannel::new(0)?, DtmfEntry::new("Tür", "123ABD*#")?);
    codes.set_echolink(DtmfChannel::new(3)?, DtmfEntry::new("ECHO", "9999")?);
    codes.set_echolink(DtmfChannel::new(9)?, DtmfEntry::new("W1AW", "")?);
    let memory = write(&emulated, &memory, |memory| codes.store(memory)).await?;
    assert_eq!(DtmfMemories::read(&memory)?, codes, "DTMF and EchoLink");

    let mut types = MicETypeCodeTables::read(&memory)?;
    for family in MicEFamily::ALL {
        types.set(family, 0, MicETypeCode::new('Q', "Test")?)?;
    }
    let memory = write(&emulated, &memory, |memory| types.store(memory)).await?;
    assert_eq!(
        MicETypeCodeTables::read(&memory)?,
        types,
        "Mic-E type codes"
    );
    Ok(())
}

/// Store channels, among them the priority channel, which a command cannot
/// store.
fn set_channels(channels: &mut Channels) -> TestResult {
    let mut split = plain(440_000_000)?;
    split.transmit = TransmitSetting::Split(Frequency::new(145_000_000)?);
    for (address, record, lockout) in [
        (
            MemoryChannelAddress::regular(1)?,
            plain(145_500_000)?,
            false,
        ),
        (MemoryChannelAddress::regular(999)?, split, true),
        (
            MemoryChannelAddress::program_scan_lower(3)?,
            plain(144_000_000)?,
            false,
        ),
        (
            MemoryChannelAddress::program_scan_upper(3)?,
            plain(146_000_000)?,
            false,
        ),
        (MemoryChannelAddress::Priority, plain(146_520_000)?, false),
    ] {
        let record = CatMemoryChannelRecord::from_channel(record, lockout);
        channels.set(address, &record)?;
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn channels_with_names_and_groups_are_stored_and_recalled() -> TestResult {
    let emulated = switch_on()?;
    let memory = read_memory(&emulated).await?;
    let mut channels = Channels::read(&memory)?;
    set_channels(&mut channels)?;
    let memory = write(&emulated, &memory, |memory| channels.store(memory)).await?;

    let (first, last) = (
        MemoryChannelAddress::regular(1)?,
        MemoryChannelAddress::regular(999)?,
    );
    let (local, far) = (MemoryGroup::new(0)?, MemoryGroup::new(29)?);
    channels.set_name(first, "First".parse()?);
    channels.set_name(last, "Last".parse()?);
    channels.set_group_name(local, "Local".parse()?);
    channels.set_group_name(far, "Far".parse()?);
    channels.set_group(first, far)?;
    let memory = write(&emulated, &memory, |memory| channels.store(memory)).await?;
    assert_eq!(Channels::read(&memory)?, channels, "names and groups");

    let mut findings = Findings::default();
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    for (address, hz) in [
        (first, 145_500_000),
        (last, 440_000_000),
        (MemoryChannelAddress::program_scan_lower(3)?, 144_000_000),
        (MemoryChannelAddress::program_scan_upper(3)?, 146_000_000),
    ] {
        let frequency = Frequency::new(hz)?;
        let stored = radio.get_memory_channel(address).await;
        let stored = stored.map(|record| record.map(|record| record.channel.receive_frequency));
        findings.equal(address, stored, &Some(frequency));
        let recalled = radio.recall_channel(Band::B, address).await;
        let _done = findings.value(address, recalled);
        findings.equal(address, radio.get_frequency(Band::B).await, &frequency);
    }
    // The commands do not reach the priority channel.
    let priority = MemoryChannelAddress::Priority;
    let stored = radio.get_memory_channel(priority).await;
    findings.equal(priority, stored, &None);
    let recalled = radio.recall_channel(Band::B, priority).await;
    findings.refused(priority, recalled);
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn call_channels_are_changed_and_called() -> TestResult {
    let emulated = switch_on()?;
    let memory = read_memory(&emulated).await?;
    let mut channels = Channels::read(&memory)?;
    let mut frequencies = Vec::new();
    for channel in CallChannel::ALL {
        let entry = channels.call_channel(channel)?;
        let mut record = entry.record().ok_or("a CALL channel is empty")?.clone();
        let hz = record.receive_frequency.as_hz() + 100_000;
        record.receive_frequency = Frequency::new(hz)?;
        channels.set_call_channel(channel, &record)?;
        frequencies.push(record.receive_frequency);
    }
    let _memory = write(&emulated, &memory, |memory| channels.store(memory)).await?;

    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut called = Vec::new();
    for hz in [145_000_000, 223_500_000, 440_000_000] {
        for mode in [SelectableMode::Fm, SelectableMode::Dv] {
            radio.set_frequency(Band::A, Frequency::new(hz)?).await?;
            radio.set_operating_mode(Band::A, mode).await?;
            radio.set_tuning_mode(Band::A, TuningMode::Call).await?;
            called.push(radio.get_frequency(Band::A).await?);
            radio.set_tuning_mode(Band::A, TuningMode::Vfo).await?;
        }
    }
    assert_eq!(called, frequencies, "the frequencies in CALL mode");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_stored_vfo_frequencies_are_those_after_a_start() -> TestResult {
    let emulated = switch_on()?;
    let memory = read_memory(&emulated).await?;
    let profile = Profile::PmOff;
    let (on_a, on_b) = (Frequency::new(146_520_000)?, Frequency::new(446_000_000)?);
    let mut vfo = VfoMemory::read(&memory, profile)?;
    let _tuned = vfo.tune_frequency(Band::A, on_a)?;
    let _tuned = vfo.tune_frequency(Band::B, on_b)?;
    let _memory = write(&emulated, &memory, |memory| vfo.store(memory)).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    assert_eq!(radio.get_frequency(Band::A).await?, on_a, "band A");
    assert_eq!(radio.get_frequency(Band::B).await?, on_b, "band B");
    Ok(())
}

/// A repeater whose input is 0.6 or 5 MHz away.
pub(crate) fn repeater(name: &str, callsign: &str, hz: u32) -> Result<RepeaterRecord, Failure> {
    let (offset, shift) = if hz < 300_000_000 {
        (600_000, RepeaterShift::Minus)
    } else {
        (5_000_000, RepeaterShift::Plus)
    };
    let mut record = RepeaterRecord::repeater(
        DstarCallsign::new(callsign)?,
        RepeaterFrequency::new(hz)?,
        shift,
        RepeaterOffset::new(offset)?,
        RepeaterPlace {
            region: RegionIndex::new(0)?,
            country: CountryIndex::new(0)?,
            group: GroupIndex::new(0)?,
        },
    )?;
    record.set_name(text(name)?);
    record.set_gateway(Some(DstarCallsign::with_module("W1AW", 'G')?));
    Ok(record)
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn stored_repeaters_are_used_in_dr_mode() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let without = radio
        .set_tuning_mode(Band::A, TuningMode::DStarRepeater)
        .await;
    assert!(
        matches!(
            without,
            Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
        ),
        "there is no repeater to tune to: {without:?}"
    );
    drop(radio);
    let memory = read_memory(&emulated).await?;
    let repeaters = RepeaterList::from_records(
        RepeaterListKind::Repeater,
        vec![
            repeater("Newington", "W1AW   C", 145_250_000)?,
            repeater("Hartford", "W1AW   B", 444_150_000)?,
        ],
    )?;
    // Its DR mode is tuned to the first repeater then, which changes other
    // places of the memory.
    let mut changed = memory.clone();
    repeaters.store(&mut changed)?;
    let memory = write_memory(&emulated, &memory.replacements(&changed)?).await?;
    let stored = RepeaterList::read(&memory, RepeaterListKind::Repeater)?;
    assert_eq!(stored, repeaters, "the list");

    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    for band in [Band::A, Band::B] {
        radio
            .set_tuning_mode(band, TuningMode::DStarRepeater)
            .await?;
        let record = radio.get_channel_record(band).await?;
        assert_eq!(
            record.receive_frequency,
            Frequency::new(145_250_000)?,
            "the first one"
        );
        assert_eq!(record.shift, ShiftDirection::Minus, "its input is below");
        assert_eq!(record.mode, OperatingMode::Dr, "the mode");
        radio.set_tuning_mode(band, TuningMode::Vfo).await?;
        radio.set_operating_mode(band, SelectableMode::Dv).await?;
        assert_eq!(
            radio.get_operating_mode(band).await?,
            OperatingMode::Dv,
            "D-STAR"
        );
    }
    Ok(())
}
