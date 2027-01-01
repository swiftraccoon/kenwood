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
//! use kenwood_tmd750::types::{Band, DstarCallsign, StoredCallsign};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let mut radio = TmD750::find()?;
//! // Band A goes to DR mode, uses the repeater W1AW B, and is ready to link it
//! // to the reflector REF030 C.
//! let report = radio
//!     .change_memory("before.d750", |memory| {
//!         let repeater = DstarCallsign::with_module("W1AW", 'B')?;
//!         let selection = DrSelection::find(memory, RepeaterListKind::Repeater, repeater)?;
//!         let link = selection.through_gateway(StoredCallsign::new("REF030CL")?);
//!         let profile = memory.active_profile()?;
//!         link.activate(memory, profile, Band::A)?;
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
//! | those who hear another repeater of the same zone | [`StoredCallsign::CQCQCQ`], or the callsign of a station | [`DrRoute::IntraZone`] |
//! | everybody who hears a repeater elsewhere | [`StoredCallsign::gateway_cq`] | [`DrRoute::InterZone`] |
//! | everybody on the reflector to which the repeater is linked | [`StoredCallsign::CQCQCQ`] | [`DrRoute::InterZone`] |
//! | one station, wherever it was heard last | its callsign | [`DrRoute::InterZone`] |
//! | a reflector, to link the repeater to it | its name, its module and `L`, such as `REF030CL` | [`DrRoute::InterZone`] |
//! | the repeater, to end the link | [`StoredCallsign::UNLINK`] | [`DrRoute::InterZone`] |
//! | the repeater, to hear oneself again | [`StoredCallsign::ECHO_TEST`] | [`DrRoute::InterZone`] |
//! | the repeater, to hear what it is linked to | [`StoredCallsign::REFLECTOR_INFO`] | [`DrRoute::InterZone`] |
//!
//! [`DrSelection::new`] makes the first of them, and
//! [`DrSelection::through_gateway`] each one with [`DrRoute::InterZone`].
//! [`DrSelection::reply_to`] calls the station of a received call, and
//! [`DrSelection::from_sent_call`] makes a sent call again.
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
use super::rx_history::ReceivedCall;
use super::tx_history::SentCall;
use super::vfo::{DR_MODE, at, record_in_use, tuning};
use super::{Configuration, NotRead};
use crate::error::ValidationError;
use crate::types::{
    Band, ChannelTransmit, DigitalCode, DigitalSquelch, DstarCallsign, Frequency, OffsetFrequency,
    OperatingMode, Profile, Region, RepeaterRoute, ShiftDirection, StoredCallsign, StoredChannel,
    StoredMode, StoredTone,
};

#[cfg(test)]
#[path = "dr_tests.rs"]
mod tests;

/// The DR record of a band in a new radio, but for the byte of the list.
const NEW_RECORD: [u8; 40] = *b"\x00\x44\x95\x08\xC0\x27\x09\x00\x22\x41\x00\xF5\x08\x00\x80CQCQCQ\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";

/// The way of a transmission after the repeater has received it, as in the menu
/// `ROUTE` of the radio. It decides which repeater callsign is RPT2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "Route Repeater")]
pub enum DrRoute {
    /// The repeater sends it out itself (`Repeater Communication`).
    Repeater,
    /// This other repeater of the same zone sends it out (`Intra-zone
    /// Communication`).
    #[doc(alias = "Call within Zone")]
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
    ///
    /// This library chooses an entry of a list only. By the user manual, the radio
    /// also takes the callsign of a repeater that somebody enters there (`Direct
    /// Input(RPT1)`). Add a repeater that no list has to a list first
    /// ([`RepeaterList::push`]), or give its callsign to a memory channel
    /// ([`ChannelEdit::repeater`](super::ChannelEdit::repeater)).
    #[doc(alias = "FROM")]
    #[doc(alias = "Access Repeater")]
    pub entry: RepeaterSlot,
    /// Whom the band calls (URCALL).
    #[doc(alias = "TO")]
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
    #[doc(alias = "Local CQ")]
    #[doc(alias = "Local Area Call")]
    pub const fn new(entry: RepeaterSlot) -> Self {
        Self {
            entry,
            destination: StoredCallsign::CQCQCQ,
            route: DrRoute::Repeater,
        }
    }

    /// The same as [`Self::new`] for the repeater or hotspot with this callsign.
    /// [`DstarCallsign::with_module`] makes it of the callsign and the module.
    ///
    /// # Errors
    ///
    /// Returns [`DrError::NotListed`] when the list in `memory` has no such
    /// callsign, [`DrError::ListedTwice`] when several entries have it, and
    /// [`DrError::NotRead`] when the list was not read.
    pub fn find(
        memory: &Configuration,
        kind: RepeaterListKind,
        callsign: DstarCallsign,
    ) -> Result<Self, DrError> {
        Self::find_on(memory, kind, callsign, None)
    }

    /// The same as [`Self::find`]. When several entries have the callsign, those on
    /// `frequency` count, if there are any.
    fn find_on(
        memory: &Configuration,
        kind: RepeaterListKind,
        callsign: DstarCallsign,
        frequency: Option<Frequency>,
    ) -> Result<Self, DrError> {
        let list = RepeaterList::read(memory, kind)?;
        let named = list
            .iter()
            .filter(|(_, record)| is_digital(record) && record.callsign() == callsign);
        let is_there = |record: &RepeaterRecord| {
            frequency.is_some_and(|there| there.as_hz() == record.frequency().as_hz())
        };
        let (there, elsewhere): (Vec<_>, Vec<_>) = named.partition(|(_, record)| is_there(record));
        let entries = if there.is_empty() { elsewhere } else { there };
        match entries.as_slice() {
            [] => Err(DrError::NotListed { kind, callsign }),
            [(entry, _)] => Ok(Self::new(*entry)),
            [(first, _), (second, _), ..] => Err(DrError::ListedTwice {
                callsign,
                first: *first,
                second: *second,
            }),
        }
    }

    /// The same repeater, calling `destination` by its gateway
    /// ([`DrRoute::InterZone`]).
    #[must_use]
    #[doc(alias = "Gateway Call")]
    #[doc(alias = "Callsign Designation")]
    pub const fn through_gateway(self, destination: StoredCallsign) -> Self {
        Self {
            entry: self.entry,
            destination,
            route: DrRoute::InterZone,
        }
    }

    /// The same repeater, calling back the station of a received call by its
    /// gateway.
    ///
    /// The gateways find the station by its callsign, so the repeater need not be
    /// the one on which the call came in. This prepares band A to answer the last
    /// call:
    ///
    /// ```no_run
    /// use kenwood_tmd750::memory::dr::DrSelection;
    /// use kenwood_tmd750::memory::rx_history::RxHistory;
    /// use kenwood_tmd750::types::Band;
    /// use kenwood_tmd750::{MemoryPart, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let report = radio
    ///     .change_memory_with("before.d750", &[MemoryPart::ReceivedLists], |memory| {
    ///         let history = RxHistory::read(memory)?;
    ///         let last = history.newest().ok_or("no call was received")?;
    ///         let profile = memory.active_profile()?;
    ///         let in_use = DrSelection::read(memory, profile, Band::A)?.ok_or("no repeater")?;
    ///         in_use.reply_to(last).store(memory, profile, Band::A)?;
    ///         Ok(())
    ///     })
    ///     .await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn reply_to(self, call: &ReceivedCall) -> Self {
        self.through_gateway(call.my_callsign())
    }

    /// A call that the radio sent in DR mode, to make it again: the same repeater,
    /// destination and RPT2. At the radio this is `[APPLY]` in the TX history.
    ///
    /// The repeater is found by its callsign. When several entries of the list have
    /// it, such as hotspots with [`DstarCallsign::DIRECT`], it is the one on the
    /// frequency on which the radio received then.
    ///
    /// ```
    /// use kenwood_tmd750::memory::Configuration;
    /// use kenwood_tmd750::memory::dr::DrSelection;
    /// use kenwood_tmd750::memory::tx_history::TxHistory;
    /// use kenwood_tmd750::types::Band;
    ///
    /// fn repeat_last_call(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
    ///     let history = TxHistory::read(memory)?;
    ///     let last = history.newest().ok_or("no call was sent")?;
    ///     let profile = memory.active_profile()?;
    ///     DrSelection::from_sent_call(memory, last)?.activate(memory, profile, Band::A)?;
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`DrError::NotInDrMode`] for a call that was sent in DV mode,
    /// [`DrError::NoRepeater`] for one whose RPT1 is no callsign, and the errors of
    /// [`Self::find`] for a repeater that is no longer in its list, or is there
    /// twice on the same frequency.
    #[doc(alias = "APPLY")]
    pub fn from_sent_call(memory: &Configuration, call: &SentCall) -> Result<Self, DrError> {
        if call.mode() != OperatingMode::Dr {
            return Err(DrError::NotInDrMode);
        }
        let (rpt1, rpt2) = (call.rpt1_callsign(), call.rpt2_callsign());
        let repeater =
            DstarCallsign::try_from(rpt1).map_err(|source| DrError::NoRepeater { source })?;
        // Any other number there stands for the repeater list, as in the DR record.
        let list = call.repeater_list().unwrap_or(RepeaterListKind::Repeater);
        let found = Self::find_on(memory, list, repeater, call.receive_frequency())?;
        // The gateway comes first, because a hotspot can have `DIRECT` for both.
        let route = if found.listed(memory)?.gateway == Some(rpt2) {
            DrRoute::InterZone
        } else if rpt2 == rpt1 {
            DrRoute::Repeater
        } else {
            DrRoute::DirectInput(rpt2)
        };
        Ok(Self {
            destination: call.ur_callsign(),
            route,
            ..found
        })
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
        let record = current_record(memory, profile, band)?;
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
        record.set_transmit(ChannelTransmit::Plus(offset));
        // This keeps the offset of a repeater that does not use it.
        record.duplex.set_shift(listed.shift);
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

/// The digital squelch of a band in DR mode (Menus 620 and 621): which calls
/// open the squelch.
///
/// ```no_run
/// use kenwood_tmd750::TmD750;
/// use kenwood_tmd750::memory::dr::DrSquelch;
/// use kenwood_tmd750::types::{Band, DigitalCode, DigitalSquelch};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// // In DR mode, band A plays only calls with the code 42.
/// let squelch = DrSquelch {
///     kind: DigitalSquelch::Code,
///     code: DigitalCode::new(42)?,
/// };
/// let report = TmD750::find()?
///     .change_memory("before.d750", move |memory| {
///         let profile = memory.active_profile()?;
///         squelch.store(memory, profile, Band::A)?;
///         Ok(())
///     })
///     .await?;
/// println!("{report}");
/// # Ok(())
/// # }
/// ```
///
/// [`DrSelection::regions`] says where it is in the memory. The VFO has a
/// digital squelch of its own, which
/// [`Radio::set_channel_record`](crate::Radio::set_channel_record) changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "Callsign Squelch")]
#[doc(alias = "Code Squelch")]
pub struct DrSquelch {
    /// Which calls open it.
    pub kind: DigitalSquelch,
    /// The code for [`DigitalSquelch::Code`].
    pub code: DigitalCode,
}

impl DrSquelch {
    /// The digital squelch that `band` has in DR mode, whatever mode it is in.
    ///
    /// # Errors
    ///
    /// Returns [`DrError::NotRead`] when the memory was not read, and
    /// [`DrError::Record`] for a DR record that [`StoredChannel::from_bytes`]
    /// refuses.
    pub fn read(memory: &Configuration, profile: Profile, band: Band) -> Result<Self, DrError> {
        let record = current_record(memory, profile, band)?;
        Ok(Self {
            kind: record.digital_squelch,
            code: record.digital_code,
        })
    }

    /// Give `band` this digital squelch in DR mode. Its repeater, destination and
    /// route stay as they are.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::read`], and leaves `memory` as it was then.
    pub fn store(
        self,
        memory: &mut Configuration,
        profile: Profile,
        band: Band,
    ) -> Result<(), DrError> {
        let mut record = current_record(memory, profile, band)?;
        (record.digital_squelch, record.digital_code) = (self.kind, self.code);
        let place = current(memory, profile, band)?;
        memory.bytes_mut(place)?.copy_from_slice(&record.to_bytes());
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

/// The record that has the destination, the route and the squelch of `band`:
/// the one in use while it is in DR mode, else the DR record.
fn current(memory: &Configuration, profile: Profile, band: Band) -> Result<Region, NotRead> {
    let in_dr_mode = memory.array(tuning(profile, band))? == [0, DR_MODE];
    Ok(if in_dr_mode {
        record_in_use(profile, band)
    } else {
        dr_record(profile, band)
    })
}

/// What that record holds.
fn current_record(
    memory: &Configuration,
    profile: Profile,
    band: Band,
) -> Result<StoredChannel, DrError> {
    StoredChannel::from_bytes(&memory.array(current(memory, profile, band)?)?)
        .map_err(|source| DrError::Record { band, source })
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
        callsign: DstarCallsign,
    },
    /// Several entries of the list have the callsign. [`DrSelection::new`] takes
    /// one of them by its slot.
    #[error("{callsign} is in {first} and in {second}; choose one of them by its slot")]
    ListedTwice {
        /// The callsign that was looked for.
        callsign: DstarCallsign,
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
    /// The call was sent in DV mode, which uses no repeater.
    ///
    /// To make it again, give the VFO its frequency, DV mode and its URCALL with
    /// [`Radio::set_channel_record`](crate::Radio::set_channel_record). A call
    /// without a frequency went through the DV Gateway, where
    /// [`GatewayDestinations`](super::gateway_destination::GatewayDestinations)
    /// has whom PTT calls.
    #[error("the call was sent in DV mode, without a repeater")]
    NotInDrMode,
    /// The call was sent in DR mode, but its RPT1 is empty or no callsign, so its
    /// repeater is not known.
    #[error("the call does not name its repeater: {source}")]
    NoRepeater {
        /// What is wrong with RPT1.
        source: ValidationError,
    },
}
