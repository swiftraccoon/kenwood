use kenwood_schema::FieldValue;

use super::*;
use crate::file::{D750Layout, UnreadFill};
use crate::protocol::mcp::regions::menu_regions;
use crate::settings::fixture::{factory, stored};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The memory of `settings`, with `bytes` written at `address`.
fn with_bytes(settings: &Settings, address: u32, bytes: &[u8]) -> Result<Configuration, NotRead> {
    let mut memory = settings.configuration().clone();
    memory.put(address, bytes)?;
    Ok(memory)
}

#[test]
fn a_new_radio_holds_the_factory_defaults() -> TestResult {
    let settings = factory()?;
    assert_eq!(settings.active_profile(), Profile::PmOff);
    let mut undetermined = Vec::new();
    for setting in Setting::ALL {
        for profile in Profile::ALL {
            let Some(default) = setting.factory_default_in(profile) else {
                undetermined.push(*setting);
                continue;
            };
            let value = settings.get_in(*setting, profile);
            // The unit of a distance or a speed depends on Menu 970, so the
            // default leaves it out.
            assert!(
                value == default || value.as_str().starts_with(&format!("{default} ")),
                "{setting} in {profile} is {value:?}"
            );
            assert!(value.is_recognized(), "{setting} in {profile}");
        }
    }
    undetermined.dedup();
    assert_eq!(
        undetermined,
        [
            Setting::TimeZone,
            Setting::SpeedDistanceUnits,
            Setting::AltitudeRainUnits,
            Setting::TemperatureUnit,
        ],
        "what these hold depends on the market"
    );
    assert_eq!(
        Profile::ALL.map(|profile| Setting::PowerOnMessage.factory_default_in(profile)),
        ["HELLO !!", "PM 1", "PM 2", "PM 3", "PM 4", "PM 5"].map(Some)
    );
    assert_eq!(Setting::PowerOnMessage.factory_default(), Some("HELLO !!"));
    assert_eq!(settings.iter().count(), Setting::ALL.len());
    assert!(
        settings
            .iter()
            .any(|(setting, value)| setting == Setting::BeepVolume && value == "Level 5"),
        "the list holds each setting with its value"
    );
    Ok(())
}

/// The default of a distance or a speed has no unit, and what the radio holds
/// is shown with the one that Menu 970 selects.
#[test]
fn only_what_was_changed_differs_from_the_defaults() -> TestResult {
    let new = factory()?;
    assert_eq!(new.differences_from_defaults(), [], "a new radio");
    let units = [Setting::SpeedDistanceUnits
        .to("km/h, km")?
        .in_profile(Profile::Pm1)];
    let metric = Settings::new(stored(new.configuration(), &units)?)?;
    assert_eq!(
        metric.get_in(Setting::TrackLogDistance, Profile::Pm1),
        "0.01 km"
    );
    assert_eq!(
        metric.differences_from_defaults(),
        [],
        "the default of the units depends on the market"
    );

    let changes = [
        Setting::ActiveProfile.to("PM2")?,
        Setting::BeepVolume.to("Level 2")?.in_profile(Profile::Pm2),
        Setting::BeepVolume.to("Level 7")?.in_profile(Profile::Pm5),
        Setting::PowerOnMessage
            .to("HELLO !!")?
            .in_profile(Profile::Pm5),
        Setting::TrackLogDistance
            .to("0.02")?
            .in_profile(Profile::Pm1),
    ];
    let later = Settings::new(stored(metric.configuration(), &changes)?)?;
    let differences: Vec<String> = later
        .differences_from_defaults()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        differences,
        [
            "Active Profile: PM Off -> PM2",
            "Menu 414 Track Log Distance in PM1: 0.01 km -> 0.02 km",
            "Menu 902 Power-on Message in PM5: \"PM 5\" -> \"HELLO !!\"",
            "Menu 921 Beep Volume: Level 5 -> Level 2",
            "Menu 921 Beep Volume in PM5: Level 5 -> Level 7",
        ]
    );
    Ok(())
}

#[test]
fn a_profile_other_than_the_one_in_use_is_read_by_name() -> TestResult {
    let settings = factory()?;
    let changes = [
        Setting::ActiveProfile.to("PM2")?,
        Setting::BeepVolume.to("Level 2")?.in_profile(Profile::Pm2),
        Setting::BeepVolume.to("Level 7")?.in_profile(Profile::Pm5),
    ];
    let settings = Settings::new(stored(settings.configuration(), &changes)?)?;
    assert_eq!(settings.active_profile(), Profile::Pm2);
    let memory = settings.configuration();
    assert_eq!(memory.active_profile()?, Profile::Pm2);
    assert_eq!(settings.get(Setting::ActiveProfile), "PM2");
    assert_eq!(settings.get(Setting::BeepVolume), "Level 2");
    let every = Profile::ALL.map(|profile| settings.get_in(Setting::BeepVolume, profile));
    assert_eq!(
        every.each_ref().map(Value::as_str),
        [
            "Level 5", "Level 5", "Level 2", "Level 5", "Level 5", "Level 7"
        ]
    );
    Ok(())
}

#[test]
fn the_gateway_mode_is_that_of_the_profile_in_use() -> TestResult {
    let settings = factory()?;
    for (word, mode) in [
        ("Off", DvGatewayMode::Off),
        ("Direct Mode", DvGatewayMode::Direct),
        ("Terminal Mode", DvGatewayMode::Terminal),
    ] {
        let change = Setting::DvGatewayMode.to(word)?.in_profile(Profile::Pm2);
        let set = stored(settings.configuration(), &[change])?;
        assert_eq!(
            Settings::new(set.clone())?.dv_gateway_mode(),
            DvGatewayMode::Off,
            "PM2 is not in use"
        );
        let recalled = stored(&set, &[Setting::ActiveProfile.to("PM2")?])?;
        assert_eq!(Settings::new(recalled)?.dv_gateway_mode(), mode);
    }
    Ok(())
}

#[test]
fn the_gateway_callsign_is_the_one_that_menu_651_selects() -> TestResult {
    let new = factory()?;
    assert_eq!(new.dv_gateway_callsign(), None, "a new radio has none");
    assert_eq!(
        new.dv_gateway_callsign_setting(),
        Some(Setting::DvGatewayMyCallsign1),
        "a new radio selects the first one"
    );
    let own = [
        Setting::DvGatewayMyCallsign1,
        Setting::DvGatewayMyCallsign2,
        Setting::DvGatewayMyCallsign3,
        Setting::DvGatewayMyCallsign4,
        Setting::DvGatewayMyCallsign5,
        Setting::DvGatewayMyCallsign6,
    ];
    for (number, own) in (1..).zip(own) {
        let selected = |number: u8| Setting::DvGatewayMyCallsign.to(format!("Callsign {number}"));
        let with = |changes: &[Change]| {
            let memory = stored(new.configuration(), changes)?;
            Ok::<_, Box<dyn std::error::Error>>(Settings::new(memory)?)
        };
        let callsign = own.to("N0CALL B")?;
        let empty = with(&[selected(number)?])?;
        assert_eq!(empty.dv_gateway_callsign(), None, "{own} is empty");
        assert_eq!(empty.dv_gateway_callsign_setting(), Some(own));
        let found = with(&[selected(number)?, callsign.clone()])?.dv_gateway_callsign();
        assert_eq!(found.ok_or("no callsign")?, "N0CALL B", "{own}");
        let other = with(&[selected(number % 6 + 1)?, callsign])?;
        assert_eq!(other.dv_gateway_callsign(), None, "{own} is not selected");
    }
    // The radio stores the spaces of its editor, and does not transmit with them.
    let spaces = with_bytes(&new, 0x5_1008, b"        ")?;
    assert_eq!(Settings::new(spaces)?.dv_gateway_callsign(), None);
    let unknown = Settings::new(with_bytes(&new, 0x5_1001, &[0xFF])?)?;
    assert_eq!(unknown.dv_gateway_callsign_setting(), None);
    assert_eq!(unknown.dv_gateway_callsign(), None);
    Ok(())
}

#[test]
fn the_pages_are_those_that_hold_settings() -> TestResult {
    let pages = Settings::pages();
    assert!(
        pages
            .iter()
            .zip(pages.iter().skip(1))
            .all(|(page, next)| page.end() <= next.address().as_u32()),
        "in address order, none twice"
    );
    let schedule: Vec<Page> = menu_regions().into_iter().flat_map(Region::pages).collect();
    assert!(
        pages.iter().all(|page| schedule.contains(page)),
        "a standard backup holds every page"
    );
    let settings = factory()?;
    let held = settings.configuration().pages();
    let only: Vec<(Page, Vec<u8>)> = held
        .filter(|(page, _)| pages.contains(page))
        .map(|(page, bytes)| (page, bytes.to_vec()))
        .collect();
    assert_eq!(only.len(), pages.len(), "each is a page of the schedule");
    let from_these = Settings::new(Configuration::from_pages(
        settings.identity().clone(),
        only.clone(),
    )?)?;
    assert_eq!(from_these.differences(&settings), []);
    for missing in 0..only.len() {
        let mut rest = only.clone();
        let (page, _) = rest.remove(missing);
        let incomplete = Settings::new(Configuration::from_pages(
            settings.identity().clone(),
            rest,
        )?);
        assert_eq!(
            incomplete.map(|settings| settings.active_profile()),
            Err(SettingsError::NotRead(NotRead {
                region: page.region()
            })),
        );
    }
    Ok(())
}

#[test]
fn memory_with_an_unknown_layout_or_profile_is_refused() -> TestResult {
    let settings = factory()?;
    let layout = Settings::new(with_bytes(&settings, MEMORY_FORMAT.start(), &[1])?);
    assert_eq!(
        layout.map_err(|error| error.to_string()).map(|_| ()),
        Err("the memory has layout 1; this library knows layout 0".to_owned())
    );
    let unknown = with_bytes(&settings, 0x4_F009, &[6])?;
    let profile = unknown.active_profile();
    assert_eq!(
        profile.map_err(|error| error.to_string()),
        Err("the profile in use is stored as 6; PM Off and PM1 to PM5 are 0 to 5".to_owned())
    );
    assert_eq!(
        Settings::new(unknown).map(|_| ()),
        Err(SettingsError::ActiveProfile { stored: 6 })
    );
    let nothing = Configuration::from_pages(settings.identity().clone(), [])?;
    assert_eq!(
        nothing.active_profile(),
        Err(SettingsError::NotRead(NotRead {
            region: profile_in_use()
        }))
    );
    Ok(())
}

#[test]
fn stored_values_without_a_name_are_shown_as_they_are() -> TestResult {
    let settings = factory()?;
    let at = |setting: Setting| {
        setting
            .spec()
            .kind
            .fields()
            .first()
            .map(|field| place(field, Profile::PmOff).start())
            .ok_or("every setting has a field")
    };
    let volume = Settings::new(with_bytes(&settings, at(Setting::BeepVolume)?, &[200])?)?;
    let value = volume.get(Setting::BeepVolume);
    assert_eq!(
        (value.as_str(), value.is_recognized()),
        ("unknown (200)", false)
    );
    let message = at(Setting::PowerOnMessage)?;
    let odd = Settings::new(with_bytes(&settings, message, b"A\x81B\xFFC\0")?)?;
    let value = odd.get(Setting::PowerOnMessage);
    assert_eq!(
        (value.as_str(), value.is_recognized()),
        ("A\u{FFFD}B\u{FF}C", false)
    );
    Ok(())
}

/// The menu of the radio stores these as they were typed there. [`Setting::to`]
/// tidies most of them up and refuses the others.
const TYPED_AT_THE_RADIO: [(Setting, &str); 17] = [
    // A space comes in when the cursor is moved beyond the end.
    (Setting::DvMyCallsign1, "N0CALL "),
    (Setting::DvGatewayMyCallsign1, "N0CALL  "),
    (Setting::DvGatewayRpt1, " W1AW "),
    (Setting::RepeaterId, " N0CALL/R "),
    (Setting::NtpServer, "192.0.2.1 "),
    // The command DC cannot carry the comma.
    (Setting::DvMyCallsign1Memo, "a,\u{e9}"),
    (Setting::AprsPacketPathOthers1, "WIDE1-1,"),
    (Setting::AprsUiDigipeatAliases, "A,B,C,D,E"),
    (Setting::AprsMessageGroups, ",ALL,C*1"),
    (Setting::AprsBulletinGroups, ",WX"),
    (Setting::AprsAutoReplyTo, "N0CALLS*"),
    (Setting::AprsAutoReplyTo, ""),
    (Setting::DvGatewayRpt2, ""),
    (Setting::DvGatewayDeviceName, ""),
    (Setting::NtpServer, ""),
    (Setting::RemoteControlCode, "01"),
    (Setting::ReflectorHostsUrl2, "example.com/hosts.txt"),
];

#[test]
fn a_text_typed_at_the_radio_is_recognized_and_comes_back() -> TestResult {
    let settings = factory()?;
    let mut unknown = Vec::new();
    for (setting, text) in TYPED_AT_THE_RADIO {
        let [field] = setting.spec().kind.fields() else {
            return Err("a text is one field".into());
        };
        let mut memory = settings.configuration().clone();
        memory.set_field(field, Some(Profile::PmOff), FieldValue::Text(text))?;
        let typed = Settings::new(memory)?;
        let value = typed.get(setting);
        assert_eq!(value, text, "{setting}");
        if !value.is_recognized() {
            unknown.push((setting, text));
            continue;
        }

        let differences = settings.differences(&typed);
        let [difference] = differences.as_slice() else {
            return Err("one setting differs".into());
        };
        let change = difference.to_change().ok_or("it can be changed to that")?;
        let changed = settings.plan([change])?;
        assert!(*changed.after() == typed, "{setting} is set to {text:?}");

        let plan = typed.plan([setting.to(settings.get(setting))?])?;
        assert_eq!(plan.after().get(setting), settings.get(setting));
        let back = plan.after().plan(plan.undo())?;
        assert!(*back.after() == typed, "{setting} is {text:?} again");
    }
    assert_eq!(unknown, [], "the radio takes these");
    Ok(())
}

#[test]
fn differences_are_those_of_what_is_stored() -> TestResult {
    let settings = factory()?;
    let changes = [
        Setting::SpeedDistanceUnits.to("km/h, km")?,
        Setting::AprsPositionLimit.to(100)?.in_profile(Profile::Pm1),
        Setting::RepeaterId.to("N0CALL")?,
    ];
    let later = Settings::new(stored(settings.configuration(), &changes)?)?;
    let differences: Vec<String> = settings
        .differences(&later)
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        differences,
        [
            "Menu 145 Repeater ID: \"\" -> \"N0CALL\"",
            "Menu 550 APRS Position Limit in PM1: Off -> 100 mile",
            "Menu 970 Speed, Distance Units: mi/h, mile -> km/h, km",
        ]
    );
    assert_eq!(settings.differences(&settings), []);
    Ok(())
}

#[test]
fn a_saved_file_holds_the_same_settings() -> TestResult {
    let settings = factory()?;
    for layout in [D750Layout::Program, D750Layout::Radio] {
        let file =
            D750File::from_configuration(settings.configuration(), layout, UnreadFill::Erased)?;
        let read = Settings::from_d750(&file.to_bytes())?;
        assert_eq!(settings.differences(&read), []);
    }
    let error = Settings::from_d750(b"no such file");
    assert!(
        matches!(error, Err(SettingsError::File(_))),
        "{:?}",
        error.map(|settings| settings.active_profile())
    );
    Ok(())
}

#[test]
fn a_callsign_set_at_the_radio_is_shown_with_its_ssid() -> TestResult {
    // The radio keeps the SSID apart from a callsign of fewer than six
    // characters; a program may have stored both in one piece.
    for stored in [b"K9ABC\0-15", b"K9ABC-15\0"] {
        let settings = Settings::new(with_bytes(&factory()?, 0x5_2700, stored)?)?;
        assert_eq!(
            settings.get_in(Setting::AprsMyCallsign, Profile::Pm1),
            "K9ABC-15"
        );
        let same = Setting::AprsMyCallsign.to("k9abc-15")?;
        let plan = settings.plan([same.in_profile(Profile::Pm1)])?;
        assert!(plan.changed().is_empty(), "{:?}", plan.changed());
        let other = Setting::AprsMyCallsign.to("W1AW-9")?;
        let plan = settings.plan([other.in_profile(Profile::Pm1)])?;
        let [written] = plan.replacements() else {
            return Err("one page".into());
        };
        assert_eq!(
            written.replacement().get(..9),
            Some(b"W1AW\0\0-9\0".as_slice())
        );
    }
    Ok(())
}
