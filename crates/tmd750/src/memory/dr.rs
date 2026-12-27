//! The repeater or hotspot that a band uses in DR mode, and whom the band calls
//! through it: what the radio shows as `FROM` and `TO`.
//!
//! In DR mode a band takes its frequency, its shift and the callsigns of the
//! repeater from an entry of the repeater list or of the hotspot list. No
//! command chooses the entry, so it is chosen here, in the memory:
//!
//! ```no_run
//! use kenwood_tmd750::TmD750;
//! use kenwood_tmd750::memory::dr::DrSelection;
//! use kenwood_tmd750::memory::repeater_list::RepeaterListKind;
//! use kenwood_tmd750::types::{Band, Profile, StoredCallsign};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let mut radio = TmD750::find()?;
//! // Band A goes to DR mode, uses the repeater W1AW B, and is ready to link it
//! // to the reflector REF030 C.
//! let report = radio
//!     .change_memory("before.d750", |memory| {
//!         let repeater = StoredCallsign::new("W1AW   B")?;
//!         let selection = DrSelection::find(memory, RepeaterListKind::Repeater, repeater)?;
//!         let link = selection.through_gateway(StoredCallsign::new("REF030CL")?);
//!         link.activate(memory, Profile::PmOff, Band::A)?;
//!         Ok(())
//!     })
//!     .await?;
//! println!("{report}");
//! # Ok(())
//! # }
//! ```
//!
//! The radio transmits only when somebody presses PTT.
//!
//! # Destination and route
//!
//! | To call | Destination | Route |
//! |---|---|---|
//! | everybody who hears the repeater | [`StoredCallsign::CQCQCQ`] | [`DrRoute::Repeater`] |
//! | everybody on the reflector to which the repeater is linked | [`StoredCallsign::CQCQCQ`] | [`DrRoute::InterZone`] |
//! | one station, wherever it was heard last | its callsign | [`DrRoute::InterZone`] |
//! | a reflector, to link the repeater to it | its name, its module and `L`, such as `REF030CL` | [`DrRoute::InterZone`] |
//! | the repeater, to end the link | [`StoredCallsign::UNLINK`] | [`DrRoute::InterZone`] |
//! | the repeater, to hear oneself again | [`StoredCallsign::ECHO_TEST`] | [`DrRoute::InterZone`] |
//! | the repeater, to hear what it is linked to | [`StoredCallsign::REFLECTOR_INFO`] | [`DrRoute::InterZone`] |
//!
//! [`DrSelection::new`] makes the first of them, and
//! [`DrSelection::through_gateway`] each of the others.
//!
//! The radio shows a call to a reflector and the commands to the repeater in
//! the words of its Reflector menu, such as `Link to Reflector`. When PTT asks
//! for a link, it adds the reflector to its
//! [list of the last ones](super::tx_history::LinkHistory).
//!
//! # Stored format
//!
//! The addresses of PM Off; those of another profile are [`Profile::offset`]
//! higher:
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x501B6` | 2 × 2 | the slot in the repeater list for band A and for band B |
//! | `0x501BA` | 2 × 2 | the slot in the hotspot list for band A and for band B |
//! | `0x50430` | 40 | the DR record of band A, a [`StoredChannel`] |
//! | `0x50460` | 40 | the DR record of band B |
//!
//! Slots are little-endian numbers. [`StoredChannel::tone`] of the DR record
//! says which list is in use; a tone in its place stands for the repeater list.
//! The record has the destination as its URCALL, which choice of the radio's
//! menus that is ([`StoredChannel::cross_tone`]), the route, and the digital
//! squelch with its code. When the band goes to DR mode, the radio takes
//! everything else from the entry of the list, whatever is in the record.
//!
//! In DR mode the record in use is a copy of the DR record
//! ([`vfo`](super::vfo) says where it is). It alone has what the operator
//! changes there. The DR record gets it when DR mode ends or the radio starts.

use super::gateway_destination::set_kind_of_destination;
use super::repeater_list::{
    RepeaterList, RepeaterListKind, RepeaterMode, RepeaterRecord, RepeaterShift, RepeaterSlot,
};
use super::vfo::{DR_MODE, at, record_in_use, tuning};
use super::{Configuration, NotRead};
use crate::error::ValidationError;
use crate::types::{
    Band, Frequency, OffsetFrequency, OperatingMode, Profile, Region, RepeaterRoute,
    ShiftDirection, StoredCallsign, StoredChannel, StoredMode, StoredTone, TransmitSetting,
};

#[cfg(test)]
#[path = "dr_tests.rs"]
mod tests;

/// The DR record of a band in a new radio, but for the byte of the list.
const NEW_RECORD: [u8; 40] = *b"\x00\x44\x95\x08\xC0\x27\x09\x00\x22\x41\x00\xF5\x08\x00\x80CQCQCQ\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";

/// The way of a transmission after the repeater has received it, as in the menu
/// `ROUTE` of the radio. It decides which repeater callsign is RPT2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DrRoute {
    /// The repeater sends it out itself (`Repeater Communication`).
    Repeater,
    /// This other repeater of the same zone sends it out (`Intra-zone
    /// Communication`).
    IntraZone(StoredCallsign),
    /// The gateway of the repeater takes it to a reflector or to a repeater
    /// elsewhere (`Inter-zone Communication`). The entry of the list has the
    /// callsign of the gateway.
    InterZone,
    /// This callsign is RPT2 (`Direct Input(RPT2)`).
    DirectInput(StoredCallsign),
}

/// What a band uses in DR mode: an entry of a list, whom it calls, and the
/// route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DrSelection {
    /// The repeater or hotspot: where its record is in its list.
    pub entry: RepeaterSlot,
    /// Whom the band calls (URCALL).
    pub destination: StoredCallsign,
    /// The way there.
    pub route: DrRoute,
}

impl DrSelection {
    /// A call to everybody who hears the repeater in `entry`: the destination
    /// `CQCQCQ` and [`DrRoute::Repeater`].
    ///
    /// [`RepeaterList::iter`] gives each repeater with its slot, and
    /// [`RepeaterList::nearest_to`] those around a place.
    #[must_use]
    pub const fn new(entry: RepeaterSlot) -> Self {
        Self {
            entry,
            destination: StoredCallsign::CQCQCQ,
            route: DrRoute::Repeater,
        }
    }

    /// The same as [`Self::new`] for the repeater or hotspot with this callsign.
    /// The eighth character is the module, so the repeater W1AW B is `W1AW   B`.
    ///
    /// # Errors
    ///
    /// Returns [`DrError::NotListed`] when the list in `memory` has no such
    /// callsign, [`DrError::ListedTwice`] when several entries have it, and
    /// [`DrError::NotRead`] when the list was not read.
    pub fn find(
        memory: &Configuration,
        kind: RepeaterListKind,
        callsign: StoredCallsign,
    ) -> Result<Self, DrError> {
        let list = RepeaterList::read(memory, kind)?;
        let same = |stored: StoredCallsign| stored.text().trim_end() == callsign.text().trim_end();
        let mut entries = list
            .iter()
            .filter(|(_, record)| is_digital(record) && same(record.callsign().into()))
            .map(|(entry, _)| entry);
        let first = entries
            .next()
            .ok_or(DrError::NotListed { kind, callsign })?;
        if let Some(second) = entries.next() {
            return Err(DrError::ListedTwice {
                callsign,
                first,
                second,
            });
        }
        Ok(Self::new(first))
    }

    /// The same repeater, calling `destination` by its gateway
    /// ([`DrRoute::InterZone`]).
    #[must_use]
    pub const fn through_gateway(self, destination: StoredCallsign) -> Self {
        Self {
            entry: self.entry,
            destination,
            route: DrRoute::InterZone,
        }
    }

    /// Where the selection of `profile` and the two lists are in the memory.
    #[must_use]
    pub fn regions(profile: Profile) -> Vec<Region> {
        let mut regions = Vec::new();
        for band in [Band::A, Band::B] {
            regions.extend([
                record_in_use(profile, band),
                tuning(profile, band),
                dr_record(profile, band),
            ]);
        }
        for kind in [RepeaterListKind::Repeater, RepeaterListKind::Hotspot] {
            regions.extend([Band::A, Band::B].map(|band| slot_word(profile, band, kind)));
            regions.extend(RepeaterList::regions(kind));
        }
        regions
    }

    /// What `band` uses in DR mode, whatever mode it is in.
    ///
    /// Returns `None` while nothing is selected: the stored slot has no D-STAR
    /// repeater. The radio takes the first one of the list then.
    ///
    /// Where the stored route has no RPT2, this is [`DrRoute::Repeater`], as the
    /// radio takes it.
    ///
    /// # Errors
    ///
    /// Returns [`DrError::NotRead`] when the memory was not read, and
    /// [`DrError::Record`] for a DR record that [`StoredChannel::from_bytes`]
    /// refuses.
    pub fn read(
        memory: &Configuration,
        profile: Profile,
        band: Band,
    ) -> Result<Option<Self>, DrError> {
        let record = StoredChannel::from_bytes(&memory.array(current(memory, profile, band)?)?)
            .map_err(|source| DrError::Record { band, source })?;
        let kind = list_of(&record);
        let slot = u16::from_le_bytes(memory.array(slot_word(profile, band, kind))?);
        let list = RepeaterList::read(memory, kind)?;
        let Ok(entry) = RepeaterSlot::new(kind, slot) else {
            return Ok(None);
        };
        let Some(listed) = list.get(entry).filter(|record| is_digital(record)) else {
            return Ok(None);
        };
        let listed = Listed::from(listed);
        let route = match record.route {
            RepeaterRoute::InterZone if listed.gateway.is_some() => DrRoute::InterZone,
            RepeaterRoute::IntraZone if !is_empty(record.rpt2) => DrRoute::IntraZone(record.rpt2),
            RepeaterRoute::DirectInput if !is_empty(record.rpt2) => {
                DrRoute::DirectInput(record.rpt2)
            }
            _ => DrRoute::Repeater,
        };
        Ok(Some(Self {
            entry,
            destination: record.ur_call,
            route,
        }))
    }

    /// The record that a band has with this selection. As a memory channel it
    /// recalls the repeater and the destination without the list:
    ///
    /// ```
    /// use kenwood_tmd750::memory::dr::DrSelection;
    /// use kenwood_tmd750::memory::{Channels, Configuration};
    /// use kenwood_tmd750::types::MemoryChannelAddress;
    ///
    /// fn keep_in_channel_7(
    ///     memory: &mut Configuration,
    ///     selection: DrSelection,
    /// ) -> Result<(), Box<dyn std::error::Error>> {
    ///     let record = selection.channel(memory)?;
    ///     let mut channels = Channels::read(memory)?;
    ///     channels.set_record(MemoryChannelAddress::regular(7)?, &record, false)?;
    ///     channels.store(memory)?;
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`DrError::NotRead`] when the list was not read, and the errors of
    /// [`Self::store`] about the entry and the route.
    pub fn channel(&self, memory: &Configuration) -> Result<StoredChannel, DrError> {
        let mut record = new_record();
        self.fill(&mut record, &self.listed(memory)?)?;
        Ok(record)
    }

    /// Let `band` use this selection in DR mode. A band in DR mode uses it at once;
    /// another one stays in its mode, and uses it when it goes to DR mode.
    /// [`Self::activate`] puts the band in DR mode too.
    ///
    /// # Errors
    ///
    /// Returns, and leaves `memory` as it was,
    ///
    /// - [`DrError::NotRead`] when `memory` does not hold the selection or the
    ///   list,
    /// - [`DrError::NoEntry`] for a slot without a repeater, and
    ///   [`DrError::Analog`] for one with an analog repeater,
    /// - [`DrError::NotReceived`] for a repeater on a frequency that `band` does
    ///   not receive, and [`DrError::Entry`] for one with a frequency or an offset
    ///   that the radio does not have,
    /// - [`DrError::NoGateway`] for [`DrRoute::InterZone`] and a repeater without a
    ///   gateway,
    /// - [`DrError::NoCallsign`] for [`DrRoute::IntraZone`] or
    ///   [`DrRoute::DirectInput`] with an empty callsign.
    pub fn store(
        &self,
        memory: &mut Configuration,
        profile: Profile,
        band: Band,
    ) -> Result<(), DrError> {
        self.write(memory, profile, band, false)
    }

    /// Let `band` use this selection, and put it in DR mode.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::store`], and leaves `memory` as it was then.
    pub fn activate(
        &self,
        memory: &mut Configuration,
        profile: Profile,
        band: Band,
    ) -> Result<(), DrError> {
        self.write(memory, profile, band, true)?;
        memory
            .bytes_mut(tuning(profile, band))?
            .copy_from_slice(&[0, DR_MODE]);
        Ok(())
    }

    /// Write the slot and the DR record, and the record in use if the band is in
    /// DR mode or `goes_there`.
    fn write(
        &self,
        memory: &mut Configuration,
        profile: Profile,
        band: Band,
        goes_there: bool,
    ) -> Result<(), DrError> {
        memory.require(&Self::regions(profile))?;
        let entry = self.listed(memory)?;
        let current = current(memory, profile, band)?;
        // What the selection does not decide stays.
        let mut record =
            StoredChannel::from_bytes(&memory.array(current)?).unwrap_or_else(|_| new_record());
        self.fill(&mut record, &entry)?;
        if !band.receives(record.receive_frequency) {
            return Err(DrError::NotReceived {
                entry: self.entry,
                band,
                frequency: record.receive_frequency,
            });
        }
        let bytes = record.to_bytes();
        let mut put = |region: Region, bytes: &[u8]| {
            memory
                .bytes_mut(region)
                .map(|stored| stored.copy_from_slice(bytes))
        };
        put(
            slot_word(profile, band, self.entry.kind()),
            &self.entry.index().to_le_bytes(),
        )?;
        put(dr_record(profile, band), &bytes)?;
        if goes_there || current == record_in_use(profile, band) {
            put(record_in_use(profile, band), &bytes)?;
        }
        Ok(())
    }

    /// The entry of the list in `memory`.
    fn listed(&self, memory: &Configuration) -> Result<Listed, DrError> {
        let entry = self.entry;
        let list = RepeaterList::read(memory, entry.kind())?;
        let record = list.get(entry).ok_or(DrError::NoEntry { entry })?;
        if is_digital(record) {
            Ok(Listed::from(record))
        } else {
            Err(DrError::Analog { entry })
        }
    }

    /// Put into `record` what the radio takes from `listed`, the destination and
    /// the route.
    fn fill(&self, record: &mut StoredChannel, listed: &Listed) -> Result<(), DrError> {
        let entry = self.entry;
        let unusable = |source| DrError::Entry { entry, source };
        let frequency = Frequency::new(listed.frequency_hz).map_err(unusable)?;
        let offset = OffsetFrequency::new(listed.offset_hz).map_err(unusable)?;
        let rpt1 = listed.callsign;
        let given = |callsign: StoredCallsign| {
            if is_empty(callsign) {
                Err(DrError::NoCallsign)
            } else {
                Ok(callsign)
            }
        };
        let (route, rpt2) = match self.route {
            DrRoute::Repeater => (RepeaterRoute::Repeater, rpt1),
            DrRoute::InterZone => {
                let gateway = listed.gateway.ok_or(DrError::NoGateway { entry })?;
                (RepeaterRoute::InterZone, gateway)
            }
            DrRoute::IntraZone(other) => (RepeaterRoute::IntraZone, given(other)?),
            DrRoute::DirectInput(other) => (RepeaterRoute::DirectInput, given(other)?),
        };
        record.receive_frequency = frequency;
        record.transmit = TransmitSetting::Offset(offset);
        record.shift = listed.shift;
        record.mode = StoredMode::new(OperatingMode::Dr)
            .unwrap_or_else(|_| unreachable!("DR has a small number"));
        if list_of(record) != entry.kind() {
            record.tone = StoredTone::List(entry.kind());
        }
        (record.rpt1, record.rpt2) = (rpt1, rpt2);
        if (record.ur_call, record.route) != (self.destination, route) {
            (record.ur_call, record.route) = (self.destination, route);
            set_kind_of_destination(record);
        }
        Ok(())
    }
}

/// What a band takes from an entry of a list.
#[derive(Debug, Clone, Copy)]
struct Listed {
    callsign: StoredCallsign,
    gateway: Option<StoredCallsign>,
    frequency_hz: u32,
    offset_hz: u32,
    shift: ShiftDirection,
}

impl From<&RepeaterRecord> for Listed {
    fn from(record: &RepeaterRecord) -> Self {
        Self {
            callsign: record.callsign().into(),
            gateway: record.gateway().map(StoredCallsign::from),
            frequency_hz: record.frequency().as_hz(),
            offset_hz: record.offset().as_hz(),
            shift: match record.shift() {
                RepeaterShift::Off => ShiftDirection::Simplex,
                RepeaterShift::Minus => ShiftDirection::Minus,
                RepeaterShift::Plus => ShiftDirection::Plus,
            },
        }
    }
}

/// Whether DR mode uses an entry. It passes over analog repeaters.
fn is_digital(record: &RepeaterRecord) -> bool {
    record.mode() == RepeaterMode::Digital
}

/// The list that a DR record is about.
fn list_of(record: &StoredChannel) -> RepeaterListKind {
    record.tone.list().unwrap_or(RepeaterListKind::Repeater)
}

/// Whether a callsign field has no callsign.
fn is_empty(callsign: StoredCallsign) -> bool {
    callsign.text().trim().is_empty()
}

fn new_record() -> StoredChannel {
    StoredChannel::from_bytes(&NEW_RECORD)
        .unwrap_or_else(|_| unreachable!("the record of a new radio is one"))
}

/// The record that has the destination and the route of `band`: the one in use
/// while it is in DR mode, else the DR record.
fn current(memory: &Configuration, profile: Profile, band: Band) -> Result<Region, NotRead> {
    let in_dr_mode = memory.array(tuning(profile, band))? == [0, DR_MODE];
    Ok(if in_dr_mode {
        record_in_use(profile, band)
    } else {
        dr_record(profile, band)
    })
}

/// The DR record of `band`.
const fn dr_record(profile: Profile, band: Band) -> Region {
    match band {
        Band::A => at(profile, 0x5_0430, 40),
        Band::B => at(profile, 0x5_0460, 40),
    }
}

/// The slot that `band` uses of the list `kind`.
const fn slot_word(profile: Profile, band: Band, kind: RepeaterListKind) -> Region {
    let address = match (kind, band) {
        (RepeaterListKind::Repeater, Band::A) => 0x5_01B6,
        (RepeaterListKind::Repeater, Band::B) => 0x5_01B8,
        (RepeaterListKind::Hotspot, Band::A) => 0x5_01BA,
        (RepeaterListKind::Hotspot, Band::B) => 0x5_01BC,
    };
    at(profile, address, 2)
}

/// Why the selection for DR mode cannot be read, found or stored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DrError {
    /// The memory for DR mode was not read from the radio.
    #[error("the selection for DR mode was not read: {0}")]
    NotRead(#[from] NotRead),
    /// The stored DR record of a band cannot be read.
    #[error("the DR record of band {band}: {source}")]
    Record {
        /// The band.
        band: Band,
        /// What is wrong with it.
        source: ValidationError,
    },
    /// No entry of the list has the callsign.
    #[error("the {kind} list has no entry with the callsign {callsign}")]
    NotListed {
        /// The list.
        kind: RepeaterListKind,
        /// The callsign that was looked for.
        callsign: StoredCallsign,
    },
    /// Several entries of the list have the callsign. [`DrSelection::new`] takes
    /// one of them by its slot.
    #[error("{callsign} is in {first} and in {second}; choose one of them by its slot")]
    ListedTwice {
        /// The callsign that was looked for.
        callsign: StoredCallsign,
        /// The first entry with it.
        first: RepeaterSlot,
        /// The second one.
        second: RepeaterSlot,
    },
    /// The slot of the list has no entry, or none that can be read
    /// ([`RepeaterList::unreadable`]).
    #[error("{entry} has no repeater")]
    NoEntry {
        /// The slot.
        entry: RepeaterSlot,
    },
    /// The entry is an analog repeater, which DR mode passes over
    /// ([`RepeaterRecord::mode`]).
    #[error("{entry} is an analog repeater, which DR mode passes over")]
    Analog {
        /// The slot of the entry.
        entry: RepeaterSlot,
    },
    /// The frequency or the offset of the entry is outside the radio's range.
    #[error("{entry}: {source}")]
    Entry {
        /// The slot of the entry.
        entry: RepeaterSlot,
        /// What is wrong with it.
        source: ValidationError,
    },
    /// The band does not receive the frequency of the entry. The radio would take
    /// the first entry of the list.
    #[error("{entry} is on {frequency}, which band {band} does not receive")]
    NotReceived {
        /// The slot of the entry.
        entry: RepeaterSlot,
        /// The band.
        band: Band,
        /// The frequency of the entry.
        frequency: Frequency,
    },
    /// The entry has no callsign of a gateway. The radio would use
    /// [`DrRoute::Repeater`].
    #[error("{entry} has no gateway, so nothing beyond the repeater can be called")]
    NoGateway {
        /// The slot of the entry.
        entry: RepeaterSlot,
    },
    /// The route needs the callsign of another repeater, and it is empty. The radio
    /// would use [`DrRoute::Repeater`].
    #[error("the route needs the callsign of another repeater")]
    NoCallsign,
}
