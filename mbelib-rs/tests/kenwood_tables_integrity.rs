// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The tables of the TH-D75 are unchanged and hold what their documentation
//! says.

#![cfg(feature = "kenwood-tables")]

// Dev-dependencies pulled in by sibling tests. Acknowledge them here so
// `unused_crate_dependencies` stays silent for this compilation unit.
use proptest as _;
use realfft as _;
use wide as _;

use mbelib_rs::kenwood::{
    biquads as bank, function_constants as function, interleaver::HEADER_INTERLEAVER, support,
};
use std::f64::consts::{LN_2, LN_10, TAU};

/// How strong the sum `c[0] + c[1] z + c[2] z² + …` is for a sine that makes
/// `turns` turns in a sample.
fn strength(coefficients: impl IntoIterator<Item = f32>, turns: f64) -> f64 {
    let (mut real, mut imaginary, mut angle) = (0.0, 0.0, 0.0_f64);
    for c in coefficients {
        real = f64::from(c).mul_add(angle.cos(), real);
        imaginary = f64::from(c).mul_add(angle.sin(), imaginary);
        angle = TAU.mul_add(turns, angle);
    }
    real.hypot(imaginary)
}

/// The gain of a row of sections `[b0, b1, b2, a1, a2]`.
fn gain(sections: &[f32], turns: f64) -> f64 {
    let section = |s: &[f32]| match *s {
        [b0, b1, b2, a1, a2] => strength([b0, b1, b2], turns) / strength([1.0, a1, a2], turns),
        _ => f64::NAN,
    };
    sections.chunks(5).map(section).product()
}

/// The first and the last frequency, in whole hertz, that lose no more than 3
/// dB of the greatest gain.
fn band(rate: u16, gain: impl Fn(f64) -> f64) -> Option<(u16, u16)> {
    let gains: Vec<(u16, f64)> = (0..=rate / 2)
        .map(|hertz| (hertz, gain(f64::from(hertz) / f64::from(rate))))
        .collect();
    let greatest = gains.iter().map(|(_, gain)| *gain).fold(0.0, f64::max);
    let mut passed = gains
        .iter()
        .filter(|(_, gain)| *gain >= greatest * 0.5_f64.sqrt())
        .map(|(hertz, _)| *hertz);
    let first = passed.next()?;
    Some((first, passed.next_back().unwrap_or(first)))
}

#[test]
fn the_filters_pass_the_bands_in_their_documentation() {
    let part = |bank: &[f32], start: usize, sections: usize| -> Vec<f32> {
        bank.iter()
            .skip(start)
            .take(5 * sections)
            .copied()
            .collect()
    };
    for (name, filter, first, last) in [
        ("alone", part(&bank::HIGH_PASS_33HZ, 0, 1), 34, 4000),
        ("B", part(&bank::BIQUAD_BANK_B, 0, 11), 550, 3050),
        ("C", part(&bank::BIQUAD_BANK_C, 0, 11), 1050, 2550),
        ("D", part(&bank::BIQUAD_BANK_D, 0, 10), 1300, 2300),
        ("E", part(&bank::BIQUAD_BANK_E, 0, 7), 1400, 1766),
        ("F 0", part(&bank::BIQUAD_BANK_F, 0, 7), 1367, 1766),
        ("F 36", part(&bank::BIQUAD_BANK_F, 36, 7), 1334, 1766),
        ("G 0", part(&bank::BIQUAD_BANK_G, 0, 7), 1834, 2233),
        ("G 36", part(&bank::BIQUAD_BANK_G, 36, 7), 1834, 2266),
        ("G 72", part(&bank::BIQUAD_BANK_G, 72, 7), 1834, 2300),
        ("G 140", part(&bank::BIQUAD_BANK_G, 140, 6), 1675, 1925),
        ("G 170", part(&bank::BIQUAD_BANK_G, 170, 6), 1634, 1966),
        ("G 200", part(&bank::BIQUAD_BANK_G, 200, 6), 1434, 1766),
        ("G 230", part(&bank::BIQUAD_BANK_G, 230, 1), 2554, 4000),
        ("G 235", part(&bank::BIQUAD_BANK_G, 235, 1), 221, 4000),
        ("G 240", part(&bank::BIQUAD_BANK_G, 240, 4), 148, 4000),
        ("G 260", part(&bank::BIQUAD_BANK_G, 260, 6), 735, 765),
        ("G 290", part(&bank::BIQUAD_BANK_G, 290, 6), 980, 1020),
        ("G 320", part(&bank::BIQUAD_BANK_G, 320, 6), 1117, 1163),
        ("G 350", part(&bank::BIQUAD_BANK_G, 350, 6), 1834, 2166),
        ("G 380", part(&bank::BIQUAD_BANK_G, 380, 6), 1834, 2200),
        ("G 410", part(&bank::BIQUAD_BANK_G, 410, 6), 519, 531),
        ("H 0", part(&bank::BIQUAD_BANK_H, 0, 5), 34, 750),
        ("I 0", part(&bank::BIQUAD_BANK_I, 0, 5), 34, 1250),
        ("I 26", part(&bank::BIQUAD_BANK_I, 26, 5), 1717, 1883),
        ("I 52", part(&bank::BIQUAD_BANK_I, 52, 5), 0, 272),
        ("I 78", part(&bank::BIQUAD_BANK_I, 78, 5), 151, 1565),
        ("J 0", part(&bank::BIQUAD_BANK_J, 0, 4), 34, 500),
        ("J 20", part(&bank::BIQUAD_BANK_J, 20, 4), 0, 780),
        ("J 40", part(&bank::BIQUAD_BANK_J, 40, 4), 1759, 1841),
        ("J 60", part(&bank::BIQUAD_BANK_J, 60, 1), 0, 25),
        ("J 65", part(&bank::BIQUAD_BANK_J, 65, 3), 147, 4000),
        ("K 0", part(&bank::BIQUAD_BANK_K, 0, 2), 201, 3799),
        ("K 10", part(&bank::BIQUAD_BANK_K, 10, 2), 0, 2520),
        ("K 30", part(&bank::BIQUAD_BANK_K, 30, 2), 98, 4000),
        ("K 40", part(&bank::BIQUAD_BANK_K, 40, 2), 0, 679),
        ("1800 Hz", support::BAND_PASS_1800HZ.to_vec(), 1775, 1825),
    ] {
        let found = band(8000, |turns| gain(&filter, turns));
        assert_eq!(found, Some((first, last)), "{name}");
    }
}

#[test]
fn the_incomplete_filters_are_those_that_their_documentation_names() {
    // A band-pass section whose greatest gain is 1 has `b0 = (1 - a2) / 2`, which
    // gives the last value of bank A.
    let mut a = bank::BIQUAD_BANK_A[1..].to_vec();
    a.push(2.0_f32.mul_add(-bank::BIQUAD_BANK_A[51], 1.0));
    assert_eq!(band(8000, |turns| gain(&a, turns)), Some((800, 2800)), "A");

    let f = &bank::BIQUAD_BANK_F;
    assert_eq!([f[35], f[71]], [0.0; 2], "between the filters");
    assert_eq!(f[102..], [-f[104], 0.0, f[104]], "the last section");

    assert_eq!(bank::BIQUAD_BANK_H[25], 0.0, "between the filters");
}

#[test]
fn four_filters_begin_with_the_high_pass() {
    for filter in [
        &bank::BIQUAD_BANK_H[..5],
        &bank::BIQUAD_BANK_H[26..31],
        &bank::BIQUAD_BANK_I[..5],
        &bank::BIQUAD_BANK_J[..5],
    ] {
        assert_eq!(filter, bank::HIGH_PASS_33HZ, "the first section");
    }
}

#[test]
fn the_fir_filters_are_symmetrical_and_pass_the_bands_in_their_documentation() {
    let d = &bank::BIQUAD_BANK_D;
    let whole_d = [&d[50..], &[d[52], d[51], d[50]]].concat();
    let i = &bank::BIQUAD_BANK_I;
    let columns: Vec<f32> = (0..24)
        .flat_map(|column| i[104..176].iter().skip(column).step_by(24).copied())
        .collect();
    let (zeros, faster) = columns.split_at(3);
    assert_eq!(zeros, [0.0; 3], "before the symmetrical filter");
    assert_eq!(
        [i[176], bank::BIQUAD_BANK_G[107]],
        [0.0; 2],
        "between filters"
    );
    for (name, filter, rate, passes) in [
        ("D 50", whole_d.as_slice(), 8000, (1963, 3037)),
        ("G 108", &bank::BIQUAD_BANK_G[108..139], 8000, (0, 2484)),
        ("I 104", faster, 24_000, (0, 3301)),
        ("I 177", &i[177..], 8000, (1463, 3543)),
        ("13", &support::SYMMETRIC_FIR_13TAP[..], 8000, (0, 3281)),
    ] {
        assert!(filter.iter().eq(filter.iter().rev()), "{name}: symmetrical");
        let found = band(rate, |turns| strength(filter.iter().copied(), turns));
        assert_eq!(found, Some(passes), "{name}");
    }
}

#[test]
fn one_filter_removes_1000_hertz() {
    let filter = &bank::BIQUAD_BANK_K[50..];
    let removed: Vec<u16> = (0..=4000)
        .filter(|hertz| gain(filter, f64::from(*hertz) / 8000.0) < 0.5_f64.sqrt())
        .collect();
    assert_eq!(removed, (980..=1021).collect::<Vec<u16>>());
}

#[test]
fn the_header_order_is_a_table_of_24_rows_read_row_by_row() {
    let order: Vec<i16> = (0..24)
        .flat_map(|row| (row..660).step_by(24))
        .skip(1)
        .take(650)
        .collect();
    assert_eq!(HEADER_INTERLEAVER[..], order, "entries 1 to 650");
}

#[test]
fn the_small_tables_follow_their_formulas() {
    for (k, value) in (0_u8..).zip(support::HARMONIC_DECAY) {
        let expected = 0.15_f64.mul_add(f64::from(k), 1.0).recip();
        assert!((f64::from(value) - expected).abs() < 1e-6, "{k}: {value}");
    }
    let [_, series @ .., last] = support::EXPONENTIAL_SERIES;
    let expected = [1.0, LN_2, LN_10].map(|c| [c * c * c / 6.0, c * c / 2.0, c]);
    for (value, expected) in series.into_iter().zip(expected.as_flattened()) {
        assert!(
            (f64::from(value) - expected).abs() < 1e-3,
            "{expected}: {value}"
        );
    }
    assert_eq!(last, 0.0, "entry 10");
    let twice = &support::PATTERN_TWICE;
    assert_eq!(twice[..2], [0.0; 2], "the two zeros");
    assert_eq!(twice[1..7], twice[7..], "a zero and five values, twice");
}

#[test]
fn the_weights_rise_to_entry_51_and_fall() {
    let weights = &support::ENVELOPE_WEIGHTS;
    assert_eq!([weights[0], weights[102]], [0.0; 2], "both ends");
    assert_eq!(weights[51], 1.0, "the greatest");
    let span = |part: &[f32]| {
        let least = part.iter().copied().fold(f32::MAX, f32::min);
        let greatest = part.iter().copied().fold(0.0, f32::max);
        (least, greatest)
    };
    let (low, high) = (span(&weights[1..51]), span(&weights[52..101]));
    assert!(low.0 > 0.87 && low.1 < 1.0, "before entry 51: {low:?}");
    assert!(high.0 > 0.83 && high.1 < 1.0, "behind it: {high:?}");
    assert!((weights[101] - 0.63).abs() < 0.001, "{}", weights[101]);
}

#[test]
fn every_number_is_as_extracted() {
    let decimals: [&[f32]; 19] = [
        &bank::HIGH_PASS_33HZ,
        &bank::BIQUAD_BANK_A,
        &bank::BIQUAD_BANK_B,
        &bank::BIQUAD_BANK_C,
        &bank::BIQUAD_BANK_D,
        &bank::BIQUAD_BANK_E,
        &bank::BIQUAD_BANK_F,
        &bank::BIQUAD_BANK_G,
        &bank::BIQUAD_BANK_H,
        &bank::BIQUAD_BANK_I,
        &bank::BIQUAD_BANK_J,
        &bank::BIQUAD_BANK_K,
        &support::SYMMETRIC_FIR_13TAP,
        &support::BAND_PASS_1800HZ,
        &support::TWO_RISING_GROUPS,
        &support::PATTERN_TWICE,
        &support::HARMONIC_DECAY,
        &support::EXPONENTIAL_SERIES,
        &support::ENVELOPE_WEIGHTS,
    ];
    let integers: [&[i16]; 16] = [
        &HEADER_INTERLEAVER,
        &function::FN_11800000,
        &function::FN_11801E54,
        &function::FN_118039AC,
        &function::FN_11804A90,
        &function::FN_11805B48,
        &function::FN_11808228,
        &function::FN_118092A4,
        &function::FN_118099A8,
        &function::FN_1180B57C,
        &function::FN_1180DA08,
        &function::FN_1180F6C4,
        &function::FN_11810528,
        &function::FN_11814D78,
        &function::FN_11815D10,
        &function::FN_1181B2E0,
    ];
    // FNV-1a of all bytes.
    let sum = |bytes: Vec<u8>| {
        bytes.iter().fold(0xCBF2_9CE4_8422_2325_u64, |sum, byte| {
            (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01B3)
        })
    };
    let decimals = decimals
        .concat()
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let integers = integers
        .concat()
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    assert_eq!(
        sum(decimals),
        0xF5EC_0090_3F5E_6D45,
        "a filter, a weight or a coefficient differs"
    );
    assert_eq!(
        sum(integers),
        0x4FF9_E646_82DC_BD74,
        "an entry of an order or a constant differs"
    );
}
