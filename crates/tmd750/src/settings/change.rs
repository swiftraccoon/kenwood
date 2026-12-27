//! A new value for a setting, and the profile it goes to.

use std::fmt;

use kenwood_schema::DecodedFieldValue;

use super::Setting;
use super::numbers::SpeedDistance;
use super::value::Value;
use crate::error::debug_is_message;
use crate::types::Profile;

debug_is_message!(InvalidValue);

/// What a radio does with a value that a [`Change`] has to allow.
///
/// Its `Display` says what happens, and which method allows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Effect {
    /// The radio can transmit without anyone pressing PTT, or call for help.
    /// [`Change::allow_transmit`] accepts it.
    Transmits,
    /// The port that the computer uses can stop taking commands. The setting then
    /// has to be changed back at the radio or through another port.
    /// [`Change::allow_disconnect`] accepts it.
    Disconnects,
}

impl fmt::Display for Effect {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Transmits => {
                "the radio may transmit by itself or call for help; \
                 Change::allow_transmit accepts that"
            }
            Self::Disconnects => {
                "the computer can lose the radio until this is changed back at the radio; \
                 Change::allow_disconnect accepts that"
            }
        })
    }
}

/// A new value for one setting, made by [`Setting::to`].
///
/// It goes to the profile in use, unless [`Self::in_profile`] names another:
///
/// ```
/// use kenwood_tmd750::{Profile, Setting};
///
/// let change = Setting::BeepVolume.to("Level 3")?;
/// assert_eq!(change.to_string(), "Menu 921 Beep Volume: Level 3");
/// let elsewhere = change.in_profile(Profile::Pm1);
/// assert_eq!(elsewhere.to_string(), "Menu 921 Beep Volume in PM1: Level 3");
/// # Ok::<(), kenwood_tmd750::settings::InvalidValue>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a change does nothing until it is sent to a radio or planned"]
pub struct Change {
    setting: Setting,
    profile: Option<Profile>,
    value: Value,
    pub(super) stored: Vec<DecodedFieldValue>,
    /// The units that Menu 970 has to select, when the text named one.
    pub(super) units: Option<SpeedDistance>,
    transmit: bool,
    disconnect: bool,
}

impl Change {
    pub(super) fn new(setting: Setting, typed: &str) -> Result<Self, InvalidValue> {
        let kind = &setting.spec().kind;
        let parsed = kind.parse(typed).ok_or(InvalidValue(setting))?;
        Ok(Self {
            setting,
            profile: None,
            value: kind.show(&parsed.stored, parsed.units),
            stored: parsed.stored,
            units: parsed.units,
            transmit: false,
            disconnect: false,
        })
    }

    /// A change back to `stored`, one value for each field of the setting.
    /// `None` when the setting does not accept it.
    pub(super) fn restoring(
        setting: Setting,
        profile: Option<Profile>,
        stored: Vec<DecodedFieldValue>,
    ) -> Option<Self> {
        let value = setting.spec().kind.show(&stored, None);
        value.is_recognized().then_some(Self {
            setting,
            profile,
            value,
            stored,
            units: None,
            transmit: false,
            disconnect: false,
        })
    }

    /// Whether the change allows `effect`.
    pub(super) const fn allows(&self, effect: Effect) -> bool {
        match effect {
            Effect::Transmits => self.transmit,
            Effect::Disconnects => self.disconnect,
        }
    }

    /// The setting to change.
    #[must_use]
    pub const fn setting(&self) -> Setting {
        self.setting
    }

    /// The new value, written the way the radio shows it.
    #[must_use]
    pub const fn value(&self) -> &Value {
        &self.value
    }

    /// The profile to change, `None` for the one in use.
    #[must_use]
    pub const fn profile(&self) -> Option<Profile> {
        self.profile
    }

    /// What the radio does with the new value that this change has to allow, by
    /// [`Self::allow_transmit`] or [`Self::allow_disconnect`]. `None` for most
    /// changes.
    ///
    /// Four effects depend on more than the value, and are not told here:
    ///
    /// - recalling a profile that holds such a value, and moving Terminal Mode, DV
    ///   Data Mode or KISS mode to another port while it is on, which
    ///   [`Settings::plan`](super::Settings::plan) refuses without the permission,
    /// - turning on DV Data Mode or KISS mode at the port that the computer uses,
    ///   and turning Bluetooth off over Bluetooth, which
    ///   [`TmD750::change_settings`](crate::TmD750::change_settings) refuses.
    ///   [`Radio::set_settings`](crate::Radio::set_settings) refuses the second.
    ///
    /// A program can ask before it allows it:
    ///
    /// ```
    /// use kenwood_tmd750::settings::{Effect, Setting};
    ///
    /// let change = Setting::Vox.to("On (AF)")?;
    /// assert_eq!(change.effect(), Some(Effect::Transmits));
    /// assert_eq!(Setting::Vox.to("Off")?.effect(), None);
    /// # Ok::<(), kenwood_tmd750::settings::InvalidValue>(())
    /// ```
    #[must_use]
    pub fn effect(&self) -> Option<Effect> {
        self.setting.spec().effect(&self.value)
    }

    /// Change the setting in `profile` instead of in the profile in use.
    pub const fn in_profile(mut self, profile: Profile) -> Self {
        self.profile = Some(profile);
        self
    }

    /// Allow a value with which the radio can transmit by itself, such as VOX or
    /// automatic beacons, or can call for help. The documentation of each
    /// [`Setting`] names these values; without this call they are refused before
    /// anything is sent to the radio.
    ///
    /// [`TmD750::change_memory`](crate::TmD750::change_memory) refuses them in any
    /// case.
    pub const fn allow_transmit(mut self) -> Self {
        self.transmit = true;
        self
    }

    /// Allow a value that can end the connection to the computer until it is
    /// changed back at the radio: USB Function `Mass Storage`, DV Gateway Mode
    /// `Terminal Mode`, DV Data Mode and TNC Mode `KISS` at the port that the
    /// computer uses, and Bluetooth `Off` over Bluetooth. Without this call it is
    /// refused, and nothing is written.
    ///
    /// [`TmD750::change_memory`](crate::TmD750::change_memory) refuses them in any
    /// case.
    pub const fn allow_disconnect(mut self) -> Self {
        self.disconnect = true;
        self
    }

    /// Allow whatever the value does.
    pub(crate) const fn allow_all(self) -> Self {
        self.allow_transmit().allow_disconnect()
    }
}

impl fmt::Display for Change {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.setting.fmt(formatter)?;
        if let Some(profile) = self.profile {
            write!(formatter, " in {profile}")?;
        }
        write!(formatter, ": {}", self.value.quoted())
    }
}

/// A value that a setting does not accept.
///
/// Its message names the setting and what it accepts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct InvalidValue(pub(super) Setting);

impl InvalidValue {
    /// The setting that refused the value.
    #[must_use]
    pub const fn setting(self) -> Setting {
        self.0
    }
}

impl fmt::Display for InvalidValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} accepts {}", self.0, self.0.accepts())
    }
}

impl std::error::Error for InvalidValue {}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_change_says_what_it_does() -> TestResult {
        let message = Setting::PowerOnMessage.to(" Hi ")?;
        assert_eq!(message.to_string(), "Menu 902 Power-on Message: \" Hi \"");
        let none = Setting::AprsStatusText2.to("")?.in_profile(Profile::PmOff);
        assert_eq!(
            none.to_string(),
            "Menu 503 APRS Status Text 2 in PM Off: \"\""
        );
        let limit = Setting::AprsPositionLimit.to("100 km")?;
        assert_eq!(limit.value(), &"100 km");
        assert_eq!(limit.units, Some(SpeedDistance::Kilometers));
        let bare = Setting::AprsPositionLimit.to(100)?;
        assert_eq!(bare.value(), &"100");
        assert_eq!(bare.stored, limit.stored);
        Ok(())
    }

    #[test]
    fn a_refused_value_is_not_repeated() {
        let error = Setting::RemoteControlCode.to("12345");
        assert_eq!(
            error.map_err(|error| error.to_string()),
            Err("Menu 948 Secret Access Code accepts 3 digits".to_owned())
        );
    }
}
