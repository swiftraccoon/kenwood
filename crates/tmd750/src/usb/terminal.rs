//! Terminal Mode in one call.

use std::path::Path;
use std::time::Duration;

use mmdvm::probe::probe_version;

use super::{Failure, UsbRadio, UsbRadioError};
use crate::radio::readiness::{ControlHost, ControlStage, READINESS_BUDGET, RETRY_INTERVAL};
use crate::settings::{ChangeReport, Setting};
use crate::transport::UsbRole;
use crate::types::DvGatewayMode;

/// How long the modem may take for one answer.
const ANSWER_BUDGET: Duration = Duration::from_secs(2);

impl<H: ControlHost> UsbRadio<H> {
    /// Make the radio a D-STAR modem for a program on this computer: turn on
    /// Terminal Mode for reflectors, and return the connection to the modem and what
    /// was changed.
    ///
    /// In this mode the radio exchanges its D-STAR calls with the program instead of
    /// sending them over the air. The modem is at the radio's other USB port, and
    /// [`port`](Self::port) goes on taking commands, so both have to be connected.
    /// The modem speaks the protocol of an MMDVM modem, which `mmdvm::dstar` runs
    /// (crate [`mmdvm`]).
    ///
    /// ```no_run
    /// use kenwood_tmd750::UsbRadio;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = UsbRadio::find()?;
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
    /// | 986 | [`Setting::DvGatewayInterface`] | the other USB port |
    ///
    /// The mode uses band A, and sends the callsign of Menu 651
    /// ([`Setting::DvGatewayMyCallsign`]). It stays on until it is turned off, also
    /// when the program ends or the radio is turned off. When it is on like this
    /// already, nothing is written, and the report has nothing to undo: turn it off
    /// with `Setting::DvGatewayMode.to("Off")`.
    ///
    /// Close the modem before the next call that uses programming mode, such as the
    /// one that turns the mode off. It needs both ports.
    ///
    /// For a modem over Bluetooth, or with only one port connected, change the three
    /// settings yourself.
    ///
    /// [`mmdvm`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/mmdvm
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]. [`Failure::OtherPortMissing`] comes before anything
    /// is changed. When the radio does not answer as a modem afterwards, the error has
    /// what turns the mode off ([`UsbRadioError::undo`]).
    pub async fn start_terminal(
        &mut self,
        backup: impl AsRef<Path>,
    ) -> Result<(H::Connection, ChangeReport), UsbRadioError> {
        self.check_other_port().await?;
        let modem_port = match self.endpoint.usb_role() {
            Some(UsbRole::OperationPanel) => "USB (Main Unit)",
            _ => "USB (Panel)",
        };
        let changes = [
            (Setting::DvGatewayInterface, modem_port),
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
        match self.open_modem().await {
            Ok(modem) => Ok((modem, report)),
            Err(failure) => Err(UsbRadioError::after(&report, failure)),
        }
    }

    /// Check that the other USB port of this radio is connected.
    async fn check_other_port(&mut self) -> Result<(), UsbRadioError> {
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let mode = radio.get_dv_gateway_mode().await;
        let is_there = if matches!(mode, Ok(DvGatewayMode::Terminal)) {
            // The other port can be the modem already, which tells no serial number.
            self.close(radio.into_transport()).await?;
            self.other_port().is_some()
        } else if let Some(other) = self.reopen_at_other_port(radio).await? {
            self.close(other.into_transport()).await?;
            true
        } else {
            false
        };
        if is_there {
            Ok(())
        } else {
            Err(Failure::OtherPortMissing.into())
        }
    }

    /// Open the other USB port, and wait until the radio answers there as a modem.
    async fn open_modem(&mut self) -> Result<H::Connection, Failure> {
        let end = self.host.now() + READINESS_BUDGET;
        loop {
            self.check_stop()?;
            let failure = match self.ask_modem().await {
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

    /// Open the other USB port, and ask the modem for its version.
    async fn ask_modem(&mut self) -> Result<H::Connection, Failure> {
        let port = self.other_port().ok_or(Failure::OtherPortMissing)?;
        let port = self.steady(port).await?;
        self.host.stage(ControlStage::Modem);
        let mut modem = self.open_silently(&port)?;
        if probe_version(&mut modem, ANSWER_BUDGET).await.is_ok() {
            return Ok(modem);
        }
        self.close(modem).await?;
        Err(Failure::NoModem { port: port.path })
    }
}
