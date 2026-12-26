#![doc = include_str!("../README.md")]
//!
//! ## Tasks
//!
//! Beside the calls of [`UsbRadio`], which the table above lists:
//!
//! | To | Use |
//! |---|---|
//! | find a setting by its number, its name or a word | [`Setting`], and [`settings::Menu`] for every number of the radio's menu |
//! | send commands over a connection of your own | [`Radio::new`], or [`Radio::new_bluetooth`]; [`radio`] lists the methods by task |
//! | get an event for each change | [`UsbRadio::watch`] or [`Radio::watch`], and [`StatusEvent`] |
//! | send and receive packets over a connection of your own | [`Radio::enter_kiss`]; [`radio::kiss`] says at which port |
//! | give the packets to another program | [`Radio::start_kiss_on_other_port`] |
//! | read and change the channels, or one of the lists | [`memory`], which has a type for each |
//! | work with a `.d750` file | [`Settings::from_d750`], [`file::D750File`], [`memory::Configuration`] |
//! | see what differs between two radios or files | [`Settings::differences`], [`memory::Configuration::diff`] |
//! | read and write lists on the memory card | [`memory::card`] |
//! | read and write the addresses of reflectors and repeaters on the memory card | [`ReflectorHosts`], [`RepeaterHosts`] |
//! | make a start-up picture from a BMP file | [`StartupPicture::from_bmp`] |
//! | put only some of the memory back | [`memory::restore::RestorePlan`] |
//! | reset the radio over a connection of your own | [`Radio::reset`] |
//! | run a programming session of your own | [`Radio::enter_mcp`] and [`radio::programming`] |
//! | use the radio as a D-STAR modem over a connection of your own | [`radio::terminal`] |

// The extractor and proptest are dev-dependencies of the integration tests;
// the library's own unit-test target sees them too and must name them.
#[cfg(test)]
use mcp_d75_extract as _;
#[cfg(test)]
use proptest as _;

pub use error::{
    AckStage, CommandName, Error, FileError, McpError, McpWriteOperation, ProtocolError,
    ReplyField, ReplyFieldError, SchemaError, SettingName, TimeoutOperation, ValidationError,
};
pub use file::{
    D750File, D750Layout, HostAddress, HostFileError, ReflectorHosts, ReflectorName, RepeaterHosts,
    UnreadFill,
};
pub use memory::{
    AccessPoint, AccessPointError, AccessPointList, AccessPointSecurity, Channels, ChannelsError,
    Configuration, MemoryPart, PairedDevice, PairedDeviceError, PairedDeviceList, PatchPlanner,
    PatchSet, StartupPicture, StartupPictureError, TerminalGatewayRoute,
};
pub use pc_output::PcOutput;
pub use protocol::cat::{Command, Response};
pub use protocol::line::{CatLine, CatMnemonic};
pub use protocol::mcp::regions;
pub use radio::backup::{McpBackupOutcome, McpBackupReport, McpBackupStage};
pub use radio::kiss::{KissModeError, KissSession};
pub use radio::menu::{MenuAssignment, MenuUpdateError, MenuUpdatePlan, ScopedMenuField};
pub use radio::probe::{McpProbeOutcome, McpProbeReport, McpProbeSegment, McpProbeStage};
pub use radio::programming::{McpCompareExchangeReport, PageReplacement};
pub use radio::readiness::{
    ControlHost, ControlStage, ObservationReport, ReadinessReport, SettleReport, SystemControlHost,
    await_continuous_enumeration, await_settled, observe_control, verify_readiness,
};
pub use radio::session::SessionExit;
pub use radio::terminal::lifecycle::{
    LifecycleError, RestorationError, RestorationReport, RestorationState, TerminalLifecycle,
    TerminalRecovery, TerminalStartup,
};
pub use radio::terminal::session::{
    TerminalJournal, TerminalPhase, TerminalProgramError, TerminalProgramReport, TerminalRequest,
    program_terminal,
};
pub use radio::terminal::transition::{
    ModemHost, ModemOpenFailure, ProvenModem, TransitionError, TransitionReport, acquire_modem,
};
pub use radio::terminal::{
    TerminalGatewayIdentity, TerminalPlan, TerminalPlanError, TerminalTarget,
};
pub use radio::text_field_update::{
    SessionGuards, TextFieldUpdateSessionError, TextFieldUpdateSessionOutcome,
    TextFieldUpdateSessionReport, TextFieldUpdateSessionStage, TextFieldUpdateWriteDisposition,
};
pub use radio::{Identity, Progress, Radio, WRITE_TARGETS, WriteTarget};
pub use settings::{Change, Setting, Settings};
pub use status::{BandStatus, LiveStatus, Status, StatusEvent};
pub use transport::{TMD750_MSC_PID, UsbRole};
pub use types::{
    Address, Band, DvGatewayMode, FirmwareIdentity, IMAGE_LENGTH, Market, OperatingMode, Page,
    PhysicalChannel, Profile, RadioModel, RadioType, Region, ResetKind, SelectableMode,
    StoredChannel, StoredChannelEntry,
};
pub use usb::{UsbRadio, UsbRadioError};

// Descendant modules use these lexical macros, so this declaration precedes
// their declarations even though its name sorts after `file`.
#[macro_use]
mod macros;

pub mod error;
pub mod file;
pub mod memory;
mod pc_output;
pub mod protocol;
pub mod radio;
pub mod settings;
pub mod status;
pub mod transport;
pub mod types;
pub mod usb;
