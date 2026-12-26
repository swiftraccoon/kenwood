//! What can be asked about a setting, and finding one by its name.

use std::fmt;
use std::str::FromStr;

use super::Setting;
use super::change::{Change, InvalidValue};
use super::menu::{Menu, MenuAccess, Section};
use super::value::Accepts;
use crate::error::debug_is_message;

impl Setting {
    /// The name of the variant, such as `BeepVolume`. It is a key for files and
    /// command lines: [`str::parse`] reads it back.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.spec().name
    }

    /// The name for people to read, such as `Beep Volume`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        self.spec().label
    }

    /// The menu at the radio, when the setting has one.
    #[must_use]
    pub const fn menu(self) -> Option<Menu> {
        self.spec().menu
    }

    /// The page of the radio's top menu that it belongs to.
    #[must_use]
    pub const fn section(self) -> Section {
        self.spec().section
    }

    /// What the setting does, in a sentence or a few.
    #[must_use]
    pub const fn description(self) -> &'static str {
        self.spec().description
    }

    /// What a new radio holds. `None` where that depends on the model or the
    /// profile, or is not known.
    #[must_use]
    pub const fn factory_default(self) -> Option<&'static str> {
        self.spec().default
    }

    /// What [`Self::to`] accepts.
    #[must_use]
    pub const fn accepts(self) -> Accepts {
        self.spec().kind.accepts()
    }

    /// Whether each [`Profile`](crate::Profile) holds a value of its own. The
    /// other settings hold one value for the whole radio.
    #[must_use]
    pub fn is_per_profile(self) -> bool {
        self.spec()
            .kind
            .fields()
            .iter()
            .any(|field| field.is_per_profile())
    }

    /// A change of this setting to `value`, written the way the radio shows it.
    ///
    /// Upper and lower case, spaces and the spelling of a unit do not matter, a
    /// number may stand for a word that holds it, and `true` and `false` are On
    /// and Off. A name, a message or an address is stored as it is given.
    ///
    /// ```
    /// use kenwood_tmd750::settings::Setting;
    ///
    /// let change = Setting::BeepVolume.to("Level 3")?;
    /// assert_eq!(change, Setting::BeepVolume.to("level3")?);
    /// assert_eq!(change, Setting::BeepVolume.to(3)?);
    /// assert_eq!(Setting::Beep.to(true)?, Setting::Beep.to("On")?);
    /// assert_eq!(
    ///     Setting::BeepVolume.to(9).map_err(|error| error.to_string()),
    ///     Err("Menu 921 Beep Volume accepts Level 1 to Level 7".to_owned()),
    /// );
    /// # Ok::<(), kenwood_tmd750::settings::InvalidValue>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`InvalidValue`], which says what the setting accepts, for
    /// anything else.
    pub fn to(self, value: impl fmt::Display) -> Result<Change, InvalidValue> {
        Change::new(self, &value.to_string())
    }

    /// The settings whose name or label holds every word of `words`, in any
    /// order:
    ///
    /// ```
    /// use kenwood_tmd750::settings::Setting;
    ///
    /// let found: Vec<Setting> = Setting::matching("dns").collect();
    /// assert_eq!(found, [Setting::IpPrimaryDns, Setting::IpSecondaryDns]);
    /// assert_eq!(Setting::matching("volume").count(), 3);
    /// assert_eq!(Setting::matching("volume beep").count(), 1);
    /// ```
    pub fn matching(words: &str) -> impl Iterator<Item = Self> {
        let words: Vec<String> = words
            .split(|character: char| !character.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        Self::ALL.iter().copied().filter(move |setting| {
            let keys = [key(setting.name()), key(setting.label())];
            !words.is_empty()
                && keys
                    .iter()
                    .any(|key| words.iter().all(|word| key.contains(word.as_str())))
        })
    }
}

/// Writes the menu number, when there is one, and the label:
/// `Menu 921 Beep Volume`.
impl fmt::Display for Setting {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(menu) = self.menu() {
            write!(formatter, "Menu {} ", menu.number())?;
        }
        formatter.write_str(self.label())
    }
}

/// The letters and digits of `text` in lower case, which is all that counts in
/// the name of a setting.
fn key(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

/// Reads [`Setting::name`], [`Setting::label`], what `Display` writes, or the
/// number of a menu that holds a single setting. Only letters and digits count:
/// `beep-volume` is `BeepVolume`.
///
/// ```
/// use kenwood_tmd750::settings::Setting;
///
/// for name in ["BeepVolume", "beep volume", "921", "Menu 921 Beep Volume"] {
///     assert_eq!(name.parse(), Ok(Setting::BeepVolume));
/// }
/// ```
impl FromStr for Setting {
    type Err = UnknownSetting;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let wanted = key(text);
        let named = Self::ALL.iter().copied().find(|setting| {
            [setting.name(), setting.label()]
                .iter()
                .any(|name| key(name) == wanted)
                || key(&setting.to_string()) == wanted
        });
        if let Some(setting) = named {
            return Ok(setting);
        }
        let menu = Menu::new(wanted.strip_prefix("menu").unwrap_or(&wanted)).ok();
        let candidates: Vec<Self> = menu.map_or_else(
            || Self::matching(text).collect(),
            |menu| menu.settings().collect(),
        );
        match (menu, candidates.as_slice()) {
            (Some(_), [only]) => Ok(*only),
            _ => Err(UnknownSetting { menu, candidates }),
        }
    }
}

debug_is_message!(UnknownSetting);

/// Text that names no single setting.
///
/// Its message lists the settings that may have been meant, or says how else the
/// menu with that number is reached.
#[derive(Clone, PartialEq, Eq)]
pub struct UnknownSetting {
    menu: Option<Menu>,
    candidates: Vec<Setting>,
}

impl UnknownSetting {
    /// The menu with that number, when the text was the number of one.
    #[must_use]
    pub const fn menu(&self) -> Option<Menu> {
        self.menu
    }

    /// The settings that may have been meant: those of the menu with that
    /// number, or those that [`Setting::matching`] finds.
    #[must_use]
    pub fn candidates(&self) -> &[Setting] {
        &self.candidates
    }
}

impl fmt::Display for UnknownSetting {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        /// The most candidates that a message names.
        const NAMED: usize = 8;

        match self.menu {
            Some(menu) => match menu.access() {
                MenuAccess::Settings => write!(formatter, "{menu} holds several settings")?,
                MenuAccess::Library(item) => {
                    return write!(formatter, "{menu} is not a setting: use {item}");
                }
                MenuAccess::RadioOnly => {
                    return write!(formatter, "{menu} can only be used at the radio");
                }
            },
            None => formatter.write_str("no setting has this name")?,
        }
        for (index, setting) in self.candidates.iter().take(NAMED).enumerate() {
            let before = match (index, self.menu) {
                (0, Some(_)) => ": ",
                (0, None) => "; similar: ",
                _ => ", ",
            };
            write!(formatter, "{before}{}", setting.name())?;
        }
        match self.candidates.len().saturating_sub(NAMED) {
            0 => Ok(()),
            more => write!(formatter, " and {more} more"),
        }
    }
}

impl std::error::Error for UnknownSetting {}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn every_name_leads_to_one_setting() {
        let mut owners = HashMap::new();
        for setting in Setting::ALL {
            for name in [setting.name(), setting.label()] {
                let owner = owners.entry(key(name)).or_insert(*setting);
                assert_eq!(owner, setting, "{name:?} names two settings");
                assert_eq!(name.parse(), Ok(*setting), "{name:?}");
            }
            assert_eq!(setting.to_string().parse(), Ok(*setting), "{setting}");
        }
    }

    #[test]
    fn a_menu_number_names_its_only_setting() {
        assert_eq!("921".parse(), Ok(Setting::BeepVolume));
        assert_eq!("menu 61a".parse(), Ok(Setting::DvAutoReply));
        let message = |text: &str| text.parse::<Setting>().map_err(|error| error.to_string());
        assert_eq!(
            message("530"),
            Err(
                "Menu 530 Low/High Speed holds several settings: AprsSmartBeaconingLowSpeed, \
                 AprsSmartBeaconingHighSpeed"
                    .to_owned()
            )
        );
        assert_eq!(
            message("102"),
            Err("Menu 102 FM Narrow is not a setting: use Radio::set_operating_mode".to_owned())
        );
        assert_eq!(
            message("993"),
            Err("Menu 993 EULA can only be used at the radio".to_owned())
        );
        for (text, number) in [
            ("Menu 993", Some("993")),
            ("530", Some("530")),
            ("warp", None),
        ] {
            let menu = text.parse::<Setting>().map_err(|error| error.menu());
            assert_eq!(
                menu.map_err(|menu| menu.map(Menu::number)),
                Err(number),
                "{text:?}"
            );
        }
    }

    #[test]
    fn an_unknown_name_is_answered_with_what_may_have_been_meant() {
        let message = |text: &str| text.parse::<Setting>().map_err(|error| error.to_string());
        assert_eq!(
            message("secondary"),
            Err("no setting has this name; similar: IpSecondaryDns".to_owned())
        );
        assert_eq!(
            message("user phrase"),
            Err(
                "no setting has this name; similar: AprsUserPhrase1, AprsUserPhrase2, \
                 AprsUserPhrase3, AprsUserPhrase4, AprsUserPhrase5, AprsUserPhrase6, \
                 AprsUserPhrase7, AprsUserPhrase8 and 12 more"
                    .to_owned()
            )
        );
        for nonsense in ["", " - ", "998", "warp speed"] {
            assert_eq!(
                message(nonsense),
                Err("no setting has this name".to_owned()),
                "{nonsense:?}"
            );
        }
    }
}
