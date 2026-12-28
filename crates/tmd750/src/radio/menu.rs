//! Menu fields in a programming session.
//!
//! [`McpSession::read_regions`] reads the values of fields, given the
//! [region](ScopedMenuField::region) of each. [`MenuUpdatePlan`] turns new
//! values into the pages that [`McpSession::compare_exchange_menu_update`]
//! writes.
//!
//! [`McpSession::read_regions`]: super::programming::McpSession::read_regions
//! [`McpSession::compare_exchange_menu_update`]: super::programming::McpSession::compare_exchange_menu_update

use crate::error::SchemaError;
use crate::memory::MenuField;
use crate::protocol::mcp::regions;
use crate::types::{Page, Profile, Region};

pub use update::{MenuAssignment, MenuUpdateError, MenuUpdatePlan};

#[cfg(test)]
mod tests;
mod update;

/// One menu field, with the profile whose value is meant.
///
/// A field that each profile has its own value of needs a [`Profile`]. One that
/// all profiles share refuses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopedMenuField<'a> {
    field: &'a MenuField,
    profile: Option<Profile>,
    region: Region,
}

impl<'a> ScopedMenuField<'a> {
    /// Name a field and the profile whose value is meant.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::UnexpectedProfile`] or
    /// [`SchemaError::ProfileRequired`] for a profile too many or too few, and
    /// [`SchemaError::OutOfBounds`] for a field past the end of the memory.
    pub fn new(field: &'a MenuField, profile: Option<Profile>) -> Result<Self, SchemaError> {
        field.descriptor.check_profile(profile)?;
        Ok(Self {
            field,
            profile,
            region: field.descriptor.region(profile)?,
        })
    }

    /// The field.
    #[must_use]
    pub const fn field(self) -> &'a MenuField {
        self.field
    }

    /// The profile, or `None` for a field that all profiles share.
    #[must_use]
    pub const fn profile(self) -> Option<Profile> {
        self.profile
    }

    /// The bytes that hold the value.
    #[must_use]
    pub const fn region(self) -> Region {
        self.region
    }

    /// The pages that hold the value, in address order. The start-up picture has
    /// 1,000 of them, and every other field one or two.
    #[must_use]
    pub fn pages(self) -> Vec<Page> {
        regions::pages_holding(&[self.region])
    }
}
