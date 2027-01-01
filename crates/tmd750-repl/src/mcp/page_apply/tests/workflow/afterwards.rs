//! What a write wants of the radio afterwards: its DV Gateway Mode, or no
//! answer at a port that the new settings have taken away.

use kenwood_tmd750::Setting;
use serde_json::json;

use super::*;
use crate::mcp::reconnect::SkipReason;

const OFF: &[u8] = b"GW 0\r";
const DIRECT: &[u8] = b"GW 1\r";
const TERMINAL: &[u8] = b"GW 2\r";

#[tokio::test(start_paused = true)]
async fn over_usb_a_write_works_in_every_gateway_mode() -> TestResult {
    let to = Afterwards::Mode;
    for (before, afterwards, after, succeeds) in [
        (DIRECT, Afterwards::SameMode, DIRECT, true),
        (TERMINAL, Afterwards::SameMode, TERMINAL, true),
        (TERMINAL, Afterwards::SameMode, OFF, false),
        (OFF, to(DvGatewayMode::Terminal), TERMINAL, true),
        (OFF, to(DvGatewayMode::Terminal), OFF, false),
        (TERMINAL, to(DvGatewayMode::Direct), DIRECT, true),
        (TERMINAL, to(DvGatewayMode::Off), OFF, true),
        (TERMINAL, to(DvGatewayMode::Off), TERMINAL, false),
    ] {
        let restarted = fresh_script(b"FV 1.02\r", after);
        let mut harness = Harness::build(false, panel_endpoint(), vec![restarted])?;
        harness.connection(0)?.mock = complete_script(&harness.pages, before);
        harness.afterwards = afterwards;
        let result = harness.run().await?;
        let mismatched = matches!(
            result.post_exit.outcome(),
            VerificationOutcome::Failed {
                stage: VerificationStage::GatewayMismatch,
                ..
            }
        );
        let case = format!(
            "{} {afterwards:?} {}",
            before.escape_ascii(),
            after.escape_ascii()
        );
        assert_eq!(result.succeeded(), succeeds, "{case}: {result:?}");
        assert_eq!(mismatched, !succeeds, "{case}: {result:?}");
        assert_eq!(result.verified_pages.len(), 3, "{case}");
        assert_released(&harness.events()?, 2);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_port_that_the_new_settings_take_is_not_asked() -> TestResult {
    let taken = Afterwards::PortTaken(Setting::DvGatewayMode);
    let mut harness = Harness::build(false, endpoint(), Vec::new())?;
    harness.afterwards = taken;
    let result = harness.run().await?;
    assert!(result.succeeded(), "{result:?}");
    assert_eq!(result.verified_pages.len(), 3);
    assert_eq!(
        serde_json::to_value(&result)?.pointer("/post_exit/outcome"),
        Some(&json!({"status": "skipped", "reason": "port_taken"}))
    );
    assert_released(&harness.events()?, 1);

    let mut harness = Harness::build(false, endpoint(), Vec::new())?;
    harness.afterwards = taken;
    harness.connection(0)?.fail_close = true;
    let result = harness.run().await?;
    assert!(!result.succeeded(), "a failure stays one: {result:?}");
    assert!(
        matches!(
            result.post_exit.outcome(),
            VerificationOutcome::Skipped {
                reason: SkipReason::OriginalCloseFailed
            }
        ),
        "{result:?}"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn over_native_bluetooth_the_radio_has_to_report_the_new_mode() -> TestResult {
    for (after, succeeds) in [(DIRECT, true), (OFF, false)] {
        let restarted = fresh_script(b"FV 1.02\r", after);
        let mut harness = Harness::build(false, endpoint(), vec![restarted])?;
        harness.afterwards = Afterwards::Mode(DvGatewayMode::Direct);
        let (result, _services) = harness.run_native().await?;
        assert_eq!(result.succeeded(), succeeds, "{result:?}");
        assert_eq!(
            serde_json::to_value(&result)?.pointer("/post_exit/required_gateway_mode"),
            Some(&json!({"state": "direct", "raw": 1}))
        );
        assert_released(&harness.events()?, 2);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn bluetooth_that_the_new_settings_turn_off_is_not_asked() -> TestResult {
    let mut harness = Harness::build(false, endpoint(), Vec::new())?;
    harness.afterwards = Afterwards::PortTaken(Setting::Bluetooth);
    let (result, services) = harness.run_native().await?;
    assert!(result.succeeded(), "{result:?}");
    assert_eq!(result.verified_pages.len(), 3);
    assert_eq!(services, [BluetoothService::SerialPort]);
    let report = serde_json::to_value(&result)?;
    assert_eq!(
        report.pointer("/post_exit/outcome"),
        Some(&json!({"status": "skipped", "reason": "port_taken"}))
    );
    assert_eq!(report.pointer("/post_exit/required_gateway_mode"), None);
    assert_released(&harness.events()?, 1);
    Ok(())
}

#[tokio::test]
async fn over_native_bluetooth_nothing_is_written_unless_the_gateway_is_off() -> TestResult {
    for (reply, mode) in [(DIRECT, "Direct"), (TERMINAL, "Terminal")] {
        let mut harness = Harness::new(false)?;
        harness.connection(0)?.mock = fresh_script(b"FV 1.02\r", reply);
        let (result, services) = harness.run_native().await?;
        assert!(!result.succeeded(), "{result:?}");
        assert_eq!(
            result.operation_error.map(|error| error.to_string()),
            Some(format!(
                "a write over this connection needs DV Gateway Mode Off (Menu 650); the radio \
                 reports {mode}"
            ))
        );
        assert!(
            matches!(result.exit, ExitDisposition::NotEntered),
            "{:?}",
            result.exit
        );
        assert_eq!(services, [BluetoothService::SerialPort]);
        assert_released(&harness.events()?, 1);
    }
    Ok(())
}
