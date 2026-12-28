//! Putting a configuration back into the radio.
//!
//! [`TmD750::restore`] and [`TmD750::restore_with`] do all of it in one call.
//! [`RestorePlan`] is the part of it that needs no radio: it compares what the
//! radio holds with what it is to hold, a backup or a `.d750` file, and lists
//! the pages to write:
//!
//! ```
//! use kenwood_tmd750::Settings;
//! use kenwood_tmd750::memory::restore::{OperatingModes, RestoreError, RestorePlan};
//!
//! fn plan(now: &Settings, saved: &Settings) -> Result<RestorePlan, RestoreError> {
//!     let plan = RestorePlan::new(now, saved, &[], OperatingModes::Keep)?;
//!     for kept in plan.kept() {
//!         println!("{} stays at {}", kept.setting(), kept.before());
//!     }
//!     Ok(plan)
//! }
//! ```
//!
//! [`Settings::new`] makes these of a [`Configuration`], and checks that this
//! crate knows the layout of the memory.
//!
//! [`McpSession::compare_exchange_pages`] writes the pages.
//!
//! # What is restored
//!
//! What a standard backup reads: the settings of all six profiles, the
//! channels, the lists and the state of the bands. A [`MemoryPart`] is restored
//! besides when it is asked for. The Wi-Fi networks are refused when the
//! operation panel may run a password as a command
//! ([`AccessPointError::InvalidWpa2Password`]).
//!
//! A restore never makes the radio send an APRS message. One that was being
//! sent when the configuration was saved ([`MessageState::Sending`]) keeps the
//! state that it has in the radio, and becomes
//! [`MessageState::NotAcknowledged`] when the list there does not have it.
//!
//! The settings of the operating modes ([`MenuWritePolicy::OperatingMode`])
//! keep the value that the radio has, unless [`OperatingModes::Restore`] asks
//! for them. They decide which profile is in use, what the radio transmits by
//! itself, how it connects to other devices and when it turns itself off. Any
//! other setting keeps its value as well when the saved one
//! [needs a permission](crate::settings#values-that-need-a-permission). So a
//! backup that was made in APRS mode turns on neither this mode nor the
//! beacons, and a file from somebody else cannot hide commands for the
//! operation panel in an address.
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
//! [`McpSession::compare_exchange_pages`]: crate::radio::programming::McpSession::compare_exchange_pages
//! [`MessageState::NotAcknowledged`]: super::aprs_messages::MessageState::NotAcknowledged
//! [`MessageState::Sending`]: super::aprs_messages::MessageState::Sending
//! [`TmD750::restore`]: crate::TmD750::restore
//! [`TmD750::restore_with`]: crate::TmD750::restore_with

use super::aprs_messages::AprsMessages;
use super::position::PositionMemory;
use super::{
    AccessPointError, AccessPointList, Configuration, ConfigurationError, MemoryPart, MenuFieldId,
    MenuWritePolicy, NotRead,
};
use crate::protocol::mcp::regions::menu_regions;
use crate::radio::programming::PageReplacement;
use crate::settings::{Difference, Settings};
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

/// What a restore does with the settings of the operating modes, and with the
/// others whose saved value needs a permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OperatingModes {
    /// They keep the value that the radio has.
    #[default]
    Keep,
    /// They get the value that was saved. The radio can then transmit by itself, a
    /// port can stop taking commands, and the operation panel can run a part of an
    /// address as a command, if the configuration was saved so.
    Restore,
}

/// What to write so that the radio holds a saved configuration again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    replacements: Vec<PageReplacement>,
    kept: Vec<Difference>,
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
    /// [`RestoreError::AccessPoints`] when the operation panel may run a Wi-Fi
    /// password in it as a command, and [`RestoreError::RadioNotRead`] when
    /// `current` does not hold what is to be restored.
    pub fn new(
        current: &Settings,
        saved: &Settings,
        parts: &[MemoryPart],
        modes: OperatingModes,
    ) -> Result<Self, RestoreError> {
        let radio = current.configuration();
        radio.check_same(saved.configuration())?;
        let wanted = match modes {
            OperatingModes::Keep => &current.hold_back(saved),
            OperatingModes::Restore => saved.configuration(),
        };
        let mut regions = menu_regions();
        wanted.require(&regions).map_err(RestoreError::Incomplete)?;
        for part in parts.iter().copied() {
            let places = part.regions();
            wanted
                .require(&places)
                .map_err(|_| RestoreError::NotHeld { part })?;
            regions.extend(places);
        }
        let mut restored = radio.clone();
        for region in regions {
            let place = restored
                .bytes_mut(region)
                .map_err(RestoreError::RadioNotRead)?;
            place.copy_from_slice(wanted.bytes(region).map_err(RestoreError::Incomplete)?);
        }
        let mut kept_regions = OWN_BYTES.to_vec();
        if !parts.contains(&MemoryPart::PositionMemory) {
            kept_regions.extend(PositionMemory::target_regions());
        }
        for region in kept_regions {
            let own = radio.bytes(region).map_err(RestoreError::RadioNotRead)?;
            let place = restored
                .bytes_mut(region)
                .map_err(RestoreError::RadioNotRead)?;
            place.copy_from_slice(own);
        }
        if parts.contains(&MemoryPart::ReceivedLists) {
            AprsMessages::stop_sending(&mut restored, radio).map_err(RestoreError::RadioNotRead)?;
        }
        if modes == OperatingModes::Keep {
            keep_operating_modes(radio, &mut restored).map_err(RestoreError::RadioNotRead)?;
        }
        AccessPointList::check_new_passwords(radio, &restored)?;
        let replacements = radio.replacements(&restored)?;
        let kept = current.with_pages(&replacements).differences(saved);
        Ok(Self { replacements, kept })
    }

    /// The pages to write, in the order of [`Configuration::replacements`].
    #[must_use]
    pub fn replacements(&self) -> &[PageReplacement] {
        &self.replacements
    }

    /// The settings that keep their value although the saved one is another:
    /// [`Difference::before`] is the radio's and [`Difference::after`] the saved
    /// one.
    #[must_use]
    pub fn kept(&self) -> &[Difference] {
        &self.kept
    }
}

/// Give the settings of the operating modes in `restored` the values that they
/// have in `current`.
fn keep_operating_modes(
    current: &Configuration,
    restored: &mut Configuration,
) -> Result<(), NotRead> {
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
            let bytes = restored.bytes_mut(place)?.iter_mut();
            for (byte, held) in bytes.zip(current.bytes(place)?) {
                *byte = (*byte & !mask) | (held & mask);
            }
        }
    }
    Ok(())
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
    /// The operation panel may run the password of a Wi-Fi network in it as a
    /// command.
    #[error("the Wi-Fi networks of the saved configuration cannot be restored: {0}")]
    AccessPoints(#[from] AccessPointError),
    /// The radio was not read where it is to be changed.
    #[error("the radio was not read where it is to be changed: {0}")]
    RadioNotRead(#[source] NotRead),
}
