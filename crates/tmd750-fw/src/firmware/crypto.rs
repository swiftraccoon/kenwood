//! AES-256-CBC and CRC-32.

use std::{array, iter};

const SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const INV_SBOX: [u8; 256] = [
    0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
    0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
    0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
    0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
    0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
    0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
    0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
    0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
    0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
    0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
    0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
    0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
    0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
    0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
    0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
    0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
];

/// Products of all bytes with 9, 11, 13 and 14, to mix a column back.
const TIMES_9: [u8; 256] = products(9);
const TIMES_11: [u8; 256] = products(11);
const TIMES_13: [u8; 256] = products(13);
const TIMES_14: [u8; 256] = products(14);

/// CRC-32 of `data`, as ZIP, GPT and the boot metadata use it.
pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}

/// Decrypt AES-256-CBC blocks and keep their padding.
///
/// `previous` is the IV, or the ciphertext block before the first one.
pub(crate) fn decrypt_blocks(key: &[u8; 32], previous: &[u8; 16], blocks: &[[u8; 16]]) -> Vec<u8> {
    let round_keys = expand_key(key);
    let mut plaintext = Vec::with_capacity(blocks.len().saturating_mul(16));
    for (block, previous) in blocks.iter().zip(iter::once(previous).chain(blocks)) {
        let mut plain = decrypt_block(block, &round_keys);
        add(&mut plain, previous);
        plaintext.extend_from_slice(&plain);
    }
    plaintext
}

/// Encrypt with AES-256-CBC and PKCS#7 padding, for made-up archives.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn encrypt(key: &[u8; 32], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let round_keys = expand_key(key);
    let (blocks, rest) = plaintext.as_chunks::<16>();
    let padding = 16 - rest.len();
    let mut last = [u8::try_from(padding).unwrap_or(16); 16];
    for (target, byte) in last.iter_mut().zip(rest) {
        *target = *byte;
    }
    let mut ciphertext = Vec::with_capacity(plaintext.len().saturating_add(padding));
    let mut previous = *iv;
    for block in blocks.iter().chain([&last]) {
        add(&mut previous, block);
        previous = encrypt_block(&previous, &round_keys);
        ciphertext.extend_from_slice(&previous);
    }
    ciphertext
}

/// The round keys of AES-256.
fn expand_key(key: &[u8; 32]) -> [[u8; 16]; 15] {
    let mut words: Vec<[u8; 4]> = key.as_chunks::<4>().0.to_vec();
    let mut constant = 1_u8;
    while let Some([oldest, _, _, _, _, _, _, newest]) = words.last_chunk::<8>()
        && words.len() < 60
    {
        let mut word = *newest;
        match words.len() % 8 {
            0 => {
                word.rotate_left(1);
                word = word.map(|byte| look_up(&SBOX, byte));
                let [first, ..] = &mut word;
                *first ^= constant;
                constant = constant.wrapping_mul(2);
            }
            4 => word = word.map(|byte| look_up(&SBOX, byte)),
            _ => {}
        }
        for (byte, old) in word.iter_mut().zip(oldest) {
            *byte ^= old;
        }
        words.push(word);
    }
    let mut round_keys = [[0; 16]; 15];
    let bytes = round_keys.iter_mut().flat_map(|key| key.iter_mut());
    for (target, byte) in bytes.zip(words.iter().flatten()) {
        *target = *byte;
    }
    round_keys
}

fn decrypt_block(block: &[u8; 16], [first, middle @ .., last]: &[[u8; 16]; 15]) -> [u8; 16] {
    let mut state = *block;
    add(&mut state, last);
    for round_key in middle.iter().rev() {
        state = shift_rows_back(state).map(|byte| look_up(&INV_SBOX, byte));
        add(&mut state, round_key);
        for column in state.as_chunks_mut::<4>().0 {
            let [a, b, c, d] = *column;
            *column =
                [[a, b, c, d], [b, c, d, a], [c, d, a, b], [d, a, b, c]].map(|[a, b, c, d]| {
                    look_up(&TIMES_14, a)
                        ^ look_up(&TIMES_11, b)
                        ^ look_up(&TIMES_13, c)
                        ^ look_up(&TIMES_9, d)
                });
        }
    }
    state = shift_rows_back(state).map(|byte| look_up(&INV_SBOX, byte));
    add(&mut state, first);
    state
}

#[cfg(any(test, feature = "testing"))]
fn encrypt_block(block: &[u8; 16], [first, middle @ .., last]: &[[u8; 16]; 15]) -> [u8; 16] {
    let mut state = *block;
    add(&mut state, first);
    for round_key in middle {
        state = shift_rows(state.map(|byte| look_up(&SBOX, byte)));
        for column in state.as_chunks_mut::<4>().0 {
            let [a, b, c, d] = *column;
            *column = [[a, b, c, d], [b, c, d, a], [c, d, a, b], [d, a, b, c]]
                .map(|[a, b, c, d]| multiply(a, 2) ^ multiply(b, 3) ^ c ^ d);
        }
        add(&mut state, round_key);
    }
    state = shift_rows(state.map(|byte| look_up(&SBOX, byte)));
    add(&mut state, last);
    state
}

fn add(state: &mut [u8; 16], other: &[u8; 16]) {
    for (byte, other) in state.iter_mut().zip(other) {
        *byte ^= other;
    }
}

/// Move row 1 of a state by one column to the right, row 2 by two and row 3 by
/// three.
///
/// Row `r` of column `c` is byte `r + 4 * c` and comes from column `c - r`,
/// which is byte `13 * (r + 4 * c)` modulo 16.
fn shift_rows_back(state: [u8; 16]) -> [u8; 16] {
    array::from_fn(|byte| state.get(13 * byte % 16).copied().unwrap_or_default())
}

/// Undo [`shift_rows_back`].
#[cfg(any(test, feature = "testing"))]
fn shift_rows(state: [u8; 16]) -> [u8; 16] {
    array::from_fn(|byte| state.get(5 * byte % 16).copied().unwrap_or_default())
}

#[expect(
    clippy::indexing_slicing,
    reason = "a byte is an index of a table with 256 entries"
)]
fn look_up(table: &[u8; 256], byte: u8) -> u8 {
    table[usize::from(byte)]
}

/// The products of all bytes with `factor`.
#[expect(
    clippy::indexing_slicing,
    reason = "a byte is an index of a table with 256 entries"
)]
const fn products(factor: u8) -> [u8; 256] {
    let mut table = [0; 256];
    let mut byte = 0_u8;
    loop {
        table[byte as usize] = multiply(byte, factor);
        if byte == u8::MAX {
            return table;
        }
        byte += 1;
    }
}

/// Multiply in the field of AES.
const fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        let high = a & 0x80;
        a <<= 1;
        if high != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    product
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex;

    // NIST SP 800-38A, section F.2.5, CBC-AES256, and the last block when the
    // same plaintext is encrypted with PKCS#7 padding.
    const KEY: &str = "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4";
    const IV: &str = "000102030405060708090a0b0c0d0e0f";
    const PLAINTEXT: &str = concat!(
        "6bc1bee22e409f96e93d7e117393172a",
        "ae2d8a571e03ac9c9eb76fac45af8e51",
        "30c81c46a35ce411e5fbc1191a0a52ef",
        "f69f2445df4f9b17ad2b417be66c3710",
    );
    const CIPHERTEXT: &str = concat!(
        "f58c4c04d6e5f1ba779eabfb5f7bfbd6",
        "9cfc4e967edb808d679f777bc6702c7d",
        "39f23369a9d9bacfa530e26304231461",
        "b2eb05e2c39be9fcda6c19078c6a9d1b",
        "3f461796d6b0d6b2e0c2a72b4d80e644",
    );

    #[test]
    fn the_nist_vector_is_encrypted_and_decrypted() -> Result<(), Box<dyn std::error::Error>> {
        let key = hex::decode(KEY)?.try_into().map_err(|_| "key")?;
        let iv = hex::decode(IV)?.try_into().map_err(|_| "IV")?;
        let plaintext = hex::decode(PLAINTEXT)?;
        let ciphertext = hex::decode(CIPHERTEXT)?;
        assert_eq!(encrypt(&key, &iv, &plaintext), ciphertext, "encrypted");
        let (blocks, _) = ciphertext.as_chunks();
        let padded = [plaintext.as_slice(), &[16; 16]].concat();
        assert_eq!(decrypt_blocks(&key, &iv, blocks), padded, "decrypted");
        Ok(())
    }

    #[test]
    fn the_check_value_of_crc_32_is_right() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926, "check value");
    }
}
