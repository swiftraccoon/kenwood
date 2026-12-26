//! What a backup holds only when it is asked for.
//!
//! A standard backup has the settings, the channels and the lists that a user
//! edits. The rest is named with a [`MemoryPart`]:
//!
//! ```no_run
//! use kenwood_tmd750::UsbRadio;
//! use kenwood_tmd750::memory::MemoryPart;
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let parts = [MemoryPart::AccessPoints, MemoryPart::PositionMemory];
//! let mut radio = UsbRadio::find()?;
//! let _saved = radio.back_up_with("whole.d750", &parts).await?;
//! // Later, to put it all back:
//! let report = radio
//!     .restore_with("before.d750", "whole.d750", &parts)
//!     .await?;
//! println!("{report}");
//! # Ok(())
//! # }
//! ```

use std::fmt;

use super::aprs_messages::AprsMessages;
use super::aprs_stations::AprsStations;
use super::rx_history::RxHistory;
use super::tx_history::{LinkHistory, TxHistory};
use super::{AccessPointList, PairedDeviceList, StartupPicture};
use crate::protocol::mcp::regions::{POSITION_MEMORY, pages_holding};
use crate::types::{Page, Profile, Region};

#[cfg(test)]
#[path = "part_tests.rs"]
mod tests;

/// A part of the memory that a backup has only on request.
///
/// `Display` names it as in a sentence: `the position memory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoryPart {
    /// The Wi-Fi networks that the radio knows ([`AccessPointList`]). A file
    /// with this part holds their passwords as plain text.
    AccessPoints,
    /// The devices that are paired over Bluetooth ([`PairedDeviceList`]).
    PairedDevices,
    /// The stored GPS positions ([`PositionMemory`](super::position::PositionMemory)).
    PositionMemory,
    /// The start-up picture of a profile ([`StartupPicture`]). Only the longer
    /// file of the official program has room for it
    /// ([`D750Layout::Program`](crate::file::D750Layout::Program)).
    StartupPicture(Profile),
    /// The lists that the radio fills by itself: the APRS stations
    /// ([`AprsStations`]) and messages ([`AprsMessages`]), the received
    /// ([`RxHistory`]) and sent ([`TxHistory`]) D-STAR calls, and the reflectors
    /// that it was linked to ([`LinkHistory`]).
    ///
    /// They can be read and saved. No restore puts them back.
    ReceivedLists,
}

impl MemoryPart {
    /// All parts, in the order in which they are read.
    pub const ALL: [Self; 10] = [
        Self::AccessPoints,
        Self::PairedDevices,
        Self::PositionMemory,
        Self::ReceivedLists,
        Self::StartupPicture(Profile::PmOff),
        Self::StartupPicture(Profile::Pm1),
        Self::StartupPicture(Profile::Pm2),
        Self::StartupPicture(Profile::Pm3),
        Self::StartupPicture(Profile::Pm4),
        Self::StartupPicture(Profile::Pm5),
    ];

    /// Where it is in the memory. A standard backup has none of these regions.
    #[must_use]
    pub fn regions(self) -> Vec<Region> {
        match self {
            Self::AccessPoints => AccessPointList::regions(),
            Self::PairedDevices => PairedDeviceList::regions(),
            Self::PositionMemory => POSITION_MEMORY.to_vec(),
            Self::StartupPicture(profile) => StartupPicture::regions(profile),
            Self::ReceivedLists => [
                AprsStations::regions(),
                AprsMessages::regions(),
                RxHistory::regions(),
                TxHistory::regions(),
                LinkHistory::regions(),
            ]
            .concat(),
        }
    }

    /// The pages in which a programming session reads it, in address order.
    #[must_use]
    pub fn pages(self) -> Vec<Page> {
        pages_holding(&self.regions())
    }

    /// Whether a restore can put it back, which is true for all parts but
    /// [`Self::ReceivedLists`].
    #[must_use]
    pub const fn is_restorable(self) -> bool {
        !matches!(self, Self::ReceivedLists)
    }
}

impl fmt::Display for MemoryPart {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::AccessPoints => "the Wi-Fi networks",
            Self::PairedDevices => "the paired Bluetooth devices",
            Self::PositionMemory => "the position memory",
            Self::ReceivedLists => "the received stations, messages and calls",
            Self::StartupPicture(profile) => {
                return write!(formatter, "the start-up picture of {profile}");
            }
        })
    }
}

/// The word for each part in the note, but for the pictures.
const WORDS: [(MemoryPart, &str); 4] = [
    (MemoryPart::AccessPoints, "networks"),
    (MemoryPart::PairedDevices, "devices"),
    (MemoryPart::PositionMemory, "positions"),
    (MemoryPart::ReceivedLists, "received"),
];
/// What the note begins with.
const NOTE: &str = "With ";
/// The word for the pictures, before the digits of their profiles.
const PICTURES: &str = "pictures ";

/// The note in a file that says which `parts` it holds, such as
/// `With networks, pictures 02`. It has at most 60 characters.
pub(crate) fn note_of(parts: &[MemoryPart]) -> String {
    let mut words: Vec<String> = WORDS
        .iter()
        .filter(|(part, _)| parts.contains(part))
        .map(|(_, word)| (*word).to_owned())
        .collect();
    let digits: String = Profile::ALL
        .into_iter()
        .zip('0'..)
        .filter(|(profile, _)| parts.contains(&MemoryPart::StartupPicture(*profile)))
        .map(|(_, digit)| digit)
        .collect();
    if !digits.is_empty() {
        words.push(format!("{PICTURES}{digits}"));
    }
    format!("{NOTE}{}", words.join(", "))
}

/// The parts that `note` names, or `None` if it is another text.
pub(crate) fn parts_in(note: &str) -> Option<Vec<MemoryPart>> {
    let mut parts = Vec::new();
    for word in note.strip_prefix(NOTE)?.split(", ") {
        if let Some(digits) = word.strip_prefix(PICTURES) {
            for digit in digits.chars() {
                let (profile, _) = Profile::ALL
                    .into_iter()
                    .zip('0'..)
                    .find(|(_, number)| *number == digit)?;
                parts.push(MemoryPart::StartupPicture(profile));
            }
        } else {
            let (part, _) = WORDS.iter().find(|(_, known)| *known == word)?;
            parts.push(*part);
        }
    }
    Some(parts)
}
