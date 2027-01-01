//! The table of settings: what each is called, means, accepts and where the
//! radio stores it.
//!
//! One row defines one setting, or several that differ only in their number:
//!
//! ```text
//! /// What the setting does, for the documentation and `Setting::description`.
//! #[doc(alias = "Other Name")]
//! Variant "Label" FIELD
//!     => "menu" kind(rule) default "value" needs gate for "value" kept by_restore;
//! ```
//!
//! An alias, of which most settings have none, is another name of the setting
//! in the manual. `FIELD` names a field of the generated registry,
//! `(own FIELD)` one of [`own`]. The menu is `none` for a setting without a
//! number. The default is a list in parentheses, from PM Off to PM5, where the
//! profiles differ. The gate `allow_shell_commands` names no value.
//! `kept by_restore` marks a setting that
//! [`TmD750::restore`](crate::TmD750::restore) leaves as it is in the radio.

use kenwood_schema::CodecSpec;

use super::angle::Axis;
use super::change::Effect;
use super::choices::Choices;
use super::kind::{AddressRule, Field, Kind};
use super::labels;
use super::menu::{Menu, Section};
use super::numbers::{Numbers, Unit};
use super::text::{Form, Text, is_plain_word};
use super::value::Value;
use crate::memory::MenuFieldId;
use crate::types::Profile;

#[cfg(test)]
mod tests;

/// What [`Setting`] knows about one setting.
#[derive(Debug)]
pub(super) struct Spec {
    pub(super) name: &'static str,
    pub(super) label: &'static str,
    pub(super) menu: Option<Menu>,
    pub(super) section: Section,
    pub(super) description: &'static str,
    /// What a new radio holds in each profile.
    pub(super) defaults: Option<[&'static str; Profile::ALL.len()]>,
    pub(super) gate: Option<Gate>,
    /// Whether a restore leaves it as it is in the radio.
    pub(super) kept: bool,
    pub(super) kind: Kind,
}

impl Spec {
    /// What the radio does with `value` that a change has to allow.
    pub(super) fn effect(&self, value: &Value) -> Option<Effect> {
        match self.gate? {
            Gate::Values(effect, values) => values.contains(&value.as_str()).then_some(effect),
            Gate::Shell => (!is_plain_word(value.as_str())).then_some(Effect::RunsShellCommands),
        }
    }
}

/// Values that a change has to be allowed to set.
#[derive(Debug, Clone, Copy)]
pub(super) enum Gate {
    /// These values have the effect.
    Values(Effect, &'static [&'static str]),
    /// The operation panel puts the text into a command line. Every text but a
    /// [plain word](is_plain_word) can be a command there.
    Shell,
}

/// Fields that the generated registry does not have, or has with fewer values.
mod own {
    use kenwood_schema::{CodecSpec, FieldCodec, StringEncoding};

    use crate::memory::{
        FieldDescriptor, MY_CALLSIGN_ENTRY_SIZE, MY_CALLSIGN_LIST_ADDRESS,
        MY_CALLSIGN_SELECTION_ADDRESS,
    };
    use crate::types::PROFILE_STRIDE;

    const fn whole_radio(name: &'static str, base: u32, spec: CodecSpec) -> FieldDescriptor {
        FieldDescriptor::new(name, base, FieldCodec::constant(spec))
    }

    const fn per_profile(name: &'static str, base: u32, spec: CodecSpec) -> FieldDescriptor {
        FieldDescriptor::per_profile(name, base, PROFILE_STRIDE, FieldCodec::constant(spec))
    }

    const fn text(len: usize) -> CodecSpec {
        CodecSpec::FixedString {
            len,
            encoding: StringEncoding::Utf8,
            padding: 0,
        }
    }

    /// The callsign and the memo of each entry of the D-STAR callsign list.
    macro_rules! callsigns {
        ($($callsign:ident $memo:ident $index:literal;)+) => {
            $(
                pub(super) const $callsign: FieldDescriptor = per_profile(
                    concat!("dv.MyCallsignList[", $index, "].MyCallsign"),
                    MY_CALLSIGN_LIST_ADDRESS + $index * MY_CALLSIGN_ENTRY_SIZE,
                    text(8),
                );
                pub(super) const $memo: FieldDescriptor = per_profile(
                    concat!("dv.MyCallsignList[", $index, "].Memo"),
                    MY_CALLSIGN_LIST_ADDRESS + $index * MY_CALLSIGN_ENTRY_SIZE + 8,
                    text(4),
                );
            )+
        };
    }

    callsigns! {
        MY_CALLSIGN_1 MY_CALLSIGN_1_MEMO 0;
        MY_CALLSIGN_2 MY_CALLSIGN_2_MEMO 1;
        MY_CALLSIGN_3 MY_CALLSIGN_3_MEMO 2;
        MY_CALLSIGN_4 MY_CALLSIGN_4_MEMO 3;
        MY_CALLSIGN_5 MY_CALLSIGN_5_MEMO 4;
        MY_CALLSIGN_6 MY_CALLSIGN_6_MEMO 5;
    }

    pub(super) const KEY_LOCK: FieldDescriptor = per_profile(
        "radio.KeyLock",
        0x5_0000,
        CodecSpec::Byte { min: 0, max: 1 },
    );
    pub(super) const MY_CALLSIGN_SELECT: FieldDescriptor = per_profile(
        "dv.MyCallsignSelect",
        MY_CALLSIGN_SELECTION_ADDRESS,
        CodecSpec::Byte { min: 0, max: 5 },
    );
    pub(super) const CUSTOM_STARTUP_SCREEN: FieldDescriptor =
        per_profile("radio.CustomStartupScreen", 0x5_0002, CodecSpec::Bool);
    pub(super) const TNC_MODE: FieldDescriptor =
        per_profile("aprs.TncMode", 0x5_0198, CodecSpec::Byte { min: 0, max: 2 });
    pub(super) const BEACON_TX: FieldDescriptor = whole_radio("aprs.BeaconTx", 12, CodecSpec::Bool);
    pub(super) const OBJECT_TX: FieldDescriptor = whole_radio("aprs.ObjectTx", 33, CodecSpec::Bool);
    pub(super) const MOVING_SPEED: FieldDescriptor =
        whole_radio("aprs.MovingSpeed", 14, CodecSpec::Byte { min: 1, max: 255 });
    pub(super) const STOPPED_SPEED: FieldDescriptor = whole_radio(
        "aprs.StoppedSpeed",
        15,
        CodecSpec::Byte { min: 0, max: 255 },
    );
    pub(super) const DV_DATA_MODE: FieldDescriptor =
        whole_radio("dv.DataMode", 0x1A22, CodecSpec::Bool);
    pub(super) const SD_CARD_SLOT: FieldDescriptor = whole_radio(
        "radio.SdCardSlot",
        0x4_F007,
        CodecSpec::Byte { min: 0, max: 1 },
    );
    pub(super) const MUTE: FieldDescriptor = per_profile("radio.Mute", 0x5_1406, CodecSpec::Bool);

    /// Which of the two bands has a role.
    const fn band(name: &'static str, base: u32) -> FieldDescriptor {
        per_profile(name, base, CodecSpec::Byte { min: 0, max: 1 })
    }

    pub(super) const CONTROL_BAND: FieldDescriptor = band("radio.ControlBand", 0x5_0195);
    pub(super) const PTT_BAND: FieldDescriptor = band("radio.PttBand", 0x5_140A);

    /// What a key of the microphone does. The registry has this byte, too, but
    /// without the last function.
    const fn microphone_key(name: &'static str, base: u32) -> FieldDescriptor {
        per_profile(name, base, CodecSpec::Byte { min: 0, max: 54 })
    }

    pub(super) const MIC_PF_1: FieldDescriptor = microphone_key("radio.MicPf1Key", 0x5_0539);
    pub(super) const MIC_PF_2: FieldDescriptor = microphone_key("radio.MicPf2Key", 0x5_053A);
    pub(super) const MIC_PF_3: FieldDescriptor = microphone_key("radio.MicPf3Key", 0x5_053B);
    pub(super) const MIC_PF_4: FieldDescriptor = microphone_key("radio.MicPf4Key", 0x5_053C);

    /// Whether a band offers a frequency range, one byte for each range.
    macro_rules! shown_ranges {
        ($($name:ident $registry:literal $index:literal;)+) => {
            $(
                pub(super) const $name: FieldDescriptor =
                    per_profile($registry, 0x5_140C + $index, CodecSpec::Bool);
            )+
        };
    }

    shown_ranges! {
        BAND_A_118 "radio.BandAShow118" 0;
        BAND_A_144 "radio.BandAShow144" 1;
        BAND_A_220 "radio.BandAShow220" 2;
        BAND_A_430 "radio.BandAShow430" 3;
        BAND_B_118 "radio.BandBShow118" 4;
        BAND_B_144 "radio.BandBShow144" 5;
        BAND_B_VHF "radio.BandBShowVhf" 6;
        BAND_B_200 "radio.BandBShow200" 7;
        BAND_B_430 "radio.BandBShow430" 8;
        BAND_B_UHF "radio.BandBShowUhf" 9;
    }

    pub(super) const WATERFALL: FieldDescriptor =
        per_profile("radio.VisualScanWaterfall", 0x5_141B, CodecSpec::Bool);
    pub(super) const WATERFALL_SPEED: FieldDescriptor = per_profile(
        "radio.VisualScanWaterfallSpeed",
        0x5_141C,
        CodecSpec::Byte { min: 0, max: 2 },
    );
    pub(super) const REFLECTOR_HOSTS_URL_2: FieldDescriptor =
        per_profile("dv.ReflectorHostsUrlList[1].Url", 0x5_1961, text(96));
    pub(super) const REPEATER_HOSTS_URL_2: FieldDescriptor =
        per_profile("dv.AutoUpdateUrlList[1].Url", 0x5_1D62, text(96));
}

/// A list of words, stored as numbers from the lowest the field holds.
const fn choice(field: Field, words: &'static [&'static str]) -> Kind {
    let first = match field.codec.spec() {
        CodecSpec::Byte { min, .. } => min,
        _ => 0,
    };
    Kind::Choice(field, Choices::new(words, first))
}

/// Where a setting is stored.
macro_rules! field {
    ((own $name:ident)) => {
        &own::$name
    };
    ($name:ident) => {
        &MenuFieldId::$name.field().descriptor
    };
}

/// The four parts of an angle: degrees, minutes, their fraction, direction.
macro_rules! angle {
    ($axis:ident ($degrees:ident $minutes:ident $fraction:ident $direction:ident)) => {
        Kind::Angle(
            Axis::$axis,
            [
                field!($degrees),
                field!($minutes),
                field!($fraction),
                field!($direction),
            ],
        )
    };
}

/// How a setting is stored and typed.
macro_rules! kind {
    ((switch) $field:tt) => {
        Kind::Switch(field!($field))
    };
    ((choice($words:ident)) $field:tt) => {
        choice(field!($field), labels::$words)
    };
    ((level($count:literal)) $field:tt) => {
        choice(field!($field), labels::levels($count))
    };
    ((group_link) $field:tt) => {
        Kind::Choice(
            field!($field),
            Choices::new(labels::GROUPS, 0).with_extra(255, "Not Linked"),
        )
    };
    ((number($first:literal ..= $last:literal)) $field:tt) => {
        Kind::Number(field!($field), Numbers::whole($first, $last, None))
    };
    ((number($first:literal ..= $last:literal, $unit:literal)) $field:tt) => {
        Kind::Number(
            field!($field),
            Numbers::whole($first, $last, Some(Unit::Fixed($unit))),
        )
    };
    ((decibels($highest:literal)) $field:tt) => {
        Kind::Number(field!($field), Numbers::decibels($highest))
    };
    ((speed($first:literal ..= $last:literal)) $field:tt) => {
        Kind::Number(
            field!($field),
            Numbers::whole($first, $last, Some(Unit::Speed)),
        )
    };
    ((beacon_speed($first:literal ..= $last:literal)) $field:tt) => {
        Kind::Number(
            field!($field),
            Numbers::whole($first, $last, Some(Unit::Fixed("knots"))).with_word(255, "Default"),
        )
    };
    ((track_distance) $field:tt) => {
        Kind::Number(
            field!($field),
            Numbers::multiples(1, 999, 10, Unit::Distance),
        )
    };
    ((distance_limit) $field:tt) => {
        Kind::Number(
            field!($field),
            Numbers::multiples(1, 250, 10_000, Unit::Distance).with_word(0, "Off"),
        )
    };
    ((text($form:ident $(($limit:literal))?, $shortest:literal ..= $longest:literal, $about:literal)) $field:tt) => {
        Kind::Text(
            field!($field),
            Text::new(Form::$form $(($limit))?, $shortest, $longest, $about),
        )
    };
    ((address($rule:ident)) $field:tt) => {
        Kind::Address(field!($field), AddressRule::$rule)
    };
    ((latitude) $fields:tt) => {
        angle!(Latitude $fields)
    };
    ((longitude) $fields:tt) => {
        angle!(Longitude $fields)
    };
    ((icon) ($table:ident $symbol:ident)) => {
        Kind::Icon([field!($table), field!($symbol)])
    };
    ((time_zone) $field:tt) => {
        Kind::TimeZone(field!($field))
    };
}

/// What a setting accepts, for its documentation.
macro_rules! accepted_text {
    ((switch)) => {
        "`On` or `Off`"
    };
    ((choice($words:ident))) => {
        label_text!($words)
    };
    ((level($count:literal))) => {
        concat!("`Level 1` to `Level ", $count, "`")
    };
    ((group_link)) => {
        "`Not Linked` or `Group 0` to `Group 29`"
    };
    ((number($first:literal ..= $last:literal $(, $unit:literal)?))) => {
        concat!($first, " to ", $last $(, " ", $unit)?)
    };
    ((decibels($highest:literal))) => {
        concat!("-9 to +", $highest, " dB")
    };
    ((speed($first:literal ..= $last:literal))) => {
        concat!($first, " to ", $last, " in the unit of Menu 970")
    };
    ((beacon_speed($first:literal ..= $last:literal))) => {
        concat!("`Default` or ", $first, " to ", $last, " knots")
    };
    ((track_distance)) => {
        "0.01 to 9.99 in the unit of Menu 970"
    };
    ((distance_limit)) => {
        "`Off` or 10 to 2500 in steps of 10, in the unit of Menu 970"
    };
    ((text($form:ident $(($limit:literal))?, $shortest:literal ..= $longest:literal, $about:literal))) => {
        $about
    };
    ((address(Mask))) => {
        "a subnet mask"
    };
    ((address($rule:ident))) => {
        "an IPv4 address"
    };
    ((latitude)) => {
        "a latitude such as `N 35°41.97'` or `-35.6995`"
    };
    ((longitude)) => {
        "a longitude such as `W 120°30.5'` or `-120.5083`"
    };
    ((icon)) => {
        "a name of [`Icon::ALL`](crate::settings::Icon::ALL) or an icon's two characters"
    };
    ((time_zone)) => {
        "`UTC-14:00` to `UTC+14:00` in steps of 15 minutes"
    };
}

macro_rules! menu {
    (none) => {
        None
    };
    ($number:literal) => {
        Some(Menu::numbered($number))
    };
}

macro_rules! menu_text {
    (none $label:literal) => {
        concat!("Without a menu number: `", $label, "`.")
    };
    ($number:literal $label:literal) => {
        concat!("Menu ", $number, " `", $label, "`.")
    };
}

macro_rules! defaults {
    (()) => {
        None
    };
    (($value:literal)) => {
        Some([$value; Profile::ALL.len()])
    };
    ((($($value:literal)+))) => {
        Some([$($value),+])
    };
}

macro_rules! default_text {
    (()) => {
        ""
    };
    (("")) => {
        " Factory default: empty."
    };
    (($value:literal)) => {
        concat!(" Factory default: `", $value, "`.")
    };
    ((($off:literal $pm1:literal $pm2:literal $pm3:literal $pm4:literal $pm5:literal))) => {
        concat!(
            " Factory default: `",
            $off,
            "` in PM Off, and `",
            $pm1,
            "`, `",
            $pm2,
            "`, `",
            $pm3,
            "`, `",
            $pm4,
            "` and `",
            $pm5,
            "` in PM1 to PM5."
        )
    };
}

macro_rules! gate {
    (()) => {
        None
    };
    ((allow_transmit $($value:literal)+)) => {
        Some(Gate::Values(Effect::Transmits, &[$($value),+]))
    };
    ((allow_disconnect $($value:literal)+)) => {
        Some(Gate::Values(Effect::Disconnects, &[$($value),+]))
    };
    ((allow_shell_commands)) => {
        Some(Gate::Shell)
    };
}

macro_rules! gate_text {
    ($kind:tt ()) => {
        ""
    };
    // No change can hold such an address, only the memory.
    ((text(Server $($rule:tt)*)) (allow_shell_commands)) => {
        " A restore leaves out an address with other signs than a server can have, \
         because the operation panel may run a part of it as a command."
    };
    ($kind:tt (allow_shell_commands)) => {
        " Needs [`Change::allow_shell_commands`](crate::settings::Change::allow_shell_commands) \
         for other signs than letters, digits and `-._~:/?=%+@,`."
    };
    ($kind:tt ($method:ident $first:literal $($value:literal)*)) => {
        concat!(
            " Needs [`Change::", stringify!($method), "`](crate::settings::Change::",
            stringify!($method), ") for `", $first, "`" $(, ", `", $value, "`")*, "."
        )
    };
}

macro_rules! kept {
    (()) => {
        false
    };
    ((by_restore)) => {
        true
    };
}

macro_rules! kept_text {
    (()) => {
        ""
    };
    ((by_restore)) => {
        " [`TmD750::restore`](crate::TmD750::restore) leaves it as it is in the radio."
    };
}

macro_rules! about {
    (($($line:literal)+)) => {
        concat!($($line),+)
    };
}

/// Define [`Setting`] from the table.
///
/// The first arm folds each row's shared parts into one token tree each, so
/// that the second can repeat them for every setting of the row.
macro_rules! settings {
    ($([$section:ident] $(
        $(#[doc = $about:literal])+
        $($(#[doc(alias = $alias:literal)])* $name:ident $label:literal $field:tt),+
        => $menu:tt $kind:ident $(($($rule:tt)*))? $(default $default:tt)?
        $(needs $permission:ident $(for $($gated:literal)+)?)? $(kept $kept:ident)?;
    )+)+) => {
        settings! { @ $($(
            $section ($($about)+) $menu ($kind $(($($rule)*))?)
            ($($default)?) ($($permission $($($gated)+)?)?) ($($kept)?)
            $($($alias)* $name $label $field),+;
        )+)+ }
    };
    (@ $(
        $section:ident $about:tt $menu:tt $kind:tt $default:tt $gate:tt $kept:tt
        $($($alias:literal)* $name:ident $label:literal $field:tt),+;
    )+) => {
        /// One setting of the radio.
        ///
        /// Each variant's documentation says what the setting does, which menu
        /// it is on, what it accepts and what a new radio holds.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[non_exhaustive]
        pub enum Setting {
            $($(
                #[doc = concat!(
                    about!($about), "\n\n", menu_text!($menu $label), " Accepts ",
                    accepted_text!($kind), ".", default_text!($default), gate_text!($kind $gate),
                    kept_text!($kept),
                )]
                $(#[doc(alias = $alias)])*
                $name,
            )+)+
        }

        impl Setting {
            /// Every setting, in the order of the radio's menu; those without a
            /// menu number follow the ones they belong with.
            pub const ALL: &'static [Self] = &[$($(Self::$name,)+)+];

            pub(super) const fn spec(self) -> &'static Spec {
                match self {
                    $($(Self::$name => const { &Spec {
                        name: stringify!($name),
                        label: $label,
                        menu: menu!($menu),
                        section: Section::$section,
                        description: about!($about).trim_ascii(),
                        defaults: defaults!($default),
                        gate: gate!($gate),
                        kept: kept!($kept),
                        kind: kind!($kind $field),
                    } },)+)+
                }
            }
        }
    };
}

settings! {
    [TxRx]

    /// Shifts the radio's own clock a little, to move a beat it causes off the
    /// receive frequency.
    BeatShift "Beat Shift" RADIO_BEAT_SHIFT
        => "101" choice(BEAT_SHIFT_TYPES) default "Type 1";

    /// Opens the band's squelch when the S-meter reaches the squelch level,
    /// instead of by the noise. This helps in noisy places. With firmware 1.02 and
    /// 1.03, squelch level 0 is open, and 1, 4, 7, 11, 15, 19, 23, 27 and 31 are
    /// the lowest levels that need 1, 2 and so on up to 9 on the S-meter. These
    /// levels were not tried on a radio.
    SMeterSquelchA "S-Meter Squelch A Band" RADIO_SMETER_SQUELCH_ABAND,
    SMeterSquelchB "S-Meter Squelch B Band" RADIO_SMETER_SQUELCH_BBAND
        => "103" switch default "Off";

    /// How long the S-meter squelch of either band stays open after the signal
    /// drops below its level, so that a fluttering signal does not chop the
    /// audio.
    SMeterSquelchHangupTime "S-Meter Squelch Hangup Time" RADIO_SMETER_SQUELCH_HANGUP_TIME
        => "104" choice(SMETER_HANGUP_TIMES) default "Off";

    /// How long Mute keeps the other band quiet after the transmit band's
    /// squelch closes or a transmission ends. It has no effect while Mute is off.
    MuteHangupTime "Mute Hangup Time" RADIO_MUTE_HANGUP_TIME
        => "105" choice(MUTE_HANGUP_TIMES) default "Off";

    /// Lowers the volume of the other band while the transmit band receives a
    /// signal, or transmits in another frequency band. At the radio: F, then MUTE.
    Mute "Mute" (own MUTE)
        => none switch default "Off";

    /// What the MONITOR key does. SQL Off opens the squelch and ignores CTCSS
    /// and DCS, CTCSS/DCS Off only ignores CTCSS and DCS, not the digital code
    /// squelch. MONITOR has to be assigned to a PF key (Menus 940 to 946).
    MonitorType "Monitor Type" RADIO_MONITOR_TYPE
        => "106" choice(MONITOR_TYPES) default "SQL Off";

    /// Watches band B for the 1050 Hz tone that NOAA sends before a weather
    /// warning; use band A for APRS and D-STAR meanwhile. Only on the TM-D750A.
    /// It cannot be on together with Priority Scan. A program should make band A
    /// the control band while this is on. With band B as the control band, the
    /// radio can miss a command that transmits, turns on APRS mode or erases a
    /// channel, and then it answers nothing until it is switched off and on. One
    /// that switches the attenuator of band B can do that with either band. In DV
    /// Data Mode the radio stops taking data for band B after some calls.
    WxAlert "WX Alert" RADIO_WX_ALERT
        => "107" switch default "Off";

    /// Whether band A offers this frequency range. Off masks it: the radio skips
    /// the range when it changes the band, and its memory and CALL channels cannot
    /// be recalled there. Commands still reach them. At least one range of the
    /// band has to stay on. The ranges are 108 to 136, 136 to 174, 216 to 260 (only
    /// on the TM-D750A) and 410 to 470 MHz. At the radio this is the band mask:
    /// turn the radio off, then hold BAND SEL of band A and the power key for about
    /// 10 seconds.
    BandAShow118 "Band A 118 MHz" (own BAND_A_118),
    BandAShow144 "Band A 144 MHz" (own BAND_A_144),
    BandAShow220 "Band A 220 MHz" (own BAND_A_220),
    BandAShow430 "Band A 430 MHz" (own BAND_A_430)
        => none switch default "On";

    /// Whether band B offers this frequency range. Off masks it: the radio skips
    /// the range when it changes the band, and its memory and CALL channels cannot
    /// be recalled there. Commands still reach them. At least one range of the band
    /// has to stay on. The ranges of a TM-D750A are 108 to 136, 136 to 174, 174 to
    /// 216, 216 to 410, 410 to 470 and 470 to 524 MHz. At the radio this is the
    /// band mask: turn the radio off, then hold BAND SEL of band B and the power
    /// key for about 10 seconds.
    BandBShow118 "Band B 118 MHz" (own BAND_B_118),
    BandBShow144 "Band B 144 MHz" (own BAND_B_144),
    BandBShowVhf "Band B VHF" (own BAND_B_VHF),
    BandBShow200 "Band B 200 and 300 MHz" (own BAND_B_200),
    BandBShow430 "Band B 430 MHz" (own BAND_B_430),
    BandBShowUhf "Band B UHF" (own BAND_B_UHF)
        => none switch default "On";

    /// The band that the panel tunes and sets, which the manual calls operating
    /// band. With one band on the display, it is the one shown, and has to be the
    /// PTT band as well. At the radio: BAND SEL of a band, which makes it the PTT
    /// band as well, or a PF key with the function CTRL, such as PF2 of a new
    /// radio.
    ControlBand "Control Band" (own CONTROL_BAND)
        => none choice(BANDS) default "A Band";

    /// The band on which the radio transmits when someone presses PTT, which the
    /// manual calls transmitting band. With one band on the display, it has to be
    /// the one shown. In Direct Mode and Terminal Mode (Menu 650), PTT makes a call
    /// over the internet on band A only. On band B it transmits over the air as
    /// usual. At the radio: BAND SEL of a band, which makes it the control band as
    /// well. The command that reads this names the band of the last transmission,
    /// also when that was a beacon or another packet on the other band. Programming
    /// mode reads the right one.
    PttBand "PTT Band" (own PTT_BAND)
        => none choice(BANDS) default "A Band";

    /// Blocks every transmission: PTT, VOX, the DATA connector, beacons and other
    /// packets, D-STAR data, and the commands of a program.
    TxInhibit "TX Inhibit" RADIO_TX_INHIBIT
        => "110" switch default "Off" needs allow_transmit for "Off" kept by_restore;

    /// Ends a transmission that lasts longer than this. It cannot be turned
    /// off.
    TimeOutTimer "Time-out Timer" RADIO_TIME_OUT_TIMER
        => "111" choice(TIME_OUT_TIMES) default "10.0 min";

    /// How sensitive the microphone input is.
    MicSensitivity "Microphone Sensitivity" RADIO_MIC_SENSITIVITY
        => "112" choice(HIGH_MEDIUM_LOW) default "Medium";

    /// Flashes the backlight and beeps every 10 seconds while the radio
    /// transmits.
    TxNotification "TX Notification" RADIO_TX_NOTIFICATION
        => "113" switch default "Off";

    /// The highest audio frequency heard in AM. A lower one removes more noise.
    AmHighCut "AM High Cut" RADIO_AM_HIGH_CUT
        => "120" choice(AM_HIGH_CUTS) default "6.0 kHz";

    /// When a scan that stopped on a signal goes on: after a time, when the
    /// signal is gone, or never (Seek).
    ScanResume "Scan Resume" RADIO_SCAN_RESUME_ANALOG
        => "130" choice(SCAN_RESUMES) default "Time";

    /// When a scan in DV or DR mode that stopped on a signal goes on: after a
    /// time, when the signal is gone, or never (Seek).
    ScanResumeDigital "Scan Resume (Digital)" RADIO_SCAN_RESUME_DIGITAL
        => "131" choice(SCAN_RESUMES) default "Seek";

    /// How long a scan that resumes by Time stays on a signal.
    ScanTimeRestart "Scan Time Restart" RADIO_TIME_RESTART
        => "132" number(1 ..= 10, "sec") default "5 sec";

    /// How long a signal has to be gone before a scan that resumes by Carrier
    /// goes on.
    ScanCarrierRestart "Scan Carrier Restart" RADIO_CARRIER_RESTART
        => "133" number(1 ..= 10, "sec") default "2 sec";

    /// Checks the priority channel every 3 seconds and stays on it while it is
    /// busy. The channel Pri has to be stored first, with a frequency that band B
    /// receives. The radio does not scan it while only band A is shown, or while
    /// band A and Pri are both in DV or DR mode. It cannot be on together with WX
    /// Alert. Turn it off for DV Data Mode. While the radio stays on Pri, band B is
    /// the control band, and nearly every command that changes something is
    /// refused. If the radio starts again then, as it does after programming mode,
    /// band B loses its frequency. At all other times a program should make band A
    /// the control band. With band B as the control band, the radio can miss a
    /// command that transmits, turns on APRS mode or erases a channel, and then it
    /// answers nothing until it is switched off and on. One that switches the
    /// attenuator of band B can do that with either band.
    PriorityScan "Priority Scan" RADIO_PRIORITY_SCAN
        => "134" switch default "Off";

    /// Brightens the display by two levels for about 2 seconds when a scan stops
    /// on a signal, provided that Auto Brightness (Menu 901) is on.
    ScanAutoBacklight "Scan Auto Backlight" RADIO_SCAN_AUTO_BACKLIGHT
        => "135" switch default "Off";

    /// How many channels the visual scan shows, half of them below and half above
    /// the frequency where it starts. At the radio: F, then VISUAL.
    VisualScan "Visual Scan" RADIO_VISUAL_SCAN
        => "136" choice(VISUAL_SCANS) default "Mode3: 57 ch";

    /// Shows a waterfall during a visual scan: how strong each channel was over
    /// time, in colors from blue (weak) to red (strong). At the radio: WF during a
    /// visual scan.
    VisualScanWaterfall "Visual Scan Waterfall" (own WATERFALL)
        => none switch default "Off";

    /// How fast the waterfall of the visual scan moves. At the radio: SPEED while
    /// the waterfall is shown.
    VisualScanWaterfallSpeed "Visual Scan Waterfall Speed" (own WATERFALL_SPEED)
        => none choice(WATERFALL_SPEEDS) default "Speed1";

    /// How long the radio waits before it scans the weather channels by itself.
    /// Only on the TM-D750A.
    AutoWeatherScan "Auto Weather Scan" RADIO_AUTO_WEATHER_SCAN
        => "137" choice(WEATHER_SCAN_TIMES) default "Off";

    /// Selects the repeater shift that belongs to the frequency tuned in VFO mode.
    /// The radio then uses the offset that the band has (Menu 140). The manual says
    /// that this turns the tone on, too. It does not when a command tunes the band,
    /// so a program sets the tone itself. It does nothing while reverse is on.
    AutoOffset "Auto Offset" RADIO_AUTO_OFFSET
        => "141" switch default "On";

    /// Keeps transmitting for 2 seconds after the 1750 Hz tone key is released.
    TxHold1750Hz "1750Hz TX Hold" RADIO_TX_HOLD_1750_HZ
        => "142" switch default "Off";

    /// Which band transmits while the radio works as a repeater: the one that is
    /// not receiving (Cross Band), or always the same. This does not turn the
    /// radio into a repeater. Only on the TM-D750A.
    RepeaterMode "Repeater Mode" RADIO_REPEATER_MODE
        => "143" choice(REPEATER_MODES) default "Cross Band"
        needs allow_transmit for "Cross Band" "Locked TX:A Band" "Locked TX:B Band"
        kept by_restore;

    /// Keeps a repeater transmitting for about half a second after the received
    /// signal ends. Only on the TM-D750A.
    RepeaterTxHold "Repeater TX Hold" RADIO_REPEATER_TX_HOLD
        => "144" switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// The callsign that a repeater sends in Morse code to identify itself, when
    /// Menu 146 is On (Morse). Only on the TM-D750A.
    RepeaterId "Repeater ID" RADIO_REPEATER_ID
        => "145" text(RepeaterId, 0 ..= 12, "at most 12 letters, digits, spaces and - / @") default "";

    /// Identifies the repeater every 10 minutes: with the callsign of Menu 145 in
    /// Morse code, or with the voice message of Menu 313. Only on the TM-D750A.
    RepeaterIdTx "Repeater ID TX" RADIO_REPEATER_ID_TX
        => "146" choice(REPEATER_ID_MODES) default "Off"
        needs allow_transmit for "On (Morse)" "On (Voice)" kept by_restore;

    /// Transmits when a sound arrives, without PTT. On (AF) listens to the
    /// microphone and USB audio, On (Data) to USB audio and the DATA connector.
    /// Any sound keys the radio, so connect a headset first.
    Vox "VOX" RADIO_VOX
        => "150" choice(VOX_MODES) default "Off"
        needs allow_transmit for "On (AF)" "On (Data)" kept by_restore;

    /// How easily a sound starts a VOX transmission: 9 reacts to a quiet voice,
    /// 0 to nothing.
    VoxGain "VOX Gain" RADIO_VOX_GAIN
        => "151" number(0 ..= 9) default "4";

    /// How long VOX goes on transmitting after the sound ends.
    VoxDelay "VOX Delay" RADIO_VOX_DELAY
        => "152" choice(VOX_DELAYS) default "500 ms";

    /// Lets VOX transmit while the band is receiving a signal.
    VoxTxOnBusy "VOX TX on Busy" RADIO_VOX_TX_ON_BUSY
        => "153" switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// How fast a stored DTMF code is sent. A smaller value is faster.
    DtmfEncodeSpeed "DTMF Encode Speed" RADIO_DTMF_SPEED
        => "160" choice(DTMF_SPEEDS) default "100 ms";

    /// How long a pause in a stored DTMF code lasts.
    DtmfPauseTime "DTMF Pause Time" RADIO_DTMF_PAUSE_TIME
        => "161" choice(DTMF_PAUSES) default "500 ms";

    /// Keeps transmitting for 2 seconds after PTT or a DTMF key is released, so
    /// that more digits can be sent.
    DtmfTxHold "DTMF TX Hold" RADIO_DTMF_TX_HOLD
        => "162" switch default "Off";

    /// Writes each contact to a file on the microSD card.
    QsoLog "QSO Log" RADIO_QSO_LOG
        => "170" switch default "Off";

    [Memory]

    /// Whether every memory channel can be recalled and scanned, or only those
    /// in the frequency band that VFO mode is on.
    RecallMethod "Memory Recall Method" RADIO_RECALL_METHOD
        => "202" choice(RECALL_METHODS) default "All Bands";

    /// One of up to 30 memory groups that a group scan treats as a single group.
    /// The same group may be linked more than once.
    GroupLink1 "Group Link 1" RADIO_GROUP_LINK_0,
    GroupLink2 "Group Link 2" RADIO_GROUP_LINK_1,
    GroupLink3 "Group Link 3" RADIO_GROUP_LINK_2,
    GroupLink4 "Group Link 4" RADIO_GROUP_LINK_3,
    GroupLink5 "Group Link 5" RADIO_GROUP_LINK_4,
    GroupLink6 "Group Link 6" RADIO_GROUP_LINK_5,
    GroupLink7 "Group Link 7" RADIO_GROUP_LINK_6,
    GroupLink8 "Group Link 8" RADIO_GROUP_LINK_7,
    GroupLink9 "Group Link 9" RADIO_GROUP_LINK_8,
    GroupLink10 "Group Link 10" RADIO_GROUP_LINK_9,
    GroupLink11 "Group Link 11" RADIO_GROUP_LINK_10,
    GroupLink12 "Group Link 12" RADIO_GROUP_LINK_11,
    GroupLink13 "Group Link 13" RADIO_GROUP_LINK_12,
    GroupLink14 "Group Link 14" RADIO_GROUP_LINK_13,
    GroupLink15 "Group Link 15" RADIO_GROUP_LINK_14,
    GroupLink16 "Group Link 16" RADIO_GROUP_LINK_15,
    GroupLink17 "Group Link 17" RADIO_GROUP_LINK_16,
    GroupLink18 "Group Link 18" RADIO_GROUP_LINK_17,
    GroupLink19 "Group Link 19" RADIO_GROUP_LINK_18,
    GroupLink20 "Group Link 20" RADIO_GROUP_LINK_19,
    GroupLink21 "Group Link 21" RADIO_GROUP_LINK_20,
    GroupLink22 "Group Link 22" RADIO_GROUP_LINK_21,
    GroupLink23 "Group Link 23" RADIO_GROUP_LINK_22,
    GroupLink24 "Group Link 24" RADIO_GROUP_LINK_23,
    GroupLink25 "Group Link 25" RADIO_GROUP_LINK_24,
    GroupLink26 "Group Link 26" RADIO_GROUP_LINK_25,
    GroupLink27 "Group Link 27" RADIO_GROUP_LINK_26,
    GroupLink28 "Group Link 28" RADIO_GROUP_LINK_27,
    GroupLink29 "Group Link 29" RADIO_GROUP_LINK_28,
    GroupLink30 "Group Link 30" RADIO_GROUP_LINK_29
        => "203" group_link default "Not Linked";

    /// Keeps in the active profile what is changed at the radio or by a command.
    /// While it is off, such a change is lost when another profile is recalled or
    /// the radio starts again, as it does after programming mode. A change made in
    /// programming mode stays. PM Off has no such choice.
    PmAutoStore "Auto PM Store" PM_PM_AUTO_STORE
        => "240" switch default "On" kept by_restore;

    /// The programmable memory (PM) profile in use. Each profile holds its own
    /// copy of most settings. At the radio: PM.
    ActiveProfile "Active Profile" PM_PM_SELECT
        => none choice(PROFILES) default "PM Off" kept by_restore;

    /// The name the radio shows for profile PM1.
    Profile1Name "PM1 Name" PM_PM_NAME_1
        => none text(Name, 0 ..= 16, "at most 16 characters: ASCII, é, ü and the like; ę, ł, š and the like count as two") default "PM1";

    /// The name the radio shows for profile PM2.
    Profile2Name "PM2 Name" PM_PM_NAME_2
        => none text(Name, 0 ..= 16, "at most 16 characters: ASCII, é, ü and the like; ę, ł, š and the like count as two") default "PM2";

    /// The name the radio shows for profile PM3.
    Profile3Name "PM3 Name" PM_PM_NAME_3
        => none text(Name, 0 ..= 16, "at most 16 characters: ASCII, é, ü and the like; ę, ł, š and the like count as two") default "PM3";

    /// The name the radio shows for profile PM4.
    Profile4Name "PM4 Name" PM_PM_NAME_4
        => none text(Name, 0 ..= 16, "at most 16 characters: ASCII, é, ü and the like; ę, ł, š and the like count as two") default "PM4";

    /// The name the radio shows for profile PM5.
    Profile5Name "PM5 Name" PM_PM_NAME_5
        => none text(Name, 0 ..= 16, "at most 16 characters: ASCII, é, ü and the like; ę, ł, š and the like count as two") default "PM5";

    [AudioFile]

    /// The band whose audio is recorded, or both in one file. Recordings go to the
    /// microSD card in the main unit; Menu 301 starts them at the radio.
    RecordingBand "Recording Band" RADIO_RECORDING_BAND
        => "302" choice(RECORDING_BANDS) default "A/B Band";

    /// Whether a recording goes on in the same file, or starts a new one at each
    /// change between receiving, transmitting and silence.
    RecordingFileStorage "Recording File Storage" RADIO_RECORDING_FILE_STORAGE
        => "303" choice(RECORDING_STORAGES) default "Continuous";

    /// Plays a voice message at the radio while it is transmitted.
    VoiceMessageTxMonitor "Voice Message TX Monitor" RADIO_TX_MONITOR
        => "311" switch default "On";

    /// The voice message sent as the automatic reply to a D-STAR call when Menu
    /// 61A is On (Voice). It has to be recorded at the radio first (Menu 310).
    VoiceMessageDigitalAutoReply "Digital Auto Reply Voice Message" RADIO_DIGITAL_AUTO_REPLY
        => "312" choice(DIGITAL_AUTO_REPLIES) default "Off" kept by_restore;

    /// The voice message that identifies the repeater when Menu 146 is On (Voice).
    /// It has to be recorded at the radio first (Menu 310). Only on the TM-D750A.
    RepeaterIdVoice "Repeater ID Voice" RADIO_REPEATER_ID_VOICE
        => "313" choice(VOICE_MESSAGES) default "Voice Message 1";

    [Gps]

    /// Turns on the GPS receiver in the radio, which also sets the radio's clock.
    /// While it is on, the position of a receiver on the GPS port is not used.
    BuiltInGps "Built-in GPS" GPS_BUILT_IN_GPS
        => "400" switch default "On";

    /// The position sent as this station's: the one GPS receives, or a stored
    /// one.
    MyPosition "My Position" GPS_MY_POSITION_SELECT
        => "401" choice(MY_POSITIONS) default "GPS";

    /// The name of this stored position.
    MyPosition1Name "My Position 1 Name" GPS_MY_POSITION_LIST_0_NAME,
    MyPosition2Name "My Position 2 Name" GPS_MY_POSITION_LIST_1_NAME,
    MyPosition3Name "My Position 3 Name" GPS_MY_POSITION_LIST_2_NAME,
    MyPosition4Name "My Position 4 Name" GPS_MY_POSITION_LIST_3_NAME,
    MyPosition5Name "My Position 5 Name" GPS_MY_POSITION_LIST_4_NAME
        => "401" text(Name, 0 ..= 8, "at most 8 characters: ASCII, é, ü and the like; ę, ł, š and the like count as two") default "";

    /// The latitude of this stored position.
    MyPosition1Latitude "My Position 1 Latitude" (
        GPS_MY_POSITION_LIST_0_LATITUDE_DEGREE GPS_MY_POSITION_LIST_0_LATITUDE_MINUTE
        GPS_MY_POSITION_LIST_0_LATITUDE_SECOND_ENCODED GPS_MY_POSITION_LIST_0_NORTH_SOUTH
    ),
    MyPosition2Latitude "My Position 2 Latitude" (
        GPS_MY_POSITION_LIST_1_LATITUDE_DEGREE GPS_MY_POSITION_LIST_1_LATITUDE_MINUTE
        GPS_MY_POSITION_LIST_1_LATITUDE_SECOND_ENCODED GPS_MY_POSITION_LIST_1_NORTH_SOUTH
    ),
    MyPosition3Latitude "My Position 3 Latitude" (
        GPS_MY_POSITION_LIST_2_LATITUDE_DEGREE GPS_MY_POSITION_LIST_2_LATITUDE_MINUTE
        GPS_MY_POSITION_LIST_2_LATITUDE_SECOND_ENCODED GPS_MY_POSITION_LIST_2_NORTH_SOUTH
    ),
    MyPosition4Latitude "My Position 4 Latitude" (
        GPS_MY_POSITION_LIST_3_LATITUDE_DEGREE GPS_MY_POSITION_LIST_3_LATITUDE_MINUTE
        GPS_MY_POSITION_LIST_3_LATITUDE_SECOND_ENCODED GPS_MY_POSITION_LIST_3_NORTH_SOUTH
    ),
    MyPosition5Latitude "My Position 5 Latitude" (
        GPS_MY_POSITION_LIST_4_LATITUDE_DEGREE GPS_MY_POSITION_LIST_4_LATITUDE_MINUTE
        GPS_MY_POSITION_LIST_4_LATITUDE_SECOND_ENCODED GPS_MY_POSITION_LIST_4_NORTH_SOUTH
    )
        => "401" latitude default "N 0°00.0000'";

    /// The longitude of this stored position.
    MyPosition1Longitude "My Position 1 Longitude" (
        GPS_MY_POSITION_LIST_0_LONGITUDE_DEGREE GPS_MY_POSITION_LIST_0_LONGITUDE_MINUTE
        GPS_MY_POSITION_LIST_0_LONGITUDE_SECOND_ENCODED GPS_MY_POSITION_LIST_0_EAST_WEST
    ),
    MyPosition2Longitude "My Position 2 Longitude" (
        GPS_MY_POSITION_LIST_1_LONGITUDE_DEGREE GPS_MY_POSITION_LIST_1_LONGITUDE_MINUTE
        GPS_MY_POSITION_LIST_1_LONGITUDE_SECOND_ENCODED GPS_MY_POSITION_LIST_1_EAST_WEST
    ),
    MyPosition3Longitude "My Position 3 Longitude" (
        GPS_MY_POSITION_LIST_2_LONGITUDE_DEGREE GPS_MY_POSITION_LIST_2_LONGITUDE_MINUTE
        GPS_MY_POSITION_LIST_2_LONGITUDE_SECOND_ENCODED GPS_MY_POSITION_LIST_2_EAST_WEST
    ),
    MyPosition4Longitude "My Position 4 Longitude" (
        GPS_MY_POSITION_LIST_3_LONGITUDE_DEGREE GPS_MY_POSITION_LIST_3_LONGITUDE_MINUTE
        GPS_MY_POSITION_LIST_3_LONGITUDE_SECOND_ENCODED GPS_MY_POSITION_LIST_3_EAST_WEST
    ),
    MyPosition5Longitude "My Position 5 Longitude" (
        GPS_MY_POSITION_LIST_4_LONGITUDE_DEGREE GPS_MY_POSITION_LIST_4_LONGITUDE_MINUTE
        GPS_MY_POSITION_LIST_4_LONGITUDE_SECOND_ENCODED GPS_MY_POSITION_LIST_4_EAST_WEST
    )
        => "401" longitude default "W 0°00.0000'";

    /// The altitude of this stored position. The radio stores meters and shows
    /// feet when Menu 971 selects them; a value typed in ft is converted.
    MyPosition1Altitude "My Position 1 Altitude" GPS_MY_POSITION_LIST_0_ALTITUDE,
    MyPosition2Altitude "My Position 2 Altitude" GPS_MY_POSITION_LIST_1_ALTITUDE,
    MyPosition3Altitude "My Position 3 Altitude" GPS_MY_POSITION_LIST_2_ALTITUDE,
    MyPosition4Altitude "My Position 4 Altitude" GPS_MY_POSITION_LIST_3_ALTITUDE,
    MyPosition5Altitude "My Position 5 Altitude" GPS_MY_POSITION_LIST_4_ALTITUDE
        => "401" number(-500 ..= 15000, "m") default "0 m";

    /// How many digits of the position are left out when it is sent, to hide the
    /// exact place.
    PositionAmbiguity "Position Ambiguity" GPS_POSITION_AMBIGUITY
        => "402" choice(AMBIGUITIES) default "Off";

    /// Sends the sentences of the built-in GPS receiver to a computer, through
    /// the port of Menu 982.
    GpsPcOutput "GPS PC Output" GPS_PC_OUTPUT
        => "403" switch default "Off" kept by_restore;

    /// Which satellites the sentences for a computer or the microSD card report.
    GpsSatelliteInfoOutput "GPS Satellite Info Output" GPS_SAT_INFO_OUTPUT
        => "404" choice(SATELLITE_SYSTEMS) default "GPS/QZSS/Galileo";

    /// Includes the time, position, altitude and quality of the fix (GGA) in the
    /// GPS output and the track log. At least one sentence has to stay on.
    GpsSentenceGga "GPS Sentence GGA" GPS_SENTENCE_GPGGA
        => "405" switch default "On";

    /// Includes the position and time (GLL) in the GPS output and the track log.
    GpsSentenceGll "GPS Sentence GLL" GPS_SENTENCE_GPGLL
        => "405" switch default "Off";

    /// Includes the satellites in use and the precision (GSA) in the GPS output
    /// and the track log.
    GpsSentenceGsa "GPS Sentence GSA" GPS_SENTENCE_GPGSA
        => "405" switch default "Off";

    /// Includes the satellites in view (GSV) in the GPS output and the track
    /// log.
    GpsSentenceGsv "GPS Sentence GSV" GPS_SENTENCE_GPGSV
        => "405" switch default "Off";

    /// Includes the date, time, position, speed and course (RMC) in the GPS
    /// output and the track log.
    GpsSentenceRmc "GPS Sentence RMC" GPS_SENTENCE_GPRMC
        => "405" switch default "On";

    /// Includes the course and speed (VTG) in the GPS output and the track log.
    GpsSentenceVtg "GPS Sentence VTG" GPS_SENTENCE_GPVTG
        => "405" switch default "Off";

    /// Corrects GPS positions with the signals of WAAS, EGNOS and MSAS
    /// satellites.
    Sbas "SBAS" GPS_SBAS
        => "406" switch default "On";

    /// Records the way traveled on the microSD card. The built-in GPS (Menu 400)
    /// has to be on when this is turned on.
    TrackLog "Track Log" GPS_TRACK_LOG
        => "410" switch default "Off";

    /// When the track log records a point: after a time, after a distance, or
    /// with each APRS beacon.
    TrackLogRecordMethod "Track Log Record Method" GPS_RECODE_METHOD
        => "412" choice(RECORD_METHODS) default "Time";

    /// The time between two points of a track log that records by Time.
    TrackLogInterval "Track Log Interval" GPS_INTERVAL
        => "413" number(2 ..= 1800, "sec") default "10 sec";

    /// The distance between two points of a track log that records by Distance.
    TrackLogDistance "Track Log Distance" GPS_DISTANCE
        => "414" track_distance default "0.01";

    /// The speed of the GPS port. An NMEA receiver uses 4800 bps.
    GpsPortBaudRate "GPS Port Baud Rate" GPS_GPS_PORT_BAUD_RATE
        => "420" choice(GPS_PORT_SPEEDS) default "4800 bps" kept by_restore;

    /// What is connected to the GPS port: a GPS receiver, or a weather station of
    /// the named maker. The position of a GPS receiver is used only while the
    /// built-in GPS (Menu 400) is off.
    GpsPortInput "GPS Port Input" GPS_GPS_PORT_INPUT
        => "421" choice(GPS_PORT_INPUTS) default "Off" kept by_restore;

    /// What the GPS port sends: received stations as waypoints, or differential
    /// GPS corrections.
    GpsPortOutput "GPS Port Output" GPS_GPS_PORT_OUTPUT
        => "422" choice(GPS_PORT_OUTPUTS) default "Off" kept by_restore;

    [Aprs]

    /// The callsign that this station sends in APRS, with its SSID. NOCALL sends
    /// neither positions nor messages.
    AprsMyCallsign "APRS My Callsign" APRS_MY_CALLSIGN
        => "500" text(Callsign, 1 ..= 9, "a callsign such as N0CALL or N0CALL-9") default "NOCALL";

    /// The symbol that other stations see for this one.
    AprsIcon "APRS Icon" (APRS_ICON_TABLE_OVERLAY APRS_ICON_SYMBOL)
        => "501" icon default "Car (/>)";

    /// The comment sent with each position. EMERGENCY! sounds an alarm at every
    /// station that receives it, and some of them may call the police or the fire
    /// department: use it only when rescue is needed.
    AprsPositionComment "APRS Position Comment" APRS_POSITION_COMMENT
        => "502" choice(POSITION_COMMENTS) default "In Service"
        needs allow_transmit for "EMERGENCY!";

    /// Which of the five status texts is sent.
    AprsStatusText "APRS Status Text" APRS_STATUS_TEXT_SELECT
        => "503" choice(STATUS_TEXTS) default "Status Text 1";

    /// A status text, sent with beacons while it is the selected one. APRS foresees
    /// plain ASCII, so other stations may show letters such as é wrong.
    AprsStatusText1 "APRS Status Text 1" APRS_STATUS_TEXT_LIST_0_STATUS_TEXT,
    AprsStatusText2 "APRS Status Text 2" APRS_STATUS_TEXT_LIST_1_STATUS_TEXT,
    AprsStatusText3 "APRS Status Text 3" APRS_STATUS_TEXT_LIST_2_STATUS_TEXT,
    AprsStatusText4 "APRS Status Text 4" APRS_STATUS_TEXT_LIST_3_STATUS_TEXT,
    AprsStatusText5 "APRS Status Text 5" APRS_STATUS_TEXT_LIST_4_STATUS_TEXT
        => "503" text(Name, 0 ..= 42, "at most 42 characters: ASCII, é, ü and the like; ę, ł, š and the like count as two") default "";

    /// How often this status text is sent: 1/4 puts it in every fourth beacon.
    AprsStatusText1TxRate "APRS Status Text 1 TX Rate" APRS_STATUS_TEXT_LIST_0_TX_RATE,
    AprsStatusText2TxRate "APRS Status Text 2 TX Rate" APRS_STATUS_TEXT_LIST_1_TX_RATE,
    AprsStatusText3TxRate "APRS Status Text 3 TX Rate" APRS_STATUS_TEXT_LIST_2_TX_RATE,
    AprsStatusText4TxRate "APRS Status Text 4 TX Rate" APRS_STATUS_TEXT_LIST_3_TX_RATE,
    AprsStatusText5TxRate "APRS Status Text 5 TX Rate" APRS_STATUS_TEXT_LIST_4_TX_RATE
        => "503" choice(STATUS_TEXT_RATES) default "1/4";

    /// Which packet path is used. The path says which digipeaters may relay a
    /// packet. New-N is the method recommended worldwide.
    AprsPacketPath "APRS Packet Path" APRS_PACKET_PATH_TYPE
        => "504" choice(PACKET_PATHS) default "New-N";

    /// Starts the New-N path with WIDE1-1, which nearby fill-in digipeaters
    /// answer.
    AprsPacketPathNewNWide1 "APRS New-N Path WIDE1-1" APRS_PACKET_PATH_NEW_NWIDE_11
        => "504" switch default "On";

    /// How many times a packet on the New-N path may be relayed. Each further hop
    /// occupies the channel over a much wider area.
    AprsPacketPathNewNHops "APRS New-N Path Total Hops" APRS_PACKET_PATH_NEW_NHOPS
        => "504" number(0 ..= 7) default "2";

    /// Starts the Relay path with RELAY. The hops that remain use TRACE.
    AprsPacketPathRelay "APRS Relay Path RELAY" APRS_PACKET_PATH_RELAY_RELAY
        => "504" switch default "On";

    /// How many times a packet on the Relay path may be relayed.
    AprsPacketPathRelayHops "APRS Relay Path Total Hops" APRS_PACKET_PATH_RELAY_HOPS
        => "504" number(0 ..= 7) default "2";

    /// The abbreviation that the digipeaters of a region answer to, for the
    /// Region path.
    AprsPacketPathRegion "APRS Region Path Abbreviation" APRS_PACKET_PATH_ABBR
        => "504" text(Letters, 0 ..= 5, "at most 5 letters and digits") default "";

    /// How many times a packet on the Region path may be relayed.
    AprsPacketPathRegionHops "APRS Region Path Total Hops" APRS_PACKET_PATH_REGION_HOPS
        => "504" number(0 ..= 7) default "2";

    /// A path written out in full. An empty one sends packets that no station
    /// relays.
    AprsPacketPathOthers1 "APRS Others1 Path" APRS_PACKET_PATH_OTHERS
        => "504" text(Path(8), 0 ..= 79, "at most 8 callsigns or aliases, separated by commas") default "";

    /// A path written out in full, in at most 29 characters. An empty one sends
    /// packets that no station relays.
    AprsPacketPathOthers2 "APRS Others2 Path" APRS_PACKET_PATH_OTHERS_2,
    AprsPacketPathOthers3 "APRS Others3 Path" APRS_PACKET_PATH_OTHERS_3
        => "504" text(Path(8), 0 ..= 29, "callsigns or aliases, separated by commas, in at most 29 characters") default "";

    /// What the built-in TNC does. In APRS mode the radio receives packets, answers
    /// messages and sends beacons by itself. In KISS mode a program on the computer
    /// receives and sends packets at the port of Menu 984, which takes no commands
    /// then. The radio keeps the mode when it is switched off. It sets Off when the
    /// data band goes to DV, DR or AM, as band A does in Direct Mode and Terminal
    /// Mode. At the radio the APRS key changes the mode. The radio's menu does not
    /// show it.
    TncMode "TNC Mode" (own TNC_MODE)
        => none choice(TNC_MODES) default "Off" needs allow_transmit for "APRS" "KISS"
        kept by_restore;

    /// The packet speed of the built-in TNC. It has to match the APRS network.
    AprsDataSpeed "APRS Data Speed" APRS_TNC_DATA_SPEED
        => "505" choice(DATA_SPEEDS) default "1200 bps" kept by_restore;

    /// The band that receives and sends APRS packets.
    AprsDataBand "APRS Data Band" APRS_TNC_DATA_BAND
        => "506" choice(BANDS) default "A Band" kept by_restore;

    /// Tunes the data band to the stored APRS channel when APRS is turned on with
    /// the key at the radio. Turning APRS on by command leaves the frequency as it
    /// is.
    #[doc(alias = "Automatic Frequency Settings")]
    AprsAutoChannel "APRS Auto Channel Setting" APRS_AUTO_CH_SETTING
        => "507" switch default "Off" kept by_restore;

    /// What makes the built-in TNC wait before it transmits: any signal on the
    /// data band, packet data at its own speed, or nothing.
    AprsDcdSense "APRS DCD Sense" APRS_TNC_DCD_SENSE
        => "508" choice(DCD_SENSES) default "Busy";

    /// How long flags are sent ahead of the data. Use the shortest time with
    /// which other stations still receive the packets.
    AprsTxDelay "APRS TX Delay" APRS_TNC_TX_DELAY
        => "509" choice(TX_DELAYS) default "200 ms";

    /// Keeps the frequency, tone and mode of the data band from being changed at
    /// the radio while APRS is on. The radio then also refuses commands for the
    /// mode, the step and the channels of this band; it takes a new frequency.
    AprsLockFrequency "APRS Lock Frequency" APRS_FREQUENCY
        => "50A" switch default "Off";

    /// Keeps PTT from transmitting on the data band while APRS is on. The radio
    /// then also refuses the command to transmit.
    AprsLockPtt "APRS Lock PTT" APRS_PTT
        => "50A" switch default "Off" kept by_restore;

    /// Keeps the APRS key from ending APRS mode. The radio then also refuses each
    /// command for the TNC, such as the one that starts KISS mode.
    AprsLockAprsKey "APRS Lock APRS Key" APRS_APRS_KEY
        => "50A" switch default "Off";

    /// What sends a beacon: the BCON key, the release of PTT, a fixed interval,
    /// or the speed and course of the vehicle. The last three do so only while APRS
    /// Beacon TX is on. With PTT, let the band without APRS mode be the control
    /// band when a program transmits, also after APRS mode and this method have
    /// ended. Otherwise its command did not end the transmission in an emulator.
    /// The time-out timer did (Menu 111).
    AprsBeaconMethod "APRS Beacon Method" APRS_BEACON_TX_METHOD
        => "510" choice(BEACON_METHODS) default "Auto"
        needs allow_transmit for "Auto" "SmartBeaconing" kept by_restore;

    /// Whether the radio sends beacons in APRS mode with the methods PTT, Auto and
    /// SmartBeaconing. At the radio the BCON key turns this on and off. With the
    /// method Manual the key sends one beacon instead, and this has no effect. The
    /// radio's menu does not show it.
    AprsBeaconTx "APRS Beacon TX" (own BEACON_TX)
        => none switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// The time between beacons with the method Auto, and the shortest time
    /// between them with the method PTT. Menu 512 makes it longer for a station
    /// that does not move. 0.2 and 0.5 min load the APRS network; the radio asks
    /// before it takes them. SmartBeaconing has Menus 530 to 535 instead of this,
    /// the decay algorithm and proportional pathing.
    AprsBeaconInterval "APRS Beacon Initial Interval" APRS_BEACON_TX_INTERVAL
        => "511" choice(BEACON_INTERVALS) default "1 min" kept by_restore;

    /// Sends automatic beacons less and less often while the position does not
    /// change: 1, 2, 4, 8 and 16 minutes after one another, and then every 32
    /// minutes. A longer interval of Menu 511 goes before a shorter one of these.
    /// It has no effect with SmartBeaconing.
    AprsBeaconDecay "APRS Beacon Decay Algorithm" APRS_BEACON_TX_DECAY
        => "512" switch default "On" kept by_restore;

    /// At or below this speed the station counts as stopped, until it reaches the
    /// moving speed: the decay algorithm then spaces its beacons out. Default is 1
    /// knot. It has to be lower than the moving speed. The radio's menu does not
    /// show it.
    AprsStoppedSpeed "APRS Stopped Speed" (own STOPPED_SPEED)
        => none beacon_speed(0 ..= 99) default "Default";

    /// Changes the path from beacon to beacon, so that only some are relayed far.
    /// It has no effect with SmartBeaconing.
    AprsBeaconProportionalPathing "APRS Beacon Proportional Pathing" APRS_BEACON_TX_PROPORTION
        => "513" switch default "On" kept by_restore;

    /// At or above this speed the station counts as moving, until it falls to the
    /// stopped speed: its beacons then have the interval of Menu 511, and
    /// proportional pathing. Default is 3 knots. It has to be higher than the
    /// stopped speed. Both speeds count only while the decay algorithm is on. The
    /// radio's menu does not show it.
    AprsMovingSpeed "APRS Moving Speed" (own MOVING_SPEED)
        => none beacon_speed(1 ..= 100) default "Default";

    /// Includes this station's speed in its beacons.
    AprsBeaconSpeed "APRS Beacon Speed" APRS_BEACON_SPEED_OFF
        => "514" switch default "On";

    /// Includes this station's altitude in its beacons.
    AprsBeaconAltitude "APRS Beacon Altitude" APRS_BEACON_ALTITUDE_OFF
        => "515" switch default "Off";

    /// Which of the three objects is sent.
    AprsObject "APRS Object" APRS_OBJECT_USED_NO
        => "516" choice(OBJECTS) default "Object1";

    /// Whether the radio sends that object in APRS mode, as often as its method
    /// says. At the radio the keys F and OBJ turn this on and off. The radio turns
    /// it off after the last transmission with the method Temp. The radio's menu
    /// does not show it.
    AprsObjectTx "APRS Object TX" (own OBJECT_TX)
        => none switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// The name under which other stations list this object.
    AprsObject1Name "APRS Object 1 Name" APRS_OBJECT_LIST_0_NAME,
    AprsObject2Name "APRS Object 2 Name" APRS_OBJECT_LIST_1_NAME,
    AprsObject3Name "APRS Object 3 Name" APRS_OBJECT_LIST_2_NAME
        => "516" text(Ascii, 0 ..= 9, "at most 9 ASCII characters") default "";

    /// Whether the object is announced or withdrawn (Killed). An object carries
    /// a time, an item does not.
    AprsObject1Type "APRS Object 1 Type" APRS_OBJECT_LIST_0_OBJECT_TX_FORMAT,
    AprsObject2Type "APRS Object 2 Type" APRS_OBJECT_LIST_1_OBJECT_TX_FORMAT,
    AprsObject3Type "APRS Object 3 Type" APRS_OBJECT_LIST_2_OBJECT_TX_FORMAT
        => "516" choice(OBJECT_TYPES) default "Live Object" kept by_restore;

    /// How the object is repeated once APRS Object TX is on: Off sends nothing,
    /// Temp. sends it eight times in 32 minutes, with ever longer pauses, and Auto
    /// goes on.
    AprsObject1Method "APRS Object 1 Method" APRS_OBJECT_LIST_0_OBJECT_TX_INTERVAL,
    AprsObject2Method "APRS Object 2 Method" APRS_OBJECT_LIST_1_OBJECT_TX_INTERVAL,
    AprsObject3Method "APRS Object 3 Method" APRS_OBJECT_LIST_2_OBJECT_TX_INTERVAL
        => "516" choice(OBJECT_METHODS) default "Temp."
        needs allow_transmit for "Temp." "Auto (15min)" "Auto (30min)" "Auto (60min)"
        kept by_restore;

    /// The latitude of this object.
    AprsObject1Latitude "APRS Object 1 Latitude" (
        APRS_OBJECT_LIST_0_LATITUDE_DEGREE APRS_OBJECT_LIST_0_LATITUDE_MINUTE
        APRS_OBJECT_LIST_0_LATITUDE_SECOND_ENCODED APRS_OBJECT_LIST_0_NORTH_SOUTH
    ),
    AprsObject2Latitude "APRS Object 2 Latitude" (
        APRS_OBJECT_LIST_1_LATITUDE_DEGREE APRS_OBJECT_LIST_1_LATITUDE_MINUTE
        APRS_OBJECT_LIST_1_LATITUDE_SECOND_ENCODED APRS_OBJECT_LIST_1_NORTH_SOUTH
    ),
    AprsObject3Latitude "APRS Object 3 Latitude" (
        APRS_OBJECT_LIST_2_LATITUDE_DEGREE APRS_OBJECT_LIST_2_LATITUDE_MINUTE
        APRS_OBJECT_LIST_2_LATITUDE_SECOND_ENCODED APRS_OBJECT_LIST_2_NORTH_SOUTH
    )
        => "516" latitude default "N 0°00.0000'";

    /// The longitude of this object.
    AprsObject1Longitude "APRS Object 1 Longitude" (
        APRS_OBJECT_LIST_0_LONGITUDE_DEGREE APRS_OBJECT_LIST_0_LONGITUDE_MINUTE
        APRS_OBJECT_LIST_0_LONGITUDE_SECOND_ENCODED APRS_OBJECT_LIST_0_EAST_WEST
    ),
    AprsObject2Longitude "APRS Object 2 Longitude" (
        APRS_OBJECT_LIST_1_LONGITUDE_DEGREE APRS_OBJECT_LIST_1_LONGITUDE_MINUTE
        APRS_OBJECT_LIST_1_LONGITUDE_SECOND_ENCODED APRS_OBJECT_LIST_1_EAST_WEST
    ),
    AprsObject3Longitude "APRS Object 3 Longitude" (
        APRS_OBJECT_LIST_2_LONGITUDE_DEGREE APRS_OBJECT_LIST_2_LONGITUDE_MINUTE
        APRS_OBJECT_LIST_2_LONGITUDE_SECOND_ENCODED APRS_OBJECT_LIST_2_EAST_WEST
    )
        => "516" longitude default "W 0°00.0000'";

    /// The symbol that other stations see for this object.
    AprsObject1Icon "APRS Object 1 Icon" (
        APRS_OBJECT_LIST_0_OBJECT_TABLE APRS_OBJECT_LIST_0_OBJECT_SYMBOL
    ),
    AprsObject2Icon "APRS Object 2 Icon" (
        APRS_OBJECT_LIST_1_OBJECT_TABLE APRS_OBJECT_LIST_1_OBJECT_SYMBOL
    ),
    AprsObject3Icon "APRS Object 3 Icon" (
        APRS_OBJECT_LIST_2_OBJECT_TABLE APRS_OBJECT_LIST_2_OBJECT_SYMBOL
    )
        => "516" icon default "Eyeball (/E)";

    /// The comment sent with this object.
    AprsObject1Comment "APRS Object 1 Comment" APRS_OBJECT_LIST_0_OBJECT_COMMENT,
    AprsObject2Comment "APRS Object 2 Comment" APRS_OBJECT_LIST_1_OBJECT_COMMENT,
    AprsObject3Comment "APRS Object 3 Comment" APRS_OBJECT_LIST_2_OBJECT_COMMENT
        => "516" text(Ascii, 0 ..= 42, "at most 42 ASCII characters") default "";

    /// Sends the readings of a weather station that is connected to the GPS port
    /// and selected in Menu 421.
    AprsWeatherTx "APRS Weather TX" APRS_WEATHER_TX
        => "517" switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// The time between two weather reports.
    AprsWeatherTxInterval "APRS Weather TX Interval" APRS_WEATHER_TX_INTERVAL
        => "518" choice(WEATHER_INTERVALS) default "5 min" kept by_restore;

    /// Starts the status text with the frequency of the voice band, so that
    /// others can call there.
    AprsQsyInStatus "APRS QSY Info in Status" APRS_QSY_IN_STATUS
        => "520" switch default "Off";

    /// Adds the tone and the FM width of the voice band to its frequency.
    AprsQsyToneNarrow "APRS QSY Tone/Narrow" APRS_QSY_TONE_NARROW
        => "521" switch default "Off";

    /// Adds the shift and the offset of the voice band to its frequency.
    AprsQsyShiftOffset "APRS QSY Shift/Offset" APRS_QSY_SHIFT_OFFSET
        => "522" switch default "Off";

    /// Ignores the voice frequency that a station farther away than this sends.
    AprsQsyLimitDistance "APRS QSY Limit Distance" APRS_QSY_LIMIT
        => "523" distance_limit default "Off";

    /// The speed below which smart beaconing sends beacons at the slow rate of
    /// Menu 531.
    AprsSmartBeaconingLowSpeed "SmartBeaconing Low Speed" APRS_LOW_SPEED_SPEED
        => "530" speed(2 ..= 30) default "5";

    /// The speed above which smart beaconing sends beacons at the fast rate of
    /// Menu 532.
    AprsSmartBeaconingHighSpeed "SmartBeaconing High Speed" APRS_HI_SPEED_SPEED
        => "530" speed(2 ..= 90) default "70";

    /// The time between smart beacons below the low speed. It has to be longer than
    /// the fast rate of Menu 532.
    AprsSmartBeaconingSlowRate "SmartBeaconing Slow Rate" APRS_SLOW_RATE_TIME
        => "531" number(1 ..= 100, "min") default "30 min";

    /// The time between smart beacons above the high speed on a straight road. It
    /// has to be shorter than the slow rate of Menu 531.
    AprsSmartBeaconingFastRate "SmartBeaconing Fast Rate" APRS_FAST_RATE_TIME
        => "532" number(10 ..= 180, "sec") default "120 sec";

    /// The smallest change of course that sends a smart beacon.
    AprsSmartBeaconingTurnAngle "SmartBeaconing Turn Angle" APRS_TURN_ANGLE_DEG
        => "533" number(5 ..= 90, "deg") default "28 deg";

    /// Asks for sharper turns at low speed: ten times this number, divided by
    /// the speed, is added to the turn angle in degrees.
    AprsSmartBeaconingTurnSlope "SmartBeaconing Turn Slope" APRS_TURN_SLOPE_DEG_SPEED
        => "534" number(1 ..= 255) default "26";

    /// The shortest time between a smart beacon and the next one that a turn
    /// sends.
    AprsSmartBeaconingTurnTime "SmartBeaconing Turn Time" APRS_TURN_TIME_TIME
        => "535" number(5 ..= 180, "sec") default "60 sec";

    /// The sentence in which waypoints are sent to a GPS receiver or a computer:
    /// NMEA is the standard one.
    AprsWaypointFormat "APRS Waypoint Format" APRS_WAYPOINT_FORMAT
        => "540" choice(WAYPOINT_FORMATS) default "NMEA";

    /// How many characters of a callsign name a waypoint.
    AprsWaypointLength "APRS Waypoint Length" APRS_WAYPOINT_LENGTH
        => "541" choice(WAYPOINT_LENGTHS) default "6-Char";

    /// Which stations are sent as waypoints: all, those within the position
    /// limit, or those that pass the packet filter.
    AprsWaypointOutput "APRS Waypoint Output" APRS_WAYPOINT_OUTPUT
        => "542" choice(WAYPOINT_OUTPUTS) default "All";

    /// Ignores stations farther away than this.
    AprsPositionLimit "APRS Position Limit" APRS_FILTER_POSITION_LIMIT
        => "550" distance_limit default "Off";

    /// Receives packets from stations of this type. A packet of two types, such as
    /// an object with the symbol of a car, is received while one of them is on.
    AprsFilterWeather "APRS Filter Weather" APRS_FILTER_TYPE_WEATHER,
    AprsFilterDigipeater "APRS Filter Digipeater" APRS_FILTER_TYPE_DIGIPEATER,
    AprsFilterMobile "APRS Filter Mobile" APRS_FILTER_TYPE_MOBILE,
    AprsFilterObject "APRS Filter Object/Item" APRS_FILTER_TYPE_OBJECT,
    AprsFilterNavitra "APRS Filter NAVITRA" APRS_FILTER_TYPE_NAVITRA,
    AprsFilterOneWay "APRS Filter 1-Way" APRS_FILTER_TYPE_1_WAY,
    AprsFilterOthers "APRS Filter Others" APRS_FILTER_TYPE_OTHERS
        => "551" switch default "On";

    /// A phrase that can be pasted into an APRS message.
    AprsUserPhrase1 "APRS User Phrase 1" APRS_USER_PHRASE_LIST_0_USER_PHRASE,
    AprsUserPhrase2 "APRS User Phrase 2" APRS_USER_PHRASE_LIST_1_USER_PHRASE,
    AprsUserPhrase3 "APRS User Phrase 3" APRS_USER_PHRASE_LIST_2_USER_PHRASE,
    AprsUserPhrase4 "APRS User Phrase 4" APRS_USER_PHRASE_LIST_3_USER_PHRASE,
    AprsUserPhrase5 "APRS User Phrase 5" APRS_USER_PHRASE_LIST_4_USER_PHRASE,
    AprsUserPhrase6 "APRS User Phrase 6" APRS_USER_PHRASE_LIST_5_USER_PHRASE,
    AprsUserPhrase7 "APRS User Phrase 7" APRS_USER_PHRASE_LIST_6_USER_PHRASE,
    AprsUserPhrase8 "APRS User Phrase 8" APRS_USER_PHRASE_LIST_7_USER_PHRASE,
    AprsUserPhrase9 "APRS User Phrase 9" APRS_USER_PHRASE_LIST_8_USER_PHRASE,
    AprsUserPhrase10 "APRS User Phrase 10" APRS_USER_PHRASE_LIST_9_USER_PHRASE,
    AprsUserPhrase11 "APRS User Phrase 11" APRS_USER_PHRASE_LIST_10_USER_PHRASE,
    AprsUserPhrase12 "APRS User Phrase 12" APRS_USER_PHRASE_LIST_11_USER_PHRASE,
    AprsUserPhrase13 "APRS User Phrase 13" APRS_USER_PHRASE_LIST_12_USER_PHRASE,
    AprsUserPhrase14 "APRS User Phrase 14" APRS_USER_PHRASE_LIST_13_USER_PHRASE,
    AprsUserPhrase15 "APRS User Phrase 15" APRS_USER_PHRASE_LIST_14_USER_PHRASE,
    AprsUserPhrase16 "APRS User Phrase 16" APRS_USER_PHRASE_LIST_15_USER_PHRASE,
    AprsUserPhrase17 "APRS User Phrase 17" APRS_USER_PHRASE_LIST_16_USER_PHRASE,
    AprsUserPhrase18 "APRS User Phrase 18" APRS_USER_PHRASE_LIST_17_USER_PHRASE,
    AprsUserPhrase19 "APRS User Phrase 19" APRS_USER_PHRASE_LIST_18_USER_PHRASE,
    AprsUserPhrase20 "APRS User Phrase 20" APRS_USER_PHRASE_LIST_19_USER_PHRASE
        => "560" text(Message, 0 ..= 32, "at most 32 ASCII characters, none of them {, | or ~") default "";

    /// Answers APRS messages to this station with the text of Menu 564, if they
    /// ask for an acknowledgment. An empty text answers nothing. The radio puts
    /// AA: before the text. Messages that come while it waits to answer (Menu
    /// 563) get one answer together.
    AprsAutoReply "APRS Auto Reply" APRS_AUTO_REPLY_ON_OFF
        => "561" switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// Whose messages are answered: one callsign, every callsign that starts
    /// with the letters before an asterisk, or everyone. Nobody when it is empty.
    AprsAutoReplyTo "APRS Auto Reply To" APRS_AUTO_REPLY_TARGET_CALL
        => "562" text(Recipient, 0 ..= 9, "a callsign, the start of one followed by an asterisk, an asterisk, or nothing") default "*";

    /// How long the radio waits before it answers. Pressing a key or turning the
    /// dial meanwhile cancels the answer, and so does a step up or down by
    /// command. Other commands do not.
    AprsAutoReplyDelay "APRS Auto Reply Delay Time" APRS_AUTO_REPLY_DELAY_TIME
        => "563" choice(REPLY_DELAYS) default "10 sec" kept by_restore;

    /// The text of the automatic answer. While it is empty, there is no answer.
    AprsAutoReplyMessage "APRS Auto Reply Message Text" APRS_AUTO_REPLY_MESSAGE
        => "564" text(Message, 0 ..= 50, "at most 50 ASCII characters, none of them {, | or ~") default "";

    /// Which received packets beep, even while the key beep is off. Mine is
    /// messages to this station and its own packets relayed back.
    AprsRxBeep "APRS RX Beep" APRS_RX_BEEP_TYPE
        => "570" choice(RX_BEEPS) default "All";

    /// Beeps when a beacon or a message is sent automatically.
    AprsTxBeep "APRS TX Beep" APRS_TX_BEEP_ON_OFF
        => "571" switch default "On";

    /// The station whose messages sound a special tone. The SSID has to match.
    AprsSpecialCall "APRS Special Call" APRS_SPECIAL_CALL
        => "572" text(Callsign, 0 ..= 9, "a callsign such as N0CALL-9, or nothing") default "";

    /// How much of the screen a received packet takes: a line, all of it for new
    /// packets, or all of it for every packet.
    AprsDisplayArea "APRS Display Area" APRS_INTERRUPT_DISPLAY_AREA
        => "573" choice(DISPLAY_AREAS) default "Entire Always";

    /// How long a received packet stays on the screen. Infinite waits for a key.
    AprsInterruptTime "APRS Interrupt Time" APRS_INTERRUPT_DISPLAY_TIME
        => "574" choice(INTERRUPT_TIMES) default "10 sec";

    /// Reads out the sender and the text of each message to this station, even
    /// while the voice guidance (Menu 922) is off.
    AprsVoice "APRS Voice" APRS_APRS_VOICE
        => "575" switch default "Off";

    /// Relays packets whose path asks for this station by its callsign. After one
    /// of them, firmware 1.02 can go on transmitting until the radio is switched
    /// off. Update it to 1.03 first.
    AprsDigipeat "APRS Digipeat (My Call)" APRS_DIGIPEAT_MY_CALLSIGN
        => "580" switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// How long UIdigipeat, UIflood and UItrace do not relay the same packet
    /// again. Digipeat (My Call) always does.
    AprsUiCheck "APRS UIcheck" APRS_UICHECK
        => "581" number(0 ..= 250, "sec") default "28 sec";

    /// Relays packets whose path asks for one of the aliases of Menu 583, and
    /// puts this station's callsign in its place. After one of them, firmware 1.02
    /// can go on transmitting until the radio is switched off. Update it to 1.03
    /// first.
    AprsUiDigipeat "APRS UIdigipeat" APRS_UIDIGIPEAT
        => "582" switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// The aliases that Menu 582 answers to. Without one, firmware 1.02 and 1.03
    /// relay nothing with that menu. Menu 580 answers to this station's callsign.
    AprsUiDigipeatAliases "APRS UIdigi Aliases" APRS_UIDIGI_ALIASES
        => "583" text(Path(4), 0 ..= 39, "at most 4 callsigns or aliases, separated by commas") default "";

    /// Relays packets whose path counts hops under the alias of Menu 585, such
    /// as CA3-3, without recording every station on the way. Meant for regional
    /// paths. After one of them, firmware 1.02 can go on transmitting until the
    /// radio is switched off. Update it to 1.03 first.
    AprsUiFlood "APRS UIflood" APRS_UIFLOOD
        => "584" switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// The alias that Menu 584 answers to, without its digits.
    AprsUiFloodAlias "APRS UIflood Alias" APRS_UIFLOOD_ALIASES
        => "585" text(Letters, 0 ..= 5, "at most 5 letters and digits") default "";

    /// Whether Menu 584 puts this station's callsign into the path: only when no
    /// other is there (First), in place of any other (ID) or never (NOID).
    AprsUiFloodSubstitution "APRS UIflood Substitution" APRS_UIFLOOD_SUBSTITUTION
        => "586" choice(SUBSTITUTIONS) default "First";

    /// Relays packets whose path counts hops under the alias of Menu 588, such
    /// as WIDE2-1, and records this station's callsign in the path. After one of
    /// them, firmware 1.02 can go on transmitting until the radio is switched off.
    /// Update it to 1.03 first.
    AprsUiTrace "APRS UItrace" APRS_UITRACE
        => "587" switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// The alias that Menu 587 answers to, without its digits.
    AprsUiTraceAlias "APRS UItrace Alias" APRS_UITRACE_ALIASES
        => "588" text(Letters, 1 ..= 5, "1 to 5 letters and digits") default "TEMP";

    /// What goes to a computer through the port of Menu 983: the packets as
    /// received, or waypoints.
    AprsPcOutput "APRS PC Output" APRS_PC_OUTPUT
        => "590" choice(PACKET_OUTPUTS) default "Off" kept by_restore;

    /// The destination name of messages, objects and weather reports, and which
    /// stations are listed. With APRS, these are the stations that send to a name
    /// for everybody, such as APRS, BEACON, CQ, GPS, ID, QST, TEST or WX. Altnet
    /// sends the name of the Altnet Address, which has to be set, and lists only
    /// stations that send to the same one. Stations in the Mic-E format, messages
    /// and bulletins are received from every network.
    #[doc(alias = "UNPROTOCOL")]
    AprsNetwork "APRS Network" APRS_NETWORK_TYPE
        => "591" choice(NETWORKS) default "APRS (APK103)";

    /// The destination name used while APRS Network is Altnet.
    AprsAltnetAddress "APRS Altnet Address" APRS_ALTNET_ADDRESS
        => "591" text(Callsign, 0 ..= 6, "at most 6 letters and digits, with an SSID or without, such as CLUB or CLUB-1") default "";

    /// Sends packets with a tone that tells others this station is in range. RX
    /// Only listens for the tone without sending it. On goes before the tone and
    /// the code that the data band has itself, and sends no tone at 9600 bps.
    AprsVoiceAlert "APRS Voice Alert" APRS_VOICE_ALERT_ON_OFF
        => "592" choice(VOICE_ALERTS) default "Off";

    /// The tone of the voice alert. Both stations need the same one.
    AprsVoiceAlertFrequency "APRS Voice Alert Frequency" APRS_VOICE_ALERT_TONE_NO
        => "593" choice(CTCSS_TONES) default "100.0 Hz";

    /// The message groups whose messages are received. Messages to this
    /// station's callsign always are. An asterisk at the end of a code stands for
    /// whatever follows, elsewhere for one character. Give at most five codes:
    /// of six, firmware 1.02 and 1.03 ignore one or two.
    #[doc(alias = "Group Filtering")]
    AprsMessageGroups "APRS Message Group Code" APRS_MESSAGE_GROUP
        => "594" text(Patterns(9), 0 ..= 59, "at most 6 codes of 9 characters, separated by commas") default "ALL,QST,CQ,KWD";

    /// The bulletin groups whose bulletins are received. Without a code, all
    /// bulletins are. With one, those to no group are not. Give at most five
    /// codes: of six, firmware 1.02 and 1.03 ignore one or two.
    #[doc(alias = "Group Filtering")]
    AprsBulletinGroups "APRS Bulletin Group Code" APRS_BULLETIN_GROUP
        => "595" text(Codes(5), 0 ..= 35, "at most 6 codes of 5 characters, separated by commas") default "";

    [Digital]

    /// Which of the six callsigns is sent in DV and DR mode. The radio does not
    /// transmit in these modes while that callsign is empty.
    DvMyCallsign "DV My Callsign" (own MY_CALLSIGN_SELECT)
        => "610" choice(CALLSIGN_SLOTS) default "Callsign 1";

    /// An own callsign for DV and DR mode.
    DvMyCallsign1 "DV My Callsign 1" (own MY_CALLSIGN_1),
    DvMyCallsign2 "DV My Callsign 2" (own MY_CALLSIGN_2),
    DvMyCallsign3 "DV My Callsign 3" (own MY_CALLSIGN_3),
    DvMyCallsign4 "DV My Callsign 4" (own MY_CALLSIGN_4),
    DvMyCallsign5 "DV My Callsign 5" (own MY_CALLSIGN_5),
    DvMyCallsign6 "DV My Callsign 6" (own MY_CALLSIGN_6)
        => "610" text(DstarCallsign, 0 ..= 8, "at most 8 letters, digits, spaces and slashes") default "";

    /// The memo that follows this callsign after a slash, such as the radio's
    /// name.
    DvMyCallsign1Memo "DV My Callsign 1 Memo" (own MY_CALLSIGN_1_MEMO),
    DvMyCallsign2Memo "DV My Callsign 2 Memo" (own MY_CALLSIGN_2_MEMO),
    DvMyCallsign3Memo "DV My Callsign 3 Memo" (own MY_CALLSIGN_3_MEMO),
    DvMyCallsign4Memo "DV My Callsign 4 Memo" (own MY_CALLSIGN_4_MEMO),
    DvMyCallsign5Memo "DV My Callsign 5 Memo" (own MY_CALLSIGN_5_MEMO),
    DvMyCallsign6Memo "DV My Callsign 6 Memo" (own MY_CALLSIGN_6_MEMO)
        => "610" text(Memo, 0 ..= 4, "at most 4 ASCII characters, none a comma") default "";

    /// The message sent along with voice in DV and DR mode.
    DvTxMessage "DV TX Message" DV_MY_DV_MESSAGE_SELECT
        => "611" choice(TX_MESSAGES) default "Off";

    /// A message that can be selected to be sent along with voice.
    DvTxMessage1 "DV TX Message 1" DV_MY_DV_MESSAGE_LIST_0_MY_DV_MESSAGE,
    DvTxMessage2 "DV TX Message 2" DV_MY_DV_MESSAGE_LIST_1_MY_DV_MESSAGE,
    DvTxMessage3 "DV TX Message 3" DV_MY_DV_MESSAGE_LIST_2_MY_DV_MESSAGE,
    DvTxMessage4 "DV TX Message 4" DV_MY_DV_MESSAGE_LIST_3_MY_DV_MESSAGE,
    DvTxMessage5 "DV TX Message 5" DV_MY_DV_MESSAGE_LIST_4_MY_DV_MESSAGE
        => "611" text(Latin, 0 ..= 20, "at most 20 characters: ASCII, é, ü and the like") default "";

    /// Answers a call when PTT is pressed while the caller is shown, without
    /// changing the settings for later transmissions. It does nothing while Menu
    /// 640 is Off.
    DvDirectReply "DV Direct Reply" DV_DIRECT_REPLY_TX_RX
        => "612" switch default "On" kept by_restore;

    /// How long the radio waits before the automatic reply of Menu 61A.
    DvAutoReplyTiming "DV Auto Reply Timing" DV_AUTO_REPLY_TIMING_TX_RX
        => "613" choice(REPLY_TIMES) default "Immediate" kept by_restore;

    /// How long the radio waits after fast data before it receives again.
    DvDataTxEndTiming "DV Data TX End Timing" DV_DATA_TX_END_TIMING_TX_RX
        => "614" choice(DATA_END_TIMES) default "Off";

    /// The lowest volume at which an EMR call is heard. Such a call is meant for
    /// urgent messages and opens the squelch of every radio that receives it.
    DvEmrVolume "DV EMR Volume Level" DV_EMR_VOLUME_LEVEL_TX_RX
        => "615" level(50) default "Level 25";

    /// Follows received digital signals that are slightly off frequency.
    DvRxAfc "DV RX AFC" DV_RX_AFC_TX_RX
        => "616" switch default "On";

    /// Switches from DV to FM when an FM signal arrives. It does nothing in DR
    /// mode.
    DvFmAutoDetect "DV FM Auto Detect" DV_FM_AUTO_DET_ON_DV_TX_RX
        => "617" switch default "Off";

    /// Which received digital data goes to the computer at the port of Menu 985:
    /// all, what the digital squelch lets through, or what arrives while DV Data
    /// Mode is on.
    DvDataFrameOutput "DV Data Frame Output" DV_DATA_FRAME_OUTPUT_TX_RX
        => "618" choice(DATA_FRAME_OUTPUTS) default "All";

    /// While a band is in DV or DR mode, the radio transmits what a computer
    /// writes to the port of Menu 985. That port takes no commands then, and PTT
    /// does not transmit on such a band. At the radio: F, then FROM, in DV or DR
    /// mode.
    DvDataMode "DV Data Mode" (own DV_DATA_MODE)
        => none switch default "Off" needs allow_transmit for "On" kept by_restore;

    /// Answers a call to this station by itself: without voice, or with the
    /// voice message of Menu 312.
    DvAutoReply "DV Auto Reply" DV_AUTO_REPLY
        => "61A" choice(DV_AUTO_REPLIES) default "Off"
        needs allow_transmit for "On" "On (Voice)" kept by_restore;

    /// Sends this station's position along with voice. If My Position (Menu 401)
    /// is GPS, the latest one goes out again and again while the station talks.
    DvGpsInfoInFrame "DV GPS Info in Frame" DV_GPS_INFO_IN_FRAME_GPS_DATA_TX
        => "630" switch default "Off";

    /// Includes the time, position, altitude and quality of the fix (GGA) in the
    /// position sent with voice. One to four sentences can be on.
    DvGpsSentenceGga "DV GPS Sentence GGA" DV_SENTENCE_GPS_DATA_TX_GPGGA
        => "631" switch default "On";

    /// Includes the position and time (GLL) in the position sent with voice.
    DvGpsSentenceGll "DV GPS Sentence GLL" DV_SENTENCE_GPS_DATA_TX_GPGLL
        => "631" switch default "Off";

    /// Includes the satellites in use and the precision (GSA) in the position
    /// sent with voice, provided that My Position is GPS.
    DvGpsSentenceGsa "DV GPS Sentence GSA" DV_SENTENCE_GPS_DATA_TX_GPGSA
        => "631" switch default "Off";

    /// Includes the satellites in view (GSV) in the position sent with voice,
    /// provided that My Position is GPS.
    DvGpsSentenceGsv "DV GPS Sentence GSV" DV_SENTENCE_GPS_DATA_TX_GPGSV
        => "631" switch default "Off";

    /// Includes the date, time, position, speed and course (RMC) in the position
    /// sent with voice.
    DvGpsSentenceRmc "DV GPS Sentence RMC" DV_SENTENCE_GPS_DATA_TX_GPRMC
        => "631" switch default "On";

    /// Includes the course and speed (VTG) in the position sent with voice,
    /// provided that My Position is GPS.
    DvGpsSentenceVtg "DV GPS Sentence VTG" DV_SENTENCE_GPS_DATA_TX_GPVTG
        => "631" switch default "Off";

    /// Sends the position with voice in the APRS format, with the callsign, icon
    /// and status text of APRS, but without the position comment (Menu 502) and
    /// the voice frequency (Menu 520). Without a callsign for APRS (Menu 500) it
    /// has the one for D-STAR. No other sentence is sent then.
    DvGpsSentenceAprs "DV GPS Sentence APRS" DV_SENTENCE_GPS_DATA_TX_APRS
        => "631" switch default "Off";

    /// Transmits the position from GPS at this interval, without PTT, provided that
    /// Menu 630 is On and My Position (Menu 401) is GPS. Meant for DV mode only:
    /// leave it off in DR mode. In Terminal Mode it calls everybody on the
    /// reflector each time.
    DvGpsAutoTx "DV GPS Auto TX" DV_AUTO_TX_GPS_DATA_TX
        => "632" choice(GPS_AUTO_TIMES) default "Off"
        needs allow_transmit for "0.2 min" "0.5 min" "1 min" "2 min" "3 min" "5 min" "10 min"
            "20 min" "30 min" "60 min"
        kept by_restore;

    /// For which received calls the caller is shown in a window: none, all,
    /// those that the digital squelch lets through, or those to this station.
    /// With Off, one line shows the callsign.
    #[doc(alias = "Break-in Display")]
    DvDisplayMethod "DV RX Display Method" DV_DISPLAY_METHOD_RX_NOTIFICATION
        => "640" choice(DISPLAY_METHODS) default "All";

    /// How much of the screen the caller takes while one band is shown.
    DvSingleDisplaySize "DV RX Single Display Size" DV_SINGLE_DISPLAY_SIZE_RX_NOTIFICATION
        => "641" choice(DISPLAY_SIZES) default "Entire Display";

    /// How much of the screen the caller takes while two bands are shown. It is one
    /// line while the other band scans.
    DvDualDisplaySize "DV RX Dual Display Size" DV_DUAL_DISPLAY_SIZE_RX_NOTIFICATION
        => "642" choice(DISPLAY_SIZES) default "Entire Display";

    /// How long the caller stays on the screen after the call ends. The answer of a
    /// repeater stays for five seconds at most.
    DvDisplayHoldTime "DV RX Display Hold Time" DV_DISPLAY_HOLD_TIME_RX_NOTIFICATION
        => "643" choice(HOLD_TIMES) default "10 sec";

    /// For which received calls the callsign is read out. A kerchunk is a call
    /// shorter than two seconds, or in DR mode the repeater's answer to one that
    /// this station sent.
    DvCallsignAnnounce "DV Callsign Announce" DV_CALLSIGN_ANNOUNCE_RX_NOTIFICATION
        => "644" choice(CALLSIGN_ANNOUNCES) default "Off";

    /// Beeps when a received call ends, as loud as Menu 921 says. It is silent when
    /// the digital squelch mutes the call.
    DvStandbyBeep "DV Standby Beep" DV_STANDBY_BEEP_RX_NOTIFICATION
        => "645" switch default "Off";

    /// Whether D-STAR runs over the internet instead of over the air: by the
    /// radio itself (Direct Mode), or through a computer or a phone (Terminal
    /// Mode, which turns the port of Menu 986 into a modem that takes no
    /// commands). Both use band A and send the callsign of Menu 651. With one band
    /// on the display, band A has to be the control band: a radio that starts with
    /// band B alone reports Terminal Mode, but is no modem. If the TNC uses band A
    /// too (Menu 506), the radio turns it off, and it stays off afterwards. Direct
    /// Mode needs a letter in the eighth place of the callsign, the wireless LAN of
    /// Menu 710 and the gateway of Menus 660 and 661.
    DvGatewayMode "DV Gateway Mode" DV_DV_GATEWAY_MODE_DV_GATEWAY
        => "650" choice(GATEWAY_MODES) default "Off"
        needs allow_disconnect for "Terminal Mode" kept by_restore;

    /// Which of the six callsigns is sent in Direct Mode and Terminal Mode.
    DvGatewayMyCallsign "DV Gateway My Callsign" DV_MY_CALLSIGN_SELECT_DV_GATEWAY
        => "651" choice(CALLSIGN_SLOTS) default "Callsign 1";

    /// An own callsign for Direct Mode and Terminal Mode.
    DvGatewayMyCallsign1 "DV Gateway My Callsign 1"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_0_MY_CALLSIGN_DV_GATEWAY,
    DvGatewayMyCallsign2 "DV Gateway My Callsign 2"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_1_MY_CALLSIGN_DV_GATEWAY,
    DvGatewayMyCallsign3 "DV Gateway My Callsign 3"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_2_MY_CALLSIGN_DV_GATEWAY,
    DvGatewayMyCallsign4 "DV Gateway My Callsign 4"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_3_MY_CALLSIGN_DV_GATEWAY,
    DvGatewayMyCallsign5 "DV Gateway My Callsign 5"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_4_MY_CALLSIGN_DV_GATEWAY,
    DvGatewayMyCallsign6 "DV Gateway My Callsign 6"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_5_MY_CALLSIGN_DV_GATEWAY
        => "651" text(GatewayOwnCallsign, 0 ..= 8, "a callsign, which a letter other than G, I or S may follow in the eighth place") default "";

    /// The memo that follows this callsign after a slash.
    DvGatewayMyCallsign1Memo "DV Gateway My Callsign 1 Memo"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_0_MEMO_DV_GATEWAY,
    DvGatewayMyCallsign2Memo "DV Gateway My Callsign 2 Memo"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_1_MEMO_DV_GATEWAY,
    DvGatewayMyCallsign3Memo "DV Gateway My Callsign 3 Memo"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_2_MEMO_DV_GATEWAY,
    DvGatewayMyCallsign4Memo "DV Gateway My Callsign 4 Memo"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_3_MEMO_DV_GATEWAY,
    DvGatewayMyCallsign5Memo "DV Gateway My Callsign 5 Memo"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_4_MEMO_DV_GATEWAY,
    DvGatewayMyCallsign6Memo "DV Gateway My Callsign 6 Memo"
        DV_MY_CALLSIGN_DV_GATEWAY_LIST_5_MEMO_DV_GATEWAY
        => "651" text(Latin, 0 ..= 4, "at most 4 characters: ASCII, é, ü and the like") default "";

    /// The callsign of this radio as a gateway in Direct Mode: the first seven
    /// characters of the callsign of Menu 651 and a letter that differs from the
    /// one there.
    DvGatewayCallsign "DV Gateway Callsign" DV_GATEWAY_CALLSIGN
        => "660" text(GatewayCallsign, 0 ..= 8, "a callsign with a letter other than G, I or S in the eighth place") default "";

    /// The gateway repeater where the gateway callsign is registered.
    DvGatewayRepeaterServer "DV Gateway Repeater Server" DV_GATEWAY_REPEATER_SERVER
        => "661" text(Server, 0 ..= 64, "a host name or address of at most 64 characters") default "";

    /// The gateway network that Direct Mode uses. Global is right outside Japan.
    DvGatewayType "DV Gateway Type" DV_GATEWAY_TYPE
        => "662" choice(GATEWAY_TYPES) default "Global" kept by_restore;

    /// Lets replies pass a router whose ports cannot be opened. Leave it off
    /// unless Direct Mode does not work without it.
    DvGatewayUdpHolePunch "DV Gateway UDP Hole Punch" DV_UDP_HOLE_PUNCH
        => "663" switch default "Off";

    /// Where the list of reflector addresses comes from: the internet, or a file
    /// on the microSD card.
    DvGatewayReflectorHosts "DV Gateway Reflector Hosts" DV_REFLECTOR_HOSTS_UPDATE_METHOD
        => "664" choice(HOST_UPDATES) default "Auto Update";

    /// Which of the two web addresses the radio downloads its list of reflectors
    /// from when Menu 664 is Auto Update. The selected address cannot be empty.
    ReflectorHostsUrlSelect "Reflector Hosts URL Number" DV_REFLECTOR_HOSTS_SELECT
        => none choice(ADDRESS_NUMBERS) default "1";

    /// The first web address of the list of reflectors: one file with the REF, DCS,
    /// XRF and XLX reflectors.
    ReflectorHostsUrl "Reflector Hosts URL" DV_REFLECTOR_HOSTS_URL_LIST_0_URL
        => none text(Url, 0 ..= 96, "a web address of at most 96 characters")
        default "https://www.kenwood.com/jp/products/amateur/mobile/image/xlx_hostfile.txt"
        needs allow_shell_commands;

    /// The second web address of the list of reflectors, for a list of another
    /// source. The radio uses it when Reflector Hosts URL Number is 2.
    ReflectorHostsUrl2 "Reflector Hosts URL 2" (own REFLECTOR_HOSTS_URL_2)
        => none text(Url, 0 ..= 96, "a web address of at most 96 characters") default ""
        needs allow_shell_commands;

    /// Whether Terminal Mode works with a reflector or with a repeater. The
    /// repeater one always uses the USB port of the panel.
    DvGatewayTerminalMode "DV Gateway TERM Mode Select" DV_SELECT_TERMINAL_MODE
        => "670" choice(TERMINAL_MODES) default "Reflector TERM Mode" kept by_restore;

    /// Meant as the first repeater callsign of the calls in Terminal Mode. It has
    /// no effect with firmware 1.02 and 1.03, which always send DIRECT.
    DvGatewayRpt1 "DV Gateway RPT1" DV_RPT_1_DV_GATEWAY
        => "671" text(DstarCallsign, 0 ..= 8, "at most 8 letters, digits, spaces and slashes") default "DIRECT";

    /// Meant as the second repeater callsign of the calls in Terminal Mode. It has
    /// no effect with firmware 1.02 and 1.03, which always send DIRECT.
    DvGatewayRpt2 "DV Gateway RPT2" DV_RPT_2_DV_GATEWAY
        => "672" text(DstarCallsign, 0 ..= 8, "at most 8 letters, digits, spaces and slashes") default "DIRECT";

    /// What the modem of Reflector TERM Mode answers when a program asks what it
    /// is. Programs know this radio by the name TM-D750, and may refuse another.
    DvGatewayDeviceName "DV Gateway Device Name" DV_DEVICE_NAME_DV_GATEWAY
        => "673" text(Ascii, 0 ..= 16, "at most 16 ASCII characters") default "TM-D750";

    /// How long the radio listens to a distant repeater in Japan before the
    /// Repeater Monitor turns itself off. It has no effect elsewhere.
    RepeaterMonitorTimer "Repeater Monitor Timer" DV_REPEATER_MONITOR_TIMER
        => "680" choice(MONITOR_TIMES) default "10 min";

    /// Where the list of repeater addresses comes from: the internet, or a file
    /// on the microSD card.
    RepeaterMonitorHosts "Repeater Monitor Hosts" DV_REPEATER_HOSTS
        => "681" choice(HOST_UPDATES) default "Auto Update";

    /// Which of the two web addresses the radio downloads its list of repeaters
    /// from when Menu 681 is Auto Update. The selected address cannot be empty.
    RepeaterHostsUrlSelect "Repeater Hosts URL Number" DV_AUTO_UPDATE_URL_SELECT
        => none choice(ADDRESS_NUMBERS) default "1";

    /// The first web address of the list of repeaters, which the Repeater Monitor
    /// uses.
    RepeaterHostsUrl "Repeater Hosts URL" DV_AUTO_UPDATE_URL_LIST_0_URL
        => none text(Url, 0 ..= 96, "a web address of at most 96 characters")
        default "https://www.kenwood.com/jp/products/amateur/mobile/image/DPlus_Hosts.txt"
        needs allow_shell_commands;

    /// The second web address of the list of repeaters, for a list of another
    /// source. The radio uses it when Repeater Hosts URL Number is 2.
    RepeaterHostsUrl2 "Repeater Hosts URL 2" (own REPEATER_HOSTS_URL_2)
        => none text(Url, 0 ..= 96, "a web address of at most 96 characters") default ""
        needs allow_shell_commands;

    [IpNetwork]

    /// Gets the radio's address, subnet mask, gateway and DNS servers from the
    /// network. The five menus that follow count only while it is off.
    IpDhcp "DHCP" IPNET_DHCP
        => "700" switch default "On" kept by_restore;

    /// The radio's own address while DHCP is off.
    IpAddress "IP Address" IPNET_IP_ADDRESS
        => "701" address(Host) default "192.168.0.1";

    /// The mask of the radio's network while DHCP is off.
    IpSubnetMask "Subnet Mask" IPNET_SUBNET_MASK
        => "702" address(Mask) default "255.255.255.0";

    /// The address of the router while DHCP is off. 0.0.0.0 is none.
    IpDefaultGateway "Default Gateway" IPNET_DEFAULT_GATEWAY
        => "703" address(HostOrNone) default "0.0.0.0";

    /// The first name server while DHCP is off. 0.0.0.0 is none.
    IpPrimaryDns "Primary DNS Server" IPNET_PRIMARY_DNS_SERVER
        => "704" address(HostOrNone) default "0.0.0.0";

    /// The second name server while DHCP is off. 0.0.0.0 is none.
    IpSecondaryDns "Secondary DNS Server" IPNET_SECONDARY_DNS_SERVER
        => "705" address(HostOrNone) default "0.0.0.0";

    /// Turns on the wireless LAN.
    Wlan "WLAN" IPNET_WIRELESS_LAN
        => "710" switch default "Off" kept by_restore;

    [SdCard]

    /// Which microSD card slot the menus and the command SD use. Recordings always
    /// go to the card in the main unit, and screen captures to the one in the
    /// panel.
    SdCardSlot "SD Card Slot" (own SD_CARD_SLOT)
        => "850" choice(SD_CARD_SLOTS) default "Main Unit";

    [Configuration]

    /// How bright the display, the keys and the control rings are.
    LcdBrightness "LCD Brightness" RADIO_LCD_BRIGHTNESS
        => "900" level(8) default "Level 8";

    /// Raises the brightness by two levels for about 5 seconds when the radio is
    /// used or transmits. Level 8 is the brightest, so set LCD Brightness (Menu
    /// 900) to Level 6 or less.
    AutoBrightness "Auto Brightness" RADIO_AUTO_BRIGHTNESS
        => "901" switch default "Off";

    /// The text shown for a moment when the radio is turned on.
    PowerOnMessage "Power-on Message" RADIO_POWER_ON_MESSAGE
        => "902" text(Name, 0 ..= 16, "at most 16 characters: ASCII, é, ü and the like; ę, ł, š and the like count as two")
        default ("HELLO !!" "PM 1" "PM 2" "PM 3" "PM 4" "PM 5");

    /// Shows the picture stored in the radio when it is turned on, instead of
    /// the built-in one.
    CustomStartupScreen "Custom Start-up Screen" (own CUSTOM_STARTUP_SCREEN)
        => none switch default "Off";

    /// What fills the rest of the screen while only one band is shown. GPS needs
    /// the built-in GPS.
    SingleBandDisplay "Single Band Display" RADIO_SINGLE_BAND_DISPLAY
        => "903" choice(SINGLE_BAND_DISPLAYS) default "Date";

    /// The shape of the S-meter and the power meter.
    MeterType "Meter Type" RADIO_METER_TYPE
        => "904" choice(METER_TYPES) default "Type 1";

    /// The background color of the display.
    BackgroundColor "Background Color" RADIO_BACKGROUND_COLOR
        => "905" choice(BACKGROUND_COLORS) default "Black";

    /// Raises the brightness by two levels for 5 seconds when a received packet
    /// or D-STAR call is shown.
    #[doc(alias = "Information Backlight")]
    InfoBacklight "Info Backlight" RADIO_INFO_BACKLIGHT
        => "906" switch default "On";

    /// Applies the levels of Menu 912 to received audio.
    RxEqualizer "RX Equalizer" RADIO_RX_EQUALIZER
        => "910" switch default "Off";

    /// Applies the levels of Menu 911 to FM transmissions.
    TxEqualizerFm "TX Equalizer (FM, NFM)" RADIO_TX_EQUALIZER_FM_NFM
        => "910" switch default "Off";

    /// Applies the levels of Menu 911 to digital voice transmissions.
    TxEqualizerDv "TX Equalizer (DV)" RADIO_TX_EQUALIZER_DV
        => "910" switch default "Off";

    /// The level of transmitted audio around this frequency.
    TxEqualizer400Hz "TX EQ Level 0.4 kHz" RADIO_TX_EQ_LEVEL_04,
    TxEqualizer800Hz "TX EQ Level 0.8 kHz" RADIO_TX_EQ_LEVEL_08,
    TxEqualizer1600Hz "TX EQ Level 1.6 kHz" RADIO_TX_EQ_LEVEL_16,
    TxEqualizer3200Hz "TX EQ Level 3.2 kHz" RADIO_TX_EQ_LEVEL_32
        => "911" decibels(3) default "0 dB";

    /// The level of received audio around this frequency.
    RxEqualizer400Hz "RX EQ Level 0.4 kHz" RADIO_RX_EQ_LEVEL_04,
    RxEqualizer800Hz "RX EQ Level 0.8 kHz" RADIO_RX_EQ_LEVEL_08,
    RxEqualizer1600Hz "RX EQ Level 1.6 kHz" RADIO_RX_EQ_LEVEL_16,
    RxEqualizer3200Hz "RX EQ Level 3.2 kHz" RADIO_RX_EQ_LEVEL_32
        => "912" decibels(9) default "0 dB";

    /// The level of received audio around 6.4 kHz. It does nothing in DV and DR
    /// mode, whose audio ends at 4 kHz.
    RxEqualizer6400Hz "RX EQ Level 6.4 kHz" RADIO_RX_EQ_LEVEL_64
        => "912" decibels(9) default "0 dB";

    /// The level of received audio sent to a computer over USB.
    UsbAudioOutputLevel "USB Audio Output Level" RADIO_USB_AUDIO_OUT_LEVEL
        => "913" level(7) default "Level 7";

    /// Which band is heard where. With two external speakers, Mode1 puts band A
    /// on SP1 and band B on SP2. With one on SP2, band A stays on the internal
    /// speaker. Mode2 exchanges the bands.
    ExternalSpeaker "External Speaker" RADIO_EXTERNAL_SPEAKER
        => "914" choice(SPEAKER_MODES) default "Mode1";

    /// Beeps when a key is pressed. The warnings of the time-out timer and of
    /// Auto Power Off sound in any case.
    Beep "Beep" RADIO_BEEP
        => "920" switch default "On";

    /// How loud the beeps are. A higher level is louder.
    BeepVolume "Beep Volume" RADIO_BEEP_VOLUME
        => "921" level(7) default "Level 5";

    /// Reads out what the radio shows: at a press of a VOICE key (Manual), or
    /// also at each change (Auto1). Auto2 says a memory channel's name instead of
    /// its frequency. Menu 942 makes the power key a VOICE key.
    VoiceGuidance "Voice Guidance" RADIO_VOICE_ANNOUNCE
        => "922" choice(VOICE_GUIDANCES) default "Off";

    /// How loud the voice guidance is. A higher level is louder.
    VoiceGuidanceVolume "Voice Guidance Volume" RADIO_VOICE_ANNOUNCE_VOLUME
        => "923" level(7) default "Level 5";

    /// How fast the voice guidance speaks.
    VoiceGuidanceSpeed "Voice Guidance Speed" RADIO_VOICE_GUIDANCE_SPEED
        => "924" choice(GUIDANCE_SPEEDS) default "Speed 1";

    /// How the letters of a callsign are read out: as letters, as phonetic
    /// words, or as phonetic words in the suffix only.
    CallsignReadout "Callsign Readout" RADIO_CALLSIGN_READOUT
        => "925" choice(CALLSIGN_READOUTS) default "Standard";

    /// Turns on Bluetooth. Turning it off over Bluetooth ends the connection.
    Bluetooth "Bluetooth" RADIO_BLUETOOTH_ON_OFF
        => "930" switch default "Off" kept by_restore;

    /// The name under which other Bluetooth devices find the radio.
    BluetoothDeviceName "Bluetooth Device Name" RADIO_BLUETOOTH_DEVICE_NAME
        => "935" text(Ascii, 1 ..= 19, "1 to 19 ASCII characters") default "TM-D750"
        kept by_restore;

    /// Connects to the headset used last when the radio is turned on. It does
    /// not connect to a computer.
    BluetoothAutoConnect "Bluetooth Auto Connect" RADIO_BLUETOOTH_AUTO_CONNECT
        => "936" switch default "On" kept by_restore;

    /// What the PF1 key of the panel does.
    #[doc(alias = "Programmable Function")]
    Pf1Key "PF1 Key" RADIO_PF_1_PF_KEY
        => "940" choice(PANEL_KEYS) default "BAND";

    /// What the PF2 key of the panel does.
    Pf2Key "PF2 Key" RADIO_PF_2_PF_KEY
        => "941" choice(PANEL_KEYS) default "CTRL";

    /// Whether the power key also reads out what the radio shows when it is
    /// pressed.
    PowerKey "Power Key" RADIO_POWER_KEY
        => "942" choice(POWER_KEYS) default "Power Key + Voice" kept by_restore;

    /// What the PF1 key of the microphone does.
    MicPf1Key "PF1 (Mic) Key" (own MIC_PF_1)
        => "943" choice(MICROPHONE_KEYS) default "A/B";

    /// What the PF2 key of the microphone does.
    MicPf2Key "PF2 (Mic) Key" (own MIC_PF_2)
        => "944" choice(MICROPHONE_KEYS) default "MR";

    /// What the PF3 key of the microphone does.
    MicPf3Key "PF3 (Mic) Key" (own MIC_PF_3)
        => "945" choice(MICROPHONE_KEYS) default "VFO";

    /// What the PF4 key of the microphone does.
    MicPf4Key "PF4 (Mic) Key" (own MIC_PF_4)
        => "946" choice(MICROPHONE_KEYS) default "CALL";

    /// How long after a character is entered the cursor moves on by itself.
    CursorShift "Cursor Shift" RADIO_CURSOR_SHIFT
        => "947" choice(CURSOR_SHIFTS) default "Off";

    /// The three digits that another station sends in DTMF tones to control this
    /// radio. Only on the TM-D750A.
    RemoteControlCode "Secret Access Code" RADIO_REMOTE_CONTOROL_CODE
        => "948" text(Digits, 3 ..= 3, "3 digits") default "000";

    /// Transmits a confirmation when another station controls this radio by
    /// DTMF tones. Only on the TM-D750A.
    RemoteAnswerBack "Remote Answer Back" RADIO_REMOTE_ANSWER_BACK
        => "949" switch default "On" needs allow_transmit for "On" kept by_restore;

    /// The difference between local time and UTC. A new TM-D750A uses UTC-05:00.
    /// The date and the time of this menu are no settings: the command RT sets
    /// them.
    TimeZone "Time Zone" RADIO_TIME_ZONE
        => "950" time_zone;

    /// Sets the clock from the time server of Menu 952 when the radio is turned
    /// on and every 24 hours after that. It needs the wireless LAN.
    NtpAutoCorrection "NTP Auto Correction" RADIO_AUTO_CORRECTION
        => "951" switch default "Off";

    /// The time server that sets the clock. The menu of the radio shows the
    /// default when it is empty.
    NtpServer "NTP Server Address" RADIO_NTP_SERVER_ADDRESS
        => "952" text(Server, 0 ..= 50, "a host name or address of at most 50 characters") default "time.nist.gov"
        needs allow_shell_commands;

    /// Locks the radio, so that nobody changes something by accident. Menu 960 says
    /// what this locks. PTT and commands still work, but a step up or down by
    /// command only if the frequency is not locked. At the radio: hold F, which
    /// also unlocks it.
    KeyLock "Key Lock" (own KEY_LOCK)
        => none switch default "Off";

    /// Whether the key lock is for the keys of the panel. The controls, the power
    /// key and the microphone still work. At least one lock type has to stay on.
    KeyLockKeys "Keys Lock Type: Key Lock" RADIO_KEY_LOCK_TYPE_KEY_LOCK
        => "960" switch default "On";

    /// Whether the key lock is for changes of the frequency and the channel at the
    /// radio.
    KeyLockFrequency "Keys Lock Type: Frequency Lock" RADIO_KEY_LOCK_TYPE_FREQUENCY_LOCK
        => "960" switch default "On";

    /// Keeps the keypad from sending DTMF tones during a transmission.
    DtmfKeysLock "DTMF Keys Lock" RADIO_DTMF_KEYS
        => "961" switch default "Off";

    /// Locks the PF keys of the microphone.
    MicKeysLock "Mic Keys Lock" RADIO_MIC_KEYS
        => "962" switch default "Off";

    /// The units of speeds and distances. A new TM-D750A uses miles and a new
    /// TM-D750E kilometers.
    SpeedDistanceUnits "Speed, Distance Units" RADIO_SPEED_DISTANCE
        => "970" choice(SPEED_DISTANCE_UNITS);

    /// The units of altitudes and rainfall. A new TM-D750A uses feet and inches
    /// and a new TM-D750E meters and millimeters.
    AltitudeRainUnits "Altitude, Rain Units" RADIO_ALTITUDE_RAIN
        => "971" choice(ALTITUDE_RAIN_UNITS);

    /// The unit of temperatures. A new TM-D750A uses Fahrenheit and a new
    /// TM-D750E Celsius.
    TemperatureUnit "Temperature Unit" RADIO_TEMPERATURE
        => "972" choice(TEMPERATURE_UNITS);

    /// Whether positions are shown in degrees and minutes, or in degrees, minutes
    /// and seconds.
    LatitudeLongitudeFormat "Latitude, Longitude Format" RADIO_LATITUDE_LONGITUDE
        => "973" choice(LATITUDE_FORMATS) default "dd°mm.mm'";

    /// How grid squares are shown: as amateurs use them, or as search and rescue
    /// teams in the USA do, in the older (CONV) or the newer (CELL) form.
    GridSquareFormat "Grid Square Format" RADIO_GRID_SQUARE_FORMAT
        => "974" choice(GRID_FORMATS) default "Maidenhead Grid";

    /// What the radio is to a computer on USB: a serial port with audio, or a
    /// drive with the files of the microSD card. For the drive, the manual wants
    /// Windows and a card that the radio has formatted. A Mac read the files, too.
    /// As a drive the radio neither receives nor transmits nor takes commands; it
    /// ends a recording and interrupts a track log. To go back, turn the radio off,
    /// unplug the USB cables, turn it on and select COM+AF In/Out in Menu 980.
    UsbFunction "USB Function" RADIO_USB_FUNCTION
        => "980" choice(USB_FUNCTIONS) default "COM+AF In/Out"
        needs allow_disconnect for "Mass Storage" kept by_restore;

    /// What the main unit carries as a sound device of the computer: what both
    /// bands receive (AF), or the sound from and to the external data band of Menu
    /// 987 (Ext. Data). The USB port of the panel has no sound.
    UsbAudioInOut "USB Audio In/Out" RADIO_USB_AUDIO_IN_OUT
        => "981" choice(USB_AUDIO_MODES) default "Off" kept by_restore;

    /// The port on which GPS sentences go to a computer. While DV Gateway Mode is
    /// on, none are sent on the port of Menu 986.
    GpsOutputInterface "PC Output: GPS" RADIO_PC_OUTPUT_INTERFACE_GPS
        => "982" choice(INTERFACES) default "USB (Main Unit)" kept by_restore;

    /// The port on which APRS packets and waypoints go to a computer.
    AprsOutputInterface "PC Output: APRS" RADIO_PC_OUTPUT_INTERFACE_APRS
        => "983" choice(INTERFACES) default "USB (Main Unit)" kept by_restore;

    /// The port that a computer uses in KISS mode. While the mode is on, that port
    /// carries packets and takes no commands.
    KissInterface "KISS Interface" RADIO_KISS_MODE_INTERFACE
        => "984" choice(INTERFACES) default "USB (Main Unit)" kept by_restore;

    /// The port that a computer uses for data in DV and DR mode. Received data
    /// goes there as Menu 618 says. While DV Data Mode is on, the radio transmits
    /// what a computer writes there, commands too.
    DvInterface "DV/DR Interface" RADIO_DIGITAL_MODE_INTERFACE
        => "985" choice(INTERFACES) default "USB (Main Unit)" kept by_restore;

    /// The port that a computer or a phone uses in Terminal Mode. While the mode
    /// is on, that port is a modem and takes no commands.
    DvGatewayInterface "DV Gateway Interface" RADIO_DV_GATEWAY_INTERFACE
        => "986" choice(INTERFACES) default "USB (Panel)" kept by_restore;

    /// The band that a device on the DATA connector receives and sends on.
    ExternalDataBand "External Data Band" RADIO_EXTERNAL_DATA_BAND
        => "987" choice(BANDS) default "B Band" kept by_restore;

    /// The packet speed of a device on the DATA connector.
    ExternalDataSpeed "External Data Speed" RADIO_EXTERNAL_DATA_SPEED
        => "988" choice(DATA_SPEEDS) default "1200 bps" kept by_restore;

    /// What activates the SQLC pin of the DATA connector. Busy ignores CTCSS and
    /// DCS, SQL waits for a match.
    SqlcOutputSource "SQLC Output Source" RADIO_SQC_OUTPUT_SOURCE
        => "989" choice(SQUELCH_SOURCES) default "Busy or TX";

    /// The level of the SQLC pin of the DATA connector while it is active.
    SqlcOutputLogic "SQLC Output Logic" RADIO_SQC_OUTPUT_LOGIC
        => none choice(HIGH_LOW) default "High";

    /// The level of received audio at the DATA connector.
    AfOutputLevel "AF Output Level" RADIO_PR_1_PIN_OUTPUT_LEVEL
        => none number(1 ..= 9) default "9";

    /// How strongly audio at the DATA connector modulates the transmitter.
    DataInputSensitivity "Data Input Sensitivity" RADIO_PKD_PIN_INPUT_SENSITIVITY
        => none number(1 ..= 7) default "6";

    /// The language of the radio's menus.
    Language "Language" RADIO_LANGUAGE
        => "990" choice(LANGUAGES) default "English";

    /// Turns the radio off after this time without use, except during a scan. A
    /// tone warns one minute before.
    AutoPowerOff "Auto Power Off" RADIO_AUTO_POWER_OFF
        => "991" choice(AUTO_OFF_TIMES) default "Off" kept by_restore;
}
