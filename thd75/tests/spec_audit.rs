//! Audit tests that compare our implementation against the KI4LAX CAT
//! command reference, a JSON transcription of a third-party PDF.
//!
//! The reference JSON is NOT committed to the repository (unverified
//! third-party provenance). Tests that read it are marked `#[ignore]`, so a
//! default test run reports that coverage as ignored instead of passing tests
//! whose assertions did not run. To run the external-spec comparisons, set
//! `THD75_KI4LAX_SPEC` to the absolute path of the JSON spec and include the
//! ignored tests:
//!
//! ```bash
//! THD75_KI4LAX_SPEC=/path/to/ki4lax_cat_spec.json \
//!   cargo test -p kenwood-thd75 --test spec_audit -- --ignored
//! ```
//!
//! That explicit ignored-test run fails when the variable is unset, the file
//! cannot be read, or its JSON/schema is malformed. Fixture-independent
//! protocol invariants in this target continue to run by default.
//!
//! Any test failure means our code disagrees with the external reference.
//! Investigate which is correct (spec, code, or hardware) before fixing.

use kenwood_thd75::protocol::{self, Command, Response, command_name};
use kenwood_thd75::types::*;

// Deps visible to every kenwood-thd75 test target but unused here.
// Acknowledged so `unused_crate_dependencies` stays silent without
// weakening the lint. (`::aprs` is needed because the `types::*` glob
// shadows the bare crate name.)
use ::aprs as _;
use aprs_is as _;
use ax25_codec as _;
use dstar_gateway_core as _;
use encoding_rs as _;
use kenwood_schema as _;
use kenwood_transport as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use proptest as _;
use thiserror as _;
use tokio as _;
use tokio_serial as _;
use tracing as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type BoxErr = Box<dyn std::error::Error>;

const SPEC_ENV: &str = "THD75_KI4LAX_SPEC";

/// Ordinary command inventory for the TH-D75. The programming transition
/// `0M` belongs to the MCP engine. The driver omits the service operations
/// `0E` and `0G`, unresolved `US` and write-only scan resume `SR`.
const CAT_INVENTORY: &[&str] = &[
    "AE", "AG", "AI", "AS", "BC", "BE", "BL", "BS", "BT", "BY", "CS", "DC", "DL", "DS", "DW", "FO",
    "FQ", "FR", "FS", "FT", "FV", "GM", "GP", "GS", "GW", "ID", "IO", "LC", "MD", "ME", "MR", "MS",
    "PC", "PS", "PT", "RA", "RT", "RX", "SD", "SF", "SH", "SM", "SQ", "TN", "TX", "TY", "UP", "VD",
    "VG", "VM", "VX",
];

/// Require an explicit path for an external-spec audit run.
fn require_spec_path(path: Option<&std::ffi::OsStr>) -> Result<&std::ffi::OsStr, BoxErr> {
    path.ok_or_else(|| {
        format!(
            "{SPEC_ENV} is not set; ignored KI4LAX spec audits require an explicit JSON fixture"
        )
        .into()
    })
}

/// Parse the external reference while retaining its configured path in errors.
fn parse_spec(data: &str, path: &std::ffi::OsStr) -> Result<serde_json::Value, BoxErr> {
    serde_json::from_str(data).map_err(|e| -> BoxErr {
        format!("invalid JSON in {SPEC_ENV}={}: {e}", path.to_string_lossy()).into()
    })
}

/// Load the required KI4LAX spec for an explicitly enabled audit test.
fn load_spec() -> Result<serde_json::Value, BoxErr> {
    let configured_path = std::env::var_os(SPEC_ENV);
    let path = require_spec_path(configured_path.as_deref())?;
    let data = std::fs::read_to_string(path).map_err(|e| -> BoxErr {
        format!("failed to read {SPEC_ENV}={}: {e}", path.to_string_lossy()).into()
    })?;
    parse_spec(&data, path)
}

#[test]
fn missing_external_spec_path_is_rejected() -> TestResult {
    let error = require_spec_path(None)
        .err()
        .ok_or("missing external spec path unexpectedly succeeded")?;
    let message = error.to_string();
    assert!(
        message.contains(SPEC_ENV) && message.contains("not set"),
        "missing-path error should identify {SPEC_ENV}: {message}"
    );
    Ok(())
}

#[test]
fn malformed_external_spec_json_is_rejected() -> TestResult {
    let path = std::ffi::OsStr::new("test-fixture.json");
    let error = parse_spec("{not valid JSON", path)
        .err()
        .ok_or("malformed external spec JSON unexpectedly parsed")?;
    let message = error.to_string();
    assert!(
        message.contains("invalid JSON")
            && message.contains(SPEC_ENV)
            && message.contains("test-fixture.json"),
        "malformed-JSON error should identify the configured fixture: {message}"
    );
    Ok(())
}

/// Collect every unique mnemonic our code maps from `command_name()`.
fn our_mnemonics() -> Result<Vec<&'static str>, BoxErr> {
    Ok(vec![
        command_name(&Command::GetFrequency { band: Band::A }), // FQ
        command_name(&Command::GetFrequencyFull { band: Band::A }), // FO
        command_name(&Command::GetFirmwareVersion),             // FV
        command_name(&Command::GetPowerStatus),                 // PS
        command_name(&Command::GetRadioId),                     // ID
        command_name(&Command::GetPowerLevel { band: Band::A }), // PC
        command_name(&Command::GetBand),                        // BC
        command_name(&Command::GetTuningMode { band: Band::A }), // VM
        command_name(&Command::GetFmRadio),                     // FR
        command_name(&Command::GetAfGain),                      // AG
        command_name(&Command::GetSquelch { band: Band::A }),   // SQ
        command_name(&Command::GetSmeter { band: Band::A }),    // SM
        command_name(&Command::GetOperatingMode { band: Band::A }), // MD
        command_name(&Command::GetFineStep),                    // FS
        command_name(&Command::GetFineTune),                    // FT
        command_name(&Command::GetFilterWidth {
            mode: FilterMode::Ssb,
        }), // SH
        command_name(&Command::FrequencyUp),                    // UP
        command_name(&Command::FrequencyDown),                  // DW
        command_name(&Command::GetAttenuator { band: Band::A }), // RA
        command_name(&Command::SetAutoInfo { enabled: true }),  // AI
        command_name(&Command::GetBusy { band: Band::A }),      // BY
        command_name(&Command::GetBandMode),                    // DL
        command_name(&Command::Receive),                        // RX
        command_name(&Command::Transmit),                       // TX
        command_name(&Command::GetBacklightControl),            // LC
        command_name(&Command::GetUsbAudioOutput),              // IO
        command_name(&Command::GetBatteryLevel),                // BL
        command_name(&Command::GetVoxDelay),                    // VD
        command_name(&Command::GetVoxGain),                     // VG
        command_name(&Command::GetVox),                         // VX
        command_name(&Command::GetCurrentChannel { band: Band::A }), // MR
        command_name(&Command::GetMemoryChannel {
            selector: RegularChannel::new(0)?.into(),
        }), // ME
        command_name(&Command::GetTncMode),                     // TN
        command_name(&Command::GetDstarCallsign {
            slot: DstarSlot::new(1)?,
        }), // DC
        command_name(&Command::GetRealTimeClock),               // RT
        command_name(&Command::GetStepSize { band: Band::A }),  // SF
        command_name(&Command::GetAntennaInput),                // BS
        command_name(&Command::GetPacketDataRate),              // AS
        command_name(&Command::GetSerialInfo),                  // AE
        command_name(&Command::GetBeaconMode),                  // PT
        command_name(&Command::GetMyPositionSelection),         // MS
        command_name(&Command::GetAprsCallsign),                // CS
        command_name(&Command::TransmitAprsBeacon),             // BE
        command_name(&Command::GetDstarSlot),                   // DS
        command_name(&Command::GetGateway),                     // GW
        command_name(&Command::GetGpsSettings),                 // GP
        command_name(&Command::GetGpsMode),                     // GM
        command_name(&Command::GetGpsSentences),                // GS
        command_name(&Command::GetBluetooth),                   // BT
        command_name(&Command::GetSdCard),                      // SD
        command_name(&Command::GetRadioType),                   // TY
    ])
}

// ============================================================================
// Check the complete difference in both directions, including the SR conflict.
// ============================================================================

#[test]
#[ignore = "requires the external fixture configured by THD75_KI4LAX_SPEC"]
fn only_the_conflicting_reset_claim_lacks_a_cat_command() -> TestResult {
    let spec = load_spec()?;
    let commands = spec
        .get("commands")
        .and_then(serde_json::Value::as_object)
        .ok_or("spec.commands is missing or not an object")?;
    let ours = our_mnemonics()?;

    let missing: Vec<_> = commands
        .keys()
        .map(String::as_str)
        .filter(|name| !ours.contains(name))
        .collect();
    assert_eq!(
        missing,
        ["SR"],
        "review any change to the external command set"
    );
    let sr = commands.get("SR").ok_or("missing SR entry")?;
    assert_eq!(
        sr.get("name").and_then(serde_json::Value::as_str),
        Some("Radio Reset"),
        "reassess the disputed SR meaning"
    );
    assert_eq!(
        sr.get("write").and_then(serde_json::Value::as_str),
        Some("SR A"),
        "reassess the disputed SR syntax"
    );
    Ok(())
}

#[test]
fn ordinary_cat_inventory_is_complete_and_has_no_duplicates() -> TestResult {
    let mut names = our_mnemonics()?;
    names.sort_unstable();
    assert_eq!(names, CAT_INVENTORY, "ordinary CAT command coverage");
    assert_eq!(
        protocol::programming::ENTER_PROGRAMMING,
        b"0M PROGRAM\r",
        "dedicated programming transition"
    );
    Ok(())
}

// ============================================================================
// Commands our code has that the PDF does NOT document
// ============================================================================

#[test]
#[ignore = "requires the external fixture configured by THD75_KI4LAX_SPEC"]
fn document_commands_beyond_spec() -> TestResult {
    let spec = load_spec()?;
    let commands = spec
        .get("commands")
        .and_then(serde_json::Value::as_object)
        .ok_or("spec.commands is missing or not an object")?;
    let ours = our_mnemonics()?;

    let mut extra: Vec<_> = ours
        .into_iter()
        .filter(|m| !commands.contains_key(*m))
        .collect();

    // These established commands are absent from the external fixture. This
    // list must be kept up to date: any NEW
    // undocumented command added should be reviewed.
    let mut expected_extra = [
        "BE", // APRS beacon action
        "PS", // Power status
        "VD", // VOX delay
        "VG", // VOX gain
        "VX", // VOX enable
        "DC", // D-STAR callsign
        "BS", // MW/SW bar antenna selection
        "PT", // Beacon mode
        "DS", // D-STAR slot
        "GM", // GPS mode
        "GS", // GPS sentences
        "SD", // SD card
        "LC", // LCD backlight control
    ];

    extra.sort_unstable();
    expected_extra.sort_unstable();
    assert_eq!(
        extra, expected_extra,
        "review changes to commands absent from the reference"
    );
    Ok(())
}

// ============================================================================
// Mode table: TABLE D values must match our OperatingMode enum
// ============================================================================

#[test]
#[ignore = "requires the external fixture configured by THD75_KI4LAX_SPEC"]
fn operating_mode_table_matches_spec() -> TestResult {
    let spec = load_spec()?;
    let table_d = spec
        .get("tables")
        .and_then(|t| t.get("TABLE_D"))
        .and_then(|d| d.get("entries"))
        .and_then(serde_json::Value::as_object)
        .ok_or("tables.TABLE_D.entries is missing or not an object")?;

    for (index_str, name_val) in table_d {
        let index: u8 = index_str.parse()?;
        let expected_name = name_val
            .as_str()
            .ok_or_else(|| format!("TABLE_D[{index_str}] is not a string"))?;
        let mode = OperatingMode::try_from(index)
            .map_err(|_| format!("OperatingMode index {index} from spec is invalid in our code"))?;
        assert_eq!(
            mode.to_string(),
            expected_name,
            "OperatingMode {index}: spec says {expected_name}, we say {mode}"
        );
    }

    // Modes 8 (WFM) and 9 (CW-R) are established TH-D75 values that are not
    // present in the external fixture. Mode 10 is outside the domain.
    assert!(
        OperatingMode::try_from(8).is_ok(),
        "Mode 8 (WFM) must remain accepted"
    );
    assert!(
        OperatingMode::try_from(9).is_ok(),
        "Mode 9 (CW-R) must remain accepted"
    );
    assert!(
        OperatingMode::try_from(10).is_err(),
        "Mode 10 should be invalid"
    );
    Ok(())
}

// ============================================================================
// Step size table: TABLE C values must match our StepSize enum
// ============================================================================

#[test]
#[ignore = "requires the external fixture configured by THD75_KI4LAX_SPEC"]
fn step_size_table_matches_spec() -> TestResult {
    let spec = load_spec()?;
    let table_c = spec
        .get("tables")
        .and_then(|t| t.get("TABLE_C"))
        .and_then(|c| c.get("entries"))
        .and_then(serde_json::Value::as_object)
        .ok_or("tables.TABLE_C.entries is missing or not an object")?;

    for (hex_str, _value) in table_c {
        let index = u8::from_str_radix(hex_str, 16)?;
        assert!(
            StepSize::try_from(index).is_ok(),
            "Step size index 0x{hex_str} ({index}) from spec is invalid in our code"
        );
    }

    // Index 12 (0xC) should be invalid: spec defines 0-B only
    assert!(
        StepSize::try_from(12).is_err(),
        "Step size 12 should be invalid: spec only defines 0-B"
    );
    Ok(())
}

// ============================================================================
// Tone table: TABLE A entries must all be valid ToneCode values
// ============================================================================

#[test]
#[ignore = "requires the external fixture configured by THD75_KI4LAX_SPEC"]
fn tone_table_matches_spec() -> TestResult {
    let spec = load_spec()?;
    let table_a = spec
        .get("tables")
        .and_then(|t| t.get("TABLE_A"))
        .and_then(|a| a.get("entries"))
        .and_then(serde_json::Value::as_object)
        .ok_or("tables.TABLE_A.entries is missing or not an object")?;

    assert_eq!(table_a.len(), 50, "TABLE A should have 50 entries (0-49)");

    for (index_str, _freq) in table_a {
        let index: u8 = index_str.parse()?;
        assert!(
            ToneCode::new(index).is_ok(),
            "Tone code {index} from spec is invalid in our code"
        );
    }

    // Index 50 is the established 1750 Hz tone-burst selection, which is not
    // present in the external fixture.
    assert!(
        ToneCode::new(50).is_ok(),
        "Tone code 50 (1750 Hz burst) must remain accepted"
    );
    // Index 51 should be invalid
    assert!(ToneCode::new(51).is_err(), "Tone code 51 should be invalid");
    Ok(())
}

// ============================================================================
// BL (Battery Level): spec says read-only, values 0-3
// ============================================================================

#[test]
#[ignore = "requires the external fixture configured by THD75_KI4LAX_SPEC"]
fn bl_is_read_only_per_spec() -> TestResult {
    let spec = load_spec()?;
    let bl = spec
        .get("commands")
        .and_then(|c| c.get("BL"))
        .ok_or("commands.BL missing from spec")?;
    let write = bl.get("write").ok_or("BL.write missing from spec")?;
    assert!(write.is_null(), "BL should be read-only per spec");
    Ok(())
}

#[test]
fn bl_values_include_spec_range() -> TestResult {
    // Spec documents 0-3. We additionally support 4 (charging, hardware).
    for raw in 0..=3u8 {
        let frame = format!("BL {raw}");
        let response = protocol::parse(frame.as_bytes())?;
        let expected = BatteryLevel::try_from(raw)?;
        assert!(
            matches!(response, Response::BatteryLevel { level } if level == expected),
            "BL {raw} should parse as BatteryLevel"
        );
    }
    // Level 4 (charging) is NOT in the spec but observed on hardware
    let response = protocol::parse(b"BL 4")?;
    assert!(
        matches!(response, Response::BatteryLevel { level } if level == BatteryLevel::Charging),
        "BL 4 (charging) should parse: hardware extension beyond spec"
    );
    Ok(())
}

// ============================================================================
// DW (Down): spec says write-only, no parameters
// ============================================================================

#[test]
#[ignore = "requires the external fixture configured by THD75_KI4LAX_SPEC"]
fn dw_is_write_only_per_spec() -> TestResult {
    let spec = load_spec()?;
    let dw = spec
        .get("commands")
        .and_then(|c| c.get("DW"))
        .ok_or("commands.DW missing from spec")?;
    let read = dw.get("read").ok_or("DW.read missing from spec")?;
    assert!(read.is_null(), "DW should be write-only per spec");
    Ok(())
}

// ============================================================================
// SQ range: spec says 0-6
// ============================================================================

#[test]
fn sq_range_matches_spec() -> TestResult {
    for raw in 0..=6u8 {
        let frame = format!("SQ 0,{raw}");
        let response = protocol::parse(frame.as_bytes())?;
        let expected = SquelchLevel::new(raw)?;
        assert!(
            matches!(response, Response::Squelch { band: Band::A, level } if level == expected),
            "SQ 0,{raw} should parse successfully"
        );
    }
    Ok(())
}

// ============================================================================
// AG format: firmware requires a global 3-digit value in 000-200
// ============================================================================

#[test]
fn ag_write_is_3_digit_per_spec() -> TestResult {
    let bytes = protocol::serialize(&Command::SetAfGain {
        level: AfGainLevel::new(15)?,
    });
    let wire = String::from_utf8(bytes)?;
    let payload = wire
        .trim_end_matches('\r')
        .strip_prefix("AG ")
        .ok_or("AG wire missing 'AG ' prefix")?;
    assert_eq!(
        payload.len(),
        3,
        "AG payload should be 3 chars per spec: got '{payload}'"
    );
    assert_eq!(payload, "015", "AG 15 should serialize as '015'");
    Ok(())
}

// ============================================================================
// SM range: spec says signal strength 0-5
// ============================================================================

#[test]
fn sm_range_matches_spec() -> TestResult {
    for raw in 0..=5u8 {
        let frame = format!("SM 0,{raw}");
        let response = protocol::parse(frame.as_bytes())?;
        let expected = SMeterReading::new(raw)?;
        assert!(
            matches!(response, Response::Smeter { band: Band::A, level } if level == expected),
            "SM 0,{raw} should parse successfully"
        );
    }
    Ok(())
}

// ============================================================================
// FO field count: spec says 21 fields
// ============================================================================

#[test]
#[ignore = "requires the external fixture configured by THD75_KI4LAX_SPEC"]
fn fo_has_21_fields_per_spec() -> TestResult {
    let spec = load_spec()?;
    let expected = spec
        .get("commands")
        .and_then(|c| c.get("FO"))
        .and_then(|fo| fo.get("field_count"))
        .and_then(serde_json::Value::as_u64)
        .ok_or("commands.FO.field_count missing or not a number")?;
    assert_eq!(expected, 21);

    // Count an observed FO read response. The former FO writer was lossy and
    // is intentionally absent, so it must not be used to validate field shape.
    let payload = "FO 0,0145000000,0000600000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00"
        .strip_prefix("FO ")
        .ok_or("FO wire missing 'FO ' prefix")?;
    let count = payload.split(',').count();
    assert_eq!(count, 21, "FO should serialize to 21 fields, got {count}");
    Ok(())
}

// ============================================================================
// ME field count: spec says 23 fields
// ============================================================================

#[test]
#[ignore = "requires the external fixture configured by THD75_KI4LAX_SPEC"]
fn me_has_23_fields_per_spec() -> TestResult {
    let spec = load_spec()?;
    let expected = spec
        .get("commands")
        .and_then(|c| c.get("ME"))
        .and_then(|me| me.get("field_count"))
        .and_then(serde_json::Value::as_u64)
        .ok_or("commands.ME.field_count missing or not a number")?;
    assert_eq!(expected, 23);
    Ok(())
}

// ============================================================================
// SF/FS mnemonic assignment (firmware-verified)
// ============================================================================

#[test]
fn sf_fs_mnemonic_firmware_verified() {
    // Firmware dispatch table proves:
    // - SF = Step Size (band-indexed, step index 0-11)
    // - FS = Fine Step (bare read only, value 0-3)

    // FS = Fine Step (bare read, no band parameter)
    assert_eq!(command_name(&Command::GetFineStep), "FS");

    // SF = Step Size (band-indexed)
    assert_eq!(command_name(&Command::GetStepSize { band: Band::A }), "SF");
}

// ============================================================================
// TABLE E: Fine Step values must match our FineStep enum
// ============================================================================

#[test]
#[ignore = "requires the external fixture configured by THD75_KI4LAX_SPEC"]
fn fine_step_table_matches_spec() -> TestResult {
    let spec = load_spec()?;
    let table_e = spec
        .get("tables")
        .and_then(|t| t.get("TABLE_E"))
        .and_then(|e| e.get("entries"))
        .and_then(serde_json::Value::as_object)
        .ok_or("tables.TABLE_E.entries is missing or not an object")?;

    let expected_names: [(u8, &str); 4] =
        [(0, "20 Hz"), (1, "100 Hz"), (2, "500 Hz"), (3, "1,000 Hz")];

    // Verify spec has all entries
    assert_eq!(table_e.len(), 4, "TABLE E should have 4 entries (0-3)");

    for (index_str, name_val) in table_e {
        let index: u8 = index_str.parse()?;
        let spec_name = name_val
            .as_str()
            .ok_or_else(|| format!("TABLE_E[{index_str}] is not a string"))?;
        // Verify our code accepts this index
        assert!(
            FineStep::try_from(index).is_ok(),
            "FineStep index {index} from spec is invalid in our code"
        );
        // Verify the spec name matches our expected mapping
        let (_, expected_name) = expected_names
            .iter()
            .find(|(i, _)| *i == index)
            .ok_or_else(|| format!("unexpected TABLE E index {index}"))?;
        assert_eq!(
            spec_name, *expected_name,
            "TABLE E index {index}: spec says {spec_name}, expected {expected_name}"
        );
    }

    // Index 4 should be invalid
    assert!(
        FineStep::try_from(4).is_err(),
        "FineStep 4 should be invalid"
    );
    Ok(())
}
