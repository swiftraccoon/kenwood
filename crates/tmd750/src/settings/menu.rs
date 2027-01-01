//! The radio's menu: every number, its title and how to reach it.

use std::fmt;
use std::str::FromStr;

use super::Setting;
use crate::error::debug_is_message;

/// A page of the radio's top menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Section {
    /// Menus 100 to 170: receiving, transmitting, scanning, VOX and DTMF.
    TxRx,
    /// Menus 200 to 240: memory channels, lists and profiles.
    Memory,
    /// Menus 300 to 313: recordings and voice messages.
    AudioFile,
    /// Menus 400 to 422: the GPS receiver, track log and GPS port.
    Gps,
    /// Menus 500 to 595: APRS and NAVITRA.
    Aprs,
    /// Menus 600 to 681: D-STAR, DV Gateway and repeater monitor.
    Digital,
    /// Menus 700 to 711: addresses and wireless LAN.
    IpNetwork,
    /// Menus 800 to 850: the microSD cards.
    SdCard,
    /// Menus 900 to 999: display, sound, keys, units, interfaces and system.
    Configuration,
}

impl Section {
    /// Every section, in menu order.
    pub const ALL: [Self; 9] = [
        Self::TxRx,
        Self::Memory,
        Self::AudioFile,
        Self::Gps,
        Self::Aprs,
        Self::Digital,
        Self::IpNetwork,
        Self::SdCard,
        Self::Configuration,
    ];
}

impl fmt::Display for Section {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(match self {
            Self::TxRx => "TX/RX",
            Self::Memory => "Memory",
            Self::AudioFile => "Audio File",
            Self::Gps => "GPS",
            Self::Aprs => "APRS",
            Self::Digital => "Digital",
            Self::IpNetwork => "IP Network",
            Self::SdCard => "SD Card",
            Self::Configuration => "Configuration",
        })
    }
}

/// How this library reaches a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MenuAccess {
    /// Through one or more [`Setting`]s: [`Menu::settings`] lists them.
    Settings,
    /// Through one or more [`Setting`]s, and for the rest of the menu through
    /// this item of the library, named by its path in the crate.
    SettingsAndLibrary(&'static str),
    /// Through this item of the library, named by its path in the crate. Two of
    /// them have ` or ` in between.
    Library(&'static str),
    /// Only at the radio itself.
    RadioOnly,
}

struct Entry {
    number: &'static str,
    title: &'static str,
    section: Section,
    group: &'static str,
    access: MenuAccess,
}

macro_rules! access {
    () => {
        MenuAccess::Settings
    };
    (radio) => {
        MenuAccess::RadioOnly
    };
    ((settings and $item:literal)) => {
        MenuAccess::SettingsAndLibrary($item)
    };
    (($item:literal or $other:literal)) => {
        MenuAccess::Library(concat!($item, " or ", $other))
    };
    ($item:literal) => {
        MenuAccess::Library($item)
    };
}

macro_rules! access_text {
    () => {
        "[`Setting`]"
    };
    (radio) => {
        "at the radio"
    };
    ((settings and $item:literal)) => {
        concat!("[`Setting`] and ", access_text!($item))
    };
    (($item:literal or $other:literal)) => {
        concat!(access_text!($item), " or ", access_text!($other))
    };
    ($item:literal) => {
        concat!("[`", $item, "`](crate::", $item, ")")
    };
}

/// Define [`Menu`] from the radio's menu, one line for each number.
macro_rules! menus {
    ($($section:ident $group:literal {
        $($number:literal $title:literal $(=> $access:tt)?;)+
    })+) => {
        /// One number of the radio's menu.
        ///
        /// [`Menu::new`] accepts only numbers the radio has:
        ///
        /// ```
        /// use kenwood_tmd750::settings::Menu;
        ///
        /// let menu = Menu::new("921")?;
        /// assert_eq!(menu.title(), "Beep Volume");
        /// assert!(Menu::new("998").is_err());
        /// # Ok::<(), Box<dyn std::error::Error>>(())
        /// ```
        ///
        /// # Every menu
        ///
        /// | Menu | Title | Reached through |
        /// |---|---|---|
        $($(#[doc = concat!(
            "| ", $number, " | ", $title, " | ", access_text!($($access)?), " |"
        )])+)+
        #[derive(Clone, Copy)]
        pub struct Menu(&'static Entry);

        impl Menu {
            /// Every menu, in the radio's order.
            pub const ALL: &'static [Self] = &[$($(Self(&Entry {
                number: $number,
                title: $title,
                section: Section::$section,
                group: $group,
                access: access!($($access)?),
            }),)+)+];
        }
    };
}

menus! {
    TxRx "RX" {
        "100" "Programmable VFO" => "memory::vfo::VfoLimits";
        "101" "Beat Shift";
        "102" "FM Narrow" => "Radio::set_operating_mode";
        "103" "S-Meter Squelch";
        "104" "SM SQL Hangup Time";
        "105" "Mute Hangup Time";
        "106" "MONITOR Type";
        "107" "WX Alert";
    }
    TxRx "TX" {
        "110" "TX Inhibit";
        "111" "Time-out Timer";
        "112" "Mic. Sensitivity";
        "113" "TX Notification";
    }
    TxRx "RX Filter" {
        "120" "AM High Cut";
    }
    TxRx "Scan" {
        "130" "Resume";
        "131" "Resume (Digital)";
        "132" "Time Restart";
        "133" "Carrier Restart";
        "134" "Priority Scan";
        "135" "Scan Auto Backlight";
        "136" "Visual Scan";
        "137" "Auto Weather Scan";
    }
    TxRx "Repeater" {
        "140" "Offset Frequency" => "Radio::set_transmit";
        "141" "Auto Offset";
        "142" "1750Hz TX Hold";
        "143" "Repeater Mode";
        "144" "Repeater TX Hold";
        "145" "Repeater ID";
        "146" "Repeater ID TX";
    }
    TxRx "VOX" {
        "150" "VOX";
        "151" "Gain";
        "152" "Delay";
        "153" "TX on Busy";
    }
    TxRx "DTMF" {
        "160" "Encode Speed";
        "161" "Pause Time";
        "162" "TX Hold";
        "163" "DTMF Memory" => "memory::dtmf::DtmfMemories";
        "164" "EchoLink Memory" => "memory::dtmf::DtmfMemories";
    }
    TxRx "Others" {
        "170" "QSO Log";
    }
    Memory "Memory Channel" {
        "200" "View List" => "memory::Channels";
        "201" "Group Name" => "memory::Channels";
        "202" "Recall Method";
        "203" "Group Link";
        "204" "CALL Ch List" => "memory::Channels";
    }
    Memory "Repeater List" {
        "210" "View List" => "memory::repeater_list::RepeaterList";
    }
    Memory "Callsign List" {
        "220" "View List" => "memory::callsign_list::CallsignList";
    }
    Memory "Hotspot List" {
        "230" "View List" => "memory::repeater_list::RepeaterList";
    }
    Memory "PM" {
        "240" "Auto PM Store";
    }
    AudioFile "Recording File" {
        "300" "View List" => radio;
        "301" "Recording" => radio;
        "302" "Recording Band";
        "303" "Recording File Storage";
    }
    AudioFile "Voice Message" {
        "310" "View List" => "memory::voice_message::VoiceMessages";
        "311" "TX Monitor";
        "312" "Digital Auto Reply";
        "313" "Repeater ID Voice";
    }
    Gps "Basic Settings" {
        "400" "Built-in GPS";
        "401" "My Position";
        "402" "Position Ambiguity";
        "403" "PC Output";
        "404" "SAT Info. Output";
        "405" "Sentence";
        "406" "SBAS";
    }
    Gps "Track Log" {
        "410" "Track Log";
        "411" "Clear Track Log" => radio;
        "412" "Record Method";
        "413" "Interval";
        "414" "Distance";
    }
    Gps "GPS Port" {
        "420" "Baud Rate";
        "421" "Input";
        "422" "Output";
    }
    Aprs "Basic Settings" {
        "500" "My Callsign";
        "501" "Icon";
        "502" "Position Comment";
        "503" "Status Text";
        "504" "Packet Path";
        "505" "Data Speed";
        "506" "Data Band";
        "507" "Auto Ch Setting";
        "508" "DCD Sense";
        "509" "TX Delay";
        "50A" "APRS Lock";
    }
    Aprs "Beacon TX Control" {
        "510" "Method";
        "511" "Initial Interval";
        "512" "Decay Algorithm";
        "513" "Prop. Pathing";
        "514" "Speed";
        "515" "Altitude";
        "516" "Object";
        "517" "WX TX";
        "518" "WX TX Interval";
    }
    Aprs "QSY Information" {
        "520" "QSY Info. in Status";
        "521" "Tone/Narrow";
        "522" "Shift/Offset";
        "523" "QSY Limit Distance";
    }
    Aprs "SmartBeaconing" {
        "530" "Low/High Speed";
        "531" "Slow Rate";
        "532" "Fast Rate";
        "533" "Turn Angle";
        "534" "Turn Slope";
        "535" "Turn Time";
    }
    Aprs "Waypoint" {
        "540" "Format";
        "541" "Length";
        "542" "Output";
    }
    Aprs "Packet Filter" {
        "550" "Position Limit";
        "551" "Filter Type";
    }
    Aprs "Message" {
        "560" "User Phrases";
        "561" "Auto Reply";
        "562" "Reply To";
        "563" "Reply Delay Time";
        "564" "Reply Message Text";
    }
    Aprs "Notification" {
        "570" "RX Beep";
        "571" "TX Beep";
        "572" "Special Call";
        "573" "Display Area";
        "574" "Interrupt Time";
        "575" "APRS Voice";
    }
    Aprs "Digipeat" {
        "580" "Digipeat (My Call)";
        "581" "UIcheck";
        "582" "UIdigipeat";
        "583" "UIdigi Aliases";
        "584" "UIflood";
        "585" "UIflood Alias";
        "586" "UIfloodSubstitution";
        "587" "UItrace";
        "588" "UItrace Alias";
    }
    Aprs "Others" {
        "590" "PC Output";
        "591" "Network";
        "592" "Voice Alert";
        "593" "VA Frequency";
        "594" "Message Group Code";
        "595" "Bulletin Group Code";
    }
    Digital "RX History" {
        "600" "View History" => "memory::rx_history::RxHistory";
    }
    Digital "TX/RX" {
        "610" "My Callsign";
        "611" "TX Message";
        "612" "Direct Reply";
        "613" "Auto Reply Timing";
        "614" "Data TX End Timing";
        "615" "EMR Volume Level";
        "616" "RX AFC";
        "617" "FM Auto Det. on DV";
        "618" "Data Frame Output";
        "619" "Break Call" => radio;
        "61A" "Auto Reply";
    }
    Digital "Digital Squelch" {
        "620" "Select Type" => ("Radio::set_channel_record" or "memory::dr::DrSquelch");
        "621" "Digital Code" => ("Radio::set_channel_record" or "memory::dr::DrSquelch");
    }
    Digital "GPS Data TX" {
        "630" "GPS Info. in Frame";
        "631" "Sentence";
        "632" "Auto TX";
    }
    Digital "RX Notification" {
        "640" "Display Method";
        "641" "Single Display Size";
        "642" "Dual Display Size";
        "643" "Display Hold Time";
        "644" "Callsign Announce";
        "645" "Standby Beep";
    }
    Digital "DV Gateway" {
        "650" "DV Gateway Mode"
            => (settings and "memory::gateway_destination::GatewayDestinations");
        "651" "My Callsign";
    }
    Digital "Direct Mode" {
        "660" "Gateway Callsign";
        "661" "Gateway RPT Server";
        "662" "Gateway Type";
        "663" "UDP Hole Punch";
        "664" "Reflector Hosts";
    }
    Digital "TERM Mode" {
        "670" "TERM Mode Select"
            => (settings and "memory::gateway_destination::GatewayDestinations");
        "671" "RPT1";
        "672" "RPT2";
        "673" "Device Information";
    }
    Digital "Repeater Monitor" {
        "680" "Repeater Moni Timer";
        "681" "Repeater Hosts";
    }
    IpNetwork "Basic Settings" {
        "700" "DHCP";
        "701" "IP Address";
        "702" "Subnet Mask";
        "703" "Default Gateway";
        "704" "Primary DNS Server";
        "705" "Secondary DNS SVR";
        "706" "MAC Address" => radio;
    }
    IpNetwork "WLAN" {
        "710" "WLAN";
        "711" "Access Point List" => "memory::AccessPointList";
    }
    SdCard "Export" {
        "800" "Config Data" => "TmD750::back_up_for_card";
        "801" "Config Data + V.Msg" => radio;
        "802" "Repeater List Only" => "memory::repeater_list::RepeaterList::to_repeater_list";
        "803" "Callsign List Only" => "memory::callsign_list::CallsignList::to_card";
        "804" "Hotspot List Only" => "memory::repeater_list::RepeaterList::to_hotspot_list";
    }
    SdCard "Import" {
        "810" "Config Data" => "TmD750::restore";
        "811" "Config Data + V.Msg" => radio;
        "812" "Repeater List Only" => "memory::Configuration::import_repeaters";
        "813" "Callsign List Only" => "memory::Configuration::import_callsigns";
        "814" "Hotspot List Only" => "memory::Configuration::import_hotspots";
    }
    SdCard "Unmount" {
        "820" "Main Unit" => radio;
        "821" "Operation Panel" => radio;
    }
    SdCard "Format" {
        "830" "Main Unit" => radio;
        "831" "Operation Panel" => radio;
    }
    SdCard "Memory Size" {
        "840" "Main Unit" => radio;
        "841" "Operation Panel" => radio;
    }
    SdCard "Configuration" {
        "850" "SD Card Slot";
    }
    Configuration "Display" {
        "900" "LCD Brightness";
        "901" "Auto Brightness";
        "902" "Power-on Message";
        "903" "Single Band Display";
        "904" "Meter Type";
        "905" "Background Color";
        "906" "Info. Backlight";
    }
    Configuration "Audio" {
        "910" "TX/RX EQ";
        "911" "TX EQ Level";
        "912" "RX EQ Level";
        "913" "USB Audio Out. Lvl.";
        "914" "External Speaker";
    }
    Configuration "Accessibility" {
        "920" "Beep";
        "921" "Beep Volume";
        "922" "Voice Guidance";
        "923" "Voice Guidance Vol.";
        "924" "VoiceGuidanceSpeed";
        "925" "Callsign Readout";
    }
    Configuration "Bluetooth" {
        "930" "Bluetooth";
        "931" "Connect" => radio;
        "932" "Device Search" => radio;
        "933" "Disconnect" => radio;
        "934" "Pairing Mode" => radio;
        "935" "Device Information";
        "936" "Auto Connect";
    }
    Configuration "Auxiliary" {
        "940" "PF 1 Key";
        "941" "PF 2 Key";
        "942" "Power Key";
        "943" "PF1 (Mic)";
        "944" "PF2 (Mic)";
        "945" "PF3 (Mic)";
        "946" "PF4 (Mic)";
        "947" "Cursor Shift";
        "948" "Secret Access Code";
        "949" "Remote Answer Back";
    }
    Configuration "Date & Time" {
        "950" "Setting" => (settings and "Radio::set_real_time_clock");
        "951" "NTP Auto Correction";
        "952" "NTP Server Address";
        "953" "NTP Time Correction" => radio;
    }
    Configuration "Lock" {
        "960" "Keys Lock Type";
        "961" "DTMF Keys Lock";
        "962" "Mic Keys Lock";
    }
    Configuration "Units" {
        "970" "Speed, Distance";
        "971" "Altitude, Rain";
        "972" "Temperature";
        "973" "Latitude, Longitude";
        "974" "Grid Square Format";
    }
    Configuration "Interface" {
        "980" "USB Function";
        "981" "USB Audio In/Out";
        "982" "PC Output: GPS";
        "983" "PC Output: APRS";
        "984" "KISS";
        "985" "DV/DR";
        "986" "DV Gateway";
        "987" "Ext. Data Band";
        "988" "Ext. Data Speed";
        "989" "SQLC Output Source";
    }
    Configuration "System" {
        "990" "Language";
        "991" "APO: Auto Power Off";
        "992" "Version" => "Radio::identify";
        "993" "EULA" => radio;
        "994" "Important Notice" => radio;
        "999" "Reset" => "Radio::reset";
    }
}

impl Menu {
    /// The menu with this number, such as `921`, `50A` or `Menu 921`.
    ///
    /// # Errors
    ///
    /// Returns [`UnknownMenu`] for a number the radio's menu does not have.
    pub fn new(number: &str) -> Result<Self, UnknownMenu> {
        let number = match number.trim().split_at_checked(4) {
            Some((word, number)) if word.eq_ignore_ascii_case("menu") => number,
            _ => number,
        };
        Self::ALL
            .iter()
            .copied()
            .find(|menu| menu.number().eq_ignore_ascii_case(number.trim()))
            .ok_or(UnknownMenu(()))
    }

    /// The menu numbered `number`, for the settings table: a number the menu
    /// does not have fails the build.
    pub(super) const fn numbered(number: &str) -> Self {
        let mut rest = Self::ALL;
        while let [menu, others @ ..] = rest {
            if same(menu.0.number.as_bytes(), number.as_bytes()) {
                return *menu;
            }
            rest = others;
        }
        unreachable!()
    }

    /// The number, such as `921` or `50A`.
    #[must_use]
    pub const fn number(self) -> &'static str {
        self.0.number
    }

    /// The title in the menu list of the User Manual, such as `Beep Volume`.
    ///
    /// The radio writes a few titles differently, such as `PM Auto Store` for
    /// `Auto PM Store`. The manual leaves out the menus of the cross-band repeater
    /// and the wireless remote control, 143 to 146, 313, 948 and 949; these have
    /// the radio's titles.
    #[must_use]
    pub const fn title(self) -> &'static str {
        self.0.title
    }

    /// The page of the top menu that holds it.
    #[must_use]
    pub const fn section(self) -> Section {
        self.0.section
    }

    /// The heading above it, such as `Accessibility`.
    #[must_use]
    pub const fn group(self) -> &'static str {
        self.0.group
    }

    /// How this library reaches the menu.
    #[must_use]
    pub const fn access(self) -> MenuAccess {
        self.0.access
    }

    /// The settings on this menu, in the radio's order; none for
    /// [`MenuAccess::Library`] and [`MenuAccess::RadioOnly`].
    pub fn settings(self) -> impl Iterator<Item = Setting> {
        Setting::ALL
            .iter()
            .copied()
            .filter(move |setting| setting.menu() == Some(self))
    }
}

const fn same(mut left: &[u8], mut right: &[u8]) -> bool {
    while let ([first, left_rest @ ..], [second, right_rest @ ..]) = (left, right) {
        if *first != *second {
            return false;
        }
        (left, right) = (left_rest, right_rest);
    }
    left.is_empty() && right.is_empty()
}

impl PartialEq for Menu {
    fn eq(&self, other: &Self) -> bool {
        self.number() == other.number()
    }
}

impl Eq for Menu {}

impl std::hash::Hash for Menu {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.number().hash(state);
    }
}

impl PartialOrd for Menu {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Menu {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.number().cmp(other.number())
    }
}

impl fmt::Debug for Menu {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Menu({})", self.number())
    }
}

impl fmt::Display for Menu {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Menu {} {}", self.number(), self.title())
    }
}

impl FromStr for Menu {
    type Err = UnknownMenu;

    fn from_str(number: &str) -> Result<Self, Self::Err> {
        Self::new(number)
    }
}

debug_is_message!(UnknownMenu);

/// A number the radio's menu does not have.
#[derive(Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the radio has no menu with this number")]
pub struct UnknownMenu(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_unique_and_in_the_order_of_the_radio() {
        assert_eq!(Menu::ALL.len(), 256);
        assert!(
            Menu::ALL.is_sorted_by(|menu, next| menu < next),
            "50A follows 509 and 61A follows 619"
        );
        assert!(Menu::ALL.is_sorted_by_key(|menu| menu.section()));
    }

    #[test]
    fn a_menu_is_found_by_its_number() -> Result<(), UnknownMenu> {
        assert_eq!(Menu::new(" 50a ")?.title(), "APRS Lock");
        assert_eq!(Menu::new(" menu 50A")?, Menu::new("50A")?);
        assert_eq!("921".parse::<Menu>()?.to_string(), "Menu 921 Beep Volume");
        for unknown in ["", "9", "998", "92l", "Beep Volume"] {
            assert_eq!(Menu::new(unknown), Err(UnknownMenu(())), "{unknown:?}");
        }
        Ok(())
    }

    #[test]
    fn a_menu_has_settings_exactly_when_it_says_so() -> Result<(), UnknownMenu> {
        for menu in Menu::ALL {
            assert_eq!(
                menu.settings().next().is_some(),
                matches!(
                    menu.access(),
                    MenuAccess::Settings | MenuAccess::SettingsAndLibrary(_)
                ),
                "{menu}"
            );
        }
        assert_eq!(
            Menu::new("950")?.access(),
            MenuAccess::SettingsAndLibrary("Radio::set_real_time_clock"),
            "the zone is a setting, the date and the time are not"
        );
        Ok(())
    }
}
