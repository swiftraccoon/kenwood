//! The radio's settings, by name and menu number, with the values it shows.
//!
//! A [`Setting`] is one thing to set, such as [`Setting::BeepVolume`], which is
//! Menu 921 at the radio. It knows what it is called, what it does, what it
//! accepts and what a new radio holds:
//!
//! ```
//! use kenwood_tmd750::Setting;
//!
//! let setting: Setting = "921".parse()?;
//! assert_eq!(setting, Setting::BeepVolume);
//! assert_eq!(setting.to_string(), "Menu 921 Beep Volume");
//! assert_eq!(setting.accepts().to_string(), "Level 1 to Level 7");
//! assert_eq!(setting.factory_default(), Some("Level 5"));
//! println!("{}", setting.description());
//! # Ok::<(), kenwood_tmd750::settings::UnknownSetting>(())
//! ```
//!
//! | To | Use |
//! |---|---|
//! | read what a radio is set to | [`TmD750::read_settings`](crate::TmD750::read_settings) |
//! | change settings of a radio | [`Setting::to`] and [`TmD750::change_settings`](crate::TmD750::change_settings) |
//! | read what is set in a `.d750` file | [`Settings::from_d750`] |
//! | see what changes would do | [`Settings::plan`] |
//! | see what was changed since the radio was new | [`Settings::differences_from_defaults`] |
//! | compare two radios or files | [`Settings::differences`] |
//! | see whether a port takes commands, and what else it is used for | [`Settings::port_taken_by`], [`Settings::port_use`] |
//! | find a setting by a part of its name | [`Setting::matching`] |
//! | see whether a restored backup changes a setting | [`Setting::is_kept_by_restore`] |
//! | list every setting | [`Setting::ALL`] |
//! | look up a menu number | [`Menu::new`] and [`Menu::settings`] |
//!
//! # Values
//!
//! A [`Value`] is written the way the radio shows it: `On`, `Level 3`,
//! `10 sec`, `N0CALL-9`. [`Setting::to`] takes the same words and makes a
//! [`Change`] of them. It is not strict about capitals, spaces and units, and
//! it refuses what the setting does not accept with a message that says what it
//! does. A name, a message or an address is stored as it is given;
//! [`Setting::accepts`] tells which characters it can have.
//!
//! ```
//! use kenwood_tmd750::Setting;
//!
//! assert_eq!(Setting::VoxDelay.to("750ms")?.value(), &"750 ms");
//! let refused = Setting::VoxDelay.to("800 ms");
//! assert_eq!(
//!     refused.map_err(|error| error.to_string()),
//!     Err("Menu 152 VOX Delay accepts 250 ms, 500 ms, 750 ms, 1000 ms, 1500 ms, \
//!          2000 ms or 3000 ms"
//!         .to_owned()),
//! );
//! # Ok::<(), kenwood_tmd750::settings::InvalidValue>(())
//! ```
//!
//! # Profiles
//!
//! The radio holds most settings six times: once for each of the programmable
//! memory (PM) profiles PM1 to PM5, and once for use without a profile, PM Off.
//! A change goes to the [`Profile`](crate::Profile) in use, unless
//! [`Change::in_profile`] names another. [`Setting::is_per_profile`] is false
//! for the few settings that hold one value for the whole radio.
//!
//! # Settings that exclude one another
//!
//! Priority Scan and the weather alert cannot both be on, for example.
//! [`PlanError::Rule`] says what has to hold, before anything is written. Such
//! a condition counts when one of its settings is changed; a radio that breaks
//! it already can be changed elsewhere.
//!
//! One condition is about the display. While it shows one band, this one has to
//! be the control band and the PTT band, because the radio stops answering when
//! it is to transmit on the other one. So change [`Setting::ControlBand`] and
//! [`Setting::PttBand`] together then. A profile that breaks this is not
//! recalled either. Only the changes that put old values back ([`Plan::undo`],
//! [`ChangeReport::undo`]) are not refused for this: the PTT band follows the
//! control band back when the display hides its old value.
//!
//! # Values that need a permission
//!
//! These are refused, before anything is written, unless the change allows
//! them:
//!
//! | What the value can do | Allow it with |
//! |---|---|
//! | The radio transmits without anyone pressing PTT, or calls for help: VOX, automatic beacons | [`Change::allow_transmit`] |
//! | The computer loses the radio: USB Function Mass Storage, Terminal Mode | [`Change::allow_disconnect`] |
//! | The operation panel runs a part of the text as a command: the address of a host list with `;` in it | [`Change::allow_shell_commands`] |
//!
//! [`Change::effect`] tells which one a change needs, and the documentation of
//! a [`Setting`] names the values.
//!
//! - [`TmD750::change_settings`](crate::TmD750::change_settings) and
//!   [`Configuration::change_settings`](crate::memory::Configuration::change_settings)
//!   take the permission with the change.
//! - Recalling a profile that holds such a value needs it too, for the change
//!   of [`Setting::ActiveProfile`].
//! - [`TmD750::restore`](crate::TmD750::restore) takes none. The radio keeps
//!   its own value, and [`RestoreReport::kept`] lists the setting.
//!
//! [`Change::allow_transmit`] is for settings with which the radio transmits by
//! itself later. A call that is named after the act is its own permission:
//! [`Radio::transmit`](crate::Radio::transmit),
//! [`DataSession::send`](crate::radio::dstar_data::DataSession::send) and
//! [`AprsMessages::send`](crate::memory::aprs_messages::AprsMessages::send).
//!
//! [`Settings::port_taken_by`] tells whether a port takes commands with these
//! settings.
//!
//! # Other connections
//!
//! [`TmD750`](crate::TmD750) reaches every setting. A connection of your own
//! reaches those that [have a command](Setting::has_command) with
//! [`Radio::get_setting`](crate::Radio::get_setting) and
//! [`Radio::set_settings`](crate::Radio::set_settings). For the others, read
//! [`Settings::pages`] in a programming session, work out the changes with
//! [`Settings::plan`], and give [`Plan::replacements`] to
//! [`McpSession::compare_exchange_pages`]. When the settings come from an
//! earlier session or a file, give it [`Plan::guarded_replacements`] instead:
//! it then refuses the plan if the radio was changed since in a way that
//! matters.
//!
//! # What is not a setting
//!
//! Memory channels, lists, recordings and the files of the microSD cards are no
//! settings. [`Menu::access`] tells how the library reaches such a menu, and
//! [`radio`](crate::radio#what-only-the-radio-can-do) lists what needs the keys
//! of the radio.
//!
//! [`McpSession::compare_exchange_pages`]: crate::radio::programming::McpSession::compare_exchange_pages

// The settings table uses `label_text!`, which `labels!` defines, so the module
// is declared before `catalog`.
#[macro_use]
mod labels;

mod angle;
mod catalog;
mod change;
mod choices;
mod command;
#[cfg(test)]
pub(crate) mod fixture;
mod icons;
mod kind;
mod menu;
mod numbers;
mod plan;
mod ports;
mod report;
mod rules;
mod setting;
mod text;
mod typed;
mod value;
mod view;

pub use catalog::Setting;
pub use change::{Change, Effect, InvalidValue};
pub use choices::Choices;
pub use command::CommandError;
pub(crate) use command::check_bluetooth;
pub use icons::Icon;
pub use menu::{Menu, MenuAccess, Section, UnknownMenu};
pub use numbers::{Numbers, Unit};
pub(crate) use plan::check as check_changes;
pub use plan::{Plan, PlanError};
pub use report::{ChangeReport, RestoreReport};
pub use setting::UnknownSetting;
pub use text::Text;
pub use value::{Accepts, Value};
pub use view::{Difference, Settings, SettingsError};
pub(crate) use view::{check_layout, pages_of};
