//! Putting a configuration back into the radio.
//!
//! [`RestorePlan`] compares what the radio holds with what it is to hold, a
//! backup or a `.d750` file, and lists the pages to write:
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::restore::{RestoreError, RestorePlan};
//!
//! fn plan(now: &Configuration, saved: &Configuration) -> Result<RestorePlan, RestoreError> {
//!     let plan = RestorePlan::new(now, saved, &[])?;
//!     for kept in plan.kept() {
//!         println!("{} keeps its value", kept.field().name());
//!     }
//!     Ok(plan)
//! }
//! ```
//!
//! [`McpSession::compare_exchange_pages`] writes the pages.
//! [`UsbRadio::restore`] does all of it in one call.
//!
//! What a standard backup reads is restored: the settings of all six profiles,
//! the channels, the lists and the state of the bands. The settings of the
//! operating modes ([`MenuWritePolicy::OperatingMode`]) are an exception. They
//! decide which profile is in use, what the radio transmits by itself, how it
//! connects to other devices and when it turns itself off, and they keep the
//! value that the radio has. [`RestoreExtra`] names what can be restored
//! besides. [`UsbRadio::restore`] skips a uniform Wi-Fi list. For a backup
//! known to include an empty list use [`crate::UsbRadio::restore_with_access_points`].
//! A [`RestorePlan`] needs [`RestoreExtra::AccessPoints`] to include networks.
//!
//! [`McpSession::compare_exchange_pages`]: crate::radio::McpSession::compare_exchange_pages
//! [`UsbRadio::restore`]: crate::UsbRadio::restore

use std::fmt;

use super::{
    AccessPointList, Configuration, ConfigurationError, MenuFieldId, MenuWritePolicy, NotRead,
    PairedDeviceList, StartupPicture,
};
use crate::protocol::mcp::regions::{POSITION_MEMORY, menu_regions};
use crate::radio::programming::PageReplacement;
use crate::types::{Profile, Region};

#[cfg(test)]
#[path = "restore_tests.rs"]
mod tests;

/// What is restored only when it is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RestoreExtra {
    /// The Wi-Fi networks that the radio knows ([`AccessPointList`]).
    AccessPoints,
    /// The devices that are paired over Bluetooth ([`PairedDeviceList`]).
    PairedDevices,
    /// The stored positions ([`PositionMemory`](super::position::PositionMemory)).
    PositionMemory,
    /// The start-up picture of a profile ([`StartupPicture`]).
    StartupPicture(Profile),
    /// The settings of the operating modes, which otherwise keep the value that
    /// the radio has. [`RestorePlan::kept`] then lists none.
    OperatingModes,
}

impl RestoreExtra {
    /// Where it is in the memory, besides what a standard backup reads. The
    /// radio has to be read there too before a plan can be made.
    #[must_use]
    pub fn regions(self) -> Vec<Region> {
        match self {
            Self::AccessPoints => AccessPointList::regions(),
            Self::PairedDevices => PairedDeviceList::regions(),
            Self::PositionMemory => POSITION_MEMORY.to_vec(),
            Self::StartupPicture(profile) => StartupPicture::regions(profile),
            Self::OperatingModes => Vec::new(),
        }
    }
}

impl fmt::Display for RestoreExtra {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AccessPoints => formatter.write_str("the access points"),
            Self::PairedDevices => formatter.write_str("the paired Bluetooth devices"),
            Self::PositionMemory => formatter.write_str("the position memory"),
            Self::StartupPicture(profile) => {
                write!(formatter, "the start-up picture of {profile}")
            }
            Self::OperatingModes => formatter.write_str("the settings of the operating modes"),
        }
    }
}

/// A setting of the operating modes that keeps its value although the restored
/// configuration has another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptField {
    field: MenuFieldId,
    profile: Option<Profile>,
}

impl KeptField {
    /// The field of the menu.
    #[must_use]
    pub const fn field(self) -> MenuFieldId {
        self.field
    }

    /// The profile in which it keeps its value, or `None` for a field that all
    /// profiles share.
    #[must_use]
    pub const fn profile(self) -> Option<Profile> {
        self.profile
    }
}

/// What to write so that the radio holds a saved configuration again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    replacements: Vec<PageReplacement>,
    kept: Vec<KeptField>,
}

impl RestorePlan {
    /// Work out how a radio that holds `current` gets what `saved` holds, with
    /// the `extras` that are asked for.
    ///
    /// Both have to be of the same model and type. The firmware has to be the
    /// same too, unless `saved` comes from a file: the official program writes
    /// its own version there.
    ///
    /// # Errors
    ///
    /// Returns [`RestoreError::Configuration`] for a configuration of another
    /// radio, [`RestoreError::Incomplete`] when `saved` holds less than a
    /// standard backup, [`RestoreError::NotHeld`] when it does not hold one of
    /// the `extras`, and [`RestoreError::RadioNotRead`] when `current` does not
    /// hold what is to be restored.
    pub fn new(
        current: &Configuration,
        saved: &Configuration,
        extras: &[RestoreExtra],
    ) -> Result<Self, RestoreError> {
        current.check_same(saved)?;
        let mut regions = menu_regions();
        saved.require(&regions).map_err(RestoreError::Incomplete)?;
        for extra in extras {
            let places = extra.regions();
            saved
                .require(&places)
                .map_err(|_| RestoreError::NotHeld { extra: *extra })?;
            regions.extend(places);
        }
        let mut restored = current.clone();
        for region in regions {
            let place = restored
                .bytes_mut(region)
                .map_err(RestoreError::RadioNotRead)?;
            place.copy_from_slice(saved.bytes(region).map_err(RestoreError::Incomplete)?);
        }
        let kept = if extras.contains(&RestoreExtra::OperatingModes) {
            Vec::new()
        } else {
            keep_operating_modes(current, &mut restored).map_err(RestoreError::RadioNotRead)?
        };
        Ok(Self {
            replacements: current.replacements(&restored)?,
            kept,
        })
    }

    /// The pages to write, in the order of [`Configuration::replacements`].
    #[must_use]
    pub fn replacements(&self) -> &[PageReplacement] {
        &self.replacements
    }

    /// The settings of the operating modes for which the saved configuration
    /// has another value than the radio, and which keep the radio's.
    #[must_use]
    pub fn kept(&self) -> &[KeptField] {
        &self.kept
    }
}

/// Give the settings of the operating modes in `restored` the values that they
/// have in `current`, and list those that had another one.
fn keep_operating_modes(
    current: &Configuration,
    restored: &mut Configuration,
) -> Result<Vec<KeptField>, NotRead> {
    let mut kept = Vec::new();
    for field in MenuFieldId::ALL {
        if field.field().write_policy() != MenuWritePolicy::OperatingMode {
            continue;
        }
        let descriptor = &field.field().descriptor;
        let mask = descriptor.mask();
        let profiles: &[Option<Profile>] = if descriptor.is_per_profile() {
            &Profile::ALL.map(Some)
        } else {
            &[None]
        };
        for profile in profiles.iter().copied() {
            let place = descriptor
                .region(profile)
                .unwrap_or_else(|_| unreachable!("a field has a place in each of its profiles"));
            let mut changed = false;
            let bytes = restored.bytes_mut(place)?.iter_mut();
            for (byte, held) in bytes.zip(current.bytes(place)?) {
                changed |= (*byte ^ held) & mask != 0;
                *byte = (*byte & !mask) | (held & mask);
            }
            if changed {
                kept.push(KeptField { field, profile });
            }
        }
    }
    Ok(kept)
}

/// Why a configuration cannot be restored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RestoreError {
    /// It belongs to another radio.
    #[error(transparent)]
    Configuration(#[from] ConfigurationError),
    /// It holds less than a standard backup.
    #[error("what is to be restored is not complete: {0}")]
    Incomplete(#[source] NotRead),
    /// It does not hold an extra that was asked for.
    #[error("what is to be restored does not hold {extra}")]
    NotHeld {
        /// The extra.
        extra: RestoreExtra,
    },
    /// The radio was not read where it is to be changed.
    #[error("the radio was not read where it is to be changed: {0}")]
    RadioNotRead(#[source] NotRead),
}
