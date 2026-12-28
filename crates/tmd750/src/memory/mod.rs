//! The memory of the radio: its settings, channels and lists.
//!
//! A [`Configuration`] holds what was read of the memory, from a radio or from
//! a file. Each list has a type with the same calls: `regions` says where the
//! list is in the memory, `read` takes it out of a configuration, and `store`
//! puts it back after a change. [`TmD750::change_memory`] reads the memory of
//! a radio, lets a function change it this way, and writes what changed.
//!
//! | For | Use |
//! |---|---|
//! | settings | [`settings`](crate::settings), which has the names and values of the radio's menu |
//! | the memory, CALL, weather and APRS channels and the memory groups | [`Channels`] |
//! | the VFO | [`vfo::VfoMemory`] |
//! | the repeater and the destination of a band in DR mode | [`dr::DrSelection`] |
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
//! | reading any part of a radio's memory | [`TmD750::read_memory`] |
//! | what a backup or a `.d750` file holds | [`Configuration::from_backup`], [`Configuration::from_d750`] |
//! | comparing two configurations | [`Configuration::diff`] |
//! | the pages to write after a change | [`Configuration::replacements`] |
//! | copying a profile to another one | [`Configuration::copy_profile`] |
//! | putting a profile back to its defaults | [`Configuration::reset_profile`] |
//! | naming what a backup has only on request | [`MemoryPart`] |
//! | restoring a saved configuration | [`TmD750::restore`], [`restore::RestorePlan`] |
//! | changes in a `.d750` file | [`Configuration::store`] |
//! | lists as files of the microSD card | [`card`] |
//! | the settings once more, by the names that Kenwood's program has for them and with fewer checks | [`menu_field`], [`Configuration::field`], [`Configuration::set_field`], [`TextSetting`], [`MenuUpdatePlan`] |
//!
//! [`MenuUpdatePlan`]: crate::radio::menu::MenuUpdatePlan
//! [`TmD750::change_memory`]: crate::TmD750::change_memory
//! [`TmD750::read_memory`]: crate::TmD750::read_memory
//! [`TmD750::restore`]: crate::TmD750::restore

pub use access_point::{
    ACCESS_POINT_LIST_ENTRIES, AccessPoint, AccessPointError, AccessPointList, AccessPointSecurity,
};
pub use bluetooth::{PAIRED_DEVICE_SLOTS, PairedDevice, PairedDeviceError, PairedDeviceList};
pub use channels::{
    CallBand, CallChannel, CallChannelEntry, CallMode, ChannelEdit, Channels, ChannelsError,
    MEMORY_GROUPS, MemoryGroup, WeatherChannelEntry,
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
pub use my_callsigns::{MyCallsign, MyCallsignError, MyCallsignList};
pub use part::MemoryPart;
pub use schema::{FieldDescriptor, PatchPlanner, PatchSet};
pub use startup_picture::{StartupPicture, StartupPictureError};
pub use stored_text::{StoredText, StoredTextError};
pub(crate) use stored_text::{decode_lossy, encode_text};
pub use text::{TextError, TextMetadata, TextPreview, TextSetting};

mod access_point;
mod aprs_list;
pub mod aprs_messages;
pub mod aprs_stations;
mod bluetooth;
pub mod callsign_list;
pub mod card;
mod chain;
pub(crate) mod channels;
pub(crate) mod configuration;
pub mod dr;
pub mod dtmf;
pub mod gateway_destination;
mod history;
mod menu_fields;
mod menu_patch;
mod menu_policy;
pub mod mic_e;
mod my_callsigns;
pub(crate) mod part;
pub mod position;
mod record;
pub mod repeater_list;
pub mod restore;
pub mod rx_history;
mod schema;
mod startup_picture;
mod stored_text;
mod text;
pub mod tx_history;
#[cfg(test)]
mod unchanged_tests;
pub mod vfo;
pub mod voice_message;

/// The version of the program MCP-D750 from which the registry of menu fields
/// was made.
///
/// It is no firmware version: [`WRITE_TARGETS`](crate::radio::WRITE_TARGETS)
/// names the radios that this crate writes to.
pub const MCP_D750_PROGRAM_VERSION: &str = "1.00";
