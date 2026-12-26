//! Automatic gain control.

use crate::parameters::positive;
use crate::{DspError, DspParameter, SampleRate};

/// Settings of [`Agc`].
///
/// | Setting | Default |
/// | --- | --- |
/// | level that it aims at | 0.25 |
/// | attack, when the signal gets louder | 5 ms |
/// | decay, when it gets quieter | 250 ms |
/// | largest gain | 1,000 |
///
/// The times are time constants: after one of them, 63 percent of a step is
/// done.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AgcConfig {
    /// Level that the output shall have, as a peak amplitude.
    target: f32,
    /// Time constant in milliseconds while the signal is above the followed level.
    attack_ms: f32,
    /// Time constant in milliseconds while the signal is below the followed level.
    decay_ms: f32,
    /// Largest gain, so that silence is not amplified without end.
    max_gain: f32,
}

impl AgcConfig {
    /// Create the default settings.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            target: 0.25,
            attack_ms: 5.0,
            decay_ms: 250.0,
            max_gain: 1_000.0,
        }
    }

    /// Return the level that the output shall have, as a peak amplitude.
    #[must_use]
    pub const fn target(self) -> f32 {
        self.target
    }

    /// Return the attack time in milliseconds.
    #[must_use]
    pub const fn attack_ms(self) -> f32 {
        self.attack_ms
    }

    /// Return the decay time in milliseconds.
    #[must_use]
    pub const fn decay_ms(self) -> f32 {
        self.decay_ms
    }

    /// Return the largest gain.
    #[must_use]
    pub const fn max_gain(self) -> f32 {
        self.max_gain
    }

    /// Set the level that the output shall have, as a peak amplitude.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidParameter`] unless the number is finite and above
    /// zero.
    pub fn with_target(mut self, target: f32) -> Result<Self, DspError> {
        self.target = positive(target, DspParameter::Target)?;
        Ok(self)
    }

    /// Set the attack time in milliseconds.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidParameter`] unless the number is finite and above
    /// zero.
    pub fn with_attack_ms(mut self, milliseconds: f32) -> Result<Self, DspError> {
        self.attack_ms = positive(milliseconds, DspParameter::AttackTime)?;
        Ok(self)
    }

    /// Set the decay time in milliseconds.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidParameter`] unless the number is finite and above
    /// zero.
    pub fn with_decay_ms(mut self, milliseconds: f32) -> Result<Self, DspError> {
        self.decay_ms = positive(milliseconds, DspParameter::DecayTime)?;
        Ok(self)
    }

    /// Set the largest gain.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidParameter`] unless the number is finite and above
    /// zero.
    pub fn with_max_gain(mut self, gain: f32) -> Result<Self, DspError> {
        self.max_gain = positive(gain, DspParameter::MaximumGain)?;
        Ok(self)
    }
}

impl Default for AgcConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// An automatic gain control: brings quiet and loud signals to the same level.
///
/// It follows the level of the signal and needs a moment for that. When a
/// signal begins after silence, the output is far above the target for some
/// milliseconds, also above 1.0. Limit it before you play it.
///
/// ```
/// use if_dsp::{Agc, AgcConfig, SampleRate};
///
/// let settings = AgcConfig::new().with_target(0.5)?.with_decay_ms(100.0)?;
/// let mut agc = Agc::new(settings, SampleRate::new(8_000.0)?)?;
///
/// let mut samples = [0.01; 8_000]; // one second
/// agc.process(&mut samples);
/// assert!((samples[7_999] - 0.5).abs() < 0.01);
/// # Ok::<(), if_dsp::DspError>(())
/// ```
#[derive(Debug, Clone)]
pub struct Agc {
    env: f32,
    attack: f32,
    decay: f32,
    target: f32,
    max_gain: f32,
}

impl Agc {
    /// Create a gain control for samples at `sample_rate`.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidAgcTiming`] if a time is so long at this rate
    /// that the gain would never change.
    pub fn new(config: AgcConfig, sample_rate: SampleRate) -> Result<Self, DspError> {
        let coeff = |ms: f32| {
            // Dividing by the larger factor first avoids an overflowing
            // rate*time product and premature overflow for tiny rates.
            let rate = sample_rate.get();
            let coefficient = -((-1_000.0 / rate.max(ms)) / rate.min(ms)).exp_m1();
            if coefficient > 0.0 && coefficient.is_finite() {
                Ok(coefficient)
            } else {
                Err(DspError::InvalidAgcTiming {
                    sample_rate_hz: rate,
                    milliseconds: ms,
                })
            }
        };
        Ok(Self {
            env: 0.0,
            attack: coeff(config.attack_ms)?,
            decay: coeff(config.decay_ms)?,
            target: config.target,
            max_gain: config.max_gain,
        })
    }

    /// Change `samples` in place. The next call goes on with the same gain.
    pub fn process(&mut self, samples: &mut [f32]) {
        for s in samples {
            let a = s.abs();
            let coeff = if a > self.env {
                self.attack
            } else {
                self.decay
            };
            let envelope_step = coeff * (a - self.env);
            self.env += envelope_step;
            let gain = (self.target / self.env.max(1e-6)).min(self.max_gain);
            *s *= gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn tone(amp: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|n| {
                #[expect(clippy::cast_precision_loss, reason = "small test lengths")]
                let ph = std::f64::consts::TAU * 1_000.0 * n as f64 / 12_000.0;
                #[expect(clippy::cast_possible_truncation, reason = "bounded tone samples")]
                let s = (f64::from(amp) * ph.sin()) as f32;
                s
            })
            .collect()
    }

    #[test]
    fn quiet_input_is_lifted_to_target() -> TestResult {
        let mut agc = Agc::new(AgcConfig::default(), SampleRate::new(12_000.0)?)?;
        let mut samples = tone(0.01, 24_000);
        agc.process(&mut samples);
        let tail = samples.get(18_000..).ok_or("quiet steady-state samples")?;
        let peak = tail.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
        assert!(
            (peak - 0.25).abs() < 0.05,
            "converged peak {peak}, want ~0.25"
        );
        Ok(())
    }

    #[test]
    fn loud_step_is_pulled_down_quickly() -> TestResult {
        let mut agc = Agc::new(AgcConfig::default(), SampleRate::new(12_000.0)?)?;
        // Converge on a quiet tone first.
        let mut quiet = tone(0.01, 12_000);
        agc.process(&mut quiet);
        // Then a loud step: within 50 ms the output must be back under
        // twice the target.
        let mut loud = tone(1.0, 1_200);
        agc.process(&mut loud);
        let tail = loud.get(600..).ok_or("post-attack samples")?;
        let peak = tail.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
        assert!(peak < 0.5, "post-attack peak {peak}, want < 0.5");
        Ok(())
    }

    #[test]
    fn parameter_and_combined_timing_boundaries_are_checked() -> TestResult {
        for value in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let config = AgcConfig::default();
            assert!(config.with_target(value).is_err(), "target {value}");
            assert!(config.with_attack_ms(value).is_err(), "attack {value}");
            assert!(config.with_decay_ms(value).is_err(), "decay {value}");
            assert!(config.with_max_gain(value).is_err(), "gain {value}");
        }
        let slow = AgcConfig::new().with_attack_ms(f32::MAX)?;
        assert!(
            matches!(
                Agc::new(slow, SampleRate::new(f32::MAX)?),
                Err(DspError::InvalidAgcTiming { .. })
            ),
            "unrepresentable coefficient must not freeze tracking"
        );
        let mut tiny_rate = Agc::new(AgcConfig::default(), SampleRate::new(f32::from_bits(1))?)?;
        let mut sample = [0.5];
        tiny_rate.process(&mut sample);
        assert_eq!(
            sample.map(f32::to_bits),
            [0.25_f32.to_bits()],
            "a tiny rate converges in one sample"
        );
        let finite = Agc::new(
            AgcConfig::new().with_attack_ms(f32::MAX)?,
            SampleRate::new(1.0)?,
        )?;
        assert!(
            finite.attack > 0.0,
            "exp_m1 must preserve a small coefficient"
        );
        Ok(())
    }
}
