//! Putting a configuration back into the radio.
//!
//! [`TmD750::restore`] and [`TmD750::restore_with`] do all of it in one call.
//! [`RestorePlan`] is the part of it that needs no radio: it compares what the
//! radio holds with what it is to hold, a backup or a `.d750` file, and lists
//! the pages to write:
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::restore::{OperatingModes, RestoreError, RestorePlan};
//!
//! fn plan(now: &Configuration, saved: &Configuration) -> Result<RestorePlan, RestoreError> {
//!     let plan = RestorePlan::new(now, saved, &[], OperatingModes::Keep)?;
//!     for kept in plan.kept() {
//!         println!("{} keeps its value", kept.field().name());
//!     }
//!     Ok(plan)
//! }
//! ```
//!
//! [`McpSession::compare_exchange_pages`] writes the pages.
//!
//! # What is restored
//!
//! What a standard backup reads: the settings of all six profiles, the
//! channels, the lists and the state of the bands. A [`MemoryPart`] is restored
//! besides when it is asked for.
//!
//! A restore never makes the radio send an APRS message. One that was being
//! sent when the configuration was saved ([`MessageState::Sending`]) keeps the
//! state that it has in the radio, and becomes
//! [`MessageState::NotAcknowledged`] when the list there does not have it.
//!
//! The settings of the operating modes ([`MenuWritePolicy::OperatingMode`])
//! keep the value that the radio has, unless [`OperatingModes::Restore`] asks
//! for them. They decide which profile is in use, what the radio transmits by
//! itself, how it connects to other devices and when it turns itself off.
//!
//! These always stay as they are in the radio:
//!
//! - The list of the recorded voice messages. The recordings are not part of a
//!   backup, so the list of another day would not fit them.
//! - The D-STAR data mode, which the keys `[F]` and `[FROM]` turn on and off.
//!   In it the radio transmits what a computer writes to the port of Menu 985.
//! - Whether the radio starts as a cross-band repeater or for wireless remote
//!   control. It does not enter programming mode then.
//!
//! The target points of the navigation stay, too, unless the positions are
//! restored with them ([`MemoryPart::PositionMemory`]): a target point is the
//! place of a position in that memory.
//!
//! [`McpSession::compare_exchange_pages`]: crate::radio::McpSession::compare_exchange_pages
//! [`MessageState::NotAcknowledged`]: super::aprs_messages::MessageState::NotAcknowledged
//! [`MessageState::Sending`]: super::aprs_messages::MessageState::Sending
//! [`TmD750::restore`]: crate::TmD750::restore
//! [`TmD750::restore_with`]: crate::TmD750::restore_with

use super::aprs_messages::AprsMessages;
use super::position::PositionMemory;
use super::{Configuration, ConfigurationError, MemoryPart, MenuFieldId, MenuWritePolicy, NotRead};
use crate::protocol::mcp::regions::menu_regions;
use crate::radio::programming::PageReplacement;
use crate::types::{Profile, Region};

#[cfg(test)]
#[path = "restore_tests.rs"]
mod tests;

/// What always stays as it is in the radio: the D-STAR data mode, the list of
/// the voice messages, and the byte for a special way to start. The other such
/// byte, 6, is in no region that is restored.
const OWN_BYTES: [Region; 3] = [
    Region::const_new(0x1A22, 0x1A23),
    Region::const_new(0x4_CE00, 0x4_CE80),
    Region::const_new(0x4_F002, 0x4_F003),
];

/// What a restore does with the settings of the operating modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OperatingModes {
    /// They keep the value that the radio has.
    #[default]
    Keep,
    /// They get the value that was saved. The radio can then transmit by itself,
    /// and a port can stop taking commands, if that was so when the
    /// configuration was saved.
    Restore,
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
    /// the `parts` that are asked for.
    ///
    /// Both have to be of the same model and type. The firmware has to be the
    /// same too, unless `saved` comes from a file: the official program writes
    /// its own version there.
    ///
    /// # Errors
    ///
    /// Returns [`RestoreError::Configuration`] for a configuration of another
    /// radio, [`RestoreError::Incomplete`] when `saved` holds less than a standard
    /// backup, [`RestoreError::NotHeld`] when it does not hold one of the `parts`,
    /// and [`RestoreError::RadioNotRead`] when `current` does not hold what is to
    /// be restored.
    pub fn new(
        current: &Configuration,
        saved: &Configuration,
        parts: &[MemoryPart],
        modes: OperatingModes,
    ) -> Result<Self, RestoreError> {
        current.check_same(saved)?;
        let mut regions = menu_regions();
        saved.require(&regions).map_err(RestoreError::Incomplete)?;
        for part in parts.iter().copied() {
            let places = part.regions();
            saved
                .require(&places)
                .map_err(|_| RestoreError::NotHeld { part })?;
            regions.extend(places);
        }
        let mut restored = current.clone();
        for region in regions {
            let place = restored
                .bytes_mut(region)
                .map_err(RestoreError::RadioNotRead)?;
            place.copy_from_slice(saved.bytes(region).map_err(RestoreError::Incomplete)?);
        }
        let mut kept_regions = OWN_BYTES.to_vec();
        if !parts.contains(&MemoryPart::PositionMemory) {
            kept_regions.extend(PositionMemory::target_regions());
        }
        for region in kept_regions {
            let own = current.bytes(region).map_err(RestoreError::RadioNotRead)?;
            let place = restored
                .bytes_mut(region)
                .map_err(RestoreError::RadioNotRead)?;
            place.copy_from_slice(own);
        }
        if parts.contains(&MemoryPart::ReceivedLists) {
            AprsMessages::stop_sending(&mut restored, current)
                .map_err(RestoreError::RadioNotRead)?;
        }
        let kept = match modes {
            OperatingModes::Keep => {
                keep_operating_modes(current, &mut restored).map_err(RestoreError::RadioNotRead)?
            }
            OperatingModes::Restore => Vec::new(),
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
    #[error("the saved configuration is not complete: {0}")]
    Incomplete(#[source] NotRead),
    /// It does not hold a part that was asked for.
    #[error("the saved configuration does not hold {part}")]
    NotHeld {
        /// The part.
        part: MemoryPart,
    },
    /// The radio was not read where it is to be changed.
    #[error("the radio was not read where it is to be changed: {0}")]
    RadioNotRead(#[source] NotRead),
}
