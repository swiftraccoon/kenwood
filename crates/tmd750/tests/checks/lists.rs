//! Every list that the radio stores, written in one go.

use kenwood_tmd750::memory::aprs_messages::AprsMessages;
use kenwood_tmd750::memory::aprs_stations::AprsStations;
use kenwood_tmd750::memory::callsign_list::{CallsignEntry, CallsignList};
use kenwood_tmd750::memory::dtmf::{DtmfChannel, DtmfEntry, DtmfMemories, DtmfMemoryKind};
use kenwood_tmd750::memory::gateway_destination::{GatewayDestination, GatewayDestinations};
use kenwood_tmd750::memory::mic_e::{MicEFamily, MicETypeCode, MicETypeCodeTables};
use kenwood_tmd750::memory::position::{PositionMemory, StoredPosition};
use kenwood_tmd750::memory::repeater_list::{
    CountryIndex, GroupIndex, RegionIndex, RepeaterFrequency, RepeaterList, RepeaterListKind,
    RepeaterOffset, RepeaterPlace, RepeaterRecord, RepeaterShift,
};
use kenwood_tmd750::memory::rx_history::RxHistory;
use kenwood_tmd750::memory::tx_history::{LinkHistory, TxHistory};
use kenwood_tmd750::memory::{
    AccessPoint, AccessPointList, AccessPointSecurity, CallChannel, MemoryGroup, PairedDevice,
    PairedDeviceList, StoredText,
};
use kenwood_tmd750::types::{
    CatMemoryChannelRecord, ChannelTransmit, DstarCallsign, Frequency, MemoryChannelAddress, Place,
    Region, WeatherChannel,
};
use kenwood_tmd750::{Channels, Configuration, Profile, Setting};

use super::records::plain;
use super::{Failure, Findings, TestResult};

/// A text of a list.
pub(crate) fn text<const LENGTH: usize>(text: &str) -> Result<StoredText<LENGTH>, Failure> {
    Ok(StoredText::new(text)?)
}

/// Bytes that only the radio writes otherwise.
pub(crate) fn put(memory: &mut Configuration, address: u32, bytes: &[u8]) -> TestResult {
    let end = address + u32::try_from(bytes.len())?;
    let region = Region::new(address, end)?;
    memory.bytes_mut(region)?.copy_from_slice(bytes);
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

/// Put repeaters on these frequencies in place of the list for DR mode.
pub(crate) fn set_repeaters(memory: &mut Configuration, frequencies: &[u32]) -> TestResult {
    let mut records = Vec::new();
    for (index, hz) in frequencies.iter().enumerate() {
        let (name, callsign) = (format!("Repeater {index}"), format!("W{index}AW   C"));
        records.push(repeater(&name, &callsign, *hz)?);
    }
    RepeaterList::from_records(RepeaterListKind::Repeater, records)?.store(memory)?;
    Ok(())
}

/// Put something into every list, and change settings of two profiles. What was
/// received is made up, and no message is left to be sent.
pub(crate) fn fill(memory: &mut Configuration) -> TestResult {
    fill_channels(memory)?;
    fill_names_and_codes(memory)?;
    fill_places(memory)?;
    fill_dstar(memory)?;
    fill_received(memory)?;

    let mut networks = AccessPointList::read(memory)?;
    let network = AccessPoint::new("Example", AccessPointSecurity::Wpa2Psk, "test only")?;
    networks.set(6, network)?;
    networks.store(memory)?;
    let mut devices = PairedDeviceList::read(memory)?;
    let device = PairedDevice::new("Headset", [1, 2, 3, 4, 5, 6], [0; 10])?;
    devices.insert(0, device)?;
    devices.store(memory)?;

    memory.change_settings([
        Setting::Beep.to("Off")?,
        Setting::Beep.to("Off")?.in_profile(Profile::Pm3),
        Setting::AprsMyCallsign.to("N0CALL-9")?,
    ])?;
    Ok(())
}

/// Channels of every kind, among them the priority channel, which no command
/// stores, with names and groups.
fn fill_channels(memory: &mut Configuration) -> TestResult {
    let simplex = |hz| {
        let record = plain(hz)?;
        Ok::<_, Failure>(CatMemoryChannelRecord::from_channel(record, false))
    };
    let mut split = plain(440_000_000)?;
    split.set_transmit(ChannelTransmit::Split(Frequency::new(145_000_000)?));
    let (first, last) = (
        MemoryChannelAddress::regular(5)?,
        MemoryChannelAddress::regular(999)?,
    );
    let mut channels = Channels::read(memory)?;
    for (address, record) in [
        (first, simplex(145_500_000)?),
        (last, CatMemoryChannelRecord::from_channel(split, true)),
        (
            MemoryChannelAddress::program_scan_lower(3)?,
            simplex(144_000_000)?,
        ),
        (
            MemoryChannelAddress::program_scan_upper(3)?,
            simplex(146_000_000)?,
        ),
        (MemoryChannelAddress::Priority, simplex(146_520_000)?),
    ] {
        channels.set(address, record)?;
    }
    let far = MemoryGroup::new(29)?;
    channels.set_name(first, "First".parse()?);
    channels.set_name(last, "Last".parse()?);
    channels.set_group(first, far)?;
    channels.set_group_name(far, "Far".parse()?);
    channels.set_weather_channel_name(WeatherChannel::new(1)?, "Weather".parse()?);
    for channel in CallChannel::ALL {
        let entry = channels.call_channel(channel)?;
        let mut record = entry.record().ok_or("a CALL channel is empty")?.clone();
        let hz = record.receive_frequency.as_hz() + 100_000;
        record.receive_frequency = Frequency::new(hz)?;
        channels.set_call_channel(channel, &record)?;
    }
    channels.store(memory)?;
    Ok(())
}

fn fill_names_and_codes(memory: &mut Configuration) -> TestResult {
    let mut codes = DtmfMemories::read(memory)?;
    codes.set_dtmf(DtmfChannel::new(0)?, DtmfEntry::new("Tür", "123ABD*#")?);
    codes.set_echolink(DtmfChannel::new(9)?, DtmfEntry::new("ECHO", "9999")?);
    codes.store(memory)?;

    let mut types = MicETypeCodeTables::read(memory)?;
    for family in MicEFamily::ALL {
        types.set(family, 0, MicETypeCode::new('Q', "Test")?)?;
    }
    types.store(memory)?;

    let callsigns = CallsignList::from_entries(vec![
        CallsignEntry::new(text("One")?, DstarCallsign::new("W1AW")?, text("first")?),
        CallsignEntry::new(text("Two")?, DstarCallsign::new("K1ZZ")?, text("")?),
    ])?;
    callsigns.store(memory)?;
    Ok(())
}

/// Two positions, which are the target points of two profiles.
fn fill_places(memory: &mut Configuration) -> TestResult {
    let mut positions = PositionMemory::default();
    for (profile, name, latitude, longitude) in [
        (Profile::PmOff, "NEWINGTON", 41.7147, -72.7272),
        (Profile::Pm5, "BELOW SEA", -41.7147, 72.7272),
    ] {
        let place = Place::from_degrees(latitude, longitude)?;
        let number = positions.add(StoredPosition::new(text(name)?, place))?;
        positions.set_target(profile, Some(number))?;
    }
    positions.store(memory)?;
    Ok(())
}

fn fill_dstar(memory: &mut Configuration) -> TestResult {
    set_repeaters(memory, &[145_250_000, 444_150_000])?;
    let callsign = DstarCallsign::with_module("W1AW", 'B')?;
    let mut hotspot = RepeaterRecord::hotspot(callsign, RepeaterFrequency::new(433_612_500)?);
    hotspot.set_name(text("Hotspot")?);
    RepeaterList::from_records(RepeaterListKind::Hotspot, vec![hotspot])?.store(memory)?;
    for profile in Profile::ALL {
        let mut destinations = GatewayDestinations::read(memory, profile)?;
        destinations.set_direct(&GatewayDestination::Link("REF030C".parse()?));
        destinations.set_repeater_terminal(&GatewayDestination::Callsign("W1AW".parse()?));
        destinations.set_reflector_terminal(&GatewayDestination::EchoTest);
        destinations.store(memory)?;
    }
    Ok(())
}

/// A received call as the radio stores it, at this second of a minute.
pub(crate) fn received_call(callsign: [u8; 8], second: u8) -> Vec<u8> {
    let mut call = vec![0x7F, 0, 0, 0];
    call.extend(145_670_000_u32.to_le_bytes());
    call.extend(callsign);
    call.extend(b"D750CQCQCQ  DIRECT  DIRECT  ");
    call.extend([26, 12, 26, 1, 23, second]);
    call.extend(b"Hello               ");
    call.extend([0, 0, 0, 0, 0, 0xFF, 0]);
    call.resize(128, 0);
    call
}

/// The position of a received call: 33 degrees 45.5 minutes south and 71
/// degrees 12.25 minutes west.
pub(crate) fn position_of_a_call() -> Vec<u8> {
    let mut position = 1_000_001_u32.to_le_bytes().to_vec();
    position.extend([33, 45, 0x88, 0x13, 71, 12, 0xC4, 0x09]);
    position.extend([0xFF, 0xFF, 0xFF, 0xFF, 0x30]);
    position.extend(b"FF46JF");
    position.resize(50, 0);
    position.extend([b'/', b'-', 3, 0, 0, 0]);
    position.resize(64, 0xFF);
    position
}

/// A sent call as the radio stores it.
pub(crate) fn sent_call(ur: [u8; 8], second: u8) -> Vec<u8> {
    let mut call = vec![0x7F, 0, 0, 0];
    call.extend(147_990_000_u32.to_le_bytes());
    call.extend(b"N0CALL  ");
    call.extend(ur);
    call.extend(b"W1AW   CW1AW   G");
    call.extend([26, 12, 26, 1, 23, second]);
    call.extend(147_390_000_u32.to_le_bytes());
    call.extend(600_000_u32.to_le_bytes());
    call.extend([0x22, 0x41, 0xF5]);
    call.resize(64, 0);
    call
}

/// A record of `LENGTH` bytes that is zero but for these fields.
fn record<const LENGTH: usize>(fields: &[(usize, &[u8])]) -> Result<[u8; LENGTH], Failure> {
    let mut record = [0; LENGTH];
    for (offset, bytes) in fields {
        let field = record.get_mut(*offset..offset + bytes.len());
        field.ok_or("a field of the record")?.copy_from_slice(bytes);
    }
    Ok(record)
}

/// One APRS station, one message that was read, two received calls, a sent call
/// and a reflector, in place of what the radio has.
fn fill_received(memory: &mut Configuration) -> TestResult {
    let station: [u8; 256] = record(&[
        (0, b"W1AW"),
        (9, &[26, 12, 25, 14, 30, 59]),
        (15, &[0xFF, 0x41, 0x42, 0x0F, 0x00, 0xFF, 0xFF, 0xFF, 0xFF]),
        (24, &[0xFF, 0xFF, 0xE9, 0x03, 0xE9, 0x03]),
        (30, &[0xFF, 0xFF, 0xFF, 0xFF, 0x61, 0xEA, 0xFF, 0x03, 0x40]),
        (40, b"/-\xFF\xFF\xFF\xFF\x00\xF8"),
        (48, &[41, 42, 0x74, 0x22, 72, 43, 0x58, 0x18]),
        (56, b"made up"),
        (179, &[0xFF]),
    ])?;
    let message: [u8; 128] = record(&[
        (0, b"\x1CW1AW"),
        (10, b"7"),
        (18, &[b'M', 26, 12, 25, 14, 30]),
        (33, b"made up"),
        (100, &[0xFF; 28]),
    ])?;
    let mut order = [0xFF; 100];
    order[0] = 0;
    AprsStations::default().store(memory)?;
    AprsMessages::default().store(memory)?;
    RxHistory::default().store(memory)?;
    TxHistory::default().store(memory)?;
    LinkHistory::default().store(memory)?;
    for (address, bytes) in [
        (0x1_5000, order.to_vec()),
        (0x1_5100, station.to_vec()),
        (0x1_5080, order.to_vec()),
        (0x1_C000, message.to_vec()),
        (0x2_0000, received_call(*b"W1AW    ", 10)),
        (0x2_0080, received_call(*b"K1ZZ    ", 20)),
        (0x2_3400, position_of_a_call()),
        (0x2_3440, vec![0xFF; 64]),
        (0x1_FB00, sent_call(*b"CQCQCQ  ", 1)),
        (0x2_3200, b"REF001CL".to_vec()),
    ] {
        put(memory, address, &bytes)?;
    }
    Ok(())
}

/// Clear every channel that can be empty.
pub(crate) fn clear_channels(memory: &mut Configuration) -> TestResult {
    let mut channels = Channels::read(memory)?;
    for number in 0..1000 {
        channels.clear(MemoryChannelAddress::regular(number)?);
    }
    for index in 0..50 {
        channels.clear(MemoryChannelAddress::program_scan_lower(index)?);
        channels.clear(MemoryChannelAddress::program_scan_upper(index)?);
    }
    channels.clear(MemoryChannelAddress::Priority);
    channels.store(memory)?;
    Ok(())
}

/// Take out of the lists what [`fill`] put into them.
pub(crate) fn empty(memory: &mut Configuration) -> TestResult {
    clear_channels(memory)?;
    let mut networks = AccessPointList::read(memory)?;
    networks.clear(6)?;
    networks.store(memory)?;
    let mut devices = PairedDeviceList::read(memory)?;
    let _headset = devices.remove(0);
    devices.store(memory)?;
    let mut codes = DtmfMemories::read(memory)?;
    codes.clear(DtmfMemoryKind::Dtmf, DtmfChannel::new(0)?);
    codes.clear(DtmfMemoryKind::EchoLink, DtmfChannel::new(9)?);
    codes.store(memory)?;
    PositionMemory::default().store(memory)?;
    CallsignList::new().store(memory)?;
    for kind in [RepeaterListKind::Repeater, RepeaterListKind::Hotspot] {
        RepeaterList::from_records(kind, Vec::new())?.store(memory)?;
    }
    AprsStations::default().store(memory)?;
    AprsMessages::default().store(memory)?;
    RxHistory::default().store(memory)?;
    TxHistory::default().store(memory)?;
    LinkHistory::default().store(memory)?;
    Ok(())
}

/// Check that each list of `found` is the one of `wanted`. A difference names
/// the list, not what it holds.
pub(crate) fn compare(
    wanted: &Configuration,
    found: &Configuration,
    what: &str,
    findings: &mut Findings,
) -> TestResult {
    macro_rules! same {
        ($($list:ident($($argument:expr)?)),+ $(,)?) => { $(
            let is_same = $list::read(wanted $(, $argument)?)? == $list::read(found $(, $argument)?)?;
            findings.holds(is_same, format!("{what}: another {}", stringify!($list)));
        )+ };
    }
    same!(
        Channels(),
        DtmfMemories(),
        MicETypeCodeTables(),
        CallsignList(),
        PositionMemory(),
        RepeaterList(RepeaterListKind::Repeater),
        RepeaterList(RepeaterListKind::Hotspot),
        AccessPointList(),
        PairedDeviceList(),
        AprsStations(),
        AprsMessages(),
        RxHistory(),
        TxHistory(),
        LinkHistory(),
    );
    for profile in Profile::ALL {
        same!(GatewayDestinations(profile));
    }
    Ok(())
}
