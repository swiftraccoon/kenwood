//! Integration tests for qualified high-level memory recall.

use kenwood_thd75::protocol::programming;
use kenwood_thd75::radio::Radio;
use kenwood_thd75::types::{Band, RegularChannel, TncDataBand, TncMode};
use kenwood_thd75::{Error, WritableMcpPage};
use kenwood_transport::MockTransport;

// Deps visible to every kenwood-thd75 test target but unused here.
// Acknowledged so `unused_crate_dependencies` stays silent without
// weakening the lint.
use aprs as _;
use aprs_is as _;
use ax25_codec as _;
use dstar_gateway_core as _;
use encoding_rs as _;
use kenwood_schema as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type BoxErr = Box<dyn std::error::Error>;

// ---------------------------------------------------------------------------
// Shared fixtures
// ---------------------------------------------------------------------------

/// Build a mock W response for `mock_modify_page_sequence`-style MCP exchanges.
fn build_w_response(page: u16, data: &[u8]) -> Result<Vec<u8>, BoxErr> {
    if data.len() != 256 {
        return Err(format!("W response payload must be 256 bytes, got {}", data.len()).into());
    }
    let [addr_hi, addr_lo] = page.to_be_bytes();
    let mut resp = vec![b'W', addr_hi, addr_lo, 0x00, 0x00];
    resp.extend_from_slice(data);
    Ok(resp)
}

/// Return a 256-byte page with `page[idx] = value`, cloning `base`.
fn patch_page(base: &[u8; 256], idx: usize, value: u8) -> Result<[u8; 256], BoxErr> {
    let mut out = *base;
    let slot: &mut u8 = out.get_mut(idx).ok_or_else(|| -> BoxErr {
        format!("patch_page: idx {idx} out of 256-byte page").into()
    })?;
    *slot = value;
    Ok(out)
}

#[tokio::test]
async fn tune_channel_empty_channel_is_error() -> TestResult {
    // Documented contract: an empty channel (0 Hz) is an error. The
    // radio must not be switched to Memory mode and no recall sent.
    let mut mock = MockTransport::new();
    mock.expect(
        b"ME 021\r",
        b"ME 021,0000000000,0000600000,5,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0\r",
    );

    let mut radio = Radio::new(mock);
    let result = radio.tune_channel(Band::A, RegularChannel::new(21)?).await;
    assert!(
        matches!(result, Err(Error::EmptyMemoryChannel { .. })),
        "an empty channel must be an error per the documented contract: {result:?}"
    );
    Ok(())
}

#[tokio::test]
async fn tune_channel_switches_to_memory_mode() -> TestResult {
    // Radio starts in VFO mode, so tune_channel must switch to Memory.
    let mut mock = MockTransport::new();
    // get_regular_channel_record: verify channel is populated
    mock.expect(
        b"ME 021\r",
        b"ME 021,0146520000,0000600000,5,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0\r",
    );
    // ensure_mode: query VM -> VFO (0), needs to switch
    mock.expect(b"VM 0\r", b"VM 0,0\r");
    mock.expect(b"VM 0,1\r", b"VM 0,1\r");
    // recall channel
    mock.expect(b"MR 0,021\r", b"MR 0,021\r");

    let mut radio = Radio::new(mock);
    radio
        .tune_channel(Band::A, RegularChannel::new(21)?)
        .await?;
    Ok(())
}

#[tokio::test]
async fn tune_channel_already_in_memory_mode() -> TestResult {
    // Radio already in Memory mode, so no VM write is needed.
    let mut mock = MockTransport::new();
    // get_regular_channel_record: verify channel is populated
    mock.expect(
        b"ME 005\r",
        b"ME 005,0440000000,0005000000,5,2,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0\r",
    );
    // ensure_mode: query VM -> Memory (1), no switch needed
    mock.expect(b"VM 0\r", b"VM 0,1\r");
    // recall channel
    mock.expect(b"MR 0,005\r", b"MR 0,005\r");

    let mut radio = Radio::new(mock);
    radio.tune_channel(Band::A, RegularChannel::new(5)?).await?;
    Ok(())
}

#[tokio::test]
async fn tune_channel_band_b() -> TestResult {
    // Tune Band B to a channel: confirms band index is passed correctly.
    let mut mock = MockTransport::new();
    mock.expect(
        b"ME 042\r",
        b"ME 042,0440000000,0005000000,5,2,0,0,0,0,0,0,0,0,0,0,08,08,000,0,,0,00,0\r",
    );
    // Band B VM query: already in Memory mode
    mock.expect(b"VM 1\r", b"VM 1,1\r");
    mock.expect(b"MR 1,042\r", b"MR 1,042\r");

    let mut radio = Radio::new(mock);
    radio
        .tune_channel(Band::B, RegularChannel::new(42)?)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// connect_with_tnc_exit: TNC exit preamble
// ---------------------------------------------------------------------------

fn expect_tnc_recovery_fallback(mock: &mut MockTransport) {
    mock.expect(b"ID\r", b"N\r");
    mock.expect(b"\r", b"");
    mock.expect(b"\r", b"");
    mock.expect(&[0x03], b"");
    mock.expect(&[0xC0, 0xFF, 0xC0], b"");
    mock.expect(b"\rTC 1\r", b"");
    mock.expect(b"TN 0,0\r", b"");
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.pend_when_empty();
}

#[tokio::test]
async fn connect_with_tnc_exit_sends_tnc_exit_preamble() -> TestResult {
    let mut mock = MockTransport::new();
    expect_tnc_recovery_fallback(&mut mock);

    let _radio = Radio::connect_with_tnc_exit(mock).await?;
    Ok(())
}

#[tokio::test]
async fn connect_with_tnc_exit_preamble_includes_kiss_exit_frame() -> TestResult {
    // A radio left in KISS mode (crashed APRS session) ignores every
    // ASCII CAT byte; the only exit the KISS protocol defines is the
    // FEND-framed Return command (C0 FF C0), the same bytes
    // AprsClient::stop() sends. The preamble must include it ahead of
    // the ASCII TNC exits, or a stuck-KISS radio stays unreachable
    // even though the transport connects. Observed on hardware.
    let mut mock = MockTransport::new();
    expect_tnc_recovery_fallback(&mut mock);

    let _radio = Radio::connect_with_tnc_exit(mock).await?;
    Ok(())
}

#[tokio::test]
async fn connect_with_tnc_exit_returns_functional_radio() -> TestResult {
    // A ready CAT link uses the read-only identity fast path and returns a
    // usable Radio without a packet-mode recovery write.
    // Verify by checking that subscribe() works (it requires a valid Radio).
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.pend_when_empty();

    let radio = Radio::connect_with_tnc_exit(mock).await?;
    let _rx = radio.subscribe();
    // If we get here, connect_with_tnc_exit returned a valid Radio instance.
    drop(radio);
    Ok(())
}

#[tokio::test]
async fn connect_with_tnc_exit_preserves_a_ready_band_b_tnc_state() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"TN\r", b"TN 0,1\r");
    mock.pend_when_empty();

    let mut radio = Radio::connect_with_tnc_exit(mock).await?;
    let state = radio.get_tnc_mode().await?;

    assert_eq!(state.mode, TncMode::Off);
    assert_eq!(state.data_band, TncDataBand::B);
    Ok(())
}

// ---------------------------------------------------------------------------
// modify_memory_page: integration test
// ---------------------------------------------------------------------------

fn mock_modify_page_sequence(
    mock: &mut MockTransport,
    page: u16,
    original: &[u8; 256],
    expected: &[u8; 256],
) -> Result<(), BoxErr> {
    mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
    let read_cmd = programming::build_read_command(programming::McpPage::new(page)?);
    mock.expect(&read_cmd, &build_w_response(page, original)?);
    mock.expect(&[programming::ACK], &[programming::ACK]);
    let write_cmd = programming::build_write_command(WritableMcpPage::new(page)?, expected);
    mock.expect(&write_cmd, &[programming::ACK]);
    // Verify read-back returns the modified page.
    mock.expect(&read_cmd, &build_w_response(page, expected)?);
    mock.expect(&[programming::ACK], &[programming::ACK]);
    mock.expect(b"E", &[programming::ACK]);
    // The exit path reconnects: transport reopen + identify.
    mock.expect_reopen(Ok(()));
    mock.expect(b"ID\r", b"ID TH-D75\r");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn modify_memory_page_applies_closure() -> TestResult {
    // Verify: enter MCP → read page → closure mutates data → write back → exit.
    let page: u16 = 0x0020;
    let byte_index: usize = 0x55;

    let original = [0u8; 256];
    let expected = patch_page(&original, byte_index, 0xAB)?;

    let mut mock = MockTransport::new();
    mock_modify_page_sequence(&mut mock, page, &original, &expected)?;

    let mut radio = Radio::new(mock);
    radio
        .modify_memory_page(WritableMcpPage::new(page)?, |data| {
            if let Some(slot) = data.get_mut(byte_index) {
                *slot = 0xAB;
            }
        })
        .await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn modify_memory_page_preserves_surrounding_bytes() -> TestResult {
    // A non-zero page pattern ensures only the target byte is changed.
    let page: u16 = 0x0010;
    let byte_index: usize = 0x30;

    let original = patch_page(&[0xFFu8; 256], byte_index, 0x00)?;
    let expected = patch_page(&original, byte_index, 0x01)?;

    let mut mock = MockTransport::new();
    mock_modify_page_sequence(&mut mock, page, &original, &expected)?;

    let mut radio = Radio::new(mock);
    radio
        .modify_memory_page(WritableMcpPage::new(page)?, |data| {
            if let Some(slot) = data.get_mut(byte_index) {
                *slot = 0x01;
            }
        })
        .await?;
    Ok(())
}

#[tokio::test]
async fn modify_memory_page_rejects_factory_cal_page() -> TestResult {
    // Pages 0x07A1 and 0x07A2 are factory calibration and must be rejected
    // while constructing the typed write address, before MCP I/O is possible.
    let result = WritableMcpPage::new(0x07A1);
    assert!(
        result.is_err(),
        "expected factory-cal modify to fail: {result:?}"
    );
    Ok(())
}
