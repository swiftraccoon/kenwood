// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! [`INVERSE`], which the compiler builds from the table
//! [`crate::unpack::INTERLEAVE`].

use crate::unpack::{AMBE_FRAME_BITS, INTERLEAVE};

/// Reverses [`INTERLEAVE`]. It must have each number from 0 to 71 once, or the
/// crate does not compile.
#[expect(
    clippy::indexing_slicing,
    reason = "only the compiler runs this, and a wrong index is an error of the build"
)]
const fn build_inverse() -> [u8; AMBE_FRAME_BITS] {
    let mut inverse = [u8::MAX; AMBE_FRAME_BITS];

    let mut input_bit = 0;
    while input_bit < AMBE_FRAME_BITS {
        let target = INTERLEAVE[input_bit] as usize;
        assert!(
            inverse[target] == u8::MAX,
            "INTERLEAVE has a collision: two input bits map to the same ambe_fr slot",
        );
        #[expect(clippy::cast_possible_truncation, reason = "a number below 72")]
        {
            inverse[target] = input_bit as u8;
        }
        input_bit += 1;
    }

    let mut check = 0;
    while check < AMBE_FRAME_BITS {
        assert!(
            inverse[check] != u8::MAX,
            "INTERLEAVE has a gap: some ambe_fr slot has no source input bit",
        );
        check += 1;
    }

    inverse
}

/// For each bit of the codewords, its place among the bits that are sent.
pub(crate) const INVERSE: [u8; AMBE_FRAME_BITS] = build_inverse();

#[cfg(test)]
mod tests {
    use super::{AMBE_FRAME_BITS, INTERLEAVE, INVERSE};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn inverse_undoes_the_interleaving() -> TestResult {
        for (input_bit, &target_u8) in INTERLEAVE.iter().enumerate() {
            let target = target_u8 as usize;
            let expected = u8::try_from(input_bit)?;
            assert_eq!(
                INVERSE.get(target),
                Some(&expected),
                "inverse mismatch at ambe_fr index {target} (input bit {input_bit})",
            );
        }
        Ok(())
    }

    #[test]
    fn inverse_is_a_permutation() -> TestResult {
        let mut seen = [false; AMBE_FRAME_BITS];
        for &input_bit in &INVERSE {
            let i = input_bit as usize;
            let slot = seen
                .get_mut(i)
                .ok_or_else(|| format!("inverse contains out-of-range value {i}"))?;
            assert!(!*slot, "inverse maps two ambe_fr slots to input bit {i}");
            *slot = true;
        }
        assert!(seen.iter().all(|&b| b), "inverse missed some input bit");
        Ok(())
    }
}
