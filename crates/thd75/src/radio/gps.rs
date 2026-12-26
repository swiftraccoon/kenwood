//! The GPS receiver of the radio, and its output to the computer.
//!
//! [`Radio::live_gps_fix`] returns the position from this output.

use crate::error::{Error, ProtocolError};
use crate::protocol::{Command, Response};
use crate::types::{GpsRadioMode, GpsSettings, NmeaSentences};
use kenwood_transport::Transport;

use super::Radio;

impl<T: Transport> Radio<T> {
    /// Returns whether the GPS receiver and its output to the computer are on
    /// (`GP`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_gps_settings(&mut self) -> Result<GpsSettings, Error> {
        tracing::debug!("reading GPS settings");
        let response = self.execute(Command::GetGpsSettings).await?;
        match response {
            Response::GpsSettings { settings } => Ok(settings),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "GpsSettings".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the NMEA sentences that the radio sends to the computer (`GS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_gps_sentences(&mut self) -> Result<NmeaSentences, Error> {
        tracing::debug!("reading GPS NMEA sentence flags");
        let response = self.execute(Command::GetGpsSentences).await?;
        match response {
            Response::GpsSentences { sentences } => Ok(sentences),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "GpsSentences".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Switches the GPS receiver and its output to the computer on or off (`GP`).
    ///
    /// Without the receiver the radio has no position of its own for APRS. The
    /// output arrives between the replies to commands, on the interface that Menu
    /// 981 selects. This library sorts it out; another program on the same port may
    /// not.
    ///
    /// [`reconnect`](Self::reconnect) sets this again.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_gps_settings(&mut self, settings: GpsSettings) -> Result<(), Error> {
        tracing::info!(
            gps_enabled = settings.enabled(),
            pc_output = settings.pc_output(),
            "setting GPS settings"
        );
        let response = self.execute(Command::SetGpsSettings { settings }).await?;
        match response {
            Response::GpsSettings { .. } => {
                self.gps_settings = Some(settings);
                Ok(())
            }
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "GpsSettings".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Selects the NMEA sentences that the radio sends to the computer (`GS`).
    ///
    /// [`reconnect`](Self::reconnect) selects them again.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_gps_sentences(&mut self, sentences: NmeaSentences) -> Result<(), Error> {
        tracing::info!(bits = sentences.bits(), "setting GPS NMEA sentences");
        let response = self.execute(Command::SetGpsSentences { sentences }).await?;
        match response {
            Response::GpsSentences { .. } => {
                self.gps_sentences = Some(sentences);
                Ok(())
            }
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "GpsSentences".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns whether the radio works as a transceiver or only as a GPS receiver
    /// (`GM`).
    ///
    /// Reads the firmware version first, unless it is known. Only the [standard
    /// firmware](super::STANDARD_CAT_FIRMWARE_IDENTITIES) gets the command. There
    /// is no method that sets this mode: `GM 1` restarts the radio as a GPS
    /// receiver, and it then answers no commands.
    ///
    /// # Errors
    ///
    /// Returns [`Error::CommandUnavailableOnFirmware`], without sending `GM`, on
    /// other firmware, and the
    /// [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn read_gps_mode(&mut self) -> Result<GpsRadioMode, Error> {
        self.require_firmware_command("GM", super::FirmwareProfile::supports_bare_gps_mode)
            .await?;
        tracing::debug!("reading GPS/Radio mode");
        let response = self.execute(Command::GetGpsMode).await?;
        match response {
            Response::GpsMode { mode } => Ok(mode),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "GpsMode".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }
}
