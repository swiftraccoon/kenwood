//! Terminal Mode in one call.

use std::any::Any;
use std::error::Error;
use std::fmt;
use std::fs;
use std::future;
use std::iter;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use kenwood_transport::{Lent, lend};
use mmdvm::probe::probe_version;
use tokio::time::timeout;

use super::port::Condition;
use super::{Failure, StopHandle, TerminalError, TmD750, TmD750Error, Written};
use crate::radio::readiness::{
    CLOSE_BUDGET, ControlHost, ControlStage, READINESS_BUDGET, RETRY_INTERVAL, SystemControlHost,
};
use crate::settings::{Change, ChangeReport, Setting, Settings};
use crate::transport::{Endpoint, Interface};
use crate::types::{Band, DvGatewayMode};

/// How long the modem may take for one answer.
const ANSWER_BUDGET: Duration = Duration::from_secs(2);

/// What the program of [`TmD750::run_terminal`] works with.
#[non_exhaustive]
pub struct Terminal<'a, H: ControlHost = SystemControlHost> {
    /// The connection to the modem. It ends with the program, wherever it is then,
    /// or when it is closed. Dropping it does not close it.
    pub modem: Lent<H::Connection>,
    /// The radio, which takes commands at its other port meanwhile
    /// ([`TmD750::read_status`], [`TmD750::connect`]). A call that uses programming
    /// mode needs the port of the modem, too: close the modem before.
    pub radio: &'a mut TmD750<H>,
    /// What was changed to make the radio a modem. When it was one at this port
    /// already, that is nothing, and the radio stays a modem at the end.
    pub report: ChangeReport,
    /// Whether the radio has no callsign for this mode, and so does not transmit.
    /// The user can enter one in Menu 651
    /// ([`Settings::dv_gateway_callsign`]). The backup tells this, so it is `false`
    /// when there is none because the radio was a modem already.
    pub lacks_callsign: bool,
}

impl<H: ControlHost + fmt::Debug> fmt::Debug for Terminal<'_, H> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Terminal")
            .field("modem", &self.modem)
            .field("radio", &self.radio)
            .field("report", &self.report)
            .field("lacks_callsign", &self.lacks_callsign)
            .finish()
    }
}

/// How a program has ended.
enum Ending {
    /// It has returned this. It is `Ok` after a stop, too.
    Returned(Result<(), Box<dyn Error + Send + Sync>>),
    Panicked(Box<dyn Any + Send>),
}

impl<H: ControlHost> TmD750<H> {
    /// Make the radio a D-STAR modem, run `program` with it, and put the settings
    /// back.
    ///
    /// In this mode, Terminal Mode, the radio exchanges its D-STAR calls with your
    /// program instead of sending them over the air. `program` is an async closure.
    /// It gets a [`Terminal`]: the connection to the modem, and the radio, which
    /// goes on taking commands. With the crate [`dstar-station`], this is a station
    /// that talks to a reflector until Ctrl-C:
    ///
    /// ```no_run
    /// use dstar_station::{DstarStation, StationConfig};
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let station = DstarStation::new(StationConfig::new("N0CALL".parse()?));
    /// station.link(&"REF030C".parse()?).await?;
    ///
    /// radio.stop_when(tokio::signal::ctrl_c());
    /// let run = radio.run_terminal("before.d750", async |terminal| {
    ///     station.attach(terminal.modem).await?;
    ///     loop {
    ///         println!("{}", station.next_event().await?);
    ///     }
    /// });
    /// let ended = run.await;
    /// station.stop().await;
    /// # Ok(ended?)
    /// # }
    /// ```
    ///
    /// [`Self::start_terminal`] says what is changed, and what has to be connected.
    /// The radio starts again when this begins and when it ends, which takes about
    /// half a minute each. Before each of the two changes, everything the radio
    /// holds is saved: in the new file `backup`, and at the end in a second new
    /// file beside it, `before-end.d750` for `before.d750`.
    ///
    /// # What PTT calls
    ///
    /// The radio sends a call to the destination in its TO field. On a new radio
    /// that is `Use Reflector`: whoever listens at the reflector to which the
    /// program is linked. The other choices of the Reflector menu at the radio are
    /// commands for the program, such as to link to another reflector. The radio
    /// keeps the last choice, also from one run to the next. To choose in a
    /// program, store it before this call:
    /// [`GatewayDestinations::set_reflector_terminal`] has an example.
    ///
    /// # How it ends
    ///
    /// The modem is closed and the settings are put back when `program`
    ///
    /// - returns, with `Ok` or with an error,
    /// - panics, or
    /// - is stopped by [`Self::stop_when`] or [`Self::stop_handle`]. It ends at the
    ///   `.await` where it is, and the call returns `Ok`. To do something before
    ///   the end, wait for the stop in the program, with [`StopHandle::stopped`].
    ///
    /// A stop does not end the work after that. If the radio was turned off and on
    /// meanwhile, this waits for it up to a minute.
    ///
    /// Do not drop the future of this call, as [`tokio::time::timeout`] does: the
    /// radio stays a modem then. To end after some time, use
    /// `radio.stop_when(tokio::time::sleep(time))`.
    ///
    /// If the radio was a modem already, because a program was killed for example,
    /// it stays one, at the port where it was. Turn the mode off with
    /// `Setting::DvGatewayMode.to("Off")`.
    ///
    /// # Errors
    ///
    /// Returns [`TerminalError`], which says whether the radio is set as before. If
    /// it is not, the error has the old values.
    ///
    /// # Panics
    ///
    /// Panics when `program` does, once the settings are back. If they could not be
    /// put back, the call returns the error for that instead, with what the panic
    /// said.
    ///
    /// [`dstar-station`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-station
    /// [`GatewayDestinations::set_reflector_terminal`]: crate::memory::gateway_destination::GatewayDestinations::set_reflector_terminal
    pub async fn run_terminal(
        &mut self,
        backup: impl AsRef<Path>,
        program: impl AsyncFnOnce(Terminal<'_, H>) -> Result<(), Box<dyn Error + Send + Sync>>,
    ) -> Result<(), TerminalError> {
        let backup = backup.as_ref();
        let backup_at_end = beside(backup);
        let is_free = durable_file::check_new(&backup_at_end).map_err(Failure::from);
        is_free.map_err(|failure| TerminalError::NotStarted(failure.into()))?;
        let (modem, report) = match self.start_terminal(backup).await {
            Ok(started) => started,
            Err(error) => return Err(self.not_started(error, &backup_at_end).await),
        };
        let undo = report.undo();
        let (modem, loan) = lend(modem);
        let stop = self.stop_handle();
        let terminal = Terminal {
            modem,
            lacks_callsign: lacks_callsign(&report),
            report,
            radio: self,
        };
        let ending = until_stopped(async { program(terminal).await }, &stop).await;
        let closed = match timeout(CLOSE_BUDGET, loan.recall()).await {
            Ok(modem) => self.close(modem).await,
            // The program keeps a call to the modem without going on with it. The next
            // step says that the port is in use.
            Err(_elapsed) => Ok(()),
        };
        let put_back = self.put_back(&backup_at_end, &undo).await;
        let (panic, failed) = match ending {
            Ending::Returned(returned) => (None, returned.err()),
            Ending::Panicked(panic) => {
                let message = said(&*panic).into();
                (Some(panic), Some(message))
            }
        };
        let answers = match put_back {
            Err(error) if error.written() != Written::Everything => {
                return Err(TerminalError::NotPutBack {
                    error,
                    undo,
                    before: failed,
                });
            }
            answers => answers,
        };
        if let Some(panic) = panic {
            resume_unwind(panic);
        }
        if let Some(error) = failed {
            return Err(TerminalError::Program(error));
        }
        answers
            .and_then(|()| closed.map_err(TmD750Error::from))
            .map_err(TerminalError::AtTheEnd)
    }

    /// Put the settings back after the radio did not become a modem.
    async fn not_started(&mut self, error: TmD750Error, backup: &Path) -> TerminalError {
        let undo = error.undo().into_iter();
        let undo: Vec<Change> = undo.map(Change::allow_all).collect();
        if error.needs_power_cycle() && !undo.is_empty() {
            // The radio answers nothing before that.
            return TerminalError::NotPutBack {
                error,
                undo,
                before: None,
            };
        }
        match self.put_back(backup, &undo).await {
            Err(failure) if failure.written() != Written::Everything => TerminalError::NotPutBack {
                error: failure,
                undo,
                before: Some(error.into()),
            },
            // What failed first says why there was no modem.
            _ => TerminalError::NotStarted(error),
        }
    }

    /// Put the old values of settings back. A stop does not end this, and is left
    /// for the next call.
    ///
    /// # Errors
    ///
    /// Fails with [`Written::Everything`] when the settings are back, but the radio
    /// does not answer since.
    async fn put_back(&mut self, backup: &Path, undo: &[Change]) -> Result<(), TmD750Error> {
        if undo.is_empty() {
            return Ok(());
        }
        if self.condition == Condition::Answers {
            // It can have been turned off and on meanwhile.
            self.condition = Condition::MayRestart;
        }
        let unstoppable = Unstoppable::new(self);
        let changed = unstoppable.radio.change_settings(backup, undo.to_vec());
        changed.await.map(|_report| ())
    }

    /// Make the radio a D-STAR modem, and leave it one: turn on Terminal Mode for
    /// reflectors, and return the connection to the modem and what was changed.
    ///
    /// [`Self::run_terminal`] also puts the settings back, whatever happens, and is
    /// the right call for most programs. Take this one when the mode is to stay on
    /// after your program, or when it is turned on and off in different places,
    /// such as by two buttons of a window.
    ///
    /// In this mode the radio exchanges its D-STAR calls with the program instead
    /// of sending them over the air. The modem is at a USB port of the radio, and
    /// the connection in use goes on taking commands. So a second port has to be
    /// connected. Over Bluetooth that is the USB port of the panel or, without it,
    /// that of the main unit. The modem speaks the protocol of an MMDVM modem. The
    /// crate [`dstar-station`] does all that a station needs with it, and
    /// `mmdvm::dstar` (crate [`mmdvm`]) runs the modem alone.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let (modem, report) = radio.start_terminal("before.d750").await?;
    ///
    /// // Use the modem. `radio` takes commands meanwhile.
    /// println!("{}", radio.read_status().await?);
    ///
    /// // Turn the mode off again.
    /// drop(modem);
    /// let _report = radio
    ///     .change_settings("between.d750", report.undo())
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// This works like [`Self::change_settings`], with these settings, and saves
    /// the old ones in the new file `backup`:
    ///
    /// | Menu | Setting | Value |
    /// |---|---|---|
    /// | 650 | [`Setting::DvGatewayMode`] | Terminal Mode |
    /// | 670 | [`Setting::DvGatewayTerminalMode`] | Reflector TERM Mode |
    /// | 673 | [`Setting::DvGatewayDeviceName`] | TM-D750, by which programs know the modem |
    /// | 986 | [`Setting::DvGatewayInterface`] | the USB port of the modem |
    /// | none | [`Setting::TncMode`] | Off, when the TNC uses band A (Menu 506) |
    ///
    /// The mode uses band A, so a TNC on this band is off meanwhile: the radio
    /// receives no packets and sends no beacons. A TNC on band B goes on. The mode
    /// sends the callsign of Menu 651. Without one there
    /// ([`Settings::dv_gateway_callsign`]) the radio does not transmit.
    ///
    /// The mode stays on until it is turned off, also when the program ends or the
    /// radio is turned off. [`ChangeReport::undo`] has the changes that put
    /// everything back, a TNC that sends beacons included. They need no permission.
    /// When the mode is on like this already, nothing is written, and the report
    /// has nothing to undo: turn it off with `Setting::DvGatewayMode.to("Off")`.
    /// When it was on at another port, such as for a telephone with Bluetooth,
    /// `undo` moves the modem back there.
    ///
    /// PTT calls the destination that the Reflector menu of the radio sets. A
    /// program chooses it with [`GatewayDestinations::set_reflector_terminal`],
    /// before this call.
    ///
    /// Close the modem before the next call that uses programming mode, such as the
    /// one that turns the mode off. It needs all USB ports of the radio.
    ///
    /// For a modem over Bluetooth, or with only one port connected, change these
    /// settings yourself.
    ///
    /// [`dstar-station`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-station
    /// [`mmdvm`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/mmdvm
    /// [`GatewayDestinations::set_reflector_terminal`]: crate::memory::gateway_destination::GatewayDestinations::set_reflector_terminal
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`Failure::OtherPortMissing`] comes before anything
    /// is changed. When the radio does not answer as a modem afterwards, the error
    /// has what turns the mode off ([`TmD750Error::undo`]).
    pub async fn start_terminal(
        &mut self,
        backup: impl AsRef<Path>,
    ) -> Result<(H::Connection, ChangeReport), TmD750Error> {
        let (modem, band_of_tnc) = self.find_modem_port().await?;
        let mut values = vec![
            (Setting::DvGatewayInterface, modem.menu_value()),
            (Setting::DvGatewayTerminalMode, "Reflector TERM Mode"),
            (Setting::DvGatewayDeviceName, "TM-D750"),
            (Setting::DvGatewayMode, "Terminal Mode"),
        ];
        if band_of_tnc == Band::A {
            // The radio turns it off by itself, and does not turn it on again after
            // this mode.
            values.push((Setting::TncMode, "Off"));
        }
        let changes = values.into_iter().map(|(setting, value)| {
            let change = setting.to(value);
            change
                .unwrap_or_else(|_| unreachable!("{setting} has the value {value}"))
                .allow_disconnect()
        });
        let report = self.change_settings(backup, changes).await?;
        let report = report.with_allowed_undo();
        match self.open_modem(modem).await {
            Ok(modem) => Ok((modem, report)),
            Err(failure) => Err(TmD750Error::after(&report, failure)),
        }
    }

    /// The USB port of this radio that can become the modem, and the band that its
    /// TNC uses.
    async fn find_modem_port(&mut self) -> Result<(Interface, Band), TmD750Error> {
        // Menu 986 of a new radio names it.
        let first = Interface::PanelUsb;
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let mode = radio.get_dv_gateway_mode().await;
        let tnc = radio.get_tnc_mode().await;
        let port = if matches!(mode, Ok(DvGatewayMode::Terminal)) {
            // The port can be the modem already, which tells no serial number.
            self.close(radio.into_transport()).await?;
            self.other_ports(first).into_iter().next()
        } else {
            let mut others = self.others_of(&mut radio, first).await;
            self.close(radio.into_transport()).await?;
            match self.open_next(&mut others).await? {
                Some((port, other)) => {
                    self.close(other.into_transport()).await?;
                    Some(port)
                }
                None => None,
            }
        };
        let band_of_tnc = tnc.map_err(Failure::Radio)?.data_band;
        let found = port.as_ref().and_then(Endpoint::interface);
        Ok((found.ok_or(Failure::OtherPortMissing)?, band_of_tnc))
    }

    /// Open the USB port `modem`, and wait until the radio answers there as a
    /// modem.
    async fn open_modem(&mut self, modem: Interface) -> Result<H::Connection, Failure> {
        let end = self.host.now() + READINESS_BUDGET;
        loop {
            self.check_stop()?;
            let failure = match self.ask_modem(modem).await {
                Ok(modem) => return Ok(modem),
                Err(failure) => failure,
            };
            let is_final = matches!(failure, Failure::Stopped | Failure::PortUnsteady(_));
            if is_final || self.host.now() >= end {
                return Err(failure);
            }
            self.host.wait(RETRY_INTERVAL).await;
        }
    }

    /// Open the USB port `modem`, and ask for the version of the modem there.
    async fn ask_modem(&mut self, modem: Interface) -> Result<H::Connection, Failure> {
        let mut ports = self.other_ports(modem).into_iter();
        let port = ports.find(|port| port.interface() == Some(modem));
        let port = self.steady(port.ok_or(Failure::OtherPortMissing)?).await?;
        self.host.stage(ControlStage::Modem);
        let mut modem = self.open_silently(&port).await?;
        if probe_version(&mut modem, ANSWER_BUDGET).await.is_ok() {
            return Ok(modem);
        }
        self.close(modem).await?;
        Err(Failure::NoModem {
            port: port.to_string(),
        })
    }
}

/// A radio whose calls are not stopped until this is dropped.
struct Unstoppable<'a, H> {
    radio: &'a mut TmD750<H>,
    /// The handle that the program has.
    stop: StopHandle,
}

impl<'a, H> Unstoppable<'a, H> {
    fn new(radio: &'a mut TmD750<H>) -> Self {
        let stop = std::mem::take(&mut radio.stop);
        Self { radio, stop }
    }
}

impl<H> Drop for Unstoppable<'_, H> {
    fn drop(&mut self) {
        std::mem::swap(&mut self.radio.stop, &mut self.stop);
    }
}

/// The file for the second backup, beside `backup`.
fn beside(backup: &Path) -> PathBuf {
    let mut name = backup.file_stem().unwrap_or_default().to_owned();
    name.push("-end");
    if let Some(extension) = backup.extension() {
        name.push(".");
        name.push(extension);
    }
    backup.with_file_name(name)
}

/// Whether the radio has no callsign for Terminal Mode, as its backup says.
fn lacks_callsign(report: &ChangeReport) -> bool {
    let file = report.backup_file().and_then(|file| fs::read(file).ok());
    let settings = file.and_then(|file| Settings::from_d750(&file).ok());
    settings.is_some_and(|settings| settings.dv_gateway_callsign().is_none())
}

/// Run `program` until it ends, or until someone asks for a stop.
async fn until_stopped(
    program: impl Future<Output = Result<(), Box<dyn Error + Send + Sync>>>,
    stop: &StopHandle,
) -> Ending {
    let mut program = Box::pin(program);
    let mut stopped = pin!(stop.stopped());
    let ending = future::poll_fn(|context| {
        // The program comes first: it can take the stop itself.
        let polled = catch_unwind(AssertUnwindSafe(|| program.as_mut().poll(context)));
        match polled {
            Ok(Poll::Ready(Err(error))) if is_stop(&*error) => {
                Poll::Ready(Ending::Returned(Ok(())))
            }
            Ok(Poll::Ready(returned)) => Poll::Ready(Ending::Returned(returned)),
            Ok(Poll::Pending) => {
                let stopped = stopped.as_mut().poll(context);
                stopped.map(|()| Ending::Returned(Ok(())))
            }
            Err(panic) => Poll::Ready(Ending::Panicked(panic)),
        }
    })
    .await;
    // What the program still holds can panic, too.
    let dropped = catch_unwind(AssertUnwindSafe(|| drop(program)));
    dropped.map_or_else(Ending::Panicked, |()| ending)
}

/// Whether a stop has ended a call of the program to the radio. The program can
/// have put the error of that into one of its own.
fn is_stop(error: &(dyn Error + 'static)) -> bool {
    iter::successors(Some(error), |&error| error.source()).any(|error| {
        let error = error.downcast_ref::<TmD750Error>();
        error.is_some_and(|error| matches!(error.failure(), Failure::Stopped))
    })
}

/// What a panic said.
fn said(panic: &(dyn Any + Send)) -> String {
    let text = panic.downcast_ref::<&str>().copied();
    let text = text.or_else(|| panic.downcast_ref::<String>().map(String::as_str));
    let text = text.unwrap_or("it gave no reason");
    format!("the program panicked: {text}")
}
