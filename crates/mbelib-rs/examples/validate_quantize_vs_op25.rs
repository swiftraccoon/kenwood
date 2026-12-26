// SPDX-License-Identifier: GPL-2.0-or-later

//! Gives `quantize` what OP25 found in a sound and compares the parameters `b0`
//! to `b8` with those of OP25. A difference can only come from this step. `b8`
//! is no measure: OP25 sends the lower three bits of its number, and this crate
//! the upper three, which mbelib reads.
//!
//! ```text
//! cargo run -p mbelib-rs --features encoder --example validate_quantize_vs_op25 -- \
//!     op25.trace
//! ```
//!
//! # The trace
//!
//! All examples that compare with OP25 read the same trace. Write a program
//! that calls `ambe_encoder` of OP25 for every 160 samples and then prints
//! these lines. Other lines are skipped.
//!
//! | Line | Meaning |
//! |---|---|
//! | `FRAME 0` | Starts a frame. |
//! | `ref_pitch = 10240  num_harms = 18` | From `imbe_param`: the pitch period in steps of 1/256 sample and the number of harmonics. |
//! | `sa[] = 1172 587 391 …` | From `imbe_param`: the amplitude of each harmonic. |
//! | `v_uv_dsn[] = 1 1 0 …` | From `imbe_param`: 1 for each harmonic that is voiced, 0 for noise. |
//! | `b0..b8 = 45 8 30 …` | The parameters, of `b8` the three bits that are sent. |
//! | `prev_L = 18` | From the private member `prev_mp`: the number of harmonics that the encoder keeps for the next frame. |
//! | `prev_log2Ml = 0 3.1 2.9 …` | From `prev_mp`: the logarithms of their amplitudes, after a first number that has no meaning. |

#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::cast_precision_loss,
    clippy::uninlined_format_args,
    reason = "a program that prints numbers of frames and what part of all they are"
)]

// Dev-dependencies pulled in by sibling tests/examples. Acknowledge them here
// so `unused_crate_dependencies` stays silent for this compilation unit.
use proptest as _;
use realfft as _;
use wide as _;

use mbelib_rs::stages::{
    MAX_BANDS, MAX_HARMONICS, PitchEstimate, PitchMetric, PrevFrameState, SpectralAmplitudes,
    StageError, VuvDecisions, quantize,
};
use std::io::{BufRead, BufReader};

/// The values of a frame in the trace.
#[derive(Debug, Clone)]
struct Op25Frame {
    ref_pitch_q88: u16,
    num_harms: usize,
    sa: Vec<i32>,
    v_uv_dsn: Vec<bool>,
    b: [usize; 9],
    prev_log2_ml: [f32; 57],
    prev_l: usize,
}

fn parse_trace(path: &str) -> Result<Vec<Op25Frame>, std::io::Error> {
    let file = std::fs::File::open(path)?;
    let reader = BufReader::new(file);
    let mut frames: Vec<Op25Frame> = Vec::new();
    let mut cur: Option<Op25Frame> = None;
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim_start();
        if trimmed.strip_prefix("FRAME ").is_some() {
            if let Some(f) = cur.take() {
                frames.push(f);
            }
            cur = Some(Op25Frame {
                ref_pitch_q88: 0,
                num_harms: 0,
                sa: Vec::new(),
                v_uv_dsn: Vec::new(),
                b: [0; 9],
                prev_log2_ml: [0.0; 57],
                prev_l: 0,
            });
        } else if let Some(f) = cur.as_mut() {
            if let Some(rest) = trimmed.strip_prefix("ref_pitch = ") {
                let parts: Vec<&str> = rest.split_whitespace().collect();
                f.ref_pitch_q88 = parts.first().and_then(|s| s.parse().ok()).unwrap_or(0);
                for (i, w) in parts.iter().enumerate() {
                    if *w == "num_harms" {
                        f.num_harms = parts.get(i + 2).and_then(|s| s.parse().ok()).unwrap_or(0);
                    }
                }
            } else if let Some(rest) = trimmed.strip_prefix("sa[] = ") {
                f.sa = rest
                    .split_whitespace()
                    .filter_map(|s| s.parse().ok())
                    .collect();
            } else if let Some(rest) = trimmed.strip_prefix("v_uv_dsn[] = ") {
                f.v_uv_dsn = rest
                    .split_whitespace()
                    .map(|s| s.parse::<i32>().unwrap_or(0) != 0)
                    .collect();
            } else if let Some(rest) = trimmed.strip_prefix("b0..b8 = ") {
                let parts: Vec<usize> = rest
                    .split_whitespace()
                    .take(9)
                    .filter_map(|s| s.parse().ok())
                    .collect();
                for (slot, &v) in f.b.iter_mut().zip(parts.iter()) {
                    *slot = v;
                }
            } else if let Some(rest) = trimmed.strip_prefix("prev_L = ") {
                let parts: Vec<&str> = rest.split_whitespace().collect();
                f.prev_l = parts.first().and_then(|s| s.parse().ok()).unwrap_or(0);
            } else if let Some(rest) = trimmed.strip_prefix("prev_log2Ml = ") {
                let vals: Vec<f32> = rest
                    .split_whitespace()
                    .filter_map(|s| s.parse().ok())
                    .collect();
                for (slot, &v) in f.prev_log2_ml.iter_mut().zip(vals.iter()) {
                    *slot = v;
                }
            }
        }
    }
    if let Some(f) = cur {
        frames.push(f);
    }
    Ok(frames)
}

fn pitch_from_op25(ref_pitch_q88: u16, confidence: f32) -> Result<PitchEstimate, StageError> {
    let period = f32::from(ref_pitch_q88) / 256.0;
    PitchEstimate::new(period, PitchMetric::new(confidence)?)
}

/// The voicing of the bands. The trace has it for each harmonic, and the three
/// harmonics of a band are equal.
fn vuv_from_op25(
    v_uv_dsn: &[bool],
    num_harms: usize,
    num_bands: usize,
) -> Result<VuvDecisions, StageError> {
    let mut voiced = [false; MAX_BANDS];
    for (b_idx, slot) in voiced.iter_mut().enumerate().take(num_bands.min(MAX_BANDS)) {
        let harm_in_band = b_idx * 3;
        *slot = v_uv_dsn
            .get(harm_in_band.min(num_harms.saturating_sub(1)))
            .copied()
            .unwrap_or(false);
    }
    VuvDecisions::new(voiced, num_bands)
}

/// The amplitudes, which have the same scale as in this crate: 16-bit samples.
fn amps_from_op25(sa: &[i32], num_harms: usize) -> Result<SpectralAmplitudes, StageError> {
    let mut magnitudes = [0.0_f32; MAX_HARMONICS];
    for (slot, &v) in magnitudes.iter_mut().zip(sa.iter().take(num_harms)) {
        *slot = v as f32;
    }
    SpectralAmplitudes::new(magnitudes, num_harms)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let Some(path) = args.get(1) else {
        eprintln!(
            "usage: {} <op25_trace_file>",
            args.first().map_or("validate", |v| v.as_str())
        );
        std::process::exit(2);
    };
    let frames = parse_trace(path)?;
    eprintln!("parsed {} frames", frames.len());

    let mut exact_b_match = 0_usize;
    let mut b0_match = 0_usize;
    let mut b_total = 0_usize;
    let mut b_pos_matches = [0_usize; 9];

    // Also a frame without harmonics, which is not compared, counts as the one
    // before.
    let mut prev_frame: Option<&Op25Frame> = None;
    for (i, f) in frames.iter().enumerate() {
        // The trace has no gain, and `quantize` only passes it on.
        let prev = match prev_frame {
            None => PrevFrameState::ZERO,
            Some(pf) => PrevFrameState::new(pf.prev_log2_ml, pf.prev_l, 0.0)?,
        };
        prev_frame = Some(f);
        if f.num_harms == 0 {
            continue;
        }
        let pitch = pitch_from_op25(f.ref_pitch_q88, 0.5)?;
        let amps = amps_from_op25(&f.sa, f.num_harms)?;
        let num_bands = f.num_harms.div_ceil(3).min(MAX_BANDS);
        let vuv = vuv_from_op25(&f.v_uv_dsn, f.num_harms, num_bands)?;

        let outcome = quantize(pitch, vuv, &amps, &prev)?;
        let mut ours = outcome.parameters();
        // The trace holds the three bits of b8 that are sent.
        ours[8] /= 2;

        b_total += 1;
        if ours == f.b {
            exact_b_match += 1;
        }
        if ours.first() == f.b.first() {
            b0_match += 1;
        }
        for ((our_v, op25_v), count) in ours.iter().zip(f.b.iter()).zip(b_pos_matches.iter_mut()) {
            if our_v == op25_v {
                *count += 1;
            }
        }
        if i < 20 {
            println!(
                "F{i:3}: OP25 b={:?}  OURS b={:?}  {}",
                f.b,
                ours,
                if ours == f.b { "MATCH" } else { "DIFF" }
            );
        }
    }

    println!();
    println!("=== SUMMARY ({b_total} frames) ===");
    println!(
        "exact b[0..8] match: {}/{} ({:.1}%)",
        exact_b_match,
        b_total,
        100.0 * exact_b_match as f64 / b_total.max(1) as f64
    );
    println!("b0 match: {}/{}", b0_match, b_total);
    for (k, count) in b_pos_matches.iter().enumerate() {
        println!(
            "  b{k} match: {}/{} ({:.1}%)",
            count,
            b_total,
            100.0 * *count as f64 / b_total.max(1) as f64
        );
    }
    Ok(())
}
