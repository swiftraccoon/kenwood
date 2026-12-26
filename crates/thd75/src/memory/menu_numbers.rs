//! The menus of the radio, and the settings that each of them holds.

use std::fmt;
use std::str::FromStr;

use super::{MCP_D75_MENU_FIELDS, MenuField};
use crate::error::ValidationError;

/// The menus in the order of the radio, each with the names of its settings.
///
/// A name that ends in `*` stands for all settings whose names begin so.
static MENUS: &[(&str, &[&str])] = &[
    ("101", &["radio.BeatShift"]),
    ("102", &["radio.DetectOutput"]),
    ("104", &["radio.BarAntenna"]),
    ("105", &["radio.WxAlert"]),
    ("110", &["radio.TxInhibit"]),
    ("111", &["radio.TimeOutTimer"]),
    ("112", &["radio.MicSensitivity"]),
    ("120", &["radio.SsbHighCut"]),
    ("121", &["radio.CwWidth"]),
    ("122", &["radio.AmHighCut"]),
    ("130", &["radio.ScanResumeAnalog"]),
    ("131", &["radio.ScanResumeDigital"]),
    ("132", &["radio.TimeRestart"]),
    ("133", &["radio.CarrierRestart"]),
    ("134", &["radio.PriorityScan"]),
    ("135", &["radio.ScanAutoBacklight"]),
    ("136", &["radio.AutoWeatherScan"]),
    ("141", &["radio.AutoOffset"]),
    ("142", &["radio.CallKey"]),
    ("143", &["radio.TxHold1750Hz"]),
    ("150", &["radio.Vox"]),
    ("151", &["radio.VoxGain"]),
    ("152", &["radio.VoxDelay"]),
    ("153", &["radio.VoxTxOnBusy"]),
    ("160", &["radio.DtmfSpeed"]),
    ("161", &["radio.DtmfPauseTime"]),
    ("162", &["radio.DtmfTxHold"]),
    ("170", &["radio.CwPitchFreq"]),
    ("171", &["radio.CwReverse"]),
    ("180", &["radio.QsoLog"]),
    ("181", &["radio.LedControl_*"]),
    ("202", &["radio.RecallMethod"]),
    ("203", &["radio.GroupLink*"]),
    ("302", &["radio.RecordingBand"]),
    ("311", &["radio.TxMonitor"]),
    ("400", &["gps.BuiltInGps"]),
    ("401", &["gps.MyPositionSelect", "gps.MyPositionList*"]),
    ("402", &["gps.PositionAmbiguity"]),
    ("403", &["gps.OperatingMode"]),
    ("404", &["gps.BatterySaver"]),
    ("405", &["gps.PcOutput"]),
    ("406", &["gps.Sentence_*"]),
    ("410", &["gps.TrackLog"]),
    ("412", &["gps.RecodeMethod"]),
    ("413", &["gps.Interval"]),
    ("414", &["gps.Distance"]),
    ("500", &["aprs.MyCallsign"]),
    ("501", &["aprs.IconTableOverlay", "aprs.IconSymbol"]),
    ("502", &["aprs.PositionComment"]),
    ("503", &["aprs.StatusTextSelect", "aprs.StatusTextList*"]),
    ("504", &["aprs.PacketPath*"]),
    ("505", &["aprs.TncDataSpeed"]),
    ("506", &["aprs.TncDataBand"]),
    ("507", &["aprs.TncDcdSense"]),
    ("508", &["aprs.TncTxDelay"]),
    ("509", &["aprs.Frequency", "aprs.Ptt", "aprs.AprsKey"]),
    ("510", &["aprs.BeaconTxMethod"]),
    ("511", &["aprs.BeaconTxInterval"]),
    ("512", &["aprs.BeaconTxDecay"]),
    ("513", &["aprs.BeaconTxProportion"]),
    ("514", &["aprs.BeaconSpeedOff"]),
    ("515", &["aprs.BeaconAltitudeOff"]),
    ("516", &["aprs.ObjectUsedNo", "aprs.ObjectList*"]),
    ("520", &["aprs.QsyInStatus"]),
    ("521", &["aprs.QsyToneNarrow"]),
    ("522", &["aprs.QsyShiftOffset"]),
    ("523", &["aprs.QsyLimit"]),
    ("530", &["aprs.LowSpeedSpeed", "aprs.HiSpeedSpeed"]),
    ("531", &["aprs.SlowRateTime"]),
    ("532", &["aprs.FastRateTime"]),
    ("533", &["aprs.TurnAngleDeg"]),
    ("534", &["aprs.TurnSlopeDegSpeed"]),
    ("535", &["aprs.TurnTimeTime"]),
    ("540", &["aprs.WaypointFormat"]),
    ("541", &["aprs.WaypointLength"]),
    ("542", &["aprs.WaypointOutput"]),
    ("550", &["aprs.FilterPositionLimit"]),
    ("551", &["aprs.FilterType_*"]),
    ("560", &["aprs.UserPhraseList*"]),
    ("561", &["aprs.AutoReplyOnOff"]),
    ("562", &["aprs.AutoReplyTargetCall"]),
    ("563", &["aprs.AutoReplyDelayTime"]),
    ("564", &["aprs.AutoReplyMessage"]),
    ("570", &["aprs.RxBeepType"]),
    ("571", &["aprs.TxBeepOnOff"]),
    ("572", &["aprs.SpecialCall"]),
    ("573", &["aprs.InterruptDisplayArea"]),
    ("574", &["aprs.InterruptDisplayTime"]),
    ("575", &["aprs.AprsVoice"]),
    ("580", &["aprs.DigipeatMyCallsign"]),
    ("581", &["aprs.UIcheck"]),
    ("582", &["aprs.UIdigipeat"]),
    ("583", &["aprs.UIdigiAliases"]),
    ("584", &["aprs.UIflood"]),
    ("585", &["aprs.UIfloodAliases"]),
    ("586", &["aprs.UIfloodSubstitution"]),
    ("587", &["aprs.UItrace"]),
    ("588", &["aprs.UItraceAliases"]),
    ("590", &["aprs.PcOutput"]),
    ("591", &["aprs.NetworkType", "aprs.AltnetAddress"]),
    ("592", &["aprs.VoiceAlertOnOff"]),
    ("593", &["aprs.VoiceAlertToneNo"]),
    ("594", &["aprs.MessageGroup"]),
    ("595", &["aprs.BulletinGroup"]),
    ("611", &["dv.MyDvMessageSelect", "dv.MyDvMessageList*"]),
    ("612", &["dv.DirectReplyTxRx"]),
    ("613", &["dv.AutoReplyTimingTxRx"]),
    ("614", &["dv.DataTxEndTimingTxRx"]),
    ("615", &["dv.EmrVolumeLevelTxRx"]),
    ("616", &["dv.RxAfcTxRx"]),
    ("617", &["dv.FmAutoDetOnDvTxRx"]),
    ("618", &["dv.DataFrameOutputTxRx"]),
    ("630", &["dv.GpsInfoInFrameGpsDataTx"]),
    ("631", &["dv.SentenceGpsDataTx_*"]),
    ("632", &["dv.AutoTxGpsDataTx"]),
    ("640", &["dv.DisplayMethodRxNotification"]),
    ("641", &["dv.SingleDisplaySizeRxNotification"]),
    ("642", &["dv.DualDisplaySizeRxNotification"]),
    ("643", &["dv.DisplayHoldTimeRxNotification"]),
    ("644", &["dv.CallsignAnnounceRxNotification"]),
    ("645", &["dv.StandbyBeepRxNotification"]),
    ("650", &["dv.DvGatewayModeDvGateway"]),
    (
        "651",
        &[
            "dv.MyCallsignSelectDvGateway",
            "dv.MyCallsignDvGatewayList*",
        ],
    ),
    ("652", &["dv.RPT1DvGateway"]),
    ("653", &["dv.RPT2DvGateway"]),
    ("654", &["dv.DeviceNameDvGateway"]),
    ("700", &["radio.FmRadioMode"]),
    ("701", &["radio.AutoMuteRetTime"]),
    ("900", &["radio.BacklightControl"]),
    ("901", &["radio.BacklightTimer"]),
    ("902", &["radio.LcdBrightness"]),
    ("903", &["radio.PowerOnMessage"]),
    ("904", &["radio.SingleBandDisplay"]),
    ("905", &["radio.MeterType"]),
    ("906", &["radio.BackgroundColor"]),
    ("907", &["radio.InfoBacklight"]),
    ("910", &["radio.Balance"]),
    ("911", &["radio.RxEqualizer", "radio.TxEqualizer*"]),
    ("912", &["radio.TxEqLevel*"]),
    ("913", &["radio.RxEqLevel*"]),
    ("914", &["radio.Beep"]),
    ("915", &["radio.BeepVolume"]),
    ("916", &["radio.VoiceAnnounce"]),
    ("917", &["radio.VoiceAnnounceVolume"]),
    ("918", &["radio.VoiceGuidanceSpeed"]),
    ("919", &["radio.CallsignReadout"]),
    ("91A", &["radio.UsbAudioOutLevel"]),
    ("920", &["radio.BatterySaver"]),
    ("921", &["radio.AutoPowerOff"]),
    ("923", &["radio.Charging"]),
    ("930", &["radio.BluetoothOnOff"]),
    ("935", &["radio.BluetoothDeviceName"]),
    ("936", &["radio.BluetoothAutoConnect"]),
    ("940", &["radio.Pf1PfKey"]),
    ("941", &["radio.Pf2PfKey"]),
    ("942", &["radio.Pf1Mic"]),
    ("943", &["radio.Pf2Mic"]),
    ("944", &["radio.Pf3Mic"]),
    ("945", &["radio.CursorShift"]),
    ("946", &["radio.RemoteContorolCode"]),
    ("950", &["radio.TimeZone"]),
    ("960", &["radio.KeyLockType*"]),
    ("961", &["radio.DtmfKeys"]),
    ("962", &["radio.MicKeys"]),
    ("963", &["radio.VolumeLockOnOff"]),
    ("970", &["radio.SpeedDistance"]),
    ("971", &["radio.AltitudeRain"]),
    ("972", &["radio.Temperature"]),
    ("973", &["radio.LatitudeLongitude"]),
    ("974", &["radio.GridSquareFormat"]),
    ("980", &["radio.UsbFunction"]),
    ("981", &["radio.PcOutputInterfaceGps"]),
    ("982", &["radio.PcOutputInterfaceAprs"]),
    ("983", &["radio.KissModeInterface"]),
    ("984", &["radio.DigitalModeInterface"]),
    ("985", &["radio.DvGatewayInterface"]),
    ("990", &["radio.Language"]),
];

/// Whether a name in [`MENUS`] stands for this setting.
fn stands_for(name: &str, setting: &str) -> bool {
    name.strip_suffix('*')
        .map_or(name == setting, |begin| setting.starts_with(begin))
}

/// The number of a menu on the radio, such as `506` or `91A`.
///
/// Only a menu that holds one of the
/// [settings](crate::memory::MCP_D75_MENU_FIELDS) has a value. A menu that
/// shows a list or starts something, such as 200 or 820, has none. The order is
/// that of the radio: 919, 91A, 920.
///
/// ```
/// use kenwood_thd75::memory::{MenuNumber, menu_field};
///
/// // Where does the radio show this setting?
/// let band = menu_field("aprs.TncDataBand").ok_or("no such setting")?;
/// let menu = band.menu_number().ok_or("in no menu")?;
/// assert_eq!(format!("Menu {menu}"), "Menu 506");
///
/// // Which settings does Menu 530 hold?
/// let menu: MenuNumber = "530".parse()?;
/// let names: Vec<_> = menu.fields().map(|field| field.descriptor.name).collect();
/// assert_eq!(names, ["aprs.LowSpeedSpeed", "aprs.HiSpeedSpeed"]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MenuNumber(&'static str);

impl MenuNumber {
    /// The number as the radio shows it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.0
    }

    /// The settings that the menu holds, at least one.
    pub fn fields(self) -> impl Iterator<Item = &'static MenuField> {
        MCP_D75_MENU_FIELDS
            .iter()
            .filter(move |field| field.menu_number() == Some(self))
    }
}

impl fmt::Display for MenuNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.0)
    }
}

impl FromStr for MenuNumber {
    type Err = ValidationError;

    /// Reads a number without spaces. The case of its letter does not matter.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidTextValue`] if no menu with this number holds a
    /// setting.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        MENUS
            .iter()
            .find(|(number, _names)| number.eq_ignore_ascii_case(text))
            .map(|(number, _names)| Self(number))
            .ok_or_else(|| ValidationError::InvalidTextValue {
                name: "menu number",
                value: text.to_owned(),
                detail: "must be a menu that holds a setting, such as 506",
                reason: "no setting is there".to_owned(),
            })
    }
}

impl MenuField {
    /// The menu in which the radio shows the setting.
    ///
    /// These settings are in no menu, and give `None`:
    ///
    /// | Setting | Where a user changes it |
    /// | --- | --- |
    /// | `dv.AutoReply` | Digital Function Menu: \[F\], then \[MODE\] in DV or DR mode |
    /// | `aprs.CursorControl` | \[MODE\] in the list of APRS stations |
    /// | `radio.PoweronBitmap` | Kenwood's program MCP-D75 |
    /// | `radio.EarphoneAntenna`, `aprs.BeaconType`, `aprs.IconNavitra` and all `aprs.Navitra…` | unknown |
    #[must_use]
    pub fn menu_number(&self) -> Option<MenuNumber> {
        MENUS
            .iter()
            .find(|(_number, names)| {
                names
                    .iter()
                    .any(|name| stands_for(name, self.descriptor.name))
            })
            .map(|(number, _names)| MenuNumber(number))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::menu_field;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn settings_named(name: &str) -> impl Iterator<Item = &'static str> {
        MCP_D75_MENU_FIELDS
            .iter()
            .map(|field| field.descriptor.name)
            .filter(move |setting| stands_for(name, setting))
    }

    #[test]
    fn every_name_in_the_table_is_a_setting() {
        for (number, names) in MENUS {
            assert!(!names.is_empty(), "Menu {number} holds no setting");
            for name in *names {
                let settings = settings_named(name).count();
                if name.ends_with('*') {
                    assert!(settings > 1, "Menu {number}: {name} means {settings}");
                } else {
                    assert_eq!(settings, 1, "Menu {number}: {name}");
                }
            }
        }
    }

    #[test]
    fn a_number_stands_once_and_in_the_order_of_the_radio() {
        assert!(
            MENUS.is_sorted_by(|(menu, _names), (next, _next_names)| menu < next),
            "91A follows 919"
        );
        for (number, _names) in MENUS {
            assert!(
                matches!(
                    number.as_bytes(),
                    [b'1'..=b'9', b'0'..=b'9', b'0'..=b'9' | b'A']
                ),
                "{number}"
            );
        }
    }

    #[test]
    fn no_setting_stands_twice() {
        for field in MCP_D75_MENU_FIELDS {
            let setting = field.descriptor.name;
            let places: Vec<_> = MENUS
                .iter()
                .flat_map(|(number, names)| names.iter().map(move |name| (number, name)))
                .filter(|(_number, name)| stands_for(name, setting))
                .collect();
            assert!(places.len() <= 1, "{setting} is in {places:?}");
        }
    }

    #[test]
    fn only_these_settings_are_in_no_menu() {
        let without: Vec<_> = MCP_D75_MENU_FIELDS
            .iter()
            .filter(|field| field.menu_number().is_none())
            .map(|field| field.descriptor.name)
            .collect();
        assert_eq!(
            without,
            [
                "radio.PoweronBitmap",
                "radio.EarphoneAntenna",
                "aprs.CursorControl",
                "aprs.NavitraGroupModeOnOff",
                "aprs.NavitraGroupCode",
                "aprs.IconNavitra",
                "aprs.NavitraMessageSelect",
                "aprs.BeaconType",
                "aprs.NavitraMessageList[0].NavitraMessage",
                "aprs.NavitraMessageList[1].NavitraMessage",
                "aprs.NavitraMessageList[2].NavitraMessage",
                "aprs.NavitraMessageList[3].NavitraMessage",
                "aprs.NavitraMessageList[4].NavitraMessage",
                "dv.AutoReply",
            ],
            "the text of `MenuField::menu_number` lists them"
        );
    }

    #[test]
    fn a_menu_gives_its_settings_and_a_setting_its_menu() -> TestResult {
        for (number, _names) in MENUS {
            let menu: MenuNumber = number.parse()?;
            assert_eq!(menu.as_str(), *number, "read from text");
            assert_eq!(menu.to_string(), *number, "written as text");
            assert!(menu.fields().next().is_some(), "Menu {menu} is empty");
            for field in menu.fields() {
                assert_eq!(field.menu_number(), Some(menu), "{}", field.descriptor.name);
            }
        }
        let in_menus: usize = MENUS
            .iter()
            .filter_map(|(number, _names)| number.parse().ok())
            .map(|menu: MenuNumber| menu.fields().count())
            .sum();
        assert_eq!(in_menus, 386, "of {} settings", MCP_D75_MENU_FIELDS.len());
        Ok(())
    }

    #[test]
    fn settings_that_the_programs_name_have_their_number() -> TestResult {
        for (name, number) in [
            ("gps.PcOutput", "405"),
            ("gps.MyPositionList[4].Name", "401"),
            ("aprs.MyCallsign", "500"),
            ("aprs.PacketPathOthers3", "504"),
            ("aprs.TncDataBand", "506"),
            ("aprs.PcOutput", "590"),
            ("dv.DvGatewayModeDvGateway", "650"),
            ("dv.MyCallsignDvGatewayList[5].MemoDvGateway", "651"),
            ("radio.GroupLink29", "203"),
            ("radio.UsbAudioOutLevel", "91A"),
            ("radio.UsbFunction", "980"),
            ("radio.KissModeInterface", "983"),
            ("radio.DvGatewayInterface", "985"),
        ] {
            let field = menu_field(name).ok_or(name)?;
            assert_eq!(
                field.menu_number().map(MenuNumber::as_str),
                Some(number),
                "{name}"
            );
        }
        Ok(())
    }

    #[test]
    fn only_the_number_of_a_menu_with_a_setting_is_read() -> TestResult {
        let menu: MenuNumber = "91a".parse()?;
        assert_eq!(menu.as_str(), "91A", "a small letter");
        // 200 shows the channels, 312 selects a recording, 999 resets the radio.
        for text in ["", "5", "50", " 506", "0506", "506x", "200", "312", "999"] {
            let result = text.parse::<MenuNumber>();
            assert!(
                matches!(result, Err(ValidationError::InvalidTextValue { .. })),
                "{text:?} gives {result:?}"
            );
        }
        Ok(())
    }
}
