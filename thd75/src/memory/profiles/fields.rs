//! The names of profiles, and the settings that they can hold.

use std::fmt;
use std::str::FromStr;

use kenwood_schema::{DecodedFieldValue, ValueDomain};

use super::{PAGE_SIZE, ProfileError, preference_page};
use crate::memory::{MenuField, menu_field};

/// The name of a saved profile. As a text it is `home`, `mobile`, `travel` or
/// `emergency`, which may also be in upper case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum ProfileSlot {
    /// `home`.
    Home = 1,
    /// `mobile`.
    Mobile = 2,
    /// `travel`.
    Travel = 3,
    /// `emergency`. It is a name like the others and sends no alert.
    Emergency = 4,
}

impl ProfileSlot {
    /// All names.
    pub const ALL: [Self; 4] = [Self::Home, Self::Mobile, Self::Travel, Self::Emergency];

    /// The name, such as `home`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Mobile => "mobile",
            Self::Travel => "travel",
            Self::Emergency => "emergency",
        }
    }
}

impl fmt::Display for ProfileSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProfileSlot {
    type Err = ProfileError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|slot| slot.as_str().eq_ignore_ascii_case(text))
            .ok_or(ProfileError::UnknownSlot)
    }
}

/// A setting that a profile can hold. As a text it is a word such as
/// `beep-volume`, which may also be in upper case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum ProfileField {
    /// `backlight`: when the backlight is on (Menu 900).
    Backlight = 1,
    /// `backlight-timer`: seconds until it goes off (Menu 901).
    BacklightTimer = 2,
    /// `brightness`: brightness of the display (Menu 902).
    Brightness = 3,
    /// `background`: color of the background (Menu 906).
    Background = 4,
    /// `meter`: look of the meter (Menu 905).
    Meter = 5,
    /// `info-light`: what lights up at a notice (Menu 907).
    InfoLight = 6,
    /// `beep`: whether keys beep (Menu 914).
    Beep = 7,
    /// `beep-volume`: its volume (Menu 915).
    BeepVolume = 8,
    /// `voice`: when the radio speaks (Menu 916).
    Voice = 9,
    /// `voice-volume`: volume of the voice (Menu 917).
    VoiceVolume = 10,
    /// `voice-speed`: speed of the voice (Menu 918).
    VoiceSpeed = 11,
    /// `speed-distance`: units of speed and distance (Menu 970).
    SpeedDistance = 12,
    /// `altitude-rain`: units of altitude and rain (Menu 971).
    AltitudeRain = 13,
    /// `temperature`: unit of temperature (Menu 972).
    Temperature = 14,
    /// `coordinates`: how latitude and longitude are shown (Menu 973).
    Coordinates = 15,
    /// `grid`: which grid square is shown (Menu 974).
    Grid = 16,
}

impl ProfileField {
    /// All settings.
    pub const ALL: [Self; 16] = [
        Self::Backlight,
        Self::BacklightTimer,
        Self::Brightness,
        Self::Background,
        Self::Meter,
        Self::InfoLight,
        Self::Beep,
        Self::BeepVolume,
        Self::Voice,
        Self::VoiceVolume,
        Self::VoiceSpeed,
        Self::SpeedDistance,
        Self::AltitudeRain,
        Self::Temperature,
        Self::Coordinates,
        Self::Grid,
    ];

    /// The word, such as `beep-volume`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.definition().0
    }

    /// A name to show, such as `Beep volume`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        self.definition().1
    }

    /// The word, the name to show, the name in the list of menu settings and the
    /// place on the page.
    const fn definition(self) -> (&'static str, &'static str, &'static str, usize) {
        match self {
            Self::Backlight => ("backlight", "Backlight", "radio.BacklightControl", 0x60),
            Self::BacklightTimer => (
                "backlight-timer",
                "Backlight timer",
                "radio.BacklightTimer",
                0x61,
            ),
            Self::Brightness => ("brightness", "LCD brightness", "radio.LcdBrightness", 0x62),
            Self::Background => (
                "background",
                "Background color",
                "radio.BackgroundColor",
                0x65,
            ),
            Self::Meter => ("meter", "Meter style", "radio.MeterType", 0x64),
            Self::InfoLight => (
                "info-light",
                "Information backlight",
                "radio.InfoBacklight",
                0x96,
            ),
            Self::Beep => ("beep", "Beep", "radio.Beep", 0x71),
            Self::BeepVolume => ("beep-volume", "Beep volume", "radio.BeepVolume", 0x72),
            Self::Voice => ("voice", "Voice announcements", "radio.VoiceAnnounce", 0x73),
            Self::VoiceVolume => (
                "voice-volume",
                "Voice volume",
                "radio.VoiceAnnounceVolume",
                0x74,
            ),
            Self::VoiceSpeed => (
                "voice-speed",
                "Voice speed",
                "radio.VoiceGuidanceSpeed",
                0x97,
            ),
            Self::SpeedDistance => (
                "speed-distance",
                "Speed and distance",
                "radio.SpeedDistance",
                0x88,
            ),
            Self::AltitudeRain => (
                "altitude-rain",
                "Altitude and rain",
                "radio.AltitudeRain",
                0x89,
            ),
            Self::Temperature => ("temperature", "Temperature", "radio.Temperature", 0x8a),
            Self::Coordinates => (
                "coordinates",
                "Coordinate format",
                "radio.LatitudeLongitude",
                0x8b,
            ),
            Self::Grid => ("grid", "Grid square format", "radio.GridSquareFormat", 0x8c),
        }
    }

    pub(super) fn menu(self) -> Result<&'static MenuField, ProfileError> {
        let (_, _, key, index) = self.definition();
        menu_field(key)
            .filter(|menu| {
                let descriptor = menu.descriptor;
                descriptor.offset == usize::from(preference_page().as_raw()) * PAGE_SIZE + index
                    && descriptor.codec.encoded_len() == 1
            })
            .ok_or(ProfileError::UnsupportedField(self))
    }

    pub(super) fn read(self, page: &[u8; PAGE_SIZE]) -> Result<ProfileValue, ProfileError> {
        let byte = page
            .get(self.definition().3)
            .ok_or(ProfileError::UnsupportedField(self))?;
        ProfileValue::new(self, *byte)
    }
}

impl fmt::Display for ProfileField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProfileField {
    type Err = ProfileError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|field| field.as_str().eq_ignore_ascii_case(text))
            .ok_or(ProfileError::UnknownField)
    }
}

/// A value of a setting. As a text it is the value in the menu, such as `High`,
/// or the stored number if the menu has no word for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProfileValue {
    field: ProfileField,
    raw: u8,
}

impl ProfileValue {
    pub(super) fn new(field: ProfileField, raw: u8) -> Result<Self, ProfileError> {
        let value = Self { field, raw };
        let _validated = value.decode()?;
        Ok(value)
    }

    pub(super) fn decode(self) -> Result<DecodedFieldValue, ProfileError> {
        Ok(self
            .field
            .menu()?
            .descriptor
            .decode_bytes(&[self.raw], ValueDomain::Writable)?)
    }

    /// The setting.
    #[must_use]
    pub const fn field(self) -> ProfileField {
        self.field
    }

    /// The stored number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.raw
    }
}

impl fmt::Display for ProfileValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field == ProfileField::Beep {
            return f.write_str(if self.raw == 0 { "Off" } else { "On" });
        }
        if let Ok(menu) = self.field.menu()
            && let Some(label) = menu
                .option(u64::from(self.raw))
                .and_then(|option| option.label)
        {
            return f.write_str(label);
        }
        self.raw.fmt(f)
    }
}
