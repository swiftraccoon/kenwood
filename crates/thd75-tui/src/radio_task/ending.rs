//! The end of a connection, and what it leaves on at the radio.

use std::fmt;

use kenwood_thd75::{Error, Radio};
use kenwood_transport::Transport;

use super::OpenFailure;

/// What the radio may be doing for this program.
///
/// The task sets it before the radio can change its mode, so that it is right
/// also when the program does not wait for the task any longer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Stage {
    /// It takes commands.
    #[default]
    Commands,
    /// It is a KISS modem, for APRS.
    Kiss,
    /// It is in programming mode, which reads and writes its memory.
    Programming,
}

impl Stage {
    /// What to do after an end in this stage.
    const fn advice(self) -> Option<&'static str> {
        match self {
            Self::Commands => None,
            Self::Kiss => Some(
                "The radio may still be in KISS mode, where it takes no commands. \
                 Start thd75-repl once: it ends KISS mode.",
            ),
            Self::Programming => Some(
                "The radio may still be in programming mode, where it takes no commands. \
                 If its display shows PROG MCP, switch it off and on.",
            ),
        }
    }
}

/// Why the radio may still report changes by itself after the end.
#[derive(Debug)]
pub(crate) enum ReportsOn {
    /// It did not confirm that they are off.
    Unconfirmed(Error),
    /// The connection was lost, and the radio was not found again.
    RadioLost,
    /// The task did not come to its end.
    NotAsked,
}

impl fmt::Display for ReportsOn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unconfirmed(error) => {
                write!(
                    formatter,
                    "The radio did not turn its reports off: {error}. It"
                )
            }
            Self::RadioLost => formatter.write_str("The radio was not found again. It"),
            Self::NotAsked => formatter.write_str("The radio"),
        }?;
        formatter.write_str(
            " may still report each change by itself (auto-information), which disturbs other \
             programs. To turn that off, start this program once more and end it with q.",
        )
    }
}

/// How the task ended.
#[derive(Debug, Default)]
pub(crate) struct WorkerCompletion {
    /// What failed at the end of APRS or of programming mode.
    pub(crate) operations: Vec<Error>,
    /// The task that opens a port panicked.
    pub(crate) task: Option<tokio::task::JoinError>,
    /// A port that failed to open and may still be in use.
    pub(crate) open: Option<OpenFailure>,
    /// Why the connection could not be closed.
    pub(crate) release: Option<Error>,
    /// The mode in which the radio may still be.
    pub(crate) stage: Stage,
    /// Why the radio may still report changes.
    pub(crate) reports: Option<ReportsOn>,
}

impl WorkerCompletion {
    /// Whether the radio takes commands again and reports nothing, and the
    /// connection is closed.
    pub(crate) const fn is_clean(&self) -> bool {
        self.operations.is_empty()
            && self.task.is_none()
            && self.open.is_none()
            && self.release.is_none()
            && self.is_ready()
    }

    /// Whether the radio is ready for other programs.
    const fn is_ready(&self) -> bool {
        matches!(self.stage, Stage::Commands) && self.reports.is_none()
    }
}

/// One line for each failure, then what to do at the radio.
impl fmt::Display for WorkerCompletion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut lines = Vec::new();
        for error in &self.operations {
            lines.push(format!("The last operation failed: {error}."));
        }
        if let Some(error) = &self.task {
            lines.push(format!("The search for the radio failed: {error}."));
        }
        if let Some(error) = &self.open {
            lines.push(format!("The port was not opened: {error}."));
        }
        if let Some(error) = &self.release {
            lines.push(format!("The connection was not closed: {error}."));
        }
        lines.extend(self.stage.advice().map(str::to_owned));
        lines.extend(self.reports.as_ref().map(ToString::to_string));
        if self.is_ready() {
            lines.push("The radio takes commands again.".to_owned());
        }
        formatter.write_str(&lines.join("\n"))
    }
}

/// Turn the reports of the radio off, which would go on after the connection is
/// closed, and close it.
///
/// `stage` is the last one before this, and `operations` is what failed in it.
/// If the radio did not answer, this opens the connection once more and makes
/// sure that it is the same radio.
pub(super) async fn leave<T: Transport>(
    mut radio: Radio<T>,
    stage: Stage,
    mut operations: Vec<Error>,
) -> WorkerCompletion {
    // This does nothing unless a programming session was cut off.
    operations.extend(radio.recover_from_interrupted_mcp().await.err());
    let reports = radio.disable_auto_info_after_monitor().await.err();
    WorkerCompletion {
        operations,
        stage: if reports.is_none() {
            Stage::Commands
        } else {
            stage
        },
        reports: reports.map(ReportsOn::Unconfirmed),
        release: radio.disconnect().await.err(),
        ..WorkerCompletion::default()
    }
}
