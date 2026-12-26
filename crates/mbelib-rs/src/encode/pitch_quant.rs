// SPDX-FileCopyrightText: 2016 Max H. Parke (OP25 ambe_encoder/b0_lookup)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! Chooses the pitch index `b0` as OP25 does (`ambe_encoder.cc:158-192`).
//!
//! [`B0_LOOKUP`] has an index for every pitch period. Its number of harmonics
//! can differ from the number for which the amplitudes were computed, so the
//! search moves on through the table until the two agree.
//!
//! The table does not fit [`crate::tables::W0_TABLE`], from which a decoder
//! reads the pitch: it is made for steps of 1.54 %, and these are 1.49 %. So
//! the pitch in the table is too high, by 0.5 % for the highest voices and by 6
//! % for the lowest. With the search it is between 3 % too low and 8 % too
//! high. The nearest entry of [`crate::tables::W0_TABLE`] would be right to 1 %
//! down to 68 Hz, but its number of harmonics is often not that of the
//! amplitudes.

/// `b0_lookup[]` of OP25 (`ambe_encoder.cc:41-146`): the pitch index, from 0 to
/// 119, for each pitch period. Entry `n` stands for periods from
/// `(n + 159) / 8` to `(n + 160) / 8` samples.
#[rustfmt::skip]
pub(crate) const B0_LOOKUP: [u8; 827] = [
      0,   0,   0,   1,   1,   2,   2,   2,   3,   3,   4,   4,   4,   5,   5,   5,
      6,   6,   7,   7,   7,   8,   8,   8,   9,   9,   9,  10,  10,  11,  11,  11,
     12,  12,  12,  13,  13,  13,  14,  14,  14,  15,  15,  15,  16,  16,  16,  17,
     17,  17,  17,  18,  18,  18,  19,  19,  19,  20,  20,  20,  21,  21,  21,  21,
     22,  22,  22,  23,  23,  23,  24,  24,  24,  24,  25,  25,  25,  25,  26,  26,
     26,  27,  27,  27,  27,  28,  28,  28,  29,  29,  29,  29,  30,  30,  30,  30,
     31,  31,  31,  31,  31,  32,  32,  32,  32,  33,  33,  33,  33,  34,  34,  34,
     34,  35,  35,  35,  35,  36,  36,  36,  36,  37,  37,  37,  37,  38,  38,  38,
     38,  38,  39,  39,  39,  39,  40,  40,  40,  40,  40,  41,  41,  41,  41,  42,
     42,  42,  42,  42,  43,  43,  43,  43,  43,  44,  44,  44,  44,  45,  45,  45,
     45,  45,  46,  46,  46,  46,  46,  47,  47,  47,  47,  47,  48,  48,  48,  48,
     48,  49,  49,  49,  49,  49,  49,  50,  50,  50,  50,  50,  51,  51,  51,  51,
     51,  52,  52,  52,  52,  52,  52,  53,  53,  53,  53,  53,  54,  54,  54,  54,
     54,  54,  55,  55,  55,  55,  55,  56,  56,  56,  56,  56,  56,  57,  57,  57,
     57,  57,  57,  58,  58,  58,  58,  58,  58,  59,  59,  59,  59,  59,  59,  60,
     60,  60,  60,  60,  60,  61,  61,  61,  61,  61,  61,  62,  62,  62,  62,  62,
     62,  63,  63,  63,  63,  63,  63,  63,  64,  64,  64,  64,  64,  64,  65,  65,
     65,  65,  65,  65,  65,  66,  66,  66,  66,  66,  66,  67,  67,  67,  67,  67,
     67,  67,  68,  68,  68,  68,  68,  68,  68,  69,  69,  69,  69,  69,  69,  69,
     70,  70,  70,  70,  70,  70,  70,  71,  71,  71,  71,  71,  71,  71,  72,  72,
     72,  72,  72,  72,  72,  73,  73,  73,  73,  73,  73,  73,  73,  74,  74,  74,
     74,  74,  74,  74,  75,  75,  75,  75,  75,  75,  75,  75,  76,  76,  76,  76,
     76,  76,  76,  76,  77,  77,  77,  77,  77,  77,  77,  77,  77,  78,  78,  78,
     78,  78,  78,  78,  78,  79,  79,  79,  79,  79,  79,  79,  79,  80,  80,  80,
     80,  80,  80,  80,  80,  81,  81,  81,  81,  81,  81,  81,  81,  81,  82,  82,
     82,  82,  82,  82,  82,  82,  83,  83,  83,  83,  83,  83,  83,  83,  83,  84,
     84,  84,  84,  84,  84,  84,  84,  84,  85,  85,  85,  85,  85,  85,  85,  85,
     85,  86,  86,  86,  86,  86,  86,  86,  86,  86,  87,  87,  87,  87,  87,  87,
     87,  87,  87,  88,  88,  88,  88,  88,  88,  88,  88,  88,  89,  89,  89,  89,
     89,  89,  89,  89,  89,  89,  90,  90,  90,  90,  90,  90,  90,  90,  90,  90,
     91,  91,  91,  91,  91,  91,  91,  91,  91,  92,  92,  92,  92,  92,  92,  92,
     92,  92,  92,  93,  93,  93,  93,  93,  93,  93,  93,  93,  93,  94,  94,  94,
     94,  94,  94,  94,  94,  94,  94,  94,  95,  95,  95,  95,  95,  95,  95,  95,
     95,  95,  96,  96,  96,  96,  96,  96,  96,  96,  96,  96,  96,  97,  97,  97,
     97,  97,  97,  97,  97,  97,  97,  98,  98,  98,  98,  98,  98,  98,  98,  98,
     98,  98,  99,  99,  99,  99,  99,  99,  99,  99,  99,  99,  99,  99, 100, 100,
    100, 100, 100, 100, 100, 100, 100, 100, 100, 101, 101, 101, 101, 101, 101, 101,
    101, 101, 101, 101, 102, 102, 102, 102, 102, 102, 102, 102, 102, 102, 102, 102,
    103, 103, 103, 103, 103, 103, 103, 103, 103, 103, 103, 103, 104, 104, 104, 104,
    104, 104, 104, 104, 104, 104, 104, 104, 105, 105, 105, 105, 105, 105, 105, 105,
    105, 105, 105, 105, 106, 106, 106, 106, 106, 106, 106, 106, 106, 106, 106, 106,
    107, 107, 107, 107, 107, 107, 107, 107, 107, 107, 107, 107, 107, 108, 108, 108,
    108, 108, 108, 108, 108, 108, 108, 108, 108, 109, 109, 109, 109, 109, 109, 109,
    109, 109, 109, 109, 109, 109, 110, 110, 110, 110, 110, 110, 110, 110, 110, 110,
    110, 110, 110, 111, 111, 111, 111, 111, 111, 111, 111, 111, 111, 111, 111, 111,
    112, 112, 112, 112, 112, 112, 112, 112, 112, 112, 112, 112, 112, 112, 113, 113,
    113, 113, 113, 113, 113, 113, 113, 113, 113, 113, 113, 113, 114, 114, 114, 114,
    114, 114, 114, 114, 114, 114, 114, 114, 114, 115, 115, 115, 115, 115, 115, 115,
    115, 115, 115, 115, 115, 115, 115, 116, 116, 116, 116, 116, 116, 116, 116, 116,
    116, 116, 116, 116, 116, 116, 117, 117, 117, 117, 117, 117, 117, 117, 117, 117,
    117, 117, 117, 117, 118, 118, 118, 118, 118, 118, 118, 118, 118, 118, 118, 118,
    118, 118, 118, 119, 119, 119, 119, 119, 119, 119, 119,
];

/// Returns the pitch index for a period in steps of 1/256 sample and a number
/// of harmonics.
///
/// `ltable` is [`crate::tables::L_TABLE`], the number of harmonics by index. It
/// has every number from 9 to 56; any other number gives the first or the last
/// index of [`B0_LOOKUP`].
#[must_use]
pub(crate) fn pitch_index(ref_pitch_q8_8: u32, target_l: usize, ltable: &[f32]) -> u8 {
    // `B0_LOOKUP.len()` as a signed number.
    const LOOKUP_LEN: i32 = 827;
    const LOOKUP_MAX: i32 = LOOKUP_LEN - 1;
    debug_assert_eq!(
        B0_LOOKUP.len(),
        LOOKUP_LEN as usize,
        "LOOKUP_LEN is the length of B0_LOOKUP"
    );
    #[expect(
        clippy::cast_possible_wrap,
        reason = "a period is below 256 samples, so this is at most 2047"
    )]
    let initial = (ref_pitch_q8_8 >> 5) as i32 - 159;
    let mut b0_i: i32 = initial.clamp(0, LOOKUP_MAX);

    // At an end of the table OP25 gives up and sends no frame; here the index at
    // the end is taken.
    #[expect(
        clippy::cast_sign_loss,
        clippy::indexing_slicing,
        reason = "the line above limits the entry to the table"
    )]
    let mut b0 = B0_LOOKUP[b0_i as usize];
    let current_l = |b0: u8| -> usize {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the entries of L_TABLE are whole numbers from 9 to 56"
        )]
        let l = ltable.get(b0 as usize).copied().unwrap_or(0.0) as usize;
        l
    };

    // No search is longer than the table.
    for _ in 0..B0_LOOKUP.len() {
        let l = current_l(b0);
        if l == target_l {
            break;
        }
        if l < target_l {
            b0_i += 1;
        } else {
            b0_i -= 1;
        }
        if b0_i < 0 {
            b0_i = 0;
            #[expect(
                clippy::cast_sign_loss,
                clippy::indexing_slicing,
                reason = "the first entry"
            )]
            {
                b0 = B0_LOOKUP[b0_i as usize];
            }
            break;
        }
        if b0_i >= LOOKUP_LEN {
            b0_i = LOOKUP_MAX;
            #[expect(
                clippy::cast_sign_loss,
                clippy::indexing_slicing,
                reason = "the last entry"
            )]
            {
                b0 = B0_LOOKUP[b0_i as usize];
            }
            break;
        }
        #[expect(
            clippy::cast_sign_loss,
            clippy::indexing_slicing,
            reason = "both ends of the table are handled above"
        )]
        {
            b0 = B0_LOOKUP[b0_i as usize];
        }
    }
    b0
}

#[cfg(test)]
mod tests {
    use super::{B0_LOOKUP, pitch_index};
    use crate::tables::L_TABLE;

    #[test]
    fn table_size_matches_op25() {
        assert_eq!(B0_LOOKUP.len(), 827);
    }

    #[test]
    fn table_is_monotonic_non_decreasing() {
        // A longer period never has a lower index.
        for w in B0_LOOKUP.windows(2) {
            let [prev, next] = w else {
                continue;
            };
            assert!(prev <= next, "non-monotonic entry: {w:?}");
        }
    }

    #[test]
    fn table_covers_full_b0_range() {
        assert_eq!(B0_LOOKUP.first(), Some(&0));
        assert_eq!(B0_LOOKUP.last(), Some(&119));
    }

    /// The number of harmonics of a pitch index.
    fn l_of(b0: u8) -> usize {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the entries of L_TABLE are whole numbers from 9 to 56"
        )]
        let v = L_TABLE.get(b0 as usize).copied().unwrap_or(0.0) as usize;
        v
    }

    #[test]
    fn no_walk_needed_when_initial_b0_matches_target_l() -> Result<(), Box<dyn std::error::Error>> {
        // A period of 24 samples: entry 33, which is the index 12.
        let ref_pitch_q8_8 = 0x1800_u32;
        let b0_i = (ref_pitch_q8_8 >> 5) as usize - 159;
        let start_b0 = *B0_LOOKUP.get(b0_i).ok_or("b0_i out of table range")?;
        let start_l = l_of(start_b0);
        let chosen = pitch_index(ref_pitch_q8_8, start_l, &L_TABLE);
        assert_eq!(
            chosen, start_b0,
            "walk should be a no-op when L already matches"
        );
        Ok(())
    }

    #[test]
    fn walk_increments_when_target_l_is_larger() -> Result<(), Box<dyn std::error::Error>> {
        let ref_pitch_q8_8 = 0x1800_u32;
        let b0_i = (ref_pitch_q8_8 >> 5) as usize - 159;
        let start_b0 = *B0_LOOKUP.get(b0_i).ok_or("b0_i out of table range")?;
        let start_l = l_of(start_b0);
        let chosen = pitch_index(ref_pitch_q8_8, start_l + 1, &L_TABLE);
        assert!(
            chosen > start_b0,
            "walk-up should produce larger b0; start={start_b0}, chosen={chosen}"
        );
        Ok(())
    }
}
