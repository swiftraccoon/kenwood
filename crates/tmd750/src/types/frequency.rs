//! Frequencies, repeater offsets and frequency steps.

use std::fmt;

use checked_newtype::checked_integer_traits;

use crate::error::ValidationError;

/// The number of digits that a command has for a frequency or an offset.
pub const WIRE_DIGITS: usize = 10;

/// A frequency in hertz, from 108 to 524 MHz.
///
/// | Band | Receives |
/// |---|---|
/// | A | 108 to 174 MHz, 216 to 260 MHz, 410 to 470 MHz |
/// | B | 108 to 524 MHz |
///
/// The last frequency of each range is not received any more.
/// [`Band::receives`](crate::types::Band::receives) tells it for one frequency,
/// and [`Band::transmits`](crate::types::Band::transmits) whether the radio can
/// transmit there.
///
/// A band is tuned in [steps](StepSize), so it takes only a frequency that is a
/// multiple of its step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Frequency(u32);

checked_integer_traits!(Frequency, u32, as_hz, ValidationError);

impl Frequency {
    /// The lowest frequency, 108 MHz.
    pub const MIN_HZ: u32 = 108_000_000;
    /// The highest frequency, 524 MHz. No band receives it, but the radio can round
    /// up to it ([`Self::rounded_to`]) and show it then.
    pub const MAX_HZ: u32 = 524_000_000;

    /// Check a frequency in hertz.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::FrequencyOutOfRange`] below [`Self::MIN_HZ`] and
    /// above [`Self::MAX_HZ`].
    pub const fn new(hz: u32) -> Result<Self, ValidationError> {
        if hz < Self::MIN_HZ || hz > Self::MAX_HZ {
            Err(ValidationError::FrequencyOutOfRange { hz })
        } else {
            Ok(Self(hz))
        }
    }

    /// The frequency in hertz.
    #[must_use]
    pub const fn as_hz(self) -> u32 {
        self.0
    }

    /// The ten digits for a command, for example `0145190000`.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        format!("{:0width$}", self.0, width = WIRE_DIGITS)
    }

    /// Read the ten digits of a command.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidWireDigits`] for anything but ten digits,
    /// and the error of [`Self::new`].
    pub fn from_wire_str(text: &str) -> Result<Self, ValidationError> {
        Self::new(parse_wire_hz(text)?)
    }

    /// Read a frequency in megahertz, such as `145.190` or `446`.
    ///
    /// ```
    /// use kenwood_tmd750::types::Frequency;
    ///
    /// assert_eq!(Frequency::from_mhz_str("145.190")?.as_hz(), 145_190_000);
    /// assert!(Frequency::from_mhz_str("145.190 MHz").is_err());
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    ///
    /// It may have up to six digits after the point, but no sign, unit or other
    /// character.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidMegahertzText`] for a text of another
    /// form, and the error of [`Self::new`].
    pub fn from_mhz_str(text: &str) -> Result<Self, ValidationError> {
        let hz = megahertz_text_hz(text).ok_or_else(|| ValidationError::InvalidMegahertzText {
            text: text.to_owned(),
        })?;
        Self::new(hz)
    }

    /// Whether the frequency is a multiple of `step`.
    #[must_use]
    pub const fn is_aligned_to(self, step: StepSize) -> bool {
        self.multiple_below(step).0 == self.0
    }

    /// The frequency to which [`Radio::set_frequency`](crate::Radio::set_frequency)
    /// tunes a band with `step` when it is asked for this one.
    ///
    /// This is the next lower multiple of the step. Only close below a multiple the
    /// radio goes up to it, so that `118.016` stands for 118.016670 MHz: by at most
    /// 750 Hz with 6.25 and 12.5 kHz, and by at most 670 Hz with 8.33 kHz.
    ///
    /// ```
    /// use kenwood_tmd750::types::{Frequency, StepSize};
    ///
    /// let entered = Frequency::from_mhz_str("118.016")?;
    /// assert_eq!(entered.rounded_to(StepSize::Hz8330).to_string(), "118.016670 MHz");
    /// assert_eq!(entered.rounded_to(StepSize::Hz5000).to_string(), "118.015000 MHz");
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    #[must_use]
    pub const fn rounded_to(self, step: StepSize) -> Self {
        let reach = match step {
            StepSize::Hz6250 | StepSize::Hz12500 => 750,
            StepSize::Hz8330 => 670,
            _ => 0,
        };
        let reached = match self.checked_add_hz(reach) {
            Some(reached) => reached,
            // It is a multiple of the steps that reach it.
            None => Self(Self::MAX_HZ),
        };
        reached.multiple_below(step)
    }

    /// The highest multiple of `step` that is not above the frequency. The lowest
    /// frequency is a multiple of every step.
    const fn multiple_below(self, step: StepSize) -> Self {
        let above = match step {
            StepSize::Hz8330 => {
                let above_25_khz = self.0 % 25_000;
                match above_25_khz {
                    16_670.. => above_25_khz - 16_670,
                    8_330.. => above_25_khz - 8_330,
                    _ => above_25_khz,
                }
            }
            _ => self.0 % step.as_hz(),
        };
        Self(self.0 - above)
    }

    /// The frequency `offset_hz` higher, or `None` above [`Self::MAX_HZ`].
    #[must_use]
    pub const fn checked_add_hz(self, offset_hz: u32) -> Option<Self> {
        match self.0.checked_add(offset_hz) {
            Some(hz) if hz <= Self::MAX_HZ => Some(Self(hz)),
            _ => None,
        }
    }

    /// The frequency `offset_hz` lower, or `None` below [`Self::MIN_HZ`].
    #[must_use]
    pub const fn checked_sub_hz(self, offset_hz: u32) -> Option<Self> {
        match self.0.checked_sub(offset_hz) {
            Some(hz) if hz >= Self::MIN_HZ => Some(Self(hz)),
            _ => None,
        }
    }
}

impl fmt::Display for Frequency {
    /// Megahertz with six digits after the point, for example `145.190000 MHz`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}.{:06} MHz",
            self.0 / 1_000_000,
            self.0 % 1_000_000
        )
    }
}

/// A repeater offset in hertz, 0 to 29.95 MHz (Menu 140).
///
/// The menu of the radio goes through it in steps of 50 kHz. A command and
/// programming mode set any other number, too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OffsetFrequency(u32);

checked_integer_traits!(OffsetFrequency, u32, as_hz, ValidationError);

impl OffsetFrequency {
    /// No offset.
    pub const ZERO: Self = Self(0);
    /// The largest offset, 29.95 MHz.
    pub const MAX_HZ: u32 = 29_950_000;

    /// Read an unsigned offset in megahertz, such as `0.600`, with up to
    /// six digits after the decimal point. The shift direction is separate.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidMegahertzText`] for invalid decimal
    /// text or a value above `u32::MAX` hertz, and
    /// [`ValidationError::OffsetOutOfRange`] above [`Self::MAX_HZ`].
    pub fn from_mhz_str(text: &str) -> Result<Self, ValidationError> {
        let hz = megahertz_text_hz(text).ok_or_else(|| ValidationError::InvalidMegahertzText {
            text: text.to_owned(),
        })?;
        Self::new(hz)
    }

    /// Check an offset in hertz.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::OffsetOutOfRange`] above [`Self::MAX_HZ`].
    pub const fn new(hz: u32) -> Result<Self, ValidationError> {
        if hz > Self::MAX_HZ {
            Err(ValidationError::OffsetOutOfRange { hz })
        } else {
            Ok(Self(hz))
        }
    }

    /// An offset made of a constant, which is checked when it is compiled.
    pub(crate) const fn const_new(hz: u32) -> Self {
        assert!(hz <= Self::MAX_HZ, "an offset is at most 29.95 MHz");
        Self(hz)
    }

    /// The offset in hertz.
    #[must_use]
    pub const fn as_hz(self) -> u32 {
        self.0
    }

    /// The ten digits for a command, for example `0000600000`.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        format!("{:0width$}", self.0, width = WIRE_DIGITS)
    }
}

impl fmt::Display for OffsetFrequency {
    /// Megahertz with six digits after the point, for example `0.600000 MHz`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}.{:06} MHz",
            self.0 / 1_000_000,
            self.0 % 1_000_000
        )
    }
}

/// Where a channel transmits.
///
/// A command has one field for both. An offset ends at 29.95 MHz and a
/// frequency begins at 108 MHz, so the number says which one it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransmitSetting {
    /// This far from the receive frequency, in the direction of the
    /// [`ShiftDirection`](crate::types::ShiftDirection).
    Offset(OffsetFrequency),
    /// On a frequency of its own, as a split channel.
    Split(Frequency),
}

impl TransmitSetting {
    /// Read the ten digits of a command.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidWireDigits`] for anything but ten digits,
    /// and [`ValidationError::TransmitFieldOutOfRange`] for a number that is
    /// neither an offset nor a frequency.
    pub fn from_wire_str(text: &str) -> Result<Self, ValidationError> {
        let hz = parse_wire_hz(text)?;
        if let Ok(offset) = OffsetFrequency::new(hz) {
            return Ok(Self::Offset(offset));
        }
        Frequency::new(hz)
            .map(Self::Split)
            .map_err(|_| ValidationError::TransmitFieldOutOfRange { hz })
    }

    /// The ten digits for a command.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        match self {
            Self::Offset(offset) => offset.to_wire_string(),
            Self::Split(frequency) => frequency.to_wire_string(),
        }
    }
}

impl fmt::Display for TransmitSetting {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Offset(offset) => write!(formatter, "offset {offset}"),
            Self::Split(frequency) => write!(formatter, "split {frequency}"),
        }
    }
}

/// A frequency step (`SF`).
///
/// A band tunes only to multiples of its step. [`Self::for_frequency`] finds a
/// step for a frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepSize {
    /// 1 kHz (`0`).
    Hz1000 = 0,
    /// 2.5 kHz (`1`).
    Hz2500 = 1,
    /// 5 kHz (`2`).
    Hz5000 = 2,
    /// 6.25 kHz (`3`).
    Hz6250 = 3,
    /// 8.33 kHz (`4`), only below 136 MHz, where the air band is.
    ///
    /// It is a third of 25 kHz: 118.000000, 118.008330, 118.016670, 118.025000 MHz.
    Hz8330 = 4,
    /// 10 kHz (`5`).
    Hz10000 = 5,
    /// 12.5 kHz (`6`).
    Hz12500 = 6,
    /// 15 kHz (`7`).
    Hz15000 = 7,
    /// 20 kHz (`8`).
    Hz20000 = 8,
    /// 25 kHz (`9`).
    Hz25000 = 9,
    /// 30 kHz (`A`).
    Hz30000 = 10,
    /// 50 kHz (`B`).
    Hz50000 = 11,
    /// 100 kHz (`C`).
    Hz100000 = 12,
}

impl StepSize {
    /// All steps in the order of their numbers.
    pub const ALL: [Self; 13] = [
        Self::Hz1000,
        Self::Hz2500,
        Self::Hz5000,
        Self::Hz6250,
        Self::Hz8330,
        Self::Hz10000,
        Self::Hz12500,
        Self::Hz15000,
        Self::Hz20000,
        Self::Hz25000,
        Self::Hz30000,
        Self::Hz50000,
        Self::Hz100000,
    ];

    /// The first of the steps 5, 12.5, 6.25, 2.5, 1 and 8.33 kHz with which the
    /// radio tunes to `frequency`, or `None` for one between all of them.
    ///
    /// ```
    /// use kenwood_tmd750::types::{Frequency, StepSize};
    ///
    /// let channel = Frequency::from_mhz_str("446.00625")?;
    /// assert_eq!(StepSize::for_frequency(channel), Some(StepSize::Hz6250));
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    #[must_use]
    pub fn for_frequency(frequency: Frequency) -> Option<Self> {
        [
            Self::Hz5000,
            Self::Hz12500,
            Self::Hz6250,
            Self::Hz2500,
            Self::Hz1000,
            Self::Hz8330,
        ]
        .into_iter()
        .find(|step| step.fits(frequency))
    }

    /// Whether the radio tunes to `frequency` with this step.
    pub(crate) const fn fits(self, frequency: Frequency) -> bool {
        let radio_has_it = !matches!(self, Self::Hz8330) || frequency.as_hz() < 136_000_000;
        radio_has_it && frequency.is_aligned_to(self)
    }

    /// The step in hertz. That of 8.33 kHz is 8,330, of which several do not add up
    /// to a frequency with this step.
    #[must_use]
    pub const fn as_hz(self) -> u32 {
        match self {
            Self::Hz1000 => 1_000,
            Self::Hz2500 => 2_500,
            Self::Hz5000 => 5_000,
            Self::Hz6250 => 6_250,
            Self::Hz8330 => 8_330,
            Self::Hz10000 => 10_000,
            Self::Hz12500 => 12_500,
            Self::Hz15000 => 15_000,
            Self::Hz20000 => 20_000,
            Self::Hz25000 => 25_000,
            Self::Hz30000 => 30_000,
            Self::Hz50000 => 50_000,
            Self::Hz100000 => 100_000,
        }
    }

    /// The number of the step, 0 to 12.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }

    /// The number as the digit that a command carries, `0` to `9` and `A` to `C`.
    #[must_use]
    pub const fn wire_char(self) -> char {
        match self.as_raw() {
            raw @ 0..=9 => (b'0' + raw) as char,
            raw => (b'A' + raw - 10) as char,
        }
    }

    /// Read the digit of a command.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidStepSize`] for anything but one digit from
    /// `0` to `9` or `A` to `C`.
    pub fn from_wire_str(text: &str) -> Result<Self, ValidationError> {
        let invalid = || ValidationError::InvalidStepSize {
            value: text.to_owned(),
        };
        let mut chars = text.chars();
        let (Some(digit), None) = (chars.next(), chars.next()) else {
            return Err(invalid());
        };
        let raw = match digit {
            '0'..='9' => digit as u8 - b'0',
            'A'..='F' => digit as u8 - b'A' + 10,
            _ => return Err(invalid()),
        };
        Self::try_from(raw).map_err(|_| invalid())
    }
}

impl TryFrom<u8> for StepSize {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::ALL
            .into_iter()
            .find(|step| step.as_raw() == value)
            .ok_or_else(|| ValidationError::InvalidStepSize {
                value: value.to_string(),
            })
    }
}

impl fmt::Display for StepSize {
    /// Kilohertz as the User Manual writes them, for example `6.25 kHz`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hz = self.as_hz();
        if hz.is_multiple_of(1000) {
            write!(formatter, "{} kHz", hz / 1000)
        } else {
            let text = format!("{}.{:03}", hz / 1000, hz % 1000);
            write!(formatter, "{} kHz", text.trim_end_matches('0'))
        }
    }
}

/// Read a text in megahertz with up to six digits after the point, without
/// rounding. `None` for another form, and for more than `u32::MAX` hertz.
pub(crate) fn megahertz_text_hz(text: &str) -> Option<u32> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || (text.contains('.') && fraction.is_empty())
        || fraction.len() > 6
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let mhz: u32 = whole.parse().ok()?;
    let mut fraction_hz: u32 = 0;
    for byte in fraction
        .bytes()
        .chain(std::iter::repeat_n(b'0', 6 - fraction.len()))
    {
        fraction_hz = fraction_hz * 10 + u32::from(byte - b'0');
    }
    mhz.checked_mul(1_000_000)?.checked_add(fraction_hz)
}

fn parse_wire_hz(text: &str) -> Result<u32, ValidationError> {
    if text.len() != WIRE_DIGITS || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ValidationError::InvalidWireDigits {
            text: text.to_owned(),
            digits: WIRE_DIGITS,
        });
    }
    text.parse::<u32>()
        .map_err(|_| ValidationError::InvalidWireDigits {
            text: text.to_owned(),
            digits: WIRE_DIGITS,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn frequency_round_trips_the_wire_form() -> TestResult {
        let frequency = Frequency::from_wire_str("0145190000")?;
        assert_eq!(frequency.as_hz(), 145_190_000);
        assert_eq!(frequency.to_wire_string(), "0145190000");
        assert_eq!(frequency.to_string(), "145.190000 MHz");
        assert_eq!(
            Frequency::from_wire_str("0524000000")?.as_hz(),
            Frequency::MAX_HZ
        );
        let above = Frequency::from_wire_str("0524000001");
        assert!(
            matches!(
                above,
                Err(ValidationError::FrequencyOutOfRange { hz: 524_000_001 })
            ),
            "{above:?}"
        );
        for text in ["145190000", "01451900000", "0145190O00", "", "-145190000"] {
            let result = Frequency::from_wire_str(text);
            assert!(
                matches!(result, Err(ValidationError::InvalidWireDigits { .. })),
                "{text:?}: {result:?}"
            );
        }
        let low = Frequency::from_wire_str("0107999999");
        assert!(
            matches!(
                low,
                Err(ValidationError::FrequencyOutOfRange { hz: 107_999_999 })
            ),
            "{low:?}"
        );
        assert!(Frequency::new(Frequency::MAX_HZ + 1).is_err());
        Ok(())
    }

    #[test]
    fn megahertz_text_is_exact() -> TestResult {
        assert_eq!(OffsetFrequency::from_mhz_str("0.600")?.as_hz(), 600_000);
        assert_eq!(
            OffsetFrequency::from_mhz_str("29.950000")?.as_hz(),
            OffsetFrequency::MAX_HZ
        );
        assert!(
            matches!(
                OffsetFrequency::from_mhz_str("29.950001"),
                Err(ValidationError::OffsetOutOfRange { .. })
            ),
            "one hertz too high"
        );
        assert!(OffsetFrequency::from_mhz_str("-0.6").is_err(), "unsigned");
        assert_eq!(Frequency::from_mhz_str("145.190")?.as_hz(), 145_190_000);
        assert_eq!(Frequency::from_mhz_str("446")?.as_hz(), 446_000_000);
        assert_eq!(Frequency::from_mhz_str("144.390000")?.as_hz(), 144_390_000);
        for text in [
            "145.",
            ".190",
            "145.1900001",
            "145,190",
            "+145",
            "145 MHz",
            "",
        ] {
            let result = Frequency::from_mhz_str(text);
            assert!(
                matches!(result, Err(ValidationError::InvalidMegahertzText { .. })),
                "{text:?}: {result:?}"
            );
        }
        assert!(matches!(
            Frequency::from_mhz_str("600"),
            Err(ValidationError::FrequencyOutOfRange { hz: 600_000_000 })
        ));
        Ok(())
    }

    #[test]
    fn alignment_and_checked_arithmetic_respect_the_range() -> TestResult {
        let frequency = Frequency::new(145_190_000)?;
        assert!(frequency.is_aligned_to(StepSize::Hz5000));
        assert!(!frequency.is_aligned_to(StepSize::Hz6250));
        assert_eq!(
            frequency.checked_add_hz(5_000).map(Frequency::as_hz),
            Some(145_195_000)
        );
        assert_eq!(Frequency::new(Frequency::MAX_HZ)?.checked_add_hz(1), None);
        assert_eq!(Frequency::new(Frequency::MIN_HZ)?.checked_sub_hz(1), None);
        Ok(())
    }

    #[test]
    fn a_step_of_8_33_khz_divides_25_khz_into_three() -> TestResult {
        let raster = [
            118_000_000,
            118_008_330,
            118_016_670,
            118_025_000,
            118_033_330,
            118_041_670,
            118_050_000,
        ];
        for hz in raster {
            assert!(
                Frequency::new(hz)?.is_aligned_to(StepSize::Hz8330),
                "{hz} Hz is on the raster"
            );
        }
        for hz in [118_008_331, 118_016_660, 118_024_990, 118_029_170] {
            assert!(
                !Frequency::new(hz)?.is_aligned_to(StepSize::Hz8330),
                "{hz} Hz is not on the raster"
            );
        }
        Ok(())
    }

    #[test]
    fn rounding_goes_down_except_close_below_a_multiple() -> TestResult {
        for (asked, step, tuned) in [
            (433_920_000, StepSize::Hz25000, 433_900_000),
            (433_999_999, StepSize::Hz100000, 433_900_000),
            (146_522_499, StepSize::Hz2500, 146_520_000),
            (146_018_000, StepSize::Hz6250, 146_018_750),
            (146_017_999, StepSize::Hz6250, 146_012_500),
            (146_011_750, StepSize::Hz12500, 146_012_500),
            (146_011_749, StepSize::Hz12500, 146_000_000),
            (118_008_000, StepSize::Hz8330, 118_008_330),
            (118_016_000, StepSize::Hz8330, 118_016_670),
            (118_015_999, StepSize::Hz8330, 118_008_330),
            (118_024_330, StepSize::Hz8330, 118_025_000),
            (118_024_329, StepSize::Hz8330, 118_016_670),
            (Frequency::MIN_HZ, StepSize::Hz30000, Frequency::MIN_HZ),
            (523_999_249, StepSize::Hz6250, 523_993_750),
            (523_999_250, StepSize::Hz6250, Frequency::MAX_HZ),
            (523_999_999, StepSize::Hz12500, Frequency::MAX_HZ),
            (523_999_999, StepSize::Hz8330, Frequency::MAX_HZ),
            (523_999_999, StepSize::Hz5000, 523_995_000),
            (Frequency::MAX_HZ, StepSize::Hz30000, 523_980_000),
        ] {
            assert_eq!(
                Frequency::new(asked)?.rounded_to(step).as_hz(),
                tuned,
                "{asked} Hz with {step}"
            );
        }
        for step in StepSize::ALL {
            for hz in [118_000_000, 145_000_000, 446_100_000] {
                let tuned = Frequency::new(hz)?.rounded_to(step);
                assert_eq!(tuned.rounded_to(step), tuned, "{tuned} with {step}");
                assert!(tuned.is_aligned_to(step), "{tuned} with {step}");
            }
        }
        Ok(())
    }

    #[test]
    fn the_step_for_a_frequency_is_one_with_which_the_radio_tunes_to_it() -> TestResult {
        for (hz, step) in [
            (146_520_000, Some(StepSize::Hz5000)),
            (145_612_500, Some(StepSize::Hz12500)),
            (446_006_250, Some(StepSize::Hz6250)),
            (145_002_500, Some(StepSize::Hz2500)),
            (145_001_000, Some(StepSize::Hz1000)),
            (118_016_670, Some(StepSize::Hz8330)),
            (135_991_670, Some(StepSize::Hz8330)),
            (136_008_330, None),
            (145_000_500, None),
        ] {
            assert_eq!(
                StepSize::for_frequency(Frequency::new(hz)?),
                step,
                "{hz} Hz"
            );
        }
        assert!(
            !StepSize::Hz8330.fits(Frequency::new(145_000_000)?),
            "the radio takes 8.33 kHz only below 136 MHz"
        );
        Ok(())
    }

    #[test]
    fn transmit_setting_selects_the_range_from_the_value() -> TestResult {
        assert_eq!(
            TransmitSetting::from_wire_str("0000600000")?,
            TransmitSetting::Offset(OffsetFrequency::new(600_000)?)
        );
        assert_eq!(
            TransmitSetting::from_wire_str("0446000000")?,
            TransmitSetting::Split(Frequency::new(446_000_000)?)
        );
        assert_eq!(
            TransmitSetting::from_wire_str("0029950000")?.to_wire_string(),
            "0029950000"
        );
        let between = TransmitSetting::from_wire_str("0050000000");
        assert!(
            matches!(
                between,
                Err(ValidationError::TransmitFieldOutOfRange { hz: 50_000_000 })
            ),
            "{between:?}"
        );
        assert!(OffsetFrequency::new(OffsetFrequency::MAX_HZ + 1).is_err());
        assert_eq!(OffsetFrequency::new(600_000)?.to_string(), "0.600000 MHz");
        Ok(())
    }

    #[test]
    fn step_sizes_follow_the_wire_digits_and_the_manual_table() -> TestResult {
        let expected = [
            ('0', 1_000, "1 kHz"),
            ('1', 2_500, "2.5 kHz"),
            ('2', 5_000, "5 kHz"),
            ('3', 6_250, "6.25 kHz"),
            ('4', 8_330, "8.33 kHz"),
            ('5', 10_000, "10 kHz"),
            ('6', 12_500, "12.5 kHz"),
            ('7', 15_000, "15 kHz"),
            ('8', 20_000, "20 kHz"),
            ('9', 25_000, "25 kHz"),
            ('A', 30_000, "30 kHz"),
            ('B', 50_000, "50 kHz"),
            ('C', 100_000, "100 kHz"),
        ];
        for (index, (digit, hz, label)) in expected.into_iter().enumerate() {
            let step = StepSize::from_wire_str(&digit.to_string())?;
            assert_eq!(Some(&step), StepSize::ALL.get(index));
            assert_eq!(step.as_hz(), hz);
            assert_eq!(step.wire_char(), digit);
            assert_eq!(step.to_string(), label);
            assert_eq!(StepSize::try_from(step.as_raw())?, step);
        }
        for text in ["D", "F", "10", "a", "", "12"] {
            assert!(StepSize::from_wire_str(text).is_err(), "{text:?}");
        }
        assert!(StepSize::try_from(13).is_err());
        Ok(())
    }
}
