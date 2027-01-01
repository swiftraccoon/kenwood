//! Settings and state of the radio as a whole: clock, serial number, battery,
//! display, Bluetooth, attenuator, reports and USB audio.

use crate::error::{Error, ProtocolError};
use crate::protocol::{Command, Response};
use crate::types::{
    BacklightControl, Band, BandMode, BatteryLevel, RadioClock, RadioType, SerialInformation,
    UsbAudioOutput,
};
use kenwood_transport::Transport;

use super::{Radio, other_reply};

impl<T: Transport> Radio<T> {
    /// Returns the date and time of the radio, or [`RadioClock::Unavailable`] if it
    /// has none (`RT`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_real_time_clock(&mut self) -> Result<RadioClock, Error> {
        tracing::debug!("reading real-time clock");
        let response = self.execute(Command::GetRealTimeClock).await?;
        match response {
            Response::RealTimeClock { clock } => Ok(clock),
            other => Err(other_reply("RT", &other)),
        }
    }

    /// Returns the serial number and the model code (`AE`).
    ///
    /// The library keeps the first reply and compares it whenever it opens the
    /// connection again. Call this once after you connect, so that no later command
    /// goes to another radio.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command), and
    /// [`Error::RadioIdentityMismatch`] if the reply differs from the first one.
    /// Then CAT commands stay blocked.
    pub async fn get_serial_information(&mut self) -> Result<SerialInformation, Error> {
        tracing::debug!("reading radio serial information");
        let response = self.execute(Command::GetSerialInfo).await?;
        match response {
            Response::SerialInformation(information) => {
                self.retain_serial_information(&information)?;
                Ok(information)
            }
            other => Err(other_reply("AE", &other)),
        }
    }

    /// Returns the charge of the battery in steps (`BL`).
    ///
    /// [`BatteryLevel::Charging`] stands for charging over USB only. In a charging
    /// cradle the radio reports the level.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use kenwood_thd75::types::BatteryLevel;
    /// use kenwood_thd75::Radio;
    /// use kenwood_transport::MockTransport;
    ///
    /// let mut mock = MockTransport::new();
    /// mock.expect(b"BL\r", b"BL 3\r");
    ///
    /// let mut radio = Radio::new(mock);
    /// assert_eq!(radio.get_battery_level().await?, BatteryLevel::Full);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_battery_level(&mut self) -> Result<BatteryLevel, Error> {
        tracing::debug!("reading battery level");
        let response = self.execute(Command::GetBatteryLevel).await?;
        match response {
            Response::BatteryLevel { level } => Ok(level),
            other => Err(other_reply("BL", &other)),
        }
    }

    /// Returns when the display is lit (`LC`, Menu 900).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_backlight_control(&mut self) -> Result<BacklightControl, Error> {
        tracing::debug!("reading backlight control mode");
        let response = self.execute(Command::GetBacklightControl).await?;
        match response {
            Response::BacklightControl { mode } => Ok(mode),
            other => Err(other_reply("LC", &other)),
        }
    }

    /// Sets when the display is lit (`LC`, Menu 900).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_backlight_control(&mut self, mode: BacklightControl) -> Result<(), Error> {
        tracing::info!(?mode, "setting backlight control mode");
        let response = self.execute(Command::SetBacklightControl { mode }).await?;
        match response {
            Response::BacklightControl { .. } => Ok(()),
            other => Err(other_reply("LC", &other)),
        }
    }

    /// Returns whether the display shows one band or both (`DL`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_band_mode(&mut self) -> Result<BandMode, Error> {
        tracing::debug!("reading band presentation");
        let response = self.execute(Command::GetBandMode).await?;
        match response {
            Response::BandMode { mode } => Ok(mode),
            other => Err(other_reply("DL", &other)),
        }
    }

    /// Sets whether the display shows one band or both (`DL`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_band_mode(&mut self, mode: BandMode) -> Result<(), Error> {
        tracing::debug!(?mode, "setting band presentation");
        let response = self.execute(Command::SetBandMode { mode }).await?;
        match response {
            Response::BandMode { .. } => Ok(()),
            other => Err(other_reply("DL", &other)),
        }
    }

    /// Returns whether Bluetooth is on (`BT`, Menu 930).
    ///
    /// This does not tell whether a computer is paired or can open the serial port.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_bluetooth(&mut self) -> Result<bool, Error> {
        tracing::debug!("reading Bluetooth state");
        let response = self.execute(Command::GetBluetooth).await?;
        match response {
            Response::Bluetooth { enabled } => Ok(enabled),
            other => Err(other_reply("BT", &other)),
        }
    }

    /// Switches Bluetooth on or off (`BT`, Menu 930).
    ///
    /// If the radio refuses the command, write the setting `radio.BluetoothOnOff`
    /// with [`apply_menu_patches`](Self::apply_menu_patches).
    ///
    /// # Errors
    ///
    /// Returns [`Error::BluetoothControlActive`], without sending anything, if this
    /// would switch off the connection in use; see [`Transport::uses_bluetooth`].
    /// Use USB then. Also returns the [errors of a CAT
    /// command](Self#errors-of-a-cat-command).
    pub async fn set_bluetooth(&mut self, enabled: bool) -> Result<(), Error> {
        if !enabled && self.transport.uses_bluetooth() {
            return Err(Error::BluetoothControlActive);
        }
        tracing::info!(enabled, "setting Bluetooth state");
        let response = self.execute(Command::SetBluetooth { enabled }).await?;
        match response {
            Response::Bluetooth { .. } => Ok(()),
            other => Err(other_reply("BT", &other)),
        }
    }

    /// Returns whether the attenuator of a band is on (`RA`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_attenuator(&mut self, band: Band) -> Result<bool, Error> {
        tracing::debug!(?band, "reading attenuator state");
        let response = self.execute(Command::GetAttenuator { band }).await?;
        match response {
            Response::Attenuator { enabled, .. } => Ok(enabled),
            other => Err(other_reply("RA", &other)),
        }
    }

    /// Switches the attenuator of a band on or off (`RA`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_attenuator(&mut self, band: Band, enabled: bool) -> Result<(), Error> {
        tracing::debug!(?band, enabled, "setting attenuator state");
        let response = self
            .execute(Command::SetAttenuator { band, enabled })
            .await?;
        match response {
            Response::Attenuator { .. } => Ok(()),
            other => Err(other_reply("RA", &other)),
        }
    }

    /// Returns whether the radio reports changes by itself (`AI`).
    ///
    /// If it does, and the serial number is known,
    /// [`reconnect`](Self::reconnect) switches the reports on again.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_auto_info(&mut self) -> Result<bool, Error> {
        tracing::debug!("reading auto-info mode");
        let response = self.execute(Command::GetAutoInfo).await?;
        match response {
            Response::AutoInfo { enabled } => {
                self.auto_info_enabled = enabled;
                Ok(enabled)
            }
            other => Err(other_reply("AI", &other)),
        }
    }

    /// Sets whether the radio reports changes by itself (`AI`).
    ///
    /// The reports come on the interface that sent this command. Read them with
    /// [`monitor`](Self::monitor) or [`subscribe`](Self::subscribe). The radio can
    /// report `AG`, `BC`, `BY`, `DL`, `FQ`, `FR`, `FS`, `FT`, `IO`, `MD`, `SF`,
    /// `SM` and `VM`. What makes it send each of them is unverified, and no report
    /// of the squelch level (`SQ`) was seen.
    ///
    /// [`reconnect`](Self::reconnect) switches the reports on again, but not of
    /// another radio. So `true` first reads the serial number (`AE`), unless it is
    /// known.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_auto_info(&mut self, enabled: bool) -> Result<(), Error> {
        tracing::info!(enabled, "setting auto-info mode");
        if enabled {
            self.require_serial_information().await?;
        }
        let response = self.execute(Command::SetAutoInfo { enabled }).await?;
        match response {
            Response::AutoInfo {
                enabled: response_enabled,
            } if response_enabled == enabled => {}
            Response::AutoInfoAck => {
                // The reply `AI` without a value says that the command was accepted, not what
                // the state is.
                let observed = self.get_auto_info().await?;
                if observed != enabled {
                    return Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                        expected: format!("AI {} after it was set", u8::from(enabled)),
                        actual: format!("AI {}", u8::from(observed)).into_bytes(),
                    }));
                }
            }
            other => return Err(other_reply("AI", &other)),
        }
        // `reconnect` sets this again, so it must be the state of the radio.
        self.auto_info_enabled = enabled;
        Ok(())
    }

    /// Returns the market and the hardware variant of the radio (`TY`).
    ///
    /// `K,2`, for example, is a radio for the United States with variant 2. What
    /// the sixteen possible variants stand for is unknown.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_radio_type(&mut self) -> Result<RadioType, Error> {
        tracing::debug!("reading radio type/region");
        let response = self.execute(Command::GetRadioType).await?;
        match response {
            Response::RadioType(radio_type) => Ok(radio_type),
            other => Err(other_reply("TY", &other)),
        }
    }

    /// Returns which signal the USB audio device of the radio sends (`IO`, Menu
    /// 102): the received sound, the intermediate frequency (IF) or the detector
    /// signal.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_usb_audio_output(&mut self) -> Result<UsbAudioOutput, Error> {
        tracing::debug!("reading USB audio output selection");
        let response = self.execute(Command::GetUsbAudioOutput).await?;
        match response {
            Response::UsbAudioOutput { output } => Ok(output),
            other => Err(other_reply("IO", &other)),
        }
    }

    /// Selects the signal that the USB audio device of the radio sends (`IO`, Menu
    /// 102).
    ///
    /// IF and Detect need Band B and the display of a single band. While one of
    /// them is selected, the radio refuses some commands, such as `FO` and `BC`.
    /// [`enter_if_tap`](Self::enter_if_tap) prepares the radio, tunes it, and sets
    /// it back.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_usb_audio_output(&mut self, output: UsbAudioOutput) -> Result<(), Error> {
        tracing::debug!(?output, "setting USB audio output selection");
        let response = self.execute(Command::SetUsbAudioOutput { output }).await?;
        match response {
            Response::UsbAudioOutput { .. } => Ok(()),
            other => Err(other_reply("IO", &other)),
        }
    }

    /// Returns whether an SD card is in the radio (`SD`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_sd_status(&mut self) -> Result<bool, Error> {
        tracing::debug!("reading SD-card presence");
        let response = self.execute(Command::GetSdCard).await?;
        match response {
            Response::SdCard { present } => Ok(present),
            other => Err(other_reply("SD", &other)),
        }
    }
}
