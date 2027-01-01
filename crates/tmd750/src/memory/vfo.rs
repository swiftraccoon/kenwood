//! The VFO memory of a profile: what each band uses, the frequency of its VFO,
//! the one that each VFO band was tuned to last, and the limits of the VFO
//! bands (Menu 100).
//!
//! Band A has four VFO bands and band B has six. Each of them keeps a record: a
//! frequency with its mode, step, shift and tones. Tuning to a frequency in
//! another VFO band goes on from the record of that VFO band.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::vfo::VfoMemory;
//! use kenwood_tmd750::types::{Band, Frequency};
//!
//! fn retune_band_b(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut vfo = VfoMemory::read(memory, memory.active_profile()?)?;
//!     let _tuned = vfo.tune_frequency(Band::B, Frequency::from_mhz_str("446.1")?)?;
//!     // If band B is on a memory channel, it leaves it for the new frequency.
//!     vfo.switch_to_vfo(Band::B);
//!     vfo.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! A band is in one of four modes, and [`VfoMemory::tuning_mode`] says in
//! which:
//!
//! | Mode | What the band uses, [`VfoMemory::in_use`] | Where to change it |
//! |---|---|---|
//! | VFO | the VFO | [`VfoMemory::tune_frequency`], [`VfoMemory::tune`] |
//! | Memory | a copy of the channel [`VfoMemory::memory_channel`] | [`Channels`](super::Channels) |
//! | CALL | a copy of the CALL channel for the selected VFO band | [`Channels`](super::Channels) |
//! | DR | a repeater and a destination | [`DrSelection`](super::dr::DrSelection) |
//!
//! The VFO keeps its record in every mode, and [`VfoMemory::vfo`] and the calls
//! that tune are about this record. At its start the radio reads the copies
//! again from the channel and from the repeater.
//!
//! # Stored format
//!
//! The addresses of PM Off; those of another profile are
//! [`Profile::offset`] higher:
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x50100` | 40 | record in use of band A, a [`StoredChannel`] |
//! | `0x50128` | 40 | record in use of band B |
//! | `0x50150` | 5 | the state of band A, see below |
//! | `0x50160` | 5 | the state of band B |
//! | `0x50200` | 4 × 48 | records of band A's VFO bands |
//! | `0x50300` | 5 × 48 | records of band B's first five VFO bands |
//! | `0x50400` | 48 | record of band B's last VFO band |
//! | `0x50488` | 10 × 8 | limits of the VFO bands |
//! | `0x504DA` | 17 × 2 | the step and the mode of band B in each [`StepSegment`] |
//!
//! The state of a band:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 2 | the last memory channel: a [`PhysicalChannel`], or 1102 to 1111 for the weather channels |
//! | 2 | 1 | 1 in CALL mode, else 0 |
//! | 3 | 1 | 0 for VFO, 1 for Memory, 2 for DR |
//! | 4 | 1 | the selected VFO band, 0 to 3 for band A and 4 to 9 for band B |
//!
//! The VFO bands are in the order of [`VfoBand::ALL`]. The record of one has 40
//! bytes, a [`StoredChannel`], and eight more without a known meaning, which
//! are kept. Limits are two numbers in hertz and in whole megahertz: the lower
//! limit, and the first frequency above the upper limit. A segment has the
//! number of the step, and 0 for FM, 1 for DV or 2 for AM. Numbers are
//! little-endian.
//!
//! In VFO mode the record in use counts: at its start the radio copies it to
//! that of its VFO band. A frequency that the command `FQ` has set is not
//! stored in the record of a VFO band when `FQ` then leads to another VFO band.

use std::fmt;

use checked_newtype::checked_integer_traits;

use super::{Configuration, MenuFieldId, NotRead};
use crate::error::{SettingName, ValidationError};
use crate::types::{
    Band, ChannelTransmit, CurrentMemorySelector, Frequency, OperatingMode, PHYSICAL_CHANNEL_COUNT,
    Page, PhysicalChannel, Profile, Region, SelectableMode, ShiftDirection, StepSize,
    StoredChannel, TuningMode, WeatherChannel,
};

#[cfg(test)]
#[path = "vfo_tests.rs"]
mod tests;

/// Everything but the setting Auto Repeater Offset.
const VFO: Region = Region::const_new(0x5_0100, 0x5_04FC);

/// The segments of band B in their stored order, in whole megahertz: where one
/// begins, and the first megahertz above it.
const SEGMENT_RANGES_MHZ: [(u16, u16); 17] = [
    (108, 136),
    (136, 144),
    (144, 148),
    (148, 174),
    (174, 216),
    (216, 220),
    (220, 225),
    (225, 410),
    (225, 410),
    (225, 410),
    (225, 410),
    (225, 410),
    (225, 410),
    (410, 420),
    (420, 450),
    (450, 470),
    (470, 524),
];

/// The shift that the setting Auto Repeater Offset gives a TM-D750A, or `None`
/// where it leaves the shift as it is. The offset always stays.
const fn type_k_shift(frequency: Frequency) -> Option<ShiftDirection> {
    if !matches!(
        frequency.as_hz(),
        136_000_000..174_000_000 | 216_000_000..470_000_000
    ) {
        return None;
    }
    Some(match ChannelTransmit::standard_for(frequency) {
        ChannelTransmit::Plus(_) => ShiftDirection::Plus,
        ChannelTransmit::Minus(_) => ShiftDirection::Minus,
        ChannelTransmit::Simplex | ChannelTransmit::Split(_) => ShiftDirection::Simplex,
    })
}

/// A range of frequencies for which band B remembers a step and a mode.
///
/// The radio remembers the step and the mode that are selected in a segment,
/// and takes them again when band B is tuned to a frequency there. These are
/// the segments that the official program knows for radio type `K`. Six of
/// them, 7 to 12, have the same range; the radio uses the first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StepSegment(u8);

checked_integer_traits!(StepSegment, u8, index, ValidationError);

impl StepSegment {
    /// All of them, in their stored order.
    pub const ALL: [Self; 17] = [
        Self(0),
        Self(1),
        Self(2),
        Self(3),
        Self(4),
        Self(5),
        Self(6),
        Self(7),
        Self(8),
        Self(9),
        Self(10),
        Self(11),
        Self(12),
        Self(13),
        Self(14),
        Self(15),
        Self(16),
    ];
    /// The number of the last one.
    pub const MAX: u8 = 16;

    /// The segment with this number, counted from 0.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        if index <= Self::MAX {
            Ok(Self(index))
        } else {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::StepSegment,
                value: index as u64,
                max: Self::MAX as u64,
            })
        }
    }

    /// The segment of a frequency, the first if there are several. 524 MHz, the end
    /// of the last one, is in that.
    #[must_use]
    pub fn of(frequency: Frequency) -> Self {
        let mhz = frequency.as_hz() / 1_000_000;
        Self::ALL
            .into_iter()
            .find(|segment| {
                let (lower, end) = segment.range_mhz();
                (u32::from(lower)..u32::from(end)).contains(&mhz)
            })
            .unwrap_or(Self(Self::MAX))
    }

    /// The number, 0 to 16.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }

    /// Where it begins and the first megahertz above it.
    #[must_use]
    pub fn range_mhz(self) -> (u16, u16) {
        SEGMENT_RANGES_MHZ
            .get(usize::from(self.0))
            .copied()
            .unwrap_or_else(|| unreachable!("one range per segment"))
    }

    /// Its step and mode in `profile`.
    const fn region(self, profile: Profile) -> Region {
        at(profile, 0x5_04DA + 2 * self.0 as u32, 2)
    }
}

/// One of the ranges that the radio divides a band into.
///
/// They are the limits that a radio of type `K` has before anybody changes
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VfoBand {
    /// Band A, 108 to 136 MHz.
    A118,
    /// Band A, 136 to 174 MHz.
    A144,
    /// Band A, 216 to 260 MHz.
    A220,
    /// Band A, 410 to 470 MHz.
    A430,
    /// Band B, 108 to 136 MHz.
    B118,
    /// Band B, 136 to 174 MHz.
    B144,
    /// Band B, 174 to 216 MHz.
    BVhf,
    /// Band B, 216 to 410 MHz.
    B200And300,
    /// Band B, 410 to 470 MHz.
    B430,
    /// Band B, 470 to 524 MHz.
    BUhf,
}

impl VfoBand {
    /// All ten, in their stored order.
    pub const ALL: [Self; 10] = [
        Self::A118,
        Self::A144,
        Self::A220,
        Self::A430,
        Self::B118,
        Self::B144,
        Self::BVhf,
        Self::B200And300,
        Self::B430,
        Self::BUhf,
    ];

    /// The band that it belongs to.
    #[must_use]
    pub const fn band(self) -> Band {
        match self {
            Self::A118 | Self::A144 | Self::A220 | Self::A430 => Band::A,
            Self::B118 | Self::B144 | Self::BVhf | Self::B200And300 | Self::B430 | Self::BUhf => {
                Band::B
            }
        }
    }

    /// The number that stands for it.
    const fn index(self) -> u8 {
        match self {
            Self::A118 => 0,
            Self::A144 => 1,
            Self::A220 => 2,
            Self::A430 => 3,
            Self::B118 => 4,
            Self::B144 => 5,
            Self::BVhf => 6,
            Self::B200And300 => 7,
            Self::B430 => 8,
            Self::BUhf => 9,
        }
    }

    /// The VFO band for which this number stands.
    fn from_index(index: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|band| band.index() == index)
    }

    /// Where it begins and the first megahertz above it.
    #[must_use]
    pub const fn range_mhz(self) -> (u16, u16) {
        match self {
            Self::A118 | Self::B118 => (108, 136),
            Self::A144 | Self::B144 => (136, 174),
            Self::A220 => (216, 260),
            Self::A430 | Self::B430 => (410, 470),
            Self::BVhf => (174, 216),
            Self::B200And300 => (216, 410),
            Self::BUhf => (470, 524),
        }
    }

    /// The VFO band of `band` that has `frequency` in its range, or `None` when the
    /// band does not receive it.
    ///
    /// ```
    /// use kenwood_tmd750::memory::vfo::VfoBand;
    /// use kenwood_tmd750::types::{Band, Frequency};
    ///
    /// let distress = Frequency::from_mhz_str("121.5")?;
    /// assert_eq!(VfoBand::for_frequency(Band::A, distress), Some(VfoBand::A118));
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    #[must_use]
    pub fn for_frequency(band: Band, frequency: Frequency) -> Option<Self> {
        let mhz = frequency.as_hz() / 1_000_000;
        Self::ALL.into_iter().find(|vfo| {
            let (first, end) = vfo.range_mhz();
            vfo.band() == band && (u32::from(first)..u32::from(end)).contains(&mhz)
        })
    }

    /// Its record in `profile`.
    const fn record(self, profile: Profile) -> Region {
        let address = match self {
            Self::A118 => 0x5_0200,
            Self::A144 => 0x5_0230,
            Self::A220 => 0x5_0260,
            Self::A430 => 0x5_0290,
            Self::B118 => 0x5_0300,
            Self::B144 => 0x5_0330,
            Self::BVhf => 0x5_0360,
            Self::B200And300 => 0x5_0390,
            Self::B430 => 0x5_03C0,
            Self::BUhf => 0x5_0400,
        };
        at(profile, address, 40)
    }

    /// Its limits in `profile`.
    const fn limits(self, profile: Profile) -> Region {
        at(profile, 0x5_0488 + 8 * self.index() as u32, 8)
    }
}

impl fmt::Display for VfoBand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::A118 => "A 118 MHz",
            Self::A144 => "A 144 MHz",
            Self::A220 => "A 220 MHz",
            Self::A430 => "A 430 MHz",
            Self::B118 => "B 118 MHz",
            Self::B144 => "B 144 MHz",
            Self::BVhf => "B VHF",
            Self::B200And300 => "B 200 & 300 MHz",
            Self::B430 => "B 430 MHz",
            Self::BUhf => "B UHF",
        })
    }
}

/// The limits of a VFO band in whole megahertz. The upper one is the last
/// megahertz that belongs to the band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "Programmable VFO")]
pub struct VfoLimits {
    lower_mhz: u16,
    upper_mhz: u16,
}

impl VfoLimits {
    /// The limits of `band` from `lower_mhz` to `upper_mhz`.
    ///
    /// # Errors
    ///
    /// Returns [`VfoError::InvalidLimits`] when the lower limit is above the
    /// upper one, or one of them lies outside [`VfoBand::range_mhz`].
    pub const fn new(band: VfoBand, lower_mhz: u16, upper_mhz: u16) -> Result<Self, VfoError> {
        let (minimum, end) = band.range_mhz();
        if minimum <= lower_mhz && lower_mhz <= upper_mhz && upper_mhz < end {
            Ok(Self {
                lower_mhz,
                upper_mhz,
            })
        } else {
            Err(VfoError::InvalidLimits {
                band,
                lower_mhz,
                upper_mhz,
            })
        }
    }

    /// The lower limit.
    #[must_use]
    pub const fn lower_mhz(self) -> u16 {
        self.lower_mhz
    }

    /// The upper limit.
    #[must_use]
    pub const fn upper_mhz(self) -> u16 {
        self.upper_mhz
    }

    /// Whether `frequency` lies between the limits.
    #[must_use]
    pub const fn contains(self, frequency: Frequency) -> bool {
        let hz = frequency.as_hz();
        hz >= self.lower_mhz as u32 * 1_000_000 && hz < (self.upper_mhz as u32 + 1) * 1_000_000
    }

    /// The bytes that store them.
    const fn to_bytes(self) -> [u8; 8] {
        let lower = (self.lower_mhz as u32 * 1_000_000).to_le_bytes();
        let end = ((self.upper_mhz as u32 + 1) * 1_000_000).to_le_bytes();
        [
            lower[0], lower[1], lower[2], lower[3], end[0], end[1], end[2], end[3],
        ]
    }

    /// The limits that these bytes store for `band`.
    fn from_bytes(band: VfoBand, bytes: [u8; 8]) -> Result<Self, VfoError> {
        let [
            lower_0,
            lower_1,
            lower_2,
            lower_3,
            end_0,
            end_1,
            end_2,
            end_3,
        ] = bytes;
        let lower = u32::from_le_bytes([lower_0, lower_1, lower_2, lower_3]);
        let end = u32::from_le_bytes([end_0, end_1, end_2, end_3]);
        let malformed = VfoError::MalformedLimits { band, lower, end };
        if lower % 1_000_000 != 0 || end % 1_000_000 != 0 || end == 0 {
            return Err(malformed);
        }
        let lower_mhz = u16::try_from(lower / 1_000_000).map_err(|_| malformed.clone())?;
        let upper_mhz = u16::try_from(end / 1_000_000 - 1).map_err(|_| malformed.clone())?;
        Self::new(band, lower_mhz, upper_mhz).map_err(|_| malformed)
    }
}

/// What a VFO band keeps: its record and its limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfoBandMemory {
    band: VfoBand,
    record: StoredChannel,
    limits: VfoLimits,
}

impl VfoBandMemory {
    /// Which VFO band it is.
    #[must_use]
    pub const fn band(&self) -> VfoBand {
        self.band
    }

    /// The record. While its band is in VFO mode on this VFO band,
    /// [`VfoMemory::in_use`] is the one that counts.
    #[must_use]
    pub const fn record(&self) -> &StoredChannel {
        &self.record
    }

    /// The limits.
    #[must_use]
    pub const fn limits(&self) -> VfoLimits {
        self.limits
    }
}

/// The stored bytes that say what a band uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BandState {
    /// The number of the last memory channel.
    channel: u16,
    /// Not zero in CALL mode.
    call: u8,
    /// [`VFO_MODE`], [`MEMORY_MODE`] or [`DR_MODE`]. In CALL mode it is the mode
    /// from which the band went there.
    mode: u8,
    /// The VFO band that the band is tuned to.
    selected: VfoBand,
}

/// The stored mode of a band in VFO mode.
const VFO_MODE: u8 = 0;
/// The stored mode of a band in Memory mode.
const MEMORY_MODE: u8 = 1;
/// The stored mode of a band in DR mode.
pub(super) const DR_MODE: u8 = 2;

impl BandState {
    /// The state of `band` that these bytes store.
    fn from_bytes(band: Band, bytes: [u8; 5]) -> Result<Self, VfoError> {
        let [low, high, call, mode, index] = bytes;
        if mode > DR_MODE {
            return Err(VfoError::TuningMode { band, value: mode });
        }
        Ok(Self {
            channel: u16::from_le_bytes([low, high]),
            call,
            mode,
            selected: VfoBand::from_index(index)
                .filter(|selected| selected.band() == band)
                .ok_or(VfoError::Selection { band, index })?,
        })
    }

    /// The bytes that store it.
    const fn to_bytes(self) -> [u8; 5] {
        let [low, high] = self.channel.to_le_bytes();
        [low, high, self.call, self.mode, self.selected.index()]
    }

    /// The mode that the band is in.
    const fn tuning_mode(self) -> TuningMode {
        match (self.call, self.mode) {
            (0, VFO_MODE) => TuningMode::Vfo,
            (0, MEMORY_MODE) => TuningMode::Memory,
            (0, _) => TuningMode::DStarRepeater,
            _ => TuningMode::Call,
        }
    }
}

/// What tuning the VFO of a band did, from [`VfoMemory::tune`] and
/// [`VfoMemory::tune_frequency`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "a band uses the new frequency only in VFO mode"]
pub struct Tuned {
    /// The VFO band that has the frequency.
    pub vfo_band: VfoBand,
    /// The mode that the band is in.
    ///
    /// - In VFO mode it uses the new frequency at once.
    /// - In Memory and DR mode it goes on with its channel or repeater.
    /// - In CALL mode it takes the CALL channel of the new VFO band. There is none
    ///   below 136 MHz, from 174 to 216 MHz and from 470 MHz on: the band then
    ///   changes to VFO mode.
    ///
    /// [`VfoMemory::switch_to_vfo`] makes the band use the new frequency.
    pub tuning_mode: TuningMode,
}

/// The VFO memory of one profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfoMemory {
    profile: Profile,
    in_use_a: StoredChannel,
    in_use_b: StoredChannel,
    state_a: BandState,
    state_b: BandState,
    bands: [VfoBandMemory; 10],
    segments: [[u8; 2]; 17],
    auto_offset: bool,
}

impl VfoMemory {
    /// The pages from which [`Self::vfo`] of `band` is read. Include them in
    /// [`Configuration::guarded_replacements`] when copying the VFO to a memory
    /// channel.
    #[must_use]
    pub fn vfo_pages(profile: Profile, band: Band) -> Vec<Page> {
        let mut regions = vec![record_in_use(profile, band), band_state(profile, band)];
        let vfo_bands = VfoBand::ALL.into_iter().filter(|vfo| vfo.band() == band);
        regions.extend(vfo_bands.map(|vfo| vfo.record(profile)));
        crate::protocol::mcp::regions::pages_holding(&regions)
    }

    /// Where the VFO memory of `profile` is, and its setting Auto Repeater
    /// Offset (Menu 141).
    #[must_use]
    pub fn regions(profile: Profile) -> Vec<Region> {
        vec![
            at(profile, VFO.start(), VFO.len()),
            auto_repeater_offset(profile),
        ]
    }

    /// Read the VFO memory of `profile`.
    ///
    /// # Errors
    ///
    /// Returns [`VfoError::NotRead`] when it was not read,
    /// [`VfoError::Record`] for a record that [`StoredChannel::from_bytes`]
    /// refuses, [`VfoError::Selection`] when a band has selected a VFO band that
    /// it does not have, [`VfoError::TuningMode`] for a mode that is none, and
    /// [`VfoError::MalformedLimits`] for limits that [`VfoLimits::new`] refuses or
    /// that are not in whole megahertz.
    pub fn read(memory: &Configuration, profile: Profile) -> Result<Self, VfoError> {
        let record = |region: Region, what: VfoRecord| {
            StoredChannel::from_bytes(&memory.array(region)?)
                .map_err(|source| VfoError::Record { what, source })
        };
        let state =
            |band: Band| BandState::from_bytes(band, memory.array(band_state(profile, band))?);
        let mut bands = Vec::with_capacity(VfoBand::ALL.len());
        for band in VfoBand::ALL {
            bands.push(VfoBandMemory {
                band,
                record: record(band.record(profile), VfoRecord::Band(band))?,
                limits: VfoLimits::from_bytes(band, memory.array(band.limits(profile))?)?,
            });
        }
        let mut segments = [[0; 2]; StepSegment::ALL.len()];
        for (stored, segment) in segments.iter_mut().zip(StepSegment::ALL) {
            *stored = memory.array(segment.region(profile))?;
        }
        let [auto_offset] = memory.array(auto_repeater_offset(profile))?;
        let in_use = |band: Band| record(record_in_use(profile, band), VfoRecord::InUse(band));
        Ok(Self {
            profile,
            in_use_a: in_use(Band::A)?,
            in_use_b: in_use(Band::B)?,
            state_a: state(Band::A)?,
            state_b: state(Band::B)?,
            bands: bands
                .try_into()
                .unwrap_or_else(|_| unreachable!("one memory per VFO band")),
            segments,
            auto_offset: auto_offset != 0,
        })
    }

    /// The profile that it belongs to.
    #[must_use]
    pub const fn profile(&self) -> Profile {
        self.profile
    }

    /// The mode that `band` is in. It says what [`Self::in_use`] is.
    #[must_use]
    pub const fn tuning_mode(&self, band: Band) -> TuningMode {
        self.state(band).tuning_mode()
    }

    /// The record that `band` uses, which the command `FO` reports while the
    /// profile is in use: its VFO, or a copy of its memory channel, of its CALL
    /// channel, or of its repeater. [`Self::tuning_mode`] says which.
    #[must_use]
    pub const fn in_use(&self, band: Band) -> &StoredChannel {
        match band {
            Band::A => &self.in_use_a,
            Band::B => &self.in_use_b,
        }
    }

    /// The VFO of `band`: the record that it uses in VFO mode. In another mode this
    /// is what it uses when it changes to VFO mode.
    #[must_use]
    pub fn vfo(&self, band: Band) -> &StoredChannel {
        if self.tuning_mode(band) == TuningMode::Vfo {
            self.in_use(band)
        } else {
            &self.band(self.selected(band)).record
        }
    }

    /// The channel that `band` uses in Memory mode. In another mode this is the one
    /// that it used last. `None` for a number that stands for no channel.
    #[must_use]
    pub fn memory_channel(&self, band: Band) -> Option<CurrentMemorySelector> {
        let number = self.state(band).channel;
        if let Ok(channel) = PhysicalChannel::new(number) {
            return Some(channel.selector());
        }
        let weather = u8::try_from(number - PHYSICAL_CHANNEL_COUNT + 1).ok()?;
        let channel = WeatherChannel::new(weather).ok()?;
        Some(CurrentMemorySelector::Weather(channel))
    }

    /// The VFO band that the VFO of `band` is tuned to.
    #[must_use]
    pub const fn selected(&self, band: Band) -> VfoBand {
        self.state(band).selected
    }

    /// What a VFO band keeps.
    #[must_use]
    pub fn band(&self, band: VfoBand) -> &VfoBandMemory {
        self.bands
            .get(usize::from(band.index()))
            .unwrap_or_else(|| unreachable!("one memory per VFO band, in index order"))
    }

    /// What each VFO band keeps, in the order of [`VfoBand::ALL`].
    pub fn bands(&self) -> impl Iterator<Item = &VfoBandMemory> {
        self.bands.iter()
    }

    /// The step that band B takes in `segment`, or `None` when the stored number
    /// stands for none.
    #[must_use]
    pub fn segment_step(&self, segment: StepSegment) -> Option<StepSize> {
        let [step, _mode] = self.segments.get(usize::from(segment.0)).copied()?;
        // The radio takes the four low bits.
        StepSize::try_from(step & 0x0F).ok()
    }

    /// The mode that band B takes in `segment`: FM, DV or AM. FM becomes narrow FM
    /// for a record with [`StoredChannel::narrow_fm`]. `None` when the stored
    /// number stands for no mode.
    #[must_use]
    pub fn segment_mode(&self, segment: StepSegment) -> Option<SelectableMode> {
        let [_step, mode] = self.segments.get(usize::from(segment.0)).copied()?;
        match mode {
            0 => Some(SelectableMode::Fm),
            1 => Some(SelectableMode::Dv),
            2 => Some(SelectableMode::Am),
            _ => None,
        }
    }

    /// Whether the setting Auto Repeater Offset is on in this profile.
    #[must_use]
    pub const fn auto_repeater_offset(&self) -> bool {
        self.auto_offset
    }

    /// What the VFO of `band` becomes when somebody enters a frequency on the
    /// radio, or sends it with the command `FQ`: the VFO band and the record.
    ///
    /// 1. The VFO goes on when its VFO band holds the frequency. Otherwise the
    ///    record of the VFO band that holds it does.
    /// 2. Band B takes the step and the mode of the frequency's [`StepSegment`],
    ///    also when it was there before. FM becomes narrow FM if the record has
    ///    [`StoredChannel::narrow_fm`].
    /// 3. The frequency is [rounded](Frequency::rounded_to) to a multiple of the
    ///    step.
    /// 4. With [`Self::auto_repeater_offset`], the shift is that of
    ///    [`ChannelTransmit::standard_for`] from 136 to 174 MHz and from 216 to
    ///    470 MHz. Elsewhere it stays, and so it does for a record with reverse
    ///    on, and on band A in DV mode.
    ///
    /// Everything else in the record stays, the offset and the tones too. With
    /// reverse on, it transmits on the other side of the new frequency:
    /// [`StoredChannel::transmit_frequency`] says where.
    ///
    /// # Errors
    ///
    /// Returns [`VfoError::OutsideLimits`] when no VFO band of `band` holds the
    /// frequency, or the VFO band does not hold the rounded one.
    pub fn frequency_record(
        &self,
        band: Band,
        frequency: Frequency,
    ) -> Result<(VfoBand, StoredChannel), VfoError> {
        let target = self.vfo_band_for(band, frequency)?;
        let mut record = if target == self.selected(band) {
            self.vfo(band)
        } else {
            &self.band(target).record
        }
        .clone();
        if band == Band::B {
            let segment = StepSegment::of(frequency);
            if let Some(step) = self.segment_step(segment) {
                record.receive_step = step;
            }
            if let Some(mode) = self.segment_mode(segment) {
                record.set_mode(match mode {
                    SelectableMode::Fm if record.narrow_fm => SelectableMode::Nfm,
                    mode => mode,
                });
            }
        }
        let tuned = frequency.rounded_to(record.receive_step);
        if !self.band(target).limits.contains(tuned) {
            let hz = tuned.as_hz();
            return Err(VfoError::OutsideLimits { band, hz });
        }
        record.receive_frequency = tuned;
        let shifted = self.auto_offset
            && !record.reverse()
            && (band == Band::B || record.mode.mode() != OperatingMode::Dv);
        if let Some(shift) = type_k_shift(tuned).filter(|_| shifted) {
            record.duplex.set_shift(shift);
        }
        Ok((target, record))
    }

    /// Tune the VFO of `band` to a frequency, as [`Self::frequency_record`] says.
    ///
    /// # Errors
    ///
    /// Returns the error of [`Self::frequency_record`]; the memory then stays as
    /// it was.
    pub fn tune_frequency(&mut self, band: Band, frequency: Frequency) -> Result<Tuned, VfoError> {
        let (_, record) = self.frequency_record(band, frequency)?;
        self.tune(band, record)
    }

    /// Let the VFO of `band` be `record`, best a changed one of [`Self::vfo`] or
    /// [`Self::frequency_record`]:
    ///
    /// ```
    /// use kenwood_tmd750::memory::vfo::VfoMemory;
    /// use kenwood_tmd750::types::{Band, Frequency, SelectableMode};
    ///
    /// fn narrow_fm(vfo: &mut VfoMemory) -> Result<(), Box<dyn std::error::Error>> {
    ///     let frequency = Frequency::from_mhz_str("446.00625")?;
    ///     let (_, mut record) = vfo.frequency_record(Band::A, frequency)?;
    ///     record.set_mode(SelectableMode::Nfm);
    ///     let _tuned = vfo.tune(Band::A, record)?;
    ///     Ok(())
    /// }
    /// ```
    ///
    /// The VFO band of the frequency keeps the record, and band B also remembers
    /// the step and the mode for the [`StepSegment`] of the frequency.
    ///
    /// # Errors
    ///
    /// Returns [`VfoError::OutsideLimits`] when no VFO band of `band` holds the
    /// receive frequency; the memory then stays as it was.
    pub fn tune(&mut self, band: Band, record: StoredChannel) -> Result<Tuned, VfoError> {
        let vfo_band = self.vfo_band_for(band, record.receive_frequency)?;
        self.keep_record(vfo_band, record);
        let tuning_mode = self.tuning_mode(band);
        self.state_mut(band).selected = vfo_band;
        if tuning_mode == TuningMode::Vfo {
            self.use_vfo(band);
        }
        Ok(Tuned {
            vfo_band,
            tuning_mode,
        })
    }

    /// Put `band` in VFO mode: it then uses [`Self::vfo`].
    pub fn switch_to_vfo(&mut self, band: Band) {
        if self.tuning_mode(band) != TuningMode::Vfo {
            let state = self.state_mut(band);
            state.call = 0;
            state.mode = VFO_MODE;
            self.use_vfo(band);
        }
    }

    /// Let a VFO band keep `record`. In VFO mode its band uses the record at once
    /// if it is tuned to this VFO band. Band B also remembers the step and the mode
    /// for the [`StepSegment`] of the frequency.
    ///
    /// # Errors
    ///
    /// Returns [`VfoError::OutsideLimits`] when the receive frequency lies
    /// outside the limits of the VFO band; the memory then stays as it was.
    pub fn set_band_record(
        &mut self,
        vfo_band: VfoBand,
        record: StoredChannel,
    ) -> Result<(), VfoError> {
        let band = vfo_band.band();
        if !self
            .band(vfo_band)
            .limits
            .contains(record.receive_frequency)
        {
            return Err(VfoError::OutsideLimits {
                band,
                hz: record.receive_frequency.as_hz(),
            });
        }
        self.keep_record(vfo_band, record);
        if self.selected(band) == vfo_band && self.tuning_mode(band) == TuningMode::Vfo {
            self.use_vfo(band);
        }
        Ok(())
    }

    /// Change the limits of a VFO band.
    ///
    /// # Errors
    ///
    /// Returns the error of [`VfoLimits::new`], and
    /// [`VfoError::LimitsExcludeRecord`] when the frequency that the VFO band
    /// keeps, or that its band is tuned to there, lies outside the new limits.
    /// The memory then stays as it was.
    pub fn set_limits(
        &mut self,
        band: VfoBand,
        lower_mhz: u16,
        upper_mhz: u16,
    ) -> Result<(), VfoError> {
        let limits = VfoLimits::new(band, lower_mhz, upper_mhz)?;
        let selected = self.selected(band.band()) == band;
        let excluded = |record: &StoredChannel| !limits.contains(record.receive_frequency);
        if excluded(&self.band(band).record) || (selected && excluded(self.vfo(band.band()))) {
            return Err(VfoError::LimitsExcludeRecord { band });
        }
        self.band_mut(band).limits = limits;
        Ok(())
    }

    /// Store the VFO memory in place of the one that `memory` holds for the same
    /// profile.
    ///
    /// # Errors
    ///
    /// Returns [`VfoError::NotRead`] when `memory` does not hold it; `memory`
    /// then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), VfoError> {
        let profile = self.profile;
        memory.require(&[at(profile, VFO.start(), VFO.len())])?;
        let mut put = |region: Region, bytes: &[u8]| {
            memory
                .bytes_mut(region)
                .map(|stored| stored.copy_from_slice(bytes))
        };
        for band in [Band::A, Band::B] {
            put(record_in_use(profile, band), &self.in_use(band).to_bytes())?;
            put(band_state(profile, band), &self.state(band).to_bytes())?;
        }
        for VfoBandMemory {
            band,
            record,
            limits,
        } in &self.bands
        {
            put(band.record(profile), &record.to_bytes())?;
            put(band.limits(profile), &limits.to_bytes())?;
        }
        for (segment, bytes) in StepSegment::ALL.into_iter().zip(&self.segments) {
            put(segment.region(profile), bytes)?;
        }
        Ok(())
    }

    /// Let a VFO band keep `record`, and band B its step and mode for the segment
    /// of the frequency.
    fn keep_record(&mut self, vfo_band: VfoBand, record: StoredChannel) {
        if vfo_band.band() == Band::B {
            let segment = StepSegment::of(record.receive_frequency);
            if let Some(stored) = self.segments.get_mut(usize::from(segment.0)) {
                let mode = match record.mode.mode() {
                    OperatingMode::Dv | OperatingMode::Dr => 1,
                    OperatingMode::Am => 2,
                    _ => 0,
                };
                *stored = [record.receive_step.as_raw(), mode];
            }
        }
        self.band_mut(vfo_band).record = record;
    }

    /// Let `band` use the record of the VFO band that it is tuned to.
    fn use_vfo(&mut self, band: Band) {
        let record = self.band(self.selected(band)).record.clone();
        match band {
            Band::A => self.in_use_a = record,
            Band::B => self.in_use_b = record,
        }
    }

    const fn state(&self, band: Band) -> &BandState {
        match band {
            Band::A => &self.state_a,
            Band::B => &self.state_b,
        }
    }

    const fn state_mut(&mut self, band: Band) -> &mut BandState {
        match band {
            Band::A => &mut self.state_a,
            Band::B => &mut self.state_b,
        }
    }

    /// The VFO band of `band` that holds `frequency`.
    fn vfo_band_for(&self, band: Band, frequency: Frequency) -> Result<VfoBand, VfoError> {
        self.bands
            .iter()
            .find(|memory| memory.band.band() == band && memory.limits.contains(frequency))
            .map(|memory| memory.band)
            .ok_or(VfoError::OutsideLimits {
                band,
                hz: frequency.as_hz(),
            })
    }

    fn band_mut(&mut self, band: VfoBand) -> &mut VfoBandMemory {
        self.bands
            .get_mut(usize::from(band.index()))
            .unwrap_or_else(|| unreachable!("one memory per VFO band, in index order"))
    }
}

/// The `len` bytes at `address`, which is an address of PM Off, in `profile`.
pub(super) const fn at(profile: Profile, address: u32, len: u32) -> Region {
    let start = address + profile.offset();
    Region::const_new(start, start + len)
}

/// The record that `band` uses.
pub(super) const fn record_in_use(profile: Profile, band: Band) -> Region {
    match band {
        Band::A => at(profile, 0x5_0100, 40),
        Band::B => at(profile, 0x5_0128, 40),
    }
}

/// The five bytes of a [`BandState`].
const fn band_state(profile: Profile, band: Band) -> Region {
    match band {
        Band::A => at(profile, 0x5_0150, 5),
        Band::B => at(profile, 0x5_0160, 5),
    }
}

/// The two bytes for the mode of `band`: whether it is in CALL mode, and the
/// mode [`DR_MODE`] or another.
pub(super) const fn tuning(profile: Profile, band: Band) -> Region {
    match band {
        Band::A => at(profile, 0x5_0152, 2),
        Band::B => at(profile, 0x5_0162, 2),
    }
}

/// The setting Auto Repeater Offset, zero for off.
fn auto_repeater_offset(profile: Profile) -> Region {
    let field = &MenuFieldId::RADIO_AUTO_OFFSET.field().descriptor;
    field
        .region(Some(profile))
        .unwrap_or_else(|_| unreachable!("a profile was given"))
}

/// The record that a [`VfoError::Record`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfoRecord {
    /// The one that a band uses.
    InUse(Band),
    /// The one that a VFO band keeps.
    Band(VfoBand),
}

impl fmt::Display for VfoRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InUse(band) => write!(formatter, "the record that band {band} uses"),
            Self::Band(band) => write!(formatter, "the {band} VFO record"),
        }
    }
}

/// Why the VFO memory cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum VfoError {
    /// The VFO memory of the profile was not read from the radio.
    #[error("the VFO memory was not read: {0}")]
    NotRead(#[from] NotRead),
    /// A stored record cannot be read.
    #[error("{what}: {source}")]
    Record {
        /// The record.
        what: VfoRecord,
        /// What is wrong with it.
        source: ValidationError,
    },
    /// A band is tuned to a VFO band that it does not have.
    #[error("band {band}'s selected VFO band index {index} names none of its VFO bands")]
    Selection {
        /// The band.
        band: Band,
        /// The stored number of the VFO band.
        index: u8,
    },
    /// The stored number for the mode of a band is none of 0 (VFO), 1 (Memory) and
    /// 2 (DR).
    #[error("band {band} has the stored mode {value}, which is not VFO, Memory or DR")]
    TuningMode {
        /// The band.
        band: Band,
        /// The stored number.
        value: u8,
    },
    /// Stored limits are not in whole megahertz, reversed, or outside the VFO
    /// band.
    #[error("{band} limits {lower}..{end} Hz are not whole megahertz inside the band")]
    MalformedLimits {
        /// The VFO band.
        band: VfoBand,
        /// The stored lower limit in hertz.
        lower: u32,
        /// The first frequency above the stored upper limit, in hertz.
        end: u32,
    },
    /// New limits are reversed or outside the VFO band.
    #[error("{band} limits {lower_mhz} to {upper_mhz} MHz are reversed or outside the band")]
    InvalidLimits {
        /// The VFO band.
        band: VfoBand,
        /// The lower limit.
        lower_mhz: u16,
        /// The upper limit.
        upper_mhz: u16,
    },
    /// The frequency lies outside the limits of every VFO band of the band.
    #[error("no VFO band of band {band} holds {hz} Hz")]
    OutsideLimits {
        /// The band.
        band: Band,
        /// The receive frequency in hertz.
        hz: u32,
    },
    /// A frequency that the VFO band holds lies outside its new limits.
    #[error("the new {band} limits leave out a stored VFO record")]
    LimitsExcludeRecord {
        /// The VFO band.
        band: VfoBand,
    },
}
