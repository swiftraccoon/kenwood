//! New values for fields of the menu, and the pages to write for them.

use std::collections::BTreeSet;

use super::ScopedMenuField;
use crate::error::{Error, SchemaError};
use crate::memory::{
    Configuration, ConfigurationError, MenuField, MenuFieldId, MenuValueError, MenuWritePolicy,
    MenuWritePolicyError, PatchPlanner, menu_field,
};
use crate::protocol::mcp::PagePatch;
use crate::radio::Identity;
use crate::radio::programming::PageReplacement;
use crate::types::{DvGatewayMode, Page, Profile, Region};
use kenwood_schema::DecodedFieldValue;

#[cfg(test)]
mod tests;

const PM_FIELD: &str = "pm.PmSelect";
const GATEWAY_FIELD: &str = "dv.DvGatewayModeDvGateway";
const FORMAT: &str = "memory format";
/// The byte that says how the settings are stored.
const FORMAT_BYTE: Region = Region::const_new(10, 11);
/// The page of [`FORMAT_BYTE`].
const FORMAT_PAGE: Region = Region::const_new(8, 48);

/// A new value for one field of the menu, for a [`MenuUpdatePlan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuAssignment {
    selection: ScopedMenuField<'static>,
    value: DecodedFieldValue,
}

impl MenuAssignment {
    /// Give the field `name` of the registry the value that `text` stands for,
    /// as [`MenuField::parse_value`] reads it.
    ///
    /// A field that each profile has its own value of needs a profile, and one
    /// that all profiles share refuses it.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown name, a field that
    /// [`MenuField::write_policy`] excludes, a profile too many or too few, and
    /// a text that stands for no value of the field.
    pub fn new(name: &str, profile: Option<Profile>, text: &str) -> Result<Self, MenuUpdateError> {
        Self::resolved(
            menu_field(name).ok_or(MenuUpdateError::UnknownField)?,
            profile,
            text,
        )
    }

    /// [`Self::new`] for a field that is named by a constant.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::new`], except the one for an unknown name.
    pub fn for_field(
        id: MenuFieldId,
        profile: Option<Profile>,
        text: &str,
    ) -> Result<Self, MenuUpdateError> {
        Self::resolved(id.field(), profile, text)
    }

    fn resolved(
        field: &'static MenuField,
        profile: Option<Profile>,
        text: &str,
    ) -> Result<Self, MenuUpdateError> {
        let policy = field.write_policy();
        if policy != MenuWritePolicy::Ordinary {
            return Err(MenuUpdateError::NotOrdinary {
                field: field.descriptor.name,
                policy,
            });
        }
        let selection = ScopedMenuField::new(field, profile)?;
        let value = field.parse_value(text)?;
        field.validate_ordinary_value(value.as_field_value())?;
        Ok(Self { selection, value })
    }

    /// The field and the profile.
    #[must_use]
    pub const fn selection(&self) -> ScopedMenuField<'static> {
        self.selection
    }

    /// The field.
    #[must_use]
    pub const fn field(&self) -> &'static MenuField {
        self.selection.field()
    }

    /// The profile, or `None` for a field that all profiles share.
    #[must_use]
    pub const fn profile(&self) -> Option<Profile> {
        self.selection.profile()
    }

    /// The new value, as it is stored.
    #[must_use]
    pub const fn value(&self) -> &DecodedFieldValue {
        &self.value
    }
}

/// The pages to write for new values of some fields of the menu.
///
/// ```
/// use kenwood_tmd750::memory::MenuFieldId;
/// use kenwood_tmd750::{Configuration, MenuAssignment, MenuUpdateError, MenuUpdatePlan, Profile};
///
/// /// Name PM2, and turn an equalizer on in PM Off.
/// fn plan(memory: &Configuration) -> Result<MenuUpdatePlan, MenuUpdateError> {
///     let equalizer = MenuFieldId::RADIO_TX_EQUALIZER_FM_NFM;
///     MenuUpdatePlan::new(memory, vec![
///         MenuAssignment::new("pm.PmName2", None, "BASE")?,
///         MenuAssignment::for_field(equalizer, Some(Profile::PmOff), "on")?,
///     ])
/// }
/// ```
///
/// [`McpSession::compare_exchange_menu_update`] writes the plan, after a
/// comparison of all its pages with the radio.
///
/// Three of them are there for the comparison, even if no field in them
/// changes: the one with the format of the memory, the one with the profile in
/// use, and the one that says whether DV Gateway is on in that profile.
///
/// To change settings by the names that the radio shows, use
/// [`UsbRadio::change_settings`], which does all of this in one call.
///
/// [`McpSession::compare_exchange_menu_update`]: crate::radio::McpSession::compare_exchange_menu_update
/// [`UsbRadio::change_settings`]: crate::UsbRadio::change_settings
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuUpdatePlan {
    identity: Identity,
    assignments: Vec<MenuAssignment>,
    replacements: Vec<PageReplacement>,
}

impl MenuUpdatePlan {
    /// Plan the change of what was read of a radio's memory.
    ///
    /// A field that has its new value already is compared and not written.
    ///
    /// # Errors
    ///
    /// Returns an error if this crate does not write to the radio, `assignments`
    /// is empty or has two values for one field of a profile, a page that the
    /// plan needs was not read, the memory has another format than 0, or DV
    /// Gateway is on in the profile in use.
    pub fn new(
        memory: &Configuration,
        assignments: Vec<MenuAssignment>,
    ) -> Result<Self, MenuUpdateError> {
        let identity = memory.identity();
        if !identity.is_write_target() {
            return Err(MenuUpdateError::UnsupportedIdentity {
                actual: identity.clone(),
            });
        }
        if assignments.is_empty() {
            return Err(MenuUpdateError::EmptyAssignments);
        }
        let mut seen = BTreeSet::new();
        let mut planner = PatchPlanner::new();
        for assignment in &assignments {
            let field = assignment.field();
            let profile = assignment.profile();
            if !seen.insert((field.descriptor.name, profile)) {
                return Err(MenuUpdateError::DuplicateAssignment {
                    field: field.descriptor.name,
                    profile,
                });
            }
            field.validate_ordinary_value(assignment.value.as_field_value())?;
            let _planned = planner.set_menu(field, profile, assignment.value.as_field_value())?;
        }
        let mut relied_on = guard_pages(memory)?;
        let patches = planner.finish()?;
        relied_on.extend(patches.pages().iter().map(PagePatch::page));
        let mut changed = memory.clone();
        patches
            .apply(&mut changed)
            .map_err(ConfigurationError::from)?;
        Ok(Self {
            identity: identity.clone(),
            assignments,
            replacements: memory.guarded_replacements(&changed, relied_on)?,
        })
    }

    /// The radio that the memory was read from.
    #[must_use]
    pub const fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The new values, in the order in which they were given.
    #[must_use]
    pub fn assignments(&self) -> &[MenuAssignment] {
        &self.assignments
    }

    /// The pages with their old and new bytes, in address order. Those that are
    /// only compared have the same bytes twice.
    #[must_use]
    pub fn replacements(&self) -> &[PageReplacement] {
        &self.replacements
    }

    /// Refuse a radio other than the one that the memory was read from.
    pub(crate) fn validate_identity(&self, actual: &Identity) -> Result<(), MenuUpdateError> {
        if actual == &self.identity {
            Ok(())
        } else {
            Err(MenuUpdateError::IdentityMismatch {
                expected: self.identity.clone(),
                actual: actual.clone(),
            })
        }
    }
}

/// The pages that say whether the menu can be changed, after a check that it
/// can.
fn guard_pages(memory: &Configuration) -> Result<Vec<Page>, MenuUpdateError> {
    let format = memory.array(FORMAT_BYTE);
    let [format] = format.map_err(|source| SchemaError::NotRead {
        field: FORMAT,
        source,
    })?;
    if format != 0 {
        return Err(MenuUpdateError::MemoryFormat { actual: format });
    }
    let pm = guard_selection(PM_FIELD, None)?;
    let raw = unsigned_guard(memory, pm)?;
    let active = u8::try_from(raw)
        .ok()
        .and_then(|index| Profile::try_from(index).ok())
        .ok_or(MenuUpdateError::PmSelection { actual: raw })?;
    let gateway = guard_selection(GATEWAY_FIELD, Some(active))?;
    let raw = unsigned_guard(memory, gateway)?;
    let actual =
        DvGatewayMode::from(
            u8::try_from(raw).map_err(|_| MenuUpdateError::GuardDescriptor {
                field: GATEWAY_FIELD,
            })?,
        );
    if actual != DvGatewayMode::Off {
        return Err(MenuUpdateError::GatewayMode {
            profile: active,
            actual,
        });
    }
    let mut pages = FORMAT_PAGE.pages();
    pages.extend(pm.pages());
    pages.extend(gateway.pages());
    Ok(pages)
}

fn guard_selection(
    name: &'static str,
    profile: Option<Profile>,
) -> Result<ScopedMenuField<'static>, MenuUpdateError> {
    let field = menu_field(name).ok_or(MenuUpdateError::GuardDescriptor { field: name })?;
    Ok(ScopedMenuField::new(field, profile)?)
}

fn unsigned_guard(
    memory: &Configuration,
    selection: ScopedMenuField<'_>,
) -> Result<u64, MenuUpdateError> {
    let descriptor = &selection.field().descriptor;
    match memory.field(descriptor, selection.profile())? {
        DecodedFieldValue::Unsigned(raw) => Ok(raw),
        _ => Err(MenuUpdateError::GuardDescriptor {
            field: descriptor.name,
        }),
    }
}

/// Why a field of the menu does not get a new value.
///
/// The error does not hold the text of the value, which can be a password.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MenuUpdateError {
    /// The registry has no field with this name.
    #[error("unknown menu field; select a registered field name")]
    UnknownField,
    /// A [`MenuUpdatePlan`] does not change this field.
    #[error("{field} cannot use ordinary menu updates: {policy:?}")]
    NotOrdinary {
        /// The name of the field.
        field: &'static str,
        /// Why it is not changed.
        policy: MenuWritePolicy,
    },
    /// The plan would change nothing: no value was given.
    #[error("menu updates require at least one field assignment")]
    EmptyAssignments,
    /// Two values were given for one field of a profile. They may be equal.
    #[error(
        "menu update assigns {field} twice{}",
        .profile.map_or_else(String::new, |profile| format!(" in {profile}"))
    )]
    DuplicateAssignment {
        /// The name of the field.
        field: &'static str,
        /// The profile, or `None` for a field that all profiles share.
        profile: Option<Profile>,
    },
    /// This crate does not write to the radio that the memory was read from.
    #[error("menu updates require TM-D750 firmware 1.02 and type K,2,1")]
    UnsupportedIdentity {
        /// The radio.
        actual: Identity,
    },
    /// The radio in the session is another one than the memory was read from.
    #[error("current menu-update identity differs from the captured identity")]
    IdentityMismatch {
        /// The radio that the memory was read from.
        expected: Identity,
        /// The radio in the session.
        actual: Identity,
    },
    /// The registry does not have the profile in use or DV Gateway Mode in the
    /// form that is expected.
    #[error("menu guard {field} has an unsupported descriptor")]
    GuardDescriptor {
        /// The name of the field.
        field: &'static str,
    },
    /// The memory has a format that this crate does not know.
    #[error("menu updates require memory-format byte zero, got {actual}")]
    MemoryFormat {
        /// The format.
        actual: u8,
    },
    /// The number of the profile in use stands for none of the six.
    #[error("menu updates require a valid active PM, got selector {actual}")]
    PmSelection {
        /// The number.
        actual: u64,
    },
    /// DV Gateway is on in the profile in use.
    #[error("menu updates require Gateway Off in {profile}, got {actual}")]
    GatewayMode {
        /// The profile in use.
        profile: Profile,
        /// The mode of DV Gateway.
        actual: DvGatewayMode,
    },
    /// The text stands for no value of the field.
    #[error(transparent)]
    Value(#[from] MenuValueError),
    /// A [`MenuUpdatePlan`] does not give the field this value.
    #[error(transparent)]
    Policy(#[from] MenuWritePolicyError),
    /// There is a profile too many or too few, or the memory format, the profile
    /// in use or its DV Gateway Mode was not read.
    #[error(transparent)]
    Schema(#[from] SchemaError),
    /// A page that the plan needs was not read.
    #[error(transparent)]
    Configuration(#[from] ConfigurationError),
    /// The radio did not read or write a page, or a page has changed.
    #[error(transparent)]
    Operation(#[from] Error),
}
