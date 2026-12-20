use std::collections::BTreeMap;

use super::*;
use crate::error::ValidationError;
use crate::file::{D750File, D750Header, D750Layout};
use crate::radio::Identity;
use crate::types::{FirmwareIdentity, Page, RadioModel, RadioType};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn identity(firmware: &str) -> Result<Identity, ValidationError> {
    identity_of(firmware, "K,2,1")
}

fn identity_of(firmware: &str, radio_type: &str) -> Result<Identity, ValidationError> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new(firmware)?,
        radio_type: RadioType::new(radio_type)?,
    })
}

/// Every page of the standard schedule, zero except the patched bytes.
fn standard(
    firmware: &str,
    patches: &[(u32, u8)],
) -> Result<Configuration, Box<dyn std::error::Error>> {
    let pages = menu_regions()
        .into_iter()
        .flat_map(Region::pages)
        .map(|page| {
            let mut data = vec![0; page.len()];
            for (address, value) in patches {
                if let Some(byte) = address
                    .checked_sub(page.address().as_u32())
                    .and_then(|offset| data.get_mut(usize::try_from(offset).ok()?))
                {
                    *byte = *value;
                }
            }
            (page, data)
        });
    Ok(Configuration::from_pages(identity(firmware)?, pages)?)
}

/// The field `name` of the menu, with the profile and the address of its value
/// in PM Off, or of the one that all profiles share.
fn located(name: &str) -> Result<(MenuFieldId, Option<Profile>, u32), Box<dyn std::error::Error>> {
    let id = MenuFieldId::from_name(name).ok_or("a registry field")?;
    let descriptor = &id.field().descriptor;
    let profile = descriptor.is_per_profile().then_some(Profile::PmOff);
    Ok((id, profile, descriptor.address(profile)?.as_u32()))
}

/// The bytes the plan's replacements change: address, before, after.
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
fn a_restore_writes_every_page_whose_bytes_differ() -> TestResult {
    let current = standard("1.02", &[(0x40, 0x31)])?;
    let target = standard("1.02", &[(0x41, 0x32), (0x1_0010, b'A'), (0x1_0110, b'B')])?;
    let plan = RestorePlan::new(&current, &target, &[])?;
    let pages: Vec<u32> = plan
        .replacements()
        .iter()
        .map(|replacement| replacement.page().address().as_u32())
        .collect();
    assert_eq!(pages, [0x38, 0x1_0000, 0x1_0100], "in address order");
    assert_eq!(
        changes(&plan),
        [
            (0x40, 0x31, 0x00),
            (0x41, 0x00, 0x32),
            (0x1_0010, 0x00, b'A'),
            (0x1_0110, 0x00, b'B')
        ],
        "the bytes that differ"
    );
    assert_eq!(plan.kept(), [], "no setting of the operating modes differs");
    let nothing = RestorePlan::new(&current, &current, &[])?;
    assert_eq!(nothing.replacements(), [], "the radio holds it already");
    Ok(())
}

#[test]
fn the_operating_modes_keep_their_settings() -> TestResult {
    let (bluetooth, bluetooth_profile, bluetooth_address) = located("radio.BluetoothOnOff")?;
    let (gateway, gateway_profile, gateway_address) = located("dv.DvGatewayModeDvGateway")?;
    let (_, _, beep) = located("radio.Beep")?;
    let current = standard(
        "1.02",
        &[(bluetooth_address, 0), (gateway_address, 0), (beep, 1)],
    )?;
    let target = standard(
        "1.02",
        &[(bluetooth_address, 1), (gateway_address, 1), (beep, 0)],
    )?;
    let plan = RestorePlan::new(&current, &target, &[])?;
    assert_eq!(changes(&plan), [(beep, 1, 0)], "another setting changes");
    let kept: Vec<(MenuFieldId, Option<Profile>)> = plan
        .kept()
        .iter()
        .map(|kept| (kept.field(), kept.profile()))
        .collect();
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept.contains(&(bluetooth, bluetooth_profile)), "{kept:?}");
    assert!(kept.contains(&(gateway, gateway_profile)), "{kept:?}");

    let plan = RestorePlan::new(&current, &target, &[RestoreExtra::OperatingModes])?;
    let mut expected = [
        (bluetooth_address, 0, 1),
        (gateway_address, 0, 1),
        (beep, 1, 0),
    ];
    expected.sort_unstable();
    assert_eq!(changes(&plan), expected, "they are restored when asked for");
    assert_eq!(plan.kept(), [], "none keeps its value");
    Ok(())
}

#[test]
fn a_shared_byte_keeps_only_the_bits_of_the_operating_modes() -> TestResult {
    let (_, _, byte) = located("aprs.Ptt")?;
    assert_eq!(located("aprs.Frequency")?.2, byte, "two fields, one byte");
    let current = standard("1.02", &[(byte, 0b00)])?;
    for (saved, kept) in [(0b11, 1), (0b01, 0)] {
        let target = standard("1.02", &[(byte, saved)])?;
        let plan = RestorePlan::new(&current, &target, &[])?;
        assert_eq!(
            changes(&plan),
            [(byte, 0b00, 0b01)],
            "the other bit changes"
        );
        let fields = plan.kept();
        assert_eq!(fields.len(), kept, "{saved:#b} differs in: {fields:?}");
    }
    Ok(())
}

#[test]
fn every_setting_of_the_operating_modes_is_kept_in_every_profile() -> TestResult {
    let mut patches = Vec::new();
    let mut partial = BTreeMap::new();
    let mut kept = 0;
    for id in MenuFieldId::ALL {
        let field = id.field();
        if field.write_policy() != MenuWritePolicy::OperatingMode {
            continue;
        }
        let profiles: &[Option<Profile>] = if field.descriptor.is_per_profile() {
            &Profile::ALL.map(Some)
        } else {
            &[None]
        };
        for profile in profiles.iter().copied() {
            let start = field.descriptor.address(profile)?.as_u32();
            let length = u32::try_from(field.descriptor.codec.encoded_len())?;
            for address in start..start + length {
                patches.push((address, 0xFF));
            }
            let mask = field.descriptor.mask();
            if mask != 0xFF {
                *partial.entry(start).or_insert(0) |= mask;
            }
            kept += 1;
        }
    }
    let current = standard("1.02", &[])?;
    let target = standard("1.02", &patches)?;
    let plan = RestorePlan::new(&current, &target, &[])?;
    assert_eq!(plan.kept().len(), kept, "each field in each profile");
    let changed = changes(&plan);
    assert_ne!(changed, [], "bits beside them change");
    for (address, before, after) in changed {
        let mask = partial
            .get(&address)
            .ok_or_else(|| format!("{address:#X} is no byte that fields share"))?;
        assert_eq!(after & mask, before & mask, "{address:#X}");
    }
    Ok(())
}

/// What a file for the radio type `radio_type` holds, all of it zero but
/// `patches`.
fn d750(
    layout: D750Layout,
    radio_type: &str,
    patches: &[(u32, u8)],
) -> Result<Configuration, Box<dyn std::error::Error>> {
    let header = D750Header::new(layout, &identity_of("1.01", radio_type)?)?;
    let mut image = vec![0; layout.image_size()];
    for (address, value) in patches {
        if let Some(byte) = image.get_mut(usize::try_from(*address)?) {
            *byte = *value;
        }
    }
    Ok(Configuration::from_d750(&D750File::new(header, image)?)?)
}

#[test]
fn a_file_restores_what_a_standard_backup_reads() -> TestResult {
    let current = standard("1.02", &[])?;
    for (layout, version) in [(D750Layout::Program, "1.00"), (D750Layout::Radio, "1.01")] {
        let patches = [
            (0x40, 0x31),
            (0x0, 0xF2),
            (0x4_C010, 0x44),
            (0x6_0000, 0x55),
        ];
        let saved = d750(layout, "K,2,1", &patches)?;
        assert_eq!(
            saved.identity(),
            &identity(version)?,
            "{layout:?}: another version than that of the radio"
        );
        let plan = RestorePlan::new(&current, &saved, &[])?;
        assert_eq!(changes(&plan), [(0x40, 0x00, 0x31)], "{layout:?}");
        assert_eq!(plan.kept(), [], "{layout:?}");
    }
    Ok(())
}

#[test]
fn another_radio_or_firmware_is_refused() -> TestResult {
    let current = standard("1.02", &[])?;
    for saved in [
        standard("1.03", &[])?,
        d750(D750Layout::Program, "E,2,1", &[])?,
        d750(D750Layout::Radio, "K,2,2", &[])?,
    ] {
        let refused = RestorePlan::new(&current, &saved, &[]);
        assert!(
            matches!(
                refused,
                Err(RestoreError::Configuration(
                    ConfigurationError::IdentityMismatch { .. }
                ))
            ),
            "{refused:?}"
        );
    }
    Ok(())
}

/// A standard backup, and what the extras need besides, all of it `fill`.
fn whole(fill: u8, extras: &[RestoreExtra]) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut regions = menu_regions();
    regions.extend(extras.iter().flat_map(|extra| extra.regions()));
    let pages = regions.into_iter().flat_map(Region::pages);
    let pages = pages.map(|page| (page, vec![fill; page.len()]));
    Ok(Configuration::from_pages(identity("1.02")?, pages)?)
}

const EXTRAS: [RestoreExtra; 4] = [
    RestoreExtra::PairedDevices,
    RestoreExtra::AccessPoints,
    RestoreExtra::PositionMemory,
    RestoreExtra::StartupPicture(Profile::Pm2),
];

#[test]
fn an_extra_is_restored_when_it_is_asked_for() -> TestResult {
    let current = whole(0, &EXTRAS)?;
    let places = [
        (0x5_1200, 0x5_1200),
        (0x5_1500, 0x5_1480),
        (315_391, 315_136),
        (905_300, 905_216),
    ];
    let mut saved = current.clone();
    saved.bytes_mut(Region::new(0x40, 0x41)?)?.fill(0x31);
    for (address, _page) in places {
        saved
            .bytes_mut(Region::new(address, address + 1)?)?
            .fill(0x77);
    }
    let without = RestorePlan::new(&current, &saved, &[])?;
    assert_eq!(changes(&without), [(0x40, 0, 0x31)], "none is asked for");
    for (extra, (address, page)) in EXTRAS.into_iter().zip(places) {
        let plan = RestorePlan::new(&current, &saved, &[extra])?;
        assert_eq!(
            changes(&plan),
            [(0x40, 0, 0x31), (address, 0, 0x77)],
            "{extra}"
        );
        let last = plan.replacements().last().ok_or("a second page")?;
        assert_eq!(last.page().address().as_u32(), page, "{extra}");
    }
    let mut expected: Vec<(u32, u8, u8)> = places
        .iter()
        .map(|(address, _page)| (*address, 0, 0x77))
        .collect();
    expected.push((0x40, 0, 0x31));
    expected.sort_unstable();
    let all = RestorePlan::new(&current, &saved, &EXTRAS)?;
    assert_eq!(changes(&all), expected, "all of them, in address order");
    let twice = [EXTRAS, EXTRAS].concat();
    assert_eq!(
        RestorePlan::new(&current, &saved, &twice)?,
        all,
        "an extra that is named twice"
    );
    Ok(())
}

#[test]
fn an_extra_has_to_be_in_both() -> TestResult {
    let whole = whole(0, &EXTRAS)?;
    let standard = standard("1.02", &[])?;
    let filled = d750(D750Layout::Program, "K,2,1", &[])?;
    for (extra, name) in EXTRAS.into_iter().zip([
        "the paired Bluetooth devices",
        "the access points",
        "the position memory",
        "the start-up picture of PM2",
    ]) {
        assert!(!extra.regions().is_empty(), "{extra} has a place");
        for saved in [&standard, &filled] {
            let refused = RestorePlan::new(&whole, saved, &[extra]).err();
            let error = refused.ok_or("an extra that is not held")?;
            assert_eq!(error, RestoreError::NotHeld { extra }, "{name}");
            assert_eq!(
                error.to_string(),
                format!("what is to be restored does not hold {name}"),
                "the error names it"
            );
        }
        let refused = RestorePlan::new(&standard, &whole, &[extra]);
        assert!(
            matches!(refused, Err(RestoreError::RadioNotRead(_))),
            "{name}: {refused:?}"
        );
    }
    Ok(())
}

#[test]
fn less_than_a_standard_backup_is_not_restored() -> TestResult {
    let standard = standard("1.02", &[])?;
    let page = |page: Page| (page, vec![0; page.len()]);
    let pages = menu_regions().into_iter().flat_map(Region::pages);
    let part = Configuration::from_pages(identity("1.02")?, pages.skip(1).map(page))?;
    let missing = NotRead {
        region: Region::new(8, 48)?,
    };
    assert_eq!(
        RestorePlan::new(&standard, &part, &[]),
        Err(RestoreError::Incomplete(missing)),
        "the saved one"
    );
    assert_eq!(
        RestorePlan::new(&part, &standard, &[]),
        Err(RestoreError::RadioNotRead(missing)),
        "the radio's"
    );
    Ok(())
}
