//! The types of the fields of a repeater or hotspot.

use std::fmt;

use checked_newtype::{checked_integer_traits, forward_formats};

use super::RepeaterListError;
use crate::types::frequency::megahertz_text_hz;
use crate::types::{Latitude, Longitude, Place};

/// The highest offset of a repeater below [`WIDE_OFFSETS_FROM_HZ`].
const NARROW_OFFSET_HZ: u32 = 59_995_000;
/// From this frequency on an offset can be up to [`RepeaterOffset::MAX_HZ`].
const WIDE_OFFSETS_FROM_HZ: u32 = 500_000_000;
/// The highest stored number of a time zone, UTC+14:00.
const MAX_QUARTER_HOURS: u8 = 112;

/// Whether the radio can store a frequency or an offset as it is: it has steps
/// of 5 and of 6.25 kHz.
const fn is_on_a_step(hertz: u32) -> bool {
    hertz.is_multiple_of(5_000) || hertz.is_multiple_of(6_250)
}

/// The step that is nearest to `hertz`, as the radio rounds a frequency or an
/// offset in a list file. Of two that are equally near it takes one of 5 kHz,
/// and the lower one.
pub(in crate::memory) fn nearest_step(hertz: u32) -> u32 {
    let around = [5_000, 6_250].map(|step| {
        let below = hertz - hertz % step;
        [below, below.saturating_add(step)]
    });
    let nearest = around
        .into_iter()
        .flatten()
        .min_by_key(|candidate| candidate.abs_diff(hertz));
    nearest.unwrap_or(hertz)
}

/// Read megahertz with up to six decimals.
fn hertz_from(megahertz: &str) -> Result<u32, RepeaterListError> {
    megahertz_text_hz(megahertz).ok_or_else(|| RepeaterListError::InvalidMegahertzText {
        text: megahertz.to_owned(),
    })
}

fn write_megahertz(formatter: &mut fmt::Formatter<'_>, hertz: u32) -> fmt::Result {
    write!(
        formatter,
        "{}.{:06} MHz",
        hertz / 1_000_000,
        hertz % 1_000_000
    )
}

/// The frequency on which a repeater transmits: 30 kHz to 1399.995 MHz, a
/// multiple of 5 or of 6.25 kHz.
///
/// ```
/// use kenwood_tmd750::memory::repeater_list::RepeaterFrequency;
///
/// let frequency = RepeaterFrequency::from_mhz_str("433.6125")?;
/// assert_eq!(frequency.as_hz(), 433_612_500);
/// assert!(RepeaterFrequency::from_mhz_str("433.612").is_err());
/// # Ok::<(), kenwood_tmd750::memory::repeater_list::RepeaterListError>(())
/// ```
///
/// Kenwood's list has repeaters from 29 MHz to 1.3 GHz, and the radio does not
/// receive all of these. So this is no [`Frequency`](crate::types::Frequency).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepeaterFrequency(u32);

checked_integer_traits!(RepeaterFrequency, u32, as_hz, RepeaterListError);

impl RepeaterFrequency {
    /// The lowest frequency, 30 kHz.
    pub const MIN_HZ: u32 = 30_000;
    /// The highest frequency, 1399.995 MHz.
    pub const MAX_HZ: u32 = 1_399_995_000;

    /// A frequency in hertz.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::Frequency`] below [`Self::MIN_HZ`], above
    /// [`Self::MAX_HZ`] and between the steps of 5 and 6.25 kHz.
    pub const fn new(hertz: u32) -> Result<Self, RepeaterListError> {
        if hertz >= Self::MIN_HZ && hertz <= Self::MAX_HZ && is_on_a_step(hertz) {
            Ok(Self(hertz))
        } else {
            Err(RepeaterListError::Frequency { hertz })
        }
    }

    /// The frequency that a text gives in megahertz, such as `448.375` or `1291`.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::InvalidMegahertzText`] for another text and for
    /// one with more than six decimals, and the error of [`Self::new`].
    pub fn from_mhz_str(text: &str) -> Result<Self, RepeaterListError> {
        Self::new(hertz_from(text)?)
    }

    /// The frequency in hertz.
    #[must_use]
    pub const fn as_hz(self) -> u32 {
        self.0
    }

    /// The highest offset of a repeater on this frequency: 59.995 MHz, and from
    /// 500 MHz on [`RepeaterOffset::MAX_HZ`].
    #[must_use]
    pub const fn max_offset(self) -> RepeaterOffset {
        if self.0 < WIDE_OFFSETS_FROM_HZ {
            RepeaterOffset(NARROW_OFFSET_HZ)
        } else {
            RepeaterOffset(RepeaterOffset::MAX_HZ)
        }
    }
}

impl fmt::Display for RepeaterFrequency {
    /// Writes megahertz with six decimals, such as `434.320000 MHz`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_megahertz(formatter, self.0)
    }
}

/// How far from its frequency a repeater listens: 0 to 99.995 MHz, a multiple
/// of 5 or of 6.25 kHz.
///
/// Below 500 MHz a repeater can have at most 59.995 MHz, which
/// [`RepeaterFrequency::max_offset`] tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct RepeaterOffset(u32);

checked_integer_traits!(RepeaterOffset, u32, as_hz, RepeaterListError);

impl RepeaterOffset {
    /// No offset.
    pub const ZERO: Self = Self(0);
    /// The highest offset, 99.995 MHz.
    pub const MAX_HZ: u32 = 99_995_000;

    /// An offset in hertz.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::Offset`] above [`Self::MAX_HZ`] and between the
    /// steps of 5 and 6.25 kHz.
    pub const fn new(hertz: u32) -> Result<Self, RepeaterListError> {
        if hertz <= Self::MAX_HZ && is_on_a_step(hertz) {
            Ok(Self(hertz))
        } else {
            Err(RepeaterListError::Offset { hertz })
        }
    }

    /// The offset that a text gives in megahertz, such as `0.6` or `5`.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::InvalidMegahertzText`] for another text and for
    /// one with more than six decimals, and the error of [`Self::new`].
    pub fn from_mhz_str(text: &str) -> Result<Self, RepeaterListError> {
        Self::new(hertz_from(text)?)
    }

    /// The offset in hertz.
    #[must_use]
    pub const fn as_hz(self) -> u32 {
        self.0
    }
}

impl fmt::Display for RepeaterOffset {
    /// Writes megahertz with six decimals, such as `0.600000 MHz`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_megahertz(formatter, self.0)
    }
}

/// Fields that store a number for each of a few values.
macro_rules! stored_choice {
    ($name:ident, $field:literal, {$($variant:ident = $number:literal, $text:literal;)+}) => {
        impl $name {
            pub(super) const fn from_stored(value: u8) -> Result<Self, RepeaterListError> {
                match value {
                    $($number => Ok(Self::$variant),)+
                    _ => Err(RepeaterListError::UnknownValue {
                        field: $field,
                        value,
                    }),
                }
            }

            pub(super) const fn to_stored(self) -> u8 {
                match self {
                    $(Self::$variant => $number,)+
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(match self {
                    $(Self::$variant => $text,)+
                })
            }
        }
    };
}

/// On which side of its own frequency a repeater listens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepeaterShift {
    /// On its own frequency, whatever its [offset](RepeaterOffset) is.
    Off,
    /// Below it.
    Minus,
    /// Above it.
    Plus,
}

stored_choice!(RepeaterShift, "shift", {
    Off = 0, "off";
    Minus = 1, "-";
    Plus = 2, "+";
});

/// The mode of a repeater, with its name in the list files of the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepeaterMode {
    /// `Digital`: a D-STAR repeater. The DR mode of the radio uses these alone.
    Digital,
    /// `FM`: an analog repeater.
    Fm,
    /// `FM-N`: an analog repeater with narrow FM.
    FmNarrow,
}

stored_choice!(RepeaterMode, "mode", {
    Digital = 0, "Digital";
    Fm = 1, "FM";
    FmNarrow = 2, "FM-N";
});

/// How good the position of a repeater is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionAccuracy {
    /// The place is about there.
    Approximate,
    /// The place is there.
    Exact,
}

stored_choice!(PositionAccuracy, "accuracy of the position", {
    Approximate = 1, "approximate";
    Exact = 2, "exact";
});

/// Where a repeater is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RepeaterPosition {
    /// How good the position is.
    pub accuracy: PositionAccuracy,
    /// The latitude.
    pub latitude: Latitude,
    /// The longitude.
    pub longitude: Longitude,
}

/// The position without its accuracy.
impl From<RepeaterPosition> for Place {
    fn from(position: RepeaterPosition) -> Self {
        Self {
            latitude: position.latitude,
            longitude: position.longitude,
        }
    }
}

/// Which radios take the repeater from a list file, with the names of the three
/// columns.
///
/// A radio looks at the column of the
/// [part of the world](kenwood_card::repeater_list::Market) for which it was
/// made. In the memory of a radio the three say nothing more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RepeaterModels {
    /// The column `TH-D74A`: the radios for the Americas.
    pub th_d74a: bool,
    /// The column `TH-D74E`: the radios for Europe.
    pub th_d74e: bool,
    /// The column `TH-D74`: all other radios.
    pub th_d74: bool,
}

impl RepeaterModels {
    /// Every radio.
    pub const ALL: Self = Self {
        th_d74a: true,
        th_d74e: true,
        th_d74: true,
    };
}

/// The time zone of a repeater, in quarters of an hour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UtcOffset(u8);

forward_formats!(UtcOffset, minutes: Binary, Octal, LowerHex, UpperHex);

impl TryFrom<i16> for UtcOffset {
    type Error = RepeaterListError;
    fn try_from(value: i16) -> Result<Self, Self::Error> {
        Self::from_minutes(value)
    }
}

impl From<UtcOffset> for i16 {
    fn from(value: UtcOffset) -> Self {
        value.minutes()
    }
}

impl UtcOffset {
    /// UTC itself.
    pub const UTC: Self = Self(56);

    /// The time zone that is this many minutes east of UTC.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::UtcOffsetOutOfRange`] unless `minutes` is
    /// a multiple of 15 from -840 to 840.
    pub fn from_minutes(minutes: i16) -> Result<Self, RepeaterListError> {
        let refused = || RepeaterListError::UtcOffsetOutOfRange { minutes };
        if minutes % 15 != 0 {
            return Err(refused());
        }
        let quarter_hours =
            u8::try_from((i32::from(minutes) + 840) / 15).map_err(|_negative| refused())?;
        Self::from_stored(quarter_hours).map_err(|_beyond| refused())
    }

    pub(super) const fn from_stored(quarter_hours: u8) -> Result<Self, RepeaterListError> {
        if quarter_hours > MAX_QUARTER_HOURS {
            return Err(RepeaterListError::UnknownValue {
                field: "time zone",
                value: quarter_hours,
            });
        }
        Ok(Self(quarter_hours))
    }

    pub(super) const fn to_stored(self) -> u8 {
        self.0
    }

    /// The minutes east of UTC, -840 to 840.
    #[must_use]
    pub fn minutes(self) -> i16 {
        i16::from(self.0) * 15 - 840
    }
}

/// UTC.
impl Default for UtcOffset {
    fn default() -> Self {
        Self::UTC
    }
}

impl fmt::Display for UtcOffset {
    /// Writes hours and minutes, such as `+09:00` or `-03:30`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let minutes = self.minutes();
        let sign = if minutes < 0 { '-' } else { '+' };
        let magnitude = minutes.unsigned_abs();
        write!(
            formatter,
            "{sign}{:02}:{:02}",
            magnitude / 60,
            magnitude % 60
        )
    }
}

macro_rules! table_index {
    ($name:ident, $raw:ty, $count:literal, $field:literal) => {
        #[doc = concat!("The number of a ", $field, ", counted from 0; there are ", $count, ".")]
        ///
        /// A list file counts from 1.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name($raw);

        checked_integer_traits!($name, $raw, get, RepeaterListError);

        impl $name {
            /// How many there are.
            pub const COUNT: $raw = $count;

            /// The one with this number, counted from 0.
            ///
            /// # Errors
            ///
            /// Returns [`RepeaterListError::IndexOutOfRange`] from
            /// [`Self::COUNT`] on.
            pub const fn new(index: $raw) -> Result<Self, RepeaterListError> {
                if index < Self::COUNT {
                    Ok(Self(index))
                } else {
                    Err(RepeaterListError::IndexOutOfRange {
                        table: $field,
                        index: index as u32,
                        count: Self::COUNT as u32,
                    })
                }
            }

            /// The number.
            #[must_use]
            pub const fn get(self) -> $raw {
                self.0
            }
        }
    };
}

table_index!(RegionIndex, u8, 6, "world region");
table_index!(CountryIndex, u8, 150, "country");
table_index!(GroupIndex, u16, 300, "group");

/// Where the radio lists a repeater: Menu 210 asks for a world region, then for
/// a country, then for a group, and shows the repeaters of the group.
///
/// [`RepeaterNames`](super::RepeaterNames) has the names, and finds a place by
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RepeaterPlace {
    /// The world region, such as `Asia`.
    pub region: RegionIndex,
    /// The country, such as `Japan`.
    pub country: CountryIndex,
    /// The group, such as `JA1 : Kanto`.
    pub group: GroupIndex,
}

/// A part of the repeater list: the repeaters that the radio shows below one
/// line of Menu 210.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepeaterArea {
    /// The repeaters of a world region.
    Region(RegionIndex),
    /// The repeaters of a country in a world region.
    Country(RegionIndex, CountryIndex),
    /// The repeaters of one group in a country.
    Group(RepeaterPlace),
}

impl RepeaterArea {
    /// Whether a repeater at `place` belongs to it.
    #[must_use]
    pub fn contains(self, place: RepeaterPlace) -> bool {
        match self {
            Self::Region(region) => region == place.region,
            Self::Country(region, country) => (region, country) == (place.region, place.country),
            Self::Group(group) => group == place,
        }
    }
}
