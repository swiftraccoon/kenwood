//! What settings demand of one another.

use super::Setting;
use super::view::Settings;
use crate::types::Profile;

pub(super) const NO_GPS_SENTENCE: &str = "at least one sentence of Menu 405 has to be on";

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
const LOCK_TYPES: [Setting; 2] = [Setting::LockKeys, Setting::LockFrequency];

/// A condition that the radio or the official program keeps by itself.
#[derive(Debug)]
pub(super) struct Rule {
    /// The settings it is about. A change of any other leaves it alone.
    settings: &'static [Setting],
    /// The condition as a sentence.
    pub(super) condition: &'static str,
    holds: fn(&Settings, Profile) -> bool,
}

pub(super) const RULES: &[Rule] = &[
    Rule {
        settings: &GPS_SENTENCES,
        condition: NO_GPS_SENTENCE,
        holds: |settings, profile| count_on(settings, &GPS_SENTENCES, profile) >= 1,
    },
    Rule {
        settings: &DV_GPS_SENTENCES,
        condition: "one to four sentences of Menu 631 have to be on",
        holds: |settings, profile| {
            (1..=4).contains(&count_on(settings, &DV_GPS_SENTENCES, profile))
        },
    },
    Rule {
        settings: &LOCK_TYPES,
        condition: "at least one lock type of Menu 960 has to be on",
        holds: |settings, profile| count_on(settings, &LOCK_TYPES, profile) >= 1,
    },
    Rule {
        settings: &[Setting::WxAlert, Setting::PriorityScan],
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
        condition: "Priority Scan (Menu 134) needs a frequency in the channel Pri",
        holds: |settings, profile| {
            !settings.get_in(Setting::PriorityScan, profile).is_on()
                || settings.has_priority_channel()
        },
    },
    Rule {
        settings: &[Setting::AprsNetwork, Setting::AprsAltnetAddress],
        condition: "the APRS network Altnet (Menu 591) needs an address",
        holds: |settings, profile| {
            settings.get_in(Setting::AprsNetwork, profile) != "Altnet"
                || settings.get_in(Setting::AprsAltnetAddress, profile) != ""
        },
    },
    Rule {
        settings: &[Setting::AprsStoppedSpeed, Setting::AprsMovingSpeed],
        condition: "the APRS stopped speed has to be lower than the moving speed",
        holds: |settings, profile| {
            // The official program takes 1 and 3 knots while none is stored.
            let speed = |setting, unset| {
                let speed = settings.get_in(setting, profile);
                speed.number().unwrap_or(unset)
            };
            speed(Setting::AprsStoppedSpeed, 1.0) < speed(Setting::AprsMovingSpeed, 3.0)
        },
    },
    Rule {
        settings: &[Setting::DvGatewayTerminalMode, Setting::DvGatewayInterface],
        condition: "Repeater TERM Mode (Menu 670) needs the DV Gateway interface (Menu 986) to be USB (Panel)",
        holds: |settings, profile| {
            settings.get_in(Setting::DvGatewayTerminalMode, profile) != "Repeater TERM Mode"
                || settings.get_in(Setting::DvGatewayInterface, profile) == "USB (Panel)"
        },
    },
    Rule {
        settings: &[Setting::PmAutoStore],
        condition: "Auto PM Store (Menu 240) belongs to PM1 to PM5",
        holds: |_, profile| profile != Profile::PmOff,
    },
    Rule {
        settings: &[Setting::ActiveProfile],
        condition: "the new profile has DV Gateway Mode (Menu 650) on, and no change of \
                    settings turns that off again while the profile is in use",
        holds: |settings, _| settings.get(Setting::DvGatewayMode).is_off(),
    },
];

/// How many of `among` are on in `profile`.
fn count_on(settings: &Settings, among: &[Setting], profile: Profile) -> usize {
    among
        .iter()
        .filter(|setting| settings.get_in(**setting, profile).is_on())
        .count()
}

/// The settings that a change of `setting` has to fit together with, itself
/// among them.
pub(super) fn related(setting: Setting) -> impl Iterator<Item = Setting> {
    RULES
        .iter()
        .filter(move |rule| rule.settings.contains(&setting))
        .flat_map(|rule| rule.settings.iter().copied())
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
