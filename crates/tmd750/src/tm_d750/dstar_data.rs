//! D-STAR data mode in one call.

use std::error::Error;
use std::path::Path;

use super::{Failure, RunError, TmD750, TmD750Error};
use crate::radio::dstar_data::DataSession;
use crate::radio::readiness::{ControlHost, ControlStage, READINESS_BUDGET};
use crate::settings::{Change, Setting};
use crate::transport::Interface;

/// The change of `setting` to `value`, with every permission that it needs.
fn allowed(setting: Setting, value: &str) -> Change {
    let change = setting.to(value);
    change
        .unwrap_or_else(|_| unreachable!("{setting} has the value {value}"))
        .allow_all()
}

impl<H: ControlHost> TmD750<H> {
    /// Turn on D-STAR data mode, run `program` with it, and put the settings back.
    ///
    /// A D-STAR call can carry data in the place of the voice. In data mode the
    /// radio transmits what a program sends, and gives it what other stations send.
    /// The user manual calls this Fast Data Communication. `program` is an async
    /// closure. It gets a [`DataSession`], which sends and receives the data, and
    /// has the radio, which goes on taking commands. With band A in DV mode, this
    /// sends a question and waits half a minute for the answer:
    ///
    /// ```no_run
    /// use std::time::Duration;
    ///
    /// use kenwood_tmd750::{Band, TmD750};
    /// use tokio::time::timeout;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// radio.stop_when(tokio::signal::ctrl_c());
    /// let run = radio.run_dstar_data("before.d750", async |data| {
    ///     data.send(Band::A, b"Are you there?\r\n").await?;
    ///     match timeout(Duration::from_secs(30), data.receive()).await {
    ///         Ok(received) => print!("{}", String::from_utf8_lossy(&received?)),
    ///         Err(_elapsed) => println!("No answer"),
    ///     }
    ///     Ok(())
    /// });
    /// # Ok(run.await?)
    /// # }
    /// ```
    ///
    /// The radio transmits the data that the program gives to
    /// [`DataSession::send`], which says what has to be set for that. What it
    /// transmits by itself on the other band, such as beacons in APRS mode, goes
    /// on. The person who runs the program is responsible for all of it and needs
    /// the license for it.
    ///
    /// The data has a USB port of the radio for itself, and the connection in use
    /// goes on taking commands. So a second port has to be connected. Over
    /// Bluetooth that is the USB port of the panel or, without it, that of the main
    /// unit.
    ///
    /// This was tried only with the firmware in an emulator, not on a radio.
    ///
    /// # What is changed
    ///
    /// | Menu | Setting | Value |
    /// |---|---|---|
    /// | none | [`Setting::DvDataMode`] | On |
    /// | 985 | [`Setting::DvInterface`] | the USB port of the data |
    /// | 650 | [`Setting::DvGatewayMode`] | Off |
    /// | 107 | [`Setting::WxAlert`] | Off |
    /// | 134 | [`Setting::PriorityScan`] | Off |
    ///
    /// The last two tune band B again and again. After some calls with WX Alert on,
    /// the radio sent no data any more and took no change.
    ///
    /// The radio starts again when this begins and when it ends, which takes about
    /// half a minute each. Before each of the two changes, the settings, channels
    /// and lists are saved as with [`Self::back_up`]: in the new file `backup`, and
    /// at the end in a second new file beside it, `before-end.d750` for
    /// `before.d750`.
    ///
    /// Meanwhile PTT does not transmit in DV and DR mode, and KISS mode is off if
    /// it was on at the port of the data (Menu 984).
    ///
    /// # How it ends
    ///
    /// The settings are put back when `program`
    ///
    /// - returns, with `Ok` or with an error,
    /// - panics, or
    /// - is stopped by [`Self::stop_when`] or [`Self::stop_handle`]. It ends at the
    ///   `.await` where it is, and the call returns `Ok`. To do something before
    ///   the end, wait for the stop in the program, with
    ///   [`StopHandle::stopped`](super::StopHandle::stopped).
    ///
    /// The radio still finishes the D-STAR call that it has the data of, which
    /// takes some seconds. When that data has
    /// [blocked it](crate::radio::dstar_data#a-blocked-radio), it starts once more
    /// before the settings are put back. A stop does not end the work after that.
    /// The data mode is off then, also when it was on before.
    ///
    /// # When it does not end
    ///
    /// Do not drop the future of this call, as `tokio::time::timeout` does, and do
    /// not kill the program: the data mode stays on then, also when the radio is
    /// turned off. **The radio transmits every line that any program writes to that
    /// port**, such as a command, as soon as a band is in DV or DR.
    /// [`Self::enter_kiss`] and [`Self::read_position`] write commands there, too,
    /// because they can try both ports.
    ///
    /// To turn the mode off, press F and then FROM at the radio in DV or DR mode,
    /// or use this call or [`Self::change_settings`] with
    /// `Setting::DvDataMode.to("Off")` at its other port. To end after some time,
    /// use `radio.stop_when(tokio::time::sleep(time))`.
    ///
    /// Somebody can also turn the mode off at the radio while the program runs.
    /// Then the radio takes the data for commands.
    ///
    /// # Errors
    ///
    /// Returns [`RunError`], which says whether the old settings are back. If they
    /// are not, it has them. Before anything is changed, it is
    /// [`RunError::NotStarted`] with [`Failure::OtherPortMissing`] without a second
    /// port.
    ///
    /// # Panics
    ///
    /// Panics when `program` or the observer of [`Self::on_progress`] does, once
    /// the settings are back. If they could not be put back, the call returns the
    /// error for that instead, which also tells of the panic.
    pub async fn run_dstar_data(
        &mut self,
        backup: impl AsRef<Path>,
        program: impl AsyncFnOnce(
            &mut DataSession<H::Connection>,
        ) -> Result<(), Box<dyn Error + Send + Sync>>,
    ) -> Result<(), RunError> {
        let backup = backup.as_ref();
        let run = self.begin_run(backup)?;
        let entered = run.shield(self).radio.enter_data_mode(backup).await;
        let (mut data, undo) = match entered {
            Ok(entered) => entered,
            Err(error) => return Err(self.not_started(run, error).await),
        };
        let stop = self.stop_handle();
        let program = async { program(&mut data).await };
        let ending = run.until_stopped(program, &stop).await;
        if let Err(error) = data.finish().await {
            // Whether the radio takes commands shows when the settings are put back.
            tracing::debug!(%error, "the end of the last transmission was not seen");
        }
        let (port, radio) = data.into_parts();
        let left = radio.left_over();
        let given = radio.given_data();
        let port_closed = self.close(port).await;
        let radio_closed = self.close(radio.into_transport()).await;
        let closed = port_closed.and(radio_closed);
        self.end_run(run, ending, closed, left, given, undo).await
    }

    /// Turn on D-STAR data mode. Return the session, and the changes that put the
    /// settings back and turn the mode off.
    async fn enter_data_mode(
        &mut self,
        backup: &Path,
    ) -> Result<(DataSession<H::Connection>, Vec<Change>), TmD750Error> {
        // It has to answer before the other port is looked for.
        let (radio, _identity) = self.open(ControlStage::Commands).await?;
        self.close(radio.into_transport()).await?;
        let port = self.find_other_port().await?;
        let changes = vec![
            allowed(Setting::DvInterface, port.menu_value()),
            allowed(Setting::DvDataMode, "On"),
            allowed(Setting::DvGatewayMode, "Off"),
            allowed(Setting::WxAlert, "Off"),
            allowed(Setting::PriorityScan, "Off"),
        ];
        let (report, _settings) = self.change_by_session(backup, changes).await?;
        let report = report.with_allowed_undo();
        let data = match self.open_data_session(port).await {
            Ok(data) => data,
            Err(failure) => return Err(TmD750Error::after(&report, failure)),
        };
        let mut undo = report.undo();
        let turns_off = |change: &Change| change.setting() == Setting::DvDataMode;
        if !undo.iter().any(turns_off) {
            // A program that was killed can have left it on.
            undo.push(allowed(Setting::DvDataMode, "Off"));
        }
        Ok((data, undo))
    }

    /// Open a connection for commands, and the USB port `port` for the data. The
    /// radio has just started, with the data mode on there.
    async fn open_data_session(
        &mut self,
        port: Interface,
    ) -> Result<DataSession<H::Connection>, Failure> {
        if !self.knows_others {
            // Another radio would take the data for commands.
            return Err(Failure::OtherPortMissing);
        }
        let (radio, _identity) = self
            .open(ControlStage::Commands)
            .await
            .map_err(TmD750Error::into_failure)?;
        match self.await_data_port(port).await {
            Ok(port) => Ok(DataSession::new(port, radio)),
            Err(failure) => {
                let _closed = self.close(radio.into_transport()).await;
                Err(failure)
            }
        }
    }

    /// Open the USB port `port`, once it is back. Send nothing.
    async fn await_data_port(&mut self, port: Interface) -> Result<H::Connection, Failure> {
        let end = self.host.now() + READINESS_BUDGET;
        loop {
            self.check_stop()?;
            match self.open_other(port, ControlStage::DstarData).await {
                Ok((_endpoint, connection)) => return Ok(connection),
                Err(failure) => self.await_next_try(failure, end).await?,
            }
        }
    }
}
