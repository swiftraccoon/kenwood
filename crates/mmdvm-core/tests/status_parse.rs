//! Tests for `ModemStatus::parse_v1` / `parse_v2`.

use mmdvm_core::{MmdvmError, ModemMode, ModemStatus, StatusFlags};

// Every test sees these packages; this one does not use them.
use checked_newtype as _;
use proptest as _;
use thiserror as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Parser = fn(&[u8]) -> Result<ModemStatus, MmdvmError>;

/// Versions with the shortest payload of each.
const PARSERS: [(Parser, usize); 2] = [(ModemStatus::parse_v1, 7), (ModemStatus::parse_v2, 12)];

const V1: ModemStatus = ModemStatus {
    mode: ModemMode::Dstar,
    flags: StatusFlags::from_bits_truncate(0x41),
    dstar_space: 10,
    dmr_space1: 11,
    dmr_space2: 12,
    ysf_space: 13,
    p25_space: 14,
    nxdn_space: 15,
    pocsag_space: 16,
    fm_space: 0,
};

#[test]
fn every_byte_of_version_1_has_its_field() -> TestResult {
    let status = ModemStatus::parse_v1(&[1, 1, 0x41, 10, 11, 12, 13, 14, 15, 16])?;
    assert_eq!(status, V1, "version 1 has no count for FM");
    Ok(())
}

#[test]
fn every_byte_of_version_2_has_its_field() -> TestResult {
    let status = ModemStatus::parse_v2(&[1, 0x41, 0xEE, 10, 11, 12, 13, 14, 15, 0xEE, 17, 16])?;
    let expected = ModemStatus { fm_space: 17, ..V1 };
    assert_eq!(status, expected, "bytes 2 and 9 are reserved");
    Ok(())
}

#[test]
fn version_1_can_lack_the_last_counts() -> TestResult {
    let status = ModemStatus::parse_v1(&[1, 1, 0x41, 10, 11, 12, 13])?;
    let expected = ModemStatus {
        p25_space: 0,
        nxdn_space: 0,
        pocsag_space: 0,
        ..V1
    };
    assert_eq!(status, expected, "missing counts are zero");
    Ok(())
}

#[test]
fn a_shorter_payload_is_refused_and_a_longer_one_is_read() {
    for (parse, min) in PARSERS {
        for len in 0..min {
            let status = parse(&vec![0; len]);
            assert!(
                matches!(status, Err(MmdvmError::InvalidStatusLength { len: l, min: m }) if (l, m) == (len, min)),
                "{len} of {min} bytes: {status:?}"
            );
        }
        for len in [min, min + 1, min + 20] {
            let status = parse(&vec![0; len]);
            assert!(status.is_ok(), "{len} bytes: {status:?}");
        }
    }
}
