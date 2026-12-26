// SPDX-License-Identifier: GPL-2.0-or-later

//! Compares the parameters `b0` to `b8` of each frame with those that OP25 has
//! for the same sound.
//!
//! ```text
//! cargo run -p mbelib-rs --features encoder --example validate_bvec_vs_op25 -- \
//!     [--dp] sound.s16 op25.trace
//! ```
//!
//! With `--dp`, the pitch comes from `PitchTracker::estimate_with_lookahead`,
//! which looks two frames ahead as OP25 does. `sound.s16` is mono at 8 kHz,
//! signed 16-bit little-endian. The example `validate_quantize_vs_op25`
//! describes the trace.

#![expect(
    clippy::print_stdout,
    clippy::uninlined_format_args,
    clippy::cast_precision_loss,
    reason = "a program that prints numbers of frames and what part of all they are"
)]

// Dev-dependencies pulled in by sibling tests/examples. Acknowledge them here
// so `unused_crate_dependencies` stays silent for this compilation unit.
use proptest as _;
use wide as _;

use mbelib_rs::stages::{
    EncoderBuffers, FftPlan, FundamentalBin, PitchErrors, PitchMetric, PitchTracker,
    PrevFrameState, Spectrum, VuvState, analyze_frame, compute_e_p, detect_vuv_and_sa, quantize,
};
use mbelib_rs::{PcmFrame, sample_to_f32};
use realfft as _;
use std::io::{BufRead, BufReader, Read};

#[derive(Debug, Clone, Default)]
struct Op25Frame {
    b: [usize; 9],
}

/// With `--dp`, a frame that waits for the two after it.
struct DpSlot {
    e_p: PitchErrors,
    fft_out: Spectrum,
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
            cur = Some(Op25Frame::default());
        } else if let Some(f) = cur.as_mut()
            && let Some(rest) = trimmed.strip_prefix("b0..b8 = ")
        {
            let parts: Vec<usize> = rest
                .split_whitespace()
                .take(9)
                .filter_map(|s| s.parse().ok())
                .collect();
            for (slot, &v) in f.b.iter_mut().zip(parts.iter()) {
                *slot = v;
            }
        }
    }
    if let Some(f) = cur {
        frames.push(f);
    }
    Ok(frames)
}

fn load_pcm(path: &str) -> Result<Vec<f32>, std::io::Error> {
    let mut file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    let _len = file.read_to_end(&mut buf)?;
    Ok(buf
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| sample_to_f32(i16::from_le_bytes(*b)))
        .collect())
}

#[expect(clippy::too_many_lines, reason = "one step after the other")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let mut use_dp = false;
    let mut positional = Vec::new();
    for a in args.iter().skip(1) {
        if a == "--dp" {
            use_dp = true;
        } else {
            positional.push(a);
        }
    }
    let (Some(pcm_path), Some(trace_path)) = (positional.first(), positional.get(1)) else {
        eprintln!(
            "usage: {} [--dp] <pcm_file> <op25_trace_file>",
            args.first().map_or("validate", String::as_str)
        );
        eprintln!("  --dp: find the pitch with a look-ahead of two frames, as OP25 does");
        std::process::exit(2);
    };
    let pcm = load_pcm(pcm_path)?;
    let op25 = parse_trace(trace_path)?;
    eprintln!(
        "PCM: {} samples ({:.2}s), OP25 trace: {} frames, pitch: {}",
        pcm.len(),
        pcm.len() as f64 / 8000.0,
        op25.len(),
        if use_dp {
            "with look-ahead"
        } else {
            "without look-ahead"
        }
    );

    // The steps of `AmbeEncoder::encode_frame` one by one: it gives no
    // parameters, and silence where the pitch is uncertain.
    let mut bufs = EncoderBuffers::new();
    let mut plan = FftPlan::new();
    let mut tracker_state = PitchTracker::new();
    let mut vuv_state = VuvState::new();
    let mut prev = PrevFrameState::ZERO;

    let mut dp_slots: Vec<DpSlot> = Vec::with_capacity(2);

    let mut total = 0_usize;
    let mut per_field_match = [0_usize; 9];
    let mut first_mismatch_by_field: [Option<usize>; 9] = [None; 9];
    let mut exact_frame_match = 0_usize;

    for (frame_idx, chunk) in pcm.chunks(160).take(op25.len()).enumerate() {
        if chunk.len() < 160 {
            break;
        }
        let mut samples = [0.0_f32; 160];
        samples.copy_from_slice(chunk);
        let fft_out = analyze_frame(&PcmFrame::new(samples)?, &mut bufs, &mut plan);
        let e_p_current = compute_e_p(bufs.pitch_est_buf())?;

        // The pitch and the spectrum of the frame to encode, and its number.
        let (pitch, target_fft, emit_idx) = if use_dp {
            let slot = DpSlot {
                e_p: e_p_current,
                fft_out,
            };
            if dp_slots.len() < 2 {
                dp_slots.push(slot);
                continue;
            }
            let p = if let [s0, s1] = dp_slots.as_slice() {
                tracker_state.estimate_with_lookahead(&s0.e_p, &s1.e_p, &slot.e_p)
            } else {
                unreachable!("dp_slots holds exactly 2 slots after the `< 2` guard above")
            };
            let oldest = dp_slots.remove(0);
            let target = oldest.fft_out;
            dp_slots.push(slot);
            (p, target, frame_idx - 2)
        } else {
            let p = tracker_state.estimate(bufs.pitch_est_buf())?;
            (p, fft_out, frame_idx)
        };

        let f0_bin = FundamentalBin::new(256.0_f32 / pitch.period_samples())?;
        let e_p_for_vuv = PitchMetric::new((1.0 - pitch.confidence()).clamp(0.0, 1.0))?;
        let (vuv, amps) = detect_vuv_and_sa(&target_fft, f0_bin, &mut vuv_state, e_p_for_vuv)?;

        let outcome = quantize(pitch, vuv, &amps, &prev)?;
        prev = outcome.previous_state();
        let mut ours = outcome.parameters();
        // The trace holds the three bits of b8 that are sent.
        ours[8] /= 2;
        let op25_idx = emit_idx;

        let Some(op25_f) = op25.get(op25_idx) else {
            continue;
        };
        total += 1;
        let mut frame_ok = true;
        for (((&op25_v, &our_v), count), first) in op25_f
            .b
            .iter()
            .zip(ours.iter())
            .zip(per_field_match.iter_mut())
            .zip(first_mismatch_by_field.iter_mut())
        {
            if op25_v == our_v {
                *count += 1;
            } else {
                frame_ok = false;
                if first.is_none() {
                    *first = Some(op25_idx);
                }
            }
        }
        if frame_ok {
            exact_frame_match += 1;
        }
        if op25_idx < 10 {
            let op = &op25_f.b;
            println!(
                "F{:3}: OP25 b=[{:3} {:3} {:3} {:4} {:4} {:3} {:3} {:3} {:2}]",
                op25_idx, op[0], op[1], op[2], op[3], op[4], op[5], op[6], op[7], op[8]
            );
            println!(
                "      OURS b=[{:3} {:3} {:3} {:4} {:4} {:3} {:3} {:3} {:2}]{}",
                ours[0],
                ours[1],
                ours[2],
                ours[3],
                ours[4],
                ours[5],
                ours[6],
                ours[7],
                ours[8],
                if frame_ok { "  MATCH" } else { "  DIFF" },
            );
        }
    }

    println!();
    println!("=== SUMMARY ({} frames) ===", total);
    println!(
        "exact 9-field match: {}/{} ({:.1}%)",
        exact_frame_match,
        total,
        100.0 * exact_frame_match as f64 / total.max(1) as f64
    );
    for (i, (count, first_mismatch)) in per_field_match
        .iter()
        .zip(first_mismatch_by_field.iter())
        .enumerate()
    {
        let first = first_mismatch.map_or_else(
            || "no divergence".to_string(),
            |f| format!("first diverge at F{f}"),
        );
        println!(
            "  b{i}: {:3}/{} ({:5.1}%)  [{}]",
            count,
            total,
            100.0 * *count as f64 / total.max(1) as f64,
            first
        );
    }
    Ok(())
}
