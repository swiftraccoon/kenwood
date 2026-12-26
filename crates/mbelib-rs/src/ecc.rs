// SPDX-FileCopyrightText: 2010 szechyjs (mbelib)
// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The Golay error correction of a frame, and the data bits of its four
//! codewords.
//!
//! C0 and C1 are protected by Golay(23,12), which corrects up to three wrong
//! bits of 23. C0 has a parity bit more, which is not checked. C2 and C3 have
//! only data. The places of the codewords in `ambe_fr` stand in
//! [`crate::unpack`].
//!
//! Ported from `ecc.c` and `ambe3600x2400.c` of mbelib
//! (<https://github.com/szechyjs/mbelib>), ISC license.

use crate::tables;
use crate::unpack::AMBE_FRAME_BITS;

/// Data bits in a frame: twelve each in C0 and C1, eleven in C2, fourteen in
/// C3.
pub(crate) const AMBE_DATA_BITS: usize = 49;

/// Where C0 begins in `ambe_fr`.
const C0_OFFSET: usize = 0;
/// Bits of C0: the parity bit and 23 of the Golay code.
const C0_LEN: usize = 24;

/// Where C1 begins in `ambe_fr`.
const C1_OFFSET: usize = C0_OFFSET + C0_LEN; // 24
/// Bits of C1.
const C1_LEN: usize = 23;

/// Where C2 begins in `ambe_fr`.
const C2_OFFSET: usize = C1_OFFSET + C1_LEN; // 47
/// Bits of C2.
const C2_LEN: usize = 11;

/// Where C3 begins in `ambe_fr`.
const C3_OFFSET: usize = C2_OFFSET + C2_LEN; // 58
/// Bits of C3.
const C3_LEN: usize = 14;

/// Corrects the data bits of a Golay(23,12) codeword and counts the wrong ones.
///
/// A codeword has its lowest bit first: eleven check bits at 0 to 10, then
/// twelve data bits at 11 to 22. The check bits come back as they are, and a
/// wrong one is not counted.
fn golay_decode(in_bits: &[u8; 23]) -> ([u8; 23], u32) {
    let mut block: i64 = 0;
    let mut i: usize = 22;
    loop {
        block <<= 1;
        block += i64::from(*in_bits.get(i).unwrap_or(&0));
        if i == 0 {
            break;
        }
        i -= 1;
    }

    // The check bits that belong to the received data bits.
    let mut mask: i64 = 0x0040_0000; // bit 22
    let mut ecc_expected: i32 = 0;
    let mut gi: usize = 0;
    while gi < 12 {
        if (block & mask) != 0 {
            ecc_expected ^= *tables::GOLAY_GENERATOR.get(gi).unwrap_or(&0);
        }
        mask >>= 1;
        gi += 1;
    }

    let ecc_bits = (block & 0x7FF) as i32;
    let syndrome = ecc_expected ^ ecc_bits;

    #[expect(clippy::cast_sign_loss, reason = "a number of eleven bits")]
    let correction = *tables::GOLAY_MATRIX.get(syndrome as usize).unwrap_or(&0);

    #[expect(clippy::cast_possible_truncation, reason = "a number of twelve bits")]
    let databits_raw = (block >> 11) as i32;
    let databits = databits_raw ^ correction;

    let mut out_bits = [0u8; 23];
    let mut unpack = databits;
    let mut oi: usize = 22;
    loop {
        if oi < 11 {
            break;
        }
        if let Some(slot) = out_bits.get_mut(oi) {
            #[expect(clippy::cast_sign_loss, reason = "0 or 1")]
            {
                *slot = ((unpack & 2048) >> 11) as u8;
            }
        }
        unpack <<= 1;
        if oi == 11 {
            break;
        }
        oi -= 1;
    }

    let mut pi: usize = 0;
    while pi <= 10 {
        if let Some(slot) = out_bits.get_mut(pi) {
            *slot = *in_bits.get(pi).unwrap_or(&0);
        }
        pi += 1;
    }

    let mut errs: u32 = 0;
    let mut ci: usize = 22;
    loop {
        if ci < 11 {
            break;
        }
        let out_val = *out_bits.get(ci).unwrap_or(&0);
        let in_val = *in_bits.get(ci).unwrap_or(&0);
        if out_val != in_val {
            errs += 1;
        }
        if ci == 11 {
            break;
        }
        ci -= 1;
    }

    (out_bits, errs)
}

/// Corrects C0 in place and counts the wrong data bits, 0 to 3.
pub(crate) fn ecc_c0(ambe_fr: &mut [u8; AMBE_FRAME_BITS]) -> u32 {
    let mut golay_in = [0u8; 23];
    let mut j: usize = 0;
    while j < 23 {
        if let Some(val) = ambe_fr.get(C0_OFFSET + j + 1)
            && let Some(slot) = golay_in.get_mut(j)
        {
            *slot = *val;
        }
        j += 1;
    }

    let (golay_out, errs) = golay_decode(&golay_in);

    let mut j2: usize = 0;
    while j2 < 23 {
        if let Some(val) = golay_out.get(j2)
            && let Some(slot) = ambe_fr.get_mut(C0_OFFSET + j2 + 1)
        {
            *slot = *val;
        }
        j2 += 1;
    }

    errs
}

/// Corrects C1 and collects the data bits of all four codewords, each from its
/// highest bit down. Returns how many data bits of C1 were wrong, 0 to 3.
///
/// C0 must be corrected already, and the random sequence taken out of C1.
///
/// | `ambe_d` | Codeword | Places in it |
/// |---|---|---|
/// | 0 to 11 | C0 | 23 to 12 |
/// | 12 to 23 | C1 | 22 to 11 |
/// | 24 to 34 | C2 | 10 to 0 |
/// | 35 to 48 | C3 | 13 to 0 |
pub(crate) fn ecc_data(ambe_fr: &[u8; AMBE_FRAME_BITS], ambe_d: &mut [u8; AMBE_DATA_BITS]) -> u32 {
    let mut d_idx: usize = 0;

    // C0
    let mut j: usize = C0_LEN - 1; // 23
    loop {
        if j <= 11 {
            break;
        }
        if let Some(slot) = ambe_d.get_mut(d_idx) {
            *slot = *ambe_fr.get(C0_OFFSET + j).unwrap_or(&0);
        }
        d_idx += 1;
        j -= 1;
    }

    // C1
    let mut golay_in = [0u8; 23];
    let mut gi: usize = 0;
    while gi < C1_LEN {
        if let Some(slot) = golay_in.get_mut(gi) {
            *slot = *ambe_fr.get(C1_OFFSET + gi).unwrap_or(&0);
        }
        gi += 1;
    }

    let (golay_out, errs) = golay_decode(&golay_in);

    let mut cj: usize = 22;
    loop {
        if cj <= 10 {
            break;
        }
        if let Some(slot) = ambe_d.get_mut(d_idx) {
            *slot = *golay_out.get(cj).unwrap_or(&0);
        }
        d_idx += 1;
        cj -= 1;
    }

    // C2
    let mut c2j: usize = C2_LEN;
    loop {
        if c2j == 0 {
            break;
        }
        c2j -= 1;
        if let Some(slot) = ambe_d.get_mut(d_idx) {
            *slot = *ambe_fr.get(C2_OFFSET + c2j).unwrap_or(&0);
        }
        d_idx += 1;
    }

    // C3
    let mut c3j: usize = C3_LEN;
    loop {
        if c3j == 0 {
            break;
        }
        c3j -= 1;
        if let Some(slot) = ambe_d.get_mut(d_idx) {
            *slot = *ambe_fr.get(C3_OFFSET + c3j).unwrap_or(&0);
        }
        d_idx += 1;
    }

    errs
}

/// Makes the codeword of twelve data bits, the highest one first. The codeword
/// has the layout that [`golay_decode`] reads.
#[cfg(feature = "encoder")]
pub(crate) fn golay_encode(data_bits: &[u8; 12]) -> [u8; 23] {
    let mut parity: i32 = 0;
    let mut i: usize = 0;
    while i < 12 {
        if let Some(&b) = data_bits.get(i)
            && b != 0
            && let Some(&row) = tables::GOLAY_GENERATOR.get(i)
        {
            parity ^= row;
        }
        i += 1;
    }

    let mut out = [0u8; 23];
    let mut pi: usize = 0;
    while pi < 11 {
        #[expect(clippy::cast_sign_loss, reason = "0 or 1")]
        if let Some(slot) = out.get_mut(pi) {
            *slot = ((parity >> pi) & 1) as u8;
        }
        pi += 1;
    }
    let mut di: usize = 0;
    while di < 12 {
        let src = *data_bits.get(di).unwrap_or(&0);
        if let Some(slot) = out.get_mut(22 - di) {
            *slot = src;
        }
        di += 1;
    }
    out
}

/// Makes the four codewords of a frame from its data bits, the opposite of
/// [`ecc_data`].
///
/// `crate::encode::pack_frame` adds the random sequence to C1 and makes the
/// nine bytes.
#[cfg(feature = "encoder")]
pub(crate) fn ecc_encode(ambe_d: &[u8; AMBE_DATA_BITS], ambe_fr: &mut [u8; AMBE_FRAME_BITS]) {
    *ambe_fr = [0u8; AMBE_FRAME_BITS];

    // C0
    let mut c0_data = [0u8; 12];
    c0_data.copy_from_slice(ambe_d.get(0..12).unwrap_or(&[0u8; 12][..]));
    let c0_codeword = golay_encode(&c0_data);
    let mut i: usize = 0;
    while i < 23 {
        if let Some(slot) = ambe_fr.get_mut(C0_OFFSET + 1 + i) {
            *slot = *c0_codeword.get(i).unwrap_or(&0);
        }
        i += 1;
    }
    // The parity bit. mbelib does not check it; a decoder chip may.
    let mut outer: u8 = 0;
    for &b in &c0_codeword {
        outer ^= b;
    }
    if let Some(slot) = ambe_fr.get_mut(C0_OFFSET) {
        *slot = outer;
    }

    // C1
    let mut c1_data = [0u8; 12];
    c1_data.copy_from_slice(ambe_d.get(12..24).unwrap_or(&[0u8; 12][..]));
    let c1_codeword = golay_encode(&c1_data);
    let mut ci: usize = 0;
    while ci < 23 {
        if let Some(slot) = ambe_fr.get_mut(C1_OFFSET + ci) {
            *slot = *c1_codeword.get(ci).unwrap_or(&0);
        }
        ci += 1;
    }

    // C2
    let mut c2i: usize = 0;
    while c2i < C2_LEN {
        let src = *ambe_d.get(24 + c2i).unwrap_or(&0);
        if let Some(slot) = ambe_fr.get_mut(C2_OFFSET + (C2_LEN - 1 - c2i)) {
            *slot = src;
        }
        c2i += 1;
    }

    // C3
    let mut c3i: usize = 0;
    while c3i < C3_LEN {
        let src = *ambe_d.get(35 + c3i).unwrap_or(&0);
        if let Some(slot) = ambe_fr.get_mut(C3_OFFSET + (C3_LEN - 1 - c3i)) {
            *slot = src;
        }
        c3i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The codeword of twelve data bits.
    fn codeword(data: i32) -> [u8; 23] {
        let check = tables::GOLAY_GENERATOR
            .iter()
            .enumerate()
            .filter(|(row, _)| data >> (11 - row) & 1 == 1)
            .fold(0, |check, (_, row)| check ^ row);
        let bits = data << 11 | check;
        std::array::from_fn(|bit| u8::from(bits >> bit & 1 == 1))
    }

    /// Each of the 2048 patterns of at most three wrong bits has its own entry in
    /// the table of corrections, so this reads all of them.
    #[test]
    fn up_to_three_wrong_bits_are_corrected() {
        let some = (0..10).map(|k| (k * 397 + 91) & 0xFFF);
        for data in [0x000, 0xFFF, 0x001, 0x800, 0x555, 0xAAA]
            .into_iter()
            .chain(some)
        {
            let sent = codeword(data);
            let check = |wrong: &[usize]| {
                let received = std::array::from_fn(|bit| {
                    sent.get(bit).copied().unwrap_or(0) ^ u8::from(wrong.contains(&bit))
                });
                let (corrected, errors) = golay_decode(&received);
                assert_eq!(
                    corrected.get(11..),
                    sent.get(11..),
                    "data {data:#05X}, wrong {wrong:?}"
                );
                assert_eq!(
                    usize::try_from(errors).ok(),
                    Some(wrong.iter().filter(|&&bit| bit >= 11).count()),
                    "count of data {data:#05X}, wrong {wrong:?}"
                );
            };

            check(&[]);
            for a in 0..23 {
                check(&[a]);
                for b in (a + 1)..23 {
                    check(&[a, b]);
                    for c in (b + 1)..23 {
                        check(&[a, b, c]);
                    }
                }
            }
        }
    }

    #[test]
    fn c0_is_corrected_in_place() {
        let mut sent = [0; AMBE_FRAME_BITS];
        for (place, bit) in sent.iter_mut().skip(1).zip(codeword(0xABC)) {
            *place = bit;
        }
        let mut received = sent;
        for place in [12, 17, 23] {
            if let Some(bit) = received.get_mut(place) {
                *bit ^= 1;
            }
        }
        assert_eq!(ecc_c0(&mut received), 3);
        assert_eq!(received, sent);
    }

    #[test]
    fn each_data_bit_has_its_place() {
        for bit in 0..AMBE_DATA_BITS {
            let places: Vec<usize> = match bit {
                0..12 => vec![23 - bit],
                12..24 => (24..)
                    .zip(codeword(1 << (23 - bit)))
                    .filter_map(|(place, bit)| (bit == 1).then_some(place))
                    .collect(),
                24..35 => vec![57 - (bit - 24)],
                _ => vec![71 - (bit - 35)],
            };
            let ambe_fr = std::array::from_fn(|place| u8::from(places.contains(&place)));
            let mut data = [0; AMBE_DATA_BITS];
            assert_eq!(ecc_data(&ambe_fr, &mut data), 0, "errors for bit {bit}");
            let expected = std::array::from_fn(|index| u8::from(index == bit));
            assert_eq!(data, expected, "data bit {bit}");
        }
    }
}
