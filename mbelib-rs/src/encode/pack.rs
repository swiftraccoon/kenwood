// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The last step of the encoder: puts the bits of a frame into the order in
//! which they are sent. [`crate::unpack`] does the reverse.

use super::stage::CodewordBits;
use crate::encode::interleave::INVERSE;
use crate::unpack::{AMBE_FRAME_BITS, demodulate_c1};

/// Puts the 72 bits of a frame into the order in which they are sent.
///
/// `bits` already has the error correction of C0 and C1; it is not checked. C1
/// must not be scrambled yet, which this function does. Bit 0 of the first byte
/// is sent first.
///
/// ```
/// use mbelib_rs::decode_trace;
/// use mbelib_rs::stages::{CodewordBits, pack_frame};
///
/// let frame = pack_frame(&CodewordBits::new([0; 72])?);
/// assert_eq!(decode_trace(&frame).data_bits(), [0; 49]);
/// # Ok::<(), mbelib_rs::stages::StageError>(())
/// ```
#[must_use]
pub fn pack_frame(bits: &CodewordBits) -> [u8; 9] {
    pack_kernel(bits.bits())
}

pub(crate) fn pack_kernel(ambe_fr: &[u8; AMBE_FRAME_BITS]) -> [u8; 9] {
    // Scrambling C1 and undoing it are the same XOR.
    let mut working = *ambe_fr;
    demodulate_c1(&mut working);

    // The first bit that is sent is bit 0 of byte 0 (dsdcc, `dstar.cpp:566`).
    let mut out = [0u8; 9];
    for (&bit_val, &input_bit_u8) in working.iter().zip(INVERSE.iter()) {
        if bit_val == 0 {
            continue;
        }
        let input_bit = input_bit_u8 as usize;
        let byte_idx = input_bit / 8;
        let bit_pos = input_bit % 8;
        if let Some(b) = out.get_mut(byte_idx) {
            *b |= 1 << bit_pos;
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::{AMBE_FRAME_BITS, pack_kernel as pack_frame};
    use crate::unpack::{demodulate_c1, unpack_frame};
    use proptest::prelude::*;

    #[test]
    fn zero_frame_round_trips() {
        let wire = [0u8; 9];
        let mut fr = [0u8; AMBE_FRAME_BITS];
        unpack_frame(&wire, &mut fr);
        demodulate_c1(&mut fr);
        let wire_rt = pack_frame(&fr);
        assert_eq!(wire, wire_rt);
    }

    #[test]
    fn all_ones_frame_round_trips() {
        let wire = [0xFFu8; 9];
        let mut fr = [0u8; AMBE_FRAME_BITS];
        unpack_frame(&wire, &mut fr);
        demodulate_c1(&mut fr);
        let wire_rt = pack_frame(&fr);
        assert_eq!(wire, wire_rt);
    }

    proptest! {
        #[test]
        fn wire_frame_round_trip(wire in prop::array::uniform9(0u8..=255)) {
            let mut fr = [0u8; AMBE_FRAME_BITS];
            unpack_frame(&wire, &mut fr);
            demodulate_c1(&mut fr);
            let wire_rt = pack_frame(&fr);
            prop_assert_eq!(wire, wire_rt);
        }
    }
}
