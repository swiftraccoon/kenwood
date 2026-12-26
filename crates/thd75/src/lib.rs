#![deny(unsafe_code)]
// The examples of the README use the feature `dstar`.
#![cfg_attr(feature = "dstar", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "dstar"),
    doc = "Controls a Kenwood TH-D75; see the README."
)]

// `unused_crate_dependencies` wants a use of every dependency. The unit tests
// see all dev-dependencies, but only `tests/` and `examples/` use these.
#[cfg(test)]
use aprs_station as _;
#[cfg(test)]
use proptest as _;
#[cfg(test)]
use serde_json as _;

pub use error::Error;
pub use radio::diagnostics::{LinkDiagnosis, LinkHealth};
pub use radio::if_tap::{
    IfTapConfig, IfTapEnterError, IfTapRestoreReport, IfTapRestoreStep, IfTapSavedState,
    IfTapSession,
};
pub use radio::kiss::{KissModeError, KissSession};
pub use radio::monitor::{CatMonitor, MonitorEvent, MonitorSubscription};
pub use radio::programming::{McpPage, McpSession, McpWriteProgress, WritableMcpPage};
pub use radio::state_monitor::{BandState, StateChange, StateMonitor};
pub use radio::terminal_mode::{TerminalModeTransition, TerminalModeTransitionError};
pub use radio::{FirmwareProfile, Radio};
#[cfg(target_os = "macos")]
pub use transport::BluetoothTransport;
pub use transport::{EitherTransport, SerialTransport};
pub use types::{
    ChannelDisplayName, FirmwareIdentity, HardwareVariant, ModelCode, RadioModel, RadioRegion,
    RadioType, RegularChannel, SerialInformation, SerialNumber,
};

pub use file::RadioConfig;
pub use memory::{MemoryError, MemoryImage};
pub use session::ReconnectPolicy;

#[cfg(feature = "dstar")]
pub use dstar_gateway::{DstarGateway, PersistentMmdvm, TransientMmdvm};
#[cfg(feature = "dstar")]
pub use radio::DesyncedRadio;
#[cfg(feature = "dstar")]
pub use radio::mmdvm_session::{MmdvmSession, MmdvmShutdown};

#[cfg(feature = "dstar")]
pub mod dstar_gateway;
pub mod error;
pub mod file;
pub mod memory;
pub mod protocol;
pub mod radio;
pub mod recovery;
pub mod screen;
pub mod session;
#[cfg(test)]
mod test_folder;
pub mod transport;
pub mod types;
pub mod verify;
