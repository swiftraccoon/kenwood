//! Recall of memory channels, and the connection to a radio in KISS mode.

use kenwood_thd75::Error;
use kenwood_thd75::radio::Radio;
use kenwood_thd75::types::{Band, RegularChannel, TncDataBand, TncMode};
use kenwood_transport::MockTransport;

// Deps visible to every kenwood-thd75 test target but unused here.
// Acknowledged so `unused_crate_dependencies` stays silent without
// weakening the lint.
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
// connect_with_tnc_exit
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn connect_with_tnc_exit_ends_kiss_mode() -> TestResult {
    // A radio that a stopped program has left in KISS mode ignores every CAT
    // command. Only the KISS command "Return" (C0 FF C0) ends that mode.
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"");
    mock.expect(&[0xC0, 0xFF, 0xC0], b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03\r");
    mock.pend_when_empty();

    let mut radio = Radio::connect_with_tnc_exit(mock).await?;
    assert_eq!(
        radio.get_firmware_version().await?.as_str(),
        "1.03",
        "every step of the script was used before this command"
    );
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
