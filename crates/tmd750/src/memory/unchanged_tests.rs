//! Lists in a memory that holds anything: one that is read and stored again
//! alters no byte, and a change of one entry leaves the bytes of the others.

use std::fmt;

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::configuration::fixture;
use super::repeater_list::RepeaterListKind;
use super::*;
use crate::types::{ChannelName, IMAGE_LENGTH_U32, MemoryChannelAddress, Profile, Region};

/// Bytes in runs, as a memory has them: empty places, texts, small numbers and
/// anything else.
fn arb_bytes() -> impl Strategy<Value = Vec<u8>> {
    let text = b"ACKUW019 /-*\x01\xE9".as_slice();
    let run = prop_oneof![
        vec(Just(0x00), 1..64),
        vec(Just(0xFF), 1..64),
        vec(select(text), 1..64),
        vec(0_u8..=12, 1..64),
        vec(any::<u8>(), 1..64),
    ];
    vec(run, 1..100).prop_map(|runs| runs.concat())
}

fn failed(error: impl fmt::Display) -> TestCaseError {
    TestCaseError::fail(error.to_string())
}

/// The whole memory.
const ALL: Region = Region::const_new(0, IMAGE_LENGTH_U32);

/// The whole memory, with `bytes` in it over and over.
fn memory(bytes: &[u8]) -> Result<Configuration, TestCaseError> {
    let mut memory = fixture::whole(0).map_err(failed)?;
    let all = memory.bytes_mut(ALL).map_err(failed)?;
    for place in all.chunks_mut(bytes.len()) {
        place.copy_from_slice(bytes.split_at(place.len()).0);
    }
    Ok(memory)
}

/// Fail unless `change` alters bytes of `places` alone.
fn check<E: fmt::Display>(
    before: &Configuration,
    what: &str,
    places: &[Region],
    change: impl FnOnce(&mut Configuration) -> Result<(), E>,
) -> Result<(), TestCaseError> {
    let mut after = before.clone();
    change(&mut after).map_err(|error| failed(format!("{what}: {error}")))?;
    if after == *before {
        return Ok(());
    }
    let old = before.bytes(ALL).map_err(failed)?;
    let new = after.bytes(ALL).map_err(failed)?;
    for (address, _) in (0..).zip(old.iter().zip(new)).filter(|(_, (a, b))| a != b) {
        let mut places = places.iter();
        let expected = places.any(|place| (place.start()..place.end()).contains(&address));
        prop_assert!(expected, "{what}: the byte at 0x{address:05X} changed");
    }
    Ok(())
}

/// The `len` bytes of entry `number` in a table at `start` with entries of
/// `size` bytes.
fn entry(start: u32, size: u32, number: u32, len: u32) -> Region {
    let start = start + size * number;
    Region::const_new(start, start + len)
}

/// Read each list, store it again, and compare every byte.
fn check_unchanged(memory: &Configuration) -> Result<(), TestCaseError> {
    /// The lists of the whole radio.
    macro_rules! lists {
        ($($list:ty),+ $(,)?) => {
            $(check(memory, stringify!($list), &[], |memory| {
                <$list>::read(memory)?.store(memory)
            })?;)+
        };
    }
    lists!(
        Channels,
        dtmf::DtmfMemories,
        mic_e::MicETypeCodeTables,
        callsign_list::CallsignList,
        position::PositionMemory,
        repeater_list::RepeaterNames,
        rx_history::RxHistory,
        tx_history::TxHistory,
        tx_history::LinkHistory,
        aprs_stations::AprsStations,
        aprs_messages::AprsMessages,
        voice_message::VoiceMessages,
        AccessPointList,
        PairedDeviceList,
    );
    for kind in [RepeaterListKind::Repeater, RepeaterListKind::Hotspot] {
        check(memory, "repeaters", &[], |memory| {
            repeater_list::RepeaterList::read(memory, kind)?.store(memory)
        })?;
    }
    for profile in Profile::ALL {
        check(memory, "destinations of the gateway", &[], |memory| {
            gateway_destination::GatewayDestinations::read(memory, profile)?.store(memory)
        })?;
        check(memory, "start-up picture", &[], |memory| {
            StartupPicture::read(memory, profile)?.store(memory, profile)
        })?;
    }
    Ok(())
}

/// Change one entry of each list whose entries have fixed places.
fn check_one_change(memory: &Configuration, number: u8) -> Result<(), TestCaseError> {
    let place = u32::from(number);
    let name = [entry(0x1_0000, 16, place, 16)];
    check(memory, "channel name", &name, |memory| {
        let mut channels = Channels::read(memory)?;
        let address = MemoryChannelAddress::regular(number.into());
        let address = address.unwrap_or_else(|_| unreachable!("channel {number} is one"));
        channels.set_name(address, ChannelName::default());
        channels.store(memory)
    })?;
    let codes_and_names = [entry(0x40, 16, place, 16), entry(0x100, 16, place, 16)];
    check(memory, "DTMF channel", &codes_and_names, |memory| {
        let mut memories = dtmf::DtmfMemories::read(memory)?;
        let entry = dtmf::DtmfEntry::new("Home", "73#")?;
        memories.set_dtmf(dtmf::DtmfChannel::new(number)?, entry);
        memories.store(memory)
    })?;
    let slot = u32::from(number % 7);
    let network = [entry(0x5_1480, 128, slot, 98)];
    check(memory, "Wi-Fi network", &network, |memory| {
        let mut networks = AccessPointList::read(memory)?;
        let home = AccessPoint::new("Home", AccessPointSecurity::Sae, "a password")?;
        networks.set(usize::from(number % 7), home)?;
        networks.store(memory)
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn a_list_that_was_not_changed_alters_no_byte(bytes in arb_bytes()) {
        check_unchanged(&memory(&bytes)?)?;
    }

    #[test]
    fn a_change_of_one_entry_leaves_the_others(bytes in arb_bytes(), number in 0_u8..10) {
        check_one_change(&memory(&bytes)?, number)?;
    }
}
