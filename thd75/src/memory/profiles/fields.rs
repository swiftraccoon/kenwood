//! Stable profile keys and the exact menu fields each key may change.

use std::fmt;
use std::str::FromStr;

use kenwood_schema::{DecodedFieldValue, ValueDomain};

use super::{PAGE_SIZE, ProfileError, preference_page};
use crate::memory::{MenuField, menu_field};

/// One of four independent names for a stored set of preferences.
/// Names carry no preset radio behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum ProfileSlot {
    /// Home preferences.
    Home = 1,
    /// Mobile preferences.
    Mobile = 2,
    /// Travel preferences.
    Travel = 3,
    /// Emergency preferences. Selecting this slot sends no alert.
    Emergency = 4,
}

impl ProfileSlot {
    /// Every supported slot in file identifier order.
    pub const ALL: [Self; 4] = [Self::Home, Self::Mobile, Self::Travel, Self::Emergency];

    /// Stable lowercase name used for the profile file.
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

/// A single display, local sound or measurement preference.
/// Parsing accepts the lowercase keys from [`Self::as_str`] without
/// regard to ASCII case. Other menu fields cannot enter a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum ProfileField {
    /// Backlight control.
    Backlight = 1,
    /// Backlight duration in seconds.
    BacklightTimer = 2,
    /// LCD brightness.
    Brightness = 3,
    /// Screen background color.
    Background = 4,
    /// Meter display style.
    Meter = 5,
    /// Information backlight.
    InfoLight = 6,
    /// Local key beep.
    Beep = 7,
    /// Local beep volume.
    BeepVolume = 8,
    /// Voice announcements.
    Voice = 9,
    /// Voice announcement volume.
    VoiceVolume = 10,
    /// Voice guidance speed.
    VoiceSpeed = 11,
    /// Speed and distance units.
    SpeedDistance = 12,
    /// Altitude and rain units.
    AltitudeRain = 13,
    /// Temperature units.
    Temperature = 14,
    /// Latitude and longitude format.
    Coordinates = 15,
    /// Grid square format.
    Grid = 16,
}

impl ProfileField {
    /// All supported preferences in canonical file order. Pass a subset
    /// to capture only the corresponding settings.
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

    /// Stable key accepted by the profile parser.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.definition().0
    }

    /// Human-readable field name for a preview.
    #[must_use]
    pub const fn label(self) -> &'static str {
        self.definition().1
    }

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

/// A value in its field's writable menu domain. Display uses the catalog
/// label when available and otherwise shows the stored value.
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

    /// The field that validates this value.
    #[must_use]
    pub const fn field(self) -> ProfileField {
        self.field
    }

    /// Original stored menu code.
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
