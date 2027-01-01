//! `kenwood-tmd750` against firmware 1.02. The module [`radio_firmware`] has
//! the tests and says how to run them.

#[path = "../../tmd750/tests/checks/mod.rs"]
mod checks;
mod radio_firmware;

use tmd750_fw::release::FirmwareVersion;

/// The firmware that the emulated radios run.
const VERSION: FirmwareVersion = FirmwareVersion::V102;
