// SPDX-FileCopyrightText: 2010 szechyjs (mbelib)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The data bits of a frame and the nine parameters in them.

use crate::ecc::{AMBE_DATA_BITS, ecc_c0, ecc_data};
use crate::unpack::{AMBE_FRAME_BITS, demodulate_c1, unpack_frame};

/// Data bits that carry each parameter, `b0` to `b8`, the highest bit first.
///
/// Bit 24 carries nothing. The lowest bit of `b8` is always zero and is not
/// sent. The positions are those of `mbelib/ambe3600x2400.c`, lines 167-174
/// (`b0`), 298-302 (`b1`), 325-331 (`b2`), 345-353 (`b3`), 360-366 (`b4`) and
/// 414-440 (`b5` to `b8`).
const PARAMETER_BITS: [&[usize]; 9] = [
    &[0, 1, 2, 3, 4, 5, 48],
    &[38, 39, 40, 41],
    &[6, 7, 8, 9, 42, 43],
    &[10, 11, 12, 13, 14, 15, 16, 44, 45],
    &[17, 18, 19, 20, 21, 46, 47],
    &[22, 23, 25, 26],
    &[27, 28, 29, 30],
    &[31, 32, 33, 34],
    &[35, 36, 37],
];

/// A received frame after its error correction.
pub(crate) struct CorrectedFrame {
    /// The data bits, each zero or one.
    pub(crate) data: [u8; AMBE_DATA_BITS],
    /// Bits corrected in the first codeword.
    pub(crate) c0_errors: u32,
    /// Bits corrected in both protected codewords.
    pub(crate) total_errors: u32,
}

impl CorrectedFrame {
    /// Corrects the nine bytes of a frame.
    pub(crate) fn read(ambe: &[u8; 9]) -> Self {
        let mut codewords = [0; AMBE_FRAME_BITS];
        unpack_frame(ambe, &mut codewords);
        // The corrected first codeword is the key of the second one.
        let c0_errors = ecc_c0(&mut codewords);
        demodulate_c1(&mut codewords);
        let mut data = [0; AMBE_DATA_BITS];
        let c1_errors = ecc_data(&codewords, &mut data);
        Self {
            data,
            c0_errors,
            total_errors: c0_errors + c1_errors,
        }
    }
}

/// Reads the number that has its bits at `positions`, the highest bit first.
pub(crate) fn number(data: &[u8; AMBE_DATA_BITS], positions: &[usize]) -> usize {
    positions.iter().fold(0, |number, &position| {
        2 * number + usize::from(data.get(position).copied().unwrap_or(0))
    })
}

/// Reads the parameters `b0` to `b8`.
pub(crate) fn parameters(data: &[u8; AMBE_DATA_BITS]) -> [usize; 9] {
    let mut parameters = PARAMETER_BITS.map(|positions| number(data, positions));
    parameters[8] *= 2;
    parameters
}

/// The data bits of a frame with the parameters `b0` to `b8`.
#[cfg(feature = "encoder")]
pub(crate) fn data_bits(mut parameters: [usize; 9]) -> [u8; AMBE_DATA_BITS] {
    parameters[8] /= 2;
    let mut data = [0; AMBE_DATA_BITS];
    for (positions, mut rest) in PARAMETER_BITS.into_iter().zip(parameters) {
        for &position in positions.iter().rev() {
            if let Some(bit) = data.get_mut(position) {
                *bit = u8::from(rest % 2 == 1);
            }
            rest /= 2;
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parameter and weight of every data bit. Bit 24 has none.
    #[rustfmt::skip]
    const WEIGHTS: [(usize, usize); AMBE_DATA_BITS] = [
        (0, 64), (0, 32), (0, 16), (0, 8), (0, 4), (0, 2),
        (2, 32), (2, 16), (2, 8), (2, 4),
        (3, 256), (3, 128), (3, 64), (3, 32), (3, 16), (3, 8), (3, 4),
        (4, 64), (4, 32), (4, 16), (4, 8), (4, 4),
        (5, 8), (5, 4), (5, 0), (5, 2), (5, 1),
        (6, 8), (6, 4), (6, 2), (6, 1),
        (7, 8), (7, 4), (7, 2), (7, 1),
        (8, 8), (8, 4), (8, 2),
        (1, 8), (1, 4), (1, 2), (1, 1),
        (2, 2), (2, 1), (3, 2), (3, 1), (4, 2), (4, 1), (0, 1),
    ];

    #[test]
    fn every_data_bit_has_its_weight_in_one_parameter() {
        for (position, (parameter, weight)) in WEIGHTS.into_iter().enumerate() {
            let data = std::array::from_fn(|bit| u8::from(bit == position));
            let expected: [usize; 9] =
                std::array::from_fn(|index| if index == parameter { weight } else { 0 });
            assert_eq!(parameters(&data), expected, "data bit {position}");
        }
    }

    #[cfg(feature = "encoder")]
    #[test]
    fn parameters_come_back_from_their_data_bits() {
        let largest = [127, 15, 63, 511, 127, 15, 15, 15, 14];
        for pattern in [
            0,
            0b1_1111_1111,
            0b1_0101_0101,
            0b0_1010_1010,
            0b1_0110_1001,
        ] {
            let written = largest.map(|largest| pattern & largest);
            let data = data_bits(written);
            assert_eq!(parameters(&data), written, "pattern {pattern:09b}");
            assert_eq!(data[24], 0, "unused bit, pattern {pattern:09b}");
        }
    }
}
