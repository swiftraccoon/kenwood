//! The lists that a standard backup leaves out, `.d750` files, what a restore
//! writes, and `DV_HOST` host files.

use ax25_codec as _;
use checked_newtype as _;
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

use std::net::IpAddr;

use kenwood_tmd750::file::dv_host::HostAddress;
use kenwood_tmd750::file::{
    D750File, D750Header, D750Layout, DvHostEntry, DvHostError, ReflectorHostEntry,
    RepeaterHostEntry, parse_dv_host, write_dv_host,
};
use kenwood_tmd750::memory::restore::{RestoreExtra, RestorePlan};
use kenwood_tmd750::memory::{
    AccessPoint, AccessPointError, AccessPointList, AccessPointSecurity, Configuration,
    PairedDevice, PairedDeviceError, PairedDeviceList, ReflectorHostsUrlCopies,
    ReflectorHostsUrlError,
};
use kenwood_tmd750::protocol::mcp::regions::{
    ACCESS_POINT_LIST, PAIRED_DEVICE_LIST, REFLECTOR_HOSTS_URL_COPIES, menu_regions,
};
use kenwood_tmd750::types::{FirmwareIdentity, RadioModel, RadioType, Region};
use kenwood_tmd750::{Identity, PageReplacement};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A paired computer.
const DEVICE: &str = "54657374e2809973204c6170746f700000000000554433221100000030010e0000000000";
/// An access point that was entered at the radio.
const NETWORK: &str = "53534944000000000000000000000000000000000000000000000000000000000270617373776f7264000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
/// An access point that was never entered.
const NO_NETWORK: &str = "0000000000000000000000000000000000000000000000000000000000000000010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001000000000000000000000000000000000000000000000000000000000000";
const REFLECTORS: &str =
    "https://www.kenwood.com/jp/products/amateur/mobile/image/xlx_hostfile.txt";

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
    assert_eq!(list.iter().len(), 7);
    let first = list.get(0).ok_or("slot 0")?;
    assert_eq!(first.ssid(), "SSID");
    assert_eq!(first.security(), AccessPointSecurity::Sae);
    assert_eq!(first.password(), "password");
    assert!(first.is_enabled(), "the network is enabled");
    assert!(!first.is_empty(), "the slot has a network");
    let second = list.get(1).ok_or("slot 1")?;
    assert_eq!(second, &AccessPoint::default());
    assert_eq!(second.ssid(), "");
    assert_eq!(second.security(), AccessPointSecurity::WpaPskSae);
    assert_eq!(second.password(), "");
    assert!(
        second.is_enabled(),
        "the radio leaves an empty slot enabled"
    );
    assert!(second.is_empty(), "the slot has no network");
    assert_eq!(list.get(7), None);

    let mut again = memory.clone();
    list.store(&mut again)?;
    assert!(again == memory, "what was read is stored as it was");

    let mut bad = memory;
    let first = Region::new(0x5_1480, 0x5_1481)?;
    bad.bytes_mut(first)?.copy_from_slice(&[0xFF]);
    assert!(matches!(
        AccessPointList::read(&bad),
        Err(AccessPointError::Entry { slot: 0, .. })
    ));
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
    let mut network = AccessPoint::new("テスト", AccessPointSecurity::WpaPskSae, &password, true)?;
    assert_eq!(network.ssid(), "テスト");
    assert_eq!(network.security(), AccessPointSecurity::WpaPskSae);
    assert_eq!(network.password(), password);
    assert!(network.is_enabled(), "the network is enabled");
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
    expected.resize(128, 0xFF);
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
    network.set_security(AccessPointSecurity::Open);
    network.set_password("short")?;
    network.set_enabled(false);
    assert_eq!(network.ssid(), "SSID");
    assert_eq!(network.security(), AccessPointSecurity::Open);
    assert_eq!(network.password(), "short");
    assert!(!network.is_enabled(), "the network is not enabled");
    list.set(3, network.clone())?;
    let mut changed = after.clone();
    list.store(&mut changed)?;
    assert_eq!(pages(&after.replacements(&changed)?), [(0x5_1580, 256)]);
    let mut expected = b"SSID".to_vec();
    expected.resize(32, 0);
    expected.push(3);
    expected.extend_from_slice(b"short");
    expected.resize(98, 0);
    expected.resize(128, 0xFF);
    assert_eq!(
        changed.bytes(Region::new(0x5_1600, 0x5_1680)?)?,
        expected.as_slice()
    );
    list.clear(3)?;
    list.store(&mut changed)?;
    let mut empty = hex(NO_NETWORK)?;
    empty.truncate(98);
    empty.resize(128, 0xFF);
    assert_eq!(
        changed.bytes(Region::new(0x5_1600, 0x5_1680)?)?,
        empty.as_slice(),
        "clearing restores the empty fields and keeps the unknown bytes"
    );

    assert_eq!(
        AccessPoint::new("x", AccessPointSecurity::Open, &"a".repeat(65), true),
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
    assert!(!network.is_enabled(), "only the value 1 enables a network");
    network.set_password("another")?;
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
    let first = list.get(0).ok_or("slot 0")?;
    assert_eq!(first.name(), "Test\u{2019}s Laptop");
    assert_eq!(first.address(), [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    assert_eq!(first.flags(), [0x00, 0x00, 0x30, 0x01, 0x0e, 0, 0, 0, 0, 0]);
    assert_eq!(first.class(), 0x000e_0130);
    assert_eq!(list.iter().collect::<Vec<_>>(), [(0, first)]);
    for slot in 1..11 {
        assert_eq!(list.get(slot), None, "slot {slot}");
    }

    let mut again = memory.clone();
    list.store(&mut again)?;
    assert!(again == memory, "what was read is stored as it was");

    let mut bad = memory;
    let bytes = bad.bytes_mut(Region::new(0x5_1224, 0x5_1248)?)?;
    *bytes.get_mut(1).ok_or("a byte of the name")? = 0xFE;
    *bytes.get_mut(20).ok_or("a byte of the address")? = 0x00;
    assert!(matches!(
        PairedDeviceList::read(&bad),
        Err(PairedDeviceError::Entry { slot: 1, .. })
    ));
    let standard = radio(&[], &[])?;
    assert!(matches!(
        PairedDeviceList::read(&standard),
        Err(PairedDeviceError::NotRead(_))
    ));
    Ok(())
}

#[test]
fn a_paired_device_is_stored_in_its_slot() -> TestResult {
    let flags = [0x00, 0x00, 0x30, 0x01, 0x0e, 0, 0, 0, 0, 0];
    let mut device = PairedDevice::new("Headset", [0x00, 0x11, 0x22, 0x33, 0x44, 0x55], flags)?;
    assert_eq!(device.name(), "Headset");
    assert_eq!(device.address(), [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    assert_eq!(device.flags(), flags);
    device.set_name("Test\u{2019}s Laptop")?;

    // The bytes after the tenth slot are kept.
    let before = radio(&[PAIRED_DEVICE_LIST], &[(0x5_1368, 0x77)])?;
    let mut list = PairedDeviceList::default();
    list.set(9, device.clone())?;
    let mut after = before.clone();
    list.store(&mut after)?;
    assert_eq!(
        pages(&before.replacements(&after)?),
        [(0x5_1200, 256), (0x5_1300, 256)]
    );
    let mut expected = vec![0xFF; 9 * 36];
    expected.extend(hex(DEVICE)?);
    expected.push(0x77);
    expected.resize(0x200, 0);
    assert_eq!(after.bytes(PAIRED_DEVICE_LIST)?, expected.as_slice());
    assert_eq!(PairedDeviceList::read(&after)?, list);
    list.clear(9)?;
    assert_eq!(list, PairedDeviceList::default());

    assert_eq!(
        list.set(10, device.clone()),
        Err(PairedDeviceError::SlotOutOfRange { slot: 10 })
    );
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
fn the_copies_of_the_reflector_address_are_read_and_stored() -> TestResult {
    let mut url = REFLECTORS.as_bytes().to_vec();
    url.resize(96, 0);
    let places = [0x5_1A01, 0x5_1B01, 0x5_1C01];
    let memory = Configuration::from_d750(&file(0xFF, &places.map(|place| (place, &*url)))?)?;
    let mut copies = ReflectorHostsUrlCopies::read(&memory)?;
    assert_eq!(copies.iter().collect::<Vec<_>>(), [REFLECTORS; 3]);
    let mut again = memory.clone();
    copies.store(&mut again)?;
    assert!(again == memory, "what was read is stored as it was");

    for index in 0..3 {
        copies.set(index, "http://example.com/hosts.txt")?;
    }
    let mut changed = memory.clone();
    copies.store(&mut changed)?;
    assert_eq!(
        pages(&memory.replacements(&changed)?),
        [(0x5_1A00, 256), (0x5_1B00, 256), (0x5_1C00, 256)]
    );
    let mut url = b"http://example.com/hosts.txt".to_vec();
    url.resize(96, 0);
    for place in places {
        let copy = changed.bytes(Region::new(place - 1, place + 97)?)?;
        assert_eq!(copy, [&[0xFF], url.as_slice(), &[0xFF]].concat());
    }
    assert!(matches!(
        copies.set(0, &"x".repeat(97)),
        Err(ReflectorHostsUrlError::InvalidUrl { .. })
    ));
    assert_eq!(
        copies.set(3, "http://example.com/"),
        Err(ReflectorHostsUrlError::IndexOutOfRange { index: 3 })
    );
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
    assert!(configuration.covers(REFLECTOR_HOSTS_URL_COPIES));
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
    let current = radio(&[PAIRED_DEVICE_LIST, ACCESS_POINT_LIST], &[])?;
    let saved = Configuration::from_d750(&file(
        0,
        &[
            (0x40, &[0x31]),
            (0x5_1200, &[0xAA]),
            (0x5_1480, &[0xBB]),
            (0x5_1A00, &[0xCC]),
        ],
    )?)?;
    // The addresses of the reflector list lie among the settings of PM Off.
    let always = [(0x40, 0x00, 0x31), (0x5_1A00, 0x00, 0xCC)];
    let devices = (0x5_1200, 0x00, 0xAA);
    let networks = (0x5_1480, 0x00, 0xBB);
    for (extras, others) in [
        (vec![], vec![]),
        (vec![RestoreExtra::PairedDevices], vec![devices]),
        (vec![RestoreExtra::AccessPoints], vec![networks]),
        (
            vec![RestoreExtra::AccessPoints, RestoreExtra::PairedDevices],
            vec![devices, networks],
        ),
    ] {
        let plan = RestorePlan::new(&current, &saved, &extras)?;
        let mut expected = [&always, others.as_slice()].concat();
        expected.sort_unstable();
        assert_eq!(changes(&plan), expected, "{extras:?}");
        let written: Vec<(u32, usize)> = expected
            .iter()
            .map(|(address, ..)| if *address == 0x40 { 0x38 } else { *address })
            .map(|page| (page, if page == 0x38 { 200 } else { 256 }))
            .collect();
        assert_eq!(pages(plan.replacements()), written, "{extras:?}");
    }
    Ok(())
}

#[test]
fn dv_host_parses_tab_space_and_comma_separators_and_round_trips() -> TestResult {
    let entries: Vec<ReflectorHostEntry> =
        parse_dv_host(b"# comment\nREF001\t192.0.2.1\nREF002, 192.0.2.2\nREF003 192.0.2.3\r\n\n")?;
    assert_eq!(entries.len(), 3);
    assert_eq!(
        entries.first().ok_or("missing entry 0")?.reflector(),
        "REF001"
    );
    assert_eq!(
        entries.first().ok_or("missing entry 0")?.address(),
        &HostAddress::Ip("192.0.2.1".parse::<IpAddr>()?)
    );
    assert_eq!(
        entries.get(1).ok_or("missing entry 1")?.reflector(),
        "REF002"
    );
    assert_eq!(
        entries.get(2).ok_or("missing entry 2")?.reflector(),
        "REF003"
    );
    let written = write_dv_host(&entries)?;
    assert_eq!(
        written,
        b"REF001\t192.0.2.1\nREF002\t192.0.2.2\nREF003\t192.0.2.3\n"
    );
    let reread: Vec<ReflectorHostEntry> = parse_dv_host(&written)?;
    assert_eq!(reread, entries);
    let mut utf16 = vec![0xFF, 0xFE];
    for unit in "REF001 192.0.2.1\n".encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    let from_utf16: Vec<ReflectorHostEntry> = parse_dv_host(&utf16)?;
    assert_eq!(from_utf16.len(), 1);
    assert_eq!(
        from_utf16
            .first()
            .ok_or("missing UTF-16 entry")?
            .reflector(),
        "REF001"
    );
    let repeaters: Vec<RepeaterHostEntry> = parse_dv_host(b"JA1ABC\t2001:db8::1\n")?;
    assert_eq!(repeaters.len(), 1);
    assert_eq!(
        repeaters.first().ok_or("missing repeater")?.callsign(),
        "JA1ABC"
    );
    assert_eq!(
        repeaters.first().ok_or("missing repeater")?.address(),
        &HostAddress::Ip("2001:db8::1".parse::<IpAddr>()?)
    );
    let hostnames: Vec<ReflectorHostEntry> =
        parse_dv_host(b"REF001\tref001.dstargateway.org\nCCS701 ccs701.xreflector.net\n")?;
    assert_eq!(hostnames.len(), 2);
    assert_eq!(
        hostnames
            .first()
            .ok_or("missing hostname entry")?
            .hostname(),
        Some("ref001.dstargateway.org")
    );
    let written_hostnames = write_dv_host(&hostnames)?;
    assert_eq!(
        parse_dv_host::<ReflectorHostEntry>(&written_hostnames)?,
        hostnames
    );
    let written = write_dv_host(&repeaters)?;
    assert_eq!(written, b"JA1ABC\t2001:db8::1\n");
    assert_eq!(parse_dv_host::<RepeaterHostEntry>(&written)?, repeaters);
    assert!(matches!(
        parse_dv_host::<ReflectorHostEntry>(b"REF001\n"),
        Err(DvHostError::FieldCount { line: 1, fields: 1 })
    ));
    assert!(matches!(
        parse_dv_host::<ReflectorHostEntry>(b"REF001 bad!host\n"),
        Err(DvHostError::InvalidAddress { line: 1, .. })
    ));
    assert!(matches!(
        parse_dv_host::<ReflectorHostEntry>(b"REF\x01 192.0.2.1\n"),
        Err(DvHostError::InvalidKey { line: 1, .. })
    ));
    assert!(matches!(
        parse_dv_host::<ReflectorHostEntry>(b"\xFF"),
        Err(DvHostError::InvalidUtf8(_))
    ));
    assert!(matches!(
        parse_dv_host::<ReflectorHostEntry>(b"\xFF\xFE\x01"),
        Err(DvHostError::InvalidUtf16)
    ));
    assert!(matches!(
        ReflectorHostEntry::new("REF,001", HostAddress::Ip("192.0.2.1".parse::<IpAddr>()?)),
        Err(DvHostError::InvalidEntryKey { .. })
    ));
    let raw = RawEntry {
        key: String::new(),
        address: HostAddress::Ip("192.0.2.1".parse()?),
    };
    assert!(matches!(
        write_dv_host(&[raw]),
        Err(DvHostError::InvalidEntryKey { .. })
    ));
    Ok(())
}

struct RawEntry {
    key: String,
    address: HostAddress,
}

impl DvHostEntry for RawEntry {
    fn key(&self) -> &str {
        &self.key
    }

    fn address(&self) -> &HostAddress {
        &self.address
    }

    fn from_parts(key: &str, address: HostAddress) -> Result<Self, DvHostError> {
        Ok(Self {
            key: key.to_owned(),
            address,
        })
    }
}

#[test]
fn no_debug_text_or_error_shows_a_password() -> TestResult {
    let password = "correct horse";
    let network = AccessPoint::new("Cafe", AccessPointSecurity::Sae, password, true)?;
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
        "AccessPoint { ssid: \"Cafe\", security: Sae, enabled: true, .. }"
    );
    let wrong = 0x5_1580 + 33 + u32::try_from(password.len())?;
    memory
        .bytes_mut(Region::new(wrong, wrong + 1)?)?
        .copy_from_slice(&[0x07]);
    let error = AccessPointList::read(&memory).err().ok_or("error")?;
    assert_eq!(
        error,
        AccessPointError::Entry {
            slot: 2,
            source: Box::new(AccessPointError::InvalidPassword)
        }
    );
    assert!(!error.to_string().contains(password), "{error}");
    Ok(())
}
