//! The errors of all transports.

use thiserror::Error;

/// Which value of a Bluetooth connection is not valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BluetoothParameterKind {
    /// The address of a device.
    Address,
    /// The name of a device.
    DisplayName,
    /// The number of an RFCOMM channel.
    RfcommChannel,
}

impl std::fmt::Display for BluetoothParameterKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Address => "address",
            Self::DisplayName => "display name",
            Self::RfcommChannel => "RFCOMM channel",
        })
    }
}

/// The step at which opening a Bluetooth connection on macOS failed.
///
/// It says what this computer saw, not what is wrong with the device. All steps
/// share one deadline of 20 seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BluetoothOpenStage {
    /// The deadline passed before connecting began.
    StartupDeadline,
    /// The helper had no memory for the connection.
    ContextAllocation,
    /// macOS refused to connect the device or to ask it for its services.
    SdpStart,
    /// The device did not answer before the deadline. It can be switched off, out
    /// of range or still starting, or its Bluetooth can be off.
    ConnectDeadline,
    /// Asking for the services failed, or the connection ended meanwhile.
    SdpCompletion,
    /// The device was connected, but the deadline passed before the channel was
    /// asked for.
    SdpDeadline,
    /// The device does not have exactly one Serial Port service, or that service
    /// has no channel from 1 to 30.
    ServiceResolution,
    /// macOS refused to open the channel.
    RfcommStart,
    /// Opening the channel failed, the channel closed again at once, or the
    /// connection ended meanwhile. The last can happen to a device that has
    /// restarted: macOS can still call it connected.
    RfcommCompletion,
    /// The deadline passed before the channel was open.
    RfcommDeadline,
    /// There is no open channel, or it has another number than requested.
    RfcommEndpoint,
}

impl std::fmt::Display for BluetoothOpenStage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::StartupDeadline => "native startup event-processing deadline",
            Self::ContextAllocation => "native context allocation",
            Self::SdpStart => "SDP request dispatch",
            Self::ConnectDeadline => "the connection attempt: the device did not answer",
            Self::SdpCompletion => "SDP completion",
            Self::SdpDeadline => "SDP completion deadline",
            Self::ServiceResolution => "SDP Serial Port service resolution",
            Self::RfcommStart => "RFCOMM opening request dispatch",
            Self::RfcommCompletion => "RFCOMM opening completion",
            Self::RfcommDeadline => "RFCOMM opening deadline",
            Self::RfcommEndpoint => "RFCOMM endpoint validation",
        })
    }
}

/// Why a Bluetooth channel on macOS is not known to be closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BluetoothCloseFailure {
    /// macOS did not report that the channel is closed.
    ChannelUnconfirmed,
    /// The helper process ended with an error.
    HelperExited {
        /// Exit code, or `None` if a signal ended the process.
        code: Option<i32>,
    },
    /// The helper process did not end by itself and was killed.
    ForcedTermination,
    /// The helper process was killed, and its end was not yet seen. Until then,
    /// every other Bluetooth call fails with [`std::io::ErrorKind::WouldBlock`].
    ReapPending,
}

/// Why an operation of a [`Transport`](crate::Transport) failed.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TransportError {
    /// A Bluetooth connection on macOS could not be opened.
    #[error("Bluetooth open failed during {stage}")]
    BluetoothOpen {
        /// The step that failed.
        stage: BluetoothOpenStage,
    },
    /// A Bluetooth connection on macOS could not be opened, and closing what was
    /// open failed too.
    ///
    /// The helper process has ended, but the channel can still be open in the
    /// operating system.
    #[error(
        "Bluetooth open failed during {stage}; native cleanup unconfirmed: {cleanup:?} (helper reaped)"
    )]
    BluetoothOpenWithCleanup {
        /// The step of opening that failed.
        stage: BluetoothOpenStage,
        /// Why closing failed. It has its own cause and is not the reason for `stage`.
        cleanup: BluetoothCloseFailure,
    },
    /// An address, a name or a channel number is not valid.
    #[error("invalid Bluetooth {parameter}: {value:?}")]
    BluetoothParameter {
        /// Which of them.
        parameter: BluetoothParameterKind,
        /// Rejected value.
        value: String,
    },

    /// A Bluetooth channel on macOS is not known to be closed.
    #[error("Bluetooth channel closure unconfirmed: {failure:?}")]
    BluetoothClose {
        /// The reason.
        failure: BluetoothCloseFailure,
    },
    /// A Bluetooth connection on Linux could not be opened.
    #[error("RFCOMM connection failed: {0}")]
    RfcommConnect(#[source] std::io::Error),
    /// The program was built without Bluetooth, or for a system on which this crate
    /// has none.
    #[error("this program has no Bluetooth connections")]
    BluetoothUnsupported,

    /// A serial port could not be opened, or refused a setting.
    #[error("failed to open serial port at {path}")]
    Open {
        /// Path of the port.
        path: String,
        /// The error of the operating system.
        source: std::io::Error,
    },

    /// The helper process for Bluetooth on macOS could not do its work.
    ///
    /// [`std::io::ErrorKind::WouldBlock`] means that another connection, list or
    /// check is still in use, [`std::io::ErrorKind::TimedOut`] that a deadline
    /// passed.
    #[error("Bluetooth helper failed during {context}")]
    BluetoothHelper {
        /// What was being done.
        context: String,
        /// The error of the process or of its pipes.
        source: std::io::Error,
    },

    /// Several paired devices have the requested name. Use the address.
    #[error(
        "multiple paired Bluetooth devices have the requested name; pass an exact Bluetooth address instead"
    )]
    BluetoothDeviceNameAmbiguous,

    /// A Bluetooth call was cancelled.
    #[error("Bluetooth helper open was interrupted")]
    BluetoothOpenInterrupted,

    /// There is no such device.
    #[error("no matching device found")]
    NotFound,

    /// The connection is closed or was lost.
    #[error("transport connection lost")]
    Disconnected(
        /// The underlying I/O error.
        #[source]
        std::io::Error,
    ),

    /// Writing failed.
    #[error("transport write failed")]
    Write(
        /// The underlying I/O error.
        #[source]
        std::io::Error,
    ),

    /// Reading failed.
    #[error("transport read failed")]
    Read(
        /// The underlying I/O error.
        #[source]
        std::io::Error,
    ),

    /// The transport cannot open its connection again. Create a new one.
    #[error("this transport cannot reopen its connection")]
    ReopenUnsupported,
}
