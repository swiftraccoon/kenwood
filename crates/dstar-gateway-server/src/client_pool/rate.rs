//! A number of packets per second.

use checked_newtype::{checked_value_traits, finite_float_traits, forward_formats};

/// The largest rate: `u32::MAX`, so that `u32` can count the packets of a
/// second.
const MAXIMUM_RATE: f64 = 4_294_967_295.0;

/// Packets per second, above 0 and at most `u32::MAX`. A stream has 50 frames
/// in a second.
///
/// ```
/// use dstar_gateway_server::FrameRate;
///
/// assert_eq!(FrameRate::new(62.5)?.get(), 62.5);
/// assert!(FrameRate::new(0.0).is_err());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameRate(f64);

impl FrameRate {
    /// Takes a rate.
    ///
    /// # Errors
    ///
    /// A rate that is not above 0, is above `u32::MAX`, or is no number.
    pub const fn new(frames_per_second: f64) -> Result<Self, FrameRateError> {
        if !frames_per_second.is_finite()
            || frames_per_second <= 0.0
            || frames_per_second > MAXIMUM_RATE
        {
            return Err(FrameRateError {
                value: frames_per_second,
            });
        }
        Ok(Self(frames_per_second))
    }

    /// The packets per second.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

checked_value_traits!(FrameRate, f64, get, FrameRateError);
finite_float_traits!(FrameRate, get);
forward_formats!(FrameRate, get: Display, LowerExp, UpperExp);

/// A number that is no [`FrameRate`].
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("a rate has to be above 0 and at most {MAXIMUM_RATE}, not {value}")]
pub struct FrameRateError {
    value: f64,
}

impl FrameRateError {
    /// The number.
    #[must_use]
    pub const fn value(self) -> f64 {
        self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_is_a_number_above_0_and_at_most_the_largest() {
        for value in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -1.0,
            -0.0,
            0.0,
            4_294_967_296.0,
        ] {
            assert!(FrameRate::new(value).is_err(), "invalid rate {value:?}");
        }
        for value in [f64::MIN_POSITIVE, 0.05, 50.0, 60.0, f64::from(u32::MAX)] {
            let result = FrameRate::new(value);
            assert!(result.is_ok(), "valid rate {value:?}: {result:?}");
        }
    }
}
