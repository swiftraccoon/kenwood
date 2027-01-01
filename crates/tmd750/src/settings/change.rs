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
/// Its `Display` says what happens, and which method allows it. These are all
/// that there are, so a program that asks before it allows one can have words
/// for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Effect {
    /// The radio can transmit without anyone pressing PTT, or call for help.
    /// [`Change::allow_transmit`] accepts it.
    Transmits,
    /// The port that the computer uses can stop taking commands. The setting then
    /// has to be changed back at the radio or through another port.
    /// [`Change::allow_disconnect`] accepts it.
    Disconnects,
    /// The operation panel can run a part of the text as a command, because it
    /// gives the text to a shell as it is. [`Change::allow_shell_commands`]
    /// accepts it.
    RunsShellCommands,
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
            Self::RunsShellCommands => {
                "the operation panel can run a part of the text as a command; \
                 Change::allow_shell_commands accepts that"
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
///
/// Two changes are equal when they also allow the same. One that puts an old
/// value back ([`ChangeReport::undo`](super::ChangeReport::undo)) is never
/// equal to one of [`Setting::to`], because the two are
/// [not refused alike](super#settings-that-exclude-one-another).
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a change does nothing until it is sent to a radio or planned"]
pub struct Change {
    setting: Setting,
    profile: Option<Profile>,
    value: Value,
    pub(super) stored: Vec<DecodedFieldValue>,
    /// The units that Menu 970 has to select, when the text named one.
    pub(super) units: Option<SpeedDistance>,
    purpose: Purpose,
    transmit: bool,
    disconnect: bool,
    shell_commands: bool,
}

/// What a change is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// Somebody wants the value.
    NewValue,
    /// It takes another change back.
    Undo,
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
            purpose: Purpose::NewValue,
            transmit: false,
            disconnect: false,
            shell_commands: false,
        })
    }

    /// A change to `stored`, one value for each field of the setting. `None` when
    /// the setting does not accept it.
    pub(super) fn from_stored(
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
            purpose: Purpose::NewValue,
            transmit: false,
            disconnect: false,
            shell_commands: false,
        })
    }

    /// [`Self::from_stored`] for a value that the setting had before.
    pub(super) fn restoring(
        setting: Setting,
        profile: Option<Profile>,
        stored: Vec<DecodedFieldValue>,
    ) -> Option<Self> {
        let change = Self::from_stored(setting, profile, stored)?;
        Some(Self {
            purpose: Purpose::Undo,
            ..change
        })
    }

    /// Whether it takes another change back.
    pub(super) fn is_undo(&self) -> bool {
        self.purpose == Purpose::Undo
    }

    /// Whether the change allows `effect`.
    pub(super) const fn allows(&self, effect: Effect) -> bool {
        match effect {
            Effect::Transmits => self.transmit,
            Effect::Disconnects => self.disconnect,
            Effect::RunsShellCommands => self.shell_commands,
        }
    }

    /// Whether the change allows anything.
    pub(super) const fn has_permission(&self) -> bool {
        self.transmit || self.disconnect || self.shell_commands
    }

    /// The same change with the permissions of those among `permitted` that give
    /// the same value to the same setting, while the profile `active` is in use.
    pub(super) fn permitted_by(self, permitted: &[Self], active: Profile) -> Self {
        permitted.iter().fold(self, |mut change, given| {
            if given.setting == change.setting
                && given.scope(active) == change.scope(active)
                && given.stored == change.stored
            {
                change.transmit |= given.transmit;
                change.disconnect |= given.disconnect;
                change.shell_commands |= given.shell_commands;
            }
            change
        })
    }

    /// The profile that the change goes to while `active` is in use. `None` for a
    /// setting that holds one value for the whole radio.
    pub(super) fn scope(&self, active: Profile) -> Option<Profile> {
        self.setting
            .is_per_profile()
            .then(|| self.profile.unwrap_or(active))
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
    /// [`Self::allow_transmit`], [`Self::allow_disconnect`] or
    /// [`Self::allow_shell_commands`]. `None` for most changes.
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
    /// [`Setting`] names these values; without this call they are refused, and
    /// nothing is written.
    pub const fn allow_transmit(mut self) -> Self {
        self.transmit = true;
        self
    }

    /// Allow a value that can end the connection to the computer until it is
    /// changed back at the radio: USB Function `Mass Storage`, DV Gateway Mode
    /// `Terminal Mode`, DV Data Mode and TNC Mode `KISS` at the port that the
    /// computer uses, and Bluetooth `Off` over Bluetooth. Without this call it is
    /// refused, and nothing is written.
    pub const fn allow_disconnect(mut self) -> Self {
        self.disconnect = true;
        self
    }

    /// Allow a text of which the operation panel can run a part as a command.
    ///
    /// The panel runs Linux, and gives the web address of a host list to a shell
    /// as it is. This was seen with [`Setting::ReflectorHostsUrl`] on firmware
    /// 1.02 and 1.03. [`Setting::RepeaterHostsUrl`] and the second address of each
    /// list are treated the same.
    ///
    /// An address of letters, digits and `-._~:/?=%+@,` is one word to a shell and
    /// needs no permission. With any other sign, such as a space, `;`, `&` or
    /// `$`, it can be more. Without this call it is refused, and nothing is
    /// written.
    ///
    /// Single quotes make one word of an address that has such a sign:
    ///
    /// ```
    /// use kenwood_tmd750::settings::{Effect, Setting};
    ///
    /// let quoted = "'https://example.com/hosts.txt?list=1&sort=name'";
    /// let change = Setting::ReflectorHostsUrl.to(quoted)?;
    /// assert_eq!(change.effect(), Some(Effect::RunsShellCommands));
    /// let _allowed = change.allow_shell_commands();
    /// # Ok::<(), kenwood_tmd750::settings::InvalidValue>(())
    /// ```
    ///
    /// Allow only a text whose commands you know: they have every right on the
    /// panel.
    pub const fn allow_shell_commands(mut self) -> Self {
        self.shell_commands = true;
        self
    }

    /// Allow whatever the value does.
    pub(crate) const fn allow_all(self) -> Self {
        self.allow_transmit()
            .allow_disconnect()
            .allow_shell_commands()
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
