use std::collections::BTreeMap;

use kenwood_schema::{CodecSpec, DecodedFieldValue};

use super::*;
use crate::settings::fixture::{factory, other_values, stored, with_one_band};
use crate::settings::rules::{HIDDEN_PTT_BAND, RULES};
use crate::settings::view::one_band_shown;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// `settings` with `changes` stored without any check.
fn holding(
    settings: &Settings,
    changes: &[Change],
) -> Result<Settings, Box<dyn std::error::Error>> {
    Ok(Settings::new(stored(settings.configuration(), changes)?)?)
}

/// Why `changes` are refused.
fn refusal(
    settings: &Settings,
    changes: impl IntoIterator<Item = Change>,
) -> Result<String, &'static str> {
    match settings.plan(changes) {
        Ok(_) => Err("the plan was accepted"),
        Err(error) => Ok(error.to_string()),
    }
}

#[test]
fn a_plan_says_what_changes_and_how_to_undo_it() -> TestResult {
    let settings = factory()?;
    let plan = settings.plan([
        Setting::BeepVolume.to("Level 3")?,
        Setting::AprsMyCallsign.to("n0call-9")?,
        Setting::Beep.to("On")?,
        Setting::BeepVolume.to("Level 1")?.in_profile(Profile::Pm1),
        Setting::RepeaterId.to("N0CALL")?,
    ])?;
    let lines: Vec<String> = plan.changed().iter().map(ToString::to_string).collect();
    assert_eq!(
        lines,
        [
            "Menu 921 Beep Volume: Level 5 -> Level 3",
            "Menu 500 APRS My Callsign: \"NOCALL\" -> \"N0CALL-9\"",
            "Menu 921 Beep Volume in PM1: Level 5 -> Level 1",
            "Menu 145 Repeater ID: \"\" -> \"N0CALL\"",
        ],
        "the beep was already on"
    );
    let undo: Vec<String> = plan.undo().iter().map(ToString::to_string).collect();
    assert_eq!(
        undo,
        [
            "Menu 921 Beep Volume in PM Off: Level 5",
            "Menu 500 APRS My Callsign in PM Off: \"NOCALL\"",
            "Menu 921 Beep Volume in PM1: Level 5",
            "Menu 145 Repeater ID: \"\"",
        ]
    );
    assert_eq!(plan.after().get(Setting::BeepVolume), "Level 3");
    assert_eq!(settings.get(Setting::BeepVolume), "Level 5");
    let back = plan.after().plan(plan.undo())?;
    assert_eq!(settings.differences(back.after()), []);
    Ok(())
}

#[test]
fn a_plan_writes_only_the_pages_it_changes() -> TestResult {
    let settings = factory()?;
    let plan = settings.plan([Setting::BeepVolume.to("Level 3")?])?;
    let [only] = plan.replacements() else {
        return Err("one page holds the beep volume".into());
    };
    let changed: Vec<(usize, u8, u8)> = only
        .expected()
        .iter()
        .zip(only.replacement())
        .enumerate()
        .filter(|(_, (before, after))| before != after)
        .map(|(offset, (before, after))| (offset, *before, *after))
        .collect();
    let field = crate::memory::MenuFieldId::RADIO_BEEP_VOLUME
        .field()
        .descriptor;
    let offset = field.address(Some(Profile::PmOff))?.as_usize() - only.page().address().as_usize();
    assert_eq!(changed, [(offset, 4, 2)], "Level 1 is stored as 0");
    let nothing = settings.plan([Setting::BeepVolume.to("Level 5")?])?;
    assert_eq!(nothing.replacements(), []);
    assert_eq!(nothing.changed(), []);
    assert_eq!(settings.plan([])?.after(), &settings);
    Ok(())
}

/// Whether the pages with `region` are compared before anything is written.
fn compares(plan: &Plan, region: Region) -> bool {
    let guarded = plan.guarded_replacements();
    let guarded: Vec<Page> = guarded.iter().map(PageReplacement::page).collect();
    let pages = pages_holding(&[region]);
    pages.iter().all(|page| guarded.contains(page))
}

/// The same for those with a setting.
fn relies_on(plan: &Plan, setting: Setting, profile: Profile) -> bool {
    places(setting, profile).all(|(region, _)| compares(plan, region))
}

/// A plan made from an old backup has to fail when the radio was changed since,
/// so it names every page that it was decided on.
#[test]
fn a_plan_names_the_pages_it_relies_on() -> TestResult {
    let settings = factory()?;
    let plan = settings.plan([
        Setting::BeepVolume.to("Level 3")?,
        Setting::AprsMyCallsign
            .to("N0CALL-9")?
            .in_profile(Profile::Pm2),
    ])?;
    assert_eq!(plan.replacements().len(), 2);
    for replacement in plan.guarded_replacements() {
        assert_eq!(
            plan.replacements().contains(replacement),
            replacement.expected() != replacement.replacement(),
            "{replacement:?}"
        );
    }
    assert!(relies_on(&plan, Setting::BeepVolume, Profile::PmOff));
    assert!(relies_on(&plan, Setting::AprsMyCallsign, Profile::Pm2));
    assert!(relies_on(&plan, Setting::ActiveProfile, Profile::PmOff));
    assert!(compares(&plan, MEMORY_FORMAT));

    let same = settings.plan([Setting::Beep.to("On")?])?;
    assert_eq!(same.replacements(), []);
    assert!(relies_on(&same, Setting::Beep, Profile::PmOff));
    let route = settings.plan([Setting::DvGatewayInterface.to("USB (Panel)")?])?;
    assert!(relies_on(
        &route,
        Setting::DvGatewayTerminalMode,
        Profile::PmOff
    ));
    // What decides together whether a port takes commands.
    for (change, others) in [
        (
            Setting::DvGatewayMode.to("Direct Mode")?,
            &[Setting::DvGatewayInterface, Setting::ControlBand][..],
        ),
        (
            Setting::DvGatewayInterface.to("USB (Panel)")?,
            &[Setting::DvGatewayMode, Setting::ControlBand],
        ),
        (
            Setting::ControlBand.to("A Band")?,
            &[Setting::DvGatewayMode, Setting::DvGatewayInterface],
        ),
        (
            Setting::DvInterface.to("Bluetooth")?,
            &[Setting::DvDataMode],
        ),
        (
            Setting::DvDataMode.to("On")?.allow_transmit(),
            &[Setting::DvInterface],
        ),
        (Setting::KissInterface.to("Bluetooth")?, &[Setting::TncMode]),
        (Setting::TncMode.to("Off")?, &[Setting::KissInterface]),
    ] {
        let setting = change.setting();
        let plan = settings.plan([change])?;
        for other in others {
            let is_named = relies_on(&plan, *other, Profile::PmOff);
            assert!(is_named, "{setting} without {other}");
        }
        if others.contains(&Setting::ControlBand) {
            assert!(
                compares(&plan, one_band_shown(Profile::PmOff)),
                "{setting} without the display"
            );
        }
    }
    // The two share a page, so what a plan names does not show it.
    assert!(related(Setting::TrackLog).any(|setting| setting == Setting::BuiltInGps));
    let scan = settings.plan([Setting::PriorityScan.to("Off")?])?;
    assert!(compares(&scan, priority_flag()));
    let limit = settings.plan([Setting::AprsPositionLimit.to("100 miles")?])?;
    assert!(relies_on(
        &limit,
        Setting::SpeedDistanceUnits,
        Profile::PmOff
    ));
    let recall = settings.plan([Setting::ActiveProfile.to("PM1")?])?;
    for brought in [
        Setting::Vox,
        Setting::UsbFunction,
        Setting::DvGatewayMode,
        Setting::DvInterface,
    ] {
        // What the profile brings is news only where the other did not have it.
        for profile in [Profile::PmOff, Profile::Pm1] {
            assert!(
                relies_on(&recall, brought, profile),
                "{brought} in {profile}"
            );
        }
    }
    for role in BAND_ROLES {
        assert!(relies_on(&recall, role, Profile::Pm1), "{role}");
    }
    Ok(())
}

/// Whatever is stored for one setting leaves every other setting, and the other
/// profiles, as they are.
#[test]
fn no_two_settings_share_a_bit() -> TestResult {
    let mut owners = BTreeMap::new();
    for setting in Setting::ALL {
        let profiles = if setting.is_per_profile() {
            &Profile::ALL[..]
        } else {
            &[Profile::PmOff]
        };
        for profile in profiles {
            for field in setting.spec().kind.fields() {
                let start = field.address(Some(*profile))?.as_usize();
                let mask = match field.codec.spec() {
                    CodecSpec::BitBool { mask } | CodecSpec::BitField { mask, .. } => mask,
                    _ => 0xFF,
                };
                for address in start..start + field.codec.encoded_len() {
                    for bit in (0..8).filter(|bit| mask & (1 << bit) != 0) {
                        let owner = owners.insert((address, bit), (*setting, *profile));
                        assert_eq!(owner, None, "{setting} in {profile} at {address:#x}");
                    }
                }
            }
        }
    }
    Ok(())
}

/// Every setting at once takes a value it did not hold, a different one in
/// every other profile, and holds it afterwards.
#[test]
fn every_setting_takes_and_keeps_another_value() -> TestResult {
    let settings = factory()?;
    let changes = other_values(&settings)?;
    let all = holding(&settings, &changes)?;
    for change in &changes {
        let profile = change.profile().unwrap_or(Profile::PmOff);
        assert_eq!(
            all.stored(change.setting(), profile),
            change.stored,
            "{change}"
        );
    }
    Ok(())
}

#[test]
fn a_value_with_an_effect_has_to_be_allowed() -> TestResult {
    let settings = factory()?;
    assert_eq!(
        refusal(&settings, [Setting::Vox.to("On (AF)")?])?,
        "Menu 150 VOX: with On (AF) the radio may transmit by itself or call for help; \
         Change::allow_transmit accepts that"
    );
    assert_eq!(
        refusal(
            &settings,
            [Setting::UsbFunction.to("Mass Storage")?.allow_transmit()]
        )?,
        "Menu 980 USB Function: with Mass Storage the computer can lose the radio until this is \
         changed back at the radio; Change::allow_disconnect accepts that"
    );
    // Each permission allows one effect only.
    assert!(
        refusal(&settings, [Setting::Vox.to("On (AF)")?.allow_disconnect()])?
            .contains("allow_transmit"),
        "losing the radio is not transmitting"
    );
    for change in [
        Setting::Vox.to("On (AF)")?.allow_transmit(),
        Setting::Vox.to("Off")?,
        Setting::UsbFunction.to("Mass Storage")?.allow_disconnect(),
        Setting::DvDataMode.to("On")?.allow_transmit(),
        Setting::DvGatewayMode.to("Direct Mode")?,
        Setting::DvGatewayMode
            .to("Terminal Mode")?
            .allow_disconnect(),
    ] {
        let _plan = settings.plan([change])?;
    }
    // The permission belongs to one change, and the undo of such a value needs
    // its own.
    let on = settings.plan([Setting::Vox.to("On (AF)")?.allow_transmit()])?;
    let off = on.after().plan(on.undo())?;
    assert!(
        matches!(
            off.after().plan(off.undo()),
            Err(PlanError::NotAllowed {
                setting: Setting::Vox,
                effect: Effect::Transmits,
                ..
            })
        ),
        "{off:?}"
    );
    Ok(())
}

/// The operation panel gives these addresses to a shell.
#[test]
fn an_address_for_a_shell_has_to_be_allowed() -> TestResult {
    let settings = factory()?;
    let commands = "http://example.com/a;b";
    let address = Setting::ReflectorHostsUrl.to(commands)?;
    let others = address.clone().allow_transmit().allow_disconnect();
    assert_eq!(
        refusal(&settings, [others])?,
        "Reflector Hosts URL: with \"http://example.com/a;b\" the operation panel can run a \
         part of the text as a command; Change::allow_shell_commands accepts that"
    );
    for setting in [
        Setting::ReflectorHostsUrl,
        Setting::ReflectorHostsUrl2,
        Setting::RepeaterHostsUrl,
        Setting::RepeaterHostsUrl2,
    ] {
        let _plain = settings.plan([setting.to("http://example.com/a")?])?;
        let there = settings.plan([setting.to(commands)?.allow_shell_commands()])?;
        let back = there.after().plan(there.undo())?;
        let again = refusal(back.after(), back.undo())?;
        assert!(again.contains("Change::allow_shell_commands"), "{again}");
    }

    let recall = || Setting::ActiveProfile.to("PM1");
    let held = holding(&settings, &[address.in_profile(Profile::Pm1)])?;
    assert_eq!(
        refusal(&held, [recall()?])?,
        "PM1 sets Reflector Hosts URL to \"http://example.com/a;b\": then the operation panel \
         can run a part of the text as a command; Change::allow_shell_commands accepts that"
    );
    let _allowed = held.plan([recall()?.allow_shell_commands()])?;
    // No change can have such a time server, but the memory can.
    let mut server = Setting::NtpServer.to("a")?.in_profile(Profile::Pm1);
    server.stored = vec![DecodedFieldValue::Text("a;b".to_owned())];
    let held = holding(&settings, &[server])?;
    let refused = refusal(&held, [recall()?])?;
    assert!(refused.starts_with("PM1 sets Menu 952"), "{refused}");
    let _allowed = held.plan([recall()?.allow_shell_commands()])?;
    Ok(())
}

#[test]
fn a_list_that_contradicts_itself_is_refused() -> TestResult {
    let settings = factory()?;
    for second in [
        Setting::Beep.to("On")?,
        // PM Off is the profile in use.
        Setting::Beep.to("On")?.in_profile(Profile::PmOff),
    ] {
        assert_eq!(
            refusal(&settings, [Setting::Beep.to("Off")?, second])?,
            "Menu 920 Beep is listed twice"
        );
    }
    let _both = settings.plan([
        Setting::Beep.to("Off")?,
        Setting::Beep.to("Off")?.in_profile(Profile::Pm1),
    ])?;
    assert_eq!(
        refusal(
            &settings,
            [Setting::RepeaterId.to("N0CALL")?.in_profile(Profile::Pm1)]
        )?,
        "Menu 145 Repeater ID holds one value for the whole radio; name no profile for it"
    );
    Ok(())
}

/// A mode that takes a port away has the same effect when it is on already and
/// goes to another port.
#[test]
fn moving_a_mode_to_another_port_has_to_be_allowed() -> TestResult {
    let factory = factory()?;
    let terminal = Setting::DvGatewayMode.to("Terminal Mode")?;
    let to_main = || Setting::DvGatewayInterface.to("USB (Main Unit)");
    let on = holding(&factory, std::slice::from_ref(&terminal))?;
    assert_eq!(
        refusal(&on, [to_main()?.allow_transmit()])?,
        "Menu 986 DV Gateway Interface: with USB (Main Unit) the computer can lose the radio \
         until this is changed back at the radio; Change::allow_disconnect accepts that"
    );
    for (settings, changes) in [
        (&on, vec![to_main()?.allow_disconnect()]),
        // Off, or on only after this: then the mode itself needs the permission.
        (&factory, vec![to_main()?]),
        (&factory, vec![to_main()?, terminal.allow_disconnect()]),
        (&on, vec![to_main()?, Setting::DvGatewayMode.to("Off")?]),
        (&on, vec![to_main()?.in_profile(Profile::Pm1)]),
    ] {
        let _plan = settings.plan(changes)?;
    }

    let data = holding(&factory, &[Setting::DvDataMode.to("On")?])?;
    let to_panel = || Setting::DvInterface.to("USB (Panel)");
    assert!(
        matches!(
            data.plan([to_panel()?]),
            Err(PlanError::NotAllowed {
                setting: Setting::DvInterface,
                effect: Effect::Transmits,
                ..
            })
        ),
        "the radio transmits what a computer writes there"
    );
    let _allowed = data.plan([to_panel()?.allow_transmit()])?;

    // In APRS mode the port of Menu 984 has no packets, so naming another is free.
    let packets_to_panel = || Setting::KissInterface.to("USB (Panel)");
    let kiss = holding(&factory, &[Setting::TncMode.to("KISS")?])?;
    assert!(
        matches!(
            kiss.plan([packets_to_panel()?]),
            Err(PlanError::NotAllowed {
                setting: Setting::KissInterface,
                ..
            })
        ),
        "the port takes no commands then"
    );
    let aprs = holding(&factory, &[Setting::TncMode.to("APRS")?])?;
    let _free = aprs.plan([packets_to_panel()?])?;

    // Data mode is on in every profile, and PM1 names another port for it.
    let elsewhere = holding(&data, &[to_panel()?.in_profile(Profile::Pm1)])?;
    let recall = || Setting::ActiveProfile.to("PM1");
    assert_eq!(
        refusal(&elsewhere, [recall()?])?,
        "PM1 sets Menu 985 DV/DR Interface to USB (Panel): then the radio may transmit by itself \
         or call for help; Change::allow_transmit accepts that"
    );
    let _allowed = elsewhere.plan([recall()?.allow_transmit()])?;
    let _same = data.plan([recall()?])?;
    Ok(())
}

#[test]
fn a_typed_unit_has_to_be_the_one_in_use() -> TestResult {
    let settings = factory()?;
    assert_eq!(
        refusal(&settings, [Setting::AprsPositionLimit.to("100 km")?])?,
        "Menu 550 APRS Position Limit: 100 km is not in the unit that Menu 970 selects, \
         mi/h, mile"
    );
    // The number 100 is stored alike for both, so it is no change here, but it
    // still means another distance.
    let hundred = settings
        .plan([Setting::AprsPositionLimit.to("100 mile")?])?
        .after()
        .clone();
    assert!(
        matches!(
            hundred.plan([Setting::AprsPositionLimit.to("100 km")?]),
            Err(PlanError::Units { .. })
        ),
        "100 mile is not 100 km"
    );
    let both = settings.plan([
        Setting::AprsPositionLimit.to("100 km")?,
        Setting::SpeedDistanceUnits.to("km/h, km")?,
    ])?;
    assert_eq!(both.after().get(Setting::AprsPositionLimit), "100 km");
    let elsewhere = [
        Setting::AprsPositionLimit
            .to("100 km")?
            .in_profile(Profile::Pm1),
        Setting::SpeedDistanceUnits.to("km/h, km")?,
    ];
    assert!(
        matches!(settings.plan(elsewhere), Err(PlanError::Units { .. })),
        "PM1 still uses miles"
    );
    Ok(())
}

/// What a radio holds, the change that breaks a rule there, and the refusal.
type RuleCase = (Vec<Change>, Vec<Change>, &'static str);

/// Changes that set each of `settings` to `value`.
fn all_to(value: &str, settings: &[Setting]) -> Result<Vec<Change>, InvalidValue> {
    settings.iter().map(|setting| setting.to(value)).collect()
}

/// The rules that count how many of a list are on.
fn counting_rule_cases() -> Result<Vec<RuleCase>, InvalidValue> {
    Ok(vec![
        (
            vec![],
            all_to(
                "Off",
                &[
                    Setting::GpsSentenceGga,
                    Setting::GpsSentenceGll,
                    Setting::GpsSentenceGsa,
                    Setting::GpsSentenceGsv,
                    Setting::GpsSentenceRmc,
                    Setting::GpsSentenceVtg,
                ],
            )?,
            "at least one sentence of Menu 405 has to be on",
        ),
        (
            vec![],
            all_to(
                "On",
                &[
                    Setting::DvGpsSentenceGga,
                    Setting::DvGpsSentenceGll,
                    Setting::DvGpsSentenceGsa,
                    Setting::DvGpsSentenceGsv,
                    Setting::DvGpsSentenceRmc,
                ],
            )?,
            "one to four sentences of Menu 631 have to be on",
        ),
        (
            vec![],
            all_to("Off", &[Setting::KeyLockKeys, Setting::KeyLockFrequency])?,
            "at least one lock type of Menu 960 has to be on",
        ),
        (
            all_to("Off", &[Setting::BandAShow118, Setting::BandAShow220])?,
            all_to("Off", &[Setting::BandAShow144, Setting::BandAShow430])?,
            "at least one frequency range of band A has to be on",
        ),
        (
            vec![],
            all_to(
                "Off",
                &[
                    Setting::BandBShow118,
                    Setting::BandBShow144,
                    Setting::BandBShowVhf,
                    Setting::BandBShow200,
                    Setting::BandBShow430,
                    Setting::BandBShowUhf,
                ],
            )?,
            "at least one frequency range of band B has to be on",
        ),
    ])
}

/// The rules about two or three settings.
fn pair_rule_cases() -> Result<Vec<RuleCase>, InvalidValue> {
    let on = |setting: Setting| setting.to("On");
    let off = |setting: Setting| setting.to("Off");
    let hidden = "the PTT band has to be the control band while the display shows one band";
    Ok(vec![
        (vec![], vec![Setting::PttBand.to("B Band")?], hidden),
        (vec![], vec![Setting::ControlBand.to("B Band")?], hidden),
        (
            vec![on(Setting::PriorityScan)?],
            vec![on(Setting::WxAlert)?],
            "WX Alert (Menu 107) and Priority Scan (Menu 134) cannot both be on",
        ),
        (
            vec![],
            vec![on(Setting::PriorityScan)?.in_profile(Profile::Pm3)],
            "PM3: Priority Scan (Menu 134) needs a frequency in the channel Pri",
        ),
        (
            vec![off(Setting::BuiltInGps)?],
            vec![on(Setting::TrackLog)?],
            "Track Log (Menu 410) needs the built-in GPS (Menu 400)",
        ),
        (
            vec![],
            vec![Setting::AprsNetwork.to("Altnet")?],
            "the APRS network Altnet (Menu 591) needs an address",
        ),
        (
            vec![],
            vec![Setting::AprsStoppedSpeed.to(3)?],
            "the APRS stopped speed has to be lower than the moving speed",
        ),
        (
            vec![],
            vec![Setting::AprsMovingSpeed.to(1)?],
            "the APRS stopped speed has to be lower than the moving speed",
        ),
        (
            vec![],
            vec![Setting::AprsSmartBeaconingSlowRate.to("2 min")?],
            "the fast rate (Menu 532) has to be shorter than the slow rate (Menu 531)",
        ),
        (
            vec![],
            vec![Setting::ReflectorHostsUrlSelect.to(2)?],
            "the address that Reflector Hosts URL Number selects cannot be empty",
        ),
        (
            vec![],
            vec![Setting::RepeaterHostsUrl.to("")?],
            "the address that Repeater Hosts URL Number selects cannot be empty",
        ),
        (
            vec![Setting::DvGatewayInterface.to("Bluetooth")?],
            vec![Setting::DvGatewayTerminalMode.to("Repeater TERM Mode")?],
            "Repeater TERM Mode (Menu 670) needs the DV Gateway interface (Menu 986) \
             to be USB (Panel)",
        ),
        (
            vec![],
            vec![off(Setting::PmAutoStore)?],
            "Auto PM Store (Menu 240) belongs to PM1 to PM5",
        ),
    ])
}

#[test]
fn settings_that_exclude_one_another_are_refused() -> TestResult {
    // The rule on the PTT band is about a display that shows one band.
    let factory = with_one_band(&factory()?)?;
    let mut cases = counting_rule_cases()?;
    cases.extend(pair_rule_cases()?);
    for (held, changes, reason) in &cases {
        let settings = holding(&factory, held)?;
        assert_eq!(refusal(&settings, changes.clone())?, *reason);
    }
    for rule in RULES {
        assert!(
            cases
                .iter()
                .any(|(_, _, reason)| reason.ends_with(rule.condition)),
            "no case for {rule:?}"
        );
    }
    Ok(())
}

#[test]
fn settings_that_fit_together_are_accepted() -> TestResult {
    let factory = factory()?;
    let _plan = factory.plan([
        Setting::GpsSentenceGga.to("Off")?,
        Setting::DvGpsSentenceGll.to("On")?,
        Setting::DvGpsSentenceGsa.to("On")?,
        Setting::KeyLockKeys.to("Off")?,
        Setting::WxAlert.to("On")?,
        Setting::AprsNetwork.to("Altnet")?,
        Setting::AprsAltnetAddress.to("MYNET")?,
        Setting::AprsStoppedSpeed.to(4)?,
        Setting::AprsMovingSpeed.to(5)?,
        Setting::AprsSmartBeaconingSlowRate.to("3 min")?,
        Setting::BandAShow144.to("Off")?,
        Setting::TrackLog.to("On")?,
        Setting::RepeaterHostsUrlSelect.to(2)?,
        Setting::RepeaterHostsUrl.to("")?,
        Setting::RepeaterHostsUrl2.to("http://example.com/hosts.txt")?,
        Setting::DvGatewayTerminalMode.to("Repeater TERM Mode")?,
        Setting::PmAutoStore.to("Off")?.in_profile(Profile::Pm1),
    ])?;
    // A radio that breaks a rule already can still be changed elsewhere, and
    // the rule can be satisfied again.
    let broken = holding(
        &factory,
        &[Setting::PriorityScan.to("On")?, Setting::WxAlert.to("On")?],
    )?;
    let _elsewhere = broken.plan([Setting::BeepVolume.to("Level 3")?])?;
    let _repaired = broken.plan([Setting::PriorityScan.to("Off")?])?;
    // The radio lets its user turn the GPS off while the track log is on.
    let recording = holding(&factory, &[Setting::TrackLog.to("On")?])?;
    let _off = recording.plan([Setting::BuiltInGps.to("Off")?])?;
    Ok(())
}

/// The control band goes back whatever the display shows by then. The PTT band
/// follows it when it would be hidden, in the profile in use and in another
/// one.
#[test]
fn an_old_ptt_band_is_not_put_back_when_it_is_hidden() -> TestResult {
    let bands = [("A Band", "B Band"), ("B Band", "A Band")];
    for profile in [Profile::PmOff, Profile::Pm2] {
        let roles = |control: &str, ptt: &str| {
            let changes = [Setting::ControlBand.to(control)?, Setting::PttBand.to(ptt)?];
            Ok::<_, InvalidValue>(changes.map(|change| change.in_profile(profile)))
        };
        let with_one_band = |settings: &Settings| {
            let mut configuration = settings.configuration().clone();
            configuration.put(one_band_shown(profile).start(), &[1])?;
            Ok::<_, Box<dyn std::error::Error>>(Settings::new(configuration)?)
        };
        for (control, ptt) in bands {
            let both_shown = holding(&factory()?, &roles(control, ptt)?)?;
            for meanwhile in [control, ptt] {
                let what = format!("{profile}: {control}, {ptt}, then {meanwhile}");
                let sound = roles(control, control)?;
                let sound = holding(&with_one_band(&both_shown)?, &sound)?;

                let plan = both_shown.plan(roles(meanwhile, meanwhile)?)?;
                let same = plan.after().plan(plan.undo())?;
                assert_eq!(*same.after(), both_shown, "{what}");
                let one_shown = with_one_band(plan.after())?;
                let back = one_shown.plan(plan.undo())?;
                assert_eq!(*back.after(), sound, "{what}, one band shown since");

                // The PTT band was hidden before.
                let hidden = with_one_band(&both_shown)?;
                let plan = hidden.plan(roles(meanwhile, meanwhile)?)?;
                let back = plan.after().plan(plan.undo())?;
                assert_eq!(*back.after(), sound, "{what}, one band shown before");
            }
        }
    }
    Ok(())
}

/// Each profile has its own display, which says nothing about the PTT band of
/// another one.
#[test]
fn the_ptt_band_of_a_profile_with_both_bands_goes_back() -> TestResult {
    let profiles = [Profile::PmOff, Profile::Pm2];
    let everywhere = |ptt: &str| {
        let change = Setting::PttBand.to(ptt)?;
        Ok::<_, InvalidValue>(profiles.map(|profile| change.clone().in_profile(profile)))
    };
    let split = holding(&factory()?, &everywhere("B Band")?)?;
    let plan = split.plan(everywhere("A Band")?)?;
    for shown_alone in profiles {
        let mut configuration = plan.after().configuration().clone();
        configuration.put(one_band_shown(shown_alone).start(), &[1])?;
        let back = Settings::new(configuration)?.plan(plan.undo())?;
        for profile in profiles {
            let expected = if profile == shown_alone {
                "A Band"
            } else {
                "B Band"
            };
            assert_eq!(
                back.after().get_in(Setting::PttBand, profile),
                expected,
                "{profile}, one band shown in {shown_alone}"
            );
        }
    }
    Ok(())
}

/// Only an undo lets the PTT band follow. What somebody asks for is done as it
/// is, or refused.
#[test]
fn a_wanted_ptt_band_is_never_replaced() -> TestResult {
    let split = holding(&factory()?, &[Setting::PttBand.to("B Band")?])?;
    let plan = split.plan(all_to("B Band", &BAND_ROLES)?)?;
    let shown = with_one_band(plan.after())?;
    let mut changes = plan.undo();
    changes.push(Setting::PttBand.to("B Band")?);
    assert_eq!(
        refusal(&shown, changes)?,
        "the PTT band has to be the control band while the display shows one band"
    );
    Ok(())
}

/// The display is no setting, but a copied profile brings it along.
#[test]
fn a_display_that_hides_the_ptt_band_is_refused() -> TestResult {
    let same = factory()?;
    let _none = same.check_changed(&with_one_band(&same)?)?;
    let split = holding(&same, &[Setting::PttBand.to("B Band")?])?;
    let hidden = with_one_band(&split)?;
    let refused = split.check_changed(&hidden);
    assert!(
        matches!(
            refused,
            Err(PlanError::Rule {
                setting: Setting::PttBand,
                profile: None,
                condition: HIDDEN_PTT_BAND,
            })
        ),
        "{refused:?}"
    );
    // It was hidden before, and somebody changes something else.
    let louder = hidden.plan([Setting::BeepVolume.to("Level 7")?])?;
    assert_eq!(hidden.check_changed(louder.after())?.len(), 1);
    Ok(())
}

/// Its display comes with it, and the radio would stop answering when it is to
/// transmit. An undo goes back to it all the same.
#[test]
fn a_profile_that_hides_its_ptt_band_is_not_recalled() -> TestResult {
    let ptt_band = |band: &str| {
        let change = Setting::PttBand.to(band)?;
        Ok::<_, InvalidValue>(change.in_profile(Profile::Pm1))
    };
    let recall = || Setting::ActiveProfile.to("PM1");
    let split = holding(&factory()?, &[ptt_band("B Band")?])?;
    let _both_shown = split.plan([recall()?])?;
    let mut configuration = split.configuration().clone();
    configuration.put(one_band_shown(Profile::Pm1).start(), &[1])?;
    let hidden = Settings::new(configuration)?;
    assert_eq!(
        refusal(&hidden, [recall()?])?,
        "PM1: the PTT band has to be the control band while the display shows one band"
    );
    let _mended = hidden.plan([recall()?, ptt_band("A Band")?])?;

    let in_use = holding(&hidden, &[recall()?])?;
    let left = in_use.plan([Setting::ActiveProfile.to("PM2")?])?;
    let back = left.after().plan(left.undo())?;
    assert_eq!(*back.after(), in_use);
    Ok(())
}

/// The gateway uses band A, but the radio also holds the mode while it shows
/// band B alone. So the mode goes from every value to every other one there,
/// and back.
#[test]
fn a_gateway_mode_changes_and_goes_back_while_band_a_is_hidden() -> TestResult {
    const MODES: [&str; 3] = ["Off", "Direct Mode", "Terminal Mode"];
    let mode = |mode: &str| Ok::<_, InvalidValue>(Setting::DvGatewayMode.to(mode)?.allow_all());
    let bands = |band: &str| all_to(band, &[Setting::ControlBand, Setting::PttBand]);
    let hidden = with_one_band(&holding(&factory()?, &bands("B Band")?)?)?;
    for before in MODES {
        let radio = holding(&hidden, &[mode(before)?])?;
        for after in MODES {
            for band in ["A Band", "B Band"] {
                let mut changes = bands(band)?;
                changes.push(mode(after)?);
                let plan = radio.plan(changes)?;
                let undo = plan.undo().into_iter().map(Change::allow_all);
                let undone = plan.after().plan(undo)?;
                assert_eq!(*undone.after(), radio, "{before}, {after}, {band}");
            }
        }
    }
    Ok(())
}

#[test]
fn letters_beyond_ascii_are_stored_in_the_form_of_the_radio() -> TestResult {
    let factory = factory()?;
    let named = factory.plan([
        Setting::Profile1Name.to("Café")?,
        Setting::Profile2Name.to("Łódź")?,
    ])?;
    let after = named.after();
    let stored = |start, end| after.configuration().bytes(Region::const_new(start, end));
    assert_eq!(stored(0x4_F00A, 0x4_F00F)?, b"Caf\xE9\0");
    assert_eq!(stored(0x4_F01A, 0x4_F021)?, b"\x01\x41\xF3d\x01\x7A\0");
    for (setting, name) in [
        (Setting::Profile1Name, "Café"),
        (Setting::Profile2Name, "Łódź"),
    ] {
        let value = after.get(setting);
        assert_eq!((value.as_str(), value.is_recognized()), (name, true));
    }
    let renamed = after.plan([Setting::Profile2Name.to("HOME")?])?;
    let undo = renamed.undo();
    assert_eq!(renamed.after().plan(undo)?.after(), after);
    Ok(())
}

/// A new radio stores no APRS speed. That counts as 1 knot for the stopped
/// speed and as 3 for the moving speed, and it can be put back.
#[test]
fn an_aprs_speed_can_go_back_to_its_default() -> TestResult {
    let factory = factory()?;
    let speeds = factory.configuration().bytes(Region::const_new(14, 16))?;
    assert_eq!(speeds, [255, 255]);
    assert_eq!(factory.get(Setting::AprsStoppedSpeed), "Default");
    assert_eq!(factory.get(Setting::AprsMovingSpeed), "Default");
    let faster = factory.plan([
        Setting::AprsStoppedSpeed.to(4)?,
        Setting::AprsMovingSpeed.to("9 knots")?,
    ])?;
    let lines: Vec<String> = faster.undo().iter().map(ToString::to_string).collect();
    assert_eq!(
        lines,
        ["APRS Stopped Speed: Default", "APRS Moving Speed: Default"]
    );
    let back = faster.after().plan(faster.undo())?;
    assert_eq!(back.after(), &factory);

    let default = |setting: Setting| setting.to("Default");
    assert!(
        matches!(
            faster.after().plan([default(Setting::AprsMovingSpeed)?]),
            Err(PlanError::Rule { .. })
        ),
        "4 knots is above the default moving speed of 3"
    );
    let _below = factory.plan([Setting::AprsMovingSpeed.to(2)?])?;
    Ok(())
}

#[test]
fn a_profile_is_recalled_with_what_it_brings() -> TestResult {
    let factory = factory()?;
    let recall = || Setting::ActiveProfile.to("PM1");
    let after = factory.plan([recall()?])?.after().clone();
    assert_eq!(after.active_profile(), Profile::Pm1);

    let vox = Setting::Vox.to("On (AF)")?.in_profile(Profile::Pm1);
    let settings = holding(&factory, std::slice::from_ref(&vox))?;
    assert_eq!(
        refusal(&settings, [recall()?])?,
        "PM1 sets Menu 150 VOX to On (AF): then the radio may transmit by itself or call for \
         help; Change::allow_transmit accepts that"
    );
    let _allowed = settings.plan([recall()?.allow_transmit()])?;
    // It is no news when the profile in use does the same.
    let both = holding(&settings, &[Setting::Vox.to("On (AF)")?])?;
    let _same = both.plan([recall()?])?;
    // What holds for the whole radio does not come with the profile.
    let repeater = Setting::RepeaterMode.to("Locked TX:A Band")?;
    let _allowed = factory.plan([recall()?, repeater.allow_transmit()])?;
    // What the same list puts into the profile counts too.
    assert!(
        matches!(
            factory.plan([recall()?, vox.allow_transmit()]),
            Err(PlanError::Recall {
                profile: Profile::Pm1,
                setting: Setting::Vox,
                ..
            })
        ),
        "VOX is on in PM1 when it is recalled"
    );

    for takes_a_port in [
        Setting::UsbFunction.to("Mass Storage")?,
        Setting::DvGatewayMode.to("Terminal Mode")?,
    ] {
        let settings = holding(&factory, &[takes_a_port.in_profile(Profile::Pm1)])?;
        assert!(
            matches!(
                settings.plan([recall()?.allow_transmit()]),
                Err(PlanError::Recall {
                    effect: Effect::Disconnects,
                    ..
                })
            ),
            "the computer would lose the radio"
        );
        let _allowed = settings.plan([recall()?.allow_disconnect()])?;
    }
    let direct = Setting::DvGatewayMode.to("Direct Mode")?;
    let settings = holding(&factory, &[direct.in_profile(Profile::Pm1)])?;
    let _plan = settings.plan([recall()?])?;
    Ok(())
}

#[test]
fn an_unknown_old_value_has_no_undo() -> TestResult {
    let mut odd = Setting::AprsStoppedSpeed.to(0)?;
    odd.stored = vec![DecodedFieldValue::Unsigned(200)];
    let settings = holding(&factory()?, &[odd])?;
    let plan = settings.plan([Setting::AprsStoppedSpeed.to(0)?])?;
    let [only] = plan.changed() else {
        return Err("one setting changes".into());
    };
    assert!(!only.before().is_recognized(), "{only}");
    assert_eq!(plan.undo(), []);
    Ok(())
}

#[test]
fn a_configuration_takes_all_changes_or_none() -> TestResult {
    let original = factory()?;
    let mut memory = original.configuration().clone();
    memory.change_settings([Setting::ActiveProfile.to("PM2")?])?;
    memory.change_settings([
        Setting::BeepVolume.to("Level 7")?,
        Setting::BeepVolume.to("Level 1")?.in_profile(Profile::Pm4),
        Setting::Vox.to("On (AF)")?.allow_transmit(),
    ])?;
    let settings = Settings::new(memory.clone())?;
    let changed: Vec<_> = original
        .differences(&settings)
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        changed,
        [
            "Menu 150 VOX in PM2: Off -> On (AF)",
            "Active Profile: PM Off -> PM2",
            "Menu 921 Beep Volume in PM2: Level 5 -> Level 7",
            "Menu 921 Beep Volume in PM4: Level 5 -> Level 1",
        ],
        "a change goes to the profile in use, unless it names another"
    );

    let before = memory.clone();
    let refused = memory.change_settings([
        Setting::Beep.to("Off")?,
        Setting::AprsPositionLimit.to("100 km")?,
    ]);
    assert!(
        matches!(refused, Err(PlanError::Units { .. })),
        "{refused:?}"
    );
    assert!(memory == before, "the beep is as it was");

    let part = original.configuration().pages().take(1);
    let part = part.map(|(page, bytes)| (page, bytes.to_vec()));
    let mut part = Configuration::from_pages(original.identity().clone(), part)?;
    let missing = part.change_settings([Setting::Beep.to("Off")?]);
    assert!(
        matches!(missing, Err(PlanError::Memory(SettingsError::NotRead(_)))),
        "{missing:?}"
    );
    Ok(())
}
