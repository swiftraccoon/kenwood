// SPDX-License-Identifier: GPL-2.0-or-later

//! Compares both ways to find the pitch with that of OP25:
//! `PitchTracker::estimate`, which knows no later frames, and
//! `PitchTracker::estimate_with_lookahead`, which waits for two.
//!
//! ```text
//! cargo run -p mbelib-rs --features encoder --example validate_dp_vs_op25 -- \
//!     sound.s16 op25.trace
//! ```
//!
//! `sound.s16` is mono at 8 kHz, signed 16-bit little-endian. The example
//! `validate_quantize_vs_op25` describes the trace.

#![expect(
    clippy::print_stdout,
    clippy::cast_precision_loss,
    reason = "a program that prints numbers of frames and what part of all they are"
)]

// Dev-dependencies pulled in by sibling tests/examples. Acknowledge them here
// so `unused_crate_dependencies` stays silent for this compilation unit.
use proptest as _;
use wide as _;

use mbelib_rs::stages::{
    EncoderBuffers, FftPlan, PitchErrors, PitchTracker, analyze_frame, compute_e_p,
};
use mbelib_rs::{PcmFrame, sample_to_f32};
use realfft as _;
use std::io::{BufRead, BufReader, Read};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let (Some(pcm_path), Some(trace_path)) = (arguments.next(), arguments.next()) else {
        return Err("usage: validate_dp_vs_op25 <pcm_file> <op25_trace_file>".into());
    };

    let pcm: Vec<f32> = {
        let mut f = std::fs::File::open(&pcm_path)?;
        let mut buf = Vec::new();
        let _len = f.read_to_end(&mut buf)?;
        buf.as_chunks::<2>()
            .0
            .iter()
            .map(|b| sample_to_f32(i16::from_le_bytes(*b)))
            .collect()
    };

    let op25_pitch: Vec<f32> = {
        let f = std::fs::File::open(&trace_path)?;
        let r = BufReader::new(f);
        let mut out = Vec::new();
        for line in r.lines().map_while(Result::ok) {
            if let Some(rest) = line.trim_start().strip_prefix("ref_pitch = ") {
                let Some(token) = rest.split_whitespace().next() else {
                    continue;
                };
                let q88: u16 = token.parse()?;
                out.push(f32::from(q88) / 256.0);
            }
        }
        out
    };

    let mut bufs = EncoderBuffers::new();
    let mut plan = FftPlan::new();
    let mut ring: Vec<PitchErrors> = Vec::with_capacity(3);
    let mut single = PitchTracker::new();
    let mut dp = PitchTracker::new();

    let mut single_periods = Vec::new();
    let mut dp_periods = Vec::new();

    for frame in pcm.chunks(160).take(op25_pitch.len()) {
        if frame.len() < 160 {
            break;
        }
        let mut samples = [0.0_f32; 160];
        samples.copy_from_slice(frame);
        let _spectrum = analyze_frame(&PcmFrame::new(samples)?, &mut bufs, &mut plan);
        let e_p = compute_e_p(bufs.pitch_est_buf())?;

        let s_est = single.estimate(bufs.pitch_est_buf())?;
        single_periods.push(s_est.period_samples());

        // The other way needs the errors of three frames.
        ring.push(e_p);
        if let [r0, r1, r2] = ring.as_slice() {
            let est = dp.estimate_with_lookahead(r0, r1, r2);
            dp_periods.push(est.period_samples());
            let _oldest = ring.remove(0);
        } else {
            dp_periods.push(0.0);
        }
    }

    let within = |diffs: &[f32]| diffs.iter().filter(|&&d| d.abs() < 5.0).count();
    let single_diffs: Vec<f32> = single_periods
        .iter()
        .zip(&op25_pitch)
        .map(|(a, b)| a - b)
        .collect();
    // It gives the pitch of a frame two frames later.
    let dp_diffs: Vec<f32> = dp_periods
        .iter()
        .skip(2)
        .zip(op25_pitch.iter())
        .map(|(a, b)| a - b)
        .collect();

    println!("frames: {}", op25_pitch.len());
    println!(
        "single-frame within ±5 samples: {}/{}  ({:.1}%)",
        within(&single_diffs),
        single_diffs.len(),
        100.0 * within(&single_diffs) as f64 / single_diffs.len() as f64
    );
    println!(
        "DP (lookahead) within ±5 samples: {}/{}  ({:.1}%)",
        within(&dp_diffs),
        dp_diffs.len(),
        100.0 * within(&dp_diffs) as f64 / dp_diffs.len() as f64
    );
    Ok(())
}
