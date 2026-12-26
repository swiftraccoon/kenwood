#![no_main]
//! Reads any bytes as a host file. The radio uses every line of the file that is
//! written from what was read.

use kenwood_tmd750::file::{HostFile, HostKey, ReflectorName};
use kenwood_tmd750::types::DstarCallsign;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    check::<ReflectorName>(data);
    check::<DstarCallsign>(data);
});

fn check<N: HostKey>(data: &[u8]) {
    let (hosts, _skipped) = HostFile::<N>::read(data);
    if let Ok(file) = hosts.to_bytes() {
        let read = HostFile::read(&file);
        assert_eq!(read, (hosts, Vec::new()), "the radio uses every line");
    }
}
