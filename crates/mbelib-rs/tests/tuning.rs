// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The default settings change no sample, and each other setting changes the
//! sound.

use mbelib_rs::{AmbeDecoder, EnvelopePostfilter, SynthesisTuning, TuningError, TuningSpec};

// Dev-dependencies pulled in by sibling tests. Acknowledge them here so
// `unused_crate_dependencies` stays silent for this compilation unit.
use proptest as _;
use realfft as _;
use wide as _;

/// Eight frames of speech from a radio and the frame for silence. The first two
/// have voiced and unvoiced harmonics; only such frames have the jitter of the
/// phases.
const FRAMES: [[u8; 9]; 9] = [
    [0xF8, 0x98, 0x96, 0x1A, 0x62, 0x7B, 0xC0, 0x3C, 0x90],
    [0xF8, 0x5C, 0x1F, 0xE5, 0x7B, 0x81, 0xF1, 0xB0, 0x85],
    [0xDD, 0xBD, 0x55, 0xFD, 0x7F, 0x33, 0x72, 0x87, 0x8B],
    [0xF1, 0x7A, 0xD3, 0xDF, 0xFB, 0x7A, 0xC8, 0x71, 0xB6],
    [0xE8, 0x5D, 0xCF, 0xE5, 0x48, 0x73, 0xA3, 0x55, 0xBB],
    [0xC8, 0x5E, 0x57, 0xAC, 0xD8, 0xA4, 0x9A, 0x2D, 0x42],
    [0xE4, 0x1C, 0xC5, 0xD5, 0x18, 0xFE, 0xB3, 0x17, 0xB0],
    [0xA5, 0x5B, 0xC3, 0x76, 0x78, 0xF5, 0xB3, 0x12, 0x21],
    [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8],
];

/// Decodes the frames twice in a row, so that speech also follows on silence.
fn decode_all(mut decoder: AmbeDecoder) -> Vec<i16> {
    let frames = FRAMES.iter().chain(&FRAMES);
    frames
        .flat_map(|frame| decoder.decode_frame(frame))
        .collect()
}

#[test]
fn default_tuning_is_bit_exact_with_untuned_decoder() {
    let tuned = AmbeDecoder::with_tuning(SynthesisTuning::default());
    assert_eq!(decode_all(AmbeDecoder::new()), decode_all(tuned));
}

#[test]
fn parity_constant_is_the_default() {
    assert_eq!(SynthesisTuning::PARITY, SynthesisTuning::default());
    assert_eq!(
        SynthesisTuning::default().envelope_postfilter(),
        EnvelopePostfilter::Reference,
        "also when the tables of the TH-D75 are compiled in"
    );
}

#[test]
fn each_setting_changes_the_sound_and_equal_ones_do_not() -> Result<(), TuningError> {
    let plain = decode_all(AmbeDecoder::new());
    let settings = TuningSpec::default();
    for spec in [
        TuningSpec {
            enhance_alpha: 1.5,
            ..settings
        },
        TuningSpec {
            enhance_exponent: 0.4,
            ..settings
        },
        TuningSpec {
            enhance_clamp_lo: 0.9,
            ..settings
        },
        TuningSpec {
            enhance_clamp_hi: 2.0,
            ..settings
        },
        TuningSpec {
            unvoiced_gain: 0.5,
            ..settings
        },
        TuningSpec {
            phase_jitter: 0.0,
            ..settings
        },
    ] {
        let tuning = SynthesisTuning::new(spec)?;
        let sound = decode_all(AmbeDecoder::with_tuning(tuning));
        assert_ne!(sound, plain, "{spec:?}");
        let again = decode_all(AmbeDecoder::with_tuning(tuning));
        assert_eq!(sound, again, "{spec:?}");
    }
    Ok(())
}

#[test]
fn settings_that_make_no_sense_are_refused() {
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.01] {
        for spec in [
            TuningSpec {
                enhance_alpha: value,
                ..TuningSpec::default()
            },
            TuningSpec {
                enhance_exponent: value,
                ..TuningSpec::default()
            },
            TuningSpec {
                enhance_clamp_lo: value,
                ..TuningSpec::default()
            },
            TuningSpec {
                enhance_clamp_hi: value,
                ..TuningSpec::default()
            },
            TuningSpec {
                unvoiced_gain: value,
                ..TuningSpec::default()
            },
            TuningSpec {
                phase_jitter: value,
                ..TuningSpec::default()
            },
        ] {
            assert!(matches!(
                SynthesisTuning::new(spec),
                Err(TuningError::Coefficient { .. })
            ));
        }
    }
    assert!(matches!(
        SynthesisTuning::new(TuningSpec {
            enhance_clamp_lo: 2.0,
            enhance_clamp_hi: 1.0,
            ..TuningSpec::default()
        }),
        Err(TuningError::ClampOrder { .. })
    ));
}

#[test]
fn a_cleared_history_brings_the_default_numbers_back_and_keeps_the_algorithm()
-> Result<(), TuningError> {
    let tone = [0xD2, 0x4B, 0x28, 0xB2, 0x57, 0x44, 0xE4, 0x08, 0x1C];
    for algorithm in [
        EnvelopePostfilter::Reference,
        #[cfg(feature = "kenwood-tables")]
        EnvelopePostfilter::Kenwood,
    ] {
        let tuning = SynthesisTuning::new(TuningSpec {
            unvoiced_gain: 0.5,
            phase_jitter: 0.0,
            ..TuningSpec::default()
        })?
        .with_envelope_postfilter(algorithm);
        let after = SynthesisTuning::PARITY.with_envelope_postfilter(algorithm);

        let mut decoder = AmbeDecoder::with_tuning(tuning);
        assert_eq!(decoder.tuning(), tuning);
        for frame in &FRAMES {
            let _sound = decoder.decode_frame(frame);
        }
        for _ in 0..4 {
            let _sound = decoder.conceal_frame();
        }
        assert_eq!(decoder.tuning(), after, "after four lost frames");

        let mut decoder = AmbeDecoder::with_tuning(tuning);
        let _sine = decoder.decode_frame(&tone);
        assert_eq!(decoder.tuning(), after, "after a tone");
        let mut fresh = AmbeDecoder::with_tuning(after);
        assert_eq!(
            decoder.decode_frame(&FRAMES[0]),
            fresh.decode_frame(&FRAMES[0]),
            "after a tone"
        );
    }
    Ok(())
}
