//! The error of a modem task and of its handle.

use mmdvm_core::{Command, MmdvmError, ModemMode, NakReason, ProtocolVersion};
use thiserror::Error;

/// Why an operation of an `AsyncModem` failed.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ShellError {
    /// The modem task has ended. Its last events say why.
    #[error("MMDVM session task has exited")]
    SessionClosed,
    /// The modem task panicked, or its runtime stopped it.
    #[error("MMDVM task did not complete: {0}")]
    Task(#[from] tokio::task::JoinError),
    /// The payload of a raw frame has more than 506 bytes.
    #[error(transparent)]
    Core(#[from] MmdvmError),
    /// Reading or writing the stream failed. The modem task ends then.
    #[error("MMDVM transport I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// 64 frames already wait to be sent, so this one was not queued.
    #[error("MMDVM host TX queue full for mode {mode}; frame not queued")]
    BufferFull {
        /// The mode of the frame.
        mode: ModemMode,
    },
    /// The modem refused a command.
    #[error("modem rejected command 0x{command:02X}: {reason}")]
    Nak {
        /// The command.
        command: Command,
        /// The reason that the modem gives.
        reason: NakReason,
    },
    /// The modem did not answer a new mode or configuration within 2 seconds.
    ///
    /// If the command was written, the modem can still carry it out.
    #[error("modem did not acknowledge the command in time")]
    ResponseTimeout,
    /// The modem has not answered an earlier change of the mode yet.
    #[error("an earlier modem mode change still awaits a response")]
    ModeChangePending,
    /// The modem has not answered an earlier configuration yet.
    #[error("an earlier modem configuration still awaits a response")]
    ConfigurationPending,
    /// The configuration is for the other version of the protocol. It was not
    /// sent.
    #[error("configuration needs {expected:?}, but the modem reported {got:?}")]
    ConfigurationProtocolMismatch {
        /// The version of the configuration.
        expected: ProtocolVersion,
        /// The version that the modem reported.
        got: ProtocolVersion,
    },
    /// The configuration is for a Kenwood radio and the modem is not that radio,
    /// or the modem is a Kenwood radio and the configuration is not for it. It was
    /// not sent.
    #[error("the D-STAR configuration is for another modem than this one")]
    ConfigurationModemMismatch,
    /// `SET_MODE` and `SET_CONFIG` cannot be sent as raw frames.
    #[error("command 0x{command:02X} cannot be sent as a raw frame")]
    ReservedCommand {
        /// The command.
        command: Command,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_closed_display() {
        let err = ShellError::SessionClosed;
        assert_eq!(err.to_string(), "MMDVM session task has exited");
    }

    #[test]
    fn buffer_full_reports_mode() {
        let err = ShellError::BufferFull {
            mode: ModemMode::Dstar,
        };
        assert!(err.to_string().contains("D-STAR"));
    }

    #[test]
    fn nak_formats_command_in_hex() {
        let err = ShellError::Nak {
            command: Command::DSTAR_HEADER,
            reason: NakReason::QueueOrStateRejected,
        };
        assert!(err.to_string().contains("0x10"));
        assert!(err.to_string().contains("TX queue or modem state"));
    }

    #[test]
    fn core_error_transparent() {
        let core_err = MmdvmError::InvalidStartByte { got: 0xFF };
        let shell_err: ShellError = core_err.into();
        assert!(matches!(shell_err, ShellError::Core(_)));
    }
}
