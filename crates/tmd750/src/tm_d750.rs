//! The radio, with one call for each thing to do.
//!
//! [`TmD750`] finds the radio and opens, checks and closes the connection for
//! every call. Read what the radio is set to, change any number of settings
//! together, change its channels and lists, save a backup and put one back,
//! reset it, choose the picture it shows when it is turned on, send and receive
//! packets, use it as a D-STAR modem, or see [what it is doing](crate::status):
//!
//! ```no_run
//! use kenwood_tmd750::{Setting, TmD750};
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let mut radio = TmD750::find()?;
//!     radio.stop_when(tokio::signal::ctrl_c());
//!
//!     let settings = radio.read_settings().await?;
//!     println!("Beep volume: {}", settings.get(Setting::BeepVolume));
//!
//!     let report = radio
//!         .change_settings(
//!             "before.d750",
//!             [
//!                 Setting::BeepVolume.to("Level 3")?,
//!                 Setting::AprsMyCallsign.to("N0CALL-9")?,
//!             ],
//!         )
//!         .await?;
//!     println!("{report}");
//!     Ok(())
//! }
//! ```
//!
//! # USB and Bluetooth
//!
//! [`TmD750::find`] takes a USB port. The main unit and the operation panel
//! each have one. With the feature `bluetooth`, `TmD750::bluetooth` finds the
//! radio that is paired with this computer. Every call works both ways. Over
//! Bluetooth:
//!
//! - The radio holds back its first answer until about 5 seconds after the last
//!   connection was closed, and 20 to 22 seconds after programming mode. The
//!   calls wait for it.
//! - Turning Bluetooth off (Menu 930) needs [`Change::allow_disconnect`].
//! - [`TmD750::reset`] refuses a partial and a full reset, which erase the
//!   paired devices.
//!
//! A radio that was just turned on answers only seconds later:
//! [`TmD750::wait_until_ready`] waits for that.
//!
//! # Commands and programming mode
//!
//! The radio takes [a few settings](crate::Setting::has_command) as normal
//! commands and stays in operation. Everything else is read and written in
//! programming mode: the radio stops receiving, and starts again afterwards. A
//! call uses one programming session for all it has to do, and returns when the
//! radio answers commands again. At every start the radio takes the squelch
//! level and the volume of both bands from the controls on its panel, so what
//! [`Radio::set_squelch`] has set lasts only until then. A volume does not last
//! that long: see [`Radio::set_volume`].
//!
//! A radio that gets no request for a second in programming mode answers
//! nothing more. So a call needs the thread of your runtime that often. Do slow
//! work that blocks a thread in `tokio::task::spawn_blocking` meanwhile. What
//! you give to [`TmD750::on_progress`] has a thread of its own.
//!
//! Turn the WLAN of the radio off at the radio (Menu 710) before such a call.
//! With WLAN on, 2 of 27 programming sessions ended because the radio answered
//! nothing more; with WLAN off, none of about 175 did. The cause is not proven.
//! [`TmD750::change_settings`] is no way around it: it needs such a session
//! itself.
//!
//! # Ending a call early
//!
//! A radio that is left in programming mode answers nothing until it is turned
//! off and on, or starts again by itself 15 minutes later. So a call has to
//! leave that mode before it ends:
//!
//! - [`TmD750::stop_when`] stops it on a signal such as Ctrl-C, and
//!   [`TmD750::stop_handle`] from another task. The call leaves programming
//!   mode and returns [`Failure::Stopped`], within a second in most cases. One
//!   that has begun to write finishes first.
//! - A call that is dropped, by `tokio::time::timeout` or `tokio::select!`, is
//!   stopped in the same way. It ends in the background, and the next call
//!   waits for that. Do not end the program before.
//!
//! If the program is killed in programming mode, turn the radio off and on. The
//! backup has what the radio held before.
//!
//! After a call that has left the radio in programming mode, the next call
//! waits up to 30 seconds for it, and then returns
//! [`Failure::InProgrammingMode`]. A program at a radio that nobody can reach
//! repeats its call until the radio has started again by itself.
//!
//! # Packets
//!
//! [`TmD750::enter_kiss`] makes the radio a modem for packets, such as those of
//! APRS. It stays in this [KISS mode](crate::radio::kiss) when a program is
//! stopped there, and one of its ports takes no commands then. The next call at
//! that port ends the mode first.
//!
//! # D-STAR modem
//!
//! [`TmD750::run_terminal`] makes the radio a modem for a program that connects
//! to D-STAR reflectors, runs the program, and puts the settings back. One USB
//! port of the radio is the modem meanwhile, and the connection in use goes on
//! taking commands. [`TmD750::start_terminal`] only turns this mode on. The
//! radio stays in it until a call turns it off.
//!
//! # What protects the radio
//!
//! - A value that a setting does not accept is refused where it is typed, by
//!   [`Setting::to`]; settings that exclude one another are refused before
//!   anything is written.
//! - [`TmD750::change_settings`], [`TmD750::change_memory`],
//!   [`TmD750::restore`] and [`TmD750::reset`] save the radio's settings,
//!   channels and lists in a new file before they write, and
//!   [`TmD750::change_startup_picture`] the old picture. They never overwrite a
//!   file.
//! - Only the parts of the memory that change are written. Each is read again
//!   just before, and compared with what the change was worked out from, and
//!   read back afterwards.
//! - Writing needs a radio of [`WRITE_TARGETS`](crate::radio::WRITE_TARGETS).
//! - A value with which the radio transmits by itself, loses the computer or
//!   runs a text as a command
//!   [needs a permission](crate::settings#values-that-need-a-permission).
//! - What another program sends to the radio could end programming mode
//!   halfway. So a call keeps the other USB ports of the radio open meanwhile,
//!   if they are connected, and fails before it begins if another program has
//!   one.
//!
//! A write that gets lost on the way is sent once more in the same session. No
//! call begins another session to finish a change, and only
//! [`TmD750::run_terminal`] takes its changes back. When a call fails,
//! [`TmD750Error`] says whether anything was written and what to do.
//!
//! [`Change::allow_disconnect`]: crate::Change::allow_disconnect
//! [`Setting::to`]: crate::Setting::to

use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;

use tokio::task::JoinHandle;

use crate::radio::programming::SessionExit;
use crate::radio::readiness::{ControlHost, ControlStage, SystemControlHost};
use crate::radio::{Identity, Radio};
use crate::transport::reenumeration::OtherRadios;
use crate::transport::{DEFAULT_BAUD, Endpoint};

use neighbors::Seen;
use port::Condition;
use stop::Observer;

pub use crate::radio::session::{SessionReport, SessionStep};
pub use error::{Failure, FindError, TerminalError, TmD750Error, Written};
pub use memory::MemoryReport;
pub use startup_picture::StartupPictureReport;
pub use stop::StopHandle;
pub use terminal::Terminal;

mod backup;
mod error;
mod find;
mod kiss;
mod memory;
mod neighbors;
mod others;
mod port;
mod reset;
mod session;
mod settings;
#[cfg(test)]
mod simulator;
mod startup_picture;
mod status;
mod stop;
mod terminal;
#[cfg(test)]
mod tests;

/// A TM-D750 at a USB port of the computer, or paired with it.
///
/// It keeps no connection open: each call opens one, checks that a TM-D750
/// answers, and closes it. It follows the radio when the port gets another name
/// at a restart, and with several radios connected it does not go on with
/// another one: it compares their serial numbers.
///
/// A call that is dropped leaves the radio in order, but only in the
/// background: see [how to end a call early](self#ending-a-call-early).
pub struct TmD750<H = SystemControlHost> {
    host: H,
    endpoint: Endpoint,
    baud: NonZeroU32,
    observer: Observer,
    stop: StopHandle,
    condition: Condition,
    /// Whether the panel's port was steady since the radio started, as far as is
    /// known.
    is_steady: bool,
    /// When a call has last waited until that port was steady.
    settled_at: Option<Duration>,
    /// The radio that answered the last time.
    identity: Option<Identity>,
    /// Which one that was and where, if it is on USB.
    seen: Option<Seen>,
    others: OtherRadios,
    /// The session of a call that may have been dropped.
    running: Option<JoinHandle<SessionExit>>,
}

impl<H: fmt::Debug> fmt::Debug for TmD750<H> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TmD750")
            .field("host", &self.host)
            .field("endpoint", &self.endpoint)
            .field("baud", &self.baud)
            .field("stop", &self.stop)
            .field("condition", &self.condition)
            .finish_non_exhaustive()
    }
}

impl<H: ControlHost> TmD750<H> {
    /// The radio at `endpoint`, with a host of your own, which opens and closes the
    /// connections and can record what is sent. Nothing is opened yet.
    ///
    /// [`Self::find_with`] finds the endpoint on USB. With [`SystemControlHost`],
    /// this is for a paired radio whose channel you want to name yourself
    /// ([`Endpoint::Bluetooth`]).
    pub fn with_host(host: H, endpoint: Endpoint) -> Self {
        Self {
            host,
            endpoint,
            baud: DEFAULT_BAUD,
            observer: Observer::default(),
            stop: StopHandle::default(),
            condition: Condition::Answers,
            is_steady: true,
            settled_at: None,
            identity: None,
            seen: None,
            others: OtherRadios::default(),
            running: None,
        }
    }

    /// Where the radio is reached: a port, or the address of a paired radio. Its
    /// `Display` writes the name of the port or the address.
    ///
    /// ```no_run
    /// let radio = kenwood_tmd750::TmD750::find()?;
    /// println!("The radio is at {}", radio.endpoint());
    /// # Ok::<(), kenwood_tmd750::tm_d750::FindError>(())
    /// ```
    #[must_use]
    pub const fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// The host that opens and closes the connections.
    #[must_use]
    pub const fn host(&self) -> &H {
        &self.host
    }

    /// Open a connection for commands, and check that a TM-D750 answers.
    ///
    /// Use it for everything that is not a setting, such as
    /// [`Radio::set_frequency`]. Drop the connection before the next call on this
    /// `TmD750`, which has to open one itself.
    ///
    /// If a program was stopped in KISS mode at this port, the radio does not
    /// answer. This ends the mode then, which takes three to five seconds. For a
    /// port that does not answer at all, the error comes after about seven. Over
    /// Bluetooth, both take up to ten seconds longer.
    ///
    /// The radio may be turned off and on, or reset, while you have the connection.
    /// The next call waits up to a minute for it.
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Band, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let mut connection = radio.connect().await?;
    /// println!("{}", connection.get_frequency(Band::A).await?);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`] when no connection is made or no TM-D750 answers.
    pub async fn connect(&mut self) -> Result<Radio<H::Connection>, TmD750Error> {
        let (radio, _identity) = self.open(ControlStage::Commands).await?;
        self.condition = Condition::MayRestart;
        Ok(radio)
    }
}
