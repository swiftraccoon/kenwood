// SPDX-FileCopyrightText: 2009 Pavel Yazev (OP25 imbe_vocoder/v_uv_det.cc)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Measures the amplitude of each harmonic and decides which bands are voiced,
//! a port of `v_uv_det()` in OP25's `imbe_vocoder`.
//!
//! Around each harmonic, half the pitch to either side, the spectrum of a pure
//! wave ([`WR_SP`]) is fitted to that of the sound. What the waves of a band
//! leave unexplained, as a share of its power, is compared with a limit. The
//! band is voiced below it.
//!
//! The limit depends on the frames before ([`VuvState`]):
//!
//! - A band that was voiced in the frame before may leave more unexplained:
//!   0.5625 of its power instead of 0.45. Both numbers fall with the frequency.
//! - The limit is multiplied by
//!   `(power + 0.0025 * th_max) / (power + 0.01 * th_max)`, where `th_max`
//!   follows the loudest frames. That is about 1 for a loud frame and near 0.25
//!   for a very quiet one, so quiet frames tend to be noise.

use realfft::num_complex::Complex;

use super::stage::{FundamentalBin, PitchMetric, Spectrum, StageError, StageField};
use crate::encode::spectral::{MAX_HARMONICS, SpectralAmplitudes};
use crate::encode::wr_sp::{WR_SP, WR_SP_CENTER};

/// The most bands that a frame can have. A band is three harmonics; the last
/// one has the rest.
pub const MAX_BANDS: usize = 12;

/// Harmonics in a band (`NUM_HARMS_PER_BAND` in OP25).
const HARMS_PER_BAND: usize = 3;

/// What [`detect_vuv_and_sa`] keeps from the frames before.
#[derive(Debug, Clone, Copy)]
pub struct VuvState {
    /// Which bands of the frame before were voiced.
    prev_voiced: [bool; MAX_BANDS],
    /// Power of the loudest frames so far. It goes half the way up to a louder
    /// frame, and one hundredth of the way down to a quieter one.
    th_max: f32,
}

impl VuvState {
    /// The state at the start of a transmission.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            prev_voiced: [false; MAX_BANDS],
            th_max: 0.0,
        }
    }
}

impl Default for VuvState {
    fn default() -> Self {
        Self::new()
    }
}

/// Which bands of a frame are voiced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VuvDecisions {
    /// `true` for a voiced band. The entries after the first `num_bands` are
    /// `false`.
    pub(crate) voiced: [bool; MAX_BANDS],
    /// How many bands the pitch gives.
    pub(crate) num_bands: usize,
}

impl VuvDecisions {
    /// Checks that at most twelve bands are in use and the others are `false`.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Count`] for more than twelve bands and
    /// [`StageError::Padding`] for a voiced band that is not in use.
    pub fn new(voiced: [bool; MAX_BANDS], num_bands: usize) -> Result<Self, StageError> {
        if num_bands > MAX_BANDS {
            return Err(StageError::Count {
                field: StageField::Voicing,
                actual: num_bands,
                maximum: MAX_BANDS,
            });
        }
        for (index, &value) in voiced.iter().enumerate().skip(num_bands) {
            if value {
                return Err(StageError::Padding {
                    field: StageField::Voicing,
                    index,
                });
            }
        }
        Ok(Self { voiced, num_bands })
    }
    /// Whether each band is voiced (true) or noise (false).
    #[must_use]
    pub const fn voiced(&self) -> &[bool; MAX_BANDS] {
        &self.voiced
    }
    /// How many bands are in use.
    #[must_use]
    pub const fn num_bands(self) -> usize {
        self.num_bands
    }
}

/// Measures the amplitude of each harmonic and decides which bands are voiced.
///
/// It fits a sine wave to the spectrum around each harmonic of the pitch
/// `fundamental`. A band is voiced where these waves explain most of its power.
/// `error` is the error of the pitch, `1 - confidence`; above 0.55 at most the
/// first band is voiced.
///
/// # Errors
///
/// Returns a [`StageError`] if the spectrum is too strong to compute with.
/// `state` then stays as it was.
pub fn detect_vuv_and_sa(
    spectrum: &Spectrum,
    fundamental: FundamentalBin,
    state: &mut VuvState,
    error: PitchMetric,
) -> Result<(VuvDecisions, SpectralAmplitudes), StageError> {
    let mut next = *state;
    let (voicing, amplitudes) =
        detect_vuv_and_sa_kernel(spectrum.bins(), fundamental.get(), &mut next, error.get());
    let voicing = VuvDecisions::new(voicing.voiced, voicing.num_bands)?;
    let amplitudes = SpectralAmplitudes::new(amplitudes.magnitudes, amplitudes.num_harmonics)?;
    if !next.th_max.is_finite() {
        return Err(StageError::ArithmeticRange {
            field: StageField::Spectrum,
        });
    }
    *state = next;
    Ok((voicing, amplitudes))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::too_many_lines,
    reason = "the function follows v_uv_det() of OP25 line by line; its numbers of bins and \
              harmonics are below 257, so they are exact in f32"
)]
#[expect(
    clippy::indexing_slicing,
    reason = "`num_harms` and `num_bands` are at most the lengths of the arrays, and the end \
              of a band reads the entries of its harmonics again"
)]
pub(crate) fn detect_vuv_and_sa_kernel(
    fft_out: &[Complex<f32>],
    f0_bin: f32,
    state: &mut VuvState,
    e_p: f32,
) -> (VuvDecisions, SpectralAmplitudes) {
    let period = if f0_bin > 0.5 { 256.0 / f0_bin } else { 256.0 };
    // OP25 rounds down twice (`v_uv_det.cc:117-118`), and the number of harmonics
    // decides the pitch index, so this does the same. A period of 54.75 samples
    // gives 24, not 25.
    let num_harms: usize = {
        let half_period = period * 0.5;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rounds down a positive number below 513, as OP25 does"
        )]
        let tmp = (half_period + 0.25) as usize;
        #[expect(
            clippy::cast_precision_loss,
            reason = "a number below 513 is exact in f32"
        )]
        let raw = tmp as f32 * 0.9254;
        let clamped = raw.max(9.0).min(MAX_HARMONICS as f32);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rounds down a number from 9 to 56, as OP25 does"
        )]
        let n = clamped as usize;
        n
    };
    let num_bands = if num_harms <= 36 {
        ((num_harms + 2) / HARMS_PER_BAND).min(MAX_BANDS)
    } else {
        MAX_BANDS
    };

    // How the power of this frame compares with that of the loudest ones.
    let bin_half = fft_out.len() / 2;
    let energy_low: f32 = fft_out
        .iter()
        .take(bin_half)
        .map(Complex::<f32>::norm_sqr)
        .sum();
    let energy_high: f32 = fft_out
        .iter()
        .skip(bin_half)
        .map(Complex::<f32>::norm_sqr)
        .sum();
    let energy_total = energy_low + energy_high;
    state.th_max = if energy_total > state.th_max {
        let threshold_energy_sum = state.th_max + energy_total;
        0.5 * threshold_energy_sum
    } else {
        0.99_f32.mul_add(state.th_max, 0.01 * energy_total)
    };
    let mut m_fcn = {
        let num = 0.0025_f32.mul_add(state.th_max, energy_total);
        let den = 0.01_f32.mul_add(state.th_max, energy_total);
        if den < 1e-30 { 0.25 } else { num / den }
    };
    // Speech has most of its power below 2 kHz.
    let hi5 = 5.0 * energy_high;
    if energy_low < hi5 && hi5 > 1e-30 {
        m_fcn *= (energy_low / hi5).sqrt();
    }

    let mut sa = [0.0_f32; MAX_HARMONICS];
    // Kept for each harmonic until its band is decided, because the amplitude
    // depends on the decision.
    let mut m_num = [0.0_f32; MAX_HARMONICS]; // the power around it
    let mut sc_coef = [0.0_f32; MAX_HARMONICS]; // 1 / the power of the window
    let mut bin_counts = [0_usize; MAX_HARMONICS]; // the bins around it

    let mut voiced = [false; MAX_BANDS];
    let mut d_num = 0.0_f32;
    let mut d_den = 0.0_f32;
    let mut band_cnt = 0_usize;
    let mut num_harms_cnt = 0_usize;
    let mut dsn_thr = 0.0_f32;
    // Start of the band, as a share of 4 kHz.
    let mut band_center_norm = 0.0_f32;
    let band_center_step = f0_bin * HARMS_PER_BAND as f32 / (bin_half as f32);

    for k in 0..num_harms {
        let center = (k as f32 + 1.0) * f0_bin;
        let half_win = f0_bin * 0.5;
        let bin_lo = (center - half_win).ceil().max(0.0) as usize;
        let bin_hi = ((center + half_win).ceil() as usize).min(fft_out.len());
        if bin_lo >= bin_hi {
            continue;
        }
        bin_counts[k] = bin_hi - bin_lo;

        // At the start of a band.
        if num_harms_cnt == 0 {
            dsn_thr = if e_p > 0.55 && band_cnt >= 1 {
                0.0
            } else if state.prev_voiced[band_cnt] {
                (-0.1741_f32).mul_add(band_center_norm, 0.5625) * m_fcn
            } else {
                (-0.1393_f32).mul_add(band_center_norm, 0.45) * m_fcn
            };
            band_center_norm += band_center_step;
        }

        // The wave that fits best.
        let mut amp_re = 0.0_f32;
        let mut amp_im = 0.0_f32;
        let mut m_den_sum = 0.0_f32;
        for bin in bin_lo..bin_hi {
            let w = wr_sp_sample(bin, center);
            let c = fft_out
                .get(bin)
                .copied()
                .unwrap_or_else(|| Complex::new(0.0, 0.0));
            amp_re = c.re.mul_add(w, amp_re);
            amp_im = c.im.mul_add(w, amp_im);
            m_den_sum = w.mul_add(w, m_den_sum);
        }
        let sc = if m_den_sum > 1e-12 {
            1.0 / m_den_sum
        } else {
            0.0
        };
        sc_coef[k] = sc;
        let fit_re = amp_re * sc;
        let fit_im = amp_im * sc;

        // The power that it leaves unexplained, and all of it.
        let mut m_num_sum = 0.0_f32;
        for bin in bin_lo..bin_hi {
            let w = wr_sp_sample(bin, center);
            let rec_re = fit_re * w;
            let rec_im = fit_im * w;
            let c = fft_out
                .get(bin)
                .copied()
                .unwrap_or_else(|| Complex::new(0.0, 0.0));
            let err_re = c.re - rec_re;
            let err_im = c.im - rec_im;
            d_num += err_re.mul_add(err_re, err_im * err_im);
            m_num_sum += c.norm_sqr();
        }
        m_num[k] = m_num_sum;
        d_den += m_num_sum;

        // The last band has all harmonics that are left.
        num_harms_cnt += 1;
        let last_harmonic = k + 1 == num_harms;
        let full_band = num_harms_cnt == HARMS_PER_BAND && band_cnt < num_bands - 1;
        let commit = full_band || last_harmonic;
        if commit {
            let dk = if d_den > 1e-12 { d_num / d_den } else { 1.0 };
            let band_voiced = dk < dsn_thr;
            voiced[band_cnt] = band_voiced;

            let first_k = (k + 1) - num_harms_cnt;
            for kk in first_k..=k {
                sa[kk] = if band_voiced {
                    voiced_sa_calc(m_num[kk], sc_coef[kk])
                } else {
                    unvoiced_sa_calc(m_num[kk], bin_counts[kk])
                };
            }

            d_num = 0.0;
            d_den = 0.0;
            num_harms_cnt = 0;
            band_cnt += 1;
        }
    }

    state.prev_voiced = voiced;
    let vuv = VuvDecisions { voiced, num_bands };
    let amps = SpectralAmplitudes {
        magnitudes: sa,
        num_harmonics: num_harms,
    };
    (vuv, amps)
}

/// The value of [`WR_SP`] for the distance between a bin and a harmonic, or 0
/// where the table ends.
#[inline]
fn wr_sp_sample(bin: usize, harmonic_center: f32) -> f32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a bin is at most 128 and the center 160; both are exact in f32"
    )]
    let offset_raw = 64.0_f32.mul_add(bin as f32 - harmonic_center, WR_SP_CENTER as f32);
    let offset = offset_raw.round();
    if !offset.is_finite() || offset < 0.0 {
        return 0.0;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a whole number that is finite and not negative"
    )]
    let idx = offset as usize;
    WR_SP.get(idx).copied().unwrap_or(0.0)
}

/// The amplitude of a voiced harmonic: `512 * sqrt(2 * power / sc)`, as in
/// `voiced_sa_calc()` of OP25. `sc` is 1 divided by the power of the fitted
/// window.
#[inline]
fn voiced_sa_calc(m_num: f32, sc: f32) -> f32 {
    if sc < 1e-12 {
        return 0.0;
    }
    let num_over_den = m_num / sc;
    if num_over_den < 0.0 {
        return 0.0;
    }
    512.0 * (2.0 * num_over_den).sqrt()
}

/// The amplitude of a harmonic in a band of noise:
/// `0.2908 * sqrt(512 * power / bins)`, as in `unvoiced_sa_calc()` of OP25.
#[inline]
fn unvoiced_sa_calc(m_num: f32, bin_count: usize) -> f32 {
    if bin_count == 0 || m_num < 0.0 {
        return 0.0;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "at most 129 bins are exact in f32"
    )]
    let n = bin_count as f32;
    0.2908 * (512.0 * m_num / n).sqrt()
}

#[cfg(test)]
mod tests {
    use super::{
        FundamentalBin, MAX_BANDS, PitchMetric, Spectrum, VuvDecisions, VuvState,
        detect_vuv_and_sa_kernel as detect_vuv_and_sa,
    };
    use realfft::num_complex::Complex;

    /// The voicing of one spectrum, without a frame before it.
    fn detect_vuv(spectrum: &[Complex<f32>], fundamental: f32) -> VuvDecisions {
        detect_vuv_and_sa(spectrum, fundamental, &mut VuvState::new(), 0.5).0
    }

    #[test]
    fn silent_spectrum_is_unvoiced() {
        let fft_out = vec![Complex::new(0.0, 0.0); 129];
        let decisions = detect_vuv(&fft_out, 6.4);
        assert!(decisions.voiced.iter().all(|&v| !v));
    }

    /// Ten harmonics above a constant. Each has the shape that the window of the
    /// encoder gives to a pure wave, since a single line would not fit it.
    fn harmonics(noise: f32) -> Vec<Complex<f32>> {
        use crate::encode::wr_sp::{WR_SP, WR_SP_CENTER};
        let mut spectrum = vec![Complex::new(noise, 0.0); 129];
        for k in 1..=10_u8 {
            let center = 6.4 * f32::from(k);
            for (wr_idx, &w) in WR_SP.iter().enumerate() {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "an index below 321 is exact in f32"
                )]
                let offset_bins = (wr_idx as f32 - WR_SP_CENTER as f32) / 64.0;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a whole number from 4 to 67"
                )]
                let bin = (center + offset_bins).round() as usize;
                if let Some(c) = spectrum.get_mut(bin) {
                    c.re += w;
                }
            }
        }
        spectrum
    }

    #[test]
    fn harmonic_spectrum_is_voiced() {
        let decisions = detect_vuv(&harmonics(0.0), 6.4);
        assert!(
            decisions.voiced.iter().any(|&v| v),
            "expected at least one voiced band; got {:?}",
            decisions.voiced
        );
    }

    #[test]
    fn flat_spectrum_is_not_voiced() {
        let mut fft_out = vec![Complex::new(0.0, 0.0); 129];
        for c in &mut fft_out {
            *c = Complex::new(0.1, 0.0);
        }
        let decisions = detect_vuv(&fft_out, 6.4);
        let voiced_count = decisions.voiced.iter().filter(|&&v| v).count();
        assert!(
            voiced_count < decisions.num_bands,
            "all bands voiced for flat spectrum: {voiced_count}/{}",
            decisions.num_bands
        );
    }

    #[test]
    fn band_count_tracks_pitch() {
        let fft_out = vec![Complex::new(0.0, 0.0); 129];
        // A period of 128 samples gives 59 harmonics, and 56 is the most.
        let d_low = detect_vuv(&fft_out, 2.0);
        assert_eq!(d_low.num_bands, MAX_BANDS);
        // A period of 12.8 samples gives five harmonics, and nine is the least.
        let d_high = detect_vuv(&fft_out, 20.0);
        assert_eq!(d_high.num_bands, 3);
    }

    #[test]
    fn a_band_that_was_voiced_stays_voiced_with_more_noise() {
        let most_noise = |state: VuvState| {
            (0..200_u8)
                .take_while(|&noise| {
                    let spectrum = harmonics(f32::from(noise));
                    let mut state = state;
                    detect_vuv_and_sa(&spectrum, 6.4, &mut state, 0.0).0.voiced[0]
                })
                .last()
        };
        let mut voiced_before = VuvState::new();
        voiced_before.prev_voiced[0] = true;
        let (after_noise, after_voice) = (most_noise(VuvState::new()), most_noise(voiced_before));
        assert!(
            after_noise.is_some() && after_noise < after_voice,
            "after noise {after_noise:?}, after voice {after_voice:?}"
        );
    }

    #[test]
    fn harmonics_have_amplitudes() {
        let (_voicing, amplitudes) =
            detect_vuv_and_sa(&harmonics(0.0), 6.4, &mut VuvState::new(), 0.0);
        let total: f32 = amplitudes.magnitudes.iter().sum();
        assert!(total > 0.0, "no amplitude at all: {amplitudes:?}");
    }

    #[test]
    fn an_error_leaves_the_state_as_it_was() -> Result<(), Box<dyn std::error::Error>> {
        let mut bins = [Complex::new(0.0, 0.0); 129];
        bins[6] = Complex::new(f32::MAX.sqrt() * 0.8, 0.0);
        let spectrum = Spectrum::new(bins)?;
        let mut state = VuvState::new();
        let before_power = state.th_max.to_bits();
        let before_voicing = state.prev_voiced;
        let result = super::detect_vuv_and_sa(
            &spectrum,
            FundamentalBin::new(6.4)?,
            &mut state,
            PitchMetric::new(0.0)?,
        );
        assert!(
            result.is_err(),
            "the power of this spectrum is too large for f32: {result:?}"
        );
        assert_eq!(state.th_max.to_bits(), before_power);
        assert_eq!(state.prev_voiced, before_voicing);
        Ok(())
    }
}
