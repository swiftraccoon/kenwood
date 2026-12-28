use std::collections::HashSet;

use super::*;
use crate::Setting;
use crate::error::ValidationError;
use crate::file::{D750File, D750Header, D750Layout};
use crate::memory::configuration::fixture::filled;
use crate::radio::Identity;
use crate::settings::Accepts;
use crate::settings::fixture::{factory, stored};
use crate::types::{FirmwareIdentity, Page, RadioModel, RadioType};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

fn identity_of(firmware: &str, radio_type: &str) -> Result<Identity, ValidationError> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new(firmware)?,
        radio_type: RadioType::new(radio_type)?,
    })
}

/// A standard backup and `parts`, with `fill` in every byte but two: the layout
/// of the memory is the known one, and PM Off is in use.
fn whole(fill: u8, parts: &[MemoryPart]) -> Result<Settings, TestError> {
    let mut regions = menu_regions();
    regions.extend(parts.iter().flat_map(|part| part.regions()));
    let mut memory = filled(&regions, fill)?;
    for address in [0xA, 0x4_F009] {
        memory.put(address, &[0])?;
    }
    Ok(Settings::new(memory)?)
}

/// `settings` with these bytes at their addresses.
fn with(settings: &Settings, bytes: &[(u32, u8)]) -> Result<Settings, TestError> {
    let mut memory = settings.configuration().clone();
    for &(address, value) in bytes {
        memory.put(address, &[value])?;
    }
    Ok(Settings::new(memory)?)
}

/// A standard backup, zero except these bytes.
fn standard(bytes: &[(u32, u8)]) -> Result<Settings, TestError> {
    with(&whole(0, &[])?, bytes)
}

/// The address of the field `name` of the menu in PM Off.
fn address_of(name: &str) -> Result<u32, TestError> {
    let id = MenuFieldId::from_name(name).ok_or("a registry field")?;
    let region = id.field().descriptor.region(Some(Profile::PmOff))?;
    Ok(region.start())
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

/// The settings that keep their value, as they are shown.
fn kept(plan: &RestorePlan) -> Vec<String> {
    plan.kept().iter().map(ToString::to_string).collect()
}

/// The plan of a restore as [`TmD750::restore`](crate::TmD750::restore) makes
/// it.
fn plan(current: &Settings, saved: &Settings) -> Result<RestorePlan, RestoreError> {
    plan_with(current, saved, &[])
}

/// The same with `parts`.
fn plan_with(
    current: &Settings,
    saved: &Settings,
    parts: &[MemoryPart],
) -> Result<RestorePlan, RestoreError> {
    RestorePlan::new(current, saved, parts, OperatingModes::Keep)
}

#[test]
fn a_restore_writes_every_page_whose_bytes_differ() -> TestResult {
    let current = standard(&[(0x40, 0x31)])?;
    let saved = standard(&[(0x41, 0x32), (0x1_0010, b'A'), (0x1_0110, b'B')])?;
    let plan = plan(&current, &saved)?;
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
    assert_eq!(plan.kept(), [], "every setting gets the saved value");
    let nothing = RestorePlan::new(&current, &current, &[], OperatingModes::Restore)?;
    assert_eq!(nothing.replacements(), [], "the radio holds it already");
    Ok(())
}

#[test]
fn the_radio_keeps_its_own_bytes() -> TestResult {
    let own = [0x1A22, 0x4_CE00, 0x4_CE7F, 0x4_F002];
    let beside = [0x1A21, 0x1A23, 0x4_CDFF, 0x4_CE80, 0x4_F001, 0x4_F003];
    let all = |value: u8| {
        let addresses = own.into_iter().chain(beside);
        standard(
            &addresses
                .map(|address| (address, value))
                .collect::<Vec<_>>(),
        )
    };
    let (current, saved) = (all(1)?, all(2)?);
    // The last two hold settings of the operating modes.
    let [settings @ .., _, _] = beside;
    for (modes, restored) in [
        (OperatingModes::Keep, settings.as_slice()),
        (OperatingModes::Restore, &beside),
    ] {
        let plan = RestorePlan::new(&current, &saved, &[], modes)?;
        let expected = restored.iter().map(|address| (*address, 1, 2));
        assert!(changes(&plan).into_iter().eq(expected), "{modes:?}");
    }
    let before_the_settings = Region::new(0, 8)?;
    assert!(
        !menu_regions()
            .into_iter()
            .chain(MemoryPart::ALL.into_iter().flat_map(MemoryPart::regions))
            .any(|region| region.overlaps(before_the_settings)),
        "byte 6 starts a radio in a special way, and nothing writes it"
    );
    Ok(())
}

#[test]
fn the_operating_modes_keep_their_settings() -> TestResult {
    let bluetooth = address_of("radio.BluetoothOnOff")?;
    let gateway = address_of("dv.DvGatewayModeDvGateway")?;
    let beep = address_of("radio.Beep")?;
    let current = standard(&[(beep, 1)])?;
    let saved = standard(&[(bluetooth, 1), (gateway, 1)])?;
    let plan = plan(&current, &saved)?;
    assert_eq!(changes(&plan), [(beep, 1, 0)], "another setting changes");
    assert_eq!(
        kept(&plan),
        [
            "Menu 650 DV Gateway Mode: Off -> Direct Mode",
            "Menu 930 Bluetooth: Off -> On",
        ]
    );

    let plan = RestorePlan::new(&current, &saved, &[], OperatingModes::Restore)?;
    let mut expected = [(bluetooth, 0, 1), (gateway, 0, 1), (beep, 1, 0)];
    expected.sort_unstable();
    assert_eq!(changes(&plan), expected, "they are restored when asked for");
    assert_eq!(plan.kept(), [], "none keeps its value");
    Ok(())
}

#[test]
fn a_shared_byte_keeps_only_the_bits_of_the_operating_modes() -> TestResult {
    let byte = address_of("aprs.Ptt")?;
    assert_eq!(address_of("aprs.Frequency")?, byte, "two fields, one byte");
    let current = standard(&[(byte, 0b00)])?;
    for (saved, kept) in [(0b11, 1), (0b01, 0)] {
        let plan = plan(&current, &standard(&[(byte, saved)])?)?;
        assert_eq!(
            changes(&plan),
            [(byte, 0b00, 0b01)],
            "the other bit changes"
        );
        let settings = plan.kept();
        assert_eq!(settings.len(), kept, "{saved:#b} differs in: {settings:?}");
    }
    Ok(())
}

#[test]
fn every_setting_of_the_operating_modes_is_kept_in_every_profile() -> TestResult {
    let current = standard(&[])?;
    for id in MenuFieldId::ALL {
        let field = id.field();
        if field.write_policy() != MenuWritePolicy::OperatingMode {
            continue;
        }
        let profiles: &[Profile] = if field.descriptor.is_per_profile() {
            &Profile::ALL
        } else {
            &[Profile::PmOff]
        };
        for profile in profiles.iter().copied() {
            let place = field.descriptor.region(Some(profile))?;
            // PM5, or every bit of another field.
            let value = if id.name() == "pm.PmSelect" {
                5
            } else {
                field.descriptor.mask()
            };
            let bytes: Vec<_> = (place.start()..place.end())
                .map(|address| (address, value))
                .collect();
            let plan = plan(&current, &with(&current, &bytes)?)?;
            assert_eq!(plan.replacements(), [], "{} in {profile}", id.name());
            let [kept] = plan.kept() else {
                return Err(format!("{} in {profile}: {:?}", id.name(), plan.kept()).into());
            };
            let other = (profile != Profile::PmOff).then_some(profile);
            assert_eq!(kept.profile(), other, "{kept}");
        }
    }
    Ok(())
}

/// The memory, and so a backup, holds what the keys APRS, BCON and OBJ have
/// turned on: APRS mode here, KISS mode in PM3, beacons and the object.
#[test]
fn a_backup_of_a_radio_in_aprs_mode_turns_nothing_on() -> TestResult {
    let radio = factory()?;
    let saved = with(&radio, &[(0x5_0198, 1), (0x5_6198, 2), (0xC, 1), (0x21, 1)])?;
    let plan = plan(&radio, &saved)?;
    assert_eq!(plan.replacements(), [], "the radio stays as it is");
    let expected = [
        "TNC Mode: Off -> APRS",
        "TNC Mode in PM3: Off -> KISS",
        "APRS Beacon TX: Off -> On",
        "APRS Object TX: Off -> On",
    ];
    assert_eq!(kept(&plan), expected);
    Ok(())
}

/// A restore cannot ask for permission. So no value that needs it gets into the
/// radio, in whichever setting and profile it was saved.
#[test]
fn a_value_that_needs_permission_is_not_restored() -> TestResult {
    let radio = factory()?;
    let mut effects = HashSet::new();
    for setting in Setting::ALL {
        let names: Vec<&str> = match setting.accepts() {
            Accepts::Switch => vec!["Off", "On"],
            Accepts::Choice(choices) => choices.iter().collect(),
            Accepts::Text(_) => vec!["a;b"; Profile::ALL.len()],
            _ => continue,
        };
        for (name, profile) in names.into_iter().zip(Profile::ALL.into_iter().cycle()) {
            let Ok(change) = setting.to(name) else {
                continue;
            };
            let change = change.in_profile(profile);
            if change.effect().is_none() || radio.get_in(*setting, profile) == name {
                continue;
            }
            effects.extend(change.effect());
            let saved = Settings::new(stored(radio.configuration(), &[change])?)?;
            let plan = plan(&radio, &saved)?;
            assert_eq!(plan.replacements(), [], "{setting}: {name} in {profile}");
            let [kept] = plan.kept() else {
                return Err(format!("{setting}: {name} in {profile}: {:?}", plan.kept()).into());
            };
            assert_eq!((kept.setting(), kept.after().as_str()), (*setting, name));
        }
    }
    assert_eq!(effects.len(), 3, "each kind: {effects:?}");
    Ok(())
}

/// No change can have such a time server, but a file can.
#[test]
fn a_time_server_for_a_shell_is_not_restored() -> TestResult {
    let radio = factory()?;
    let start = address_of("radio.NtpServerAddress")?;
    let server: Vec<(u32, u8)> = (start..).zip(*b"a;b\0").collect();
    let saved = with(&radio, &server)?;
    let plan = plan(&radio, &saved)?;
    assert_eq!(plan.replacements(), [], "the radio keeps its own");
    let [kept] = plan.kept() else {
        return Err(format!("one setting is kept: {:?}", plan.kept()).into());
    };
    assert_eq!(kept.setting(), Setting::NtpServer);
    let asked = RestorePlan::new(&radio, &saved, &[], OperatingModes::Restore)?;
    assert_eq!(asked.kept(), [], "it is restored when asked for");
    Ok(())
}

/// What a file for the radio type `radio_type` holds, all of it zero but
/// `patches`.
fn d750(
    layout: D750Layout,
    radio_type: &str,
    patches: &[(u32, u8)],
) -> Result<Settings, TestError> {
    let header = D750Header::new(layout, &identity_of("1.01", radio_type)?)?;
    let mut image = vec![0; layout.image_size()];
    for (address, value) in patches {
        if let Some(byte) = image.get_mut(usize::try_from(*address)?) {
            *byte = *value;
        }
    }
    let file = D750File::new(header, image)?;
    Ok(Settings::new(Configuration::from_d750(&file)?)?)
}

#[test]
fn a_file_restores_what_a_standard_backup_reads() -> TestResult {
    let current = standard(&[])?;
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
            &identity_of(version, "K,2,1")?,
            "{layout:?}: another version than that of the radio"
        );
        let plan = plan(&current, &saved)?;
        assert_eq!(changes(&plan), [(0x40, 0x00, 0x31)], "{layout:?}");
        assert_eq!(plan.kept(), [], "{layout:?}");
    }
    Ok(())
}

/// A radio that finds the fill of a file in place of the key lock resets its
/// profiles.
#[test]
fn a_restore_takes_a_key_lock_but_no_fill() -> TestResult {
    let locks = |value: u8| [(0x5_0000, value), (0x5_4000, value)];
    let (open, locked) = (standard(&[])?, standard(&locks(1))?);
    let file = d750(D750Layout::Program, "K,2,1", &locks(0xFF))?;
    let shown = |settings: &Settings| {
        [Profile::PmOff, Profile::Pm1, Profile::Pm2]
            .map(|profile| settings.get_in(Setting::KeyLock, profile).to_string())
    };
    assert_eq!(shown(&locked), ["On", "Off", "On"]);
    assert_eq!(shown(&file), ["Off"; 3]);
    for (current, saved, expected) in [
        (&open, &locked, vec![(0x5_0000, 0, 1), (0x5_4000, 0, 1)]),
        (&open, &file, vec![]),
        (&locked, &file, vec![(0x5_0000, 1, 0), (0x5_4000, 1, 0)]),
    ] {
        let plan = plan(current, saved)?;
        assert_eq!(changes(&plan), expected);
        assert_eq!(kept(&plan), [""; 0]);
    }
    Ok(())
}

#[test]
fn another_radio_or_firmware_is_refused() -> TestResult {
    let current = standard(&[])?;
    let memory = current.configuration().pages();
    let updated = Configuration::from_pages(
        identity_of("1.03", "K,2,1")?,
        memory.map(|(page, bytes)| (page, bytes.to_vec())),
    )?;
    for saved in [
        Settings::new(updated)?,
        d750(D750Layout::Program, "E,2,1", &[])?,
        d750(D750Layout::Radio, "K,2,2", &[])?,
    ] {
        let refused = plan(&current, &saved);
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

const PARTS: [MemoryPart; 5] = [
    MemoryPart::PairedDevices,
    MemoryPart::AccessPoints,
    MemoryPart::PositionMemory,
    MemoryPart::ReceivedLists,
    MemoryPart::StartupPicture(Profile::Pm2),
];

#[test]
fn a_part_is_restored_when_it_is_asked_for() -> TestResult {
    let current = whole(0, &PARTS)?;
    let places = [
        (0x5_1200, 0x5_1200),
        (0x5_1500, 0x5_1480),
        (315_391, 315_136),
        (0x1_5105, 0x1_5100),
        (905_300, 905_216),
    ];
    let mut bytes = vec![(0x40, 0x31)];
    bytes.extend(places.map(|(address, _page)| (address, 0x77)));
    let saved = with(&current, &bytes)?;
    let without = plan(&current, &saved)?;
    assert_eq!(changes(&without), [(0x40, 0, 0x31)], "none is asked for");
    for (part, (address, page)) in PARTS.into_iter().zip(places) {
        let plan = plan_with(&current, &saved, &[part])?;
        assert_eq!(
            changes(&plan),
            [(0x40, 0, 0x31), (address, 0, 0x77)],
            "{part}"
        );
        let last = plan.replacements().last().ok_or("a second page")?;
        assert_eq!(last.page().address().as_u32(), page, "{part}");
    }
    let mut expected: Vec<(u32, u8, u8)> = bytes
        .iter()
        .map(|&(address, value)| (address, 0, value))
        .collect();
    expected.sort_unstable();
    let all = plan_with(&current, &saved, &PARTS)?;
    assert_eq!(changes(&all), expected, "all of them, in address order");
    let twice = [PARTS, PARTS].concat();
    assert_eq!(
        plan_with(&current, &saved, &twice)?,
        all,
        "a part that is named twice"
    );
    Ok(())
}

#[test]
fn a_part_has_to_be_in_both() -> TestResult {
    let whole = whole(0, &PARTS)?;
    let standard = standard(&[])?;
    let filled = d750(D750Layout::Program, "K,2,1", &[])?;
    for (part, name) in PARTS.into_iter().zip([
        "the paired Bluetooth devices",
        "the Wi-Fi networks",
        "the position memory",
        "the received stations, messages and calls",
        "the start-up picture of PM2",
    ]) {
        for saved in [&standard, &filled] {
            let refused = plan_with(&whole, saved, &[part]).err();
            let error = refused.ok_or("a part that is not held")?;
            assert_eq!(error, RestoreError::NotHeld { part }, "{name}");
            assert_eq!(
                error.to_string(),
                format!("the saved configuration does not hold {name}"),
                "the error names it"
            );
        }
        let refused = plan_with(&standard, &whole, &[part]);
        assert!(
            matches!(refused, Err(RestoreError::RadioNotRead(_))),
            "{name}: {refused:?}"
        );
    }
    Ok(())
}

/// Security 0 is WPA2. The rest of the slot is empty.
#[test]
fn a_wifi_password_that_may_be_a_command_is_refused() -> TestResult {
    let parts = [MemoryPart::AccessPoints];
    let current = whole(0, &parts)?;
    let password: Vec<(u32, u8)> = (0x5_1521..0x5_1561).map(|place| (place, b';')).collect();
    let saved = with(&current, &password)?;
    let refused = plan_with(&current, &saved, &parts);
    let source = Box::new(AccessPointError::InvalidWpa2Password);
    assert_eq!(
        refused,
        Err(RestoreError::AccessPoints(AccessPointError::Entry {
            slot: 1,
            source
        }))
    );
    let without = plan(&current, &saved)?;
    assert_eq!(without.replacements(), [], "the networks stay");
    Ok(())
}

/// A target point is the slot of a position, which is another one or none when
/// the positions are not restored.
#[test]
fn the_target_points_are_restored_with_the_positions() -> TestResult {
    let parts = [MemoryPart::PositionMemory];
    let current = whole(0xFF, &parts)?;
    let targets: Vec<(u32, u8)> = PositionMemory::target_regions()
        .into_iter()
        .map(Region::start)
        .zip(1..)
        .collect();
    let saved = with(&current, &targets)?;
    assert_eq!(changes(&plan(&current, &saved)?), [], "they stay");
    let expected: Vec<(u32, u8, u8)> = targets
        .into_iter()
        .map(|(address, slot)| (address, 0xFF, slot))
        .collect();
    let plan = plan_with(&current, &saved, &parts)?;
    assert_eq!(changes(&plan), expected);
    Ok(())
}

#[test]
fn a_restored_message_is_not_sent_again() -> TestResult {
    const ORDER: u32 = 0x1_5080;
    const RECORDS: [u32; 3] = [0x1_C000, 0x1_C080, 0x1_C100];
    /// What the first byte of a sent message is.
    const SENT: u8 = 0x1D;
    /// Where it has the transmissions that are left.
    const LEFT: u32 = 18;

    let parts = [MemoryPart::ReceivedLists];
    let empty = whole(0xFF, &parts)?;
    // The messages in slots 2 and 0 were being sent. The one in slot 1 is not in
    // the list any more. The next message gets the number 7.
    let mut bytes = vec![(ORDER, 2), (ORDER + 1, 0), (0x1_50E4, 7)];
    for record in RECORDS {
        bytes.extend([(record, SENT), (record + LEFT, 4)]);
    }
    let saved = with(&empty, &bytes)?;

    let stopped = [RECORDS[0] + LEFT, RECORDS[2] + LEFT];
    let expected: Vec<(u32, u8, u8)> = bytes
        .iter()
        .map(|&(address, value)| {
            let is_stopped = stopped.contains(&address);
            (address, 0xFF, if is_stopped { 0 } else { value })
        })
        .collect();
    let plan = plan_with(&empty, &saved, &parts)?;
    assert_eq!(changes(&plan), expected, "nothing is left to send");

    // The radio has sent the message in slot 2 once more, and lost the other one.
    let radio = with(&saved, &[(ORDER + 1, 0xFF), (RECORDS[2] + LEFT, 3)])?;
    let plan = plan_with(&radio, &saved, &parts)?;
    assert_eq!(
        changes(&plan),
        [(ORDER + 1, 0xFF, 0), (RECORDS[0] + LEFT, 4, 0)],
        "the radio goes on with its message"
    );
    Ok(())
}

#[test]
fn less_than_a_standard_backup_is_not_restored() -> TestResult {
    let standard = standard(&[])?;
    let pages = || menu_regions().into_iter().flat_map(Region::pages);
    let absent = pages()
        .find(|page| !Settings::pages().contains(page))
        .ok_or("a page without settings")?;
    let zero = |page: Page| (page, vec![0; page.len()]);
    let others = pages().filter(|page| *page != absent).map(zero);
    let identity = standard.identity().clone();
    let part = Settings::new(Configuration::from_pages(identity, others)?)?;
    let region = menu_regions()
        .into_iter()
        .find(|region| region.overlaps(absent.region()))
        .ok_or("the region of the page")?;
    let missing = NotRead { region };
    assert_eq!(
        plan(&standard, &part),
        Err(RestoreError::Incomplete(missing)),
        "the saved one"
    );
    assert_eq!(
        plan(&part, &standard),
        Err(RestoreError::RadioNotRead(missing)),
        "the radio's"
    );
    Ok(())
}
