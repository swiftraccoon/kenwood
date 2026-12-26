//! Why a call failed, and where that leaves the radio.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use kenwood_transport::TransportError;

use crate::error::{Error, FileError, McpError, debug_is_message};
use crate::memory::restore::RestoreError;
use crate::radio::readiness::{CloseFailure, ReadinessError};
use crate::radio::session::{SessionExit, SessionReport};
use crate::settings::{Change, ChangeReport, CommandError, Difference, PlanError, SettingsError};
use crate::transport::UsbRole;

#[cfg(test)]
mod tests;

debug_is_message!(FindError, TmD750Error);

/// Why no radio was selected.
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum FindError {
    /// No port of a TM-D750 is there.
    #[error(
        "no TM-D750 was found on USB: connect the main unit or the panel and turn the radio on; \
         with Mass Storage in Menu 980 it has no port for commands"
    )]
    NoRadio,
    /// More than one TM-D750 is connected.
    #[error("more than one TM-D750 was found, at {}; name one with TmD750::at", ports.join(", "))]
    Several {
        /// The names of the ports.
        ports: Vec<String>,
    },
    /// No TM-D750 is connected by this port.
    #[error("{}", not_connected(*role))]
    NoPort {
        /// The port that was asked for.
        role: UsbRole,
    },
    /// The port is not there or belongs to something else.
    #[error("{port} is no USB port of a TM-D750{}", found_at(ports))]
    NotTmD750 {
        /// The name of the port.
        port: String,
        /// The names of the ports that are one.
        ports: Vec<String>,
    },
    /// The computer's ports could not be listed.
    #[error(transparent)]
    Ports(#[from] TransportError),
}

/// The end of a message about a wrong port: which ones are right.
fn found_at(ports: &[String]) -> String {
    match ports {
        [] => ", and no TM-D750 was found on USB".to_owned(),
        ports => format!("; one is at {}", ports.join(" and ")),
    }
}

/// Why there is no port of this kind.
const fn not_connected(role: UsbRole) -> &'static str {
    match role {
        UsbRole::MainUnit => {
            "no TM-D750 was found at the USB port of its main unit: connect it and turn the radio on"
        }
        UsbRole::OperationPanel => {
            "no TM-D750 was found at the USB port of its operation panel: connect it and turn the \
             radio on"
        }
        UsbRole::MassStorage => {
            "a TM-D750 that is a drive has no port for commands: set Menu 980 to COM+AF In/Out"
        }
    }
}

/// What a failed call had written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Written {
    /// Nothing: the radio holds what it held.
    Nothing,
    /// Some of the changes, or possibly some. A radio may have been
    /// [reset](crate::TmD750::reset).
    Partly,
    /// All of the changes, or the radio was [reset](crate::TmD750::reset). What
    /// failed came afterwards.
    Everything,
}

/// Why a call failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Failure {
    /// The changes are refused.
    #[error(transparent)]
    Refused(#[from] PlanError),
    /// The settings could not be taken from the radio's memory.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// The function given to
    /// [`TmD750::change_memory`](crate::TmD750::change_memory) returned this
    /// error. A [`ConfigurationError`](crate::memory::ConfigurationError) can also
    /// mean that it exchanged the memory for one that does not fit the radio.
    #[error("{0}")]
    Change(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The file does not fit the radio.
    #[error(transparent)]
    Restore(#[from] RestoreError),
    /// The backup could not be saved.
    /// [`durable_file::Error::took_effect`] tells whether it is there all the
    /// same.
    #[error("the backup {0}")]
    Backup(#[from] durable_file::Error),
    /// The radio's memory could not be written as a `.d750` file.
    #[error(transparent)]
    Export(#[from] FileError),
    /// The file to restore could not be read.
    #[error("{} was not read: {source}", file.display())]
    File {
        /// The file.
        file: PathBuf,
        /// Why.
        source: io::Error,
    },
    /// The file to restore holds no settings of a TM-D750, or not a part that
    /// was asked for ([`RestoreError::NotHeld`]).
    #[error("{} cannot be restored: {source}", file.display())]
    Contents {
        /// The file.
        file: PathBuf,
        /// Why.
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// [`StopHandle::stop`](super::StopHandle::stop) or
    /// [`TmD750::stop_when`](crate::TmD750::stop_when) ended the call.
    #[error("stopped")]
    Stopped,
    /// Another program has the port open, or this one does: a connection from
    /// [`TmD750::connect`](crate::TmD750::connect) that was not dropped.
    #[error("{port} is in use by another program, or by a connection that is still open here")]
    PortInUse {
        /// The name of the port.
        port: String,
    },
    /// Another program has the radio's other USB port open, or this one does, such as
    /// the modem of [`TmD750::start_terminal`](crate::TmD750::start_terminal). What
    /// is sent there could end programming mode halfway, so the call did not begin.
    #[error(
        "{port}, the other USB port of the radio, is in use by another program, or by a connection \
         that is still open here"
    )]
    OtherPortInUse {
        /// The name of the port.
        port: String,
    },
    /// The radio's other USB port is not connected, or several could be it.
    /// [`TmD750::start_terminal`](crate::TmD750::start_terminal) needs both.
    #[error(
        "the other USB port of the radio was not found: Terminal Mode makes one of the two a \
         modem, and the other one takes the commands"
    )]
    OtherPortMissing,
    /// Terminal Mode is on, and the radio does not answer as a modem at its other USB
    /// port.
    #[error("the radio has not answered as a modem at {port}")]
    NoModem {
        /// The name of the port.
        port: String,
    },
    /// The port of the radio is not there.
    #[error("{port} is not there")]
    PortMissing {
        /// The name of the port.
        port: String,
    },
    /// The computer did not open the port.
    #[error("{port} was not opened: {source}")]
    Port {
        /// The name of the port.
        port: String,
        /// Why.
        source: io::Error,
    },
    /// The panel's port kept coming and going.
    #[error("the USB port of the radio does not stay: {0}")]
    PortUnsteady(#[source] ReadinessError),
    /// The radio does not answer, because an earlier call left it in programming
    /// mode. It stays there until it is turned off and on.
    #[error(
        "the radio does not answer: an earlier call was cut off while it read or wrote the memory"
    )]
    InProgrammingMode,
    /// The radio stopped answering, or the connection broke, while its memory was
    /// read or written. [`TmD750Error::session`] has the error of the exchange
    /// that failed.
    #[error("the radio stopped answering while its memory was read or written")]
    CutOff,
    /// The radio changed its memory after it was read, before anything was
    /// written to it.
    #[error("the radio changed its memory after it was read")]
    MemoryChanged {
        /// The address of the page that changed.
        page: u32,
    },
    /// The radio holds something else than what was written to it.
    #[error("the radio does not hold what was written to it")]
    NotKept {
        /// The address of the page that holds something else.
        page: u32,
    },
    /// The radio refused what was asked of it, or the connection to it failed.
    #[error(transparent)]
    Radio(#[from] Error),
    /// The host could not finish its work on the connection
    /// ([`CloseFailure::Host`]).
    #[error(transparent)]
    Close(CloseFailure),
    /// The radio started again, and did not answer in time as it should.
    #[error("{}", not_back(.0))]
    NoAnswer(ReadinessError),
}

/// The text of `error` and of its causes, without those that it says itself.
fn with_causes(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        let reason = error.to_string();
        if !message.contains(&reason) {
            message.push_str(": ");
            message.push_str(&reason);
        }
        cause = error.source();
    }
    message
}

/// Why a write was interrupted, without how many pages were written before, or
/// `error` itself.
fn reason_of(error: Error) -> Error {
    match error {
        Error::Mcp(McpError::Interrupted { source, .. }) => *source,
        error => error,
    }
}

/// What is wrong when the radio is not back, in words for the user.
fn not_back(error: &ReadinessError) -> String {
    match error {
        ReadinessError::EndpointAbsent { .. } => {
            "the port of the radio has not come back after its restart".to_owned()
        }
        ReadinessError::Ambiguous { paths } => format!(
            "the port of the radio has another name after its restart, and it can be any of {}",
            paths.join(", ")
        ),
        ReadinessError::Enumeration(error) => {
            format!("the USB ports were not listed: {}", with_causes(error))
        }
        ReadinessError::IdentityMismatch { expected, actual } => {
            format!("another radio answers after the restart: {actual}, not {expected}")
        }
        ReadinessError::GatewayMismatch { required, actual } => {
            format!("the radio reports DV Gateway Mode {actual} after its restart, not {required}")
        }
        ReadinessError::Open(_)
        | ReadinessError::Cat(_)
        | ReadinessError::Close
        | ReadinessError::BudgetExhausted
        | ReadinessError::Unsettled { .. } => {
            "the radio has not answered after its restart".to_owned()
        }
    }
}

impl Failure {
    /// What `error` cut a session off with, before or after programming mode began.
    /// The error is given back unless the failure has it.
    pub(super) fn of_session(error: Error, exit: SessionExit) -> (Self, Option<Error>) {
        let cause = match &error {
            Error::Mcp(McpError::Interrupted { source, .. }) => &**source,
            error => error,
        };
        match cause {
            Error::Mcp(McpError::CompareMismatch { address, .. }) => {
                (Self::MemoryChanged { page: *address }, Some(error))
            }
            Error::Mcp(McpError::VerifyMismatch { address, .. }) => {
                (Self::NotKept { page: *address }, Some(error))
            }
            _ if exit.needs_power_cycle() => (Self::CutOff, Some(error)),
            _ => (Self::Radio(reason_of(error)), None),
        }
    }

    /// The failure of a command that changed nothing.
    pub(super) fn of_command(error: CommandError) -> Self {
        match error {
            CommandError::Plan(error) => Self::Refused(error),
            CommandError::Radio(source) => Self::Radio(source),
            CommandError::Interrupted { source, .. } => Self::Radio(*source),
            CommandError::NoCommand { .. } | CommandError::NamedProfile { .. } => {
                unreachable!("only settings of the profile in use with a command get here")
            }
        }
    }

    /// What to do before the next try, when the text of the failure does not say
    /// it.
    fn advice(&self) -> Option<&'static str> {
        match self {
            Self::PortInUse { .. } | Self::OtherPortInUse { .. } => Some("close it and try again"),
            Self::OtherPortMissing => Some("connect the main unit and the operation panel"),
            Self::NoModem { .. } => {
                Some("undo the changes, or set DV Gateway Mode (Menu 650) to Off at the radio")
            }
            Self::Radio(Error::NoGpsData { .. }) => Some(
                "set the menu to USB (Main Unit), USB (Panel) or Bluetooth, whichever the computer \
                 is connected to",
            ),
            Self::PortMissing { .. } | Self::PortUnsteady(_) => {
                Some("check the cable, and that the radio is on")
            }
            Self::Port { source, .. } if source.kind() == io::ErrorKind::PermissionDenied => Some(
                "allow this user to open it: on Linux, add the user to the group of the port, \
                 often dialout, and log in again",
            ),
            Self::MemoryChanged { .. } => Some("try again"),
            Self::NoAnswer(ReadinessError::EndpointAbsent { .. }) => {
                Some("check the cable, or turn the radio off and on")
            }
            Self::NoAnswer(ReadinessError::Ambiguous { .. }) => Some("name it with TmD750::at"),
            Self::NoAnswer(
                ReadinessError::Enumeration(_)
                | ReadinessError::IdentityMismatch { .. }
                | ReadinessError::GatewayMismatch { .. },
            ) => None,
            Self::NoAnswer(_) => Some("turn the radio off and on"),
            _ => None,
        }
    }
}

/// A call that failed, and where that leaves the radio.
///
/// Its text says what failed and why, whether anything was changed, which settings
/// are in doubt, where the backup is and what to do next. The methods say it to a
/// program.
///
/// ```text
/// the radio did not confirm the last change; Menu 921 Beep Volume holds its old or
/// its new value; the backup is before.d750; turn the radio off and on, then read
/// the settings or restore the backup
/// ```
pub struct TmD750Error(Box<Details>);

/// What is known about a call that failed.
pub(super) struct Details {
    pub(super) failure: Failure,
    pub(super) written: Written,
    pub(super) uncertain: Vec<Difference>,
    pub(super) backup: Option<PathBuf>,
    pub(super) undo: Vec<Change>,
    pub(super) session: Option<SessionReport>,
    /// Whether the call was to reset the radio, and not to write anything.
    pub(super) is_reset: bool,
}

impl Details {
    /// What is known without a session, a backup and changes to undo.
    pub(super) const fn new(failure: Failure, written: Written) -> Self {
        Self {
            failure,
            written,
            uncertain: Vec::new(),
            backup: None,
            undo: Vec::new(),
            session: None,
            is_reset: false,
        }
    }
}

impl TmD750Error {
    pub(super) fn new(failure: Failure, written: Written) -> Self {
        Details::new(failure, written).into()
    }

    /// A failure after the changes of `report` were made.
    pub(super) fn after(report: &ChangeReport, failure: Failure) -> Self {
        let written = if report.changed().is_empty() {
            Written::Nothing
        } else {
            Written::Everything
        };
        Self::from(Details {
            backup: report.backup_file().map(Path::to_owned),
            undo: report.undo(),
            ..Details::new(failure, written)
        })
    }

    /// The same error of a reset, before which `backup` was saved.
    pub(super) fn of_reset(mut self, backup: PathBuf) -> Self {
        self.0.backup = Some(backup);
        self.0.is_reset = true;
        self
    }

    /// What failed.
    #[must_use]
    pub const fn failure(&self) -> &Failure {
        &self.0.failure
    }

    /// Whether anything was written.
    #[must_use]
    pub const fn written(&self) -> Written {
        self.0.written
    }

    /// The settings that hold either their old or their new value
    /// ([`Difference::before`] and [`Difference::after`]), because the radio did not
    /// confirm the last change.
    ///
    /// Read the settings to find out, or put the old values of all changes back
    /// with [`Self::undo`]. Channels and lists that are in doubt are not named here;
    /// [`Self::written`] is then [`Written::Partly`] as well.
    #[must_use]
    pub fn uncertain(&self) -> &[Difference] {
        &self.0.uncertain
    }

    /// The file with what the radio held before, when it was saved before the call
    /// failed: a `.d750` file, or the old picture from
    /// [`TmD750::change_startup_picture`](crate::TmD750::change_startup_picture).
    #[must_use]
    pub fn backup_file(&self) -> Option<&Path> {
        self.0.backup.as_deref()
    }

    /// The changes that put the old values of settings back. Empty when nothing was
    /// written, and for [`TmD750::restore`](crate::TmD750::restore) and
    /// [`TmD750::change_memory`](crate::TmD750::change_memory), which only the
    /// backup takes back.
    #[must_use]
    pub fn undo(&self) -> Vec<Change> {
        self.0.undo.clone()
    }

    /// Whether the radio may still be in programming mode, where it answers nothing.
    /// Turn it off and on before the next call.
    ///
    /// The next call finds out whether that was done. It waits for the radio for up to
    /// 30 seconds, and fails with [`Failure::InProgrammingMode`] if it stays silent.
    #[must_use]
    pub fn needs_power_cycle(&self) -> bool {
        matches!(self.failure(), Failure::InProgrammingMode)
            || self
                .session()
                .is_some_and(|session| session.exit.needs_power_cycle())
    }

    /// How far the programming session got, when the call began one. An error that is
    /// the [`failure`](Self::failure) itself is left out of it.
    #[must_use]
    pub const fn session(&self) -> Option<&SessionReport> {
        self.0.session.as_ref()
    }

    /// What failed and why.
    fn write_reason(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if matches!(self.failure(), Failure::CutOff) {
            return formatter.write_str(match self.written() {
                Written::Nothing => "the radio stopped answering while its memory was read",
                Written::Partly => "the radio did not confirm the last change",
                Written::Everything => "the radio stopped answering after the last change",
            });
        }
        formatter.write_str(&with_causes(self.failure()))
    }

    /// What was changed, and what may have been.
    fn write_changes(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let confirmed = self.session().map(|session| &session.journal.verified);
        formatter.write_str(match self.written() {
            Written::Nothing => "; nothing was changed",
            Written::Everything if self.0.is_reset => "; the radio was reset",
            Written::Partly if self.0.is_reset => "; the radio may have been reset",
            Written::Everything => "; the changes were made",
            Written::Partly => match confirmed {
                Some(pages) if !pages.is_empty() => "; some of the changes were made",
                Some(_) if !self.uncertain().is_empty() => "",
                _ => "; some of the changes may be made",
            },
        })?;
        write_uncertain(self.uncertain(), formatter)
    }

    /// What to do now.
    fn write_advice(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.needs_power_cycle() {
            let is_in_doubt = self.written() == Written::Partly && self.backup_file().is_some();
            let find_out = "read the settings to see what the radio holds, or restore the backup";
            let advice = self.failure().advice();
            return advice
                .or_else(|| is_in_doubt.then_some(find_out))
                .map_or(Ok(()), |advice| write!(formatter, "; {advice}"));
        }
        formatter.write_str(match (self.written(), self.backup_file()) {
            (Written::Nothing, _) => "; turn the radio off and on, and try again",
            (Written::Partly, Some(_)) => {
                "; turn the radio off and on, then read the settings or restore the backup"
            }
            (Written::Partly, None) => "; turn the radio off and on, then read the settings",
            (Written::Everything, _) => "; turn the radio off and on",
        })
    }
}

/// How many settings a message names.
const NAMED: usize = 3;

/// Say which settings hold their old or their new value.
fn write_uncertain(settings: &[Difference], formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    if settings.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = settings
        .iter()
        .take(NAMED)
        .map(|changed| {
            let setting = changed.setting();
            let name = |profile| format!("{setting} in {profile}");
            changed.profile().map_or_else(|| setting.to_string(), name)
        })
        .collect();
    write!(formatter, "; {}", names.join(", "))?;
    match settings.len() {
        1 => formatter.write_str(" holds its old or its new value"),
        ..=NAMED => formatter.write_str(" hold their old or their new values"),
        more => write!(
            formatter,
            " and {} more settings hold their old or their new values",
            more - NAMED
        ),
    }
}

impl From<Details> for TmD750Error {
    fn from(details: Details) -> Self {
        Self(Box::new(details))
    }
}

impl From<Failure> for TmD750Error {
    fn from(failure: Failure) -> Self {
        Self::new(failure, Written::Nothing)
    }
}

impl fmt::Display for TmD750Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_reason(formatter)?;
        self.write_changes(formatter)?;
        if let Some(backup) = self.backup_file() {
            write!(formatter, "; the backup is {}", backup.display())?;
        }
        self.write_advice(formatter)
    }
}

/// `source` is `None`: the `Display` text holds the causes already.
impl std::error::Error for TmD750Error {}
