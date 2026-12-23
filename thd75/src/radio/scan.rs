//! Tuning step, scan resume, and the antenna for MW and SW.

use crate::error::{Error, ProtocolError};
use crate::protocol::programming;
use crate::protocol::{Command, Response};
use crate::types::{AntennaInput, Band, ScanResumeMethod, StepSize};
use kenwood_transport::Transport;

use super::Radio;

impl<T: Transport> Radio<T> {
    /// Sets when a scan of analog channels goes on after a signal (Menu 130).
    ///
    /// Writes the setting in [programming
    /// mode](super::programming#programming-mode): the radio restarts its USB
    /// connection, and CAT works again when this returns.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](super::programming#errors-of-a-session).
    pub async fn set_analog_scan_resume_via_mcp(
        &mut self,
        method: ScanResumeMethod,
    ) -> Result<(), Error> {
        use super::mcp_offsets;

        tracing::info!(
            ?method,
            offset = mcp_offsets::SCAN_RESUME_ANALOG,
            "setting analog scan resume via MCP"
        );
        self.modify_memory_page(
            programming::WritableMcpPage::new(mcp_offsets::page(mcp_offsets::SCAN_RESUME_ANALOG))?,
            |data| {
                data[const { mcp_offsets::byte_index(mcp_offsets::SCAN_RESUME_ANALOG) }] =
                    method.as_raw();
            },
        )
        .await
    }

    /// Sets when a scan of DV and DR channels goes on after a signal (Menu 131).
    ///
    /// Writes the setting in [programming
    /// mode](super::programming#programming-mode): the radio restarts its USB
    /// connection, and CAT works again when this returns.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](super::programming#errors-of-a-session).
    pub async fn set_digital_scan_resume_via_mcp(
        &mut self,
        method: ScanResumeMethod,
    ) -> Result<(), Error> {
        use super::mcp_offsets;

        tracing::info!(
            ?method,
            offset = mcp_offsets::SCAN_RESUME_DIGITAL,
            "setting digital scan resume via MCP"
        );
        self.modify_memory_page(
            programming::WritableMcpPage::new(mcp_offsets::page(mcp_offsets::SCAN_RESUME_DIGITAL))?,
            |data| {
                data[const { mcp_offsets::byte_index(mcp_offsets::SCAN_RESUME_DIGITAL) }] =
                    method.as_raw();
            },
        )
        .await
    }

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
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: format!("StepSize {{ band: {band:?} }}"),
                actual: format!("{other:?}").into_bytes(),
            })),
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
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "StepSize".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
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
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "AntennaInput".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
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
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "AntennaInput".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }
}
