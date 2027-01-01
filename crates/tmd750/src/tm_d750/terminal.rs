//! Terminal Mode in one call.

use std::error::Error;
use std::fmt;
use std::path::Path;
use std::time::Duration;

use kenwood_transport::{Lent, lend};
use mmdvm::probe::probe_version;
use tokio::time::timeout;

use super::{Failure, RunError, TmD750, TmD750Error};
use crate::radio::ToPutBack;
use crate::radio::readiness::{
    CLOSE_BUDGET, ControlHost, ControlStage, READINESS_BUDGET, SystemControlHost,
};
use crate::settings::{ChangeReport, Setting, Settings};
use crate::transport::Interface;
use crate::types::Band;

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
    /// What was changed to make the radio a modem, of the settings that
    /// [`TmD750::start_terminal`] lists. All of it is put back at the end. When
    /// Terminal Mode was on already, [`Setting::DvGatewayMode`] is not in it, and
    /// the mode stays on.
    pub report: ChangeReport,
    /// Whether the radio has no callsign for this mode, and so does not transmit.
    /// The user can enter one in Menu 651 ([`Settings::dv_gateway_callsign`]).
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
    /// half a minute each. Before each of the two changes, the settings, channels
    /// and lists are saved as with [`Self::back_up`]: in the new file `backup`, and
    /// at the end in a second new file beside it, `before-end.d750` for
    /// `before.d750`.
    ///
    /// # What PTT calls
    ///
    /// PTT is on band A when the program begins, and calls the program. On band B
    /// it transmits over the air as in any other mode, so do not press BAND SEL B
    /// before a call.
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
    ///   the end, wait for the stop in the program, with
    ///   [`StopHandle::stopped`](super::StopHandle::stopped).
    ///
    /// A stop does not end the work after that. If the radio was turned off and on
    /// meanwhile, this waits for it up to a minute. If the radio transmits over the
    /// air and goes on for [`TRANSMISSION_LIMIT`], this ends the transmission: a
    /// program that is stopped in [`Radio::transmit_until`] leaves it on.
    ///
    /// Do not drop the future of this call, as `tokio::time::timeout` does: the
    /// radio stays a modem then. To end after some time, use
    /// `radio.stop_when(tokio::time::sleep(time))`.
    ///
    /// If the radio was a modem already, because a program was killed for example,
    /// it stays one, at the port where it was. Turn the mode off with
    /// `Setting::DvGatewayMode.to("Off")`.
    ///
    /// # Errors
    ///
    /// Returns [`RunError`], which says whether the old settings are back. If they
    /// are not, it has them.
    ///
    /// # Panics
    ///
    /// Panics when `program` or the observer of [`Self::on_progress`] does, once
    /// the settings are back. If they could not be put back, the call returns the
    /// error for that instead, which also tells of the panic.
    ///
    /// [`dstar-station`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-station
    /// [`GatewayDestinations::set_reflector_terminal`]: crate::memory::gateway_destination::GatewayDestinations::set_reflector_terminal
    /// [`Radio::transmit_until`]: crate::Radio::transmit_until
    /// [`TRANSMISSION_LIMIT`]: crate::radio::programming::TRANSMISSION_LIMIT
    pub async fn run_terminal(
        &mut self,
        backup: impl AsRef<Path>,
        program: impl AsyncFnOnce(Terminal<'_, H>) -> Result<(), Box<dyn Error + Send + Sync>>,
    ) -> Result<(), RunError> {
        let backup = backup.as_ref();
        let run = self.begin_run(backup)?;
        let started = run.shield(self).radio.become_modem(backup).await;
        let (modem, report, settings) = match started {
            Ok(started) => started,
            Err(error) => return Err(self.not_started(run, error).await),
        };
        let undo = report.undo();
        let (modem, loan) = lend(modem);
        let stop = self.stop_handle();
        let terminal = Terminal {
            modem,
            lacks_callsign: settings.dv_gateway_callsign().is_none(),
            report,
            radio: self,
        };
        let program = async { program(terminal).await };
        let ending = run.until_stopped(program, &stop).await;
        let closed = match timeout(CLOSE_BUDGET, loan.recall()).await {
            Ok(modem) => self.close(modem).await,
            // The program keeps a call to the modem without going on with it. The next
            // step says that the port is in use.
            Err(_elapsed) => Ok(()),
        };
        // The connections for commands belong to the program.
        let left = ToPutBack::NOTHING;
        self.end_run(run, ending, closed, left, None, undo).await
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
    /// | none | [`Setting::DvDataMode`] | Off |
    /// | none | [`Setting::ControlBand`] | A Band |
    /// | none | [`Setting::PttBand`] | A Band |
    /// | none | [`Setting::TncMode`] | Off, when the TNC uses band A (Menu 506) |
    ///
    /// The mode uses band A. A display that shows one band shows this one
    /// meanwhile, because a radio that starts with band B alone does not become a
    /// modem. A TNC on band A is off: the radio receives no packets and sends no
    /// beacons. A TNC on band B goes on.
    ///
    /// The mode sends the callsign of Menu 651. Without one there
    /// ([`Settings::dv_gateway_callsign`]) the radio does not transmit.
    ///
    /// The mode stays on until it is turned off, also when the program ends or the
    /// radio is turned off. [`ChangeReport::undo`] has the changes that put
    /// everything back, also a TNC that sends beacons and D-STAR data mode. They
    /// need no permission.
    /// When everything is set like this already, nothing is written, and the report
    /// has nothing to undo: turn the mode off with
    /// `Setting::DvGatewayMode.to("Off")`. When it was on at another port, such as
    /// for a telephone with Bluetooth, `undo` moves the modem back there.
    ///
    /// PTT calls the destination that the Reflector menu of the radio sets. A
    /// program chooses it with [`GatewayDestinations::set_reflector_terminal`],
    /// before this call. Once somebody has moved PTT to band B at the radio, it
    /// transmits over the air there.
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
    /// Returns [`TmD750Error`]. Without a second port it is
    /// [`Failure::OtherPortMissing`], and nothing is changed. If that port belongs
    /// to another radio, this shows only when this one has started again. Then, and
    /// when the radio does not answer as a modem, the error has what turns the mode
    /// off ([`TmD750Error::undo`]).
    pub async fn start_terminal(
        &mut self,
        backup: impl AsRef<Path>,
    ) -> Result<(H::Connection, ChangeReport), TmD750Error> {
        let (modem, report, _settings) = self.become_modem(backup.as_ref()).await?;
        Ok((modem, report))
    }

    /// [`Self::start_terminal`], which also returns the settings that the radio has
    /// then.
    async fn become_modem(
        &mut self,
        backup: &Path,
    ) -> Result<(H::Connection, ChangeReport, Settings), TmD750Error> {
        let _call = self.begin_call();
        let (modem, band_of_tnc) = self.find_modem_port().await?;
        let mut values = vec![
            (Setting::DvGatewayInterface, modem.menu_value()),
            (Setting::DvGatewayTerminalMode, "Reflector TERM Mode"),
            (Setting::DvGatewayDeviceName, "TM-D750"),
            (Setting::DvGatewayMode, "Terminal Mode"),
            // The port of the modem can be that of the data.
            (Setting::DvDataMode, "Off"),
            // A radio that starts with band B alone on the display is no modem.
            (Setting::ControlBand, "A Band"),
            // On band B, PTT would transmit over the air.
            (Setting::PttBand, "A Band"),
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
        let (report, settings) = self.change_by_session(backup, changes.collect()).await?;
        let report = report.with_allowed_undo();
        match self.await_modem(modem).await {
            Ok(modem) => Ok((modem, report, settings)),
            Err(failure) => Err(TmD750Error::after(&report, failure)),
        }
    }

    /// The other USB port of the radio, which can become the modem, and the band
    /// that its TNC uses.
    async fn find_modem_port(&mut self) -> Result<(Interface, Band), TmD750Error> {
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let tnc = radio.get_tnc_mode().await;
        self.close(radio.into_transport()).await?;
        let port = self.find_other_port().await?;
        Ok((port, tnc.map_err(Failure::Radio)?.data_band))
    }

    /// Open the USB port `modem` of a radio that has just started as one, and wait
    /// until it answers.
    async fn await_modem(&mut self, modem: Interface) -> Result<H::Connection, Failure> {
        let end = self.host.now() + READINESS_BUDGET;
        loop {
            self.check_stop()?;
            match self.ask_modem(modem).await {
                Ok(connection) => return Ok(connection),
                Err(failure) => self.await_next_try(failure, end).await?,
            }
        }
    }

    /// Open the USB port `modem`, and ask for the version of the modem there.
    async fn ask_modem(&mut self, modem: Interface) -> Result<H::Connection, Failure> {
        let (port, mut modem) = self.open_other(modem, ControlStage::Modem).await?;
        if probe_version(&mut modem, ANSWER_BUDGET).await.is_ok() {
            return Ok(modem);
        }
        self.close(modem).await?;
        Err(Failure::NoModem {
            port: port.to_string(),
        })
    }
}
