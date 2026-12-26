// SPDX-FileCopyrightText: 2010 szechyjs (mbelib and DSD)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Puts the bits of a received frame in the order of its four codewords and
//! takes the random sequence out of the second one.
//!
//! The bits of the codewords are sent mixed, so that damaged bits in a row
//! spread over them and the error correction can repair more. [`INTERLEAVE`]
//! puts them back. `ambe_fr` holds each bit in a byte of its own, 0 or 1:
//!
//! | Codeword | Places | Bits | Error correction |
//! |---|---|---|---|
//! | C0 | 0 to 23 | 24 | Golay(23,12), and a parity bit |
//! | C1 | 24 to 46 | 23 | Golay(23,12) |
//! | C2 | 47 to 57 | 11 | none |
//! | C3 | 58 to 71 | 14 | none |
//!
//! C1 is sent combined with a random sequence that follows from the data bits
//! of C0. So C0 has to be corrected before [`demodulate_c1`] takes the sequence
//! out.
//!
//! Sources: the tables `dW` and `dX` in `dstar_const.h` of DSD
//! (<https://github.com/szechyjs/dsd>), and `mbe_demodulateAmbe3600x2400Data()`
//! in `ambe3600x2400.c` of mbelib (<https://github.com/szechyjs/mbelib>), both
//! under the ISC license.

/// Bits in a frame.
pub(crate) const AMBE_FRAME_BITS: usize = 72;

/// Where C0 begins in `ambe_fr`.
const C0_OFFSET: usize = 0;

/// Where C1 begins in `ambe_fr`.
const C1_OFFSET: usize = 24;

/// The place in `ambe_fr` of each bit of a frame, in the order in which they
/// are sent.
///
/// Bit `i` is bit `i % 8` of byte `i / 8`, where bit 0 is the lowest one (dsdcc
/// `dstar.cpp:566`). DSD writes a place as `ambe_fr[dW[i]][dX[i]]`; here the
/// beginning of the codeword `dW[i]` (0, 24, 47 or 58) is added to `dX[i]`.
#[rustfmt::skip]
pub(crate) const INTERLEAVE: [u8; AMBE_FRAME_BITS] = [
    10, 22, 69, 56, 34, 46, 11, 23, 32, 44,  9, 21,
    68, 55, 33, 45, 66, 53, 31, 43,  8, 20, 67, 54,
     6, 18, 65, 52, 30, 42,  7, 19, 28, 40,  5, 17,
    64, 51, 29, 41, 62, 49, 27, 39,  4, 16, 63, 50,
     2, 14, 61, 48, 26, 38,  3, 15, 24, 36,  1, 13,
    60, 47, 25, 37, 58, 70, 57, 35,  0, 12, 59, 71,
];

/// The factor of the generator that [`demodulate_c1`] describes.
const RANDOM_FACTOR: u16 = 173;

/// What the generator adds.
const RANDOM_INCREMENT: u16 = 13849;

/// The generator starts with this many times the data of C0.
const RANDOM_START_FACTOR: u16 = 16;

/// Numbers of the generator for a frame: the first one, and one for each bit of
/// C1.
const RANDOM_NUMBERS: usize = 24;

/// From this number on, the random bit is 1.
const RANDOM_THRESHOLD: u16 = 32768;

/// Writes each bit of a frame to its place in `ambe_fr`.
pub(crate) fn unpack_frame(ambe: &[u8; 9], ambe_fr: &mut [u8; AMBE_FRAME_BITS]) {
    let mut input_bit: usize = 0;
    let mut byte_idx: usize = 0;

    while byte_idx < 9 {
        let byte_val = match ambe.get(byte_idx) {
            Some(&b) => b,
            None => 0,
        };

        let mut bit_pos: u8 = 0;
        loop {
            let bit = (byte_val >> bit_pos) & 1;

            if let Some(&target_idx) = INTERLEAVE.get(input_bit)
                && let Some(slot) = ambe_fr.get_mut(target_idx as usize)
            {
                *slot = bit;
            }

            input_bit += 1;

            if bit_pos == 7 {
                break;
            }
            bit_pos += 1;
        }

        byte_idx += 1;
    }
}

/// Takes the random sequence out of C1, or puts it in: both are the same step.
///
/// The sequence follows from the twelve data bits of C0, places 23 (the
/// highest) to 12, which must be corrected already. The generator starts with
/// 16 times their number and goes on with `x = (173 * x + 13849) mod 65536`.
/// The highest bit of each new number changes one bit of C1, from place 46 of
/// `ambe_fr` down to 24.
pub(crate) fn demodulate_c1(ambe_fr: &mut [u8; AMBE_FRAME_BITS]) {
    let mut seed_bits: u16 = 0;
    let mut i: usize = 23;
    loop {
        seed_bits <<= 1;
        seed_bits |= u16::from(*ambe_fr.get(C0_OFFSET + i).unwrap_or(&0));
        if i == 12 {
            break;
        }
        i -= 1;
    }

    let mut pr = [0u16; RANDOM_NUMBERS];
    if let Some(slot) = pr.get_mut(0) {
        *slot = RANDOM_START_FACTOR.wrapping_mul(seed_bits);
    }

    let mut pi: usize = 1;
    while pi < RANDOM_NUMBERS {
        let prev = *pr.get(pi - 1).unwrap_or(&0);
        if let Some(slot) = pr.get_mut(pi) {
            *slot = RANDOM_FACTOR
                .wrapping_mul(prev)
                .wrapping_add(RANDOM_INCREMENT);
        }
        pi += 1;
    }

    let mut pr_bits = [0u8; RANDOM_NUMBERS];
    let mut bi: usize = 1;
    while bi < RANDOM_NUMBERS {
        if let Some(slot) = pr_bits.get_mut(bi) {
            let val = *pr.get(bi).unwrap_or(&0);
            *slot = u8::from(val >= RANDOM_THRESHOLD);
        }
        bi += 1;
    }

    let mut k: usize = 1;
    let mut j: usize = 22;
    loop {
        let pr_bit = *pr_bits.get(k).unwrap_or(&0);
        if let Some(c1_bit) = ambe_fr.get_mut(C1_OFFSET + j) {
            *c1_bit ^= pr_bit;
        }

        k += 1;

        if j == 0 {
            break;
        }
        j -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which of the 72 sent bits each bit of a codeword is, from its lowest one on.
    /// From one bit to the next it is ten less or six more, and once 63 more.
    const SENT: [&[usize]; 4] = [
        &[
            68, 58, 48, 54, 44, 34, 24, 30, 20, 10, 0, 6, 69, 59, 49, 55, 45, 35, 25, 31, 21, 11,
            1, 7,
        ],
        &[
            56, 62, 52, 42, 32, 38, 28, 18, 8, 14, 4, 67, 57, 63, 53, 43, 33, 39, 29, 19, 9, 15, 5,
        ],
        &[61, 51, 41, 47, 37, 27, 17, 23, 13, 3, 66],
        &[64, 70, 60, 50, 40, 46, 36, 26, 16, 22, 12, 2, 65, 71],
    ];

    #[test]
    fn the_table_has_each_bit_of_the_codewords() {
        let places = INTERLEAVE.map(usize::from);
        for (place, &sent) in SENT.into_iter().flatten().enumerate() {
            assert_eq!(places.get(sent), Some(&place), "sent bit {sent}");
        }
    }

    #[test]
    fn a_bit_goes_to_its_place_and_to_no_other() {
        for (bit, &place) in INTERLEAVE.iter().enumerate() {
            let ambe = std::array::from_fn(|byte| u8::from(byte == bit / 8) << (bit % 8));
            let mut ambe_fr = [0; AMBE_FRAME_BITS];
            unpack_frame(&ambe, &mut ambe_fr);
            let expected = std::array::from_fn(|index| u8::from(index == usize::from(place)));
            assert_eq!(ambe_fr, expected, "bit {bit}");
        }

        let mut ambe_fr = [0; AMBE_FRAME_BITS];
        unpack_frame(&[0xFF; 9], &mut ambe_fr);
        assert_eq!(ambe_fr, [1; AMBE_FRAME_BITS], "all bits together");
    }

    /// The first bit of each sequence is the highest one here.
    #[test]
    fn the_sequence_follows_from_the_data_of_c0() {
        for (data, sequence) in [
            (0x000, 0b010_0001_0110_0110_0010_0011),
            (0x001, 0b000_1100_1110_1011_0111_1111),
            (0xABC, 0b001_1010_0110_0011_0110_0001),
            (0xFFF, 0b000_0101_1001_1111_1000_0100),
        ] {
            let mut ambe_fr: [u8; AMBE_FRAME_BITS] = std::array::from_fn(|place| match place {
                12..24 => u8::from(data >> (place - 12) & 1 == 1),
                _ => 0,
            });
            let before = ambe_fr;
            demodulate_c1(&mut ambe_fr);
            let expected: [u8; AMBE_FRAME_BITS] = std::array::from_fn(|place| match place {
                24..47 => u8::from(sequence >> (place - 24) & 1 == 1),
                _ => before.get(place).copied().unwrap_or(0),
            });
            assert_eq!(ambe_fr, expected, "data {data:#05X}");

            demodulate_c1(&mut ambe_fr);
            assert_eq!(ambe_fr, before, "twice, data {data:#05X}");
        }
    }
}
