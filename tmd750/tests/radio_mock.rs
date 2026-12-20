//! Identity proof and MCP exchanges over a scripted mock transport.

use ax25_codec as _;
use checked_newtype as _;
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

use kenwood_tmd750::protocol::mcp::{ACK, ENTER, EXIT, Header, NAK};
use kenwood_tmd750::radio::Radio;
use kenwood_tmd750::{
    Address, Band, CommandName, DvGatewayMode, Error, McpError, OperatingMode, Page, ProtocolError,
    Region, Response, SelectableMode, TimeoutOperation,
};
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
    radio.enter_dstar(Band::A).await?;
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
    mock.expect(b"MD 0,1\r", b"MD 0,0\r");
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
async fn an_out_of_range_frequency_reports_where_the_radio_tuned() -> TestResult {
    use kenwood_tmd750::types::Frequency;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"FQ 0,0300000000\r", b"FQ 0,0410000000\r");
    let mut radio = Radio::new(mock);
    let requested = Frequency::new(300_000_000)?;
    let expected_tuned = Frequency::new(410_000_000)?;
    let result = radio.set_frequency(Band::A, requested).await;
    assert!(
        matches!(
            result,
            Err(Error::FrequencyAdjusted { band: Band::A, requested: asked, tuned })
                if asked == requested && tuned == expected_tuned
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
    mock.expect(b"MD 0,1\r", b"N\r");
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
    mock.expect(b"MD 0,1\r", b"?\r");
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
    mock.expect(b"BC 1,0\r", b"BC 1,0\r");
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
    mock.expect(b"DC 6,KQ4NIT,RIG\r", b"DC 6,KQ4NIT,RIG\r");
    mock.expect(b"DC 6\r", b"DC 6,KQ4NIT,RIG\r");
    mock.expect(b"DC 6,,\r", b"DC 6,,\r");
    mock.expect(b"DC 6\r", b"DC 6,,\r");
    let mut radio = Radio::new(mock);
    let slot = DstarSlot::new(6)?;
    radio
        .set_dstar_callsign(&DstarCallsignEntry::new(
            slot,
            DstarCallsignText {
                callsign: "KQ4NIT".into(),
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
    mock.expect(b"DC 6,KQ4NIT,RIG\r", b"DC 6,KQ4NIT,RI\r");
    let mut radio = Radio::new(mock);
    let result = radio
        .set_dstar_callsign(&DstarCallsignEntry::new(
            DstarSlot::new(6)?,
            DstarCallsignText {
                callsign: "KQ4NIT".into(),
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
    mock.expect(b"CS KQ4NIT-9\r", b"CS KQ4NIT-9\r");
    mock.expect(b"CS\r", b"CS KQ4NIT-9\r");
    let mut radio = Radio::new(mock);
    assert_eq!(
        radio.get_aprs_callsign().await?,
        AprsCallsign::new("NOCALL")?
    );
    radio
        .set_aprs_callsign(&AprsCallsign::new("KQ4NIT-9")?)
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
    mock.expect(b"CS KQ4NIT-9\r", b"CS KQ4NIT\r");
    let mut radio = Radio::new(mock);
    let result = radio
        .set_aprs_callsign(&AprsCallsign::new("KQ4NIT-9")?)
        .await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::EchoMismatch {
                command: CommandName::Cs,
                ref requested,
                ref echoed,
            })) if requested == "KQ4NIT-9" && echoed == "KQ4NIT"
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn frequency_stepping_requires_the_control_band() -> TestResult {
    use kenwood_tmd750::types::Frequency;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"BC\r", b"BC 0,0\r");
    mock.expect(b"FQ 0\r", b"FQ 0,0145190000\r");
    mock.expect(b"UP\r", b"UP\r");
    mock.expect(b"FQ 0\r", b"FQ 0,0145190000\r");
    mock.expect(b"FQ 0\r", b"FQ 0,0145195000\r");
    mock.expect(b"BC\r", b"BC 0,0\r");
    let mut radio = Radio::new(mock);
    assert_eq!(
        radio.frequency_up(Band::A).await?,
        Frequency::new(145_195_000)?,
        "a readback that still shows the old frequency is retried"
    );
    let refused = radio.frequency_down(Band::B).await;
    assert!(
        matches!(
            refused,
            Err(Error::NotControlBand {
                band: Band::B,
                control: Band::A
            })
        ),
        "{refused:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn an_acknowledged_step_that_never_applies_is_an_error() -> TestResult {
    use kenwood_tmd750::radio::STEP_READBACK_ATTEMPTS;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"BC\r", b"BC 0,0\r");
    mock.expect(b"FQ 0\r", b"FQ 0,0145190000\r");
    mock.expect(b"DW\r", b"DW\r");
    for _ in 0..STEP_READBACK_ATTEMPTS {
        mock.expect(b"FQ 0\r", b"FQ 0,0145190000\r");
    }
    let mut radio = Radio::new(mock);
    let result = radio.frequency_down(Band::A).await;
    assert!(
        matches!(
            result,
            Err(Error::StepNotApplied {
                band: Band::A,
                step: CommandName::Dw,
                ..
            })
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn memory_channel_writes_verify_the_echo_and_the_readback() -> TestResult {
    use kenwood_tmd750::types::{CatMemoryChannelRecord, MemoryChannelAddress, UrCallsign};

    const VFO: &str = "0145190000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00";
    const STORED: &str = "995,0145190000,0000600000,2,2,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00,0";
    const EMPTY_UR: &str = "995,0145190000,0000600000,2,2,0,0,0,0,0,0,0,2,08,08,000,0,,0,00,0";
    let address = MemoryChannelAddress::regular(995)?;

    let mut mock = MockTransport::new();
    mock.expect(b"FO 0\r", format!("FO 0,{VFO}\r").as_bytes());
    scripted_live_identity(&mut mock);
    mock.expect(
        format!("ME {STORED}\r").as_bytes(),
        format!("ME {STORED}\r").as_bytes(),
    );
    mock.expect(b"ME 995\r", format!("ME {STORED}\r").as_bytes());
    mock.expect(
        format!("ME {EMPTY_UR}\r").as_bytes(),
        format!("ME {EMPTY_UR}\r").as_bytes(),
    );
    mock.expect(b"ME 995\r", format!("ME {STORED}\r").as_bytes());
    mock.expect(
        format!("ME {STORED}\r").as_bytes(),
        format!("ME {STORED}\r").as_bytes(),
    );
    mock.expect(
        b"ME 995\r",
        format!(
            "ME {}\r",
            STORED.replace("0145190000,0000", "0145200000,0000")
        )
        .as_bytes(),
    );
    let mut radio = Radio::new(mock);

    let channel = radio.get_channel_record(Band::A).await?;
    let request = CatMemoryChannelRecord::from_channel(channel.clone(), false);
    assert_eq!(
        radio.write_memory_channel(address, request.clone()).await?,
        request
    );

    let mut empty_ur = request.clone();
    empty_ur.channel.ur_call = UrCallsign::new("")?;
    let stored = radio.write_memory_channel(address, empty_ur).await?;
    assert_eq!(
        stored.channel.ur_call.as_str(),
        "CQCQCQ",
        "an empty URCALL reads back as CQCQCQ"
    );

    let differing = radio.write_memory_channel(address, request).await;
    assert!(
        matches!(
            differing,
            Err(Error::Protocol(ProtocolError::ReadbackMismatch {
                command: CommandName::Me,
                ref observed,
                ..
            })) if observed.starts_with("0145200000,")
        ),
        "a readback that differs in another field is refused: {differing:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_vfo_record_write_reports_echo_and_readback_differences_as_wire_fields() -> TestResult {
    use kenwood_tmd750::types::Frequency;

    const BEFORE: &str = "0223020000,0001600000,8,8,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00";
    let after = BEFORE.replacen("0223020000", "0223040000", 1);
    let mut mock = MockTransport::new();
    mock.expect(b"FO 1\r", format!("FO 1,{BEFORE}\r").as_bytes());
    scripted_live_identity(&mut mock);
    mock.expect(
        format!("FO 1,{after}\r").as_bytes(),
        format!("FO 1,{after}\r").as_bytes(),
    );
    mock.expect(b"FO 1\r", format!("FO 1,{after}\r").as_bytes());
    mock.expect(
        format!("FO 1,{BEFORE}\r").as_bytes(),
        format!("FO 1,{after}\r").as_bytes(),
    );
    mock.expect(
        format!("FO 1,{after}\r").as_bytes(),
        format!("FO 1,{after}\r").as_bytes(),
    );
    mock.expect(b"FO 1\r", format!("FO 1,{BEFORE}\r").as_bytes());
    let mut radio = Radio::new(mock);

    let original = radio.get_channel_record(Band::B).await?;
    let mut moved = original.clone();
    moved.receive_frequency = Frequency::new(223_040_000)?;
    assert_eq!(radio.set_channel_record(Band::B, &moved).await?, moved);

    let echoed = radio.set_channel_record(Band::B, &original).await;
    assert!(
        matches!(
            echoed,
            Err(Error::Protocol(ProtocolError::EchoMismatch {
                command: CommandName::Fo,
                ref requested,
                ref echoed,
            })) if requested == BEFORE && *echoed == after
        ),
        "{echoed:?}"
    );
    let read_back = radio.set_channel_record(Band::B, &moved).await;
    assert!(
        matches!(
            read_back,
            Err(Error::Protocol(ProtocolError::ReadbackMismatch {
                command: CommandName::Fo,
                ref requested,
                ref observed,
            })) if *requested == after && observed == BEFORE
        ),
        "{read_back:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_vfo_record_without_a_urcall_is_stored_with_cq() -> TestResult {
    use kenwood_tmd750::types::UrCallsign;

    const STORED: &str = "0223020000,0001600000,8,8,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00";
    let empty = STORED.replacen("CQCQCQ", "", 1);
    let other = STORED.replacen("CQCQCQ", "N0CALL", 1);
    let reply = |fields: &str| format!("FO 1,{fields}\r").into_bytes();
    let mut mock = MockTransport::new();
    mock.expect(b"FO 1\r", reply(STORED));
    scripted_live_identity(&mut mock);
    mock.expect(reply(&empty), reply(STORED));
    mock.expect(b"FO 1\r", reply(STORED));
    mock.expect(reply(&empty), reply(&other));
    let mut radio = Radio::new(mock);

    let stored = radio.get_channel_record(Band::B).await?;
    let mut without = stored.clone();
    without.ur_call = UrCallsign::new("")?;
    assert_eq!(radio.set_channel_record(Band::B, &without).await?, stored);
    let result = radio.set_channel_record(Band::B, &without).await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::EchoMismatch {
                command: CommandName::Fo,
                ref requested,
                ref echoed,
            })) if requested == STORED && *echoed == other
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn typed_reads_cover_the_remaining_state() -> TestResult {
    use kenwood_tmd750::types::{
        BeaconMethod, CurrentMemorySelector, DstarSlot, MemoryChannelAddress, PacketDataRate,
        TncMode, TncState, TuningMode, VoxMode,
    };

    let mut mock = MockTransport::new();
    mock.expect(b"AE\r", b"AE A1234567,K01\r");
    mock.expect(b"PS\r", b"PS 1\r");
    mock.expect(b"RT\r", b"RT 260921003607\r");
    mock.expect(
        b"FO 0\r",
        b"FO 0,0145190000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r",
    );
    mock.expect(b"VM 0\r", b"VM 0,1\r");
    mock.expect(b"MR 0\r", b"MR AP \r");
    mock.expect(b"ME 000\r", b"N\r");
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
    assert_eq!(radio.get_tuning_mode(Band::A).await?, TuningMode::Memory);
    assert_eq!(
        radio.get_current_channel(Band::A).await?,
        CurrentMemorySelector::Aprs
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
async fn weather_channels_are_named_read_and_recalled() -> TestResult {
    use kenwood_tmd750::types::{CurrentMemorySelector, WeatherChannel};

    let channel = WeatherChannel::new(1)?;
    let mut mock = MockTransport::new();
    mock.expect(b"MR 1\r", b"MR A07\r");
    mock.expect(
        b"ME A01\r",
        b"ME A01,0162550000,0000000000,2,2,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0\r",
    );
    mock.expect(b"ME A10\r", b"N\r");
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.02\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
    mock.expect(b"MR 1,A01\r", b"MR 1,A01\r");
    mock.expect(b"MR 1\r", b"MR A01\r");
    mock.expect(b"MR 0,A01\r", b"N\r");
    mock.expect(b"MR 1,A01\r", b"MR 1,A01\r");
    mock.expect(b"MR 1\r", b"MR A02\r");
    let mut radio = Radio::new(mock);
    assert_eq!(
        radio.get_current_channel(Band::B).await?,
        CurrentMemorySelector::Weather(WeatherChannel::new(7)?)
    );
    let stored = radio
        .get_weather_channel(channel)
        .await?
        .ok_or("a stored weather channel")?;
    assert_eq!(stored.channel.receive_frequency.as_hz(), 162_550_000);
    assert_eq!(
        radio.get_weather_channel(WeatherChannel::new(10)?).await?,
        None
    );
    radio.recall_weather_channel(Band::B, channel).await?;
    let refused = radio.recall_weather_channel(Band::A, channel).await;
    assert!(
        matches!(
            refused,
            Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
        ),
        "{refused:?}"
    );
    let elsewhere = radio.recall_weather_channel(Band::B, channel).await;
    assert!(
        matches!(
            elsewhere,
            Err(Error::Protocol(ProtocolError::ReadbackMismatch { .. }))
        ),
        "{elsewhere:?}"
    );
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
    mock.expect(ENTER, b"0M\r");
    mock.expect(
        &Header::read_request(first),
        read_reply(first, &[0x11; 200]),
    );
    mock.expect(&[ACK], &[ACK]);
    mock.expect(&Header::read_request(second), fill_reply(second, 0xEE));
    mock.expect(&[ACK], &[ACK]);
    mock.expect(&[EXIT], &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let mut seen = Vec::new();
    let memory = session
        .read_regions(&[region], |progress| seen.push(progress.done))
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

#[tokio::test]
async fn a_page_the_radio_refuses_is_never_requested() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_identity(&mut mock);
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
    let mut pages_read = 0;
    let several = session.read_regions(&regions, |_| pages_read += 1).await;
    assert!(
        matches!(several, Err(Error::Mcp(McpError::PageNotReadable { .. }))),
        "{several:?}"
    );
    assert_eq!(pages_read, 0, "the refusal precedes the first request");
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn echo_mismatch_is_a_protocol_error() -> TestResult {
    let page = Page::new(Address::new(8)?, 40)?;
    let other = Page::new(Address::new(56)?, 40)?;
    let mut mock = MockTransport::new();
    scripted_identity(&mut mock);
    mock.expect(ENTER, b"0M\r");
    mock.expect(&Header::read_request(page), read_reply(other, &[0; 40]));
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let result = session.read_regions(&[page.region()], |_| {}).await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::HeaderEcho { .. }))
        ),
        "{result:?}"
    );
    Ok(())
}

#[tokio::test]
async fn transmit_keys_and_receive_unkeys_in_that_order() -> TestResult {
    // The answer to `TX` names the control band, whichever band transmits.
    for answer in [b"TX 0\r", b"TX 1\r"] {
        let mut mock = MockTransport::new();
        scripted_live_identity(&mut mock);
        mock.expect(b"TX\r", answer);
        mock.expect(b"RX\r", b"RX\r");
        let mut radio = Radio::new(mock);
        radio.transmit().await?;
        radio.receive().await?;
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn transmit_refuses_an_unqualified_target_before_keying() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_identity(&mut mock);
    let mut radio = Radio::new(mock);
    let result = radio.transmit().await;
    assert!(
        matches!(result, Err(Error::UnsupportedWriteTarget { .. })),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn transmit_for_keys_waits_at_least_the_duration_then_unkeys() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"TX\r", b"TX 1\r");
    mock.expect(b"RX\r", b"RX\r");
    let mut radio = Radio::new(mock);
    let duration = std::time::Duration::from_millis(30);
    let started = tokio::time::Instant::now();
    radio.transmit_for(duration).await?;
    assert!(
        started.elapsed() >= duration,
        "the transmitter stays keyed for the requested duration"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn transmit_until_keys_before_awaiting_the_stop_and_then_releases() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"TX\r", b"TX 0\r");
    mock.expect(b"RX\r", b"RX\r");
    mock.expect(b"TX\r", b"TX 1\r");
    mock.expect(b"RX\r", b"RX\r");
    let mut radio = Radio::new(mock);
    let hold = std::time::Duration::from_millis(30);
    let started = tokio::time::Instant::now();
    radio.transmit_until(tokio::time::sleep(hold)).await?;
    assert!(
        started.elapsed() >= hold,
        "the transmitter stays keyed until the stop future resolves"
    );
    radio.transmit_until(std::future::ready(())).await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn transmit_until_returns_a_refused_transmit_without_awaiting_the_stop() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"TX\r", b"N\r");
    let mut radio = Radio::new(mock);
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        radio.transmit_until(std::future::pending::<()>()),
    )
    .await?;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Tx
            }))
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_refused_transmit_is_not_available_and_sends_no_receive() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"TX\r", b"N\r");
    let mut radio = Radio::new(mock);
    let result = radio
        .transmit_for(std::time::Duration::from_millis(1))
        .await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Tx
            }))
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn tnc_mode_writes_echo_and_read_back() -> TestResult {
    use kenwood_tmd750::types::{SelectableTncMode, TncMode};

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"TN 1,1\r", b"TN 1,1\r");
    mock.expect(b"TN\r", b"TN 1,1\r");
    mock.expect(b"TN 0,0\r", b"TN 0,0\r");
    mock.expect(b"TN\r", b"TN 0,0\r");
    let mut radio = Radio::new(mock);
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

#[tokio::test]
async fn an_aprs_beacon_request_sends_be_and_requires_its_acknowledgement() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"BE\r", b"BE\r");
    mock.expect(b"BE\r", b"N\r");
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
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn power_off_sends_ps_0_and_requires_its_echo() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"PS 0\r", b"PS 0\r");
    let mut radio = Radio::new(mock);
    radio.power_off().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn receive_still_releases_the_transmitter_after_an_unanswered_transmit() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect_hang(b"TX\r");
    mock.expect(b"RX\r", b"RX\r");
    mock.expect(b"MD 0\r", b"MD 0,0\r");
    let mut radio = Radio::new(mock);
    radio.set_timeout(std::time::Duration::from_millis(20));
    let keyed = radio.transmit().await;
    assert!(
        matches!(
            keyed,
            Err(Error::Timeout {
                operation: TimeoutOperation::Command(CommandName::Tx),
                ..
            })
        ),
        "{keyed:?}"
    );
    let blocked = radio.get_operating_mode(Band::A).await;
    assert!(
        matches!(blocked, Err(Error::Mcp(McpError::RecoveryRequired))),
        "an uncertain CAT connection refuses ordinary commands: {blocked:?}"
    );
    radio.receive().await?;
    assert_eq!(
        radio.get_operating_mode(Band::A).await?,
        OperatingMode::Fm,
        "a correlated RX reply resynchronizes the connection"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn transmit_until_releases_a_key_up_it_could_not_confirm() -> TestResult {
    for malformed in [false, true] {
        let mut mock = MockTransport::new();
        scripted_live_identity(&mut mock);
        if malformed {
            mock.expect(b"TX\r", b"TX 2\r");
        } else {
            mock.expect_hang(b"TX\r");
        }
        mock.expect(b"RX\r", b"RX\r");
        let mut radio = Radio::new(mock);
        radio.set_timeout(std::time::Duration::from_millis(20));
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            radio.transmit_until(std::future::pending::<()>()),
        )
        .await?;
        assert!(
            matches!(
                result,
                Err(Error::Timeout {
                    operation: TimeoutOperation::Command(CommandName::Tx),
                    ..
                } | Error::Protocol(ProtocolError::FieldParse { .. }))
            ),
            "the TX failure returns once RX released the transmitter: {result:?}"
        );
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn an_unacknowledged_release_is_the_error_that_may_leave_the_transmitter_keyed() -> TestResult
{
    for acknowledged in [true, false] {
        let mut mock = MockTransport::new();
        scripted_live_identity(&mut mock);
        if acknowledged {
            mock.expect(b"TX\r", b"TX 1\r");
        } else {
            mock.expect_hang(b"TX\r");
        }
        mock.expect_hang(b"RX\r");
        let mut radio = Radio::new(mock);
        radio.set_timeout(std::time::Duration::from_millis(20));
        let result = radio.transmit_until(std::future::ready(())).await;
        let Err(Error::ReleaseUnconfirmed { transmit, release }) = &result else {
            return Err(format!("expected ReleaseUnconfirmed, got {result:?}").into());
        };
        assert_eq!(
            transmit.is_none(),
            acknowledged,
            "the TX failure is kept when there was one: {result:?}"
        );
        assert!(
            matches!(
                release.as_ref(),
                Error::Timeout {
                    operation: TimeoutOperation::Command(CommandName::Rx),
                    ..
                }
            ),
            "{result:?}"
        );
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn the_second_answer_after_a_volume_change_is_discarded() -> TestResult {
    use kenwood_tmd750::types::VolumeLevel;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    for level in ["AG 1,002\r", "AG 1,000\r"] {
        let answer = level.as_bytes();
        mock.expect(answer, answer);
        mock.expect_reads(b"AG 1\r", [answer.to_vec(), answer.to_vec()]);
    }
    let mut radio = Radio::new(mock);
    for level in [2, 0] {
        radio.set_volume(Band::B, VolumeLevel::new(level)?).await?;
    }
    radio.into_transport().assert_complete();
    Ok(())
}

/// The radio may carry out twice what follows a volume change, so that is an `ID`
/// and never the caller's next command.
#[tokio::test]
async fn an_identity_query_follows_a_line_that_sets_the_volume() -> TestResult {
    use kenwood_tmd750::protocol::line::CatLine;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    let identity = b"ID TM-D750\r";
    mock.expect(b"AG 1,050\r", b"AG 1,050\r");
    mock.expect_reads(b"ID\r", [identity.to_vec(), identity.to_vec()]);
    mock.expect(b"AG 1\r", b"AG 1,050\r");
    mock.expect(b"FQ 1\r", b"FQ 1,0446000000\r");
    let mut radio = Radio::new(mock);
    for line in ["AG 1,050", "AG 1"] {
        let response = radio.send_cat_line(&CatLine::new(line)?).await?;
        assert_eq!(
            response,
            Response::from_bytes(b"AG 1,050\r")?,
            "the reply is the one to the line: {line}"
        );
    }
    assert_eq!(radio.get_frequency(Band::B).await?.as_hz(), 446_000_000);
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
    mock.expect(b"AG 1\r", b"AG 1,100\r");
    mock.expect(b"AG 0,000\r", b"AG 0,000\r");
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
    use kenwood_tmd750::CatLine;
    use kenwood_tmd750::protocol::cat::Response;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"EB\r", b"EB 1\r");
    mock.expect(b"XX 7\r", b"XX 7\r");
    mock.expect(b"ZZ\r", b"?\r");
    mock.expect(b"YY\r", b"N\r");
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
    use kenwood_tmd750::{CatLine, ResetKind};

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
async fn a_reset_succeeds_when_the_link_ends_and_retires_the_connection() -> TestResult {
    use kenwood_tmd750::{McpError, ResetKind};

    for (kind, line) in [
        (ResetKind::Vfo, b"SR 0\r"),
        (ResetKind::Partial, b"SR 1\r"),
        (ResetKind::Full, b"SR 2\r"),
    ] {
        for end_of_input in [true, false] {
            let mut mock = MockTransport::new();
            scripted_live_identity(&mut mock);
            if end_of_input {
                mock.expect_eof(line);
            } else {
                // With nothing queued the next read fails, as a read from an
                // unplugged serial port does.
                mock.expect(line, b"");
            }
            let mut radio = Radio::new(mock);
            radio.reset(kind).await?;
            let blocked = radio.identify().await;
            assert!(
                matches!(blocked, Err(Error::Mcp(McpError::ConnectionRetired))),
                "{blocked:?}"
            );
            radio.into_transport().assert_complete();
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_refused_reset_leaves_the_connection_usable() -> TestResult {
    use kenwood_tmd750::ResetKind;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"SR 0\r", b"?\r");
    mock.expect(b"SR 1\r", b"N\r");
    mock.expect(b"MD 0\r", b"MD 0,0\r");
    let mut radio = Radio::new(mock);
    let rejected = radio.reset(ResetKind::Vfo).await;
    assert!(
        matches!(
            rejected,
            Err(Error::Protocol(ProtocolError::Rejected {
                command: CommandName::Sr
            }))
        ),
        "{rejected:?}"
    );
    let unavailable = radio.reset(ResetKind::Partial).await;
    assert!(
        matches!(
            unavailable,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Sr
            }))
        ),
        "{unavailable:?}"
    );
    assert_eq!(radio.get_operating_mode(Band::A).await?, OperatingMode::Fm);
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_reset_with_an_unknown_outcome_is_an_error_and_blocks_the_connection() -> TestResult {
    use kenwood_tmd750::{McpError, ResetKind};
    use kenwood_transport::TransportError;

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect_hang(b"SR 0\r");
    let mut silent = Radio::new(mock);
    silent.set_timeout(std::time::Duration::from_millis(20));
    let timed_out = silent.reset(ResetKind::Vfo).await;
    assert!(
        matches!(
            timed_out,
            Err(Error::Timeout {
                operation: TimeoutOperation::Command(CommandName::Sr),
                ..
            })
        ),
        "{timed_out:?}"
    );

    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    let mut unwritten = Radio::new(mock);
    let failed = unwritten.reset(ResetKind::Vfo).await;
    assert!(
        matches!(failed, Err(Error::Transport(TransportError::Write(_)))),
        "an unscripted write fails, so no reset is claimed: {failed:?}"
    );

    for mut radio in [silent, unwritten] {
        let blocked = radio.identify().await;
        assert!(
            matches!(blocked, Err(Error::Mcp(McpError::RecoveryRequired))),
            "{blocked:?}"
        );
    }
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
    mock.expect(b"RT 261231235959\r", b"RT 261231235958\r");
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
async fn power_off_reports_the_firmware_rejection_of_ps_0() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(b"PS 0\r", b"?\r");
    let mut radio = Radio::new(mock);
    let result = radio.power_off().await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::Rejected {
                command: CommandName::Ps
            }))
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn receive_is_refused_while_programming_mode_is_uncertain() -> TestResult {
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect_partial_then_hang(b"0M PROGRAM\r", b"0");
    let mut radio = Radio::new(mock);
    radio.set_timeout(std::time::Duration::from_millis(20));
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

#[tokio::test]
async fn mcp_fill_page_and_region_send_z_and_verify_readback() -> TestResult {
    let page = Page::new(Address::new(0x5_1200)?, 256)?;
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(ENTER, b"0M\r");
    let mut fill_frame = Header::fill_request(page).to_vec();
    fill_frame.push(0xEE);
    mock.expect(&fill_frame, &[ACK]);
    mock.expect(&Header::read_request(page), read_reply(page, &[0xEE; 256]));
    mock.expect(&[ACK], &[ACK]);
    mock.expect(&[EXIT], &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    session.fill_page(page, 0xEE).await?;
    assert_eq!(session.journal().possibly_written, vec![page]);
    assert_eq!(session.journal().verified, vec![page]);
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn mcp_fill_region_fills_each_canonical_page_in_order() -> TestResult {
    let region = Region::new(0x5_1200, 0x5_1400)?;
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(ENTER, b"0M\r");
    for page in region.pages() {
        let mut fill_frame = Header::fill_request(page).to_vec();
        fill_frame.push(0xAA);
        mock.expect(&fill_frame, &[ACK]);
        mock.expect(&Header::read_request(page), read_reply(page, &[0xAA; 256]));
        mock.expect(&[ACK], &[ACK]);
    }
    mock.expect(&[EXIT], &[ACK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let mut progress = Vec::new();
    session
        .fill_region(region, 0xAA, |value| {
            progress.push((value.done, value.total));
        })
        .await?;
    assert_eq!(progress, vec![(1, 2), (2, 2)]);
    assert_eq!(session.journal().verified, region.pages());
    session.exit().await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn mcp_nak_is_reported_as_a_missing_acknowledgement() -> TestResult {
    let page = Page::new(Address::new(0x5_1200)?, 256)?;
    let mut mock = MockTransport::new();
    scripted_live_identity(&mut mock);
    mock.expect(ENTER, b"0M\r");
    let mut fill_frame = Header::fill_request(page).to_vec();
    fill_frame.push(0x00);
    mock.expect(&fill_frame, &[NAK]);
    let mut radio = Radio::new(mock);
    let mut session = radio.enter_mcp().await?;
    let result = session.fill_page(page, 0x00).await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ref error))
                if matches!(error, ProtocolError::MissingAck { byte, .. } if *byte == NAK)
                    && error.is_nak()
        ),
        "{result:?}"
    );
    Ok(())
}
