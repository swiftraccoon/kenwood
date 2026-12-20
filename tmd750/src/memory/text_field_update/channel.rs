//! The name of a channel: sixteen bytes, filled up with zeros.

use checked_newtype::checked_string_traits;

use super::{
    NoGuards, TextField, TextFieldUpdate, TextFieldUpdateError, TextValue, check_identity,
    complete_page, replace_field, sealed,
};
use crate::memory::channels::name_region;
use crate::protocol::mcp::regions::writable_page_for;
use crate::radio::Identity;
use crate::types::{Address, CHANNEL_NAME_SIZE, PAGE_SIZE, Page, PhysicalChannel};

#[cfg(test)]
#[path = "channel_tests.rs"]
mod tests;

pub(super) const FIELD_NAME: &str = "memory.ChannelName";
const RULE: &str = "1 to 16 printable ASCII bytes";

/// A name for a channel: one to sixteen printable ASCII characters. Spaces are
/// kept.
///
/// It is stored in sixteen bytes, filled up with zeros. A channel without a
/// name has sixteen zeros.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChannelNameText(String);

impl ChannelNameText {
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
            || text.len() > CHANNEL_NAME_SIZE
            || !text
                .bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        {
            return Err(TextFieldUpdateError::InvalidText {
                field: "channel name",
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

    /// The bytes that the radio stores.
    #[must_use]
    pub fn to_field(&self) -> [u8; CHANNEL_NAME_SIZE] {
        let mut field = [0; CHANNEL_NAME_SIZE];
        for (slot, byte) in field.iter_mut().zip(self.0.bytes()) {
            *slot = byte;
        }
        field
    }
}

checked_string_traits!(ChannelNameText, TextFieldUpdateError);

impl sealed::Sealed for ChannelNameText {}

impl TextValue for ChannelNameText {
    fn as_str(&self) -> &str {
        &self.0
    }
}

/// The stored form of a name, or of none.
fn encode_field(name: Option<&ChannelNameText>) -> [u8; CHANNEL_NAME_SIZE] {
    name.map_or([0; CHANNEL_NAME_SIZE], ChannelNameText::to_field)
}

impl TextFieldUpdate<ChannelNameText, NoGuards> {
    /// The page that holds the name of `channel`, and those of fifteen others.
    ///
    /// # Errors
    ///
    /// Returns [`TextFieldUpdateError::UnsupportedPage`] if the page is none that
    /// this crate writes.
    pub fn required_page(channel: PhysicalChannel) -> Result<Page, TextFieldUpdateError> {
        let name = Address::new(name_region(channel.index()).start());
        let page = name.ok().and_then(writable_page_for);
        page.filter(|page| page.len() == PAGE_SIZE)
            .filter(|page| page.address().as_usize().is_multiple_of(PAGE_SIZE))
            .ok_or(TextFieldUpdateError::UnsupportedPage)
    }

    /// Plan to replace the name `expected_current` of `channel` by `desired`.
    ///
    /// `baseline` holds the bytes of [`Self::required_page`]. `None` stands for
    /// no name: as `desired` it clears the name.
    ///
    /// # Errors
    ///
    /// Returns an error if the radio is none that this crate writes to, the page
    /// has not 256 bytes or holds another name than the expected one, or nothing
    /// would change.
    pub fn prepare(
        identity: &Identity,
        baseline: &[u8],
        channel: PhysicalChannel,
        expected_current: Option<&ChannelNameText>,
        desired: Option<&ChannelNameText>,
    ) -> Result<Self, TextFieldUpdateError> {
        check_identity(identity)?;
        let page = Self::required_page(channel)?;
        let original = complete_page(baseline)?;
        let name = name_region(channel.index());
        let offset = (name.start() - page.address().as_u32()) as usize;
        let desired_page = replace_field(
            &original,
            (offset..offset + CHANNEL_NAME_SIZE).into(),
            &encode_field(expected_current),
            &encode_field(desired),
            expected_current == desired,
        )?;
        Ok(Self::new(
            TextField::ChannelName(channel),
            identity.clone(),
            page,
            original,
            desired_page,
            expected_current.cloned(),
            desired.cloned(),
            (),
        ))
    }

    /// The channel whose name changes.
    #[must_use]
    pub const fn channel(&self) -> PhysicalChannel {
        match self.field {
            TextField::ChannelName(channel) => channel,
            // `prepare`, the only constructor, sets the field.
            TextField::Pm1Name | TextField::PmOffMy1Callsign => unreachable!(),
        }
    }
}
