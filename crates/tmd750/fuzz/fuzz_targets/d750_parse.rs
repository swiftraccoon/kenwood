#![no_main]
//! A `.d750` file that is read is written with the same bytes.

use kenwood_tmd750::file::D750File;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(file) = D750File::from_bytes(data) {
        assert_eq!(file.to_bytes(), data, "the bytes that were read");
    }
});
