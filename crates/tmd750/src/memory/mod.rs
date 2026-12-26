//! The memory of the radio: its settings, channels and lists.
//!
//! A [`Configuration`] holds what was read of the memory, from a radio or from
//! a file. Each list has a type with the same calls: `regions` says where the
//! list is in the memory, `read` takes it out of a configuration, and `store`
//! puts it back after a change. [`UsbRadio::change_memory`] reads the memory of
//! a radio, lets a function change it this way, and writes what changed.
//!
//! | For | Use |
//! |---|---|
//! | settings, by the names and values of the radio | [`settings`](crate::settings) |
//! | the fields of the menu, by their names in the registry | [`menu_field`], [`Configuration::field`], [`Configuration::set_field`], [`MenuUpdatePlan`] |
//! | the texts of the menu | [`TextSetting`] |
//! | the settings of Reflector Terminal Mode | [`ReflectorTerminalPreflight`], [`TerminalPlan`] |
//! | the memory, CALL and weather channels and the memory groups | [`Channels`] |
//! | the VFO | [`vfo::VfoMemory`] |
//! | the DTMF and `EchoLink` memories | [`dtmf::DtmfMemories`] |
//! | the D-STAR repeaters and hotspots | [`repeater_list::RepeaterList`] |
//! | the names of the regions, countries and groups of repeaters | [`repeater_list::RepeaterNames`] |
//! | the D-STAR callsigns to call | [`callsign_list::CallsignList`] |
//! | the own callsigns for D-STAR, read only | [`MyCallsignList`] |
//! | the received D-STAR calls | [`rx_history::RxHistory`] |
//! | the sent D-STAR calls | [`tx_history::TxHistory`] |
//! | the reflectors that the radio was linked to | [`tx_history::LinkHistory`] |
//! | the Mic-E codes of radio models | [`mic_e::MicETypeCodeTables`] |
//! | the stored GPS positions and the target point | [`position::PositionMemory`] |
//! | the received APRS stations | [`aprs_stations::AprsStations`] |
//! | the received and sent APRS messages | [`aprs_messages::AprsMessages`] |
//! | the names of the voice messages, and how they are repeated | [`voice_message::VoiceMessages`] |
//! | where the DV Gateway sends a call to | [`gateway_destination::GatewayDestinations`] |
//! | the Wi-Fi networks | [`AccessPointList`] |
//! | the paired Bluetooth devices | [`PairedDeviceList`] |
//! | the start-up picture | [`StartupPicture`] |
//! | reading any part of a radio's memory | [`UsbRadio::read_memory`] |
//! | what a backup or a `.d750` file holds | [`Configuration::from_backup`], [`Configuration::from_d750`] |
//! | comparing two configurations | [`Configuration::diff`] |
//! | the pages to write after a change | [`Configuration::replacements`] |
//! | one name or callsign, written in one session and checked in a second | [`TextFieldUpdate`] |
//! | naming what a backup has only on request | [`MemoryPart`] |
//! | restoring a saved configuration | [`UsbRadio::restore`], [`restore::RestorePlan`] |
//! | changes in a `.d750` file | [`Configuration::store`] |
//! | lists as files of the microSD card | [`card`] |
//!
//! [`MenuUpdatePlan`]: crate::MenuUpdatePlan
//! [`TerminalPlan`]: crate::TerminalPlan
//! [`UsbRadio::change_memory`]: crate::UsbRadio::change_memory
//! [`UsbRadio::read_memory`]: crate::UsbRadio::read_memory
//! [`UsbRadio::restore`]: crate::UsbRadio::restore

pub use access_point::{AccessPoint, AccessPointError, AccessPointList, AccessPointSecurity};
pub use bluetooth::{PairedDevice, PairedDeviceError, PairedDeviceList};
pub use channels::{
    CallBand, CallChannel, CallChannelEntry, CallMode, ChannelEdit, ChannelNameEdit, Channels,
    ChannelsError, MEMORY_GROUPS, MemoryGroup, WeatherChannelEntry,
};
pub use configuration::{
    ChangedByte, ChangedPage, Configuration, ConfigurationDiff, ConfigurationError, NotRead,
};
pub use menu_fields::{
    MCP_D750_MENU_FIELDS, MCP_D750_SCHEMA_VERSION, MCP_D750_SOURCE_SHA256, MenuField, MenuFieldId,
    menu_field,
};
pub use menu_patch::MenuValueError;
pub(crate) use menu_policy::is_gateway_callsign_text;
pub use menu_policy::{MenuWritePolicy, MenuWritePolicyError};
pub(crate) use my_callsigns::{
    MY_CALLSIGN_ENTRY_SIZE, MY_CALLSIGN_LIST_ADDRESS, MY_CALLSIGN_SELECTION_ADDRESS,
};
pub use my_callsigns::{MyCallsignError, MyCallsignList};
pub use part::MemoryPart;
pub use schema::{FieldDescriptor, PatchPlanner, PatchSet};
pub use startup_picture::{StartupPicture, StartupPictureError};
pub use stored_text::{StoredText, StoredTextError};
pub(crate) use stored_text::{decode_lossy, encode_text};
pub use terminal::{
    ReflectorTerminalPreflight, TerminalFinding, TerminalGatewayMode, TerminalGatewayRoute,
    TerminalMode, TerminalMyCallsignIndex, TerminalPreflightError, TerminalUsbFunction,
    TerminalUsbRoute,
};
pub use text::{TextError, TextMetadata, TextPreview, TextSetting};
pub use text_field_update::{
    ChannelNameText, ChannelNameUpdate, ControlPage, GuardKind, GuardPolicy, My1Callsign,
    My1CallsignUpdate, NoGuards, Pm1Name, Pm1NameUpdate, PmOffGatewayFinal, PmOffGatewayFresh,
    PmOffGatewayGuards, TextField, TextFieldUpdate, TextFieldUpdateError, TextFieldUpdateEvent,
    TextFieldUpdateSession, TextFieldUpdateStatus, TextValue,
};

pub mod access_point;
mod aprs_list;
pub mod aprs_messages;
pub mod aprs_stations;
pub mod bluetooth;
pub mod callsign_list;
pub mod card;
mod chain;
pub mod channels;
pub(crate) mod configuration;
pub mod dtmf;
pub mod gateway_destination;
mod history;
pub mod menu_fields;
mod menu_patch;
mod menu_policy;
pub mod mic_e;
mod my_callsigns;
pub mod part;
pub mod position;
mod record;
pub mod repeater_list;
pub mod restore;
pub mod rx_history;
pub mod schema;
pub mod startup_picture;
mod stored_text;
mod terminal;
mod text;
mod text_field_update;
pub mod tx_history;
pub mod vfo;
pub mod voice_message;

/// The version of the program MCP-D750 from which the registry of menu fields
/// was made.
///
/// It is no firmware version: [`WRITE_TARGETS`](crate::radio::WRITE_TARGETS)
/// names the radios that this crate writes to.
pub const MCP_D750_PROGRAM_VERSION: &str = "1.00";
