//! Sets of display, sound and unit settings, to switch the radio between them.
//!
//! An [`OperatingProfile`] holds one or more of the 16 settings in
//! [`ProfileField`]. A [`ProfileStore`] saves four of them, under the names
//! `home`, `mobile`, `travel` and `emergency`. These are only names: none comes
//! with settings, and `emergency` sends no alert.
//!
//! 1. [`OperatingProfile::capture`] takes the settings from a backup,
//!    [`OperatingProfile::capture_live`] from the radio.
//! 2. [`ProfileStore::save`] saves them.
//! 3. [`OperatingProfile::preview`] compares them with the radio.
//! 4. [`ProfilePlan::apply_journaled`] writes those that differ.
//! 5. [`ProfileStore::rollback`] brings the old settings back, or
//!    [`ProfileStore::accept`] keeps the new ones. Until then no other profile
//!    can be applied.
//!
//! ```rust,no_run
//! use kenwood_thd75::memory::profiles::{OperatingProfile, ProfileField, ProfileSlot, ProfileStore};
//! use kenwood_thd75::{MemoryImage, Radio};
//! use kenwood_transport::Transport;
//!
//! # async fn example<T: Transport>(radio: &mut Radio<T>) -> Result<(), Box<dyn std::error::Error>> {
//! let backup = MemoryImage::open("radio.d75")?;
//! let fields = [ProfileField::Brightness, ProfileField::Beep];
//! let home = OperatingProfile::capture(ProfileSlot::Home, &backup, &fields)?;
//! let store = ProfileStore::for_user()?;
//! store.save(&home)?;
//!
//! let plan = home.preview(radio).await?;
//! for change in plan.changes() {
//!     println!("{}: {} -> {}", change.field.label(), change.before, change.after);
//! }
//! let written = plan.apply_journaled(radio, &store).await?;
//!
//! // This takes the change back, also after a restart of the program.
//! if let Some(pending) = store.pending()? {
//!     let outcome = store.rollback(radio, &pending).await?;
//! }
//! # Ok(())
//! # }
//! ```
//!
//! All 16 settings stand in the page `0x10` of the memory. A change writes this
//! page and keeps everything else on it. Charge the battery and save a full
//! backup before the first change.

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

/// The page of the memory that holds all settings of profiles.
fn preference_page() -> WritableMcpPage {
    WritableMcpPage::new(0x10)
        .unwrap_or_else(|_| unreachable!("page 16 holds writable radio preferences"))
}

/// Why a profile cannot be made, saved, applied or taken back.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProfileError {
    /// A text is no [`ProfileSlot`].
    #[error("the profiles are called home, mobile, travel and emergency")]
    UnknownSlot,
    /// A text is no [`ProfileField`].
    #[error("a profile has no such setting")]
    UnknownField,
    /// No setting is chosen.
    #[error("choose at least one setting for the profile")]
    Empty,
    /// A setting is chosen twice.
    #[error("the setting {0} occurs twice")]
    Duplicate(ProfileField),
    /// The setting stands at another address or has another size than profiles
    /// expect.
    #[error("the setting {0} is not where profiles expect it")]
    UnsupportedField(ProfileField),
    /// A stored number is no value of its menu.
    #[error(transparent)]
    Schema(#[from] SchemaError),
    /// There is no profile under this name.
    #[error("no profile is saved as {0}")]
    Missing(ProfileSlot),
    /// There is a profile under this name already.
    #[error("a profile is already saved as {0}")]
    Occupied(ProfileSlot),
    /// The saved profile is another one than the one given.
    #[error("the saved profile has changed meanwhile; look at it again")]
    SlotChanged,
    /// A file is damaged, cut off or of another version.
    #[error("the file of the profile, or of the last change, cannot be read")]
    InvalidFile,
    /// An earlier change waits for [`ProfileStore::rollback`] or
    /// [`ProfileStore::accept`].
    #[error("the last change by a profile is still open; take it back or accept it first")]
    Pending,
    /// The file of the change is gone or is another one than the one given.
    #[error("the file of the change is gone or has changed meanwhile; look at it again")]
    JournalChanged,
    /// The program ended before the page was compared with the radio, so there is
    /// nothing to bring back. Look at the settings of the radio, then call
    /// [`ProfileStore::accept`].
    #[error(
        "the change stopped before anything was written, so there is nothing to take back; look \
         at the settings of the radio, then accept them"
    )]
    Unconfirmed,
    /// The plan comes from an image. Only a plan from [`OperatingProfile::preview`]
    /// can be applied.
    #[error("compare the profile with the connected radio first")]
    LiveRequired,
    /// The radio has another serial number or model code.
    #[error("the change was made on another radio")]
    DifferentRadio,
    /// The page in the radio is neither as before nor as after the change. Compare
    /// the radio with a backup.
    #[error(
        "the radio has neither the old nor the new settings of the change; compare it with a \
         backup"
    )]
    StalePage,
    /// A file cannot be made, locked, read or synced.
    #[error(transparent)]
    Storage(#[from] RecoveryError),
    /// The radio did not answer who it is, has another firmware, or the page could
    /// not be read.
    #[error(transparent)]
    Radio(#[from] Error),
    /// Comparing or writing the page failed, or the exit from programming mode.
    #[error(transparent)]
    Exchange(#[from] McpPageExchangeError),
    /// Nothing was written, and the file of the change could not be removed.
    #[error("{exchange}; the file of the change cannot be removed: {cleanup}")]
    ExchangeAndCleanup {
        /// Why nothing was written.
        #[source]
        exchange: Box<McpPageExchangeError>,
        /// Why the file could not be removed.
        cleanup: Box<RecoveryError>,
    },
}

/// Settings to apply together, with the name under which they are saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatingProfile {
    slot: ProfileSlot,
    values: Vec<ProfileValue>,
}

impl OperatingProfile {
    /// Takes the settings `fields` from an image. [`ProfileField::ALL`] takes
    /// all 16. Settings that `fields` does not name are not read.
    ///
    /// # Errors
    ///
    /// [`ProfileError::Empty`] if `fields` is empty, [`ProfileError::Duplicate`] if
    /// it names a setting twice and [`ProfileError::Schema`] if a stored number is
    /// no value of its menu.
    pub fn capture(
        slot: ProfileSlot,
        image: &MemoryImage,
        fields: &[ProfileField],
    ) -> Result<Self, ProfileError> {
        Self::from_page(slot, image_page(image), selection(fields)?)
    }

    /// Takes the settings `fields` from the radio. It checks model and firmware and
    /// reads one page in programming mode. It saves no file.
    ///
    /// # Errors
    ///
    /// As for [`capture`](Self::capture), and [`ProfileError::Radio`] if the radio
    /// has another firmware or the page cannot be read.
    ///
    /// If the future is dropped, call [`Radio::recover_from_interrupted_mcp`]
    /// before anything else.
    pub async fn capture_live<T: Transport>(
        slot: ProfileSlot,
        radio: &mut Radio<T>,
        fields: &[ProfileField],
    ) -> Result<Self, ProfileError> {
        let fields = selection(fields)?;
        let _identity = transfer::verify(radio, None).await?;
        Self::from_page(
            slot,
            &radio.read_memory_page(preference_page().page()).await?,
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

    /// The name of the profile.
    #[must_use]
    pub const fn slot(&self) -> ProfileSlot {
        self.slot
    }

    /// The settings with their values, in the order of [`ProfileField::ALL`].
    pub fn values(&self) -> impl ExactSizeIterator<Item = (ProfileField, ProfileValue)> + '_ {
        self.values.iter().map(|&value| (value.field(), value))
    }

    /// Compares the profile with an image. The result only shows the differences;
    /// to apply a profile, use [`preview`](Self::preview).
    ///
    /// # Errors
    ///
    /// [`ProfileError::Schema`] if a stored number in the image is no value of its
    /// menu.
    pub fn plan(&self, image: &MemoryImage) -> Result<ProfilePlan, ProfileError> {
        Ok(ProfilePlan {
            identity: None,
            prepared: self.prepare(image_page(image))?,
        })
    }

    /// Compares the profile with the radio. It checks model and firmware, asks for
    /// the serial number and reads one page in programming mode.
    ///
    /// # Errors
    ///
    /// [`ProfileError::Radio`] if the radio has another firmware or the page cannot
    /// be read, [`ProfileError::Schema`] if a stored number in the radio is no
    /// value of its menu.
    ///
    /// If the future is dropped, call [`Radio::recover_from_interrupted_mcp`]
    /// before anything else.
    pub async fn preview<T: Transport>(
        &self,
        radio: &mut Radio<T>,
    ) -> Result<ProfilePlan, ProfileError> {
        let identity = transfer::verify(radio, None).await?;
        let current = radio.read_memory_page(preference_page().page()).await?;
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

/// The settings in ascending order, each once.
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

/// The page of an image that holds the settings.
fn image_page(image: &MemoryImage) -> &[u8; PAGE_SIZE] {
    let (pages, _) = image.as_raw().as_chunks::<PAGE_SIZE>();
    pages
        .get(usize::from(preference_page().as_raw()))
        .unwrap_or_else(|| unreachable!("complete memory image includes page 16"))
}

/// A setting that a profile changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProfileChange {
    /// The setting.
    pub field: ProfileField,
    /// Its value in the radio.
    pub before: ProfileValue,
    /// Its value in the profile.
    pub after: ProfileValue,
}

/// A profile, compared with the page of an image or a radio.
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

/// What a profile changes. [`OperatingProfile::preview`] makes one that can be
/// applied, [`OperatingProfile::plan`] one to look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePlan {
    identity: Option<SerialInformation>,
    prepared: Prepared,
}

impl ProfilePlan {
    /// The name of the profile.
    #[must_use]
    pub const fn slot(&self) -> ProfileSlot {
        self.prepared.profile.slot()
    }

    /// Serial number and model code of the radio, or `None` if the plan comes from
    /// an image.
    #[must_use]
    pub const fn identity(&self) -> Option<&SerialInformation> {
        self.identity.as_ref()
    }

    /// The settings that change, in the order of [`ProfileField::ALL`].
    #[must_use]
    pub fn changes(&self) -> &[ProfileChange] {
        &self.prepared.changes
    }

    /// The page that will be written, or none if nothing changes.
    #[must_use]
    pub const fn pages(&self) -> &[WritableMcpPage] {
        if self.is_empty() {
            &[]
        } else {
            &self.prepared.pages
        }
    }

    /// Whether nothing changes.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.prepared.changes.is_empty()
    }
}
