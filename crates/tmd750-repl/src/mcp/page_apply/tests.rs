//! The syncs of the transcript and the journal, and the versions of the
//! reports.

use super::*;
use crate::mcp::backup::{REPORT_FORMAT, WIFI_FORMAT};

mod workflow;

#[cfg(unix)]
type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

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
        let start = format!("| `{}` |", kind.operation());
        let end = format!("| {} | `{}` |", kind.format_version(), kind.journal());
        assert!(
            documentation
                .lines()
                .any(|line| line.starts_with(&start) && line.ends_with(&end)),
            "{start} ... {end}"
        );
    }
}

/// A file that can be written but not synced, because it is a pipe, and its
/// other end.
#[cfg(unix)]
fn unsynchronizable() -> io::Result<(File, io::PipeReader)> {
    let (reader, writer) = io::pipe()?;
    Ok((std::os::fd::OwnedFd::from(writer).into(), reader))
}

#[cfg(unix)]
#[tokio::test]
async fn pre_write_synchronization_failure_is_sticky() -> TestResult {
    let (pipe, _reader) = unsynchronizable()?;
    let mut synchronization = RawSynchronization::new(pipe);
    assert!(
        synchronization.synchronize().await.is_err(),
        "a pipe has no disk"
    );
    synchronization.file = tempfile::tempfile()?;
    synchronization.file.sync_all()?;
    assert!(
        synchronization.synchronize().await.is_err(),
        "a later successful OS sync must not erase the first failure"
    );
    assert!(synchronization.failure().await.is_some());
    Ok(())
}

/// When the connection fails, the library drops the future that waits for a
/// sync. The thread goes on, and the sync can fail after that.
#[cfg(unix)]
#[test]
fn a_synchronization_that_fails_after_the_session_is_an_error() -> TestResult {
    use tokio::time::{Duration, timeout};

    let one_thread = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .max_blocking_threads(1)
        .build()?;
    one_thread.block_on(async {
        let (busy, is_free) = std::sync::mpsc::channel::<()>();
        drop(tokio::task::spawn_blocking(move || is_free.recv()));
        let (transcript, _reader) = unsynchronizable()?;
        let mut raw = RawSynchronization::new(transcript);
        let (journal, _reader) = unsynchronizable()?;
        let mut journal = Recorder::named(journal, Arc::default(), "journal.jsonl");
        let dropped = [
            timeout(Duration::ZERO, raw.synchronize()).await.is_err(),
            timeout(Duration::ZERO, journal.synchronize_in_background())
                .await
                .is_err(),
        ];
        assert_eq!(dropped, [true; 2], "both wait for the thread");
        drop(busy);

        assert!(raw.failure().await.is_some());
        let page = IntendedPage {
            address: 8,
            length: 1,
            expected: &[0],
            replacement: &[1],
        };
        let recorded = record_journal(&mut journal, JournalEvent::BeforeWrite { page }).await;
        assert!(recorded.is_err());
        let journal = serde_json::to_value(journal.summary())?;
        assert_eq!(
            journal.get("events"),
            Some(&Value::from(0)),
            "nothing is recorded after a failure"
        );
        Ok(())
    })
}
