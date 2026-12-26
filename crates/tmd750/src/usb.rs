//! The radio on USB, with one call for each thing to do.
//!
//! [`UsbRadio`] finds the radio and opens, checks and closes the connection for
//! every call. Read what the radio is set to, change any number of settings
//! together, change its channels and lists, save a backup and put one back, choose
//! the picture it shows when it is turned on, send and receive packets, or see
//! [what it is doing](crate::status):
//!
//! ```no_run
//! use kenwood_tmd750::{Setting, UsbRadio};
//!
//! #[tokio::main(flavor = "current_thread")]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let mut radio = UsbRadio::find()?;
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
//! # Packets
//!
//! [`UsbRadio::enter_kiss`] makes the radio a modem for packets, such as those of
//! APRS. It stays in this [KISS mode](crate::radio::kiss) when a program is stopped
//! there, and one of its ports takes no commands then. The next call at that port
//! ends the mode first.
//!
//! # What protects the radio
//!
//! - A value that a setting does not accept is refused where it is typed, by
//!   [`Setting::to`]; settings that exclude one another are refused before
//!   anything is written.
//! - [`UsbRadio::change_settings`], [`UsbRadio::change_memory`] and
//!   [`UsbRadio::restore`] save the radio's settings, channels and lists in a new
//!   file before they write, and [`UsbRadio::change_startup_picture`] the old
//!   picture. They never overwrite a file.
//! - Only the parts of the memory that change are written. Each is read again
//!   just before, and compared with what the change was worked out from, and read
//!   back afterwards.
//! - Writing needs a radio of [`WRITE_TARGETS`](crate::WRITE_TARGETS), and in
//!   programming mode one with DV Gateway Mode (Menu 650) off.
//! - Values with which the radio transmits by itself or loses the computer need
//!   [`Change::allow_transmit`] or [`Change::allow_disconnect`].
//!
//! No write is tried again or taken back by itself. When a call fails,
//! [`UsbRadioError`] says whether anything was written and what to do.

use std::error::Error as _;
use std::fmt;
use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kenwood_transport::TransportError;
use nmea_codec::Fix;

use crate::error::{Error, FileError, McpError, debug_is_message};
use crate::file::{D750File, D750Layout, UnreadFill};
use crate::memory::restore::{RestoreError, RestoreExtra, RestorePlan};
use crate::memory::{AccessPointError, Configuration};
use crate::protocol::mcp::regions::{ACCESS_POINT_LIST, menu_regions};
use crate::radio::readiness::{
    CloseFailure, ControlHost, ControlStage, ReadinessError, ReadinessReport, SettleOutcome,
    SystemControlHost, await_settled,
};
use crate::radio::session::{
    Access, BackupFile, Finished, Further, Session, SessionExit, Writes, read_then_write,
};
use crate::radio::{Identity, Radio};
use crate::settings::{
    Change, ChangeReport, CommandError, PlanError, RestoreReport, Setting, Settings, SettingsError,
    Value, check_changes,
};
use crate::status::{LiveStatus, Status};
use crate::transport::reenumeration::deduplicate_aliases;
use crate::transport::{DEFAULT_BAUD, SerialCandidate, UsbRole};
use crate::types::{Page, Region};

pub use crate::radio::session::{SessionReport, SessionStep};
pub use memory::MemoryReport;
pub use startup_picture::StartupPictureReport;

mod kiss;
mod memory;
#[cfg(test)]
mod simulator;
mod startup_picture;
#[cfg(test)]
mod tests;

/// A TM-D750 on USB.
///
/// It keeps no connection open: each call opens the port, checks that a TM-D750
/// answers, and closes the port.
///
/// Await each call to its end. One that is dropped halfway can leave the radio in
/// programming mode, where it stays until it is turned off and on. To end a call
/// early, use [`Self::stop_handle`].
pub struct UsbRadio<H = SystemControlHost> {
    host: H,
    endpoint: SerialCandidate,
    baud: NonZeroU32,
    observer: Option<Box<dyn FnMut(SessionStep) + Send>>,
    stop: StopHandle,
    /// Whether the radio has started again and the panel's port was not steady
    /// since.
    restarted: bool,
}

impl<H: fmt::Debug> fmt::Debug for UsbRadio<H> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UsbRadio")
            .field("host", &self.host)
            .field("endpoint", &self.endpoint)
            .field("baud", &self.baud)
            .field("stop", &self.stop)
            .field("restarted", &self.restarted)
            .finish_non_exhaustive()
    }
}

impl UsbRadio {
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

    /// The radio at `port`, such as `/dev/cu.usbmodem101` or `COM5`. Nothing is
    /// opened yet.
    ///
    /// # Errors
    ///
    /// Returns [`FindError::NotTmD750`] unless a USB port of a TM-D750 has that
    /// name.
    pub fn at(port: &str) -> Result<Self, FindError> {
        Self::at_with(SystemControlHost::new(), port)
    }
}

impl<H: ControlHost> UsbRadio<H> {
    /// [`UsbRadio::find`] with a host of your own, which opens and closes the
    /// port and can record what is sent.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`UsbRadio::find`].
    pub fn find_with(mut host: H) -> Result<Self, FindError> {
        let ports = deduplicate_aliases(host.enumerate()?);
        for role in [UsbRole::MainUnit, UsbRole::OperationPanel] {
            let found: Vec<&SerialCandidate> = ports
                .iter()
                .filter(|port| port.usb_role() == Some(role))
                .collect();
            match found.as_slice() {
                [] => {}
                [endpoint] => return Ok(Self::new(host, (*endpoint).clone())),
                several => {
                    return Err(FindError::Several {
                        ports: several.iter().map(|port| port.path.clone()).collect(),
                    });
                }
            }
        }
        Err(FindError::NoRadio)
    }

    /// [`UsbRadio::at`] with a host of your own.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`UsbRadio::at`].
    pub fn at_with(mut host: H, port: &str) -> Result<Self, FindError> {
        let endpoint = host.enumerate()?.into_iter().find(|candidate| {
            candidate.path == port
                && matches!(
                    candidate.usb_role(),
                    Some(UsbRole::MainUnit | UsbRole::OperationPanel)
                )
        });
        endpoint.map_or_else(
            || {
                Err(FindError::NotTmD750 {
                    port: port.to_owned(),
                })
            },
            |endpoint| Ok(Self::new(host, endpoint)),
        )
    }

    fn new(host: H, endpoint: SerialCandidate) -> Self {
        Self {
            host,
            endpoint,
            baud: DEFAULT_BAUD,
            observer: None,
            stop: StopHandle::default(),
            restarted: false,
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
    /// ```no_run
    /// # let mut radio = kenwood_tmd750::UsbRadio::find()?;
    /// radio.on_progress(|step| println!("{step}"));
    /// # Ok::<(), kenwood_tmd750::usb::FindError>(())
    /// ```
    pub fn on_progress(&mut self, observer: impl FnMut(SessionStep) + Send + 'static) {
        self.observer = Some(Box::new(observer));
    }

    /// A handle that stops a call from another task or a signal handler.
    #[must_use]
    pub fn stop_handle(&self) -> StopHandle {
        self.stop.clone()
    }

    /// Open a connection for commands, and check that a TM-D750 answers.
    ///
    /// Use it for everything that is not a setting, such as
    /// [`Radio::set_frequency`]. Drop the connection before the next call on this
    /// `UsbRadio`, which has to open the port itself.
    ///
    /// If a program was stopped in KISS mode at this port, the radio does not answer.
    /// This ends the mode then, which takes two to four seconds.
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Band, UsbRadio};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = UsbRadio::find()?;
    /// let mut connection = radio.connect().await?;
    /// println!("{}", connection.get_frequency(Band::A).await?);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`] when the port does not open or no TM-D750
    /// answers.
    pub async fn connect(&mut self) -> Result<Radio<H::Connection>, UsbRadioError> {
        let endpoint = self.endpoint.clone();
        self.connect_to(&endpoint).await
    }

    /// Open a connection to one of the radio's ports.
    async fn connect_to(
        &mut self,
        endpoint: &SerialCandidate,
    ) -> Result<Radio<H::Connection>, UsbRadioError> {
        self.check_stop()?;
        if self.restarted {
            let settle = await_settled(&mut self.host, endpoint, &self.stop.0).await;
            match settle.outcome {
                SettleOutcome::Settled => self.restarted = false,
                SettleOutcome::NotRequired => {}
                SettleOutcome::Cancelled => self.check_stop()?,
                SettleOutcome::Failed(error) => return Err(Failure::PortUnsteady(error).into()),
            }
        }
        self.host.stage(ControlStage::Commands);
        let connection = self
            .host
            .open(endpoint, self.baud)
            .map_err(|error| Failure::Radio(error.into()))?;
        let mut radio = Radio::new(connection);
        match radio.identify_or_end_kiss().await {
            Ok(_identity) => Ok(radio),
            Err(error) => {
                let _closed = self.host.close(radio.into_transport()).await;
                Err(Failure::Radio(error).into())
            }
        }
    }

    /// Read every setting of the radio, in all six profiles.
    ///
    /// This uses programming mode: the radio stops receiving and starts again.
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]; reading changes nothing.
    pub async fn read_settings(&mut self) -> Result<Settings, UsbRadioError> {
        let configuration = self.read(Settings::pages(), None).await?;
        Ok(Settings::new(configuration).map_err(Failure::Settings)?)
    }

    /// Read one setting of the profile in use: with a command where the setting
    /// [has one](Setting::has_command), and otherwise like
    /// [`Self::read_settings`].
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]; reading changes nothing.
    pub async fn read_setting(&mut self, setting: Setting) -> Result<Value, UsbRadioError> {
        if !setting.has_command() {
            return Ok(self.read_settings().await?.get(setting));
        }
        let mut radio = self.connect().await?;
        let value = radio.get_setting(setting).await;
        let closed = self.host.close(radio.into_transport()).await;
        let value = value.map_err(Failure::from_command)?;
        closed.map_err(Failure::Close)?;
        Ok(value)
    }

    /// Read what the radio is doing now: the frequency, mode, channel and signal of
    /// both bands, and the rest of what [`Status`] holds.
    ///
    /// This uses commands, and the radio stays in operation.
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Band, UsbRadio};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let status = UsbRadio::find()?.read_status().await?;
    /// println!("Band A is on {}", status.band(Band::A).frequency());
    /// println!("{status}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]; reading changes nothing.
    pub async fn read_status(&mut self) -> Result<Status, UsbRadioError> {
        let mut radio = self.connect().await?;
        let status = radio.read_status().await;
        let closed = self.host.close(radio.into_transport()).await;
        let status = status.map_err(Failure::Radio)?;
        closed.map_err(Failure::Close)?;
        Ok(status)
    }

    /// Read where the radio is, or `None` while its GPS receiver has no fix.
    ///
    /// This uses commands, and the radio stays in operation. For the time of the call
    /// it sends the data of its receiver to the computer.
    ///
    /// ```no_run
    /// use kenwood_tmd750::UsbRadio;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// match UsbRadio::find()?.read_position().await? {
    ///     Some(fix) => println!("{fix}"),
    ///     None => println!("The receiver has no fix yet"),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]. Its cause is [`Error::GpsOff`] when the receiver is
    /// off, and [`Error::NoGpsData`] when the radio sends the data to another port than
    /// this one ([`Setting::GpsOutputInterface`]). When the connection fails during the
    /// call, the radio can go on sending; [`Setting::GpsPcOutput`] turns that off.
    pub async fn read_position(&mut self) -> Result<Option<Fix>, UsbRadioError> {
        let mut radio = self.connect().await?;
        let fix = radio.read_position().await;
        let closed = self.host.close(radio.into_transport()).await;
        let fix = fix.map_err(Failure::Radio)?;
        closed.map_err(Failure::Close)?;
        Ok(fix)
    }

    /// Read what the radio is doing now, and report every change from there.
    ///
    /// This uses commands, and the radio stays in operation. Drop the
    /// [`LiveStatus`] before the next call on this `UsbRadio`, which has to open the
    /// port itself.
    ///
    /// ```no_run
    /// use kenwood_tmd750::UsbRadio;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut live = UsbRadio::find()?.watch().await?;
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
    /// Returns [`UsbRadioError`]; reading changes nothing.
    pub async fn watch(&mut self) -> Result<LiveStatus<H::Connection>, UsbRadioError>
    where
        H::Connection: 'static,
    {
        let mut radio = self.connect().await?;
        match radio.read_status().await {
            Ok(status) => Ok(LiveStatus::new(radio, status)),
            Err(error) => {
                let _closed = self.host.close(radio.into_transport()).await;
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
    /// use kenwood_tmd750::{Setting, UsbRadio};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = UsbRadio::find()?;
    /// let report = radio
    ///     .change_settings("before.d750", [Setting::Beep.to("Off")?])
    ///     .await?;
    /// println!("{report}");
    ///
    /// // Put the old value back.
    /// let undo = report.undo().to_vec();
    /// let _report = radio.change_settings("between.d750", undo).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]. [`UsbRadioError::written`] tells whether
    /// anything was changed.
    pub async fn change_settings(
        &mut self,
        backup: impl AsRef<Path>,
        changes: impl IntoIterator<Item = Change>,
    ) -> Result<ChangeReport, UsbRadioError> {
        let backup = backup.as_ref().to_owned();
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
        durable_file::check_new(&backup).map_err(Failure::from)?;
        let finished = self
            .session(
                Access::Write,
                &standard_pages(),
                Further::NONE,
                move |identity, pages| {
                    let settings = Settings::new(captured(identity, pages))?;
                    let plan = settings.plan(changes)?;
                    let writes = Writes {
                        backup: (!plan.replacements().is_empty())
                            .then(|| backup_of(backup, settings.configuration()))
                            .transpose()?,
                        replacements: plan.replacements().to_vec(),
                        returns: plan.after().get(Setting::UsbFunction) != "Mass Storage",
                    };
                    Ok((writes, plan.into_report()))
                },
            )
            .await;
        let (planned, concluded) = self.conclude(finished);
        let (differences, undo) = planned.unwrap_or_default();
        match concluded {
            Ok(backup) => Ok(ChangeReport::new(differences, undo, backup)),
            Err(error) => Err(error.with_undo(undo)),
        }
    }

    /// Save the radio's settings and memory in the new file `file`.
    ///
    /// The file is laid out like one that the radio saves (Menu 800). It holds
    /// the settings of all six profiles, the memory channels, the repeater and
    /// callsign lists and the other lists of the menu. It leaves out the start-up
    /// pictures ([`Self::read_startup_picture`]), the position memory, the history
    /// of received D-STAR calls, the paired Bluetooth devices and the wireless
    /// networks. On Unix only its owner can read it: it holds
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
    /// Returns [`UsbRadioError`]; reading changes nothing.
    pub async fn back_up(
        &mut self,
        file: impl AsRef<Path>,
    ) -> Result<Configuration, UsbRadioError> {
        let file = file.as_ref().to_owned();
        durable_file::check_new(&file).map_err(Failure::from)?;
        self.read(&standard_pages(), Some(file)).await
    }

    /// Put the settings and memory of the `.d750` file `file` back into the radio
    /// that it came from, after saving what the radio holds now in the new file
    /// `backup`, like [`Self::back_up`].
    ///
    /// Settings that decide what the radio transmits by itself, how it connects to
    /// other devices, when it turns itself off and which profile is in use keep
    /// their value; [`RestoreReport::kept`] lists those for which the file holds
    /// another one.
    ///
    /// A Wi-Fi list containing more than one byte value is restored and the
    /// backup includes the radio's networks. A missing or uniform list leaves
    /// networks alone. An empty list and zero fill can be identical. To clear
    /// networks from a known empty backup, use [`Self::restore_with_access_points`].
    ///
    /// Start-up pictures, which a file of the official program holds, are left out:
    /// [`StartupPicture::read`](crate::StartupPicture::read) takes one from the
    /// file, and [`Self::change_startup_picture_in`] stores it.
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]. [`UsbRadioError::written`] tells whether
    /// anything was changed.
    pub async fn restore(
        &mut self,
        backup: impl AsRef<Path>,
        file: impl AsRef<Path>,
    ) -> Result<RestoreReport, UsbRadioError> {
        self.restore_file(backup.as_ref(), file.as_ref(), false)
            .await
    }

    /// Restore a backup known to include the Wi-Fi list, even when it is empty.
    ///
    /// Like [`Self::restore`], but **a zeroed list clears all saved networks**.
    /// Use this with a backup made by [`Self::change_memory_with_access_points`].
    /// A standard backup exported with [`UnreadFill::Zero`] looks the same.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::restore`]. A missing, erased or invalid
    /// list returns [`Failure::AccessPoints`] before the radio is opened.
    pub async fn restore_with_access_points(
        &mut self,
        backup: impl AsRef<Path>,
        file: impl AsRef<Path>,
    ) -> Result<RestoreReport, UsbRadioError> {
        self.restore_file(backup.as_ref(), file.as_ref(), true)
            .await
    }

    async fn restore_file(
        &mut self,
        backup: &Path,
        file: &Path,
        require_access_points: bool,
    ) -> Result<RestoreReport, UsbRadioError> {
        let backup = backup.to_owned();
        let wanted = open_d750(file, require_access_points)?;
        let access_points = wanted.configuration().covers(ACCESS_POINT_LIST);
        let pages = if access_points {
            memory::settings_and_access_point_pages()
        } else {
            standard_pages()
        };
        durable_file::check_new(&backup).map_err(Failure::from)?;
        let finished = self
            .session(
                Access::Write,
                &pages,
                Further::NONE,
                move |identity, pages| {
                    let settings = Settings::new(captured(identity, pages))?;
                    let target = settings.hold_back(&wanted);
                    let extras: &[RestoreExtra] = if access_points {
                        &[RestoreExtra::AccessPoints]
                    } else {
                        &[]
                    };
                    let plan = RestorePlan::new(settings.configuration(), &target, extras)?;
                    let writes = Writes {
                        backup: (!plan.replacements().is_empty())
                            .then(|| backup_of(backup, settings.configuration()))
                            .transpose()?,
                        replacements: plan.replacements().to_vec(),
                        returns: true,
                    };
                    let report = RestoreReport::new(&settings, &wanted, plan.replacements());
                    Ok((writes, report))
                },
            )
            .await;
        let (report, concluded) = self.conclude(finished);
        let backup = concluded?;
        Ok(report
            .unwrap_or_else(|| unreachable!("a session that succeeds has planned"))
            .with_backup(backup))
    }

    /// Change settings with their commands.
    async fn change_by_command(
        &mut self,
        changes: Vec<Change>,
    ) -> Result<ChangeReport, UsbRadioError> {
        let mut radio = self.connect().await?;
        let outcome = radio.set_settings(changes).await;
        let closed = self.host.close(radio.into_transport()).await;
        let report = match outcome {
            Ok(report) => report,
            Err(CommandError::Interrupted { source, undo }) => {
                let error = UsbRadioError::new(Failure::Radio(source), Written::Partly);
                return Err(error.with_undo(undo));
            }
            Err(error) => return Err(Failure::from_command(error).into()),
        };
        let written = if report.changed().is_empty() {
            Written::Nothing
        } else {
            Written::Everything
        };
        match closed {
            Ok(()) => Ok(report),
            Err(failure) => Err(UsbRadioError::new(Failure::Close(failure), written)
                .with_undo(report.undo().to_vec())),
        }
    }

    /// Read `pages` in one session, and save them in `file` when it is given.
    async fn read(
        &mut self,
        pages: &[Page],
        file: Option<PathBuf>,
    ) -> Result<Configuration, UsbRadioError> {
        let finished = self
            .session(
                Access::Read,
                pages,
                Further::NONE,
                move |identity, pages| {
                    let configuration = captured(identity, pages);
                    let backup = file.map(|file| backup_of(file, &configuration));
                    let writes = Writes {
                        backup: backup.transpose()?,
                        replacements: Vec::new(),
                        returns: true,
                    };
                    Ok((writes, configuration))
                },
            )
            .await;
        let (read, concluded) = self.conclude(finished);
        let _file = concluded?;
        Ok(read.unwrap_or_else(|| unreachable!("a session that succeeds has read every page")))
    }

    /// Run one programming session.
    async fn session<R: Send + 'static>(
        &mut self,
        access: Access,
        pages: &[Page],
        further: Further<'_>,
        prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, R), Failure>
        + Send
        + 'static,
    ) -> Finished<R, Failure> {
        let Self {
            host,
            endpoint,
            baud,
            observer,
            stop,
            restarted,
        } = self;
        let finished = read_then_write(
            host,
            Session {
                endpoint,
                baud: *baud,
                access,
                pages,
                further,
                cancelled: &stop.0,
            },
            prepare,
            &mut |step| {
                if let Some(observer) = observer {
                    observer(step);
                }
            },
        )
        .await;
        *restarted |= finished.report.exit != SessionExit::NotEntered;
        finished
    }

    /// What the session prepared, and its outcome with the file it saved.
    fn conclude<R>(
        &self,
        mut finished: Finished<R, Failure>,
    ) -> (Option<R>, Result<Option<PathBuf>, UsbRadioError>) {
        (finished.prepared.take(), self.outcome(finished))
    }

    /// Turn the outcome of a session into a result, with the file it saved.
    fn outcome<R>(&self, finished: Finished<R, Failure>) -> Result<Option<PathBuf>, UsbRadioError> {
        let Finished {
            mut report,
            backup,
            refusal,
            gone,
            ..
        } = finished;
        let written = if report.journal.possibly_written.is_empty() {
            Written::Nothing
        } else if report.compare_exchange.is_some() {
            Written::Everything
        } else {
            Written::Partly
        };
        let returned = report
            .readiness
            .as_ref()
            .is_some_and(ReadinessReport::succeeded);
        let failure = if let Some(refusal) = refusal {
            refusal
        } else if report.cancelled {
            let _stopped = self.stop.reset();
            Failure::Stopped
        } else if let SettleOutcome::Failed(error) = report.settle.outcome {
            return Err(Failure::PortUnsteady(error).into());
        } else if let Some(error) = report.error.take().or_else(|| report.exit_error.take()) {
            Failure::from_session(error)
        } else if let Some(Err(failure)) = report.close.take_if(|close| close.is_err()) {
            Failure::Close(failure)
        } else if returned || gone {
            return Ok(backup);
        } else {
            Failure::NoAnswer
        };
        let mut error = UsbRadioError::new(failure, written);
        error.0.backup = backup;
        error.0.session = Some(report);
        Err(error)
    }

    /// Fail when the stop handle was used, and allow the next call.
    fn check_stop(&self) -> Result<(), UsbRadioError> {
        if self.stop.reset() {
            return Err(Failure::Stopped.into());
        }
        Ok(())
    }
}

/// Every page of a complete backup.
fn standard_pages() -> Vec<Page> {
    menu_regions().into_iter().flat_map(Region::pages).collect()
}

/// The pages that one session read.
fn captured(identity: Identity, pages: Vec<(Page, Vec<u8>)>) -> Configuration {
    Configuration::from_pages(identity, pages)
        .unwrap_or_else(|_| unreachable!("a session reads each page once and whole"))
}

/// Check the settings and any networks to restore before opening the radio.
fn open_d750(file: &Path, require_access_points: bool) -> Result<Settings, Failure> {
    let contents = std::fs::read(file).map_err(|source| Failure::File {
        file: file.to_owned(),
        source,
    })?;
    let contents_error = |source: SettingsError| Failure::Contents {
        file: file.to_owned(),
        source: Box::new(source),
    };
    let saved = D750File::from_bytes(&contents).map_err(|source| contents_error(source.into()))?;
    let configuration = Configuration::read_d750(&saved, require_access_points)
        .map_err(|source| contents_error(source.into()))?;
    if require_access_points || configuration.covers(ACCESS_POINT_LIST) {
        let networks = crate::memory::AccessPointList::read(&configuration)?;
        if let Some(error) = networks.unreadable().next() {
            return Err(error.into());
        }
    }
    Settings::new(configuration).map_err(contents_error)
}

/// The backup of `configuration`, to be saved at `path`.
fn backup_of(path: PathBuf, configuration: &Configuration) -> Result<BackupFile, FileError> {
    let file = D750File::from_configuration(configuration, D750Layout::Radio, UnreadFill::Erased)?;
    let contents = file.to_bytes();
    Ok(BackupFile { path, contents })
}

/// Stops the running call of the [`UsbRadio`] it came from, or the next one.
///
/// The call ends with [`Failure::Stopped`] at the next point where the radio can
/// be left in order, before anything is written. A call that has begun to write
/// finishes.
#[derive(Debug, Clone, Default)]
pub struct StopHandle(Arc<AtomicBool>);

impl StopHandle {
    /// Stop the call.
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether it was used, and allow the next call.
    fn reset(&self) -> bool {
        self.0.swap(false, Ordering::Relaxed)
    }
}

debug_is_message!(FindError, UsbRadioError);

/// Why no radio was selected.
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum FindError {
    /// No port of a TM-D750 is there.
    #[error(
        "no TM-D750 was found on USB: connect the main unit or the panel and turn the radio on; \
         with Mass Storage in Menu 980 it has no port for commands"
    )]
    NoRadio,
    /// More than one TM-D750 is connected.
    #[error("more than one TM-D750 was found, at {}; name one with UsbRadio::at", ports.join(", "))]
    Several {
        /// The names of the ports.
        ports: Vec<String>,
    },
    /// The port is not there or belongs to something else.
    #[error("{port} is no USB port of a TM-D750")]
    NotTmD750 {
        /// The name of the port.
        port: String,
    },
    /// The computer's ports could not be listed.
    #[error(transparent)]
    Ports(#[from] TransportError),
}

/// What a failed call had written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Written {
    /// Nothing: the radio holds what it held.
    Nothing,
    /// Some of the changes, or possibly some.
    Partly,
    /// All of the changes; what failed came afterwards.
    Everything,
}

/// Why a call failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Failure {
    /// The changes are refused.
    #[error(transparent)]
    Refused(#[from] PlanError),
    /// The settings could not be taken from the radio's memory.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// The Wi-Fi list could not be read from the radio or the restore file.
    #[error(transparent)]
    AccessPoints(#[from] AccessPointError),
    /// The function given to [`UsbRadio::change_memory`] or
    /// [`UsbRadio::change_memory_with_access_points`] returned this error. A
    /// [`ConfigurationError`](crate::memory::ConfigurationError) can also mean
    /// that it exchanged the memory for one that does not fit the radio.
    #[error("{0}")]
    Change(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The file does not fit the radio.
    #[error(transparent)]
    Restore(#[from] RestoreError),
    /// The backup could not be saved.
    /// [`durable_file::Error::took_effect`] tells whether it is there all the
    /// same.
    #[error("the backup {0}")]
    Backup(#[from] durable_file::Error),
    /// The radio's memory could not be written as a `.d750` file.
    #[error(transparent)]
    Export(#[from] FileError),
    /// The file to restore could not be read.
    #[error("{} was not read: {source}", file.display())]
    File {
        /// The file.
        file: PathBuf,
        /// Why.
        source: io::Error,
    },
    /// The file to restore holds no settings of a TM-D750.
    #[error("{} cannot be restored: {source}", file.display())]
    Contents {
        /// The file.
        file: PathBuf,
        /// Why.
        source: Box<SettingsError>,
    },
    /// [`StopHandle::stop`] ended the call.
    #[error("stopped")]
    Stopped,
    /// The panel's port kept coming and going.
    #[error("the port is not steady: {0}")]
    PortUnsteady(#[source] ReadinessError),
    /// The radio changed its memory after it was read, before anything was
    /// written to it.
    #[error("the radio changed its memory after it was read; try again")]
    MemoryChanged {
        /// The address of the page that changed.
        page: u32,
    },
    /// The radio or the connection to it failed.
    #[error(transparent)]
    Radio(#[from] Error),
    /// The connection could not be closed.
    #[error("the connection was not closed: {0}")]
    Close(#[source] CloseFailure),
    /// The radio left programming mode and did not answer again.
    #[error("the radio does not answer after programming mode")]
    NoAnswer,
}

impl Failure {
    /// What stopped a programming session. Which pages were written stands in
    /// [`SessionReport::journal`].
    fn from_session(error: Error) -> Self {
        match error {
            Error::Mcp(McpError::Interrupted { source, .. }) => Self::from_session(*source),
            Error::Mcp(McpError::CompareMismatch { address, .. }) => {
                Self::MemoryChanged { page: address }
            }
            error => Self::Radio(error),
        }
    }

    /// The failure of a command that changed nothing.
    fn from_command(error: CommandError) -> Self {
        match error {
            CommandError::Plan(error) => Self::Refused(error),
            CommandError::Radio(source) | CommandError::Interrupted { source, .. } => {
                Self::Radio(source)
            }
            CommandError::NoCommand { .. } | CommandError::NamedProfile { .. } => {
                unreachable!("only settings of the profile in use with a command get here")
            }
        }
    }
}

/// A call that failed, and where that leaves the radio.
///
/// Its text says what failed and why, whether anything was changed, where the
/// backup is and whether the radio has to be turned off and on. The methods say
/// it to a program.
pub struct UsbRadioError(Box<Details>);

struct Details {
    failure: Failure,
    written: Written,
    backup: Option<PathBuf>,
    undo: Vec<Change>,
    session: Option<SessionReport>,
}

impl UsbRadioError {
    fn new(failure: Failure, written: Written) -> Self {
        Self(Box::new(Details {
            failure,
            written,
            backup: None,
            undo: Vec::new(),
            session: None,
        }))
    }

    fn with_undo(mut self, undo: Vec<Change>) -> Self {
        if self.written() != Written::Nothing {
            self.0.undo = undo;
        }
        self
    }

    /// What failed.
    #[must_use]
    pub const fn failure(&self) -> &Failure {
        &self.0.failure
    }

    /// Whether anything was written.
    #[must_use]
    pub const fn written(&self) -> Written {
        self.0.written
    }

    /// The file with what the radio held before, when it was saved before the call
    /// failed: a `.d750` file, or the old picture from
    /// [`UsbRadio::change_startup_picture`].
    #[must_use]
    pub fn backup_file(&self) -> Option<&Path> {
        self.0.backup.as_deref()
    }

    /// The changes that put the old values of settings back. Empty when nothing was
    /// written, and for [`UsbRadio::restore`] and [`UsbRadio::change_memory`],
    /// which only the backup takes back.
    #[must_use]
    pub fn undo(&self) -> &[Change] {
        &self.0.undo
    }

    /// Whether the radio may still be in programming mode. Turn it off and on
    /// before the next call.
    #[must_use]
    pub fn needs_power_cycle(&self) -> bool {
        self.session().is_some_and(|session| {
            matches!(
                session.exit,
                SessionExit::NotAcknowledged | SessionExit::RecoveryRequired
            )
        })
    }

    /// How far the programming session got, when the port was opened for one. The
    /// error that ended it is left out here: [`Self::failure`] has it.
    #[must_use]
    pub const fn session(&self) -> Option<&SessionReport> {
        self.0.session.as_ref()
    }
}

impl From<Failure> for UsbRadioError {
    fn from(failure: Failure) -> Self {
        Self::new(failure, Written::Nothing)
    }
}

impl fmt::Display for UsbRadioError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut message = self.failure().to_string();
        let mut cause = self.failure().source();
        while let Some(error) = cause {
            let reason = error.to_string();
            if !message.contains(&reason) {
                message.push_str(": ");
                message.push_str(&reason);
            }
            cause = error.source();
        }
        formatter.write_str(&message)?;
        formatter.write_str(match self.written() {
            Written::Nothing => "; nothing was changed",
            Written::Partly => "; some of the changes may be made",
            Written::Everything => "; the changes were made before that",
        })?;
        if let Some(backup) = self.backup_file() {
            write!(formatter, "; the backup is {}", backup.display())?;
        }
        if self.needs_power_cycle() {
            formatter.write_str("; turn the radio off and on before the next call")?;
        }
        Ok(())
    }
}

/// `source` is `None`: the `Display` text holds the causes already.
impl std::error::Error for UsbRadioError {}
