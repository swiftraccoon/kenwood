//! The values that each menu field accepts.

use super::menu_fields::MenuField;
use super::schema::{APRS_CALLSIGN, PatchPlanner};
use crate::error::SchemaError;
use crate::types::{AprsCallsign, Profile};
use kenwood_schema::{CodecSpec, DecodedFieldValue, FieldValue, validate_choices};

#[cfg(test)]
#[path = "menu_patch_tests.rs"]
mod tests;

/// Why a text is no value of a menu field.
///
/// The error does not hold the text, which can be a password.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MenuValueError {
    /// The field holds a picture or a network address, neither a number nor a
    /// text.
    #[error("{field} is a binary field; scalar menu input is not supported")]
    UnsupportedBinaryField {
        /// The name of the field.
        field: &'static str,
    },
    /// The text is no word for on or off.
    #[error("{field} requires true/false, on/off, yes/no, or 1/0")]
    InvalidBoolean {
        /// The name of the field.
        field: &'static str,
    },
    /// The text is no number, or one below 0 or from 2^64 on.
    #[error("{field} requires an unsigned decimal or 0x-prefixed integer")]
    InvalidUnsigned {
        /// The name of the field.
        field: &'static str,
    },
    /// The text is no decimal number, or one that 64 bits cannot hold.
    #[error("{field} requires a signed decimal integer")]
    InvalidSigned {
        /// The name of the field.
        field: &'static str,
    },
    /// The text is neither a number nor the label of a choice.
    #[error("{field} requires the label of a choice or its stored number")]
    UnknownOption {
        /// The name of the field.
        field: &'static str,
    },
    /// More than one choice has this label.
    #[error("{field} has more than one choice with this label; give the stored number")]
    AmbiguousOption {
        /// The name of the field.
        field: &'static str,
    },
    /// The text holds a NUL or the byte that fills the field. It would end
    /// there when it is read.
    #[error("{field} text contains a storage terminator and cannot round-trip exactly")]
    EmbeddedTerminator {
        /// The name of the field.
        field: &'static str,
    },
    /// The field cannot hold the value, or the menu does not offer it.
    #[error(transparent)]
    Schema(#[from] SchemaError),
}

impl MenuField {
    /// The stored value that `text` stands for.
    ///
    /// | Field | Accepts |
    /// |---|---|
    /// | on or off | `on`, `yes`, `true`, `1`, `off`, `no`, `false`, `0`, in capitals too |
    /// | a choice | its label, in capitals too, or its stored number |
    /// | a number | the stored number, in decimal or, unless it can be negative, after `0x` |
    /// | a text | the text as it is, with its spaces |
    ///
    /// A text that is a number is the stored number, even if a choice has it as
    /// its label. [`Setting::to`](crate::Setting::to) takes the numbers that the
    /// radio shows.
    ///
    /// ```
    /// use kenwood_schema::DecodedFieldValue;
    /// use kenwood_tmd750::memory::menu_field;
    ///
    /// let voice = menu_field("radio.RepeaterIdVoice").ok_or("no such field")?;
    /// assert_eq!(voice.parse_value("1")?, DecodedFieldValue::Unsigned(1));
    /// assert_eq!(voice.option(1).and_then(|choice| choice.label), Some("2"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`MenuValueError`] for any other text, and for a value that the
    /// field cannot hold or the menu does not offer.
    pub fn parse_value(&self, text: &str) -> Result<DecodedFieldValue, MenuValueError> {
        let field = self.descriptor.name;
        if self.is_blob || matches!(self.descriptor.codec.spec(), CodecSpec::Bytes { .. }) {
            return Err(MenuValueError::UnsupportedBinaryField { field });
        }
        let value = match self.descriptor.codec.spec() {
            CodecSpec::Bool | CodecSpec::BitBool { .. } => {
                let flag = if ["true", "on", "yes", "1"]
                    .iter()
                    .any(|alias| text.eq_ignore_ascii_case(alias))
                {
                    true
                } else if ["false", "off", "no", "0"]
                    .iter()
                    .any(|alias| text.eq_ignore_ascii_case(alias))
                {
                    false
                } else {
                    return Err(MenuValueError::InvalidBoolean { field });
                };
                DecodedFieldValue::Bool(flag)
            }
            CodecSpec::Byte { .. } | CodecSpec::BitField { .. } | CodecSpec::Unsigned { .. } => {
                DecodedFieldValue::Unsigned(self.parse_unsigned(text)?)
            }
            CodecSpec::Signed { .. } => DecodedFieldValue::Signed(
                text.parse()
                    .map_err(|_| MenuValueError::InvalidSigned { field })?,
            ),
            CodecSpec::FixedString { padding, .. } => {
                if text
                    .as_bytes()
                    .iter()
                    .any(|byte| *byte == 0 || *byte == padding)
                {
                    return Err(MenuValueError::EmbeddedTerminator { field });
                }
                DecodedFieldValue::Text(text.to_owned())
            }
            CodecSpec::Bytes { .. } => {
                return Err(MenuValueError::UnsupportedBinaryField { field });
            }
        };
        self.validate_patch_value(value.as_field_value())?;
        let _encoded = self.descriptor.encode(value.as_field_value())?;
        Ok(value)
    }

    fn parse_unsigned(&self, text: &str) -> Result<u64, MenuValueError> {
        let parsed = text
            .strip_prefix("0x")
            .or_else(|| text.strip_prefix("0X"))
            .map_or_else(|| text.parse(), |digits| u64::from_str_radix(digits, 16));
        if let Ok(value) = parsed {
            return Ok(value);
        }
        let field = self.descriptor.name;
        if self.options.is_empty() {
            return Err(MenuValueError::InvalidUnsigned { field });
        }
        let mut matching = self.options.iter().filter(|option| {
            option
                .label
                .is_some_and(|label| text.eq_ignore_ascii_case(label))
        });
        let first = matching
            .next()
            .ok_or(MenuValueError::UnknownOption { field })?;
        if matching.next().is_some() {
            return Err(MenuValueError::AmbiguousOption { field });
        }
        Ok(first.raw)
    }

    /// Check that the menu offers `value`: one of [`options`](Self::options) or
    /// [`allowed_values`](Self::allowed_values), if the field has them, and a
    /// callsign for the APRS callsign.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::Choice`] and [`SchemaError::InvalidCallsign`] for
    /// another value, and [`SchemaError::BlobNotPatchable`] for the start-up
    /// picture.
    pub fn validate_patch_value(&self, value: FieldValue<'_>) -> Result<(), SchemaError> {
        if self.is_blob {
            return Err(SchemaError::BlobNotPatchable {
                field: self.descriptor.name,
            });
        }
        self.validate_value_domain(value)
    }

    /// [`Self::validate_patch_value`] without the refusal of the start-up
    /// picture.
    pub(crate) fn validate_value_domain(&self, value: FieldValue<'_>) -> Result<(), SchemaError> {
        if self.descriptor.name == APRS_CALLSIGN
            && let FieldValue::Text(text) = value
            && AprsCallsign::new(text).is_err()
        {
            return Err(SchemaError::InvalidCallsign {
                field: self.descriptor.name,
            });
        }
        validate_choices(
            value,
            self.options.iter().map(|option| option.raw),
            self.allowed_values,
        )
        .map_err(|source| SchemaError::Choice {
            field: self.descriptor.name,
            source,
        })
    }
}

impl PatchPlanner {
    /// Add `value` for a field of the menu, as [`Self::set`] does.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`MenuField::validate_patch_value`] and of
    /// [`Self::set`].
    pub fn set_menu(
        &mut self,
        field: &MenuField,
        profile: Option<Profile>,
        value: FieldValue<'_>,
    ) -> Result<&mut Self, SchemaError> {
        field.validate_patch_value(value)?;
        self.set(&field.descriptor, profile, value)
    }
}
