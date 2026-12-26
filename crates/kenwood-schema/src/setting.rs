/// One choice of a setting.
///
/// Its names are those of Kenwood's programming software.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuOption {
    /// Stored number.
    pub raw: u64,
    /// Name in the code of the software, often one letter.
    pub member: &'static str,
    /// Text on the screen, if it is known.
    pub label: Option<&'static str>,
    /// Key of the text in the language file of the software, if it is there.
    pub resource_key: Option<&'static str>,
}

/// The unit in which people read a setting, and the calculation of the stored
/// number: `round(value * numerator / denominator)`.
///
/// ```
/// use kenwood_schema::StorageTransform;
///
/// // Seconds of an angle, stored as parts of a minute.
/// let seconds = StorageTransform::new("seconds", 10_000, 60).ok_or("no unit")?;
/// assert_eq!(seconds.encode_display(3.0), Some(500));
/// assert_eq!(seconds.decode_display(500), Some(3.0));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageTransform {
    input_unit: &'static str,
    numerator: u32,
    denominator: u32,
}

impl StorageTransform {
    /// Create the calculation. Returns `None` without a unit or if a number is 0.
    #[must_use]
    pub const fn new(input_unit: &'static str, numerator: u32, denominator: u32) -> Option<Self> {
        if input_unit.is_empty() || numerator == 0 || denominator == 0 {
            return None;
        }
        Some(Self {
            input_unit,
            numerator,
            denominator,
        })
    }

    /// Return the unit, such as `seconds`.
    #[must_use]
    pub const fn input_unit(self) -> &'static str {
        self.input_unit
    }

    /// Return the number by which a value is multiplied before it is stored.
    #[must_use]
    pub const fn numerator(self) -> u32 {
        self.numerator
    }

    /// Return the number by which the product is divided.
    #[must_use]
    pub const fn denominator(self) -> u32 {
        self.denominator
    }

    /// Calculate the value of a stored number, with one decimal as in Kenwood's
    /// software. Returns `None` for a number above 2^53, which an `f64` may not
    /// have exactly.
    #[must_use]
    pub fn decode_display(self, raw: u64) -> Option<f64> {
        const EXACT_INTEGER_BOUND: u64 = 1 << 53;
        if raw > EXACT_INTEGER_BOUND {
            return None;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "an f64 has every integer up to 2^53 exactly"
        )]
        let value = (raw as f64) * f64::from(self.denominator) / f64::from(self.numerator);
        Some((value * 10.0).round() / 10.0)
    }

    /// Calculate the number to store for a value.
    ///
    /// Returns `None` if the value is not finite, or if the number is negative or
    /// above 2^53. The radio can have a narrower range.
    #[must_use]
    pub fn encode_display(self, display: f64) -> Option<u64> {
        const EXACT_INTEGER_BOUND: f64 = 9_007_199_254_740_992.0;
        if !display.is_finite() {
            return None;
        }
        let encoded = (display * f64::from(self.numerator) / f64::from(self.denominator)).round();
        if !(0.0..=EXACT_INTEGER_BOUND).contains(&encoded) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the number is an integer from 0 to 2^53"
        )]
        Some(encoded as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::StorageTransform;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_value_is_stored_with_the_factor_and_read_with_one_decimal() -> TestResult {
        let seconds = StorageTransform::new("seconds", 10_000, 60).ok_or("refused")?;
        assert_eq!(seconds.encode_display(3.0), Some(500));
        assert_eq!(seconds.decode_display(500), Some(3.0));
        assert_eq!(seconds.encode_display(59.9), Some(9983));
        assert_eq!(seconds.decode_display(9983), Some(59.9));

        let one = StorageTransform::new("x", u32::MAX, u32::MAX).ok_or("refused")?;
        assert_eq!(one.decode_display(1), Some(1.0));
        assert_eq!(one.encode_display(1.0), Some(1));
        Ok(())
    }

    #[test]
    fn a_calculation_needs_a_unit_and_a_factor() {
        for (unit, numerator, denominator) in [("x", 0, 60), ("x", 10, 0), ("", 10, 1)] {
            let refused = StorageTransform::new(unit, numerator, denominator);
            assert_eq!(refused, None);
        }
    }

    #[test]
    fn numbers_that_a_float_or_the_memory_cannot_have_are_refused() -> TestResult {
        let one = StorageTransform::new("x", 1, 1).ok_or("refused")?;
        for display in [f64::NAN, f64::INFINITY, -1.0, 9_007_199_254_740_994.0] {
            assert_eq!(one.encode_display(display), None, "{display}");
        }
        assert_eq!(one.encode_display(9_007_199_254_740_992.0), Some(1 << 53));
        assert_eq!(one.decode_display((1 << 53) + 1), None);
        assert_eq!(one.decode_display(1 << 53), Some(9_007_199_254_740_992.0));
        Ok(())
    }
}
