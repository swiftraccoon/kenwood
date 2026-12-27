//! Terminal Mode in one call.

use std::path::Path;
use std::time::Duration;

use mmdvm::probe::probe_version;

use super::{Failure, TmD750, TmD750Error};
use crate::radio::readiness::{ControlHost, ControlStage, READINESS_BUDGET, RETRY_INTERVAL};
use crate::settings::{ChangeReport, Setting};
use crate::transport::{Endpoint, Interface};
use crate::types::DvGatewayMode;

/// How long the modem may take for one answer.
const ANSWER_BUDGET: Duration = Duration::from_secs(2);

impl<H: ControlHost> TmD750<H> {
    /// Make the radio a D-STAR modem for a program on this computer: turn on
    /// Terminal Mode for reflectors, and return the connection to the modem and what
    /// was changed.
    ///
    /// In this mode the radio exchanges its D-STAR calls with the program instead of
    /// sending them over the air. The modem is at a USB port of the radio, and the
    /// connection in use goes on taking commands. So a second port has to be connected.
    /// Over Bluetooth that is the USB port of the panel or, without it, that of the main
    /// unit. The modem speaks the protocol of an MMDVM modem, which `mmdvm::dstar` runs
    /// (crate [`mmdvm`]).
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
    /// This works like [`Self::change_settings`], with these settings, and saves the
    /// old ones in the new file `backup`:
    ///
    /// | Menu | Setting | Value |
    /// |---|---|---|
    /// | 650 | [`Setting::DvGatewayMode`] | Terminal Mode |
    /// | 670 | [`Setting::DvGatewayTerminalMode`] | Reflector TERM Mode |
    /// | 986 | [`Setting::DvGatewayInterface`] | the USB port of the modem |
    ///
    /// The mode uses band A, and sends the callsign of Menu 651
    /// ([`Setting::DvGatewayMyCallsign`]). It stays on until it is turned off, also
    /// when the program ends or the radio is turned off. When it is on like this
    /// already, nothing is written, and the report has nothing to undo: turn it off
    /// with `Setting::DvGatewayMode.to("Off")`.
    ///
    /// Close the modem before the next call that uses programming mode, such as the
    /// one that turns the mode off. It needs all USB ports of the radio.
    ///
    /// For a modem over Bluetooth, or with only one port connected, change the three
    /// settings yourself.
    ///
    /// [`mmdvm`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/mmdvm
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`Failure::OtherPortMissing`] comes before anything is
    /// changed. When the radio does not answer as a modem afterwards, the error has
    /// what turns the mode off ([`TmD750Error::undo`]).
    pub async fn start_terminal(
        &mut self,
        backup: impl AsRef<Path>,
    ) -> Result<(H::Connection, ChangeReport), TmD750Error> {
        let modem = self.find_modem_port().await?;
        let changes = [
            (Setting::DvGatewayInterface, modem.menu_value()),
            (Setting::DvGatewayTerminalMode, "Reflector TERM Mode"),
            (Setting::DvGatewayMode, "Terminal Mode"),
        ]
        .map(|(setting, value)| {
            let change = setting.to(value);
            change
                .unwrap_or_else(|_| unreachable!("{setting} has the value {value}"))
                .allow_disconnect()
        });
        let report = self.change_settings(backup, changes).await?;
        match self.open_modem(modem).await {
            Ok(modem) => Ok((modem, report)),
            Err(failure) => Err(TmD750Error::after(&report, failure)),
        }
    }

    /// The USB port of this radio that can become the modem.
    async fn find_modem_port(&mut self) -> Result<Interface, TmD750Error> {
        // Menu 986 of a new radio names it.
        let first = Interface::PanelUsb;
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let mode = radio.get_dv_gateway_mode().await;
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
        let found = port.as_ref().and_then(Endpoint::interface);
        Ok(found.ok_or(Failure::OtherPortMissing)?)
    }

    /// Open the USB port `modem`, and wait until the radio answers there as a modem.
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
