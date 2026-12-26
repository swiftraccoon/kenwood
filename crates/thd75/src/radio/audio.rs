//! Volume, and transmission by voice (VOX).
use crate::error::{Error, ProtocolError};
use crate::protocol::{Command, Response};
use crate::types::{AfGainLevel, VoxDelay, VoxGain};
use kenwood_transport::Transport;

use super::Radio;

impl<T: Transport> Radio<T> {
    /// Returns the volume (`AG`), which both bands share.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use kenwood_thd75::Radio;
    /// use kenwood_transport::MockTransport;
    ///
    /// let mut mock = MockTransport::new();
    /// mock.expect(b"AG\r", b"AG 020\r");
    ///
    /// let mut radio = Radio::new(mock);
    /// assert_eq!(radio.get_af_gain().await?.as_raw(), 20);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_af_gain(&mut self) -> Result<AfGainLevel, Error> {
        tracing::debug!("reading AF gain");
        let response = self.execute(Command::GetAfGain).await?;
        match response {
            Response::AfGain { level } => Ok(level),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "AfGain".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Sets the volume (`AG`) of both bands, from 0 to 200.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_af_gain(&mut self, level: AfGainLevel) -> Result<(), Error> {
        tracing::debug!(?level, "setting global AF gain");
        let response = self.execute(Command::SetAfGain { level }).await?;
        match response {
            Response::AfGain { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "AfGain".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns whether VOX is on (`VX`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_vox(&mut self) -> Result<bool, Error> {
        tracing::debug!("reading VOX state");
        let response = self.execute(Command::GetVox).await?;
        match response {
            Response::Vox { enabled } => Ok(enabled),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "Vox".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Switches VOX on or off (`VX`).
    ///
    /// With VOX on, **the radio transmits by itself** when its microphone picks up
    /// a sound.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_vox(&mut self, enabled: bool) -> Result<(), Error> {
        tracing::debug!(enabled, "setting VOX state");
        let response = self.execute(Command::SetVox { enabled }).await?;
        match response {
            Response::Vox { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "Vox".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the sensitivity of VOX (`VG`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). While
    /// VOX is off, this is [`Error::NotAvailableInCurrentMode`].
    pub async fn get_vox_gain(&mut self) -> Result<VoxGain, Error> {
        tracing::debug!("reading VOX gain");
        let response = self.execute(Command::GetVoxGain).await?;
        match response {
            Response::VoxGain { gain } => Ok(gain),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "VoxGain".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Sets the sensitivity of VOX (`VG`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). While
    /// VOX is off, this is [`Error::NotAvailableInCurrentMode`].
    pub async fn set_vox_gain(&mut self, gain: VoxGain) -> Result<(), Error> {
        tracing::debug!(?gain, "setting VOX gain");
        let response = self.execute(Command::SetVoxGain { gain }).await?;
        match response {
            Response::VoxGain { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "VoxGain".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns how long the radio goes on transmitting after the sound ends (`VD`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). While
    /// VOX is off, this is [`Error::NotAvailableInCurrentMode`].
    pub async fn get_vox_delay(&mut self) -> Result<VoxDelay, Error> {
        tracing::debug!("reading VOX delay");
        let response = self.execute(Command::GetVoxDelay).await?;
        match response {
            Response::VoxDelay { delay } => Ok(delay),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "VoxDelay".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Sets how long the radio goes on transmitting after the sound ends (`VD`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). While
    /// VOX is off, this is [`Error::NotAvailableInCurrentMode`].
    pub async fn set_vox_delay(&mut self, delay: VoxDelay) -> Result<(), Error> {
        tracing::debug!(?delay, "setting VOX delay");
        let response = self.execute(Command::SetVoxDelay { delay }).await?;
        match response {
            Response::VoxDelay { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "VoxDelay".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }
}
