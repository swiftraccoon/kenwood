//! A radio frequency.

use std::fmt;

use crate::error::{ProtocolError, ValidationError};
use crate::types::mode::StepSize;

/// A radio frequency or a repeater offset, in Hz.
///
/// Any `u32` is allowed, up to 4294.967295 MHz. [`Band`](crate::types::Band)
/// lists what the radio receives and transmits.
///
/// It prints in MHz with three decimals, and with more, up to six, if it needs
/// them.
///
/// ```
/// use kenwood_thd75::types::{Frequency, StepSize};
///
/// let frequency = Frequency::from_mhz_str("146.520")?;
/// assert_eq!(frequency.as_hz(), 146_520_000);
/// assert!(frequency.is_aligned_to(StepSize::Hz5000));
/// assert_eq!(frequency.to_string(), "146.520 MHz");
/// assert_eq!(Frequency::new(144_987_500).to_string(), "144.9875 MHz");
/// # Ok::<(), kenwood_thd75::error::ValidationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Frequency(u32);

impl Frequency {
    /// A frequency in Hz.
    #[must_use]
    pub const fn new(hz: u32) -> Self {
        Self(hz)
    }

    /// A frequency in kHz, `None` above 4,294,967 kHz.
    #[must_use]
    pub const fn from_khz(khz: u32) -> Option<Self> {
        match khz.checked_mul(1_000) {
            Some(hz) => Some(Self(hz)),
            None => None,
        }
    }

    /// The frequency `offset_hz` higher, `None` if it does not fit into a `u32`.
    #[must_use]
    pub const fn checked_add_hz(self, offset_hz: u32) -> Option<Self> {
        match self.0.checked_add(offset_hz) {
            Some(hz) => Some(Self(hz)),
            None => None,
        }
    }

    /// The frequency `offset_hz` lower, `None` if it would be below 0.
    #[must_use]
    pub const fn checked_sub_hz(self, offset_hz: u32) -> Option<Self> {
        match self.0.checked_sub(offset_hz) {
            Some(hz) => Some(Self(hz)),
            None => None,
        }
    }

    /// The frequency moved up or down by `offset_hz`, `None` if it does not fit
    /// into a `u32`.
    #[must_use]
    pub fn checked_offset_hz(self, offset_hz: i64) -> Option<Self> {
        let adjusted = i64::from(self.0).checked_add(offset_hz)?;
        u32::try_from(adjusted).ok().map(Self)
    }

    /// The frequency in Hz.
    #[must_use]
    pub const fn as_hz(self) -> u32 {
        self.0
    }

    /// The frequency in kHz.
    #[must_use]
    pub fn as_khz(self) -> f64 {
        f64::from(self.0) / 1_000.0
    }

    /// The frequency in MHz.
    #[must_use]
    pub fn as_mhz(self) -> f64 {
        f64::from(self.0) / 1_000_000.0
    }

    /// The ten digits of a CAT command, such as `0145000000` for 145 MHz.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        format!("{:010}", self.0)
    }

    /// Reads the ten digits of a CAT command.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::FieldParse`] unless the text has ten digits and is at
    /// most 4294967295.
    pub fn from_wire_string(s: &str) -> Result<Self, ProtocolError> {
        Self::from_wire_field(s, "FQ", "frequency")
    }

    /// Reads the ten digits. An error names `command` and `field`.
    pub(crate) fn from_wire_field(
        s: &str,
        command: &str,
        field: &str,
    ) -> Result<Self, ProtocolError> {
        if s.len() != 10 || !s.as_bytes().iter().all(u8::is_ascii_digit) {
            return Err(ProtocolError::FieldParse {
                command: command.to_owned(),
                field: field.to_owned(),
                detail: format!("expected exactly 10 ASCII decimal digits, got {s:?}"),
            });
        }
        let hz: u32 = s.parse().map_err(|_| ProtocolError::FieldParse {
            command: command.to_owned(),
            field: field.to_owned(),
            detail: format!("frequency above 4294967295 Hz: {s:?}"),
        })?;
        Ok(Self(hz))
    }

    /// Reads a number of MHz such as `145.190`, `435` or `0.000001`, with at most
    /// six decimals.
    ///
    /// There must be a digit on each side of the point. A sign, a unit, an exponent
    /// and separators between digits are refused.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidTextValue`] for any other text and above
    /// 4294.967295.
    pub fn from_mhz_str(text: &str) -> Result<Self, ValidationError> {
        const DETAIL: &str = "must be an unsigned decimal megahertz value with at most six \
                              fractional digits, 0-4294.967295 MHz";
        /// Hz multiplier for a fractional part of the indexed length.
        const SCALES: [u64; 7] = [1_000_000, 100_000, 10_000, 1_000, 100, 10, 1];
        let invalid = |reason: &str| ValidationError::InvalidTextValue {
            name: "frequency",
            value: text.to_owned(),
            detail: DETAIL,
            reason: reason.to_owned(),
        };

        let (whole, fraction) = match text.split_once('.') {
            Some((whole, fraction)) => (whole, fraction),
            None => (text, ""),
        };
        if whole.is_empty() {
            return Err(invalid("missing digits before the decimal point"));
        }
        if text.contains('.') && fraction.is_empty() {
            return Err(invalid("missing digits after the decimal point"));
        }
        if !whole.bytes().all(|byte| byte.is_ascii_digit())
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(invalid("contains a character other than a decimal digit"));
        }
        let scale = SCALES
            .get(fraction.len())
            .copied()
            .ok_or_else(|| invalid("more than six fractional digits is below 1 Hz resolution"))?;
        let megahertz: u64 = whole
            .parse()
            .map_err(|_| invalid("integer part exceeds the representable range"))?;
        let fraction_hz = if fraction.is_empty() {
            0
        } else {
            let digits: u64 = fraction
                .parse()
                .map_err(|_| invalid("fractional part exceeds the representable range"))?;
            digits * scale
        };
        let hz = megahertz
            .checked_mul(1_000_000)
            .and_then(|hz| hz.checked_add(fraction_hz))
            .ok_or_else(|| invalid("exceeds 4294.967295 MHz"))?;
        let hz = u32::try_from(hz).map_err(|_| invalid("exceeds 4294.967295 MHz"))?;
        Ok(Self(hz))
    }

    /// Whether the frequency is a multiple of `step`. The 8.33 kHz step counts as
    /// 8,330 Hz.
    #[must_use]
    pub const fn is_aligned_to(self, step: StepSize) -> bool {
        self.0.is_multiple_of(step.as_hz())
    }

    /// The four bytes of the frequency in the memory, lowest first.
    #[must_use]
    pub const fn to_le_bytes(self) -> [u8; 4] {
        self.0.to_le_bytes()
    }

    /// Reads the four bytes of a frequency in the memory, lowest first.
    #[must_use]
    pub const fn from_le_bytes(bytes: [u8; 4]) -> Self {
        Self(u32::from_le_bytes(bytes))
    }
}

impl fmt::Display for Frequency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut decimals = 6;
        let mut fraction = self.0 % 1_000_000;
        while decimals > 3 && fraction.is_multiple_of(10) {
            fraction /= 10;
            decimals -= 1;
        }
        write!(f, "{}.{fraction:0decimals$} MHz", self.0 / 1_000_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_construction() {
        let f = Frequency::new(145_000_000);
        assert_eq!(f.as_hz(), 145_000_000);
    }

    #[test]
    fn frequency_construction_from_khz_and_checked_offsets() {
        let simplex = Frequency::new(146_520_000);
        assert_eq!(Frequency::from_khz(146_520), Some(simplex));
        assert_eq!(
            simplex.checked_add_hz(600_000),
            Some(Frequency::new(147_120_000))
        );
        assert_eq!(
            simplex.checked_sub_hz(600_000),
            Some(Frequency::new(145_920_000))
        );
        assert_eq!(
            simplex.checked_offset_hz(-600_000),
            Some(Frequency::new(145_920_000))
        );
        assert_eq!(Frequency::new(0).checked_sub_hz(1), None);
        assert_eq!(Frequency::new(u32::MAX).checked_add_hz(1), None);
        assert_eq!(Frequency::from_khz(u32::MAX), None);
    }

    #[test]
    fn frequency_display_mhz() {
        let f = Frequency::new(145_000_000);
        assert!((f.as_mhz() - 145.0).abs() < f64::EPSILON);
    }

    #[test]
    fn frequency_display_khz() {
        let f = Frequency::new(145_500_000);
        assert!((f.as_khz() - 145_500.0).abs() < f64::EPSILON);
    }

    #[test]
    fn frequency_wire_format() {
        let f = Frequency::new(145_000_000);
        assert_eq!(f.to_wire_string(), "0145000000");
    }

    #[test]
    fn frequency_from_wire() -> Result<(), Box<dyn std::error::Error>> {
        let f = Frequency::from_wire_string("0145000000")?;
        assert_eq!(f.as_hz(), 145_000_000);
        Ok(())
    }

    #[test]
    fn frequency_from_wire_invalid() {
        for malformed in [
            "not_a_number",
            "12345",
            "+145000000",
            "-145000000",
            "014500000 ",
        ] {
            assert!(
                Frequency::from_wire_string(malformed).is_err(),
                "non-wire frequency form was accepted: {malformed:?}"
            );
        }
    }

    #[test]
    fn ten_digits_above_the_limit_are_reported_as_too_high() {
        let result = Frequency::from_wire_string("4294967296");
        assert!(
            matches!(&result, Err(ProtocolError::FieldParse { detail, .. })
                if detail.starts_with("frequency above")),
            "{result:?}"
        );
    }

    #[test]
    fn a_frequency_prints_all_of_its_value() -> Result<(), Box<dyn std::error::Error>> {
        for (hertz, text) in [
            (145_190_000, "145.190"),
            (445_000_000, "445.000"),
            (50_125_000, "50.125"),
            (0, "0.000"),
            (144_987_500, "144.9875"),
            (446_006_250, "446.00625"),
            (118_008_330, "118.00833"),
            (100_000_020, "100.00002"),
            (1, "0.000001"),
            (u32::MAX, "4294.967295"),
        ] {
            let frequency = Frequency::new(hertz);
            assert_eq!(frequency.to_string(), format!("{text} MHz"), "{hertz} Hz");
            assert_eq!(Frequency::from_mhz_str(text)?, frequency, "{text}");
        }
        Ok(())
    }

    #[test]
    fn frequency_from_bytes_le() {
        let bytes = 145_000_000u32.to_le_bytes();
        let f = Frequency::from_le_bytes(bytes);
        assert_eq!(f.as_hz(), 145_000_000);
    }

    #[test]
    fn frequency_to_bytes_le() {
        let f = Frequency::new(145_000_000);
        assert_eq!(f.to_le_bytes(), 145_000_000u32.to_le_bytes());
    }

    #[test]
    fn frequency_from_mhz_str_parses_exact_decimals() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(Frequency::from_mhz_str("145.190")?.as_hz(), 145_190_000);
        assert_eq!(Frequency::from_mhz_str("145.19")?.as_hz(), 145_190_000);
        assert_eq!(Frequency::from_mhz_str("435")?.as_hz(), 435_000_000);
        assert_eq!(Frequency::from_mhz_str("0.100")?.as_hz(), 100_000);
        assert_eq!(Frequency::from_mhz_str("0.000001")?.as_hz(), 1);
        assert_eq!(Frequency::from_mhz_str("4294.967295")?.as_hz(), u32::MAX);
        Ok(())
    }

    #[test]
    fn frequency_from_mhz_str_rejects_non_representable_input() {
        for rejected in [
            "",
            ".",
            "145.",
            ".190",
            "145.1234567",
            "4294.967296",
            "abc",
            "145.19 MHz",
            "-145.190",
            "+145.190",
            "1e3",
            "145..190",
            "145,190",
        ] {
            let result = Frequency::from_mhz_str(rejected);
            assert!(
                result.is_err(),
                "non-representable MHz text was accepted: {rejected:?} -> {result:?}"
            );
        }
    }

    #[test]
    fn frequency_alignment_uses_integer_raster() {
        use crate::types::StepSize;
        assert!(Frequency::new(146_520_000).is_aligned_to(StepSize::Hz5000));
        assert!(!Frequency::new(146_522_000).is_aligned_to(StepSize::Hz5000));
        assert!(Frequency::new(83_300_000).is_aligned_to(StepSize::Hz8330));
        assert!(!Frequency::new(118_005_000).is_aligned_to(StepSize::Hz8330));
        assert!(Frequency::new(0).is_aligned_to(StepSize::Hz12500));
    }
}
