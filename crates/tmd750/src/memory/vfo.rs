//! The VFO memory of a profile: the frequency that each band is tuned to in VFO
//! mode, the one that each VFO band was tuned to last, and the limits of the
//! VFO bands (Menu 100).
//!
//! Band A has four VFO bands and band B has six. Each of them keeps a record: a
//! frequency with its mode, step, shift and tones. Tuning to a frequency in
//! another VFO band goes on from the record of that VFO band.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::vfo::VfoMemory;
//! use kenwood_tmd750::types::{Band, Frequency, Profile};
//!
//! fn retune_band_b(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut vfo = VfoMemory::read(memory, Profile::PmOff)?;
//!     vfo.tune_frequency(Band::B, Frequency::from_mhz_str("446.1")?)?;
//!     vfo.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! The radio copies the record in use to that of its VFO band when it enters
//! programming mode, at the latest. A VFO band that was left before that can
//! still have an earlier record.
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
//! | `0x50154` | 1 | VFO band of band A, 0 to 3 |
//! | `0x50164` | 1 | VFO band of band B, 4 to 9 |
//! | `0x50200` | 4 × 48 | records of band A's VFO bands |
//! | `0x50300` | 5 × 48 | records of band B's first five VFO bands |
//! | `0x50400` | 48 | record of band B's last VFO band |
//! | `0x50488` | 10 × 8 | limits of the VFO bands |
//! | `0x504DA` | 17 × 2 | the steps of band B, one for each [`StepSegment`] |
//!
//! The VFO bands are in the order of [`VfoBand::ALL`]. The record of one has 40
//! bytes, a [`StoredChannel`], and eight more without a known meaning, which
//! are kept. Limits are two numbers in hertz, little-endian and in whole
//! megahertz: the lower limit, and the first frequency above the upper limit. A
//! step is followed by a byte for the mode, which is kept.

use std::fmt;

use checked_newtype::checked_integer_traits;

use super::{Configuration, MenuFieldId, NotRead};
use crate::error::{SettingName, ValidationError};
use crate::types::{
    Band, Frequency, OperatingMode, Page, Profile, Region, ShiftDirection, StepSize, StoredChannel,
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

/// Where the TM-D750A shifts by itself, from the User Manual: the first
/// frequency in hertz, the first one above, and the shift. Other frequencies
/// are simplex.
const TYPE_K_OFFSETS: [(u32, u32, ShiftDirection); 8] = [
    (145_100_000, 145_500_000, ShiftDirection::Minus),
    (146_000_000, 146_400_000, ShiftDirection::Plus),
    (146_600_000, 147_000_000, ShiftDirection::Minus),
    (147_000_000, 147_400_000, ShiftDirection::Plus),
    (147_600_000, 148_000_000, ShiftDirection::Minus),
    (223_920_000, 225_000_000, ShiftDirection::Minus),
    (442_000_000, 445_000_000, ShiftDirection::Plus),
    (447_000_000, 450_000_000, ShiftDirection::Minus),
];

/// The shift that the setting Auto Repeater Offset gives a TM-D750A.
fn type_k_shift(frequency: Frequency) -> ShiftDirection {
    let hz = frequency.as_hz();
    TYPE_K_OFFSETS
        .iter()
        .find(|(lower, end, _)| (*lower..*end).contains(&hz))
        .map_or(ShiftDirection::Simplex, |(_, _, shift)| *shift)
}

/// A range of frequencies for which band B remembers a step.
///
/// The radio remembers the step that is selected in a segment, and takes it
/// again when band B is tuned to a frequency there from another segment. These
/// are the segments that the official program knows for radio type `K`. Six of
/// them, 7 to 12, have the same range.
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

    /// The segment of a frequency, the first if there are several.
    #[must_use]
    pub fn of(frequency: Frequency) -> Self {
        let mhz = frequency.as_hz() / 1_000_000;
        Self::ALL
            .into_iter()
            .find(|segment| {
                let (lower, end) = segment.range_mhz();
                (u32::from(lower)..u32::from(end)).contains(&mhz)
            })
            .unwrap_or_else(|| unreachable!("the segments cover every Frequency"))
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

    /// The record.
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

/// The VFO memory of one profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfoMemory {
    profile: Profile,
    current_a: StoredChannel,
    current_b: StoredChannel,
    selected_a: VfoBand,
    selected_b: VfoBand,
    bands: [VfoBandMemory; 10],
    segments: [[u8; 2]; 17],
    auto_offset: bool,
}

impl VfoMemory {
    /// The pages holding the current record of `band` in this profile.
    /// Include them in [`Configuration::guarded_replacements`] when copying
    /// the VFO to a memory channel.
    #[must_use]
    pub fn current_pages(profile: Profile, band: Band) -> Vec<Page> {
        crate::protocol::mcp::regions::pages_holding(&[current(profile, band)])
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
    /// it does not have, and [`VfoError::MalformedLimits`] for limits that
    /// [`VfoLimits::new`] refuses or that are not in whole megahertz.
    pub fn read(memory: &Configuration, profile: Profile) -> Result<Self, VfoError> {
        let record = |region: Region, what: VfoRecord| {
            StoredChannel::from_bytes(&memory.array(region)?)
                .map_err(|source| VfoError::Record { what, source })
        };
        let selected = |band: Band| {
            let [index] = memory.array(selection(profile, band))?;
            VfoBand::from_index(index)
                .filter(|selected| selected.band() == band)
                .ok_or(VfoError::Selection { band, index })
        };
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
        Ok(Self {
            profile,
            current_a: record(current(profile, Band::A), VfoRecord::Current(Band::A))?,
            current_b: record(current(profile, Band::B), VfoRecord::Current(Band::B))?,
            selected_a: selected(Band::A)?,
            selected_b: selected(Band::B)?,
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

    /// The record that `band` uses in VFO mode. While PM Off is in use, the CAT
    /// command `FO` reports its records.
    #[must_use]
    pub const fn current(&self, band: Band) -> &StoredChannel {
        match band {
            Band::A => &self.current_a,
            Band::B => &self.current_b,
        }
    }

    /// The VFO band that `band` is tuned to.
    #[must_use]
    pub const fn selected(&self, band: Band) -> VfoBand {
        match band {
            Band::A => self.selected_a,
            Band::B => self.selected_b,
        }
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

    /// The step that band B remembers for `segment`, or `None` when the stored
    /// number stands for none.
    #[must_use]
    pub fn segment_step(&self, segment: StepSegment) -> Option<StepSize> {
        let [step, _mode] = self.segments.get(usize::from(segment.0)).copied()?;
        StepSize::try_from(step).ok()
    }

    /// Whether the setting Auto Repeater Offset is on in this profile.
    #[must_use]
    pub const fn auto_repeater_offset(&self) -> bool {
        self.auto_offset
    }

    /// What `band` would use after somebody enters a frequency on the radio, or
    /// sends it with the CAT command `FQ`: the VFO band and the record.
    ///
    /// 1. The record in use goes on when its VFO band holds the frequency.
    ///    Otherwise the record of the VFO band that holds it does.
    /// 2. Band B takes the step of the frequency's [`StepSegment`] if the record
    ///    was in another segment.
    /// 3. The frequency is rounded down to a multiple of the step, except for
    ///    the step of 8.33 kHz.
    /// 4. With [`Self::auto_repeater_offset`], the shift is the one that the
    ///    User Manual gives for the TM-D750A, unless the record is in DV mode,
    ///    reversed, or has a frequency of its own for transmitting.
    ///
    /// Everything else in the record stays.
    ///
    /// # Errors
    ///
    /// Returns [`VfoError::OutsideLimits`] when no VFO band of `band` holds the
    /// frequency, or the rounded one.
    pub fn frequency_record(
        &self,
        band: Band,
        frequency: Frequency,
    ) -> Result<(VfoBand, StoredChannel), VfoError> {
        let target = self.vfo_band_for(band, frequency)?;
        let start = if target == self.selected(band) {
            self.current(band)
        } else {
            &self.band(target).record
        };
        let mut record = start.clone();
        let segment = StepSegment::of(frequency);
        if band == Band::B
            && StepSegment::of(start.receive_frequency) != segment
            && let Some(step) = self.segment_step(segment)
        {
            record.receive_step = step;
        }
        let step = record.receive_step;
        let hz = if step == StepSize::Hz8330 {
            frequency.as_hz()
        } else {
            frequency.as_hz() / step.as_hz() * step.as_hz()
        };
        let outside = VfoError::OutsideLimits { band, hz };
        let tuned = Frequency::new(hz).map_err(|_| outside.clone())?;
        if !self.band(target).limits.contains(tuned) {
            return Err(outside);
        }
        record.receive_frequency = tuned;
        if self.auto_offset
            && !record.reverse
            && !record.split()
            && record.mode.mode() != OperatingMode::Dv
        {
            record.shift = type_k_shift(tuned);
        }
        Ok((target, record))
    }

    /// Tune `band` to a frequency, as [`Self::frequency_record`] says. Returns
    /// its new VFO band.
    ///
    /// # Errors
    ///
    /// Returns the error of [`Self::frequency_record`]; the memory then stays as
    /// it was.
    pub fn tune_frequency(
        &mut self,
        band: Band,
        frequency: Frequency,
    ) -> Result<VfoBand, VfoError> {
        let (_, record) = self.frequency_record(band, frequency)?;
        self.tune(band, record)
    }

    /// Let `band` use `record`, as the CAT command `FO` does. Returns its new
    /// VFO band, which keeps the record too. Band B also remembers the step for
    /// the [`StepSegment`] of the frequency.
    ///
    /// # Errors
    ///
    /// Returns [`VfoError::OutsideLimits`] when no VFO band of `band` holds the
    /// receive frequency; the memory then stays as it was.
    pub fn tune(&mut self, band: Band, record: StoredChannel) -> Result<VfoBand, VfoError> {
        let selected = self.vfo_band_for(band, record.receive_frequency)?;
        if band == Band::B {
            self.remember_step(&record);
        }
        self.band_mut(selected).record = record.clone();
        match band {
            Band::A => {
                self.current_a = record;
                self.selected_a = selected;
            }
            Band::B => {
                self.current_b = record;
                self.selected_b = selected;
            }
        }
        Ok(selected)
    }

    /// Let a VFO band keep `record`. If its band is tuned to this VFO band, it
    /// uses the record at once. Band B also remembers the step for the
    /// [`StepSegment`] of the frequency.
    ///
    /// # Errors
    ///
    /// Returns [`VfoError::OutsideLimits`] when the receive frequency lies
    /// outside the limits of the VFO band; the memory then stays as it was.
    pub fn set_band_record(
        &mut self,
        band: VfoBand,
        record: StoredChannel,
    ) -> Result<(), VfoError> {
        if !self.band(band).limits.contains(record.receive_frequency) {
            return Err(VfoError::OutsideLimits {
                band: band.band(),
                hz: record.receive_frequency.as_hz(),
            });
        }
        if band.band() == Band::B {
            self.remember_step(&record);
        }
        if self.selected(band.band()) == band {
            match band.band() {
                Band::A => self.current_a = record.clone(),
                Band::B => self.current_b = record.clone(),
            }
        }
        self.band_mut(band).record = record;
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
        if excluded(&self.band(band).record) || (selected && excluded(self.current(band.band()))) {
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
            put(current(profile, band), &self.current(band).to_bytes())?;
            put(selection(profile, band), &[self.selected(band).index()])?;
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

    /// Remember the step of `record` for the segment of its frequency.
    fn remember_step(&mut self, record: &StoredChannel) {
        let segment = StepSegment::of(record.receive_frequency);
        if let Some([step, _mode]) = self.segments.get_mut(usize::from(segment.0)) {
            *step = record.receive_step.as_raw();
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
const fn at(profile: Profile, address: u32, len: u32) -> Region {
    let start = address + profile.offset();
    Region::const_new(start, start + len)
}

/// The record that `band` uses.
const fn current(profile: Profile, band: Band) -> Region {
    match band {
        Band::A => at(profile, 0x5_0100, 40),
        Band::B => at(profile, 0x5_0128, 40),
    }
}

/// The VFO band that `band` is tuned to.
const fn selection(profile: Profile, band: Band) -> Region {
    match band {
        Band::A => at(profile, 0x5_0154, 1),
        Band::B => at(profile, 0x5_0164, 1),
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
    Current(Band),
    /// The one that a VFO band keeps.
    Band(VfoBand),
}

impl fmt::Display for VfoRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Current(band) => write!(formatter, "band {band}'s current VFO record"),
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
