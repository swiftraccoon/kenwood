//! What settings demand of one another.

use super::Setting;
use super::view::Settings;
use crate::types::Profile;

pub(super) const NO_GPS_SENTENCE: &str = "at least one sentence of Menu 405 has to be on";

pub(super) const HIDDEN_PTT_BAND: &str =
    "the PTT band has to be the control band while the display shows one band";

/// The settings that say which band has which role.
pub(super) const BAND_ROLES: [Setting; 2] = [Setting::ControlBand, Setting::PttBand];

/// The sentences of Menu 405.
const GPS_SENTENCES: [Setting; 6] = [
    Setting::GpsSentenceGga,
    Setting::GpsSentenceGll,
    Setting::GpsSentenceGsa,
    Setting::GpsSentenceGsv,
    Setting::GpsSentenceRmc,
    Setting::GpsSentenceVtg,
];

/// The sentences of Menu 631.
const DV_GPS_SENTENCES: [Setting; 7] = [
    Setting::DvGpsSentenceGga,
    Setting::DvGpsSentenceGll,
    Setting::DvGpsSentenceGsa,
    Setting::DvGpsSentenceGsv,
    Setting::DvGpsSentenceRmc,
    Setting::DvGpsSentenceVtg,
    Setting::DvGpsSentenceAprs,
];

/// The lock types of Menu 960.
const LOCK_TYPES: [Setting; 2] = [Setting::KeyLockKeys, Setting::KeyLockFrequency];

/// The frequency ranges of band A.
const BAND_A: [Setting; 4] = [
    Setting::BandAShow118,
    Setting::BandAShow144,
    Setting::BandAShow220,
    Setting::BandAShow430,
];

/// The frequency ranges of band B.
const BAND_B: [Setting; 6] = [
    Setting::BandBShow118,
    Setting::BandBShow144,
    Setting::BandBShowVhf,
    Setting::BandBShow200,
    Setting::BandBShow430,
    Setting::BandBShowUhf,
];

/// The selected web address of the list of reflectors, and the two addresses.
const REFLECTOR_HOSTS: [Setting; 3] = [
    Setting::ReflectorHostsUrlSelect,
    Setting::ReflectorHostsUrl,
    Setting::ReflectorHostsUrl2,
];

/// The selected web address of the list of repeaters, and the two addresses.
const REPEATER_HOSTS: [Setting; 3] = [
    Setting::RepeaterHostsUrlSelect,
    Setting::RepeaterHostsUrl,
    Setting::RepeaterHostsUrl2,
];

/// A condition that the radio or the official program keeps by itself.
#[derive(Debug)]
pub(super) struct Rule {
    /// The settings it is about. A change of any other leaves it alone.
    settings: &'static [Setting],
    /// Other settings that the condition depends on. They may change on their
    /// own, even if the condition fails then.
    depends_on: &'static [Setting],
    /// The condition as a sentence.
    pub(super) condition: &'static str,
    holds: fn(&Settings, Profile) -> bool,
}

pub(super) const RULES: &[Rule] = &[
    Rule {
        settings: &GPS_SENTENCES,
        depends_on: &[],
        condition: NO_GPS_SENTENCE,
        holds: |settings, profile| count_on(settings, &GPS_SENTENCES, profile) >= 1,
    },
    Rule {
        settings: &DV_GPS_SENTENCES,
        depends_on: &[],
        condition: "one to four sentences of Menu 631 have to be on",
        holds: |settings, profile| {
            (1..=4).contains(&count_on(settings, &DV_GPS_SENTENCES, profile))
        },
    },
    Rule {
        settings: &LOCK_TYPES,
        depends_on: &[],
        condition: "at least one lock type of Menu 960 has to be on",
        holds: |settings, profile| count_on(settings, &LOCK_TYPES, profile) >= 1,
    },
    Rule {
        settings: &BAND_A,
        depends_on: &[],
        condition: "at least one frequency range of band A has to be on",
        holds: |settings, profile| count_on(settings, &BAND_A, profile) >= 1,
    },
    Rule {
        settings: &BAND_B,
        depends_on: &[],
        condition: "at least one frequency range of band B has to be on",
        holds: |settings, profile| count_on(settings, &BAND_B, profile) >= 1,
    },
    Rule {
        settings: &BAND_ROLES,
        depends_on: &[],
        condition: HIDDEN_PTT_BAND,
        holds: |settings, profile| !settings.hides_ptt_band(profile),
    },
    Rule {
        settings: &[Setting::WxAlert, Setting::PriorityScan],
        depends_on: &[],
        condition: "WX Alert (Menu 107) and Priority Scan (Menu 134) cannot both be on",
        holds: |settings, profile| {
            count_on(
                settings,
                &[Setting::WxAlert, Setting::PriorityScan],
                profile,
            ) <= 1
        },
    },
    Rule {
        settings: &[Setting::PriorityScan],
        depends_on: &[],
        condition: "Priority Scan (Menu 134) needs a frequency in the channel Pri",
        holds: |settings, profile| {
            !settings.get_in(Setting::PriorityScan, profile).is_on()
                || settings.has_priority_channel()
        },
    },
    Rule {
        // The radio lets its user turn the GPS off while the track log is on.
        settings: &[Setting::TrackLog],
        depends_on: &[Setting::BuiltInGps],
        condition: "Track Log (Menu 410) needs the built-in GPS (Menu 400)",
        holds: |settings, profile| {
            !settings.get_in(Setting::TrackLog, profile).is_on()
                || settings.get_in(Setting::BuiltInGps, profile).is_on()
        },
    },
    Rule {
        settings: &[Setting::AprsNetwork, Setting::AprsAltnetAddress],
        depends_on: &[],
        condition: "the APRS network Altnet (Menu 591) needs an address",
        holds: |settings, profile| {
            settings.get_in(Setting::AprsNetwork, profile) != "Altnet"
                || settings.get_in(Setting::AprsAltnetAddress, profile) != ""
        },
    },
    Rule {
        settings: &[Setting::AprsStoppedSpeed, Setting::AprsMovingSpeed],
        depends_on: &[],
        condition: "the APRS stopped speed has to be lower than the moving speed",
        holds: |settings, profile| {
            let knots = |setting, default| {
                let speed = settings.get_in(setting, profile);
                speed.number().unwrap_or(default)
            };
            knots(Setting::AprsStoppedSpeed, 1.0) < knots(Setting::AprsMovingSpeed, 3.0)
        },
    },
    Rule {
        settings: &[
            Setting::AprsSmartBeaconingSlowRate,
            Setting::AprsSmartBeaconingFastRate,
        ],
        depends_on: &[],
        condition: "the fast rate (Menu 532) has to be shorter than the slow rate (Menu 531)",
        holds: |settings, profile| {
            let time = |setting| settings.get_in(setting, profile).number();
            let slow = time(Setting::AprsSmartBeaconingSlowRate).map(|minutes| minutes * 60.0);
            time(Setting::AprsSmartBeaconingFastRate) < slow
        },
    },
    Rule {
        settings: &REFLECTOR_HOSTS,
        depends_on: &[],
        condition: "the address that Reflector Hosts URL Number selects cannot be empty",
        holds: |settings, profile| selects_an_address(settings, REFLECTOR_HOSTS, profile),
    },
    Rule {
        settings: &REPEATER_HOSTS,
        depends_on: &[],
        condition: "the address that Repeater Hosts URL Number selects cannot be empty",
        holds: |settings, profile| selects_an_address(settings, REPEATER_HOSTS, profile),
    },
    Rule {
        settings: &[Setting::DvGatewayTerminalMode, Setting::DvGatewayInterface],
        depends_on: &[],
        condition: "Repeater TERM Mode (Menu 670) needs the DV Gateway interface (Menu 986) to be USB (Panel)",
        holds: |settings, profile| {
            settings.get_in(Setting::DvGatewayTerminalMode, profile) != "Repeater TERM Mode"
                || settings.get_in(Setting::DvGatewayInterface, profile) == "USB (Panel)"
        },
    },
    Rule {
        settings: &[Setting::PmAutoStore],
        depends_on: &[],
        condition: "Auto PM Store (Menu 240) belongs to PM1 to PM5",
        holds: |_, profile| profile != Profile::PmOff,
    },
];

/// How many of `among` are on in `profile`.
fn count_on(settings: &Settings, among: &[Setting], profile: Profile) -> usize {
    among
        .iter()
        .filter(|setting| settings.get_in(**setting, profile).is_on())
        .count()
}

/// Whether the number in `selected` stands for an address that is not empty.
fn selects_an_address(
    settings: &Settings,
    [selected, first, second]: [Setting; 3],
    profile: Profile,
) -> bool {
    let address = if settings.get_in(selected, profile) == "2" {
        second
    } else {
        first
    };
    settings.get_in(address, profile) != ""
}

/// The settings that a change of `setting` has to fit together with, itself
/// among them.
pub(super) fn related(setting: Setting) -> impl Iterator<Item = Setting> {
    RULES
        .iter()
        .filter(move |rule| rule.settings.contains(&setting))
        .flat_map(|rule| rule.settings.iter().chain(rule.depends_on).copied())
}

/// The first rule about `changed` that `after` breaks in `profile`.
pub(super) fn broken(
    after: &Settings,
    changed: Setting,
    profile: Profile,
) -> Option<&'static Rule> {
    RULES
        .iter()
        .find(|rule| rule.settings.contains(&changed) && !(rule.holds)(after, profile))
}
