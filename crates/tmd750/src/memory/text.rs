//! The texts of the menu.

use std::{fmt, str::FromStr};

use super::{Configuration, MenuField, PatchPlanner, PatchSet, menu_field};
use crate::error::SchemaError;
use crate::types::Profile;
use kenwood_schema::{CodecSpec, FieldValue, StringEncoding};

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;

/// A text of the menu. [`Setting`](crate::Setting) has the same texts under the
/// names of the radio.
///
/// ```
/// use kenwood_tmd750::memory::{Configuration, TextSetting};
///
/// /// Name PM1, and return the name that it had.
/// fn rename(memory: &mut Configuration) -> Result<String, Box<dyn std::error::Error>> {
///     let preview = TextSetting::PmName1.preview(memory, None, "MOBILE")?;
///     preview.patches().apply(memory)?;
///     Ok(preview.before().to_owned())
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextSetting {
    /// The name of PM1.
    PmName1,
    /// The name of PM2.
    PmName2,
    /// The name of PM3.
    PmName3,
    /// The name of PM4.
    PmName4,
    /// The name of PM5.
    PmName5,
    /// The first own callsign for Direct Mode and Terminal Mode (Menu 651).
    ///
    /// The own callsigns for other D-STAR calls are another list,
    /// [`MyCallsignList`](super::MyCallsignList).
    DvGatewayMyCallsign1,
    /// The second own callsign for Direct Mode and Terminal Mode.
    DvGatewayMyCallsign2,
    /// The third own callsign for Direct Mode and Terminal Mode.
    DvGatewayMyCallsign3,
    /// The fourth own callsign for Direct Mode and Terminal Mode.
    DvGatewayMyCallsign4,
    /// The fifth own callsign for Direct Mode and Terminal Mode.
    DvGatewayMyCallsign5,
    /// The sixth own callsign for Direct Mode and Terminal Mode.
    DvGatewayMyCallsign6,
    /// The memo of [`Self::DvGatewayMyCallsign1`].
    DvGatewayMemo1,
    /// The memo of [`Self::DvGatewayMyCallsign2`].
    DvGatewayMemo2,
    /// The memo of [`Self::DvGatewayMyCallsign3`].
    DvGatewayMemo3,
    /// The memo of [`Self::DvGatewayMyCallsign4`].
    DvGatewayMemo4,
    /// The memo of [`Self::DvGatewayMyCallsign5`].
    DvGatewayMemo5,
    /// The memo of [`Self::DvGatewayMyCallsign6`].
    DvGatewayMemo6,
    /// The first message that can be sent along with voice (Menu 611).
    DstarMessage1,
    /// The second message that can be sent along with voice.
    DstarMessage2,
    /// The third message that can be sent along with voice.
    DstarMessage3,
    /// The fourth message that can be sent along with voice.
    DstarMessage4,
    /// The fifth message that can be sent along with voice.
    DstarMessage5,
    /// The text that the radio shows when it is turned on (Menu 902).
    PowerOnMessage,
}

impl TextSetting {
    /// All of them.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::PmName1,
            Self::PmName2,
            Self::PmName3,
            Self::PmName4,
            Self::PmName5,
            Self::DvGatewayMyCallsign1,
            Self::DvGatewayMyCallsign2,
            Self::DvGatewayMyCallsign3,
            Self::DvGatewayMyCallsign4,
            Self::DvGatewayMyCallsign5,
            Self::DvGatewayMyCallsign6,
            Self::DvGatewayMemo1,
            Self::DvGatewayMemo2,
            Self::DvGatewayMemo3,
            Self::DvGatewayMemo4,
            Self::DvGatewayMemo5,
            Self::DvGatewayMemo6,
            Self::DstarMessage1,
            Self::DstarMessage2,
            Self::DstarMessage3,
            Self::DstarMessage4,
            Self::DstarMessage5,
            Self::PowerOnMessage,
        ]
    }

    /// The name for a command line, such as `pm-name-1`. [`str::parse`] takes
    /// it back.
    #[must_use]
    pub const fn key(self) -> &'static str {
        self.names().0
    }

    /// What the text can hold, from the registry.
    ///
    /// # Errors
    ///
    /// Returns [`TextError::RegistryFieldMissing`] or
    /// [`TextError::RegistryFieldNotText`] if the registry does not have the
    /// text.
    pub fn metadata(self) -> Result<TextMetadata, TextError> {
        let field = self.field()?;
        let CodecSpec::FixedString {
            len,
            encoding,
            padding,
        } = field.descriptor.codec.spec()
        else {
            return Err(TextError::RegistryFieldNotText { setting: self });
        };
        if field.is_blob {
            return Err(TextError::RegistryFieldNotText { setting: self });
        }
        Ok(TextMetadata {
            field_name: field.descriptor.name,
            per_profile: field.descriptor.is_per_profile(),
            max_bytes: len,
            encoding,
            padding,
        })
    }

    /// The text that `memory` holds, without the padding at its end.
    ///
    /// `profile` is `None` for a text that all profiles share.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::ProfileRequired`] or
    /// [`SchemaError::UnexpectedProfile`] for a profile too few or too many,
    /// [`SchemaError::NotRead`] when the text was not read, and an error for
    /// bytes that are no text and for control characters.
    pub fn read(
        self,
        memory: &Configuration,
        profile: Option<Profile>,
    ) -> Result<String, TextError> {
        let metadata = self.metadata_in(profile)?;
        let descriptor = &self.field()?.descriptor;
        let stored = memory
            .bytes(descriptor.region(profile)?)
            .map_err(|source| descriptor.not_read(source))?;
        decode(self, metadata, stored)
    }

    /// Check a new text and say what storing it changes in `memory`.
    ///
    /// The length counts in bytes of [`TextMetadata::encoding`]. Nothing is
    /// cut off, and a callsign is not checked for being one.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::read`] for the text that `memory` holds,
    /// and an error for a new text that is too long, that the encoding does
    /// not allow or that holds a control character or the padding byte.
    pub fn preview(
        self,
        memory: &Configuration,
        profile: Option<Profile>,
        value: &str,
    ) -> Result<TextPreview, TextError> {
        let metadata = self.metadata_in(profile)?;
        validate_characters(self, value)?;
        let mut planner = PatchPlanner::new();
        let _planned = planner.set_menu(self.field()?, profile, FieldValue::Text(value))?;
        Ok(TextPreview {
            setting: self,
            profile,
            before: self.read(memory, profile)?,
            after: decode(self, metadata, value.as_bytes())?,
            patches: planner.finish()?,
        })
    }

    /// The metadata, if a profile is named for a text that each profile has,
    /// and none for another one.
    fn metadata_in(self, profile: Option<Profile>) -> Result<TextMetadata, TextError> {
        self.field()?.descriptor.check_profile(profile)?;
        self.metadata()
    }

    fn field(self) -> Result<&'static MenuField, TextError> {
        menu_field(self.names().1).ok_or(TextError::RegistryFieldMissing { setting: self })
    }

    const fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::PmName1 => ("pm-name-1", "pm.PmName1"),
            Self::PmName2 => ("pm-name-2", "pm.PmName2"),
            Self::PmName3 => ("pm-name-3", "pm.PmName3"),
            Self::PmName4 => ("pm-name-4", "pm.PmName4"),
            Self::PmName5 => ("pm-name-5", "pm.PmName5"),
            Self::DvGatewayMyCallsign1 => (
                "dv-gateway-my-callsign-1",
                "dv.MyCallsignDvGatewayList[0].MyCallsignDvGateway",
            ),
            Self::DvGatewayMyCallsign2 => (
                "dv-gateway-my-callsign-2",
                "dv.MyCallsignDvGatewayList[1].MyCallsignDvGateway",
            ),
            Self::DvGatewayMyCallsign3 => (
                "dv-gateway-my-callsign-3",
                "dv.MyCallsignDvGatewayList[2].MyCallsignDvGateway",
            ),
            Self::DvGatewayMyCallsign4 => (
                "dv-gateway-my-callsign-4",
                "dv.MyCallsignDvGatewayList[3].MyCallsignDvGateway",
            ),
            Self::DvGatewayMyCallsign5 => (
                "dv-gateway-my-callsign-5",
                "dv.MyCallsignDvGatewayList[4].MyCallsignDvGateway",
            ),
            Self::DvGatewayMyCallsign6 => (
                "dv-gateway-my-callsign-6",
                "dv.MyCallsignDvGatewayList[5].MyCallsignDvGateway",
            ),
            Self::DvGatewayMemo1 => (
                "dv-gateway-memo-1",
                "dv.MyCallsignDvGatewayList[0].MemoDvGateway",
            ),
            Self::DvGatewayMemo2 => (
                "dv-gateway-memo-2",
                "dv.MyCallsignDvGatewayList[1].MemoDvGateway",
            ),
            Self::DvGatewayMemo3 => (
                "dv-gateway-memo-3",
                "dv.MyCallsignDvGatewayList[2].MemoDvGateway",
            ),
            Self::DvGatewayMemo4 => (
                "dv-gateway-memo-4",
                "dv.MyCallsignDvGatewayList[3].MemoDvGateway",
            ),
            Self::DvGatewayMemo5 => (
                "dv-gateway-memo-5",
                "dv.MyCallsignDvGatewayList[4].MemoDvGateway",
            ),
            Self::DvGatewayMemo6 => (
                "dv-gateway-memo-6",
                "dv.MyCallsignDvGatewayList[5].MemoDvGateway",
            ),
            Self::DstarMessage1 => ("dstar-message-1", "dv.MyDvMessageList[0].MyDvMessage"),
            Self::DstarMessage2 => ("dstar-message-2", "dv.MyDvMessageList[1].MyDvMessage"),
            Self::DstarMessage3 => ("dstar-message-3", "dv.MyDvMessageList[2].MyDvMessage"),
            Self::DstarMessage4 => ("dstar-message-4", "dv.MyDvMessageList[3].MyDvMessage"),
            Self::DstarMessage5 => ("dstar-message-5", "dv.MyDvMessageList[4].MyDvMessage"),
            Self::PowerOnMessage => ("power-on-message", "radio.PowerOnMessage"),
        }
    }
}

impl fmt::Display for TextSetting {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.key())
    }
}

impl FromStr for TextSetting {
    type Err = TextError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::all()
            .iter()
            .copied()
            .find(|setting| setting.key() == value)
            .ok_or_else(|| TextError::UnknownSetting {
                value: value.to_owned(),
            })
    }
}

/// What a text of the menu can hold, from [`TextSetting::metadata`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextMetadata {
    /// The name of its field in the registry.
    pub field_name: &'static str,
    /// Whether each profile has a text of its own.
    pub per_profile: bool,
    /// How many bytes it has. In UTF-8, a character takes up to four.
    pub max_bytes: usize,
    /// How it is stored. A text in [`StringEncoding::MemoryMap`] is printable
    /// ASCII.
    pub encoding: StringEncoding,
    /// The byte that fills the rest of a shorter text.
    pub padding: u8,
}

/// A text and the one to store in its place, from [`TextSetting::preview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextPreview {
    setting: TextSetting,
    profile: Option<Profile>,
    before: String,
    after: String,
    patches: PatchSet,
}

impl TextPreview {
    /// Which text it is.
    #[must_use]
    pub const fn setting(&self) -> TextSetting {
        self.setting
    }

    /// The profile, or `None` for a text that all profiles share.
    #[must_use]
    pub const fn profile(&self) -> Option<Profile> {
        self.profile
    }

    /// The text that the configuration holds.
    #[must_use]
    pub fn before(&self) -> &str {
        &self.before
    }

    /// The new text, without padding at its end.
    #[must_use]
    pub fn after(&self) -> &str {
        &self.after
    }

    /// The bytes that change.
    #[must_use]
    pub const fn patches(&self) -> &PatchSet {
        &self.patches
    }
}

/// Why a text of the menu cannot be read or replaced.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TextError {
    /// No text has this [key](TextSetting::key).
    #[error("unknown text setting {value:?}")]
    UnknownSetting {
        /// The name that was given.
        value: String,
    },
    /// The registry does not have the field.
    #[error("generated registry is missing the field for {setting}")]
    RegistryFieldMissing {
        /// The text.
        setting: TextSetting,
    },
    /// The registry has the field, but not as a text.
    #[error("generated registry does not describe {setting} as an editable fixed string")]
    RegistryFieldNotText {
        /// The text.
        setting: TextSetting,
    },
    /// The old or the new text has a control character.
    #[error("{setting} contains control character {character:?}")]
    ControlCharacter {
        /// The text.
        setting: TextSetting,
        /// The character.
        character: char,
    },
    /// The memory holds bytes that are not UTF-8.
    #[error("{setting} is not valid UTF-8: {source}")]
    InvalidUtf8 {
        /// The text.
        setting: TextSetting,
        /// What is wrong with the bytes.
        source: std::str::Utf8Error,
    },
    /// The text was not read, is too long or not allowed in its encoding, or a
    /// profile is missing or one too many.
    #[error(transparent)]
    Schema(#[from] SchemaError),
}

fn decode(setting: TextSetting, metadata: TextMetadata, bytes: &[u8]) -> Result<String, TextError> {
    let end = bytes
        .iter()
        .rposition(|byte| *byte != metadata.padding)
        .map_or(0, |index| index + 1);
    let meaningful = bytes.get(..end).unwrap_or_default();
    if metadata.encoding == StringEncoding::MemoryMap
        && let Some((offset, value)) = meaningful
            .iter()
            .copied()
            .enumerate()
            .find(|(_, byte)| !byte.is_ascii_graphic() && *byte != b' ')
    {
        return Err(SchemaError::Codec {
            field: metadata.field_name,
            source: kenwood_schema::CodecError::InvalidMemoryMapTextByte { offset, value },
        }
        .into());
    }
    let text = std::str::from_utf8(meaningful)
        .map_err(|source| TextError::InvalidUtf8 { setting, source })?;
    validate_characters(setting, text)?;
    Ok(text.to_owned())
}

fn validate_characters(setting: TextSetting, value: &str) -> Result<(), TextError> {
    if let Some(character) = value.chars().find(|character| character.is_control()) {
        return Err(TextError::ControlCharacter { setting, character });
    }
    Ok(())
}
