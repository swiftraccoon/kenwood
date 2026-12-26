// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! What the decoder does with whole frames: how loud they are, what becomes of
//! damaged, lost and special ones, and that the same frames always sound the
//! same.

use mbelib_rs::{
    AmbeDecoder, AmbeParamExtractor, FrameKind, SynthesisTuning, TuningError, TuningSpec,
    decode_trace, frame_fec,
};
use proptest::prelude::{ProptestConfig, any, prop_assert, proptest};

// Dev-dependencies pulled in by sibling test targets. Acknowledge them here so
// `unused_crate_dependencies` stays silent for this compilation unit.
use realfft as _;
use wide as _;

/// The frame for silence, `NULL_AMBE_DATA_BYTES` in `MMDVMHost/DStarDefines.h`.
const AMBE_SILENCE: [u8; 9] = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];

/// A frame that a TH-D75 sent for a tone of 440 Hz at its microphone. It stands
/// for the tone 14, which is 437.5 Hz.
const TONE_FRAME: [u8; 9] = [0xD2, 0x4B, 0x28, 0xB2, 0x57, 0x44, 0xE4, 0x08, 0x1C];

/// With another order of the bits, real frames would seem to have errors.
#[test]
fn two_real_frames_have_no_errors_and_these_parameters() {
    for (frame, kind, parameters, harmonics) in [
        (
            AMBE_SILENCE,
            FrameKind::Voice,
            [124, 0, 4, 165, 41, 10, 7, 7, 10],
            14,
        ),
        (
            TONE_FRAME,
            FrameKind::Tone,
            [126, 0, 11, 349, 0, 0, 0, 0, 0],
            0,
        ),
    ] {
        let fec = frame_fec(&frame);
        assert_eq!((fec.total_errors, fec.kind), (0, kind), "{frame:02X?}");
        let trace = decode_trace(&frame);
        assert_eq!(trace.parameters(), parameters, "{kind:?}");
        assert_eq!(trace.harmonics(), harmonics, "{kind:?}");
    }
}

/// Whether a sound is a sine from its start, to 1 % of its amplitude.
fn is_sine(sound: &[i16], hertz: f32) -> bool {
    let amplitude = f32::from(loudest(sound));
    let step = std::f32::consts::TAU * hertz / 8000.0;
    (1_u16..).zip(sound).all(|(n, sample)| {
        let sine = amplitude * (step * f32::from(n)).sin();
        (f32::from(*sample) - sine).abs() < 0.01 * amplitude
    })
}

/// A TH-D75 that hears a steady tone sends no voice but the number of the
/// nearest tone, in steps of 31.25 Hz.
#[test]
fn the_tones_of_a_th_d75_are_the_ones_it_heard() {
    for (heard, frame) in [
        (
            210.0,
            [0x92, 0x89, 0x20, 0xD3, 0x01, 0x4C, 0x90, 0xCD, 0x20],
        ),
        (
            440.0,
            [0xC2, 0x4A, 0x20, 0xB2, 0xD6, 0x45, 0xF4, 0x48, 0x18],
        ),
        (
            550.0,
            [0xB2, 0x4C, 0x2C, 0xD2, 0xC7, 0x18, 0xE3, 0x0E, 0x08],
        ),
        (
            660.0,
            [0xB2, 0x4C, 0x3C, 0xA3, 0x47, 0x45, 0xF6, 0x86, 0x30],
        ),
    ] {
        let fec = frame_fec(&frame);
        assert_eq!(
            (fec.total_errors, fec.kind),
            (0, FrameKind::Tone),
            "{heard}"
        );
        let nearest = (heard / 31.25_f32).round() * 31.25;
        let sound = AmbeDecoder::new().decode_frame(&frame);
        assert!(loudest(&sound) > 5000, "{heard}: {}", loudest(&sound));
        assert!(is_sine(&sound, nearest), "{heard} as {nearest} Hz");
    }
}

/// Speech from a radio, without a bit error.
const SPEECH: [[u8; 9]; 6] = [
    [0xF8, 0x98, 0x96, 0x1A, 0x62, 0x7B, 0xC0, 0x3C, 0x90],
    [0xF8, 0x5C, 0x1F, 0xE5, 0x7B, 0x81, 0xF1, 0xB0, 0x85],
    [0xDD, 0xBD, 0x55, 0xFD, 0x7F, 0x33, 0x72, 0x87, 0x8B],
    [0xF1, 0x7A, 0xD3, 0xDF, 0xFB, 0x7A, 0xC8, 0x71, 0xB6],
    [0xE8, 0x5D, 0xCF, 0xE5, 0x48, 0x73, 0xA3, 0x55, 0xBB],
    [0xC8, 0x5E, 0x57, 0xAC, 0xD8, 0xA4, 0x9A, 0x2D, 0x42],
];

/// The loudest noise in place of a frame.
const QUIET: u16 = 98;

fn loudest(sound: &[i16]) -> u16 {
    sound.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
}

/// A decoder in the middle of the transmission `SPEECH`.
fn talking() -> AmbeDecoder {
    let mut decoder = AmbeDecoder::new();
    for frame in &SPEECH {
        let _sound = decoder.decode_frame(frame);
    }
    decoder
}

/// The frame with `per_codeword` wrong bits in each of C0 and C1.
fn damage(frame: [u8; 9], per_codeword: usize) -> [u8; 9] {
    let flip = |bits: &[usize]| {
        let mut damaged = frame;
        for bit in bits {
            if let Some(byte) = damaged.get_mut(bit / 8) {
                *byte ^= 1 << (bit % 8);
            }
        }
        damaged
    };
    let single = |bit: &usize| frame_fec(&flip(&[*bit]));
    let first = (0..72).filter(|bit| single(bit).c0_errors == 1);
    let second = (0..72).filter(|bit| {
        let fec = single(bit);
        fec.c0_errors == 0 && fec.total_errors == 1
    });
    let bits: Vec<usize> = first
        .take(per_codeword)
        .chain(second.take(per_codeword))
        .collect();
    flip(&bits)
}

#[test]
fn a_damaged_frame_repeats_the_one_before() {
    let [a, b, ..] = SPEECH;
    let [slightly, badly, other] = [damage(a, 1), damage(a, 2), damage(b, 2)];
    let corrected = [slightly, badly, other].map(|frame| frame_fec(&frame));
    assert_eq!(corrected.map(|fec| fec.total_errors), [2, 4, 4]);
    assert_eq!(corrected.map(|fec| fec.kind), [FrameKind::Voice; 3]);

    let [slightly, badly, other] =
        [slightly, badly, other].map(|frame| talking().decode_frame(&frame));
    assert_ne!(slightly, badly, "two corrected bits: the frame itself");
    assert_eq!(badly, other, "four corrected bits: whatever the frame says");
    assert!(loudest(&badly) > QUIET, "speech: {}", loudest(&badly));
}

#[test]
fn frames_that_stay_away_fade_to_noise_and_clear_the_history() {
    let [first, second, ..] = SPEECH;
    let mut decoder = talking();
    let repeated = [decoder.conceal_frame(), decoder.conceal_frame()];
    for sound in repeated {
        assert!(loudest(&sound) > QUIET, "speech: {}", loudest(&sound));
    }
    for _ in 0..6 {
        let sound = decoder.conceal_frame();
        assert!(loudest(&sound) <= QUIET, "noise: {}", loudest(&sound));
    }

    // Damaged frames count as well.
    let mut decoder = talking();
    let _lost = decoder.conceal_frame();
    let _damaged = decoder.decode_frame(&damage(first, 2));
    let third = decoder.conceal_frame();
    assert!(loudest(&third) <= QUIET, "noise: {}", loudest(&third));
    let fourth = decoder.decode_frame(&damage(first, 2));
    assert!(loudest(&fourth) <= QUIET, "noise: {}", loudest(&fourth));
    let mut fresh = AmbeDecoder::new();
    for frame in [first, second] {
        assert_eq!(decoder.decode_frame(&frame), fresh.decode_frame(&frame));
    }
}

#[test]
fn a_good_frame_ends_the_count_of_lost_ones() {
    let mut decoder = talking();
    for frame in SPEECH.iter().cycle().take(12) {
        let repeated = decoder.conceal_frame();
        assert!(loudest(&repeated) > QUIET, "speech: {}", loudest(&repeated));
        let _good = decoder.decode_frame(frame);
    }
}

#[test]
fn a_tone_and_an_erasure_clear_the_history() {
    let [first, second, ..] = SPEECH;
    let mut decoder = talking();
    let tone = decoder.decode_frame(&TONE_FRAME);
    assert!(loudest(&tone) > QUIET, "a sine: {}", loudest(&tone));
    let mut fresh = AmbeDecoder::new();
    for frame in [first, second] {
        assert_eq!(decoder.decode_frame(&frame), fresh.decode_frame(&frame));
    }

    let erasure = (0_u32..)
        .map(|n| {
            let mut frame = [0; 9];
            if let Some(low) = frame.first_chunk_mut::<4>() {
                *low = n.to_le_bytes();
            }
            frame
        })
        .take(1 << 16)
        .find(|frame| frame_fec(frame).kind == FrameKind::Erasure);
    assert!(
        erasure.is_some(),
        "an erasure among the first 65,536 frames"
    );
    let mut decoder = talking();
    let mut fresh = AmbeDecoder::new();
    assert_eq!(
        erasure.map(|frame| decoder.decode_frame(&frame)),
        Some([0; 160])
    );
    for frame in [first, second] {
        assert_eq!(decoder.decode_frame(&frame), fresh.decode_frame(&frame));
    }
}

#[test]
fn samples_stay_within_95_percent_of_full_scale() -> Result<(), TuningError> {
    let tuning = SynthesisTuning::new(TuningSpec {
        unvoiced_gain: 1_000_000.0,
        ..TuningSpec::default()
    })?;
    let mut decoder = AmbeDecoder::with_tuning(tuning);
    let sound: Vec<i16> = SPEECH
        .iter()
        .flat_map(|f| decoder.decode_frame(f))
        .collect();
    assert_eq!(loudest(&sound), 31_129, "95 % of 32,767");
    Ok(())
}

#[test]
fn silence_is_quiet_noise() {
    let mut decoder = AmbeDecoder::new();
    let first = decoder.decode_frame(&AMBE_SILENCE);
    assert_eq!(first, [0; 160], "fades in from nothing");
    for frame in 1..100 {
        let loudest = loudest(&decoder.decode_frame(&AMBE_SILENCE));
        assert!((40..=QUIET).contains(&loudest), "frame {frame}: {loudest}");
    }
}

#[test]
fn a_new_decoder_has_nothing_to_repeat() {
    assert_eq!(AmbeDecoder::new().conceal_frame(), [0; 160]);
}

#[test]
fn a_tone_frame_is_a_sine_that_goes_on_in_the_next_frame() {
    let mut decoder = AmbeDecoder::new();
    let sound = [TONE_FRAME; 2].map(|frame| decoder.decode_frame(&frame));
    assert!(is_sine(sound.as_flattened(), 437.5), "{sound:?}");
}

#[test]
fn a_tone_clears_the_history_of_the_parameters() {
    let [first, second, third, ..] = SPEECH;
    let mut parameters = AmbeParamExtractor::new();
    for frame in [first, second] {
        let _voice = parameters.extract(&frame);
    }
    let kept = parameters.clone().extract(&third);
    assert_eq!(parameters.extract(&TONE_FRAME).kind(), FrameKind::Tone);
    let cleared = parameters.extract(&third);
    assert_ne!(cleared, kept, "the frames before change this one");
    assert_eq!(cleared, AmbeParamExtractor::new().extract(&third));
}

#[test]
fn the_parameters_stay_finite_whatever_is_received() {
    proptest!(ProptestConfig::with_cases(64), |(
        frames in proptest::collection::vec(
            proptest::option::of(proptest::array::uniform9(any::<u8>())),
            1..20,
        ),
    )| {
        let mut decoder = AmbeDecoder::new();
        let mut extractor = AmbeParamExtractor::new();
        for frame in frames {
            let parameters = if let Some(received) = frame {
                let _sound = decoder.decode_frame(&received);
                extractor.extract(&received)
            } else {
                let _sound = decoder.conceal_frame();
                extractor.conceal()
            };
            prop_assert!(parameters.f0_hz().is_finite(), "pitch");
            prop_assert!(parameters.amplitudes().iter().all(|a| a.is_finite()), "amplitudes");
        }
    });
}

#[test]
fn equal_frames_give_equal_samples() {
    let special = [[0; 9], [0xFF; 9], AMBE_SILENCE, TONE_FRAME];
    let mut one = AmbeDecoder::new();
    let mut other = AmbeDecoder::default();
    for frame in special.iter().chain(&SPEECH).chain(&special) {
        assert_eq!(
            one.decode_frame(frame),
            other.decode_frame(frame),
            "{frame:02X?}"
        );
    }
}

#[test]
fn a_decoder_can_move_to_another_thread_and_be_shared() {
    const fn is_send_and_sync<T: Send + Sync>() {}
    is_send_and_sync::<AmbeDecoder>();
}
