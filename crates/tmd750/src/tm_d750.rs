//! The radio on USB, with one call for each thing to do.
//!
//! [`TmD750`] finds the radio and opens, checks and closes the connection for
//! every call. Read what the radio is set to, change any number of settings
//! together, change its channels and lists, save a backup and put one back, reset
//! it, choose the picture it shows when it is turned on, send and receive packets,
//! use it as a D-STAR modem, or see [what it is doing](crate::status):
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
//! # Commands and programming mode
//!
//! The radio takes [a few settings](Setting::has_command) as normal commands and
//! stays in operation. Everything else is read and written in programming mode:
//! the radio stops receiving, and starts again afterwards. A call uses one
//! programming session for all it has to do, and returns when the radio answers
//! commands again. At every start the radio takes the volume and the squelch level
//! of both bands from the controls on its panel, so what
//! [`Radio::set_volume`] and [`Radio::set_squelch`] have set lasts only until then.
//!
//! # Ending a call early
//!
//! A radio that is left in programming mode answers nothing until it is turned off
//! and on. So a call has to leave that mode before it ends:
//!
//! - [`TmD750::stop_when`] stops it on a signal such as Ctrl-C, and
//!   [`TmD750::stop_handle`] from another task. The call leaves programming mode
//!   and returns [`Failure::Stopped`], within a second in most cases. One that has
//!   begun to write finishes first.
//! - A call that is dropped, by [`tokio::time::timeout`] or [`tokio::select!`], is
//!   stopped in the same way. It ends in the background, and the next call waits for
//!   that. Do not end the program before.
//!
//! If the program is killed in programming mode, turn the radio off and on. The
//! backup has what the radio held before.
//!
//! # Packets
//!
//! [`TmD750::enter_kiss`] makes the radio a modem for packets, such as those of
//! APRS. It stays in this [KISS mode](crate::radio::kiss) when a program is stopped
//! there, and one of its ports takes no commands then. The next call at that port
//! ends the mode first.
//!
//! # D-STAR modem
//!
//! [`TmD750::start_terminal`] makes the radio a modem for a program that connects
//! to D-STAR reflectors. One USB port of the radio is the modem then, and the other
//! one goes on taking commands. The radio stays in this mode, too, until a call
//! turns it off.
//!
//! # What protects the radio
//!
//! - A value that a setting does not accept is refused where it is typed, by
//!   [`Setting::to`]; settings that exclude one another are refused before
//!   anything is written.
//! - [`TmD750::change_settings`], [`TmD750::change_memory`], [`TmD750::restore`]
//!   and [`TmD750::reset`] save the radio's settings, channels and lists in a new
//!   file before they write, and [`TmD750::change_startup_picture`] the old
//!   picture. They never overwrite a file.
//! - Only the parts of the memory that change are written. Each is read again
//!   just before, and compared with what the change was worked out from, and read
//!   back afterwards.
//! - Writing needs a radio of [`WRITE_TARGETS`](crate::WRITE_TARGETS).
//! - Values with which the radio transmits by itself or loses the computer need
//!   [`Change::allow_transmit`] or [`Change::allow_disconnect`].
//! - What another program sends to the radio could end programming mode halfway.
//!   When the radio's other USB port is connected too, a call keeps it open
//!   meanwhile, and fails before it begins if another program has it.
//!
//! No write is tried again or taken back by itself. When a call fails,
//! [`TmD750Error`] says whether anything was written and what to do.

use std::fmt;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nmea_codec::Fix;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::error::{Error, FileError};
use crate::file::{D750File, D750Layout, UnreadFill};
use crate::memory::restore::{OperatingModes, RestoreError, RestorePlan};
use crate::memory::{AccessPointList, Configuration, MemoryPart};
use crate::protocol::mcp::regions::{menu_regions, pages_holding};
use crate::radio::programming::PageReplacement;
use crate::radio::readiness::{ControlHost, ControlStage, SystemControlHost};
use crate::radio::session::{Access, BackupFile, Request, Writes};
use crate::radio::{Identity, Radio};
use crate::settings::{
    Change, ChangeReport, CommandError, RestoreReport, Setting, Settings, Value, check_changes,
};
use crate::status::{LiveStatus, Status};
use crate::transport::{DEFAULT_BAUD, SerialCandidate, UsbRole, named_port};
use crate::types::Page;

use error::Details;
use port::Condition;
use session::Planned;

pub use crate::radio::session::{SessionExit, SessionReport, SessionStep};
pub use error::{Failure, FindError, TmD750Error, Written};
pub use memory::MemoryReport;
pub use startup_picture::StartupPictureReport;

mod error;
mod kiss;
mod memory;
mod port;
mod reset;
mod session;
#[cfg(test)]
mod simulator;
mod startup_picture;
mod terminal;
#[cfg(test)]
mod tests;

/// A TM-D750 on USB.
///
/// It keeps no connection open: each call opens the port, checks that a TM-D750
/// answers, and closes the port. It follows the radio when the port gets another
/// name at a restart.
///
/// A call that is dropped leaves the radio in order, but only in the background:
/// see [how to end a call early](self#ending-a-call-early).
pub struct TmD750<H = SystemControlHost> {
    host: H,
    endpoint: SerialCandidate,
    baud: NonZeroU32,
    observer: Observer,
    stop: StopHandle,
    condition: Condition,
    /// Whether the panel's port was steady since the radio started, as far as is
    /// known.
    is_steady: bool,
    /// The radio that answered the last time.
    identity: Option<Identity>,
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

impl TmD750 {
    /// Find the radio among the computer's USB ports. Nothing is opened yet.
    ///
    /// Both the main unit and the operation panel have a USB port. When both are
    /// connected it takes the main unit's, which needs no wait before
    /// programming mode.
    ///
    /// # Errors
    ///
    /// Returns [`FindError::NoRadio`] when there is none, and
    /// [`FindError::Several`] when there is more than one radio to choose from;
    /// then name the port with [`Self::at`].
    pub fn find() -> Result<Self, FindError> {
        Self::find_with(SystemControlHost::new())
    }

    /// Find the radio by the USB port of its main unit, or by the one of its
    /// operation panel. Nothing is opened yet.
    ///
    /// ```no_run
    /// use kenwood_tmd750::{TmD750, UsbRole};
    ///
    /// let radio = TmD750::find_port(UsbRole::OperationPanel)?;
    /// println!("The panel is at {}", radio.port());
    /// # Ok::<(), kenwood_tmd750::tm_d750::FindError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`FindError::NoPort`] when no TM-D750 is connected that way, which is
    /// always so for [`UsbRole::MassStorage`], and [`FindError::Several`] when
    /// several are.
    pub fn find_port(role: UsbRole) -> Result<Self, FindError> {
        Self::find_port_with(SystemControlHost::new(), role)
    }

    /// The radio at `port`, such as `/dev/cu.usbmodem101` or `COM5`, or at the port
    /// to which the symbolic link `port` points, such as one in `/dev/serial/by-id`.
    /// Nothing is opened yet.
    ///
    /// # Errors
    ///
    /// Returns [`FindError::NotTmD750`] unless a USB port of a TM-D750 has that
    /// name.
    pub fn at(port: &str) -> Result<Self, FindError> {
        Self::at_with(SystemControlHost::new(), port)
    }
}

impl<H: ControlHost> TmD750<H> {
    /// [`TmD750::find`] with a host of your own, which opens and closes the port
    /// and can record what is sent.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`TmD750::find`].
    pub fn find_with(mut host: H) -> Result<Self, FindError> {
        let ports = host.enumerate()?;
        let endpoint = match only_port(&ports, UsbRole::MainUnit)? {
            Some(endpoint) => Some(endpoint),
            None => only_port(&ports, UsbRole::OperationPanel)?,
        };
        let endpoint = endpoint.ok_or(FindError::NoRadio)?;
        Ok(Self::new(host, endpoint.clone()))
    }

    /// [`TmD750::find_port`] with a host of your own.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`TmD750::find_port`].
    pub fn find_port_with(mut host: H, role: UsbRole) -> Result<Self, FindError> {
        let ports = host.enumerate()?;
        let endpoint = match role {
            UsbRole::MainUnit | UsbRole::OperationPanel => only_port(&ports, role)?,
            UsbRole::MassStorage => None,
        };
        let endpoint = endpoint.ok_or(FindError::NoPort { role })?;
        Ok(Self::new(host, endpoint.clone()))
    }

    /// [`TmD750::at`] with a host of your own.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`TmD750::at`].
    pub fn at_with(mut host: H, port: &str) -> Result<Self, FindError> {
        let mut ports = host.enumerate()?;
        ports.retain(|port| {
            matches!(
                port.usb_role(),
                Some(UsbRole::MainUnit | UsbRole::OperationPanel)
            )
        });
        let endpoint = named_port(port, &ports).cloned();
        let endpoint = endpoint.ok_or_else(|| FindError::NotTmD750 {
            port: port.to_owned(),
            ports: ports.into_iter().map(|port| port.path).collect(),
        })?;
        Ok(Self::new(host, endpoint))
    }

    fn new(host: H, endpoint: SerialCandidate) -> Self {
        Self {
            host,
            endpoint,
            baud: DEFAULT_BAUD,
            observer: Observer::default(),
            stop: StopHandle::default(),
            condition: Condition::Answers,
            is_steady: true,
            identity: None,
            running: None,
        }
    }

    /// The name of the port in use.
    #[must_use]
    pub fn port(&self) -> &str {
        &self.endpoint.path
    }

    /// The host that opens and closes the port.
    #[must_use]
    pub const fn host(&self) -> &H {
        &self.host
    }

    /// Call `observer` at each step of a call in programming mode, for a display
    /// of its progress. It takes the place of the observer set before.
    ///
    /// The radio waits while `observer` runs, so it has to return at once. When it
    /// panics, the call leaves programming mode before it panics too.
    ///
    /// ```no_run
    /// # let mut radio = kenwood_tmd750::TmD750::find()?;
    /// radio.on_progress(|step| println!("{step}"));
    /// # Ok::<(), kenwood_tmd750::tm_d750::FindError>(())
    /// ```
    pub fn on_progress(&mut self, observer: impl FnMut(SessionStep) + Send + 'static) {
        self.observer.set(Box::new(observer));
    }

    /// A handle that stops a call from another task or a signal handler.
    #[must_use]
    pub fn stop_handle(&self) -> StopHandle {
        self.stop.clone()
    }

    /// Stop the running call, or the next one, when `signal` ends, whatever it
    /// returns.
    ///
    /// It is for one stop: call it again for another signal. With Ctrl-C the program
    /// goes on after the call has failed with [`Failure::Stopped`]:
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// radio.stop_when(tokio::signal::ctrl_c());
    /// let _saved = radio.back_up("radio.d750").await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A program that waits for the same signal between two calls does that with
    /// [`StopHandle::stopped`].
    ///
    /// # Panics
    ///
    /// Panics outside a Tokio runtime.
    pub fn stop_when(&self, signal: impl Future + Send + 'static) {
        let stop = self.stop_handle();
        let _detached = tokio::spawn(async move {
            let _output = signal.await;
            stop.stop();
        });
    }

    /// Open a connection for commands, and check that a TM-D750 answers.
    ///
    /// Use it for everything that is not a setting, such as
    /// [`Radio::set_frequency`]. Drop the connection before the next call on this
    /// `TmD750`, which has to open the port itself.
    ///
    /// If a program was stopped in KISS mode at this port, the radio does not answer.
    /// This ends the mode then, which takes three to five seconds. For a port that
    /// does not answer at all, the error comes after about seven.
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
    /// Returns [`TmD750Error`] when the port does not open or no TM-D750 answers.
    pub async fn connect(&mut self) -> Result<Radio<H::Connection>, TmD750Error> {
        let (radio, _identity) = self.open(ControlStage::Commands).await?;
        self.condition = Condition::MayRestart;
        Ok(radio)
    }

    /// Read every setting of the radio, in all six profiles.
    ///
    /// This uses programming mode: the radio stops receiving and starts again.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing.
    pub async fn read_settings(&mut self) -> Result<Settings, TmD750Error> {
        let pages = Settings::pages().to_vec();
        let configuration = self.read(Access::Read, pages, None).await?;
        Ok(Settings::new(configuration).map_err(Failure::Settings)?)
    }

    /// Read one setting of the profile in use: with a command where the setting
    /// [has one](Setting::has_command), and otherwise like
    /// [`Self::read_settings`].
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing.
    pub async fn read_setting(&mut self, setting: Setting) -> Result<Value, TmD750Error> {
        if !setting.has_command() {
            return Ok(self.read_settings().await?.get(setting));
        }
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let value = radio.get_setting(setting).await;
        let closed = self.close(radio.into_transport()).await;
        let value = value.map_err(Failure::of_command)?;
        closed?;
        Ok(value)
    }

    /// Read what the radio is doing now: the frequency, mode, channel and signal of
    /// both bands, and the rest of what [`Status`] holds.
    ///
    /// This uses commands, and the radio stays in operation.
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Band, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let status = TmD750::find()?.read_status().await?;
    /// println!("Band A is on {}", status.band(Band::A).frequency());
    /// println!("{status}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing.
    pub async fn read_status(&mut self) -> Result<Status, TmD750Error> {
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let status = radio.read_status().await;
        let closed = self.close(radio.into_transport()).await;
        let status = status.map_err(Failure::Radio)?;
        closed?;
        Ok(status)
    }

    /// Read where the radio is, or `None` while its GPS receiver has no fix.
    ///
    /// This uses commands, and the radio stays in operation. For the time of the call
    /// it sends the data of its receiver to the port that Menu 982
    /// ([`Setting::GpsOutputInterface`]) names. This tries [`port`](Self::port) first,
    /// and then the other USB port of the radio if it is connected. No data within five
    /// seconds means that it is the wrong port.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// match TmD750::find()?.read_position().await? {
    ///     Some(fix) => println!("{fix}"),
    ///     None => println!("The receiver has no fix yet"),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. Its cause is [`Error::GpsOff`] when the receiver is
    /// off, and [`Error::NoGpsData`] when the menu names Bluetooth or a port that is
    /// not connected. When the connection fails during the call, the radio can go on
    /// sending; [`Setting::GpsPcOutput`] turns that off.
    pub async fn read_position(&mut self) -> Result<Option<Fix>, TmD750Error> {
        let (radio, _identity) = self.open(ControlStage::Commands).await?;
        let (mut radio, mut fix) = self.position_over(radio).await?;
        if let Err(error @ Error::NoGpsData { .. }) = fix {
            let other = self.reopen_at_other_port(radio).await?;
            let other = other.ok_or(Failure::Radio(error))?;
            (radio, fix) = self.position_over(other).await?;
        }
        let closed = self.close(radio.into_transport()).await;
        let fix = fix.map_err(Failure::Radio)?;
        closed?;
        Ok(fix)
    }

    /// Read what the radio is doing now, and report every change from there.
    ///
    /// This uses commands, and the radio stays in operation. Drop the
    /// [`LiveStatus`] before the next call on this `TmD750`, which has to open the
    /// port itself.
    ///
    /// Data from D-STAR calls comes in at the port of [`Setting::DvInterface`] (Menu
    /// 985), and in D-STAR data mode the radio transmits what a program sends to that
    /// port, commands too. Set that menu to a port that no program uses for commands.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut live = TmD750::find()?.watch().await?;
    /// println!("{}", live.status());
    /// while let Some(event) = live.next().await {
    ///     println!("{}", event?);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing.
    pub async fn watch(&mut self) -> Result<LiveStatus<H::Connection>, TmD750Error> {
        let mut radio = self.connect().await?;
        match radio.read_status().await {
            Ok(status) => Ok(LiveStatus::new(radio, status)),
            Err(error) => {
                let _closed = self.close(radio.into_transport()).await;
                Err(Failure::Radio(error).into())
            }
        }
    }

    /// Change any number of settings together.
    ///
    /// When every change [has a command](Setting::has_command) and names no
    /// profile, the commands make it: the radio stays in operation, and `backup`
    /// is not written, because nothing but these settings changes and
    /// [`ChangeReport::undo`] holds their old values.
    ///
    /// Otherwise one programming session does it all. It reads the radio, checks
    /// the changes against what it holds, saves everything it read in the new
    /// file `backup`, like [`Self::back_up`], and then writes the changes. A
    /// change that is refused, or that the radio holds already, writes neither the
    /// radio nor the file.
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Setting, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let report = radio
    ///     .change_settings("before.d750", [Setting::Beep.to("Off")?])
    ///     .await?;
    /// println!("{report}");
    ///
    /// // Put the old value back.
    /// let _report = radio
    ///     .change_settings("between.d750", report.undo())
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A change that takes the port in use away from commands
    /// ([`Settings::port_taken_by`]) needs [`Change::allow_disconnect`]. The call
    /// then returns when the change is written, and does not wait for the radio.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`TmD750Error::written`] tells whether anything
    /// was changed.
    pub async fn change_settings(
        &mut self,
        backup: impl AsRef<Path>,
        changes: impl IntoIterator<Item = Change>,
    ) -> Result<ChangeReport, TmD750Error> {
        let path = backup.as_ref().to_owned();
        let changes: Vec<Change> = changes.into_iter().collect();
        check_changes(&changes).map_err(Failure::Refused)?;
        if changes.is_empty() {
            return Ok(ChangeReport::new(Vec::new(), Vec::new(), None));
        }
        if changes
            .iter()
            .all(|change| change.setting().has_command() && change.profile().is_none())
        {
            return self.change_by_command(changes).await;
        }
        durable_file::check_new(&path).map_err(Failure::from)?;
        let request = Request::new(Access::Write, pages_with(&[]));
        let port = self.endpoint.usb_role();
        let ((differences, undo), backup) = self
            .session(request, move |identity, pages| {
                let settings = Settings::new(captured(identity, pages))?;
                let plan = settings.plan_at(port, changes)?;
                let writes = writes(path, settings.configuration(), plan.replacements())?;
                let planned = Planned {
                    undo: plan.undo(),
                    value: plan.into_report(),
                    before: Some(settings),
                };
                Ok((writes, planned))
            })
            .await?;
        Ok(ChangeReport::new(differences, undo, backup))
    }

    /// Save the radio's settings, channels and lists in the new file `file`.
    ///
    /// The file is laid out like one that the radio saves (Menu 800). It holds
    /// the settings of all six profiles, the memory channels, the repeater and
    /// callsign lists and the other lists of the menu. Everything else that the
    /// radio stores is a [`MemoryPart`], which [`Self::back_up_with`] adds. On
    /// Unix only the owner of the file can read it: it holds
    /// [`Setting::RemoteControlCode`].
    ///
    /// [`Self::restore`] puts the file back and leaves alone what is not in it;
    /// [`Settings::from_d750`] reads it. Importing it at the radio (Menu 810) has
    /// not been tested, and could erase what is not in it.
    ///
    /// This uses programming mode: the radio stops receiving and starts again.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing.
    pub async fn back_up(&mut self, file: impl AsRef<Path>) -> Result<Configuration, TmD750Error> {
        self.back_up_with(file, &[]).await
    }

    /// [`Self::back_up`] with more `parts` of the memory in the file.
    ///
    /// With [`MemoryPart::AccessPoints`] the file holds the passwords of the
    /// Wi-Fi networks as plain text. With a start-up picture it is laid out like
    /// a file of the official program, which has room for the pictures. The file
    /// names its parts ([`D750Header::parts`](crate::file::D750Header::parts)).
    ///
    /// ```no_run
    /// use kenwood_tmd750::memory::MemoryPart;
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// // Everything that can be saved, the Wi-Fi passwords included.
    /// let mut radio = TmD750::find()?;
    /// let _saved = radio.back_up_with("whole.d750", &MemoryPart::ALL).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing.
    pub async fn back_up_with(
        &mut self,
        file: impl AsRef<Path>,
        parts: &[MemoryPart],
    ) -> Result<Configuration, TmD750Error> {
        let file = file.as_ref().to_owned();
        durable_file::check_new(&file).map_err(Failure::from)?;
        self.read(Access::Read, pages_with(parts), Some(file)).await
    }

    /// Put the settings, channels and lists of the `.d750` file `file` back into
    /// the radio that it came from, after saving what the radio holds now in the
    /// new file `backup`, like [`Self::back_up`].
    ///
    /// Settings that decide what the radio transmits by itself, how it connects to
    /// other devices, when it turns itself off and which profile is in use keep
    /// their value; [`RestoreReport::kept`] lists those for which the file holds
    /// another one. [`memory::restore`](crate::memory::restore) says what else
    /// always stays as it is in the radio.
    ///
    /// A [`MemoryPart`] in the file is left out. [`Self::restore_with`] puts it
    /// back too.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`TmD750Error::written`] tells whether anything
    /// was changed.
    pub async fn restore(
        &mut self,
        backup: impl AsRef<Path>,
        file: impl AsRef<Path>,
    ) -> Result<RestoreReport, TmD750Error> {
        self.restore_with(backup, file, &[]).await
    }

    /// [`Self::restore`] with more `parts` of the memory. The new file `backup`
    /// holds the same parts.
    ///
    /// The file has to hold them. One that [`Self::back_up_with`] made says so
    /// itself, and an empty list in it empties the list of the radio. Of a file
    /// that somebody else made, only a part with more than one value counts as
    /// held ([`Configuration::from_d750`]).
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`TmD750Error::written`] tells whether anything
    /// was changed. A part that the file does not hold is [`Failure::Contents`]
    /// with [`RestoreError::NotHeld`], and the radio is not opened then.
    pub async fn restore_with(
        &mut self,
        backup: impl AsRef<Path>,
        file: impl AsRef<Path>,
        parts: &[MemoryPart],
    ) -> Result<RestoreReport, TmD750Error> {
        let path = backup.as_ref().to_owned();
        let parts = parts.to_vec();
        let wanted = open_d750(file.as_ref(), &parts)?;
        durable_file::check_new(&path).map_err(Failure::from)?;
        let request = Request::new(Access::Write, pages_with(&parts));
        let (report, backup) = self
            .session(request, move |identity, pages| {
                let settings = Settings::new(captured(identity, pages))?;
                let target = settings.hold_back(&wanted);
                let held = settings.configuration();
                let plan = RestorePlan::new(held, &target, &parts, OperatingModes::Keep)?;
                let writes = writes(path, held, plan.replacements())?;
                let planned = Planned {
                    value: RestoreReport::new(&settings, &wanted, plan.replacements()),
                    undo: Vec::new(),
                    before: Some(settings),
                };
                Ok((writes, planned))
            })
            .await?;
        Ok(report.with_backup(backup))
    }

    /// Change settings with their commands.
    async fn change_by_command(
        &mut self,
        changes: Vec<Change>,
    ) -> Result<ChangeReport, TmD750Error> {
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let outcome = radio.set_settings(changes).await;
        let closed = self.close(radio.into_transport()).await;
        match (outcome, closed) {
            (Ok(report), Ok(())) => Ok(report),
            (Ok(report), Err(failure)) => Err(TmD750Error::after(&report, failure)),
            (
                Err(CommandError::Interrupted {
                    source,
                    uncertain,
                    undo,
                }),
                _,
            ) => Err(Details {
                uncertain,
                undo,
                ..Details::new(Failure::Radio(*source), Written::Partly)
            }
            .into()),
            (Err(error), _) => Err(Failure::of_command(error).into()),
        }
    }

    /// Read `pages` in one session, and save them in `file` when it is given.
    async fn read(
        &mut self,
        access: Access,
        pages: Vec<Page>,
        file: Option<PathBuf>,
    ) -> Result<Configuration, TmD750Error> {
        let request = Request::new(access, pages);
        let (configuration, _file) = self
            .session(request, move |identity, pages| {
                let configuration = captured(identity, pages);
                let backup = file.map(|file| backup_of(file, &configuration));
                let writes = Writes {
                    backup: backup.transpose()?,
                    replacements: Vec::new(),
                };
                Ok((writes, Planned::reading(configuration)))
            })
            .await?;
        Ok(configuration)
    }
}

/// The port of this kind among `ports`, if there is exactly one.
fn only_port(
    ports: &[SerialCandidate],
    role: UsbRole,
) -> Result<Option<&SerialCandidate>, FindError> {
    let mut found = ports.iter().filter(|port| port.usb_role() == Some(role));
    let first = found.next();
    match (first, found.next()) {
        (Some(first), Some(second)) => Err(FindError::Several {
            ports: [first, second]
                .into_iter()
                .chain(found)
                .map(|port| port.path.clone())
                .collect(),
        }),
        (first, _) => Ok(first),
    }
}

/// The pages of a standard backup and of `parts`, in address order.
fn pages_with(parts: &[MemoryPart]) -> Vec<Page> {
    let mut regions = menu_regions();
    regions.extend(parts.iter().flat_map(|part| part.regions()));
    pages_holding(&regions)
}

/// The pages that one session read.
fn captured(identity: Identity, pages: Vec<(Page, Vec<u8>)>) -> Configuration {
    Configuration::from_pages(identity, pages)
        .unwrap_or_else(|_| unreachable!("a session reads each page once and whole"))
}

/// Read a file to restore, and check that it holds settings and `parts`.
fn open_d750(file: &Path, parts: &[MemoryPart]) -> Result<Settings, Failure> {
    let bytes = std::fs::read(file).map_err(|source| Failure::File {
        file: file.to_owned(),
        source,
    })?;
    settings_of(&bytes, parts).map_err(|source| Failure::Contents {
        file: file.to_owned(),
        source,
    })
}

/// The settings in the bytes of a `.d750` file that has to hold `parts`.
fn settings_of(
    bytes: &[u8],
    parts: &[MemoryPart],
) -> Result<Settings, Box<dyn std::error::Error + Send + Sync>> {
    let saved = Configuration::from_d750(&D750File::from_bytes(bytes)?)?;
    let held = saved.parts();
    if let Some(part) = parts.iter().copied().find(|part| !held.contains(part)) {
        return Err(RestoreError::NotHeld { part }.into());
    }
    if parts.contains(&MemoryPart::AccessPoints)
        && let Some(error) = AccessPointList::read(&saved)?.unreadable().next()
    {
        return Err(error.into());
    }
    Ok(Settings::new(saved)?)
}

/// To write `replacements` over `held`, which is saved at `path` first. When there
/// are none, no file is written either.
fn writes(
    path: PathBuf,
    held: &Configuration,
    replacements: &[PageReplacement],
) -> Result<Writes, FileError> {
    let backup = (!replacements.is_empty()).then(|| backup_of(path, held));
    Ok(Writes {
        backup: backup.transpose()?,
        replacements: replacements.to_vec(),
    })
}

/// The backup of `configuration`, to be saved at `path`: a file like that of the
/// radio, unless only that of the program has room for it.
fn backup_of(path: PathBuf, configuration: &Configuration) -> Result<BackupFile, FileError> {
    let mut parts = configuration.parts().into_iter();
    let layout = if parts.all(|part| D750Layout::Radio.has_room_for(part)) {
        D750Layout::Radio
    } else {
        D750Layout::Program
    };
    let file = D750File::from_configuration(configuration, layout, UnreadFill::Erased)?;
    let contents = file.to_bytes();
    Ok(BackupFile { path, contents })
}

/// Stops the running call of the [`TmD750`] it came from, or the next one.
///
/// The call ends with [`Failure::Stopped`] at the next point where the radio can
/// be left in order, before anything is written. It does not wait until the radio
/// answers again; the next call does.
///
/// A call that has begun to write finishes and returns its result. The next one is
/// stopped then.
#[derive(Debug, Clone, Default)]
pub struct StopHandle(Arc<Stop>);

/// A stop that was asked for, until a call or the program takes it.
#[derive(Debug, Default)]
struct Stop {
    is_set: AtomicBool,
    /// Told each time `is_set` becomes true.
    asked: Notify,
}

impl StopHandle {
    /// Stop the call.
    pub fn stop(&self) {
        self.0.is_set.store(true, Ordering::Relaxed);
        self.0.asked.notify_waiters();
    }

    /// Wait until someone asks for a stop, and take it: it stops no call then.
    ///
    /// This is for a program that has given Ctrl-C to [`TmD750::stop_when`] and does
    /// work of its own until Ctrl-C, such as with the modem of
    /// [`TmD750::start_terminal`]. If it waited for Ctrl-C itself, the same Ctrl-C
    /// would stop its next call, too.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// radio.stop_when(tokio::signal::ctrl_c());
    /// let (modem, report) = radio.start_terminal("before.d750").await?;
    ///
    /// // Use the modem until Ctrl-C.
    /// radio.stop_handle().stopped().await;
    ///
    /// drop(modem);
    /// let _report = radio
    ///     .change_settings("between.d750", report.undo())
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn stopped(&self) {
        loop {
            let asked = self.0.asked.notified();
            if self.reset() {
                return;
            }
            asked.await;
        }
    }

    /// What says whether it was used and no call was stopped yet.
    fn flag(&self) -> &AtomicBool {
        &self.0.is_set
    }

    /// Whether it was used and no call was stopped yet.
    fn is_set(&self) -> bool {
        self.flag().load(Ordering::Relaxed)
    }

    /// Whether it was used, and allow the next call.
    fn reset(&self) -> bool {
        self.flag().swap(false, Ordering::Relaxed)
    }
}

/// What a program does at each step.
type Watch = Box<dyn FnMut(SessionStep) + Send>;

/// The observer that [`TmD750::on_progress`] sets. The task of a session has it
/// too.
#[derive(Clone, Default)]
struct Observer(Arc<Mutex<Option<Watch>>>);

impl Observer {
    fn lock(&self) -> MutexGuard<'_, Option<Watch>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, observer: Watch) {
        *self.lock() = Some(observer);
    }

    fn step(&self, step: SessionStep) {
        if let Some(observer) = self.lock().as_mut() {
            observer(step);
        }
    }
}
