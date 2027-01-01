//! The settings table against the generated registry and the radio's menu.

use std::collections::{BTreeMap, BTreeSet};

use kenwood_schema::{CodecSpec, DecodedFieldValue};

use super::*;
use crate::memory::{FieldDescriptor, MenuField, menu_field};
use crate::settings::numbers::SpeedDistance;
use crate::settings::typed::squeeze;
use crate::settings::{InvalidValue, kind};
use crate::types::Profile;

/// The fields of [`own`] that the registry has, too, with fewer values. The
/// second name is the registry's.
const WIDENED: [(&str, &str); 4] = [
    ("radio.MicPf1Key", "radio.Pf1Mic"),
    ("radio.MicPf2Key", "radio.Pf2Mic"),
    ("radio.MicPf3Key", "radio.Pf3Mic"),
    ("radio.MicPf4Key", "radio.Pf4Mic"),
];

/// The name that the registry has, or would have, for a field of a setting.
fn registered_name(field: &FieldDescriptor) -> &'static str {
    let widened = WIDENED.iter().find(|(own, _)| *own == field.name);
    widened.map_or(field.name, |(_, name)| name)
}

/// The registry's entry for each stored part of a setting.
fn registered(setting: Setting) -> impl Iterator<Item = &'static MenuField> {
    let fields = setting.spec().kind.fields().iter();
    fields.filter_map(|field| menu_field(registered_name(field)))
}

/// The lowest and the highest number that a codec accepts for writing.
fn range(codec: CodecSpec) -> Option<(i64, i64)> {
    match codec {
        CodecSpec::Byte { min, max } | CodecSpec::BitField { min, max, .. } => {
            Some((min.into(), max.into()))
        }
        CodecSpec::Unsigned { min, max, .. } => {
            Some((i64::try_from(min).ok()?, i64::try_from(max).ok()?))
        }
        CodecSpec::Signed { min, max, .. } => Some((min, max)),
        _ => None,
    }
}

#[test]
fn every_registered_field_belongs_to_one_setting() {
    let place = |field: &FieldDescriptor| (field.base, field.stride, field.codec.encoded_len());
    let mut stored = BTreeSet::new();
    for setting in Setting::ALL {
        for field in setting.spec().kind.fields() {
            let name = registered_name(field);
            assert!(stored.insert(name), "{setting} shares {name}");
            if let Some(registered) = menu_field(name) {
                assert_eq!(place(field), place(&registered.descriptor), "{name}");
            }
        }
    }
    let registry: BTreeSet<&str> = MenuFieldId::ALL.iter().map(|id| id.name()).collect();
    let missing: Vec<&str> = registry.difference(&stored).copied().collect();
    assert_eq!(missing, ["radio.PoweronBitmap"], "a picture is no setting");
    let own: Vec<&str> = stored.difference(&registry).copied().collect();
    assert_eq!(
        own,
        [
            "aprs.BeaconTx",
            "aprs.MovingSpeed",
            "aprs.ObjectTx",
            "aprs.StoppedSpeed",
            "aprs.TncMode",
            "dv.AutoUpdateUrlList[1].Url",
            "dv.DataMode",
            "dv.MyCallsignList[0].Memo",
            "dv.MyCallsignList[0].MyCallsign",
            "dv.MyCallsignList[1].Memo",
            "dv.MyCallsignList[1].MyCallsign",
            "dv.MyCallsignList[2].Memo",
            "dv.MyCallsignList[2].MyCallsign",
            "dv.MyCallsignList[3].Memo",
            "dv.MyCallsignList[3].MyCallsign",
            "dv.MyCallsignList[4].Memo",
            "dv.MyCallsignList[4].MyCallsign",
            "dv.MyCallsignList[5].Memo",
            "dv.MyCallsignList[5].MyCallsign",
            "dv.MyCallsignSelect",
            "dv.ReflectorHostsUrlList[1].Url",
            "radio.BandAShow118",
            "radio.BandAShow144",
            "radio.BandAShow220",
            "radio.BandAShow430",
            "radio.BandBShow118",
            "radio.BandBShow144",
            "radio.BandBShow200",
            "radio.BandBShow430",
            "radio.BandBShowUhf",
            "radio.BandBShowVhf",
            "radio.ControlBand",
            "radio.CustomStartupScreen",
            "radio.KeyLock",
            "radio.Mute",
            "radio.PttBand",
            "radio.SdCardSlot",
            "radio.VisualScanWaterfall",
            "radio.VisualScanWaterfallSpeed",
        ]
    );
}

#[test]
fn each_row_agrees_with_the_menu_and_with_itself() {
    for setting in Setting::ALL.iter().copied() {
        let spec = setting.spec();
        if let Some(menu) = spec.menu {
            assert_eq!(spec.section, menu.section(), "{setting}");
        }
        let gated = match spec.gate {
            Some(Gate::Values(_, values)) => values,
            Some(Gate::Shell) | None => &[],
        };
        for value in spec.defaults.iter().flatten().chain(gated) {
            let change = setting.to(value);
            assert!(
                change.as_ref().is_ok_and(|change| change.value() == value),
                "{setting} {value:?}: {change:?}"
            );
        }
        let scopes: BTreeSet<bool> = spec
            .kind
            .fields()
            .iter()
            .map(|field| field.is_per_profile())
            .collect();
        assert_eq!(scopes.len(), 1, "{setting} is stored in two scopes");
        let defaults: BTreeSet<&str> = spec.defaults.into_iter().flatten().collect();
        assert!(
            defaults.len() <= 1 || scopes.contains(&true),
            "{setting} holds one value for the whole radio: {defaults:?}"
        );
        assert!(
            spec.description.ends_with('.') && !spec.description.contains("  "),
            "{setting}: {:?}",
            spec.description
        );
    }
}

/// The comment of the position calls for help with one of its values, and does
/// nothing with the others.
#[test]
fn a_restore_keeps_what_can_need_a_permission() {
    let restored: Vec<Setting> = Setting::ALL
        .iter()
        .copied()
        .filter(|setting| matches!(setting.spec().gate, Some(Gate::Values(..))))
        .filter(|setting| !setting.is_kept_by_restore())
        .collect();
    assert_eq!(restored, [Setting::AprsPositionComment]);
}

/// Without its mark, a setting here would change with every backup that is
/// restored, and nothing would say so.
#[test]
fn a_restore_keeps_these_without_a_permission_too() {
    let kept: Vec<Setting> = Setting::ALL
        .iter()
        .copied()
        .filter(|setting| setting.is_kept_by_restore() && setting.spec().gate.is_none())
        .collect();
    assert_eq!(
        kept,
        [
            Setting::PmAutoStore,
            Setting::ActiveProfile,
            Setting::VoiceMessageDigitalAutoReply,
            Setting::GpsPcOutput,
            Setting::GpsPortBaudRate,
            Setting::GpsPortInput,
            Setting::GpsPortOutput,
            Setting::AprsDataSpeed,
            Setting::AprsDataBand,
            Setting::AprsAutoChannel,
            Setting::AprsLockPtt,
            Setting::AprsBeaconInterval,
            Setting::AprsBeaconDecay,
            Setting::AprsBeaconProportionalPathing,
            Setting::AprsObject1Type,
            Setting::AprsObject2Type,
            Setting::AprsObject3Type,
            Setting::AprsWeatherTxInterval,
            Setting::AprsAutoReplyDelay,
            Setting::AprsPcOutput,
            Setting::DvDirectReply,
            Setting::DvAutoReplyTiming,
            Setting::DvGatewayType,
            Setting::DvGatewayTerminalMode,
            Setting::IpDhcp,
            Setting::Wlan,
            Setting::Bluetooth,
            Setting::BluetoothDeviceName,
            Setting::BluetoothAutoConnect,
            Setting::PowerKey,
            Setting::UsbAudioInOut,
            Setting::GpsOutputInterface,
            Setting::AprsOutputInterface,
            Setting::KissInterface,
            Setting::DvInterface,
            Setting::DvGatewayInterface,
            Setting::ExternalDataBand,
            Setting::ExternalDataSpeed,
            Setting::AutoPowerOff,
        ]
    );
}

#[test]
fn the_order_is_that_of_the_menu() {
    let menus = Setting::ALL.iter().filter_map(|setting| setting.menu());
    assert!(menus.is_sorted(), "a menu stands before a lower one");
    assert!(
        Setting::ALL.is_sorted_by_key(|setting| setting.section()),
        "a section is split"
    );
}

/// The settings `Name1`, `Name2` and so on are a list, which the memory holds
/// in the order of its numbers.
#[test]
fn numbered_settings_are_stored_in_order() {
    // The address of each entry, by the name and the part of the setting.
    let mut lists: BTreeMap<(String, usize), BTreeMap<u32, usize>> = BTreeMap::new();
    for setting in Setting::ALL {
        let (number, name): (String, String) =
            setting.name().chars().partition(char::is_ascii_digit);
        let Ok(number) = number.parse() else {
            continue;
        };
        for (part, field) in setting.spec().kind.fields().iter().enumerate() {
            if let Ok(address) = field.address(Some(Profile::PmOff)) {
                let list = lists.entry((name.clone(), part)).or_default();
                let _previous = list.insert(number, address.as_usize());
            }
        }
    }
    for (name, places) in lists {
        assert!(
            places.values().is_sorted_by(|place, next| place < next),
            "{name:?}: {places:?}"
        );
    }
}

/// Labels of the registry that the radio writes in other words.
const RENAMED: [(&str, &str); 22] = [
    ("1", "Voice Message 1"),
    ("2", "Voice Message 2"),
    ("3", "Voice Message 3"),
    ("4", "Voice Message 4"),
    ("1.0", "1 sec"),
    ("2.0", "2 sec"),
    ("6-Character", "6-Char"),
    ("7-Character", "7-Char"),
    ("8-Character", "8-Char"),
    ("9-Character", "9-Char"),
    ("Auto (15[min])", "Auto (15min)"),
    ("Auto (30[min])", "Auto (30min)"),
    ("Auto (60[min])", "Auto (60min)"),
    ("Time Operate", "Time"),
    ("Carrier Operate", "Carrier"),
    ("My Station", "My Station Only"),
    ("Reflector Terminal Mode", "Reflector TERM Mode"),
    ("Repeater Terminal Mode", "Repeater TERM Mode"),
    ("Waypoints", "Waypoint"),
    ("degree C", "\u{b0}C"),
    ("degree F", "\u{b0}F"),
    ("x", "1750Hz Tone"),
];

/// Stored values that the registry lists and no menu of the radio offers.
const UNOFFERED: [(&str, u64); 3] = [
    ("pm.PmSelect", 6),
    ("aprs.TncDataBand", 2),
    ("aprs.TncDataBand", 3),
];

/// Stored values that the radio offers and the registry does not list: M.IN for
/// the keys of the microphone.
const UNLISTED: [(&str, i32); 4] = [
    ("radio.Pf1Mic", 54),
    ("radio.Pf2Mic", 54),
    ("radio.Pf3Mic", 54),
    ("radio.Pf4Mic", 54),
];

/// Whether the radio's `word` says what the registry's `label` does.
fn agree(word: &str, label: &str) -> bool {
    let unit_added = word
        .strip_prefix(label)
        .and_then(|rest| rest.strip_prefix(' '))
        .is_some_and(|unit| unit.bytes().all(|byte| byte.is_ascii_alphabetic()));
    let counted = |text: &str| {
        text.trim_end_matches(|last: char| last.is_ascii_digit())
            .len()
    };
    let renamed = RENAMED.contains(&(label, word))
        || label
            .split_at_checked(counted(label))
            .zip(word.split_at_checked(counted(word)))
            .is_some_and(|((label, number), (word, same))| {
                number == same && RENAMED.contains(&(label, word))
            });
    squeeze(word) == squeeze(label) || unit_added || renamed
}

#[test]
fn words_are_those_of_the_registry() {
    for setting in Setting::ALL.iter().copied() {
        let Kind::Choice(_, choices) = setting.spec().kind else {
            continue;
        };
        for field in registered(setting) {
            let name = field.descriptor.name;
            for option in field.options {
                if UNOFFERED.contains(&(name, option.raw)) {
                    continue;
                }
                let word = i32::try_from(option.raw)
                    .ok()
                    .and_then(|code| choices.word(code))
                    .unwrap_or_default();
                let agrees = option
                    .label
                    .map_or(!word.is_empty(), |label| agree(word, label));
                assert!(agrees, "{name} holds {option:?}, shown as {word:?}");
            }
        }
    }
}

/// The numbers that the registry lets `field` store.
fn storable(field: &MenuField) -> BTreeSet<i32> {
    let (lowest, highest) = range(field.descriptor.codec.spec()).unwrap_or_default();
    (lowest..=highest)
        .filter_map(|code| i32::try_from(code).ok())
        .filter(|code| {
            let value = kind::number(&field.descriptor, *code);
            field.descriptor.encode(value.as_field_value()).is_ok()
        })
        .collect()
}

/// Fields of which the registry knows only what their bytes can hold, besides
/// the 30 group links.
const WITHOUT_A_LIMIT: [&str; 14] = [
    "gps.Distance",
    "aprs.StatusTextSelect",
    "aprs.ObjectUsedNo",
    "aprs.SlowRateTime",
    "aprs.FastRateTime",
    "aprs.TurnAngleDeg",
    "aprs.TurnSlopeDegSpeed",
    "aprs.TurnTimeTime",
    "aprs.FilterPositionLimit",
    "aprs.UIcheck",
    "dv.MyDvMessageSelect",
    "dv.MyCallsignSelectDvGateway",
    "dv.ReflectorHostsSelect",
    "dv.AutoUpdateUrlSelect",
];

#[test]
fn domains_are_those_of_the_registry() {
    let mut narrower = Vec::new();
    for setting in Setting::ALL.iter().copied() {
        for field in registered(setting) {
            let name = field.descriptor.name;
            let ours: BTreeSet<i32> = match setting.spec().kind {
                Kind::Choice(_, choices) => {
                    let codes = choices.coded().map(|(code, _)| code.into());
                    let unoffered = UNOFFERED.iter().filter(|(owner, _)| *owner == name);
                    codes
                        .chain(unoffered.filter_map(|(_, raw)| i32::try_from(*raw).ok()))
                        .collect()
                }
                Kind::Number(_, numbers) => {
                    let (first, last) = numbers.stored();
                    (first..=last).chain(numbers.word().map(|_| 0)).collect()
                }
                Kind::Text(_, text) => {
                    // The radio takes 50 characters of the 67 it stores.
                    let longest = match name {
                        "aprs.AutoReplyMessage" => 50,
                        _ => field.descriptor.codec.encoded_len(),
                    };
                    assert_eq!(text.longest(), longest, "{name}");
                    continue;
                }
                _ => continue,
            };
            let mut known = storable(field);
            let unlisted = UNLISTED.iter().filter(|(owner, _)| *owner == name);
            known.extend(unlisted.map(|(_, code)| code));
            assert!(ours.is_subset(&known), "{name} stores {ours:?}");
            if ours != known {
                narrower.push(name);
            }
        }
    }
    let (links, others): (Vec<&str>, Vec<&str>) = narrower
        .into_iter()
        .partition(|name| name.starts_with("radio.GroupLink"));
    assert_eq!(links.len(), 30, "{links:?}");
    assert_eq!(others, WITHOUT_A_LIMIT);
}

/// The keys of the microphone have every function of the panel's keys, and
/// more.
#[test]
fn a_microphone_key_can_do_what_a_panel_key_does() -> Result<(), InvalidValue> {
    for word in labels::PANEL_KEYS {
        let change = Setting::MicPf1Key.to(word)?;
        assert_eq!(change.value().as_str(), *word);
    }
    let kind = &Setting::MicPf1Key.spec().kind;
    let shown = kind.show(&[DecodedFieldValue::Unsigned(54)], None);
    assert_eq!((shown.as_str(), shown.is_recognized()), ("M.IN", true));
    Ok(())
}

#[test]
fn every_value_shown_can_be_typed() {
    let selections = [
        None,
        SpeedDistance::from_code(0),
        SpeedDistance::from_code(1),
        SpeedDistance::from_code(2),
    ];
    for setting in Setting::ALL.iter().copied() {
        let kind = &setting.spec().kind;
        let codes: Vec<i32> = match kind {
            Kind::Switch(_) => vec![0, 1],
            Kind::Choice(_, choices) => choices.coded().map(|(code, _)| code.into()).collect(),
            Kind::Number(_, numbers) => {
                let (first, last) = numbers.stored();
                (first..=last).collect()
            }
            Kind::TimeZone(_) => (0..=112).collect(),
            Kind::Text(..) | Kind::Address(..) | Kind::Angle(..) | Kind::Icon(_) => continue,
        };
        for code in codes {
            for units in selections {
                let stored: Vec<DecodedFieldValue> = kind
                    .fields()
                    .iter()
                    .map(|field| kind::number(field, code))
                    .collect();
                let shown = kind.show(&stored, units);
                assert!(shown.is_recognized(), "{setting} holds {code}: {shown}");
                let parsed = kind.parse(shown.as_str());
                assert_eq!(
                    parsed.map(|parsed| parsed.stored),
                    Some(stored),
                    "{setting} {shown}"
                );
            }
        }
    }
}

/// The radio has a list of characters for each text. These tell the lists
/// apart.
#[test]
fn a_text_takes_the_characters_of_its_list() {
    let signs = ["ę", "é", "{", ",", ".", "@"];
    for (settings, taken) in [
        (
            &[
                Setting::Profile1Name,
                Setting::Profile2Name,
                Setting::Profile3Name,
                Setting::Profile4Name,
                Setting::Profile5Name,
                Setting::MyPosition1Name,
                Setting::AprsStatusText1,
                Setting::PowerOnMessage,
            ][..],
            "ęé{,.@",
        ),
        (
            &[Setting::DvTxMessage1, Setting::DvGatewayMyCallsign1Memo],
            "é{,.@",
        ),
        (
            &[
                Setting::AprsObject1Name,
                Setting::AprsObject1Comment,
                Setting::DvGatewayDeviceName,
                Setting::BluetoothDeviceName,
            ],
            "{,.@",
        ),
        (&[Setting::DvMyCallsign1Memo], "{.@"),
        (
            &[Setting::AprsUserPhrase1, Setting::AprsAutoReplyMessage],
            ",.@",
        ),
        (&[Setting::RepeaterId], "@"),
    ] {
        for setting in settings {
            let found: String = signs
                .into_iter()
                .filter(|sign| setting.to(sign).is_ok())
                .collect();
            assert_eq!(found, taken, "{setting}");
        }
    }
}
