//! The lists that a standard backup leaves out, `.d750` files, and what a
//! restore writes.

use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use dstar_station as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio as _;
use tokio_serial as _;
use tracing as _;

use kenwood_tmd750::file::{D750File, D750Header, D750Layout};
use kenwood_tmd750::memory::restore::{OperatingModes, RestorePlan};
use kenwood_tmd750::memory::{
    AccessPoint, AccessPointError, AccessPointList, AccessPointSecurity, Configuration, MemoryPart,
    PairedDevice, PairedDeviceError, PairedDeviceList,
};
use kenwood_tmd750::protocol::mcp::regions::{ACCESS_POINT_LIST, PAIRED_DEVICE_LIST, menu_regions};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::types::{FirmwareIdentity, RadioModel, RadioType, Region};
use kenwood_tmd750::{Identity, Settings};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A paired computer.
const DEVICE: &str = "54657374e2809973204c6170746f700000000000554433221100000030010e0000000000";
/// An access point that was entered at the radio.
const NETWORK: &str = "53534944000000000000000000000000000000000000000000000000000000000270617373776f7264000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
/// An access point that was never entered.
const NO_NETWORK: &str = "0000000000000000000000000000000000000000000000000000000000000000010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001000000000000000000000000000000000000000000000000000000000000";

fn hex(text: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    (0..text.len())
        .step_by(2)
        .map(|index| {
            let digits = text.get(index..index + 2).ok_or("an even digit count")?;
            Ok(u8::from_str_radix(digits, 16)?)
        })
        .collect()
}

fn identity() -> Result<Identity, Box<dyn std::error::Error>> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.02")?,
        radio_type: RadioType::new("K,2,1")?,
    })
}

/// The file that a radio saves with Menu 800: `parts` at their addresses and
/// `fill` everywhere else.
fn file(fill: u8, parts: &[(u32, &[u8])]) -> Result<D750File, Box<dyn std::error::Error>> {
    let mut image = vec![fill; D750Layout::Radio.image_size()];
    for (address, bytes) in parts {
        let start = usize::try_from(*address)?;
        image
            .get_mut(start..start + bytes.len())
            .ok_or("bytes inside the file")?
            .copy_from_slice(bytes);
    }
    let header = D750Header::new(D750Layout::Radio, &identity()?)?;
    Ok(D750File::new(header, image)?)
}

/// What was read of a radio: a standard backup and `others`, all of it zero but
/// `parts`.
fn radio(
    others: &[Region],
    parts: &[(u32, u8)],
) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut regions = menu_regions();
    regions.extend_from_slice(others);
    let pages = regions.iter().flat_map(|region| region.pages());
    let pages = pages.map(|page| (page, vec![0; page.len()]));
    let mut memory = Configuration::from_pages(identity()?, pages)?;
    for &(address, value) in parts {
        let byte = Region::new(address, address + 1)?;
        memory.bytes_mut(byte)?.copy_from_slice(&[value]);
    }
    Ok(memory)
}

/// The address and the length of each page.
fn pages(replacements: &[PageReplacement]) -> Vec<(u32, usize)> {
    let pages = replacements.iter().map(PageReplacement::page);
    pages
        .map(|page| (page.address().as_u32(), page.len()))
        .collect()
}

/// Each byte that changes: its address, and its value before and after.
fn changes(plan: &RestorePlan) -> Vec<(u32, u8, u8)> {
    plan.replacements()
        .iter()
        .flat_map(|replacement| {
            (replacement.page().address().as_u32()..)
                .zip(replacement.expected().iter().zip(replacement.replacement()))
                .filter(|(_, (before, after))| before != after)
                .map(|(address, (before, after))| (address, *before, *after))
        })
        .collect()
}

#[test]
fn access_points_are_read_as_the_radio_stores_them() -> TestResult {
    let memory = Configuration::from_d750(&file(
        0,
        &[(0x5_1480, &hex(NETWORK)?), (0x5_1500, &hex(NO_NETWORK)?)],
    )?)?;
    let list = AccessPointList::read(&memory)?;
    let first = list.get(0).ok_or("slot 0")?;
    assert_eq!(first.ssid(), "SSID");
    assert_eq!(first.security(), AccessPointSecurity::Sae);
    assert_eq!(first.password(), "password");
    assert!(first.auto_reconnect(), "Auto Reconnect is on");
    assert_eq!(list.iter().collect::<Vec<_>>(), [(0, first)]);
    for slot in 1..8 {
        assert_eq!(list.get(slot), None, "slot {slot}");
    }
    assert_eq!(list.unreadable().count(), 0, "an empty slot is no error");

    let mut again = memory.clone();
    list.store(&mut again)?;
    assert!(again == memory, "what was read is stored as it was");

    let standard = radio(&[], &[])?;
    assert!(matches!(
        AccessPointList::read(&standard),
        Err(AccessPointError::NotRead(_))
    ));
    Ok(())
}

#[test]
fn an_access_point_is_stored_in_its_slot() -> TestResult {
    let password = "a".repeat(64);
    let mut network = AccessPoint::new("テスト", AccessPointSecurity::WpaPskSae, &password)?;
    assert_eq!(network.ssid(), "テスト");
    assert_eq!(network.security(), AccessPointSecurity::WpaPskSae);
    assert_eq!(network.password(), password);
    assert!(network.auto_reconnect(), "on unless it is turned off");
    let before = radio(&[ACCESS_POINT_LIST], &[])?;
    let mut list = AccessPointList::default();
    list.set(3, network.clone())?;
    let mut after = before.clone();
    list.store(&mut after)?;
    assert_eq!(
        pages(&before.replacements(&after)?),
        [
            (0x5_1480, 256),
            (0x5_1580, 256),
            (0x5_1680, 256),
            (0x5_1780, 128)
        ]
    );
    let mut expected = vec![0x83, 0x65, 0x83, 0x58, 0x83, 0x67];
    expected.resize(32, 0);
    expected.push(1);
    expected.extend_from_slice(password.as_bytes());
    expected.push(1);
    expected.resize(128, 0);
    assert_eq!(
        after.bytes(Region::new(0x5_1600, 0x5_1680)?)?,
        expected.as_slice()
    );
    assert_eq!(
        after.bytes(Region::new(0x5_1680, 0x5_1700)?)?,
        hex(NO_NETWORK)?.as_slice()
    );
    assert_eq!(AccessPointList::read(&after)?, list);

    network.set_ssid("SSID")?;
    network.set_security(AccessPointSecurity::Open, "short")?;
    network.set_auto_reconnect(false);
    assert_eq!(network.ssid(), "SSID");
    assert_eq!(network.security(), AccessPointSecurity::Open);
    assert_eq!(network.password(), "short");
    assert!(!network.auto_reconnect(), "Auto Reconnect is off");
    list.set(3, network.clone())?;
    let mut changed = after.clone();
    list.store(&mut changed)?;
    assert_eq!(pages(&after.replacements(&changed)?), [(0x5_1580, 256)]);
    let mut expected = b"SSID".to_vec();
    expected.resize(32, 0);
    expected.push(3);
    expected.extend_from_slice(b"short");
    expected.resize(128, 0);
    assert_eq!(
        changed.bytes(Region::new(0x5_1600, 0x5_1680)?)?,
        expected.as_slice()
    );
    list.clear(3)?;
    list.store(&mut changed)?;
    assert_eq!(
        changed.bytes(Region::new(0x5_1600, 0x5_1680)?)?,
        hex(NO_NETWORK)?.as_slice(),
        "a cleared slot is like one that was never used"
    );

    assert_eq!(
        AccessPoint::new("x", AccessPointSecurity::Open, &"a".repeat(65)),
        Err(AccessPointError::InvalidPassword)
    );
    assert_eq!(
        list.set(7, network),
        Err(AccessPointError::SlotOutOfRange { slot: 7 })
    );
    Ok(())
}

#[test]
fn an_access_point_keeps_the_bytes_without_a_known_meaning() -> TestResult {
    let mut stored = hex(NETWORK)?;
    for (offset, value) in [(32, 9), (97, 4), (98, 0x12), (127, 0x34)] {
        *stored.get_mut(offset).ok_or("a byte of the entry")? = value;
    }
    let memory = Configuration::from_d750(&file(0, &[(0x5_1480, &stored)])?)?;
    let mut list = AccessPointList::read(&memory)?;
    let mut network = list.get(0).ok_or("slot 0")?.clone();
    assert_eq!(network.security(), AccessPointSecurity::Open);
    assert!(!network.auto_reconnect(), "only the value 1 is on");
    network.set_security(AccessPointSecurity::Open, "another")?;
    list.set(0, network)?;
    let mut changed = memory;
    list.store(&mut changed)?;
    for (byte, value) in stored.iter_mut().skip(33).zip(*b"another\0") {
        *byte = value;
    }
    assert_eq!(
        changed.bytes(Region::new(0x5_1480, 0x5_1500)?)?,
        stored.as_slice()
    );
    Ok(())
}

#[test]
fn paired_devices_are_read_as_the_radio_stores_them() -> TestResult {
    let memory = Configuration::from_d750(&file(0xFF, &[(0x5_1200, &hex(DEVICE)?)])?)?;
    let list = PairedDeviceList::read(&memory)?;
    let first = list.get(0).ok_or("the first device")?;
    assert_eq!(first.name(), "Test\u{2019}s Laptop");
    assert_eq!(first.address(), [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    assert_eq!(first.flags(), [0x00, 0x00, 0x30, 0x01, 0x0e, 0, 0, 0, 0, 0]);
    assert_eq!(first.class(), 0x000e_0130);
    assert_eq!(list.iter().collect::<Vec<_>>(), [first]);
    assert_eq!(list.len(), 1);

    let mut again = memory.clone();
    list.store(&mut again)?;
    assert!(again == memory, "what was read is stored as it was");

    let standard = radio(&[], &[])?;
    assert!(matches!(
        PairedDeviceList::read(&standard),
        Err(PairedDeviceError::NotRead(_))
    ));
    Ok(())
}

#[test]
fn paired_devices_are_stored_in_the_first_slots() -> TestResult {
    let flags = [0x00, 0x00, 0x30, 0x01, 0x0e, 0, 0, 0, 0, 0];
    let mut device = PairedDevice::new("Headset", [0x00, 0x11, 0x22, 0x33, 0x44, 0x55], flags)?;
    assert_eq!(device.name(), "Headset");
    assert_eq!(device.address(), [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    assert_eq!(device.flags(), flags);
    device.set_name("Test\u{2019}s Laptop")?;

    // The bytes after the tenth slot are kept.
    let before = radio(&[PAIRED_DEVICE_LIST], &[(0x5_1368, 0x77)])?;
    let mut list = PairedDeviceList::default();
    list.insert(0, device.clone())?;
    let mut after = before.clone();
    list.store(&mut after)?;
    assert_eq!(
        pages(&before.replacements(&after)?),
        [(0x5_1200, 256), (0x5_1300, 256)]
    );
    // The radio stores a line feed after a short name.
    let mut expected = hex(DEVICE)?;
    *expected.get_mut(15).ok_or("a byte of the name")? = b'\n';
    expected.resize(10 * 36, 0xFF);
    expected.push(0x77);
    expected.resize(0x200, 0);
    assert_eq!(after.bytes(PAIRED_DEVICE_LIST)?, expected.as_slice());
    assert_eq!(PairedDeviceList::read(&after)?, list);
    assert_eq!(list.remove(0), Some(device.clone()));
    assert_eq!(list, PairedDeviceList::default());

    assert_eq!(
        PairedDevice::new("Headset", [0xFF; 6], flags),
        Err(PairedDeviceError::InvalidAddress)
    );
    assert!(matches!(
        device.set_name("a name of 21 letters."),
        Err(PairedDeviceError::InvalidName { .. })
    ));
    Ok(())
}

#[test]
fn a_d750_file_counts_as_a_standard_backup_with_the_radios_lists() -> TestResult {
    let device = hex(DEVICE)?;
    let network = hex(NETWORK)?;
    let configuration =
        Configuration::from_d750(&file(0, &[(0x5_1200, &device), (0x5_1480, &network)])?)?;
    assert_eq!(configuration.identity(), &identity()?);
    assert!(configuration.is_standard());
    assert!(configuration.covers(PAIRED_DEVICE_LIST));
    assert!(configuration.covers(ACCESS_POINT_LIST));
    assert_eq!(
        configuration.bytes(Region::new(0x5_1200, 0x5_1224)?)?,
        device.as_slice()
    );
    assert_eq!(
        configuration.bytes(Region::new(0x5_1480, 0x5_1500)?)?,
        network.as_slice()
    );
    Ok(())
}

#[test]
fn a_restore_writes_the_radios_lists_when_it_is_asked_to() -> TestResult {
    let current = Settings::new(radio(&[PAIRED_DEVICE_LIST, ACCESS_POINT_LIST], &[])?)?;
    let saved = file(
        0,
        &[
            (0x40, &[0x31]),
            (0x5_1200, &[0xAA]),
            (0x5_1480, &[0xBB]),
            (0x5_1A00, &[0xCC]),
        ],
    )?;
    let saved = Settings::from_d750(&saved.to_bytes())?;
    // 0x51A00 lies among the settings of PM Off.
    let always = [(0x40, 0x00, 0x31), (0x5_1A00, 0x00, 0xCC)];
    let devices = (0x5_1200, 0x00, 0xAA);
    let networks = (0x5_1480, 0x00, 0xBB);
    for (parts, others) in [
        (vec![], vec![]),
        (vec![MemoryPart::PairedDevices], vec![devices]),
        (vec![MemoryPart::AccessPoints], vec![networks]),
        (
            vec![MemoryPart::AccessPoints, MemoryPart::PairedDevices],
            vec![devices, networks],
        ),
    ] {
        let plan = RestorePlan::new(&current, &saved, &parts, OperatingModes::Keep)?;
        let mut expected = [&always, others.as_slice()].concat();
        expected.sort_unstable();
        assert_eq!(changes(&plan), expected, "{parts:?}");
        let written: Vec<(u32, usize)> = expected
            .iter()
            .map(|(address, ..)| if *address == 0x40 { 0x38 } else { *address })
            .map(|page| (page, if page == 0x38 { 200 } else { 256 }))
            .collect();
        assert_eq!(pages(plan.replacements()), written, "{parts:?}");
    }
    Ok(())
}

#[test]
fn no_debug_text_or_error_shows_a_password() -> TestResult {
    let password = "correct horse";
    let network = AccessPoint::new("Cafe", AccessPointSecurity::Sae, password)?;
    let mut list = AccessPointList::default();
    list.set(2, network.clone())?;
    let mut memory = radio(&[ACCESS_POINT_LIST], &[])?;
    list.store(&mut memory)?;
    assert_eq!(AccessPointList::read(&memory)?, list);
    let stored = memory.bytes(ACCESS_POINT_LIST)?;
    let config = file(0, &[(0x5_1480, stored)])?;
    let region = *menu_regions().first().ok_or("region")?;
    let page = *region.pages().first().ok_or("page")?;
    let stored: Vec<u8> = password.bytes().cycle().take(page.len()).collect();
    let texts = [
        format!("{network:?}"),
        format!("{list:?}"),
        format!("{memory:?}"),
        format!("{config:?}"),
        format!("{:?}", PageReplacement::new(page, &stored, &stored)?),
    ];
    let as_numbers = format!("{:?}", password.as_bytes());
    let as_numbers = as_numbers.trim_matches(['[', ']']);
    for text in &texts {
        assert!(!text.contains(password), "password in {text}");
        assert!(!text.contains(as_numbers), "password bytes in {text}");
        assert!(text.len() < 2_000, "{} bytes of text", text.len());
    }
    let [network_text, ..] = &texts;
    assert_eq!(
        network_text,
        "AccessPoint { ssid: \"Cafe\", security: Sae, auto_reconnect: true, .. }"
    );
    let wrong = 0x5_1580 + 33 + u32::try_from(password.len())?;
    memory
        .bytes_mut(Region::new(wrong, wrong + 1)?)?
        .copy_from_slice(&[0x07]);
    let list = AccessPointList::read(&memory)?;
    let error = list.unreadable().next().ok_or("slot 2 cannot be read")?;
    assert_eq!(
        error,
        AccessPointError::Entry {
            slot: 2,
            source: Box::new(AccessPointError::InvalidPassword)
        }
    );
    for text in [error.to_string(), format!("{error:?}"), format!("{list:?}")] {
        assert!(!text.contains(password), "{text}");
    }
    Ok(())
}
