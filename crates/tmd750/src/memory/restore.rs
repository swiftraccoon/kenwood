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
//! Some settings keep the value that the radio has, unless
//! [`OperatingModes::Restore`] asks for them: those that decide which profile
//! is in use, what the radio transmits by itself, how it connects to other
//! devices and when it turns itself off. [`Setting::is_kept_by_restore`] tells
//! which they are. Any other setting keeps its value as well when the saved one
//! [needs a permission](crate::settings#values-that-need-a-permission), or is
//! an unknown text of a setting that has texts which need one. So a backup that
//! was made in APRS mode does not turn this mode on, one from before does not
//! turn it off, and a file from somebody else cannot hide commands for the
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
//! - The type of the radio. This crate writes only to those that it knows.
//! - A setting for which the backup or the file has a number that is no value
//!   of it. A file has no checksum, so a damaged one can hold one, and a
//!   command that reads it fails.
//! - The control band, the PTT band and whether the display shows one band or
//!   both, in a profile for which one of the three is damaged in this way, or
//!   for which the display would hide the PTT band. The radio stops answering
//!   when it is to transmit there. They also stay while Direct Mode or Terminal
//!   Mode (Menu 650) does, which needs band A. The display is no setting, so
//!   [`RestorePlan::kept_displays`] tells where it stays.
//! - A key lock that is neither on nor off in a backup. A radio that finds such
//!   a byte when it starts resets PM 1 to PM 5. In a file it counts as off,
//!   because Kenwood's program does not store the key lock.
//! - Which item of the menu was selected last in each profile. For one of the
//!   numbers there, the radio makes a partial reset when it starts.
//!
//! The target points of the navigation stay, too, unless the positions are
//! restored with them ([`MemoryPart::PositionMemory`]): a target point is the
//! place of a position in that memory.
//!
//! [`Configuration`]: super::Configuration
//! [`McpSession::compare_exchange_pages`]: crate::radio::programming::McpSession::compare_exchange_pages
//! [`MessageState::NotAcknowledged`]: super::aprs_messages::MessageState::NotAcknowledged
//! [`MessageState::Sending`]: super::aprs_messages::MessageState::Sending
//! [`Setting::is_kept_by_restore`]: crate::Setting::is_kept_by_restore
//! [`TmD750::restore`]: crate::TmD750::restore
//! [`TmD750::restore_with`]: crate::TmD750::restore_with

use super::aprs_messages::AprsMessages;
use super::configuration::{FIXED_BYTES, last_menu_item};
use super::position::PositionMemory;
use super::{AccessPointError, AccessPointList, ConfigurationError, MemoryPart, NotRead};
use crate::protocol::mcp::regions::menu_regions;
use crate::radio::programming::PageReplacement;
use crate::settings::{Difference, Settings};
use crate::types::{Profile, Region};

#[cfg(test)]
#[path = "restore_tests.rs"]
mod tests;

/// What always stays as it is in the radio besides the [`FIXED_BYTES`] and the
/// [`last_menu_item`]: the D-STAR data mode and the list of the voice messages.
/// Another byte for a special way to start, 6, is in no region that is
/// restored.
const OWN_BYTES: [Region; 2] = [
    Region::const_new(0x1A22, 0x1A23),
    Region::const_new(0x4_CE00, 0x4_CE80),
];

/// What a restore does with the settings that it
/// [keeps](crate::Setting::is_kept_by_restore), and with the others whose saved
/// value needs a permission.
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
    kept_displays: Vec<Profile>,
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
        let wanted = current.hold_back(saved, modes);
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
        let mut kept_regions = [OWN_BYTES, FIXED_BYTES].concat();
        kept_regions.extend(Profile::ALL.map(last_menu_item));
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
        AccessPointList::check_new_passwords(radio, &restored)?;
        let replacements = radio.replacements(&restored)?;
        let after = current.with_pages(&replacements);
        Ok(Self {
            replacements,
            kept: after.differences(saved),
            kept_displays: after.other_displays(saved),
        })
    }

    /// The pages to write, in the order of
    /// [`Configuration::replacements`](super::Configuration::replacements).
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

    /// The profiles whose display goes on showing both bands, or one, although it
    /// is not so in the saved configuration.
    #[must_use]
    pub fn kept_displays(&self) -> &[Profile] {
        &self.kept_displays
    }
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
