//! Everything a radio is set to, read from it or from a saved file.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

use kenwood_schema::{CodecSpec, DecodedFieldValue};

use super::Setting;
use super::change::{Change, InvalidValue};
use super::kind::{Field, Kind};
use super::numbers::SpeedDistance;
use super::value::Value;
use crate::error::{FileError, debug_is_message};
use crate::file::D750File;
use crate::memory::channels::flag_region;
use crate::memory::restore::OperatingModes;
use crate::memory::{Configuration, ConfigurationError, NotRead, decode_lossy};
use crate::protocol::mcp::regions::pages_holding;
use crate::radio::Identity;
use crate::radio::programming::PageReplacement;
use crate::types::{DvGatewayMode, Page, PhysicalChannel, Profile, Region, StoredChannelFlag};

#[cfg(test)]
mod tests;

/// The byte that names the layout of the memory.
pub(super) const MEMORY_FORMAT: Region = Region::const_new(10, 11);

/// The values of Menu 651, each with the setting that has this callsign.
const DV_GATEWAY_CALLSIGNS: [(&str, Setting); 6] = [
    ("Callsign 1", Setting::DvGatewayMyCallsign1),
    ("Callsign 2", Setting::DvGatewayMyCallsign2),
    ("Callsign 3", Setting::DvGatewayMyCallsign3),
    ("Callsign 4", Setting::DvGatewayMyCallsign4),
    ("Callsign 5", Setting::DvGatewayMyCallsign5),
    ("Callsign 6", Setting::DvGatewayMyCallsign6),
];

/// Every page that a [`Settings`] reads, in address order.
static PAGES: LazyLock<Vec<Page>> = LazyLock::new(|| {
    let mut regions = vec![MEMORY_FORMAT, priority_flag()];
    for setting in Setting::ALL {
        for profile in Profile::ALL {
            regions.extend(places(*setting, profile).map(|(region, _)| region));
        }
    }
    pages_holding(&regions)
});

/// The pages that hold `settings` in every profile, and what [`check_layout`]
/// needs.
pub(crate) fn pages_of(settings: &[Setting]) -> Vec<Page> {
    let mut regions = vec![MEMORY_FORMAT];
    for setting in settings {
        for profile in Profile::ALL {
            regions.extend(places(*setting, profile).map(|(region, _)| region));
        }
    }
    pages_holding(&regions)
}

/// Fail for memory that is not laid out as this crate knows it.
pub(crate) fn check_layout(memory: &Configuration) -> Result<(), SettingsError> {
    match memory.array(MEMORY_FORMAT)? {
        [0] => Ok(()),
        [stored] => Err(SettingsError::MemoryFormat { stored }),
    }
}

/// The bytes in which `profile` stores `setting`, each run with the bits of its
/// bytes that belong to the setting.
pub(super) fn places(setting: Setting, profile: Profile) -> impl Iterator<Item = (Region, u8)> {
    let fields = setting.spec().kind.fields().iter();
    fields.map(move |field| (place(field, profile), field.mask()))
}

/// Where `setting` has a value: in each profile, or once for the whole radio.
fn scopes(setting: Setting) -> impl Iterator<Item = Option<Profile>> {
    let each = setting.is_per_profile();
    let profiles = Profile::ALL.into_iter().filter(move |_| each);
    profiles.map(Some).chain((!each).then_some(None))
}

/// The bytes that say whether the channel that Priority Scan watches is stored.
pub(super) const fn priority_flag() -> Region {
    flag_region(PhysicalChannel::PRIORITY.index())
}

/// The byte that is 0 while the display shows both bands in `profile`. It lies
/// beside that of [`Setting::ControlBand`].
pub(super) const fn one_band_shown(profile: Profile) -> Region {
    let start = 0x5_0196 + profile.offset();
    Region::const_new(start, start + 1)
}

/// The byte that holds the number of the profile in use.
fn profile_in_use() -> Region {
    only_field(Setting::ActiveProfile, Profile::PmOff)
}

/// The bytes in which `profile` stores `setting`, which has one field.
fn only_field(setting: Setting, profile: Profile) -> Region {
    let [field] = setting.spec().kind.fields() else {
        unreachable!("{setting} is one field")
    };
    place(field, profile)
}

/// The bytes in which `profile` stores `field`.
fn place(field: Field, profile: Profile) -> Region {
    field
        .region(Some(profile))
        .unwrap_or_else(|_| unreachable!("the table holds fields of the memory"))
}

impl Configuration {
    /// The profile in use.
    ///
    /// What each profile has for itself, such as what the bands are tuned to, is
    /// read and stored for one profile. Only a change in the profile in use shows
    /// at the radio:
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    /// use kenwood_tmd750::memory::vfo::VfoMemory;
    /// use kenwood_tmd750::types::{Band, Frequency};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let frequency = Frequency::from_mhz_str("446.1")?;
    /// let report = TmD750::find()?
    ///     .change_memory("before.d750", move |memory| {
    ///         let profile = memory.active_profile()?;
    ///         let mut vfo = VfoMemory::read(memory, profile)?;
    ///         let _tuned = vfo.tune_frequency(Band::B, frequency)?;
    ///         vfo.switch_to_vfo(Band::B);
    ///         vfo.store(memory)?;
    ///         Ok(())
    ///     })
    ///     .await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`SettingsError::NotRead`] when the number of the profile was not
    /// read, and [`SettingsError::ActiveProfile`] when it is none of the six.
    pub fn active_profile(&self) -> Result<Profile, SettingsError> {
        let [stored] = self.array(profile_in_use())?;
        Profile::try_from(stored).map_err(|_| SettingsError::ActiveProfile { stored })
    }
}

/// Everything a radio is set to: each [`Setting`] in each [`Profile`].
///
/// It comes from a radio or, with [`Self::from_d750`], from a file that the
/// radio or the official program saved:
///
/// ```no_run
/// use kenwood_tmd750::{Profile, Setting, Settings};
///
/// let settings = Settings::from_d750(&std::fs::read("radio.d750")?)?;
/// if settings.get(Setting::Beep).is_on() {
///     println!("Beep volume: {}", settings.get(Setting::BeepVolume));
/// }
/// println!(
///     "Beep volume in PM1: {}",
///     settings.get_in(Setting::BeepVolume, Profile::Pm1)
/// );
/// for (setting, value) in settings.iter() {
///     println!("{setting}: {value}");
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    configuration: Configuration,
    active: Profile,
}

impl Settings {
    /// Take the settings from memory that was read from a radio.
    ///
    /// # Errors
    ///
    /// Returns [`SettingsError::NotRead`] unless every page of
    /// [`Self::pages`] was read, [`SettingsError::MemoryFormat`] for a layout
    /// this crate does not know and [`SettingsError::ActiveProfile`] when the
    /// profile in use is none of the six.
    pub fn new(configuration: Configuration) -> Result<Self, SettingsError> {
        for page in Self::pages() {
            let _read = configuration.bytes(page.region())?;
        }
        check_layout(&configuration)?;
        let active = configuration.active_profile()?;
        Ok(Self {
            configuration,
            active,
        })
    }

    /// Take the settings from the bytes of a `.d750` file, saved by the radio
    /// (Menu 800) or by the official program.
    ///
    /// # Errors
    ///
    /// Returns [`SettingsError::File`] for bytes that are no `.d750` file, and
    /// the errors of [`Self::new`].
    pub fn from_d750(file: &[u8]) -> Result<Self, SettingsError> {
        Self::new(Configuration::from_d750(&D750File::from_bytes(file)?)?)
    }

    /// The profile in use, from the first of these pages that tells it.
    pub(crate) fn profile_in_use(pages: &[(Page, Vec<u8>)]) -> Option<Profile> {
        let address = profile_in_use().start();
        pages.iter().find_map(|(page, bytes)| {
            let place = address.checked_sub(page.address().as_u32())?;
            Profile::try_from(*bytes.get(place as usize)?).ok()
        })
    }

    /// The pages of a radio's memory that hold the settings, in address order.
    #[must_use]
    pub fn pages() -> &'static [Page] {
        &PAGES
    }

    /// The value of `setting` in the profile in use.
    #[must_use]
    pub fn get(&self, setting: Setting) -> Value {
        self.get_in(setting, self.active)
    }

    /// The value of `setting` in `profile`. A setting that holds one value for
    /// the whole radio is the same in each.
    #[must_use]
    pub fn get_in(&self, setting: Setting, profile: Profile) -> Value {
        setting
            .spec()
            .kind
            .show(&self.stored(setting, profile), self.units(profile))
    }

    /// Every setting with its value in the profile in use, in the order of
    /// [`Setting::ALL`].
    pub fn iter(&self) -> impl Iterator<Item = (Setting, Value)> {
        Setting::ALL
            .iter()
            .map(|setting| (*setting, self.get(*setting)))
    }

    /// The profile in use.
    #[must_use]
    pub const fn active_profile(&self) -> Profile {
        self.active
    }

    /// DV Gateway Mode (Menu 650, [`Setting::DvGatewayMode`]) in the profile in
    /// use, as a radio that has started with these settings reports it
    /// ([`Radio::get_dv_gateway_mode`](crate::Radio::get_dv_gateway_mode)).
    #[must_use]
    pub fn dv_gateway_mode(&self) -> DvGatewayMode {
        let [stored] = self.bytes(only_field(Setting::DvGatewayMode, self.active)) else {
            unreachable!("the mode is one byte")
        };
        DvGatewayMode::from(*stored)
    }

    /// The callsign that the radio sends in Direct Mode and in Terminal Mode, in
    /// the profile in use: what [`Self::dv_gateway_callsign_setting`] holds.
    /// `None` when that is empty or has spaces alone. In Terminal Mode the radio
    /// does not transmit then.
    #[must_use]
    pub fn dv_gateway_callsign(&self) -> Option<Value> {
        let callsign = self.get(self.dv_gateway_callsign_setting()?);
        (!callsign.as_str().trim_end_matches(' ').is_empty()).then_some(callsign)
    }

    /// The one of the six callsigns for Direct Mode and Terminal Mode that Menu
    /// 651 selects ([`Setting::DvGatewayMyCallsign`]), in the profile in use.
    /// `None` when the radio holds no number of a callsign there.
    ///
    /// This gives it another callsign, and leaves the other five alone:
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Setting, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let settings = radio.read_settings().await?;
    /// let own = settings
    ///     .dv_gateway_callsign_setting()
    ///     .unwrap_or(Setting::DvGatewayMyCallsign1);
    /// let changes = [own.to("W1AW   A")?];
    /// let report = radio.change_settings("before.d750", changes).await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn dv_gateway_callsign_setting(&self) -> Option<Setting> {
        let selected = self.get(Setting::DvGatewayMyCallsign);
        DV_GATEWAY_CALLSIGNS
            .into_iter()
            .find_map(|(name, own)| (selected == name).then_some(own))
    }

    /// The radio, or the file's note of it, that the settings came from.
    #[must_use]
    pub const fn identity(&self) -> &Identity {
        self.configuration.identity()
    }

    /// The memory that the settings were taken from.
    #[must_use]
    pub const fn configuration(&self) -> &Configuration {
        &self.configuration
    }

    /// The settings that hold another value in `later`, in any profile.
    ///
    /// It compares what is stored: another unit in Menu 970 is one difference,
    /// not one for each distance that is then shown in that unit.
    #[must_use]
    pub fn differences(&self, later: &Self) -> Vec<Difference> {
        let mut differences = Vec::new();
        for setting in Setting::ALL {
            for scope in scopes(*setting) {
                let profile = scope.unwrap_or(self.active);
                if self.stored(*setting, profile) != later.stored(*setting, profile) {
                    differences.push(Difference::between(self, later, *setting, scope));
                }
            }
        }
        differences
    }

    /// The settings that do not hold their factory default, in any profile: what
    /// somebody has changed since the radio was new. [`Difference::before`] is
    /// the default, and [`Difference::after`] what the setting holds.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// for changed in TmD750::find()?.read_settings().await?.differences_from_defaults() {
    ///     println!("{changed}");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The settings whose default depends on the market are left out:
    /// [`Setting::factory_default`] names them.
    #[must_use]
    pub fn differences_from_defaults(&self) -> Vec<Difference> {
        let mut differences = Vec::new();
        for setting in Setting::ALL {
            for scope in scopes(*setting) {
                let profile = scope.unwrap_or(self.active);
                let after = self.get_in(*setting, profile);
                if let Some(before) = self.default_in(*setting, profile)
                    && before != after
                {
                    differences.push(Difference {
                        profile: scope.filter(|profile| *profile != self.active),
                        ..Difference::new(*setting, before, after)
                    });
                }
            }
        }
        differences
    }

    /// The factory default of `setting` in `profile`, in the units that the radio
    /// uses there.
    fn default_in(&self, setting: Setting, profile: Profile) -> Option<Value> {
        let default = setting.to(setting.factory_default_in(profile)?);
        let default = default.unwrap_or_else(|_| unreachable!("{setting} accepts its default"));
        let kind = &setting.spec().kind;
        Some(kind.show(&default.stored, self.units(profile)))
    }

    /// The units that Menu 970 selects in `profile`.
    pub(super) fn units(&self, profile: Profile) -> Option<SpeedDistance> {
        match self.stored(Setting::SpeedDistanceUnits, profile).as_slice() {
            [DecodedFieldValue::Unsigned(code)] => {
                SpeedDistance::from_code(i32::try_from(*code).ok()?)
            }
            _ => None,
        }
    }

    /// One value for each field of `setting`.
    pub(super) fn stored(&self, setting: Setting, profile: Profile) -> Vec<DecodedFieldValue> {
        setting
            .spec()
            .kind
            .fields()
            .iter()
            .map(|field| self.read(field, profile))
            .collect()
    }

    /// Read `field`. Only the bytes of a text can be none of its values; the
    /// text is then shown with a mark for each byte that is no text.
    fn read(&self, field: Field, profile: Profile) -> DecodedFieldValue {
        let stored = self.bytes(place(field, profile));
        field
            .decode(stored)
            .unwrap_or_else(|_| DecodedFieldValue::Text(decode_lossy(stored)))
    }

    /// Bytes of a setting, or of what [`Self::pages`] holds beside them.
    fn bytes(&self, region: Region) -> &[u8] {
        self.configuration
            .bytes(region)
            .unwrap_or_else(|_| unreachable!("the pages of all settings were read"))
    }

    /// The settings after `replacements` were written.
    pub(crate) fn with_pages(&self, replacements: &[PageReplacement]) -> Self {
        Self::new(self.configuration.with_pages(replacements))
            .unwrap_or_else(|_| unreachable!("the pages, the layout and the profile stay"))
    }

    /// Whether the radio can have stored the bytes of `setting`. It stores more
    /// texts than [`Value::is_recognized`] knows, but no other numbers, and only 0
    /// or 1 for a switch.
    fn holds_a_value(&self, setting: Setting, profile: Profile) -> bool {
        let kind = &setting.spec().kind;
        if matches!(kind, Kind::Text(..)) {
            return true;
        }
        let mut switches = kind
            .fields()
            .iter()
            .filter(|field| matches!(field.codec.spec(), CodecSpec::Bool));
        self.get_in(setting, profile).is_recognized()
            && switches.all(|field| matches!(self.bytes(place(field, profile)), [0 | 1]))
    }

    /// The memory of `wanted`, with the values of these settings wherever that of
    /// `wanted` [is none](Self::holds_a_value). Unless `modes` asks for them, it
    /// also has them for each setting that a restore
    /// [keeps](Setting::is_kept_by_restore), and wherever a [`Change`] to the value
    /// of `wanted` needs permission, or can need it because nobody knows what the
    /// value does.
    ///
    /// The control band, the PTT band and the display of a profile come from the
    /// same memory. That is this one when `wanted` has no value for one of the
    /// three or [hides the PTT band](Self::hides_ptt_band), and when a gateway mode
    /// stays on here, which needs band A.
    pub(crate) fn hold_back(&self, wanted: &Self, modes: OperatingModes) -> Configuration {
        let all = modes == OperatingModes::Restore;
        let mut held_back: Vec<(Region, u8)> = Vec::new();
        for profile in Profile::ALL {
            let bands = [
                only_field(Setting::ControlBand, profile),
                only_field(Setting::PttBand, profile),
                one_band_shown(profile),
            ];
            let is_damaged = bands
                .iter()
                .any(|place| !matches!(wanted.bytes(*place), [0 | 1]));
            let gateway = Setting::DvGatewayMode;
            let gateway_stays = !(all && wanted.holds_a_value(gateway, profile));
            let gateway_needs_band_a = gateway_stays && !self.get_in(gateway, profile).is_off();
            if is_damaged || wanted.hides_ptt_band(profile) || gateway_needs_band_a {
                held_back.extend(bands.map(|place| (place, u8::MAX)));
            }
        }
        for setting in Setting::ALL {
            let is_kept = !all && setting.is_kept_by_restore();
            let is_free = all || setting.spec().gate.is_none();
            let is_allowed = |value: &Value| {
                is_free || (value.is_recognized() && setting.spec().effect(value).is_none())
            };
            for profile in Profile::ALL {
                if is_kept
                    || !wanted.holds_a_value(*setting, profile)
                    || !is_allowed(&wanted.get_in(*setting, profile))
                {
                    held_back.extend(places(*setting, profile));
                }
            }
        }
        let mut target = wanted.configuration.clone();
        for (region, mask) in held_back {
            let bytes = target
                .bytes_mut(region)
                .unwrap_or_else(|_| unreachable!("the pages of all settings were read"));
            for (byte, held) in bytes.iter_mut().zip(self.bytes(region)) {
                *byte = (*byte & !mask) | (held & mask);
            }
        }
        target
    }

    /// Whether `later` differs in more than the settings.
    pub(crate) fn differs_beyond_settings(&self, later: &Self) -> bool {
        let mut settings: BTreeMap<u32, u8> = BTreeMap::new();
        for setting in Setting::ALL {
            for profile in Profile::ALL {
                for (region, mask) in places(*setting, profile) {
                    for address in region.start()..region.end() {
                        *settings.entry(address).or_default() |= mask;
                    }
                }
            }
        }
        self.configuration.pages().any(|(page, before)| {
            let after = later.configuration.bytes(page.region()).unwrap_or_default();
            (page.address().as_u32()..)
                .zip(before.iter().zip(after))
                .any(|(address, (before, after))| {
                    let mask = settings.get(&address).copied().unwrap_or_default();
                    (before ^ after) & !mask != 0
                })
        })
    }

    /// The profiles in which the display shows another number of bands than in
    /// `other`.
    pub(crate) fn other_displays(&self, other: &Self) -> Vec<Profile> {
        let differs = |profile: &Profile| {
            let place = one_band_shown(*profile);
            self.bytes(place) != other.bytes(place)
        };
        Profile::ALL.into_iter().filter(differs).collect()
    }

    /// Whether the display shows only the control band in `profile`.
    pub(super) fn shows_one_band(&self, profile: Profile) -> bool {
        self.bytes(one_band_shown(profile)) != [0]
    }

    /// Whether the display shows band A in `profile`: with band B, or alone as the
    /// control band.
    pub(super) fn shows_band_a(&self, profile: Profile) -> bool {
        !self.shows_one_band(profile) || self.get_in(Setting::ControlBand, profile) == "A Band"
    }

    /// Whether the display does not show the PTT band in `profile`. The radio stops
    /// answering when it is to transmit there.
    pub(super) fn hides_ptt_band(&self, profile: Profile) -> bool {
        self.shows_one_band(profile)
            && self.get_in(Setting::PttBand, profile) != self.get_in(Setting::ControlBand, profile)
    }

    /// Whether the channel that Priority Scan watches is stored.
    pub(super) fn has_priority_channel(&self) -> bool {
        let flag = self.configuration.array(priority_flag());
        flag.is_ok_and(|flag| {
            StoredChannelFlag::from_bytes(flag).is_ok_and(StoredChannelFlag::is_programmed)
        })
    }
}

/// A setting that holds another value than before.
///
/// Its `Display` writes `Menu 921 Beep Volume: Level 5 -> Level 3`, and names
/// the profile when it is not the one in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    setting: Setting,
    profile: Option<Profile>,
    before: Value,
    after: Value,
}

impl Difference {
    /// The difference in the profile in use, or in a setting that holds one
    /// value for the whole radio.
    pub(super) const fn new(setting: Setting, before: Value, after: Value) -> Self {
        Self {
            setting,
            profile: None,
            before,
            after,
        }
    }

    /// The difference in `profile`, which this names also when it is in use.
    pub(crate) const fn in_profile(
        profile: Profile,
        setting: Setting,
        before: Value,
        after: Value,
    ) -> Self {
        Self {
            setting,
            profile: Some(profile),
            before,
            after,
        }
    }

    /// What `setting` holds in `before` and in `after`. The scope is `None` for
    /// a setting that holds one value for the whole radio.
    pub(super) fn between(
        before: &Settings,
        after: &Settings,
        setting: Setting,
        scope: Option<Profile>,
    ) -> Self {
        let place = scope.unwrap_or(before.active);
        Self {
            setting,
            profile: scope.filter(|profile| [before.active, after.active] != [*profile; 2]),
            before: before.get_in(setting, place),
            after: after.get_in(setting, place),
        }
    }

    /// The setting.
    #[must_use]
    pub const fn setting(&self) -> Setting {
        self.setting
    }

    /// The profile it changed in. `None` stands for the profile in use, and for
    /// a setting that holds one value for the whole radio.
    #[must_use]
    pub const fn profile(&self) -> Option<Profile> {
        self.profile
    }

    /// The value it held.
    #[must_use]
    pub const fn before(&self) -> &Value {
        &self.before
    }

    /// The value it holds now.
    #[must_use]
    pub const fn after(&self) -> &Value {
        &self.after
    }

    /// The change that gives the setting the later value in the same profile.
    /// `None` when that value is [not recognized](Value::is_recognized).
    #[must_use]
    pub fn to_change(&self) -> Option<Change> {
        self.change().ok()
    }

    /// [`Self::to_change`], or what the setting accepts instead.
    pub(super) fn change(&self) -> Result<Change, InvalidValue> {
        let refused = InvalidValue(self.setting);
        let change = if let Kind::Text(..) = self.setting.spec().kind {
            // As it is stored, without tidying it up like what a user types.
            let text = DecodedFieldValue::Text(self.after.as_str().to_owned());
            Change::from_stored(self.setting, None, vec![text]).ok_or(refused)?
        } else if self.after.is_recognized() {
            self.setting.to(&self.after)?
        } else {
            return Err(refused);
        };
        Ok(match self.profile {
            Some(profile) => change.in_profile(profile),
            None => change,
        })
    }

    /// ` in PM1`, or nothing for the profile in use.
    pub(super) fn place(&self) -> String {
        self.profile
            .map_or_else(String::new, |profile| format!(" in {profile}"))
    }
}

impl fmt::Display for Difference {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}{}: {} -> {}",
            self.setting,
            self.place(),
            self.before.quoted(),
            self.after.quoted()
        )
    }
}

debug_is_message!(SettingsError);

/// Memory that the settings cannot be taken from.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SettingsError {
    /// The bytes are no `.d750` file.
    #[error(transparent)]
    File(#[from] FileError),
    /// The header of the file does not say which radio it belongs to.
    #[error(transparent)]
    Configuration(#[from] ConfigurationError),
    /// A page that holds settings was not read.
    #[error(transparent)]
    NotRead(#[from] NotRead),
    /// The memory is laid out in a way this crate does not know.
    #[error("the memory has layout {stored}; this library knows layout 0")]
    MemoryFormat {
        /// The stored layout.
        stored: u8,
    },
    /// The profile in use is none of the six.
    #[error("the profile in use is stored as {stored}; PM Off and PM1 to PM5 are 0 to 5")]
    ActiveProfile {
        /// The stored number.
        stored: u8,
    },
}
