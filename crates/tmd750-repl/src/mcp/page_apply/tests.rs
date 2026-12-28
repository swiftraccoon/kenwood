//! The page-plan workflow's pre-write synchronization seam, and the versions of
//! the reports.

use super::*;
use crate::mcp::backup::{REPORT_FORMAT, WIFI_FORMAT};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

#[test]
fn the_documentation_has_the_version_of_each_backup() {
    let documentation = include_str!("../../../REPORTS.md");
    for row in [
        format!("| `configuration_backup` | `mcp backup` | {REPORT_FORMAT} | |"),
        format!("| `wifi_backup` | `mcp backup --access-points` | {WIFI_FORMAT} | |"),
        format!("| `{{\"kind\": \"configuration_backup\"}}` | `mcp backup` | {REPORT_FORMAT} |"),
    ] {
        assert!(documentation.lines().any(|line| line == row), "{row}");
    }
}

#[test]
fn the_documentation_has_the_version_and_the_journal_of_each_report() {
    let documentation = include_str!("../../../REPORTS.md");
    for kind in [
        PlanKind::Menu,
        PlanKind::Repeater,
        PlanKind::ChannelNames,
        PlanKind::CallsignList,
        PlanKind::GatewayDestination,
        PlanKind::CallChannel,
        PlanKind::MicE,
        PlanKind::Vfo,
        PlanKind::Dtmf,
        PlanKind::GroupNames,
        PlanKind::ChannelGroups,
        PlanKind::MemoryChannels,
        PlanKind::Wifi,
        PlanKind::PositionMemory,
        PlanKind::Restore,
        PlanKind::Settings,
        PlanKind::StartupPicture,
    ] {
        let [usb, native] = [false, true].map(|native| kind.format_version(native));
        let version = if usb == native {
            usb.to_string()
        } else {
            format!("{usb}; over Bluetooth {native}")
        };
        let start = format!("| `{}` |", kind.operation());
        let end = format!("| {version} | `{}` |", kind.journal());
        assert!(
            documentation
                .lines()
                .any(|line| line.starts_with(&start) && line.ends_with(&end)),
            "{start} ... {end}"
        );
    }
}

#[tokio::test]
async fn pre_write_synchronization_failure_is_sticky() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut synchronization =
        RawSynchronization::new(File::create_new(directory.path().join("raw.jsonl"))?);
    synchronization.fail_next = true;
    assert!(
        synchronization.synchronize().await.is_err(),
        "injected synchronization failure must be observable"
    );
    synchronization.file.sync_all()?;
    assert!(
        synchronization.synchronize().await.is_err(),
        "a later successful OS sync must not erase the first failure"
    );
    Ok(())
}
