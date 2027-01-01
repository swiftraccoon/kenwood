//! What a connected TM-D750 has to do with this library.
//!
//! No test runs without being asked to. `TMD750_PORT` names a USB port of the
//! radio, the one of its operation panel or the one of its main unit. With
//! `--features bluetooth` it can be the address of a paired radio instead. The
//! tests in `reading` change nothing:
//!
//! ```text
//! TMD750_PORT=<port> cargo test -p kenwood-tmd750 --test hardware -- \
//!     --ignored --nocapture reading
//! ```
//!
//! The others change nearly everything, and put it back. `TMD750_BACKUPS` names
//! a folder for what the radio held before. The files in it have the passwords
//! of the Wi-Fi networks as plain text:
//!
//! ```text
//! TMD750_PORT=<port> TMD750_BACKUPS=<folder> cargo test -p kenwood-tmd750 \
//!     --test hardware -- --ignored --nocapture
//! ```
//!
//! They take turns, and need no hand at the radio. Before that:
//!
//! - Disconnect any other TM-D750.
//! - Turn both volume knobs down: the squelch is open at times.
//! - Turn D-STAR data mode off (F, then FROM, in DV or DR mode): the radio
//!   would transmit the commands for one of its ports.
//! - Show both bands, or select the band that is shown, in every profile. No
//!   test begins otherwise.
//!
//! With a cable at each USB port, two programs use the radio at once, D-STAR
//! data mode is on for a moment without any data, and a session whose
//! connection breaks ends at the other port. When `TMD750_PORT` is the one of
//! the operation panel, the main unit is a D-STAR modem for a moment, too, and
//! gets two silent calls with made-up positions.
//!
//! The tests in `commands` and `tasks` print the name of each check that they
//! run. A part of such a name in `TMD750_ONLY` leaves out their other checks.
//! Name the module as well, because the other tests do not look at it:
//!
//! ```text
//! TMD750_ONLY=a_profile TMD750_PORT=<port> TMD750_BACKUPS=<folder> \
//!     cargo test -p kenwood-tmd750 --test hardware -- \
//!     --ignored --nocapture tasks
//! ```
//!
//! TX Inhibit (Menu 110) is on in the profile in use meanwhile, so the radio
//! does not transmit. Only the test in `transmitting` turns it off there, when
//! `TMD750_TRANSMIT` names a frequency in MHz. If its connection breaks at that
//! moment, the radio transmits for half a minute at most (Menu 111).
//!
//! When a test is interrupted or cannot put the radio back, the file
//! `not put back.d750` stays in the folder of this test, and no other one
//! changes the radio. Turn the radio off and on if it does not answer. This
//! puts back all that it held before:
//!
//! ```text
//! TMD750_PORT=<port> TMD750_PUT_BACK=<file> cargo test -p kenwood-tmd750 \
//!     --test hardware -- --ignored --nocapture an_interrupted_test_is_undone
//! ```
//!
//! No file holds the clock. The example `clock` sets it.
//!
//! One test needs no radio but `.d750` files with the memory of one. It finds
//! what the library does not know in them:
//!
//! ```text
//! TMD750_FILES=<folder> cargo test -p kenwood-tmd750 --test hardware -- \
//!     --ignored --nocapture every_file_is_understood
//! ```

use ax25_codec as _;
use checked_newtype as _;
use dstar_station as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

#[path = "../checks/mod.rs"]
mod checks;
mod commands;
mod examples;
mod files;
mod interrupted;
mod losses;
mod person;
mod reading;
mod settings;
mod support;
mod tasks;
mod transmitting;
