//! Integration tests for established CAT, MCP channel-storage, and radio-menu
//! validation boundaries.
//!
//! These tests verify the exact accept/reject boundaries for each validated
//! type and keep every public constructor aligned with its documented domain.

use kenwood_thd75::error::ValidationError;
use kenwood_thd75::types::*;

// Deps visible to every kenwood-thd75 test target but unused here.
// Acknowledged so `unused_crate_dependencies` stays silent without
// weakening the lint. (`::aprs` is needed because the `types::*` glob
// shadows the bare crate name.)
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_card as _;
use kenwood_schema as _;
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use nmea_codec as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio as _;
use tokio_serial as _;
use tracing as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type BoxErr = Box<dyn std::error::Error>;

// ============================================================================
// 1. Boundary tests: exact boundary for each validated type
// ============================================================================

#[test]
fn tone_code_boundary() {
    assert_eq!(ToneCode::MAX, 50, "indices 0-49 plus 1750 Hz burst");
    assert!(
        ToneCode::new(ToneCode::MAX).is_ok(),
        "50 is the 1750 Hz tone burst"
    );
    assert!(
        ToneCode::new(ToneCode::MAX + 1).is_err(),
        "51 must be rejected"
    );
}

#[test]
fn ctcss_code_boundary() {
    assert_eq!(CtcssCode::MAX, 49, "decoder table indices 0-49");
    assert!(
        CtcssCode::new(CtcssCode::MAX).is_ok(),
        "49 is the last CTCSS tone"
    );
    assert!(
        CtcssCode::new(CtcssCode::MAX + 1).is_err(),
        "50 must be rejected"
    );
}

#[test]
fn band_boundary() {
    assert_eq!(Band::COUNT, 2, "CAT selects only receiver bands A and B");
    assert!(
        Band::try_from(Band::COUNT - 1).is_ok(),
        "1 is the last valid band"
    );
    assert!(Band::try_from(Band::COUNT).is_err(), "2 must be rejected");
}

#[test]
fn operating_mode_boundary() {
    assert_eq!(
        OperatingMode::COUNT,
        10,
        "established MD read domain is 0-9"
    );
    assert!(OperatingMode::try_from(7u8).is_ok(), "7 (DR) is valid");
    assert!(OperatingMode::try_from(8u8).is_ok(), "8 (WFM) is valid");
    assert!(
        OperatingMode::try_from(OperatingMode::COUNT - 1).is_ok(),
        "9 (CW-R) is valid"
    );
    assert!(
        OperatingMode::try_from(OperatingMode::COUNT).is_err(),
        "10 must be rejected"
    );
}

#[test]
fn power_level_boundary() {
    assert_eq!(PowerLevel::COUNT, 4, "spec: KI4LAX PC command");
    assert!(
        PowerLevel::try_from(PowerLevel::COUNT - 1).is_ok(),
        "3 (ExtraLow) is the last valid power level"
    );
    assert!(
        PowerLevel::try_from(PowerLevel::COUNT).is_err(),
        "4 must be rejected"
    );
}

#[test]
fn tone_mode_boundary() {
    assert_eq!(ToneMode::COUNT, 5, "Off plus four one-hot signaling modes");
    assert_eq!(ToneMode::ALL.map(u8::from), [0, 8, 4, 2, 1]);
    for raw in [0, 1, 2, 4, 8] {
        assert!(
            ToneMode::try_from(raw).is_ok(),
            "{raw} is a valid tone mode"
        );
    }
    for raw in [3, 5, 6, 7, 9, 15] {
        assert!(ToneMode::try_from(raw).is_err(), "{raw} is not one-hot");
    }
}

#[test]
fn shift_direction_boundary() {
    assert_eq!(ShiftDirection::COUNT, 4);
    assert!(
        ShiftDirection::try_from(ShiftDirection::Minus7Point6MHz as u8).is_ok(),
        "3 is the dedicated -7.6 MHz shift"
    );
    assert!(
        ShiftDirection::try_from(ShiftDirection::COUNT).is_err(),
        "4 is the separate split flag, not a shift value"
    );
}

#[test]
fn step_size_boundary() {
    assert_eq!(StepSize::COUNT, 12, "spec: KI4LAX TABLE C");
    assert!(
        StepSize::try_from(StepSize::COUNT - 1).is_ok(),
        "11 (100kHz) is the last valid step size"
    );
    assert!(
        StepSize::try_from(StepSize::COUNT).is_err(),
        "12 must be rejected"
    );
}

#[test]
fn channel_urcall_length_boundary() {
    assert!(
        DstarCallsign::new("12345678").is_ok(),
        "8-byte URCALL must be accepted"
    );
    assert!(
        DstarCallsign::new("123456789").is_err(),
        "9-byte URCALL must be rejected"
    );
}

#[test]
fn dcs_code_index_boundary() {
    assert_eq!(DcsCode::MAX, 103, "spec: KI4LAX TABLE B");
    assert!(
        DcsCode::new(DcsCode::MAX).is_ok(),
        "103 is the last valid DCS index"
    );
    assert!(
        DcsCode::new(DcsCode::MAX + 1).is_err(),
        "104 must be rejected"
    );
}

// ============================================================================
// 2. Full-range exhaustive tests
// ============================================================================

#[test]
fn band_full_valid_range() -> TestResult {
    for i in 0u8..Band::COUNT {
        let val = Band::try_from(i)?;
        assert_eq!(u8::from(val), i, "Band round-trip failed at {i}");
    }
    for i in Band::COUNT..=255 {
        assert!(Band::try_from(i).is_err(), "Band({i}) should be invalid");
    }
    Ok(())
}

#[test]
fn operating_mode_full_valid_range() -> TestResult {
    for i in 0u8..OperatingMode::COUNT {
        let val = OperatingMode::try_from(i)?;
        assert_eq!(u8::from(val), i, "OperatingMode round-trip failed at {i}");
    }
    for i in OperatingMode::COUNT..=255 {
        assert!(
            OperatingMode::try_from(i).is_err(),
            "OperatingMode({i}) should be invalid"
        );
    }
    Ok(())
}

// ============================================================================
// 3. Boundary tests for additional validated types
// ============================================================================

#[test]
fn squelch_level_boundary() {
    assert_eq!(SquelchLevel::COUNT, 7, "spec: KI4LAX SQ (0-6)");
    assert!(
        SquelchLevel::new(SquelchLevel::COUNT - 1).is_ok(),
        "6 is max"
    );
    assert!(
        SquelchLevel::new(SquelchLevel::COUNT).is_err(),
        "7 must be rejected"
    );
}

#[test]
fn smeter_reading_boundary() {
    assert_eq!(SMeterReading::COUNT, 6, "spec: KI4LAX SM (0-5)");
    assert!(
        SMeterReading::new(SMeterReading::COUNT - 1).is_ok(),
        "5 is max"
    );
    assert!(
        SMeterReading::new(SMeterReading::COUNT).is_err(),
        "6 must be rejected"
    );
}

#[test]
fn tuning_mode_boundary() {
    assert_eq!(TuningMode::COUNT, 4, "established VM domain is 0-3");
    assert!(
        TuningMode::try_from(TuningMode::COUNT - 1).is_ok(),
        "3 is max"
    );
    assert!(
        TuningMode::try_from(TuningMode::COUNT).is_err(),
        "4 must be rejected"
    );
}

#[test]
fn filter_mode_boundary() {
    assert_eq!(FilterMode::COUNT, 3, "spec: KI4LAX SH");
    assert!(
        FilterMode::try_from(FilterMode::COUNT - 1).is_ok(),
        "2 is max"
    );
    assert!(
        FilterMode::try_from(FilterMode::COUNT).is_err(),
        "3 must be rejected"
    );
}

#[test]
fn battery_level_boundary() {
    assert_eq!(
        BatteryLevel::COUNT,
        6,
        "BL domain is 0-5; meaning of raw 5 is unqualified"
    );
    assert!(
        BatteryLevel::try_from(BatteryLevel::COUNT - 1).is_ok(),
        "5 is max"
    );
    assert!(
        BatteryLevel::try_from(BatteryLevel::COUNT).is_err(),
        "6 must be rejected"
    );
}

#[test]
fn vox_gain_boundary() {
    assert_eq!(VoxGain::MAX, 9, "spec: User Manual Menu 151");
    assert!(VoxGain::new(VoxGain::MAX).is_ok(), "9 is max");
    assert!(
        VoxGain::new(VoxGain::MAX + 1).is_err(),
        "10 must be rejected"
    );
}

#[test]
fn vox_delay_boundary() {
    assert_eq!(VoxDelay::MAX, 6, "CAT/MCP raw domain is 0-6");
    assert!(VoxDelay::new(VoxDelay::MAX).is_ok(), "6 is max");
    assert!(
        VoxDelay::new(VoxDelay::MAX + 1).is_err(),
        "7 must be rejected"
    );
}

#[test]
fn packet_data_rate_boundary() {
    assert_eq!(
        PacketDataRate::COUNT,
        2,
        "AS and KISS hardware-rate domain is 0-1"
    );
    assert!(
        PacketDataRate::try_from(PacketDataRate::COUNT - 1).is_ok(),
        "1 is max"
    );
    assert!(
        PacketDataRate::try_from(PacketDataRate::COUNT).is_err(),
        "2 must be rejected"
    );
}

#[test]
fn tnc_data_band_boundary() {
    assert_eq!(TncDataBand::COUNT, 2, "TN data-band domain is 0-1");
    assert!(matches!(TncDataBand::try_from(0), Ok(TncDataBand::A)));
    assert!(matches!(TncDataBand::try_from(1), Ok(TncDataBand::B)));
    assert!(TncDataBand::try_from(2).is_err(), "raw 2 must fail closed");
    assert!(TncDataBand::try_from(3).is_err(), "raw 3 must fail closed");
}

#[test]
fn beacon_mode_boundary() {
    assert_eq!(BeaconMode::COUNT, 4, "PT domain is 0-3");
    assert!(
        BeaconMode::try_from(BeaconMode::COUNT - 1).is_ok(),
        "3 is max"
    );
    assert!(
        BeaconMode::try_from(BeaconMode::COUNT).is_err(),
        "4 must be rejected"
    );
}

#[test]
fn dstar_slot_boundary() {
    assert_eq!(DstarSlot::MIN, 1, "spec: User Manual D-STAR");
    assert_eq!(DstarSlot::MAX, 6, "spec: User Manual D-STAR");
    assert!(
        DstarSlot::new(DstarSlot::MIN - 1).is_err(),
        "0 must be rejected (min is 1)"
    );
    assert!(DstarSlot::new(DstarSlot::MIN).is_ok(), "1 is min");
    assert!(DstarSlot::new(DstarSlot::MAX).is_ok(), "6 is max");
    assert!(
        DstarSlot::new(DstarSlot::MAX + 1).is_err(),
        "7 must be rejected"
    );
}

#[test]
fn detect_output_mode_boundary() {
    assert_eq!(UsbAudioOutput::COUNT, 3, "IO domain is 0-2");
    assert!(
        UsbAudioOutput::try_from(UsbAudioOutput::COUNT - 1).is_ok(),
        "2 is max"
    );
    assert!(
        UsbAudioOutput::try_from(UsbAudioOutput::COUNT).is_err(),
        "3 must be rejected"
    );
}

#[test]
fn dv_gateway_mode_boundary() {
    assert_eq!(DvGatewayMode::COUNT, 2, "GW/MCP domain is 0-1");
    assert!(
        DvGatewayMode::try_from(DvGatewayMode::COUNT - 1).is_ok(),
        "1 is max"
    );
    assert!(
        DvGatewayMode::try_from(DvGatewayMode::COUNT).is_err(),
        "2 must be rejected"
    );
}

#[test]
fn tnc_mode_boundary() {
    assert_eq!(TncMode::COUNT, 4, "verified TNC mode domain is 0-3");
    assert!(TncMode::try_from(TncMode::COUNT - 1).is_ok(), "3 is max");
    assert!(
        TncMode::try_from(TncMode::COUNT).is_err(),
        "4 must be rejected"
    );
}

#[test]
fn gps_radio_mode_boundary() {
    assert_eq!(GpsRadioMode::COUNT, 2, "GM domain is 0-1");
    assert!(
        GpsRadioMode::try_from(GpsRadioMode::COUNT - 1).is_ok(),
        "1 is max"
    );
    assert!(
        GpsRadioMode::try_from(GpsRadioMode::COUNT).is_err(),
        "2 must be rejected"
    );
}

#[test]
fn filter_width_index_ssb_boundary() {
    assert!(
        FilterWidthIndex::new(FilterMode::Ssb, 4).is_ok(),
        "4 is max for SSB"
    );
    assert!(
        FilterWidthIndex::new(FilterMode::Ssb, 5).is_err(),
        "5 must be rejected for SSB"
    );
}

#[test]
fn filter_width_index_am_boundary() {
    assert!(
        FilterWidthIndex::new(FilterMode::Am, 3).is_ok(),
        "3 is max for AM"
    );
    assert!(
        FilterWidthIndex::new(FilterMode::Am, 4).is_err(),
        "4 must be rejected for AM"
    );
}

#[test]
fn fine_step_boundary() {
    assert_eq!(FineStep::COUNT, 4, "spec: KI4LAX TABLE E");
    assert!(FineStep::try_from(FineStep::COUNT - 1).is_ok(), "3 is max");
    assert!(
        FineStep::try_from(FineStep::COUNT).is_err(),
        "4 must be rejected"
    );
}

#[test]
fn key_lock_selection_boundary() {
    assert_eq!(KeyLockSelection::COUNT, 4, "spec: MCP-D75 Menu 960");
    assert!(
        KeyLockSelection::try_from(KeyLockSelection::COUNT - 1).is_ok(),
        "3 is the final two-bit combination"
    );
    assert!(
        KeyLockSelection::try_from(KeyLockSelection::COUNT).is_err(),
        "unknown lock bits must be rejected"
    );
}

#[test]
fn cross_tone_type_boundary() {
    assert_eq!(CrossToneType::COUNT, 4, "spec: User Manual Chapter 10");
    assert!(
        CrossToneType::try_from(CrossToneType::COUNT - 1).is_ok(),
        "3 is max"
    );
    assert!(
        CrossToneType::try_from(CrossToneType::COUNT).is_err(),
        "4 must be rejected"
    );
}

#[test]
fn digital_squelch_type_boundary() {
    assert_eq!(DigitalSquelchType::COUNT, 3, "spec: KI4LAX FO field T");
    assert!(
        DigitalSquelchType::try_from(DigitalSquelchType::COUNT - 1).is_ok(),
        "2 is max"
    );
    assert!(
        DigitalSquelchType::try_from(DigitalSquelchType::COUNT).is_err(),
        "3 must be rejected"
    );
}

#[test]
fn memory_mode_boundary() {
    assert_eq!(ChannelMode::COUNT, 9, "FO/ME and stored modes 0-8");
    assert!(ChannelMode::try_from(8).is_ok(), "8 is WFM");
    assert!(ChannelMode::try_from(ChannelMode::COUNT).is_err());
}

#[test]
fn scan_resume_method_boundary() {
    assert_eq!(ScanResumeMethod::COUNT, 3, "spec: User Manual Menu 130/131");
    assert!(
        ScanResumeMethod::try_from(ScanResumeMethod::COUNT - 1).is_ok(),
        "2 is max"
    );
    assert!(
        ScanResumeMethod::try_from(ScanResumeMethod::COUNT).is_err(),
        "3 must be rejected"
    );
}

#[test]
fn cw_pitch_boundary() {
    assert!(CwPitch::new(400).is_ok(), "400 is min");
    assert!(CwPitch::new(1000).is_ok(), "1000 is max");
    assert!(CwPitch::new(399).is_err(), "399 must be rejected");
    assert!(CwPitch::new(1001).is_err(), "1001 must be rejected");
    assert!(
        CwPitch::new(450).is_err(),
        "450 must be rejected (not on 100 Hz step)"
    );
}

// ============================================================================
// 4. Error variant tests
// ============================================================================

#[test]
fn all_validation_error_variants_display() {
    let variants: Vec<ValidationError> = vec![
        ValidationError::SettingOutOfRange {
            name: "tone code",
            value: 99,
            detail: "must be 0-50",
        },
        ValidationError::IntegerOutOfRange {
            name: "stored channel receive frequency",
            value: 0,
            detail: "must be 1-4,294,967,294 Hz",
        },
    ];
    for (i, variant) in variants.iter().enumerate() {
        let msg = variant.to_string();
        assert!(
            !msg.is_empty(),
            "ValidationError variant {i} has empty display"
        );
        assert!(
            msg.contains("99") || msg.contains('0'),
            "ValidationError variant {i} must include the rejected value: {msg}"
        );
    }
}

// ============================================================================
// 5. Round-trip tests: channel/tone types
// ============================================================================

/// Verify `TryFrom<u8>` -> `From<T>` -> `u8` round-trip for a range.
fn assert_try_from_round_trip<T>(range: std::ops::Range<u8>, name: &str) -> Result<(), BoxErr>
where
    T: TryFrom<u8> + Copy,
    u8: From<T>,
    <T as TryFrom<u8>>::Error: std::fmt::Debug,
{
    for i in range {
        let val = T::try_from(i)
            .map_err(|e| -> BoxErr { format!("{name}({i}) should be valid: {e:?}").into() })?;
        assert_eq!(u8::from(val), i, "{name} round-trip failed for {i}");
    }
    Ok(())
}

/// Verify `TryFrom<u8>` -> `From<T>` -> `u8` round-trip for an inclusive range.
fn assert_try_from_round_trip_inclusive<T>(
    range: std::ops::RangeInclusive<u8>,
    name: &str,
) -> Result<(), BoxErr>
where
    T: TryFrom<u8> + Copy,
    u8: From<T>,
    <T as TryFrom<u8>>::Error: std::fmt::Debug,
{
    for i in range {
        let val = T::try_from(i)
            .map_err(|e| -> BoxErr { format!("{name}({i}) should be valid: {e:?}").into() })?;
        assert_eq!(u8::from(val), i, "{name} round-trip failed for {i}");
    }
    Ok(())
}

#[test]
fn channel_enum_types_round_trip() -> TestResult {
    assert_try_from_round_trip::<Band>(0..Band::COUNT, "Band")?;
    assert_try_from_round_trip::<OperatingMode>(0..OperatingMode::COUNT, "OperatingMode")?;
    assert_try_from_round_trip::<PowerLevel>(0..PowerLevel::COUNT, "PowerLevel")?;
    for tone_mode in ToneMode::ALL {
        let raw = u8::from(tone_mode);
        assert_eq!(ToneMode::try_from(raw)?, tone_mode);
    }
    assert_try_from_round_trip::<ShiftDirection>(0..ShiftDirection::COUNT, "ShiftDirection")?;
    assert_try_from_round_trip::<StepSize>(0..StepSize::COUNT, "StepSize")?;
    assert_try_from_round_trip::<CrossToneType>(0..CrossToneType::COUNT, "CrossToneType")?;
    assert_try_from_round_trip::<ChannelByte0eBits3To2>(
        0..ChannelByte0eBits3To2::COUNT,
        "ChannelByte0eBits3To2",
    )?;
    assert_try_from_round_trip::<DigitalSquelchType>(
        0..DigitalSquelchType::COUNT,
        "DigitalSquelchType",
    )?;
    assert_try_from_round_trip::<FineStep>(0..FineStep::COUNT, "FineStep")?;
    assert_try_from_round_trip::<ChannelMode>(0..ChannelMode::COUNT, "ChannelMode")?;
    assert_try_from_round_trip_inclusive::<ToneCode>(0..=ToneCode::MAX, "ToneCode")?;
    assert_try_from_round_trip_inclusive::<CtcssCode>(0..=CtcssCode::MAX, "CtcssCode")?;
    assert_try_from_round_trip_inclusive::<DcsCode>(0..=DcsCode::MAX, "DcsCode")?;
    Ok(())
}

// ============================================================================
// 6. Round-trip tests: radio parameter types
// ============================================================================

#[test]
fn radio_param_types_round_trip() -> TestResult {
    assert_try_from_round_trip_inclusive::<AfGainLevel>(0..=AfGainLevel::MAX, "AfGainLevel")?;
    assert_try_from_round_trip::<SquelchLevel>(0..SquelchLevel::COUNT, "SquelchLevel")?;
    assert_try_from_round_trip::<SMeterReading>(0..SMeterReading::COUNT, "SMeterReading")?;
    assert_try_from_round_trip::<TuningMode>(0..TuningMode::COUNT, "TuningMode")?;
    assert_try_from_round_trip::<FilterMode>(0..FilterMode::COUNT, "FilterMode")?;
    assert_try_from_round_trip::<BatteryLevel>(0..BatteryLevel::COUNT, "BatteryLevel")?;
    assert_try_from_round_trip_inclusive::<VoxGain>(0..=VoxGain::MAX, "VoxGain")?;
    assert_try_from_round_trip_inclusive::<VoxDelay>(0..=VoxDelay::MAX, "VoxDelay")?;
    assert_try_from_round_trip::<PacketDataRate>(0..PacketDataRate::COUNT, "PacketDataRate")?;
    assert_try_from_round_trip::<BeaconMode>(0..BeaconMode::COUNT, "BeaconMode")?;
    assert_try_from_round_trip::<MyPositionSelection>(
        0..MyPositionSelection::COUNT,
        "MyPositionSelection",
    )?;
    assert_try_from_round_trip::<BacklightControl>(0..BacklightControl::COUNT, "BacklightControl")?;
    assert_try_from_round_trip::<UsbAudioOutput>(0..UsbAudioOutput::COUNT, "UsbAudioOutput")?;
    assert_try_from_round_trip::<DvGatewayMode>(0..DvGatewayMode::COUNT, "DvGatewayMode")?;
    assert_try_from_round_trip::<TncMode>(0..TncMode::COUNT, "TncMode")?;
    assert_try_from_round_trip::<GpsRadioMode>(0..GpsRadioMode::COUNT, "GpsRadioMode")?;
    assert_try_from_round_trip::<KeyLockSelection>(0..KeyLockSelection::COUNT, "KeyLockSelection")?;
    // DstarSlot starts at 1
    for i in DstarSlot::MIN..=DstarSlot::MAX {
        let val = DstarSlot::new(i)?;
        assert_eq!(u8::from(val), i, "DstarSlot round-trip failed for {i}");
    }

    // ScanResumeMethod uses from_raw/to_raw
    for i in 0u8..ScanResumeMethod::COUNT {
        let val = ScanResumeMethod::from_raw(i).ok_or_else(|| -> BoxErr {
            format!("ScanResumeMethod::from_raw({i}) returned None").into()
        })?;
        assert_eq!(
            val.as_raw(),
            i,
            "ScanResumeMethod round-trip failed for {i}"
        );
    }
    Ok(())
}
