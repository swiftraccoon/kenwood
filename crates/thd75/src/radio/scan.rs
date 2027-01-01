//! Tuning step, and the antenna for MW and SW.

use crate::error::Error;
use crate::protocol::{Command, Response};
use crate::types::{AntennaInput, Band, StepSize};
use kenwood_transport::Transport;

use super::{Radio, other_reply};

impl<T: Transport> Radio<T> {
    /// Returns the tuning step of a band (`SF`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_step_size(&mut self, band: Band) -> Result<StepSize, Error> {
        tracing::debug!(?band, "reading step size");
        let response = self.execute(Command::GetStepSize { band }).await?;
        match response {
            Response::StepSize {
                band: response_band,
                step,
            } if response_band == band => Ok(step),
            other => Err(other_reply("SF", &other)),
        }
    }

    /// Sets the tuning step of a band (`SF`). The transmit step stays as it is.
    ///
    /// This also changes a setting that the radio keeps. On a TH-D75A with firmware
    /// `1.03.AZM` over USB, Band B stored the number of the [`StepSize`] in byte
    /// `0x730` of the memory at 145.240 MHz, and in byte `0x734` at 180.750 MHz.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_step_size(&mut self, band: Band, step: StepSize) -> Result<(), Error> {
        tracing::info!(?band, ?step, "setting step size");
        let response = self.execute(Command::SetStepSize { band, step }).await?;
        match response {
            Response::StepSize { .. } => Ok(()),
            other => Err(other_reply("SF", &other)),
        }
    }

    /// Returns the antenna for MW and SW (`BS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_antenna_input(&mut self) -> Result<AntennaInput, Error> {
        tracing::debug!("reading MW/SW antenna selection");
        let response = self.execute(Command::GetAntennaInput).await?;
        match response {
            Response::AntennaInput { input } => Ok(input),
            other => Err(other_reply("BS", &other)),
        }
    }

    /// Selects the antenna for MW and SW (`BS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_antenna_input(&mut self, input: AntennaInput) -> Result<(), Error> {
        tracing::info!(?input, "setting MW/SW antenna selection");
        let response = self.execute(Command::SetAntennaInput { input }).await?;
        match response {
            Response::AntennaInput { .. } => Ok(()),
            other => Err(other_reply("BS", &other)),
        }
    }
}
