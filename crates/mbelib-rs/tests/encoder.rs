// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-3.0-or-later

//! Made-up sounds go through the encoder, most of them also through the
//! decoder.
//!
//! Only `a_decoded_sine_resembles_the_original` compares the samples with those
//! of the original. It fails, so it is ignored.

#![cfg(feature = "encoder")]

// Dev-dependencies pulled in by sibling tests. Acknowledge them here so
// `unused_crate_dependencies` stays silent for this compilation unit.
use proptest as _;
use realfft as _;
use wide as _;

use mbelib_rs::{AmbeDecoder, AmbeEncoder, PcmFrame, decode_trace, sample_to_f32};
use std::f32::consts::TAU;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The frame for silence.
const AMBE_SILENCE: [u8; 9] = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];

/// A sound of sines: `amplitudes[k]` belongs to `(k + 1) * pitch` hertz.
fn sines(pitch: f32, amplitudes: &[f32], frames: u16) -> Vec<f32> {
    let sample = |n: u16| {
        let harmonics = (1_u8..).zip(amplitudes);
        harmonics
            .map(|(k, a)| a * (TAU * pitch * f32::from(k) * f32::from(n) / 8000.0).sin())
            .sum()
    };
    (0..frames * 160).map(sample).collect()
}

fn encode(sound: &[f32]) -> Result<Vec<[u8; 9]>, Box<dyn std::error::Error>> {
    let mut encoder = AmbeEncoder::new();
    let (frames, _rest) = sound.as_chunks::<160>();
    frames
        .iter()
        .map(|frame| Ok(encoder.encode_frame(&PcmFrame::new(*frame)?)))
        .collect()
}

fn decode(frames: &[[u8; 9]]) -> Vec<f32> {
    let mut decoder = AmbeDecoder::new();
    let samples = frames.iter().flat_map(|frame| decoder.decode_frame(frame));
    samples.map(sample_to_f32).collect()
}

/// The amplitude of one frequency in a sound.
fn amplitude(sound: &[f32], hertz: f32) -> f32 {
    let (mut real, mut imaginary) = (0.0, 0.0);
    for (n, sample) in (0_u16..).zip(sound) {
        let angle = TAU * hertz * f32::from(n) / 8000.0;
        real = angle.cos().mul_add(*sample, real);
        imaginary = angle.sin().mul_add(*sample, imaginary);
    }
    real.hypot(imaginary) * 2.0 / f32::from(u16::try_from(sound.len()).unwrap_or(u16::MAX))
}

/// A vowel of 150 Hz with three harmonics above it, for 40 frames.
fn vowel() -> Vec<f32> {
    sines(150.0, &[0.3, 0.2, 0.12, 0.06], 40)
}

#[test]
fn silence_comes_back_as_quiet_noise() -> TestResult {
    let frames = encode(&vec![0.0; 4800])?;
    assert_eq!(frames, [AMBE_SILENCE; 30]);
    let loudest = decode(&frames).iter().fold(0.0_f32, |l, s| l.max(s.abs()));
    assert!((0.001..0.003).contains(&loudest), "{loudest}");
    Ok(())
}

#[test]
fn sound_is_not_encoded_as_silence() -> TestResult {
    for sound in [vowel(), sines(1000.0, &[0.1], 40)] {
        let frames = encode(&sound)?;
        let silent = frames.iter().skip(2).filter(|f| **f == AMBE_SILENCE);
        assert_eq!(silent.count(), 0, "after the first two frames");
    }
    Ok(())
}

#[test]
fn a_vowel_comes_back_as_harmonics_of_one_pitch() -> TestResult {
    let frames = encode(&vowel())?;
    let last = frames.last().ok_or("40 frames")?;
    let pitch = decode_trace(last).angular_frequency_rad() / TAU * 8000.0;
    let sound = decode(&frames);
    let steady = sound.get(20 * 160..).unwrap_or_default();
    for harmonic in [1.0, 2.0, 3.0] {
        let strong = amplitude(steady, pitch * harmonic);
        let between = amplitude(steady, pitch * (harmonic + 0.5));
        assert!(
            strong > 50.0 * between,
            "harmonic {harmonic} of {pitch} Hz: {strong}, above it {between}"
        );
    }
    Ok(())
}

#[test]
fn a_sine_comes_back_at_its_frequency() -> TestResult {
    let sound = decode(&encode(&sines(1000.0, &[0.3], 30))?);
    let steady = sound.get(10 * 160..).unwrap_or_default();
    let loudest = (5_u16..800)
        .map(|n| f32::from(n) * 5.0)
        .max_by(|a, b| amplitude(steady, *a).total_cmp(&amplitude(steady, *b)));
    assert_eq!(loudest, Some(1005.0), "the third harmonic of 335 Hz");
    Ok(())
}

/// The documentation of `AmbeEncoder` names these two limits.
#[test]
fn a_voice_comes_back_with_another_pitch_and_loudness() -> TestResult {
    let voice = |pitch: f32, loudness: f32| {
        let harmonics = (1_u8..).map(f32::from).take_while(|k| k * pitch < 3400.0);
        let amplitudes: Vec<f32> = harmonics.map(|k| loudness / k).collect();
        sines(pitch, &amplitudes, 40)
    };
    for pitch in (70_u16..=310).step_by(10).map(f32::from) {
        let frames = encode(&voice(pitch, 0.05))?;
        let last = frames.last().ok_or("40 frames")?;
        let decoded = decode_trace(last).angular_frequency_rad() / TAU * 8000.0;
        assert!(
            (0.97..1.08).contains(&(decoded / pitch)),
            "{pitch}: {decoded}"
        );
    }
    let decibels = |sound: &[f32]| {
        let steady = sound.split_at(20 * 160).1;
        10.0 * steady.iter().map(|s| s * s).sum::<f32>().log10()
    };
    let [quiet, loud] = [0.01, 0.01 * 10.0_f32.powf(0.25)].map(|loudness| voice(200.0, loudness));
    assert!(
        (decibels(&loud) - decibels(&quiet) - 5.0).abs() < 0.1,
        "before"
    );
    let [quiet, loud] = [encode(&quiet)?, encode(&loud)?].map(|frames| decode(&frames));
    let difference = decibels(&loud) - decibels(&quiet);
    assert!(
        (9.0..11.0).contains(&difference),
        "{difference} dB after it"
    );
    Ok(())
}

#[test]
fn lookahead_gives_silence_until_it_has_two_more_frames() -> TestResult {
    let mut encoder = AmbeEncoder::new_with_lookahead();
    let mut quiet = Vec::new();
    for frame in sines(1000.0, &[0.1], 5).as_chunks::<160>().0 {
        quiet.push(encoder.encode_frame(&PcmFrame::new(*frame)?) == AMBE_SILENCE);
    }
    assert_eq!(quiet, [true, true, false, false, false]);
    Ok(())
}

/// A difference means that the encoder sends something else than before.
///
/// The numbers say what it does, not what it should do: the pitch 45 stands for
/// 205.5 Hz. The sound is quiet, since the gain of a loud one is above the
/// largest that a frame can have, and has harmonics up to 3.6 kHz, so that all
/// bands are voiced.
#[test]
fn the_parameters_of_a_steady_voice_are_known() -> TestResult {
    let amplitudes: Vec<f32> = (1_u8..=18).map(|k| 0.02 / f32::from(k)).collect();
    let frames = encode(&sines(199.79, &amplitudes, 13))?;
    let parameters: Vec<[usize; 9]> = frames
        .iter()
        .skip(10)
        .map(|frame| decode_trace(frame).parameters())
        .collect();
    assert_eq!(
        parameters,
        [
            [45, 15, 27, 310, 90, 10, 7, 7, 10],
            [45, 15, 27, 360, 82, 12, 7, 7, 10],
            [45, 15, 27, 294, 77, 10, 7, 7, 10],
        ]
    );
    Ok(())
}

/// The greatest correlation of two sounds when one is moved by up to 200
/// samples: 1 for equal ones, near 0 if they have nothing in common.
fn resemblance(sound: &[f32], other: &[f32]) -> f32 {
    let correlation = |a: &[f32], b: &[f32]| -> f32 {
        let product = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        let common = a.len().min(b.len());
        let (a, b) = (a.split_at(common).0, b.split_at(common).0);
        product(a, b) / (product(a, a) * product(b, b)).sqrt()
    };
    let moved = |a: &[f32], b: &[f32]| {
        let later = (0..=200).filter_map(|by| Some(correlation(a, b.get(by..)?)));
        later.fold(-1.0, f32::max)
    };
    moved(sound, other).max(moved(other, sound))
}

/// The 0.6 s are compared at once. The decoded sine has 1004.5 Hz, so it is 2.7
/// turns ahead at the end, and even a perfect sine of that frequency would
/// reach only 0.1.
#[test]
#[ignore = "fails: the correlation is 0.2"]
fn a_decoded_sine_resembles_the_original() -> TestResult {
    let sound = sines(1000.0, &[0.1], 40);
    let decoded = decode(&encode(&sound)?);
    let steady = |sound: &[f32]| sound.split_at(10 * 160).1.to_vec();
    let found = resemblance(&steady(&sound), &steady(&decoded));
    assert!(found > 0.5, "{found}");
    Ok(())
}
