//! What failed in a call, and what to do about it.

use std::io;
use std::path::PathBuf;

use kenwood_transport::TransportError;

use crate::error::{Error, FileError, McpError, ProtocolError};
use crate::memory::restore::RestoreError;
use crate::radio::readiness::{CloseFailure, ReadinessError};
use crate::radio::session::SessionExit;
use crate::settings::{CommandError, PlanError, SettingsError};
use crate::types::ResetKind;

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
    /// mean that it exchanged the memory for one that does not fit the radio, and
    /// an [`AccessPointError`](crate::memory::AccessPointError) that it stored a
    /// Wi-Fi password that the operation panel may run as a command.
    #[error("{0}")]
    Change(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// What the file holds cannot go into this radio.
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
    /// [`StopHandle::stop`](crate::tm_d750::StopHandle::stop) or
    /// [`TmD750::stop_when`](crate::TmD750::stop_when) ended the call.
    #[error("stopped")]
    Stopped,
    /// Another program is connected to the radio there, or this one is: a
    /// connection from [`TmD750::connect`](crate::TmD750::connect) that was not
    /// dropped. On Linux that program can be [`ModemManager`](crate#limits).
    #[error("{port} is in use by another program, or by a connection that is still open here")]
    PortInUse {
        /// The name of the port, or the address of the paired radio.
        port: String,
    },
    /// Another program has a USB port of the radio open besides the connection in
    /// use, or this one does, such as the modem of
    /// [`TmD750::start_terminal`](crate::TmD750::start_terminal). What is sent
    /// there could end programming mode halfway, so the call did not begin.
    #[error(
        "{port}, another USB port of the radio, is in use by another program, or by a connection \
         that is still open here"
    )]
    OtherPortInUse {
        /// The name of the port.
        port: String,
    },
    /// No USB port of the radio is connected besides the connection in use, or
    /// several could be it.
    /// [`TmD750::start_terminal`](crate::TmD750::start_terminal) and
    /// [`TmD750::run_dstar_data`](crate::TmD750::run_dstar_data) need one, because
    /// the port of the modem or of the data takes no commands.
    ///
    /// `run_dstar_data` takes only a port that has gone away when the radio started
    /// again. It fails with this as well when the computer was too busy to look at
    /// that moment, 2 to 3.5 seconds after the settings were changed.
    #[error(
        "no other USB port of the radio was found: this needs two ports, one for commands and \
         one for the modem or the data"
    )]
    OtherPortMissing,
    /// Terminal Mode is on, and the radio does not answer as a modem at this USB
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
    /// Another radio than before answers at the port, as its serial number says: it
    /// has come there during this call, or several radios are connected.
    ///
    /// What this call has changed, and what
    /// [`TmD750Error::undo`](super::TmD750Error::undo) puts back, is in the first
    /// one. When only one radio is connected, the next call takes that.
    #[error("another TM-D750 than before answers at {port}")]
    AnotherRadio {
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
    /// The computer did not reach the paired radio.
    #[error("the radio at {radio} was not reached over Bluetooth: {source}")]
    Bluetooth {
        /// Its address, or the name of the port that Windows has for it.
        radio: String,
        /// Why.
        source: TransportError,
    },
    /// This reset was asked for over Bluetooth, and would erase the paired devices
    /// of the radio.
    #[error(
        "a {kind} also erases the paired devices of the radio, so this computer could not reach it \
         over Bluetooth any more"
    )]
    Unpairs {
        /// The reset.
        kind: ResetKind,
    },
    /// The panel's port kept coming and going.
    #[error("the USB port of the radio does not stay: {0}")]
    PortUnsteady(#[source] ReadinessError),
    /// The radio does not answer, because an earlier call left it in programming
    /// mode. It stays there until it is turned off and on, or starts again by
    /// itself after [`SESSION_RESTART_TIME`].
    ///
    /// [`SESSION_RESTART_TIME`]: crate::radio::programming::SESSION_RESTART_TIME
    #[error(
        "the radio does not answer: an earlier call was cut off while it read or wrote the memory"
    )]
    InProgrammingMode,
    /// The radio stopped answering, or the connection broke, while its memory was
    /// read or written. The text of the [`TmD750Error`](super::TmD750Error) says
    /// which, and [`TmD750Error::session`](super::TmD750Error::session) has the
    /// error of the exchange that failed.
    /// [`TmD750Error::needs_power_cycle`](super::TmD750Error::needs_power_cycle)
    /// says whether to turn the radio off and on.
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
pub(super) fn with_causes(error: &dyn std::error::Error) -> String {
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

/// [`reason_of`] an error that stays where it is.
pub(in crate::tm_d750) fn cause_of(error: &Error) -> &Error {
    match error {
        Error::Mcp(McpError::Interrupted { source, .. }) => source,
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
            format!(
                "the ports of the computer were not listed: {}",
                with_causes(error)
            )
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
    pub(in crate::tm_d750) fn of_session(error: Error, exit: SessionExit) -> (Self, Option<Error>) {
        match cause_of(&error) {
            Error::Mcp(McpError::CompareMismatch { address, .. }) => {
                (Self::MemoryChanged { page: *address }, Some(error))
            }
            Error::Mcp(McpError::VerifyMismatch { address, .. }) => {
                (Self::NotKept { page: *address }, Some(error))
            }
            // Another port was there to end programming mode.
            Error::Transport(_) if exit == SessionExit::Acknowledged => (Self::CutOff, Some(error)),
            _ if exit.needs_power_cycle() => (Self::CutOff, Some(error)),
            _ => (Self::Radio(reason_of(error)), None),
        }
    }

    /// The failure of a command that changed nothing.
    pub(in crate::tm_d750) fn of_command(error: CommandError) -> Self {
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
    pub(super) fn advice(&self) -> Option<&'static str> {
        match self {
            Self::PortInUse { .. } | Self::OtherPortInUse { .. } => Some("close it and try again"),
            Self::OtherPortMissing => Some("connect another USB port of the radio, and try again"),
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
            Self::Bluetooth {
                source: TransportError::BluetoothUnsupported,
                ..
            } => Some(
                "the feature bluetooth of kenwood-tmd750 adds them on macOS and Linux, and on \
                 Windows the radio has a COM port for TmD750::at",
            ),
            Self::Bluetooth { .. } => Some(
                "check that the radio is on and near, that Bluetooth is on in its Menu 930, and \
                 that it is still paired",
            ),
            Self::Unpairs { .. } => Some("do it at a USB port of the radio"),
            Self::Radio(Error::Mcp(McpError::Transmitting)) => {
                Some("end the transmission and try again")
            }
            Self::MemoryChanged { .. }
            | Self::Radio(Error::Protocol(ProtocolError::EntryReply { .. })) => Some("try again"),
            Self::Radio(Error::Mcp(McpError::DamagedRequest { .. })) => {
                Some("restore a backup to put it right")
            }
            Self::NoAnswer(ReadinessError::EndpointAbsent { .. }) => {
                Some("check the cable, or turn the radio off and on")
            }
            Self::NoAnswer(ReadinessError::Ambiguous { .. }) => {
                Some("name the port of the radio with TmD750::at")
            }
            Self::AnotherRadio { .. } => {
                Some("connect the first one again, or name its port with TmD750::at")
            }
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
