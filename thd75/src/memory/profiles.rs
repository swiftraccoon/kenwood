//! Named local display, sound and measurement preferences.
//!
//! A profile captures only the selected menu values. The four names are
//! independent slots with no built-in settings. Profiles change neither
//! radio identity nor communications settings. They use one MCP page,
//! preserving every byte outside the selected fields.
//!
//! # Examples
//!
//! ```rust,no_run
//! use kenwood_thd75::memory::profiles::{OperatingProfile, ProfileField, ProfileSlot, ProfileStore};
//! use kenwood_thd75::{MemoryImage, Radio};
//! use kenwood_transport::Transport;
//!
//! # async fn example<T: Transport>(radio: &mut Radio<T>, backup: &MemoryImage)
//! #     -> Result<(), Box<dyn std::error::Error>> {
//! let store = ProfileStore::for_user()?;
//! let fields = [ProfileField::Brightness, ProfileField::Beep];
//! let home = OperatingProfile::capture(ProfileSlot::Home, backup, &fields)?;
//! store.save(&home)?;
//! let preview = home.preview(radio).await?;
//! for change in preview.changes() {
//!     println!("{} from {} to {}", change.field, change.before, change.after);
//! }
//! // After review, apply that exact preview. Keep the radio controls idle.
//! let _written = preview.apply_journaled(radio, &store).await?;
//! // A later process can also inspect and reverse this pending change.
//! if let Some(reviewed) = store.pending()? {
//!     let _outcome = store.rollback(radio, &reviewed).await?;
//! }
//! # Ok(())
//! # }
//! ```

use std::fmt;

use kenwood_transport::Transport;

use super::{MemoryImage, PatchPlanner, SchemaError};
use crate::protocol::programming::PAGE_SIZE;
use crate::radio::programming::{McpPageExchange, McpPageExchangeError};
use crate::recovery::RecoveryError;
use crate::types::SerialInformation;
use crate::{Error, Radio, WritableMcpPage};

mod fields;
mod storage;
mod transfer;

pub use fields::{ProfileField, ProfileSlot, ProfileValue};
pub use storage::{ProfileRollback, ProfileStore};

#[cfg(test)]
mod tests;

fn preference_page() -> WritableMcpPage {
    WritableMcpPage::new(0x10)
        .unwrap_or_else(|_| unreachable!("page 16 holds writable radio preferences"))
}

/// Profile selection, storage, preflight or programming failure.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProfileError {
    /// The supplied name has no corresponding slot.
    #[error("select home, mobile, travel or emergency")]
    UnknownSlot,
    /// The supplied key is outside the preference list.
    #[error("unknown profile field, review the available preference names")]
    UnknownField,
    /// At least one setting must be selected.
    #[error("select at least one profile preference")]
    Empty,
    /// A preference was listed more than once.
    #[error("duplicate profile preference {0}")]
    Duplicate(ProfileField),
    /// The catalog no longer matches the supported location or width.
    #[error("unsupported profile preference {0}")]
    UnsupportedField(ProfileField),
    /// A selected setting failed catalog validation or patch planning.
    #[error(transparent)]
    Schema(#[from] SchemaError),
    /// A profile was requested from a vacant slot.
    #[error("no saved {0} profile")]
    Missing(ProfileSlot),
    /// Saving would overwrite an existing profile.
    #[error("{0} already exists, review it before replacement")]
    Occupied(ProfileSlot),
    /// The selected slot no longer contains the reviewed preferences.
    #[error("saved profile changed, review it again")]
    SlotChanged,
    /// A file is malformed, truncated or uses an unknown version.
    #[error("invalid profile file, check the selected slot and backup")]
    InvalidFile,
    /// A profile change awaits resolution.
    #[error("review the pending profile change before applying another")]
    Pending,
    /// The reviewed rollback was removed or replaced.
    #[error("profile journal changed, review it again")]
    JournalChanged,
    /// The journal was created before a successful live comparison.
    #[error("page comparison incomplete, check the backup before accepting current settings")]
    Unconfirmed,
    /// Only previews obtained directly from the connected radio can be applied.
    #[error("preview the saved profile on the connected radio first")]
    LiveRequired,
    /// The radio's serial number or model differs from the preview or journal.
    #[error("profile change belongs to another radio")]
    DifferentRadio,
    /// The live page matches neither complete recorded state.
    #[error("profile page changed, compare the radio with the original backup")]
    StalePage,
    /// A private profile file could not be created, locked, read or synced.
    #[error(transparent)]
    Storage(#[from] RecoveryError),
    /// A radio check or page read failed.
    #[error(transparent)]
    Radio(#[from] Error),
    /// Comparison, journal confirmation, programming, verification or exit failed.
    #[error(transparent)]
    Exchange(#[from] McpPageExchangeError),
    /// The radio exchange failed before writing and removing its journal
    /// also failed. Inspect both errors before reconnecting.
    #[error("{exchange}. Could not remove the unused journal: {cleanup}")]
    ExchangeAndCleanup {
        /// The original radio error, including MCP exit status.
        #[source]
        exchange: Box<McpPageExchangeError>,
        /// Failure to remove the journal or sync the directory.
        cleanup: Box<RecoveryError>,
    },
}

/// A named, nonempty set of unique menu preferences in canonical field order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatingProfile {
    slot: ProfileSlot,
    values: Vec<ProfileValue>,
}

impl OperatingProfile {
    /// Capture selected preferences from a complete memory image. Unselected
    /// values are never decoded. Pass [`ProfileField::ALL`] for every setting.
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError::Empty`] or [`ProfileError::Duplicate`] for an
    /// invalid selection and [`ProfileError::Schema`] for any selected
    /// value outside its writable menu domain.
    pub fn capture(
        slot: ProfileSlot,
        image: &MemoryImage,
        fields: &[ProfileField],
    ) -> Result<Self, ProfileError> {
        Self::from_page(slot, image_page(image), selection(fields)?)
    }

    /// Capture the selected preferences in one read-only MCP session after
    /// checking the model, firmware and serial number. Saves no file.
    ///
    /// # Errors
    ///
    /// Validates the selection before I/O. Returns the errors of
    /// [`Self::capture`] or [`ProfileError::Radio`] for preflight or read
    /// failures. After cancellation during MCP, follow
    /// [`Radio::recover_from_interrupted_mcp`] before further traffic.
    pub async fn capture_live<T: Transport>(
        slot: ProfileSlot,
        radio: &mut Radio<T>,
        fields: &[ProfileField],
    ) -> Result<Self, ProfileError> {
        let fields = selection(fields)?;
        let _identity = transfer::verify(radio, None).await?;
        Self::from_page(
            slot,
            &radio.read_page(preference_page().page()).await?,
            fields,
        )
    }

    fn from_page(
        slot: ProfileSlot,
        page: &[u8; PAGE_SIZE],
        fields: Vec<ProfileField>,
    ) -> Result<Self, ProfileError> {
        let values = fields
            .into_iter()
            .map(|field| field.read(page))
            .collect::<Result<_, _>>()?;
        Ok(Self { slot, values })
    }

    /// Name of this set of preferences.
    #[must_use]
    pub const fn slot(&self) -> ProfileSlot {
        self.slot
    }

    /// Iterate over the selected fields and validated values in file order.
    pub fn values(&self) -> impl ExactSizeIterator<Item = (ProfileField, ProfileValue)> + '_ {
        self.values.iter().map(|&value| (value.field(), value))
    }

    /// Compare with an offline image. Only a live [`Self::preview`] may
    /// subsequently be applied.
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError::Schema`] if a selected current setting
    /// cannot be restored through the writable menu domain.
    pub fn plan(&self, image: &MemoryImage) -> Result<ProfilePlan, ProfileError> {
        Ok(ProfilePlan {
            identity: None,
            prepared: self.prepare(image_page(image))?,
        })
    }

    /// Check the radio identity and read the complete preference page.
    /// Keeps an independent copy for comparison before programming.
    ///
    /// # Errors
    ///
    /// Returns radio and schema errors as in [`Self::capture_live`].
    /// Cancellation during the read has the same MCP recovery requirement.
    pub async fn preview<T: Transport>(
        &self,
        radio: &mut Radio<T>,
    ) -> Result<ProfilePlan, ProfileError> {
        let identity = transfer::verify(radio, None).await?;
        let current = radio.read_page(preference_page().page()).await?;
        Ok(ProfilePlan {
            identity: Some(identity),
            prepared: self.prepare(&current)?,
        })
    }

    fn prepare(&self, original: &[u8; PAGE_SIZE]) -> Result<Prepared, ProfileError> {
        let mut planner = PatchPlanner::new();
        let mut changes = Vec::new();
        for (field, after) in self.values() {
            let before = field.read(original)?;
            if before != after {
                field
                    .menu()?
                    .plan_value(&mut planner, after.decode()?.as_field_value())?;
                changes.push(ProfileChange {
                    field,
                    before,
                    after,
                });
            }
        }
        let mut replacement = *original;
        let patches = planner.finish()?;
        let page = preference_page();
        if let Some(patch) = patches.page(page) {
            patch.apply_to_page(&mut replacement);
        }
        if patches.len() != usize::from(!changes.is_empty())
            || self
                .values()
                .any(|(field, value)| !field.read(&replacement).is_ok_and(|stored| stored == value))
        {
            return Err(ProfileError::InvalidFile);
        }
        Ok(Prepared {
            profile: self.clone(),
            changes,
            pages: [page],
            exchange: McpPageExchange::new(page, *original, replacement),
        })
    }
}

fn selection(fields: &[ProfileField]) -> Result<Vec<ProfileField>, ProfileError> {
    if fields.is_empty() {
        return Err(ProfileError::Empty);
    }
    let mut chosen = std::collections::BTreeSet::new();
    for &field in fields {
        if !chosen.insert(field) {
            return Err(ProfileError::Duplicate(field));
        }
    }
    Ok(chosen.into_iter().collect())
}

fn image_page(image: &MemoryImage) -> &[u8; PAGE_SIZE] {
    let (pages, _) = image.as_raw().as_chunks::<PAGE_SIZE>();
    pages
        .get(usize::from(preference_page().as_raw()))
        .unwrap_or_else(|| unreachable!("complete memory image includes page 16"))
}

/// One changed setting, including both values shown for review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProfileChange {
    /// Preference key.
    pub field: ProfileField,
    /// Value read from the destination.
    pub before: ProfileValue,
    /// Value selected by the profile.
    pub after: ProfileValue,
}

#[derive(Clone, PartialEq, Eq)]
struct Prepared {
    profile: OperatingProfile,
    changes: Vec<ProfileChange>,
    pages: [WritableMcpPage; 1],
    exchange: McpPageExchange,
}

impl fmt::Debug for Prepared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Prepared")
            .field("profile", &self.profile)
            .field("changes", &self.changes)
            .finish_non_exhaustive()
    }
}

/// Reviewed differences and the exact page guard for one profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePlan {
    identity: Option<SerialInformation>,
    prepared: Prepared,
}

impl ProfilePlan {
    /// Selected profile name.
    #[must_use]
    pub const fn slot(&self) -> ProfileSlot {
        self.prepared.profile.slot()
    }

    /// Identity observed during live preview. Offline plans return `None`.
    #[must_use]
    pub const fn identity(&self) -> Option<&SerialInformation> {
        self.identity.as_ref()
    }

    /// Differences in profile field order.
    #[must_use]
    pub fn changes(&self) -> &[ProfileChange] {
        &self.prepared.changes
    }

    /// Complete pages that require programming.
    #[must_use]
    pub const fn pages(&self) -> &[WritableMcpPage] {
        if self.is_empty() {
            &[]
        } else {
            &self.prepared.pages
        }
    }

    /// Whether all selected values already match.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.prepared.changes.is_empty()
    }
}
