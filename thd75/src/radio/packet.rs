//! The mode of the TNC, the built-in packet radio modem.
//!
//! With `TN` the radio can also start the KISS and the MMDVM protocol. Then it
//! no longer answers CAT commands, so these modes have their own session types.

use crate::error::{Error, ProtocolError};
use crate::protocol::{Command, Response};
use crate::types::{TncControlMode, TncDataBand, TncState};
use kenwood_transport::Transport;

use super::Radio;

impl<T: Transport> Radio<T> {
    /// Returns the mode of the TNC and its data band (`TN`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_tnc_mode(&mut self) -> Result<TncState, Error> {
        tracing::debug!("reading TNC mode");
        let response = self.execute(Command::GetTncMode).await?;
        match response {
            Response::TncMode { mode, data_band } => Ok(TncState { mode, data_band }),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "TncMode".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Switches the TNC off or to the APRS mode of the radio, and selects its data
    /// band (`TN`).
    ///
    /// In APRS mode the radio can transmit by itself, see
    /// [`set_beacon_mode`](Self::set_beacon_mode).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_tnc_mode(
        &mut self,
        control_mode: TncControlMode,
        data_band: TncDataBand,
    ) -> Result<(), Error> {
        let mode = control_mode.into();
        tracing::info!(?mode, ?data_band, "setting TNC mode");
        let response = self
            .execute(Command::SetTncMode { mode, data_band })
            .await?;
        match response {
            Response::TncMode {
                mode: actual_mode,
                data_band: actual_data_band,
            } if actual_mode == mode && actual_data_band == data_band => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: format!("TncMode {{ mode: {mode:?}, data_band: {data_band:?} }}"),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }
}
