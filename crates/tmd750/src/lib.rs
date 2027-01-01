#![doc = include_str!("../README.md")]
//!
//! ## Tasks
//!
//! [`TmD750`] has one call for each of these:
//!
//! | To | Use |
//! |---|---|
//! | find the radio on USB, or name its port | [`TmD750::find`], [`TmD750::find_port`], [`TmD750::at`] |
//! | use a paired radio | `TmD750::bluetooth` and `TmD750::bluetooth_at`, with the feature `bluetooth` |
//! | wait for a radio that was just turned on | [`TmD750::wait_until_ready`] |
//! | see what it is doing, or get an event for each change | [`TmD750::read_status`], [`TmD750::watch`], [`StatusEvent`] |
//! | know where it is, or follow it | [`TmD750::read_position`], [`Radio::read_position`] |
//! | turn WLAN off [before several of the calls below](tm_d750#wlan), and on again | [`TmD750::turn_wlan_off`], [`TmD750::turn_wlan_on`] |
//! | read or change settings | [`TmD750::read_settings`], [`TmD750::read_setting`], [`TmD750::change_settings`] |
//! | find a setting by its number, its name or a word | [`Setting`], and [`settings::Menu`] for every number of the radio's menu |
//! | see what was changed since it was new | [`Settings::differences_from_defaults`] |
//! | read or change channels and lists | [`TmD750::read_memory`], [`TmD750::change_memory`]; [`memory`] has a type for each |
//! | choose the repeater of DR mode, and whom to call through it | [`DrSelection`](memory::dr::DrSelection) in [`TmD750::change_memory`] |
//! | send an APRS message, which the radio repeats until it is acknowledged | [`AprsMessages::send`](memory::aprs_messages::AprsMessages::send) in [`TmD750::change_memory_with`] |
//! | save all of this, and put it back | [`TmD750::back_up`], [`TmD750::restore`] |
//! | the same with Wi-Fi networks, paired devices, stored positions, pictures and what was received | [`TmD750::back_up_with`], [`TmD750::change_memory_with`], [`TmD750::restore_with`], [`MemoryPart`] |
//! | make a file that the radio can import from its memory card (Menu 810) | [`TmD750::back_up_for_card`] |
//! | choose the picture it starts with | [`TmD750::change_startup_picture`], [`StartupPicture::from_bmp`] |
//! | lock its keys | [`Setting::KeyLock`] with [`TmD750::change_settings`] |
//! | copy a profile, or put one back to its defaults | [`Configuration::copy_profile`], [`Configuration::reset_profile`] in [`TmD750::change_memory`] |
//! | put all of it back to its defaults | [`TmD750::reset`] |
//! | send and receive packets | [`TmD750::enter_kiss`] |
//! | talk to D-STAR reflectors | [`TmD750::run_terminal`], [`TmD750::start_terminal`] |
//! | exchange data with other stations over D-STAR | [`TmD750::run_dstar_data`] |
//! | show how far a call is, or stop it | [`TmD750::on_progress`], [`TmD750::stop_when`], [`TmD750::stop_handle`] |
//!
//! [`TmD750::connect`] returns a [`Radio`], which sends commands while the
//! radio goes on receiving. [`radio`] lists all of its methods by task:
//!
//! | To | Use |
//! |---|---|
//! | tune a band, step, or go to a channel | [`Radio::tune`], [`Radio::step`], [`Radio::recall_channel`] |
//! | store memory channels | [`Radio::write_memory_channel`], [`Radio::program_memory_channels`] |
//! | transmit, or find out whether it does | [`Radio::transmit_for`], [`Radio::transmit_until`], [`Radio::transmitting_band`] |
//! | turn on APRS | [`Radio::set_tnc_mode`] |
//! | send one beacon, or turn the automatic ones on or off | [`Radio::send_aprs_beacon`], [`Radio::toggle_aprs_beacons`] |
//! | get packets, waypoints, GPS and D-STAR data that the radio sends by itself | [`Radio::next_output`], [`PcOutput`] |
//! | give the packets to another program | [`Radio::start_kiss_on_other_port`] |
//! | send a command that has no method | [`Radio::send_cat_line`] |
//! | run a programming session of your own | [`Radio::enter_mcp`] and [`radio::programming`] |
//!
//! These need no radio:
//!
//! | To | Use |
//! |---|---|
//! | read or change a `.d750` file | [`Settings::from_d750`], [`D750File`], [`Configuration`] |
//! | see what differs between two radios or files | [`Settings::differences`], [`Configuration::diff`] |
//! | put only some of the memory back | [`memory::restore::RestorePlan`] |
//! | find the repeaters around a place | [`RepeaterList::nearest_to`](memory::repeater_list::RepeaterList::nearest_to) |
//! | read and write lists on the memory card | [`memory::card`] |
//! | read and write the addresses of reflectors and repeaters on the memory card | [`file::ReflectorHosts`], [`file::RepeaterHosts`] |
//!
//! Some things need the keys of the radio:
//! [this list](radio#what-only-the-radio-can-do) has them. A program at the
//! computer can also hear the radio: see [its sound](radio#sound).
//!
//! ## Where a type is
//!
//! This page has the types that a program begins with. Every other type is in
//! the module of its subject, and only there:
//!
//! | Module | Holds |
//! |---|---|
//! | [`types`] | the values of commands: frequencies, tones, channel numbers, callsigns |
//! | [`memory`] | the channels, the lists and all else that the radio stores |
//! | [`settings`] | the settings, their values and what changing them needs |
//! | [`tm_d750`] | what the calls of [`TmD750`] report |
//! | [`status`] | what the radio is doing |
//! | [`error`] | the causes of an [`Error`] |
//! | [`radio`] | what a program needs that works with a [`Radio`] itself, KISS and programming sessions too |
//! | [`file`](mod@file) | the files of the memory card |
//! | [`transport`] | the ports of the radio |
//! | [`protocol`] | the lines and frames that go over the cable |
//!
//! ## A connection of your own
//!
//! A program that opens and closes the port itself gives it to a [`Radio`]:
//!
//! ```rust,no_run
//! use kenwood_tmd750::transport::{DEFAULT_BAUD, RadioPort};
//! use kenwood_tmd750::{Band, Radio};
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let port = RadioPort::open("/dev/cu.usbmodem101", DEFAULT_BAUD)?;
//!     let mut radio = Radio::new(port);
//!     println!("{}", radio.identify_or_end_kiss().await?);
//!     println!("Band A: {}", radio.get_frequency(Band::A).await?);
//!     radio.close().await?;
//!     Ok(())
//! }
//! ```

// The examples and the integration tests have these dev-dependencies. The
// library's own unit-test target sees them, too, and must name them.
#[cfg(test)]
use dstar_gateway_core as _;
#[cfg(test)]
use dstar_station as _;
#[cfg(test)]
use mcp_d75_extract as _;
#[cfg(test)]
use proptest as _;

// With `inline`, the first page says what each of them is.
#[doc(inline)]
pub use error::Error;
#[doc(inline)]
pub use file::D750File;
#[doc(inline)]
pub use memory::{Channels, Configuration, MemoryPart, StartupPicture};
pub use pc_output::PcOutput;
#[doc(inline)]
pub use radio::kiss::KissSession;
#[doc(inline)]
pub use radio::{Identity, Radio};
#[doc(inline)]
pub use settings::{Change, Setting, Settings};
#[doc(inline)]
pub use status::{LiveStatus, Status, StatusEvent};
#[doc(inline)]
pub use tm_d750::{TmD750, TmD750Error};
#[doc(inline)]
pub use types::{Band, Profile};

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
pub mod tm_d750;
#[doc(alias = "USB hub")]
pub mod transport;
pub mod types;
