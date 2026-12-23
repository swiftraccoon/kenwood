//! Demodulators for a complex signal whose center is at 0 Hz.
//!
//! They return audio at the sample rate of their input.

use crate::fir::{BandpassDesign, FirComplexTaps, FirRealTaps, LowpassDesign};
use crate::{Bandwidth, Complex32, DspError, Frequency, SampleRate, TapCount};

/// Demodulates one sideband.
///
/// The passband selects the sideband: positive frequencies are the upper one,
/// negative ones the lower. The output is twice the real part, because mixing a
/// real signal down has halved its amplitude. A tone of the amplitude 1 in the
/// IF becomes a tone of the amplitude 1.
///
/// ```
/// use if_dsp::demod::SsbDemod;
/// use if_dsp::fir::BandpassDesign;
/// use if_dsp::{Complex32, Frequency, SampleRate, TapCount};
///
/// let lower_sideband = Frequency::new(-2_700.0)?..Frequency::new(-100.0)?;
/// let filter = BandpassDesign::new(
///     lower_sideband,
///     SampleRate::new(12_000.0)?,
///     TapCount::new(127)?,
/// )?;
/// let mut demodulator = SsbDemod::new(filter)?;
/// let mut audio = Vec::new();
/// demodulator.process(&[Complex32::new(0.5, 0.0); 480], &mut audio);
/// assert_eq!(audio.len(), 480);
/// # Ok::<(), if_dsp::DspError>(())
/// ```
#[derive(Debug, Clone)]
pub struct SsbDemod {
    bpf: FirComplexTaps,
}

impl SsbDemod {
    /// Create a demodulator for the sideband that `design` lets pass.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidTaps`] if a coefficient is not finite.
    pub fn new(design: BandpassDesign) -> Result<Self, DspError> {
        Ok(Self {
            bpf: FirComplexTaps::new(design.to_taps())?,
        })
    }

    /// Replace the content of `out` with the audio, one sample for each of `input`.
    /// The next call goes on where this one ends.
    pub fn process(&mut self, input: &[Complex32], out: &mut Vec<f32>) {
        out.clear();
        for &x in input {
            out.push(2.0 * self.bpf.push(x).re);
        }
    }
}

/// Makes Morse code audible as a tone.
///
/// Tune the receiver so that the carrier is above the center by the pitch that
/// you want to hear.
///
/// ```
/// use if_dsp::demod::CwDemod;
/// use if_dsp::{Bandwidth, Complex32, Frequency, SampleRate, TapCount};
///
/// let mut demodulator = CwDemod::new(
///     Frequency::new(700.0)?,
///     Bandwidth::new(500.0)?,
///     SampleRate::new(12_000.0)?,
///     TapCount::new(255)?,
/// )?;
/// let mut audio = Vec::new();
/// demodulator.process(&[Complex32::new(0.0, 0.0); 480], &mut audio);
/// assert_eq!(audio.len(), 480);
/// # Ok::<(), if_dsp::DspError>(())
/// ```
#[derive(Debug, Clone)]
pub struct CwDemod {
    inner: SsbDemod,
}

impl CwDemod {
    /// Create a demodulator that lets `width` pass, half of it on each side of
    /// `pitch`. The lower edge can be negative.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidPassband`] if an edge reaches half the sample
    /// rate or the width is too small for two edges, and [`DspError::InvalidTaps`]
    /// if a coefficient is not finite.
    pub fn new(
        pitch: Frequency,
        width: Bandwidth,
        sample_rate: SampleRate,
        taps: TapCount,
    ) -> Result<Self, DspError> {
        let half_width = f64::from(width.get()) / 2.0;
        let design = BandpassDesign::new(
            Frequency::new(pitch.get() - half_width)?..Frequency::new(pitch.get() + half_width)?,
            sample_rate,
            taps,
        )?;
        Ok(Self {
            inner: SsbDemod::new(design)?,
        })
    }

    /// Replace the content of `out` with the audio, one sample for each of `input`.
    /// The next call goes on where this one ends.
    pub fn process(&mut self, input: &[Complex32], out: &mut Vec<f32>) {
        self.inner.process(input, out);
    }
}

/// Demodulates amplitude modulation.
///
/// It filters both sidebands, takes the magnitude and removes its constant
/// part, which is the carrier, with a high-pass of about 50 Hz. The audio gets
/// louder with the carrier and with the depth of the modulation.
///
/// ```
/// use if_dsp::demod::AmDemod;
/// use if_dsp::fir::LowpassDesign;
/// use if_dsp::{Bandwidth, Complex32, SampleRate, TapCount};
///
/// let filter = LowpassDesign::new(
///     Bandwidth::new(4_500.0)?,
///     SampleRate::new(12_000.0)?,
///     TapCount::new(63)?,
/// )?;
/// let mut demodulator = AmDemod::new(filter)?;
/// let mut audio = Vec::new();
/// demodulator.process(&[Complex32::new(0.5, 0.0); 12_000], &mut audio);
/// assert!(audio[11_999].abs() < 1e-3); // a carrier without modulation
/// # Ok::<(), if_dsp::DspError>(())
/// ```
#[derive(Debug, Clone)]
pub struct AmDemod {
    lpf: FirRealTaps,
    /// The constant part, followed slowly.
    dc: f32,
    /// How far it moves with each sample.
    dc_alpha: f32,
}

impl AmDemod {
    /// Create a demodulator that lets the audio up to the cutoff of `design` pass.
    ///
    /// # Errors
    ///
    /// Returns [`DspError::InvalidTaps`] if a coefficient is not finite.
    pub fn new(design: LowpassDesign) -> Result<Self, DspError> {
        // Single-pole DC blocker around 50 Hz.
        let dc_alpha = -(-std::f32::consts::TAU * 50.0 / design.sample_rate().get()).exp_m1();
        Ok(Self {
            lpf: FirRealTaps::new(design.to_taps())?,
            dc: 0.0,
            dc_alpha,
        })
    }

    /// Replace the content of `out` with the audio, one sample for each of `input`.
    /// The next call goes on where this one ends.
    pub fn process(&mut self, input: &[Complex32], out: &mut Vec<f32>) {
        out.clear();
        for &x in input {
            let env = self.lpf.push(x).norm();
            let dc_step = self.dc_alpha * (env - self.dc);
            self.dc += dc_step;
            out.push(env - self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spectrum_test_support::tone_amplitude;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn ssb(low: f64, high: f64) -> Result<SsbDemod, DspError> {
        SsbDemod::new(BandpassDesign::new(
            Frequency::new(low)?..Frequency::new(high)?,
            SampleRate::new(12_000.0)?,
            TapCount::new(127)?,
        )?)
    }

    /// Complex tone at `freq_hz` (may be negative), amplitude 0.5:
    /// what a unit-amplitude IF tone looks like after the real mix.
    fn half_tone(freq_hz: f64, rate: f64, len: usize) -> Vec<Complex32> {
        (0..len)
            .map(|n| {
                #[expect(clippy::cast_precision_loss, reason = "small test lengths")]
                let ph = std::f64::consts::TAU * freq_hz * n as f64 / rate;
                #[expect(clippy::cast_possible_truncation, reason = "half-unit tone samples")]
                Complex32::new((0.5 * ph.cos()) as f32, (0.5 * ph.sin()) as f32)
            })
            .collect()
    }

    #[test]
    fn usb_restores_unit_amplitude_and_rejects_the_mirror() -> TestResult {
        let mut usb = ssb(100.0, 2_700.0)?;
        let mut out = Vec::new();
        usb.process(&half_tone(1_000.0, 12_000.0, 12_000), &mut out);
        let steady = out.get(2_000..).ok_or("USB steady-state samples")?;
        let amp = tone_amplitude(steady, 12_000.0, 1_000.0)?;
        assert!((amp - 1.0).abs() < 0.05, "USB amplitude {amp}, want ~1.0");

        let mut out2 = Vec::new();
        usb.process(&half_tone(-1_000.0, 12_000.0, 12_000), &mut out2);
        let steady2 = out2.get(2_000..).ok_or("USB mirror steady-state samples")?;
        let mirror = tone_amplitude(steady2, 12_000.0, 1_000.0)?;
        assert!(mirror < 0.02, "mirror leakage {mirror} (want < -34 dB)");
        Ok(())
    }

    #[test]
    fn lsb_takes_the_negative_band() -> TestResult {
        let mut lsb = ssb(-2_700.0, -100.0)?;
        let mut out = Vec::new();
        lsb.process(&half_tone(-1_000.0, 12_000.0, 12_000), &mut out);
        let steady = out.get(2_000..).ok_or("LSB steady-state samples")?;
        let amp = tone_amplitude(steady, 12_000.0, 1_000.0)?;
        assert!((amp - 1.0).abs() < 0.05, "LSB amplitude {amp}, want ~1.0");
        Ok(())
    }

    #[test]
    fn cw_narrowband_centers_on_pitch() -> TestResult {
        let mut cw = CwDemod::new(
            Frequency::new(700.0)?,
            Bandwidth::new(500.0)?,
            SampleRate::new(12_000.0)?,
            TapCount::new(255)?,
        )?;
        let mut out = Vec::new();
        cw.process(&half_tone(700.0, 12_000.0, 24_000), &mut out);
        let steady = out.get(4_000..).ok_or("CW steady-state samples")?;
        let amp = tone_amplitude(steady, 12_000.0, 700.0)?;
        assert!((amp - 1.0).abs() < 0.1, "CW amplitude {amp}, want ~1.0");
        // A tone 1 kHz off pitch is outside the 500 Hz passband.
        let mut out2 = Vec::new();
        cw.process(&half_tone(1_700.0, 12_000.0, 24_000), &mut out2);
        let steady2 = out2
            .get(4_000..)
            .ok_or("CW rejection steady-state samples")?;
        let off = tone_amplitude(steady2, 12_000.0, 1_700.0)?;
        assert!(off < 0.05, "off-pitch leakage {off}");
        Ok(())
    }

    #[test]
    fn am_recovers_the_modulation_tone() -> TestResult {
        // AM at complex baseband: carrier at 0 Hz, modulated envelope.
        // Unit carrier halved by the mix: 0.5 * (1 + 0.5 cos(2π 1k t)).
        let input: Vec<Complex32> = (0..24_000)
            .map(|n: i32| {
                let t = f64::from(n) / 12_000.0;
                let env = 0.5 * 0.5_f64.mul_add((std::f64::consts::TAU * 1_000.0 * t).cos(), 1.0);
                #[expect(clippy::cast_possible_truncation, reason = "sub-unit envelope samples")]
                Complex32::new(env as f32, 0.0)
            })
            .collect();
        let mut am = AmDemod::new(LowpassDesign::new(
            Bandwidth::new(4_500.0)?,
            SampleRate::new(12_000.0)?,
            TapCount::new(63)?,
        )?)?;
        let mut out = Vec::new();
        am.process(&input, &mut out);
        let steady = out.get(4_000..).ok_or("AM steady-state samples")?;
        let amp = tone_amplitude(steady, 12_000.0, 1_000.0)?;
        // Expected: 0.5 (mix) * 0.5 (mod index) = 0.25.
        assert!(
            (amp - 0.25).abs() < 0.05,
            "AM recovered amplitude {amp}, want ~0.25"
        );
        // DC block holds: mean of steady-state output is near zero.
        #[expect(clippy::cast_precision_loss, reason = "test-scale lengths")]
        let mean: f32 = steady.iter().sum::<f32>() / steady.len().max(1) as f32;
        assert!(mean.abs() < 0.02, "residual DC {mean}");
        Ok(())
    }
}
