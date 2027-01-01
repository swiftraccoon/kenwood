//! Identity proof and MCP exchanges over a scripted mock transport.

use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use dstar_station as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use kenwood_tmd750::error::{CommandName, McpError, ProtocolError, SettingName, ValidationError};
use kenwood_tmd750::protocol::cat::Response;
use kenwood_tmd750::protocol::line::CatLine;
use kenwood_tmd750::protocol::mcp::{ACK, ENTER, EXIT, Header, NAK};
use kenwood_tmd750::types::{
    Address, DvGatewayMode, OperatingMode, Page, Region, ResetKind, SelectableMode,
};
use kenwood_tmd750::{Band, Error, Radio};
use kenwood_transport::MockTransport;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn scripted_identity(mock: &mut MockTransport) {
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.00\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
}

fn scripted_live_identity(mock: &mut MockTransport) {
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.02\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
}

/// Expect the two commands which show that the radio does not transmit. They
/// come before the request to enter programming mode.
fn receives(mock: &mut MockTransport) {
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
}

/// Another answer to `line` than one that confirms it. An `ID` finds out
/// whether that was the only one. A line that sets a value is then sent once
/// more.
fn answered_otherwise(mock: &mut MockTransport, line: &str, answer: &str) {
    mock.expect(
        format!("{line}\r").into_bytes(),
        format!("{answer}\r").into_bytes(),
    );
    mock.expect(b"ID\r", b"ID TM-D750\r");
}

fn read_reply(page: Page, data: &[u8]) -> Vec<u8> {
    let mut reply = Header::write_request(page).to_vec();
    reply.extend_from_slice(data);
    reply
}

fn fill_reply(page: Page, fill: u8) -> Vec<u8> {
    let mut reply = Header::write_request(page).to_vec();
    if let Some(first) = reply.first_mut() {
        *first = b'Z';
    }
    reply.push(fill);
    reply
}

#[tokio::test]
async fn identify_proves_the_model_and_caches_it() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_identity(&mut mock);
    let mut radio = Radio::new(mock);
    let identity = radio.identify().await?;
    assert_eq!(identity.firmware.as_str(), "1.00");
    assert_eq!(identity.radio_type.as_str(), "K,2,1");
    assert_eq!(radio.identity(), Some(&identity));
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn operating_modes_and_gateway_state_are_typed_reads() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"MD 0\r", b"MD 0,0\r");
    mock.expect(b"MD 1\r", b"MD 1,7\r");
    mock.expect(b"GW\r", b"GW 2\r");
    let mut radio = Radio::new(mock);
    assert_eq!(radio.get_operating_mode(Band::A).await?, OperatingMode::Fm);
    assert_eq!(
        radio.get_operating_mode(Band::B).await?,
        OperatingMode::from(7)
    );
    assert_eq!(
        radio.get_dv_gateway_mode().await?,
        DvGatewayMode::Terminal,
        "the read-only GW query must return the observed Terminal state"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn dstar_selection_requires_matching_echo_and_readback() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"MD 0,1\r", b"MD 0,1\r");
    mock.expect(b"MD 0\r", b"MD 0,1\r");
    let mut radio = Radio::new(mock);
    radio
        .set_operating_mode(Band::A, SelectableMode::Dv)
        .await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn mode_selection_refuses_a_mismatched_readback() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"MD 1,1\r", b"MD 1,1\r");
    mock.expect(b"MD 1\r", b"MD 1,0\r");
    let mut radio = Radio::new(mock);
    let result = radio.set_operating_mode(Band::B, SelectableMode::Dv).await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::ReadbackMismatch {
                command: CommandName::Md,
                ref requested,
                ref observed,
            })) if requested == "DV" && observed == "FM"
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn mode_selection_refuses_an_unqualified_target_before_writing() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_identity(&mut mock);
    let mut radio = Radio::new(mock);
    let result = radio.set_operating_mode(Band::A, SelectableMode::Dv).await;
    assert!(
        matches!(
            result,
            Err(Error::UnsupportedWriteTarget { ref actual }) if !actual.is_write_target()
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn mode_selection_refuses_an_unqualified_radio_type_before_writing() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.02\r");
    mock.expect(b"TY\r", b"TY K,2,2\r");
    let mut radio = Radio::new(mock);
    let result = radio.set_operating_mode(Band::A, SelectableMode::Dv).await;
    assert!(
        matches!(
            result,
            Err(Error::UnsupportedWriteTarget { ref actual })
                if actual.firmware.as_str() == "1.02" && actual.radio_type.as_str() == "K,2,2"
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn mode_selection_refuses_a_mismatched_write_echo_before_readback() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    for _ in 0..2 {
        answered_otherwise(&mut mock, "MD 0,1", "MD 0,0");
    }
    let mut radio = Radio::new(mock);
    let result = radio.set_operating_mode(Band::A, SelectableMode::Dv).await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::EchoMismatch {
                command: CommandName::Md,
                ref requested,
                ref echoed,
            })) if requested == "DV" && echoed == "FM"
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn mode_selection_reports_a_rejected_or_unavailable_write() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    answered_otherwise(&mut mock, "MD 0,1", "N");
    answered_otherwise(&mut mock, "MD 0,1", "N");
    let mut radio = Radio::new(mock);
    let result = radio.set_operating_mode(Band::A, SelectableMode::Dv).await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Md
            }))
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    answered_otherwise(&mut mock, "MD 0,1", "?");
    let mut radio = Radio::new(mock);
    let result = radio.set_operating_mode(Band::A, SelectableMode::Dv).await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::Rejected {
                command: CommandName::Md
            }))
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn operating_mode_reads_discard_the_other_bands_reply() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"MD 0\r", b"MD 1,1\rMD 0,0\r");
    let mut radio = Radio::new(mock);
    assert_eq!(radio.get_operating_mode(Band::A).await?, OperatingMode::Fm);
    radio.into_transport().assert_complete();

    let mut mock = MockTransport::new();
    mock.expect(b"MD 0\r", b"MD 1,1\r");
    mock.pend_when_empty();
    let mut radio = Radio::new(mock);
    radio.set_timeout(std::time::Duration::from_millis(20));
    let result = radio.get_operating_mode(Band::A).await;
    assert!(matches!(result, Err(Error::Timeout { .. })), "{result:?}");
    Ok(())
}

#[tokio::test]
async fn mode_selection_discards_a_stale_readback_from_the_other_band() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"MD 0,1\r", b"MD 0,1\r");
    mock.expect(b"MD 0\r", b"MD 1,1\rMD 0,1\r");
    let mut radio = Radio::new(mock);
    radio
        .set_operating_mode(Band::A, SelectableMode::Dv)
        .await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn verified_setters_apply_the_gate_then_echo_then_readback() -> TestResult {
    use kenwood_tmd750::types::{
        BandControl, BandDisplay, Frequency, PowerLevel, SquelchLevel, StepSize, TuningMode,
    };

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"VM 0\r", b"VM 0,0\r");
    mock.expect(b"FQ 0,0145200000\r", b"FQ 0,0145200000\r");
    mock.expect(b"FQ 0\r", b"FQ 0,0145200000\r");
    mock.expect(b"PC 1,2\r", b"PC 1,2\r");
    mock.expect(b"PC 1\r", b"PC 1,2\r");
    mock.expect(b"VM 0,3\r", b"VM 0,3\r");
    mock.expect(b"VM 0\r", b"VM 0,3\r");
    mock.expect(b"SQ 0,31\r", b"SQ 0,31\r");
    mock.expect(b"SQ 0\r", b"SQ 0,31\r");
    mock.expect(b"SF 0,C\r", b"SF 0,C\r");
    mock.expect(b"SF 0\r", b"SF 0,C\r");
    // Two bands have the roles only while both are shown.
    mock.expect(b"DL\r", b"DL 0\r");
    mock.expect(b"BC\r", b"BC 0,0\r");
    mock.expect(b"BC 1,0\r", b"BC 1,0\r");
    mock.expect(b"BC\r", b"BC 1,0\r");
    // One band is shown when the radio sends no packet and does not transmit, and
    // is sure to take the PTT band along.
    mock.expect(b"DL\r", b"DL 0\r");
    mock.expect(b"TN\r", b"TN 0,0\r");
    takes_changes(&mut mock);
    mock.expect(b"BC\r", b"BC 1,0\r");
    mock.expect(b"DL 1\r", b"DL 1\r");
    mock.expect(b"DL\r", b"DL 1\r");
    mock.expect(b"BT 0\r", b"BT 0\r");
    mock.expect(b"BT\r", b"BT 0\r");
    let mut radio = Radio::new(mock);
    radio
        .set_frequency(Band::A, Frequency::new(145_200_000)?)
        .await?;
    radio.set_power_level(Band::B, PowerLevel::Low).await?;
    radio
        .set_tuning_mode(Band::A, TuningMode::DStarRepeater)
        .await?;
    radio.set_squelch(Band::A, SquelchLevel::new(31)?).await?;
    radio.set_step_size(Band::A, StepSize::Hz100000).await?;
    radio
        .set_band_control(BandControl {
            control: Band::B,
            ptt: Band::A,
        })
        .await?;
    radio.set_band_display(BandDisplay::Single).await?;
    radio.set_bluetooth(false).await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn dstar_callsign_write_echoes_reads_back_and_clears() -> TestResult {
    use kenwood_tmd750::types::{DstarCallsignEntry, DstarCallsignText, DstarSlot};

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"DC 6,AB1CDE,RIG\r", b"DC 6,AB1CDE,RIG\r");
    mock.expect(b"DC 6\r", b"DC 6,AB1CDE,RIG\r");
    mock.expect(b"DC 6,,\r", b"DC 6,,\r");
    mock.expect(b"DC 6\r", b"DC 6,,\r");
    let mut radio = Radio::new(mock);
    let slot = DstarSlot::new(6)?;
    radio
        .set_dstar_callsign(&DstarCallsignEntry::new(
            slot,
            DstarCallsignText {
                callsign: "AB1CDE".into(),
                memo: "RIG".into(),
            },
        )?)
        .await?;
    radio.clear_dstar_callsign(slot).await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn dstar_callsign_write_refuses_a_mismatched_echo() -> TestResult {
    use kenwood_tmd750::types::{DstarCallsignEntry, DstarCallsignText, DstarSlot};

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    // A truncated memo echo is not the requested entry, so the write is a
    // protocol error and no readback follows.
    for _ in 0..2 {
        answered_otherwise(&mut mock, "DC 6,AB1CDE,RIG", "DC 6,AB1CDE,RI");
    }
    let mut radio = Radio::new(mock);
    let result = radio
        .set_dstar_callsign(&DstarCallsignEntry::new(
            DstarSlot::new(6)?,
            DstarCallsignText {
                callsign: "AB1CDE".into(),
                memo: "RIG".into(),
            },
        )?)
        .await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::EchoMismatch {
                command: CommandName::Dc,
                ..
            }))
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn aprs_callsign_reads_writes_and_reads_back() -> TestResult {
    use kenwood_tmd750::types::AprsCallsign;

    let mut mock = MockTransport::new();
    mock.expect(b"CS\r", b"CS NOCALL\r");
    scripted_live_identity(&mut mock);
    mock.expect(b"CS AB1CDE-9\r", b"CS AB1CDE-9\r");
    mock.expect(b"CS\r", b"CS AB1CDE-9\r");
    let mut radio = Radio::new(mock);
    assert_eq!(
        radio.get_aprs_callsign().await?,
        AprsCallsign::new("NOCALL")?
    );
    radio
        .set_aprs_callsign(&AprsCallsign::new("AB1CDE-9")?)
        .await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn aprs_callsign_write_refuses_a_mismatched_echo() -> TestResult {
    use kenwood_tmd750::types::AprsCallsign;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    // The radio echoes the callsign without the SSID, so the write is not the
    // requested identity and no readback follows.
    for _ in 0..2 {
        answered_otherwise(&mut mock, "CS AB1CDE-9", "CS AB1CDE");
    }
    let mut radio = Radio::new(mock);
    let result = radio
        .set_aprs_callsign(&AprsCallsign::new("AB1CDE-9")?)
        .await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::EchoMismatch {
                command: CommandName::Cs,
                ref requested,
                ref echoed,
            })) if requested == "AB1CDE-9" && echoed == "AB1CDE"
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn typed_reads_cover_the_remaining_state() -> TestResult {
    use kenwood_tmd750::types::{
        BeaconMethod, DstarSlot, MemoryChannelAddress, PacketDataRate, TncMode, TncState, VoxMode,
    };

    let mut mock = MockTransport::new();
    mock.expect(b"AE\r", b"AE A1234567,K01\r");
    mock.expect(b"PS\r", b"PS 1\r");
    mock.expect(b"RT\r", b"RT 260921003607\r");
    mock.expect(
        b"FO 0\r",
        b"FO 0,0145190000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r",
    );
    answered_otherwise(&mut mock, "ME 000", "N");
    mock.expect(b"DC 1\r", b"DC 1,,\r");
    mock.expect(b"DS\r", b"DS 1\r");
    mock.expect(b"AS\r", b"AS 0\r");
    mock.expect(b"PT\r", b"PT 2\r");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"VX\r", b"VX 0\r");
    mock.expect(b"SM 1\r", b"SM 1,9\r");
    mock.expect(b"BY 1\r", b"BY 1,1\r");
    mock.expect(b"SD 0\r", b"SD 0,1\r");
    let mut radio = Radio::new(mock);
    assert_eq!(
        radio.get_serial_information().await?.serial_number(),
        "A1234567"
    );
    assert!(radio.get_power_status().await?);
    assert_eq!(
        radio.get_real_time_clock().await?.to_string(),
        "2026-09-21 00:36:07"
    );
    assert_eq!(
        radio
            .get_channel_record(Band::A)
            .await?
            .receive_frequency
            .as_hz(),
        145_190_000
    );
    assert_eq!(
        radio
            .get_memory_channel(MemoryChannelAddress::regular(0)?)
            .await?,
        None
    );
    assert_eq!(
        radio
            .get_dstar_callsign(DstarSlot::new(1)?)
            .await?
            .to_string(),
        "MY1 unset"
    );
    assert_eq!(radio.get_dstar_slot().await?, DstarSlot::new(1)?);
    assert_eq!(radio.get_packet_data_rate().await?, PacketDataRate::Bps1200);
    assert_eq!(radio.get_beacon_method().await?, BeaconMethod::Auto);
    assert_eq!(
        radio.get_tnc_mode().await?,
        TncState {
            mode: TncMode::Off,
            data_band: Band::A
        }
    );
    assert_eq!(radio.get_vox().await?, VoxMode::Off);
    assert_eq!(radio.get_smeter(Band::B).await?.as_raw(), 9);
    assert!(radio.get_busy(Band::B).await?);
    assert!(radio.get_memory_card_ready().await?);
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_different_radio_is_refused() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TH-D75\r");
    let mut radio = Radio::new(mock);
    let refused = radio.identify().await;
    assert!(
        matches!(
            refused,
            Err(Error::Protocol(ProtocolError::UnexpectedIdentity { ref reply })) if reply == "TH-D75"
        ),
        "{refused:?}"
    );
    Ok(())
}

#[tokio::test]
async fn silence_is_a_timeout() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect_hang(b"ID\r");
    let mut radio = Radio::new(mock);
    radio.set_timeout(std::time::Duration::from_millis(50));
    let result = radio.identify().await;
    assert!(matches!(result, Err(Error::Timeout { .. })), "{result:?}");
    Ok(())
}

#[tokio::test]
async fn read_regions_handles_data_and_fill_replies() -> TestResult {
    // Two of the regions that a program writes follow one another here, and a
    // page never reaches from one into the next.
    let region = Region::new(56, 416)?;
    let first = Page::new(Address::new(56)?, 200)?;
    let second = Page::new(Address::new(256)?, 160)?;
    let mut mock = MockTransport::new();
    scripted_identity(&mut mock);
    receives(&mut mock);
    mock.expect(ENTER, b"0M\r");
    mock.expect(
        &Header::read_request(first),
        read_reply(first, &[0x11; 200]),
    );
    mock.expect(&[ACK], &[ACK]);
    mock.expect(&Header::read_request(second), fill_reply(second, 0xEE));
    mock.expect(&[ACK], &[ACK]);
    // Nothing else follows the byte.
    mock.expect(&[ACK], &[NAK]);
    mock.expect(&[EXIT], &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let mut seen = Vec::new();
    let memory = session
        .read_regions(&[region], |progress| {
            seen.push(progress.done);
            std::future::ready(())
        })
        .await?;
    assert_eq!(seen, vec![1, 2]);
    assert_eq!(memory.identity().firmware.as_str(), "1.00");
    assert_eq!(memory.regions().collect::<Vec<_>>(), [region]);
    assert_eq!(
        memory.bytes(region)?,
        [[0x11; 200].as_slice(), &[0xEE; 160]].concat()
    );
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

/// The regions can come in any order, more than once, and with a page in
/// common.
#[tokio::test]
async fn read_regions_reads_each_page_once_and_in_address_order() -> TestResult {
    let first = Page::new(Address::new(8)?, 40)?;
    let second = Page::new(Address::new(512)?, 256)?;
    let mut mock = MockTransport::new();
    scripted_identity(&mut mock);
    receives(&mut mock);
    mock.expect(ENTER, b"0M\r");
    for (page, data) in [(first, [0x11; 40].as_slice()), (second, &[0x22; 256])] {
        mock.expect(&Header::read_request(page), read_reply(page, data));
        mock.expect(&[ACK], &[ACK]);
    }
    mock.expect(&[EXIT], &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let nothing = session.read_regions(&[], |_| async {}).await?;
    assert_eq!(nothing.pages().len(), 0, "no region has no page");

    let regions = [
        Region::new(520, 530)?,
        Region::new(8, 48)?,
        Region::new(512, 514)?,
        Region::new(8, 48)?,
    ];
    let mut seen = Vec::new();
    let memory = session
        .read_regions(&regions, |progress| {
            seen.push((progress.done, progress.total));
            std::future::ready(())
        })
        .await?;
    assert_eq!(seen, [(1, 2), (2, 2)], "pages are counted, not regions");
    let pages: Vec<Page> = memory.pages().map(|(page, _)| page).collect();
    assert_eq!(pages, [first, second]);
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_page_the_radio_refuses_is_never_requested() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_identity(&mut mock);
    receives(&mut mock);
    mock.expect(ENTER, b"0M\r");
    mock.expect(&[EXIT], &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let page = Page::new(Address::new(256)?, 256)?;
    let one_page = session.read_page(page).await;
    assert!(
        matches!(
            one_page,
            Err(Error::Mcp(McpError::PageNotReadable {
                address: 256,
                len: 256
            }))
        ),
        "{one_page:?}"
    );
    let regions = [Region::new(8, 48)?, Region::new(1_929_000, 1_929_300)?];
    // The first region can be read, but it is not asked for either.
    let several = session.read_regions(&regions, |_| async {}).await;
    assert!(
        matches!(several, Err(Error::Mcp(McpError::PageNotReadable { .. }))),
        "{several:?}"
    );
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

/// The radio takes a change, so it does not transmit.
fn takes_changes(mock: &mut MockTransport) {
    mock.expect(b"VD\r", b"VD 1\r");
    mock.expect(b"VD 1\r", b"VD 1\r");
}

/// APRS mode begins after the TNC was off, when nobody tunes the radio and no
/// transmission has just ended. The second time it is on already.
#[tokio::test]
async fn tnc_mode_writes_echo_and_read_back() -> TestResult {
    use kenwood_tmd750::types::{SelectableTncMode, TncMode};

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"TN\r", b"TN 1,0\r");
    mock.expect(b"TN 0,1\r", b"TN 0,1\r");
    mock.expect(b"TN\r", b"TN 0,1\r");
    for look in 0..3 {
        if look == 2 {
            takes_changes(&mut mock);
        }
        mock.expect(b"BC\r", b"BC 0,0\r");
        mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
    }
    mock.expect(b"TN 1,1\r", b"TN 1,1\r");
    mock.expect(b"TN\r", b"TN 1,1\r");
    mock.expect(b"TN\r", b"TN 1,1\r");
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
    mock.expect(b"TN\r", b"TN 0,0\r");
    let mut radio = Radio::new(mock);
    radio.set_tnc_mode(SelectableTncMode::Aprs, Band::B).await?;
    radio.set_tnc_mode(SelectableTncMode::Aprs, Band::B).await?;
    radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    radio.into_transport().assert_complete();
    assert_eq!(
        TncMode::from(SelectableTncMode::Aprs),
        TncMode::Aprs,
        "a selectable mode names its reported mode"
    );
    Ok(())
}

/// APRS mode was on for the hidden band B, and goes on at band A.
#[tokio::test]
async fn the_tnc_is_turned_off_again_when_it_goes_on() -> TestResult {
    use kenwood_tmd750::types::SelectableTncMode;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
    mock.expect(b"TN\r", b"TN 1,0\r");
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
    mock.expect(b"TN\r", b"TN 0,0\r");
    let mut radio = Radio::new(mock);
    radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn vox_writes_echo_read_back_and_settle_before_returning() -> TestResult {
    use kenwood_tmd750::types::SelectableVoxMode;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"VX 1\r", b"VX 1\r");
    mock.expect(b"VX\r", b"VX 1\r");
    mock.expect(b"VX 2\r", b"VX 2\r");
    mock.expect(b"VX\r", b"VX 2\r");
    mock.expect(b"VX 0\r", b"VX 0\r");
    mock.expect(b"VX\r", b"VX 0\r");
    let mut radio = Radio::new(mock);
    let started = tokio::time::Instant::now();
    radio.set_vox(SelectableVoxMode::Audio).await?;
    assert!(
        started.elapsed() >= kenwood_tmd750::radio::VOX_SETTLE,
        "a VX write returns only after the settle time"
    );
    radio.set_vox(SelectableVoxMode::Data).await?;
    radio.set_vox(SelectableVoxMode::Off).await?;
    radio.into_transport().assert_complete();
    Ok(())
}

/// The beacon is on the air when the library looks for it, and is over then.
fn a_beacon_goes_out(mock: &mut MockTransport) {
    mock.expect(b"TN\r", b"TN 1,0\r");
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    answered_otherwise(mock, "SQ 0,7", "N");
    mock.expect(b"VD\r", b"VD 1\r");
    answered_otherwise(mock, "VD 1", "N");
    mock.expect(b"BC\r", b"BC 0,0\r");
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
}

#[tokio::test]
async fn one_beacon_is_sent_with_the_method_manual_alone() -> TestResult {
    use kenwood_tmd750::types::BeaconMethod;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    // Another program has changed the volume, so the next command is carried out
    // twice.
    mock.expect(b"PT\r", b"PT 0\rPT 0\r");
    mock.expect(b"BE\r", b"BE\r");
    a_beacon_goes_out(&mut mock);
    mock.expect(b"PT\r", b"PT 0\r");
    answered_otherwise(&mut mock, "BE", "N");
    // The same command would turn the beacons on here.
    mock.expect(b"PT\r", b"PT 2\r");
    let mut radio = Radio::new(mock);
    radio.send_aprs_beacon().await?;
    let refused = radio.send_aprs_beacon().await;
    assert!(
        matches!(
            refused,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Be
            }))
        ),
        "{refused:?}"
    );
    let not_sent = radio.send_aprs_beacon().await;
    let auto = BeaconMethod::Auto;
    assert!(
        matches!(not_sent, Err(Error::BeaconsNotManual { method }) if method == auto),
        "{not_sent:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn the_beacons_are_turned_on_or_off_with_every_method_but_manual() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    // The first beacon can follow at once, so the next change waits for it.
    mock.expect(b"PT\r", b"PT 1\r");
    mock.expect(b"BE\r", b"BE\r");
    for reply in [b"PT 2\r", b"PT 3\r"] {
        mock.expect(b"PT\r", reply);
        a_beacon_goes_out(&mut mock);
        mock.expect(b"BE\r", b"BE\r");
    }
    // The same command would send a beacon here.
    mock.expect(b"PT\r", b"PT 0\r");
    let mut radio = Radio::new(mock);
    for _method in ["PTT", "Auto", "SmartBeaconing"] {
        radio.toggle_aprs_beacons().await?;
    }
    let not_sent = radio.toggle_aprs_beacons().await;
    assert!(
        matches!(not_sent, Err(Error::BeaconsManual)),
        "{not_sent:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn volume_is_read_and_set_per_band() -> TestResult {
    use kenwood_tmd750::types::VolumeLevel;

    let mut mock = MockTransport::new();
    mock.expect(b"AG 1\r", b"AG 1,097\r");
    scripted_live_identity(&mut mock);
    mock.expect(b"AG 1,100\r", b"AG 1,100\r");
    mock.expect(b"ID\r", b"ID TM-D750\rID TM-D750\r");
    mock.expect(b"AG 1\r", b"AG 1,100\r");
    mock.expect(b"AG 0,000\r", b"AG 0,000\r");
    mock.expect(b"TY\r", b"TY K,2,1\rTY K,2,1\r");
    mock.expect(b"AG 0\r", b"AG 0,097\r");
    let mut radio = Radio::new(mock);
    assert_eq!(radio.get_volume(Band::B).await?, VolumeLevel::new(97)?);
    radio.set_volume(Band::B, VolumeLevel::new(100)?).await?;
    let unchanged = radio.set_volume(Band::A, VolumeLevel::MIN).await;
    assert!(
        matches!(
            unchanged,
            Err(Error::Protocol(ProtocolError::ReadbackMismatch {
                command: CommandName::Ag,
                ref requested,
                ref observed,
            })) if requested == "0" && observed == "97"
        ),
        "{unchanged:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn data_connector_band_and_speed_are_read_and_set() -> TestResult {
    use kenwood_tmd750::types::PacketDataRate;

    let mut mock = MockTransport::new();
    mock.expect(b"EB\r", b"EB 1\r");
    mock.expect(b"ES\r", b"ES 0\r");
    scripted_live_identity(&mut mock);
    mock.expect(b"EB 0\r", b"EB 0\r");
    mock.expect(b"EB\r", b"EB 0\r");
    mock.expect(b"ES 1\r", b"ES 1\r");
    mock.expect(b"ES\r", b"ES 1\r");
    let mut radio = Radio::new(mock);
    assert_eq!(radio.get_external_data_band().await?, Band::B);
    assert_eq!(
        radio.get_external_data_rate().await?,
        PacketDataRate::Bps1200
    );
    radio.set_external_data_band(Band::A).await?;
    radio
        .set_external_data_rate(PacketDataRate::Bps9600)
        .await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_caller_written_line_passes_the_write_gate_and_returns_its_reply() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"EB\r", b"EB 1\r");
    mock.expect(b"XX 7\r", b"XX 7\r");
    answered_otherwise(&mut mock, "ZZ", "?");
    // After some lines that it refuses, the radio answers the `ID` twice.
    mock.expect(b"YY\r", b"N\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
    let mut radio = Radio::new(mock);
    assert_eq!(
        radio.send_cat_line(&CatLine::new("EB")?).await?,
        Response::ExternalDataBand(Band::B)
    );
    assert_eq!(
        radio.send_cat_line(&CatLine::new("XX 7")?).await?,
        Response::Other {
            mnemonic: "XX".into(),
            payload: "7".into()
        }
    );
    assert_eq!(
        radio.send_cat_line(&CatLine::new("ZZ")?).await?,
        Response::Rejected
    );
    assert_eq!(
        radio.send_cat_line(&CatLine::new("YY")?).await?,
        Response::NotAvailable
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn resets_and_caller_written_lines_are_never_sent_to_other_firmware() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_identity(&mut mock);
    let mut radio = Radio::new(mock);
    let reset = radio.reset(ResetKind::Vfo).await;
    assert!(
        matches!(reset, Err(Error::UnsupportedWriteTarget { .. })),
        "{reset:?}"
    );
    let line = radio.send_cat_line(&CatLine::new("VM 0")?).await;
    assert!(
        matches!(line, Err(Error::UnsupportedWriteTarget { .. })),
        "{line:?}"
    );
    let mock = radio.into_transport();
    assert_eq!(
        mock.writes(),
        [b"ID\r".to_vec(), b"FV\r".to_vec(), b"TY\r".to_vec()],
        "only the identity queries reach the radio"
    );
    Ok(())
}

#[tokio::test]
async fn a_clock_write_accepts_the_same_minute_and_one_that_has_just_begun() -> TestResult {
    use kenwood_tmd750::types::RealTimeClock;

    // The seconds of a reading go on as before until the next full minute.
    for (clock, observed) in [
        ("261231235959", "261231235959"),
        ("261231235959", "261231235900"),
        ("261231235959", "261231235958"),
        ("261231235959", "270101000000"),
        ("260921140005", "260921140059"),
        ("260921140005", "260921140000"),
    ] {
        let mut mock = MockTransport::new();
        scripted_live_identity(&mut mock);
        let write = format!("RT {clock}\r").into_bytes();
        mock.expect(&write, &write);
        mock.expect(b"RT\r", format!("RT {observed}\r").into_bytes());
        let mut radio = Radio::new(mock);
        radio
            .set_real_time_clock(RealTimeClock::from_wire_str(clock)?)
            .await?;
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The clock of the radio ends in January 2038.
#[tokio::test]
async fn a_clock_after_2037_is_not_sent() -> TestResult {
    use kenwood_tmd750::types::RealTimeClock;

    for (clock, year) in [("380101000000", 2038), ("991231235959", 2099)] {
        let mut radio = Radio::new(MockTransport::new());
        let refused = radio
            .set_real_time_clock(RealTimeClock::from_wire_str(clock)?)
            .await;
        assert!(
            matches!(
                refused,
                Err(Error::Validation(ValidationError::SettingOutOfRange {
                    setting: SettingName::ClockYear,
                    value,
                    max: 2037,
                })) if value == year
            ),
            "{refused:?}"
        );
        radio.into_transport().assert_complete();
    }

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"RT 371231235959\r", b"RT 371231235959\r");
    mock.expect(b"RT\r", b"RT 380101000000\r");
    let mut radio = Radio::new(mock);
    let last = RealTimeClock::from_wire_str("371231235959")?;
    radio.set_real_time_clock(last).await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_clock_write_refuses_any_other_readback_and_a_different_echo() -> TestResult {
    use kenwood_tmd750::types::RealTimeClock;

    let clock = RealTimeClock::from_wire_str("261231235959")?;
    for (written, readback) in [
        ("261231235959", "261231235859"),
        ("261231235959", "270101000100"),
        ("261231235959", "270101005959"),
        ("260921140005", "260921140100"),
        ("260921140005", "260921135959"),
    ] {
        let written = RealTimeClock::from_wire_str(written)?;
        let shown = RealTimeClock::from_wire_str(readback)?;
        let mut mock = MockTransport::new();
        scripted_live_identity(&mut mock);
        let write = format!("RT {}\r", written.to_wire_string()).into_bytes();
        mock.expect(&write, &write);
        mock.expect(b"RT\r", format!("RT {readback}\r").into_bytes());
        let mut radio = Radio::new(mock);
        let result = radio.set_real_time_clock(written).await;
        assert!(
            matches!(
                result,
                Err(Error::Protocol(ProtocolError::ReadbackMismatch {
                    command: CommandName::Rt,
                    ref requested,
                    ref observed,
                })) if *requested == written.to_string() && *observed == shown.to_string()
            ),
            "{result:?}"
        );
        radio.into_transport().assert_complete();
    }

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    for _ in 0..2 {
        answered_otherwise(&mut mock, "RT 261231235959", "RT 261231235958");
    }
    let mut radio = Radio::new(mock);
    let result = radio.set_real_time_clock(clock).await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::EchoMismatch {
                command: CommandName::Rt,
                ..
            }))
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn an_unset_clock_reads_as_not_available() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"RT\r", b"RT ------------\r");
    let mut radio = Radio::new(mock);
    let unavailable = radio.get_real_time_clock().await;
    assert!(
        matches!(
            unavailable,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Rt
            }))
        ),
        "{unavailable:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn receive_is_refused_while_programming_mode_is_uncertain() -> TestResult {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    scripted_live_identity(&mut mock);
    receives(&mut mock);
    mock.expect(ENTER, b"0");
    mock.expect_reads(b"ID\r", []);
    for zeros in [0, 239, 0] {
        mock.expect_reads([vec![0; zeros], vec![ACK]].concat(), []);
    }
    let mut radio = Radio::new(mock);
    assert!(
        radio.enter_mcp().await.is_err(),
        "the entry reply never completes"
    );
    let released = radio.receive().await;
    assert!(
        matches!(released, Err(Error::Mcp(McpError::RecoveryRequired))),
        "no CAT bytes are sent into uncertain MCP framing: {released:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}
