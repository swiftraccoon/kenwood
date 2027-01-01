//! `apply` over native Bluetooth: the backup that it takes, the radio that it
//! writes to, and a change that would end its own connection.

use super::*;
use crate::mcp::snapshot::tests::patched_native_backup;

/// Bluetooth on and Beep Volume Level 5 in PM Off, the profile in use.
const VALUES: [Stored; 2] = [
    (MenuFieldId::RADIO_BLUETOOTH_ON_OFF, Some(Profile::PmOff), 1),
    (MenuFieldId::RADIO_BEEP_VOLUME, Some(Profile::PmOff), 4),
];

/// `apply` with these arguments and the backup at `report`.
fn apply(report: &Path, arguments: &[&str]) -> Result<SettingsRequest, TestError> {
    let report = report.display().to_string();
    request(&[&["apply", "--apply", "--backup", &report], arguments].concat())
}

/// What `request` writes over native Bluetooth, or why it refuses.
fn prepared(request: &SettingsRequest) -> Result<Result<NativeWrite<'_>, String>, TestError> {
    let SettingsCommand::Apply(request) = &request.command else {
        return Err("not an apply".into());
    };
    Ok(NativeWrite::prepare(request).map_err(|error| error.to_string()))
}

#[tokio::test]
async fn only_the_radio_of_the_backup_is_written() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = patched_native_backup(directory.path(), &patches(&VALUES)?)?;
    let output = directory.path().join("settings-01");
    let request = apply(
        &report,
        &["--output", &output.display().to_string(), "921=3"],
    )?;
    let write = prepared(&request)??;
    assert_eq!(write.address.as_str(), "01-23-45-67-89-AB");
    assert_eq!(write.write.pages().afterwards, Afterwards::SameMode);
    let other = native::Endpoint {
        address: "01:23:45:67:89:AC".parse()?,
        helper: Some("/not/a/native/helper".into()),
    };
    let outcome = write.run(&other).await;
    assert_eq!(
        outcome.map_err(|error| error.to_string()),
        Err(
            "the selected radio 01-23-45-67-89-AC is not 01-23-45-67-89-AB, the radio of the \
             source backup; nothing was opened"
                .to_owned()
        )
    );
    assert!(!output.exists(), "nothing was started");
    Ok(())
}

#[test]
fn a_backup_over_usb_is_refused() -> TestResult {
    let directory = tempfile::tempdir()?;
    let request = apply(&backup(directory.path(), &VALUES)?, &["921=3"])?;
    let refused = prepared(&request)?.err().ok_or("it names no address")?;
    assert!(
        refused.contains("requires a native Bluetooth backup of the same radio"),
        "{refused}"
    );
    Ok(())
}

#[test]
fn a_native_run_opens_nothing_when_nothing_changes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = patched_native_backup(directory.path(), &patches(&VALUES)?)?;
    let request = apply(&report, &["921=5"])?;
    let refused = prepared(&request)?.err().ok_or("the same value")?;
    assert_eq!(
        refused,
        "the backup already holds these values; nothing was opened"
    );
    Ok(())
}

#[test]
fn bluetooth_is_turned_off_only_when_that_is_allowed() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = patched_native_backup(directory.path(), &patches(&VALUES)?)?;
    let request = apply(&report, &["930=Off"])?;
    let refused = prepared(&request)?.err().ok_or("it ends the connection")?;
    assert_eq!(
        refused,
        "Menu 930 Bluetooth: with Off the port in use can stop taking commands; \
         --allow-disconnect accepts that"
    );
    let allowed = apply(&report, &["--allow-disconnect", "930=Off"])?;
    assert_eq!(
        prepared(&allowed)??.write.pages().afterwards,
        Afterwards::PortTaken(Setting::Bluetooth)
    );
    Ok(())
}
