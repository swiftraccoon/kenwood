//! The texts of the menu.

use std::{fmt, str::FromStr};

use super::{Configuration, MenuField, PatchPlanner, PatchSet, menu_field};
use crate::error::SchemaError;
use crate::types::Profile;
use kenwood_schema::{CodecSpec, DecodedFieldValue, FieldValue};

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
        match field.descriptor.codec.spec() {
            CodecSpec::FixedString { len, .. } if !field.is_blob => Ok(TextMetadata {
                field_name: field.descriptor.name,
                per_profile: field.descriptor.is_per_profile(),
                max_bytes: len,
            }),
            _ => Err(TextError::RegistryFieldNotText { setting: self }),
        }
    }

    /// The text that `memory` holds, up to its first NUL.
    ///
    /// `profile` is `None` for a text that all profiles share.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::ProfileRequired`] or
    /// [`SchemaError::UnexpectedProfile`] for a profile too few or too many,
    /// [`SchemaError::NotRead`] when the text was not read, and
    /// [`SchemaError::NotText`] for bytes that are no text.
    pub fn read(
        self,
        memory: &Configuration,
        profile: Option<Profile>,
    ) -> Result<String, TextError> {
        let descriptor = &self.field_in(profile)?.descriptor;
        match memory.field(descriptor, profile)? {
            DecodedFieldValue::Text(text) => Ok(text),
            _ => Err(TextError::RegistryFieldNotText { setting: self }),
        }
    }

    /// Check a new text and say what storing it changes in `memory`.
    ///
    /// The text is stored in the form of [`StoredText`](super::StoredText), and
    /// its length counts in that form. Nothing is cut off, and a callsign is not
    /// checked for being one. [`Setting`](crate::Setting) also knows which
    /// characters each text can have.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::read`] for the text that `memory` holds,
    /// [`SchemaError::NotText`] for a new text with a character that cannot be
    /// stored, and [`SchemaError::Codec`] for one that is too long.
    pub fn preview(
        self,
        memory: &Configuration,
        profile: Option<Profile>,
        value: &str,
    ) -> Result<TextPreview, TextError> {
        let field = self.field_in(profile)?;
        let mut planner = PatchPlanner::new();
        let _planned = planner.set_menu(field, profile, FieldValue::Text(value))?;
        Ok(TextPreview {
            setting: self,
            profile,
            before: self.read(memory, profile)?,
            after: value.to_owned(),
            patches: planner.finish()?,
        })
    }

    /// The field, if a profile is named for a text that each profile has, and
    /// none for another one.
    fn field_in(self, profile: Option<Profile>) -> Result<&'static MenuField, TextError> {
        let field = self.field()?;
        field.descriptor.check_profile(profile)?;
        Ok(field)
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
    /// How many bytes it can take. Characters up to U+00FF take one, others two.
    pub max_bytes: usize,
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

    /// The new text.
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
    /// The text was not read, is no text or too long, or a profile is missing or
    /// one too many.
    #[error(transparent)]
    Schema(#[from] SchemaError),
}
