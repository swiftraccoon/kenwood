//! The name of PM1: sixteen bytes, filled up with zeros.

use checked_newtype::checked_string_traits;

use super::{
    NoGuards, TextField, TextFieldUpdate, TextFieldUpdateError, TextValue, check_identity,
    complete_page, replace_field, sealed,
};
use crate::memory::{MenuField, menu_field};
use crate::protocol::mcp::regions::writable_page_for;
use crate::radio::Identity;
use crate::types::{PAGE_SIZE, Page};
use kenwood_schema::{CodecSpec, FieldValue, StringEncoding};

#[cfg(test)]
#[path = "pm1_tests.rs"]
mod tests;

pub(super) const FIELD_NAME: &str = "pm.PmName1";
const FIELD_ADDRESS: u32 = 323_594;
const FIELD_LENGTH: usize = 16;
const PAGE_ADDRESS: u32 = 323_584;
const RULE: &str = "1 to 16 printable ASCII bytes";

/// A name for PM1: one to sixteen printable ASCII characters. Spaces are kept.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pm1Name(String);

impl Pm1Name {
    /// The name with this text.
    ///
    /// # Errors
    ///
    /// Returns [`TextFieldUpdateError::InvalidText`] for a text that is empty or
    /// too long, or has a character that is not printable ASCII.
    pub fn new(value: &str) -> Result<Self, TextFieldUpdateError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(text: &str) -> Result<(), TextFieldUpdateError> {
        if text.is_empty()
            || text.len() > FIELD_LENGTH
            || !text
                .bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        {
            return Err(TextFieldUpdateError::InvalidText {
                field: "PM1 name",
                rule: RULE,
            });
        }
        Ok(())
    }

    /// The text, with its spaces.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(Pm1Name, TextFieldUpdateError);

impl sealed::Sealed for Pm1Name {}

impl TextValue for Pm1Name {
    fn as_str(&self) -> &str {
        &self.0
    }
}

impl TextFieldUpdate<Pm1Name, NoGuards> {
    /// The page that holds the name.
    ///
    /// # Errors
    ///
    /// Returns [`TextFieldUpdateError::UnsupportedDescriptor`] if the registry
    /// does not have the name where it is expected.
    pub fn required_page() -> Result<Page, TextFieldUpdateError> {
        supported_page(menu_field(FIELD_NAME).ok_or(TextFieldUpdateError::UnsupportedDescriptor)?)
    }

    /// Plan to replace the name `expected_current` by `desired`.
    ///
    /// `baseline` holds the bytes of [`Self::required_page`].
    ///
    /// # Errors
    ///
    /// Returns an error if the radio is none that this crate writes to, the page
    /// has not 256 bytes or holds another name than the expected one, or nothing
    /// would change.
    pub fn prepare(
        identity: &Identity,
        baseline: &[u8],
        expected_current: &Pm1Name,
        desired: &Pm1Name,
    ) -> Result<Self, TextFieldUpdateError> {
        let field = menu_field(FIELD_NAME).ok_or(TextFieldUpdateError::UnsupportedDescriptor)?;
        Self::prepare_with_field(identity, baseline, expected_current, desired, field)
    }

    fn prepare_with_field(
        identity: &Identity,
        baseline: &[u8],
        expected_current: &Pm1Name,
        desired: &Pm1Name,
        field: &MenuField,
    ) -> Result<Self, TextFieldUpdateError> {
        check_identity(identity)?;
        let page = supported_page(field)?;
        let original = complete_page(baseline)?;
        let offset = field
            .descriptor
            .address(None)
            .map_err(|_| TextFieldUpdateError::UnsupportedDescriptor)?
            .as_usize()
            - page.address().as_usize();
        let desired_page = replace_field(
            &original,
            (offset..offset + FIELD_LENGTH).into(),
            &encode_name(field, expected_current)?,
            &encode_name(field, desired)?,
            expected_current == desired,
        )?;
        Ok(Self::new(
            TextField::Pm1Name,
            identity.clone(),
            page,
            original,
            desired_page,
            Some(expected_current.clone()),
            Some(desired.clone()),
            (),
        ))
    }
}

fn supported_page(field: &MenuField) -> Result<Page, TextFieldUpdateError> {
    if field.descriptor.name != FIELD_NAME
        || field.descriptor.base != FIELD_ADDRESS
        || field.descriptor.is_per_profile()
        || field.descriptor.codec.spec()
            != (CodecSpec::FixedString {
                len: FIELD_LENGTH,
                encoding: StringEncoding::Utf8,
                padding: 0,
            })
        || field.menu != "pm"
        || field.enum_type.is_some()
        || !field.options.is_empty()
        || !field.allowed_values.is_empty()
        || field.storage_transform.is_some()
        || field.is_blob
    {
        return Err(TextFieldUpdateError::UnsupportedDescriptor);
    }
    field
        .descriptor
        .address(None)
        .ok()
        .and_then(writable_page_for)
        .filter(|page| page.address().as_u32() == PAGE_ADDRESS && page.len() == PAGE_SIZE)
        .ok_or(TextFieldUpdateError::UnsupportedDescriptor)
}

fn encode_name(
    field: &MenuField,
    name: &Pm1Name,
) -> Result<[u8; FIELD_LENGTH], TextFieldUpdateError> {
    let encoded = field
        .descriptor
        .encode(FieldValue::Text(name.as_str()))
        .map_err(|_| TextFieldUpdateError::UnsupportedDescriptor)?;
    if encoded.len() != FIELD_LENGTH {
        return Err(TextFieldUpdateError::UnsupportedDescriptor);
    }
    let mut bytes = [0; FIELD_LENGTH];
    for (index, patch) in encoded.into_iter().enumerate() {
        if index != patch.offset() || patch.mask() != u8::MAX {
            return Err(TextFieldUpdateError::UnsupportedDescriptor);
        }
        *bytes
            .get_mut(patch.offset())
            .ok_or(TextFieldUpdateError::UnsupportedDescriptor)? = patch.value();
    }
    Ok(bytes)
}
