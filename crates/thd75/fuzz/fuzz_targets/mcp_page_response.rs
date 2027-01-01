#![no_main]
//! Checks the physical page address, offset, and all 256 bytes of an MCP read
//! reply.

use kenwood_thd75::protocol::programming::{
    PAGE_SIZE, TOTAL_PAGES, W_RESPONSE_SIZE, parse_page_read_response,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let [hi, lo, payload @ ..] = data else {
        return;
    };
    let number = u16::from_be_bytes([*hi, *lo]) % TOTAL_PAGES;
    let mut bytes = [0_u8; PAGE_SIZE];
    for (out, &input) in bytes.iter_mut().zip(payload) {
        *out = input;
    }
    let mut reply = Vec::with_capacity(W_RESPONSE_SIZE);
    reply.push(b'W');
    reply.extend_from_slice(&number.to_be_bytes());
    reply.extend_from_slice(&[0, 0]);
    reply.extend_from_slice(&bytes);
    let result = parse_page_read_response(&reply);
    assert!(
        matches!(result, Ok((page, body)) if page.as_raw() == number && body == &bytes),
        "a complete read reply must retain page {number} and its payload"
    );

    let offset = u16::from_be_bytes([*hi, *lo]).max(1);
    if let [_, _, _, upper, lower, ..] = reply.as_mut_slice() {
        [*upper, *lower] = offset.to_be_bytes();
    }
    assert!(
        parse_page_read_response(&reply).is_err(),
        "a full page cannot start at offset {offset}"
    );
});
