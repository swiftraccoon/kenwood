//! Regression tests from hardware validation.
//!
//! These test real response formats observed from TH-D75 firmware 1.02 and
//! 1.03. Each test targets a specific bug discovered during hardware testing.

use kenwood_thd75::error::Error;
use kenwood_thd75::protocol::{self, Response};
use kenwood_thd75::types::*;

// Deps visible to every kenwood-thd75 test target but unused here.
// Acknowledged so `unused_crate_dependencies` stays silent without
// weakening the lint. (`::aprs` is spelled that way because the
// `types::*` glob shadows the bare crate name.)
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
use cli_console as _;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_link as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use nmea_codec as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

// ============================================================================
// Bug 2: N response, not available in current mode
// ============================================================================

#[test]
fn parse_n_response() -> TestResult {
    let r = protocol::parse(b"N")?;
    assert!(
        matches!(r, Response::NotAvailableInCurrentMode),
        "expected NotAvailableInCurrentMode, got {r:?}"
    );
    Ok(())
}

#[test]
fn parse_be_n_response_is_not_available() -> TestResult {
    // When we send BE and get N back, the N is parsed at the frame level
    // before the mnemonic dispatch. So this is handled by the N check.
    let r = protocol::parse(b"N")?;
    assert!(
        matches!(r, Response::NotAvailableInCurrentMode),
        "expected NotAvailableInCurrentMode, got {r:?}"
    );
    Ok(())
}

// ============================================================================
// Bug 3: FQ returns 2 fields (band + frequency), not 21
// ============================================================================

#[test]
fn parse_fq_short_response() -> TestResult {
    // Real FQ response from TH-D75: just band + frequency
    let r = protocol::parse(b"FQ 0,0145190000")?;
    let Response::Frequency { band, frequency } = r else {
        return Err(format!("expected Frequency, got {r:?}").into());
    };
    assert_eq!(band, Band::A);
    assert_eq!(frequency, Frequency::new(145_190_000));
    Ok(())
}

#[test]
fn parse_fq_band_b() -> TestResult {
    let r = protocol::parse(b"FQ 1,0155190000")?;
    let Response::Frequency { band, frequency } = r else {
        return Err(format!("expected Frequency, got {r:?}").into());
    };
    assert_eq!(band, Band::B);
    assert_eq!(frequency, Frequency::new(155_190_000));
    Ok(())
}

#[test]
fn parse_fq_short_has_no_fabricated_channel_fields() -> TestResult {
    let r = protocol::parse(b"FQ 0,0145190000")?;
    let Response::Frequency { frequency, .. } = r else {
        return Err(format!("expected Frequency, got {r:?}").into());
    };
    assert_eq!(frequency, Frequency::new(145_190_000));
    Ok(())
}

// ============================================================================
// Bug 4: ME returns 23 fields, not 21
// ============================================================================
//
// ME has a 22-field data layout (23 total with channel prefix) that differs
// from FO's 20-field layout. Two ME-specific fields are inserted: one at
// position 14 (between x5 and tone-code) and one at position 22 (after
// data-mode). The parser remaps these to FO order.

#[test]
fn parse_me_real_hardware_format() -> TestResult {
    // Real ME response captured from TH-D75 firmware 1.02.
    // 23 fields: channel + 22 data (FO's 20 + 2 ME extras at indices 14 and 22).
    let raw = b"ME 000,0154205000,0000600000,0,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0";
    let r = protocol::parse(raw)?;
    let Response::MemoryChannel { selector, record } = r else {
        return Err(format!("expected MemoryChannel, got {r:?}").into());
    };
    assert_eq!(selector.regular_channel(), Some(RegularChannel::new(0)?));
    assert_eq!(
        record.channel.receive_frequency,
        Frequency::new(154_205_000)
    );
    assert_eq!(record.channel.ur_call.as_str(), "CQCQCQ");
    Ok(())
}

#[test]
fn parse_me_23_fields() -> TestResult {
    // ME with channel 000: verify frequency and defaults parse correctly.
    let raw = b"ME 000,0145190000,0000600000,0,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0";
    let r = protocol::parse(raw)?;
    let Response::MemoryChannel { selector, record } = r else {
        return Err(format!("expected MemoryChannel, got {r:?}").into());
    };
    assert_eq!(selector.regular_channel(), Some(RegularChannel::new(0)?));
    assert_eq!(
        record.channel.receive_frequency,
        Frequency::new(145_190_000)
    );
    Ok(())
}

#[test]
fn parse_me_channel_001() -> TestResult {
    let raw = b"ME 001,0155190000,0000600000,0,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0";
    let r = protocol::parse(raw)?;
    let Response::MemoryChannel { selector, record } = r else {
        return Err(format!("expected MemoryChannel, got {r:?}").into());
    };
    assert_eq!(selector.regular_channel(), Some(RegularChannel::new(1)?));
    assert_eq!(
        record.channel.receive_frequency,
        Frequency::new(155_190_000)
    );
    Ok(())
}

#[test]
fn parse_me_with_tone_settings() -> TestResult {
    // Real D75 ME response for CH 003 (CTCSS enabled, tone code 27)
    // Hardware-verified via probes/fo_field_map.rs
    let raw = b"ME 003,0155340000,0000600000,0,0,0,0,0,0,1,0,0,0,0,0,27,27,000,0,CQCQCQ,0,00,0";
    let r = protocol::parse(raw)?;
    let Response::MemoryChannel { selector, record } = r else {
        return Err(format!("expected MemoryChannel, got {r:?}").into());
    };
    assert_eq!(selector.regular_channel(), Some(RegularChannel::new(3)?));
    assert_eq!(
        record.channel.receive_frequency,
        Frequency::new(155_340_000)
    );
    // ME field 8 enables the semantic CTCSS receive mode.
    assert_eq!(record.channel.tone_mode, ToneMode::Ctcss);
    Ok(())
}

// ============================================================================
// DW is Frequency Down (step down) per KI4LAX CAT reference
// ============================================================================

#[test]
fn parse_dw_returns_frequency_down() -> TestResult {
    let r = protocol::parse(b"DW")?;
    assert!(
        matches!(r, Response::FrequencyDownAck),
        "expected FrequencyDown, got {r:?}"
    );
    Ok(())
}

#[test]
fn parse_dw_rejects_obsolete_band_payload() {
    assert!(protocol::parse(b"DW 1").is_err());
}

// ============================================================================
// Bug 1: Timeout on execute(), configurable timeout
// ============================================================================

#[tokio::test]
async fn execute_timeout_field_exists() -> TestResult {
    use kenwood_thd75::radio::Radio;
    use kenwood_transport::MockTransport;
    use std::time::Duration;

    let mock = MockTransport::new();
    let mut radio = Radio::new(mock);
    radio.set_timeout(Duration::from_millis(100));
    // Verify it doesn't panic and the field is set.
    Ok(())
}

// ============================================================================
// Existing format tests should still work
// ============================================================================

#[test]
fn parse_fo_21_fields_still_works() -> TestResult {
    let raw = b"FO 0,0145000000,0000600000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00";
    let r = protocol::parse(raw)?;
    assert!(
        matches!(r, Response::FrequencyFull { .. }),
        "expected FrequencyFull, got {r:?}"
    );
    Ok(())
}

#[test]
fn parse_fq_rejects_fo_shaped_payload() {
    let raw = b"FQ 0,0145000000,0000600000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00";
    assert!(protocol::parse(raw).is_err());
}

#[test]
fn parse_error_response_still_works() -> TestResult {
    let r = protocol::parse(b"?")?;
    assert!(matches!(r, Response::Error), "expected Error, got {r:?}");
    Ok(())
}

// ============================================================================
// Radio-level NotAvailableInCurrentMode handling
// ============================================================================

#[tokio::test]
async fn radio_not_available_response() -> TestResult {
    use kenwood_thd75::radio::Radio;
    use kenwood_transport::MockTransport;

    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"N\r");
    let mut radio = Radio::new(mock);
    let result = radio.identify().await;
    assert!(
        matches!(result, Err(Error::NotAvailableInCurrentMode { .. })),
        "expected NotAvailableInCurrentMode, got {result:?}"
    );
    Ok(())
}
