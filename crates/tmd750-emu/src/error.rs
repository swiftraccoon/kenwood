//! The error type of this crate.

use std::path::PathBuf;

use tmd750_fw::FileError;
use tmd750_fw::firmware::FirmwareError;
use tmd750_fw::hex::HexError;

/// Why an operation of this crate failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EmuError {
    /// A file operation failed. The error names the path.
    #[error(transparent)]
    Io(#[from] FileError),
    /// An output could not be saved or removed.
    /// [`durable_file::Error::took_effect`] tells whether the change was made
    /// all the same.
    #[error(transparent)]
    Save(#[from] durable_file::Error),
    /// There is no file at the path of an input.
    #[error("missing input: {path}")]
    MissingInput {
        /// The path.
        path: PathBuf,
    },
    /// Reading or writing failed where no path is known: a stream of the caller,
    /// the output of a program, or the content of a record.
    #[error("stream error: {0}")]
    Stream(#[from] std::io::Error),
    /// An input is not given, or is not what the operation needs.
    #[error("invalid input: {reason}")]
    InvalidInput {
        /// What is wrong with the input.
        reason: String,
    },
    /// Data of the firmware does not have the expected form.
    #[error(transparent)]
    Firmware(#[from] FirmwareError),
    /// An image, a device tree, a release or a manifest cannot be used.
    #[error(transparent)]
    Image(#[from] tmd750_fw::Error),
    /// A line is not a command of `ex5240-head`.
    #[error(transparent)]
    HeadProtocol(#[from] tmd750_panel::Error),
    /// The operation panel did not answer a request of an update, although it
    /// was sent three times.
    #[error("the operation panel did not answer request {request:#010x}")]
    NoAnswer {
        /// Kind of the request.
        request: u32,
    },
    /// The hexadecimal text of recorded bytes is malformed.
    #[error("invalid hexadecimal text: {0}")]
    InvalidHex(#[from] HexError),
    /// A part of a deck image is too long for its place in the memory or the flash.
    #[error("invalid deck image: {reason}")]
    InvalidDeck {
        /// Which part is too long.
        reason: String,
    },
    /// A recording or another record is malformed or too long, or a request does
    /// not fit the recording.
    #[error("invalid capture: {reason}")]
    InvalidCapture {
        /// What is wrong.
        reason: String,
    },
    /// An option, an address, a limit or an event cannot be used, alone or with
    /// the others.
    #[error("invalid emulator plan: {reason}")]
    InvalidPlan {
        /// What is wrong.
        reason: String,
    },
    /// This host cannot do it, or the firmware version is not known.
    #[error("unsupported: {feature}")]
    Unsupported {
        /// What is missing or not known.
        feature: &'static str,
    },
    /// A program of the host failed. This crate returns a
    /// [`RunOutput`](crate::runner::RunOutput) instead, and leaves it to the caller
    /// to make an error of it.
    #[error("external command {program} failed with status {status}: {stderr}")]
    ExternalCommand {
        /// Name or path of the program.
        program: String,
        /// How it ended.
        status: String,
        /// What it wrote.
        stderr: String,
    },
    /// A text is no JSON or not that of the expected value, or a value cannot be
    /// written as JSON.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The program of an emulated radio cannot go on.
    #[cfg(feature = "unicorn")]
    #[error("the emulated radio has stopped: {reason}")]
    RadioStopped {
        /// What stopped it.
        reason: String,
    },
    /// These bytes are not what an emulated radio has stored.
    #[cfg(feature = "unicorn")]
    #[error(
        "an emulated radio stores {} bytes, not {length}",
        crate::radio::Storage::BYTES
    )]
    InvalidStorage {
        /// How many bytes there are.
        length: usize,
    },
    /// No radio receives a packet of this length.
    #[cfg(feature = "unicorn")]
    #[error("a packet of {length} bytes is too long for the radio")]
    PacketTooLong {
        /// How many bytes the packet has.
        length: usize,
    },
    /// No file on a memory card has this path.
    #[cfg(feature = "unicorn")]
    #[error("a file on a memory card cannot have the path {path:?}")]
    InvalidCardPath {
        /// The path.
        path: String,
    },
    /// Another connection has this port of an emulated radio.
    #[cfg(feature = "unicorn")]
    #[error("{port} is already open")]
    PortInUse {
        /// The port.
        port: crate::radio::Port,
    },
    /// Unicorn refused an operation.
    #[cfg(feature = "unicorn")]
    #[error("unicorn error: {error:?}")]
    Unicorn {
        /// The error of Unicorn.
        error: unicorn_engine::unicorn_const::uc_error,
    },
}

#[cfg(feature = "unicorn")]
impl From<unicorn_engine::unicorn_const::uc_error> for EmuError {
    fn from(error: unicorn_engine::unicorn_const::uc_error) -> Self {
        Self::Unicorn { error }
    }
}

impl EmuError {
    /// [`EmuError::Io`] with this path.
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        FileError::new(path, source).into()
    }
}

/// Result alias for the emulator crate.
pub type Result<T, E = EmuError> = std::result::Result<T, E>;
