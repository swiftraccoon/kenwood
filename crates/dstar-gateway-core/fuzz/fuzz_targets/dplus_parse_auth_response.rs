//! Read any bytes as the answer of the `DPlus` login server.
#![no_main]

use dstar_gateway_core::NullSink;
use dstar_gateway_core::codec::dplus::parse_auth_response;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _decoded = parse_auth_response(data, &mut NullSink);
});
