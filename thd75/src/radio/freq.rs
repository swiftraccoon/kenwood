//! Frequency, mode, power, squelch and channel of the two bands.
//!
//! Most of these commands name a band. [`Radio::transmit`],
//! [`Radio::frequency_up`] and [`Radio::frequency_down`] act on the active
//! band, which [`Radio::set_band`] selects.
//!
//! To tune, use [`Radio::tune_channel`], [`Radio::step_tune`] or
//! [`Radio::direct_tune`]. In memory, call or D-STAR repeater mode the radio
//! can refuse a write to a band; [`Radio::set_tuning_mode`] selects the VFO.
//!
//! Tones, the DCS code and the repeater shift have no command of their own.
//! [`Radio::get_frequency_full`] reads them, and
//! [`crate::memory::channel_plan`] writes them to memory channels.

use crate::error::{Error, ProtocolError};
use crate::protocol::programming;
use crate::protocol::{Command, Response};
use crate::types::{
    Band, CatChannelRecord, CurrentMemorySelector, FilterMode, FilterWidthIndex, FineStep,
    FirmwareIdentity, Frequency, MemoryChannelAddress, OperatingMode, PowerLevel, RegularChannel,
    SMeterReading, SquelchLevel, TuningMode,
};
use kenwood_transport::Transport;

use super::Radio;

impl<T: Transport> Radio<T> {
    /// Returns the frequency of a band (`FQ`).
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use kenwood_thd75::types::Band;
    /// use kenwood_thd75::Radio;
    /// use kenwood_transport::MockTransport;
    ///
    /// let mut mock = MockTransport::new();
    /// mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
    ///
    /// let mut radio = Radio::new(mock);
    /// let frequency = radio.get_frequency(Band::A).await?;
    /// assert_eq!(frequency.as_hz(), 145_000_000);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_frequency(&mut self, band: Band) -> Result<Frequency, Error> {
        tracing::debug!(?band, "reading frequency data");
        let response = self.execute(Command::GetFrequency { band }).await?;
        match response {
            Response::Frequency { frequency, .. } => Ok(frequency),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "Frequency".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the frequency of a band with its step, mode, tones, shift and D-STAR
    /// fields (`FO`).
    ///
    /// [`CatChannelRecord::ur_call`] is the destination of a D-STAR call, such as
    /// `CQCQCQ` for everybody. No method of [`Radio`] sets it.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_frequency_full(&mut self, band: Band) -> Result<CatChannelRecord, Error> {
        tracing::debug!(?band, "reading full frequency data");
        let response = self.execute(Command::GetFrequencyFull { band }).await?;
        match response {
            Response::FrequencyFull { channel, .. } => Ok(channel),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "FrequencyFull".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the mode of a band (`MD`).
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use kenwood_thd75::types::{Band, OperatingMode};
    /// use kenwood_thd75::Radio;
    /// use kenwood_transport::MockTransport;
    ///
    /// let mut mock = MockTransport::new();
    /// mock.expect(b"MD 0\r", b"MD 0,0\r");
    ///
    /// let mut radio = Radio::new(mock);
    /// let mode = radio.get_operating_mode(Band::A).await?;
    /// assert_eq!(mode, OperatingMode::Fm);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_operating_mode(&mut self, band: Band) -> Result<OperatingMode, Error> {
        tracing::debug!(?band, "reading operating mode");
        let response = self.execute(Command::GetOperatingMode { band }).await?;
        match response {
            Response::OperatingMode { mode, .. } => Ok(mode),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "OperatingMode".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Sets the mode of a band (`MD`).
    ///
    /// The radio refuses a mode that the band does not have in its present state.
    /// DR, for example, is selected in the digital menu of the radio. After a
    /// refusal this method reads the mode, and succeeds if the band has it already.
    ///
    /// This also changes settings that the radio keeps, even if the band has the
    /// mode already. On a TH-D75A with firmware `1.03.AZM` over USB, Band B stored
    /// the number of the mode at these places of the memory:
    ///
    /// | Frequency | Byte | Seen |
    /// | --- | --- | --- |
    /// | 145.240 MHz | `0x731` | FM 0, DV 1 |
    /// | 223.020 MHz | `0x739` | FM 0, DV 1 |
    /// | 446.000 MHz | `0x749` | FM 0, DV 1, USB 4 |
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). Returns
    /// [`Error::OperatingModeWriteUnconfirmed`] if the radio refuses the mode and
    /// does not return its present one either.
    pub async fn set_operating_mode(
        &mut self,
        band: Band,
        mode: OperatingMode,
    ) -> Result<(), Error> {
        tracing::debug!(?band, ?mode, "setting operating mode");
        let response = match self.execute(Command::SetOperatingMode { band, mode }).await {
            Ok(response) => response,
            Err(
                error @ (Error::CommandRejected { .. } | Error::NotAvailableInCurrentMode { .. }),
            ) => {
                return match self.get_operating_mode(band).await {
                    Ok(readback) if readback == mode => Ok(()),
                    Ok(_) => Err(error),
                    Err(readback_error) => Err(Error::OperatingModeWriteUnconfirmed {
                        band,
                        requested: mode,
                        rejection: Box::new(error),
                        readback: Box::new(readback_error),
                    }),
                };
            }
            Err(error) => return Err(error),
        };
        match response {
            Response::OperatingMode { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "OperatingMode".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the transmit power of a band (`PC`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_power_level(&mut self, band: Band) -> Result<PowerLevel, Error> {
        tracing::debug!(?band, "reading power level");
        let response = self.execute(Command::GetPowerLevel { band }).await?;
        match response {
            Response::PowerLevel { level, .. } => Ok(level),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "PowerLevel".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Sets the transmit power of a band (`PC`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_power_level(&mut self, band: Band, level: PowerLevel) -> Result<(), Error> {
        tracing::debug!(?band, ?level, "setting power level");
        let response = self.execute(Command::SetPowerLevel { band, level }).await?;
        match response {
            Response::PowerLevel { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "PowerLevel".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the squelch level of a band (`SQ`).
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use kenwood_thd75::types::{Band, SquelchLevel};
    /// use kenwood_thd75::Radio;
    /// use kenwood_transport::MockTransport;
    ///
    /// let mut mock = MockTransport::new();
    /// mock.expect(b"SQ 0\r", b"SQ 0,05\r");
    ///
    /// let mut radio = Radio::new(mock);
    /// let level = radio.get_squelch(Band::A).await?;
    /// assert_eq!(level, SquelchLevel::new(5)?);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_squelch(&mut self, band: Band) -> Result<SquelchLevel, Error> {
        tracing::debug!(?band, "reading squelch level");
        let response = self.execute(Command::GetSquelch { band }).await?;
        match response {
            Response::Squelch { level, .. } => Ok(level),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "Squelch".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Sets the squelch level of a band (`SQ`), from 0 (open) to 6.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use kenwood_thd75::types::{Band, SquelchLevel};
    /// use kenwood_thd75::Radio;
    /// use kenwood_transport::MockTransport;
    ///
    /// let mut mock = MockTransport::new();
    /// mock.expect(b"SQ 0,4\r", b"SQ 0,4\r");
    ///
    /// let mut radio = Radio::new(mock);
    /// radio.set_squelch(Band::A, SquelchLevel::new(4)?).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_squelch(&mut self, band: Band, level: SquelchLevel) -> Result<(), Error> {
        tracing::debug!(?band, ?level, "setting squelch level");
        let response = self.execute(Command::SetSquelch { band, level }).await?;
        match response {
            Response::Squelch { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "Squelch".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the signal strength of a band at this moment (`SM`).
    ///
    /// Do not call this again and again: on Band B the radio then reports signals
    /// that are not there. [`monitor`](Self::monitor) reads the meter once when the
    /// squelch opens.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_smeter(&mut self, band: Band) -> Result<SMeterReading, Error> {
        tracing::debug!(?band, "reading S-meter");
        let response = self.execute(Command::GetSmeter { band }).await?;
        match response {
            Response::Smeter { level, .. } => Ok(level),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "Smeter".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns whether the squelch of a band is open (`BY`).
    ///
    /// Do not call this again and again: on Band B the radio then reports signals
    /// that are not there. [`monitor`](Self::monitor) waits for the radio to report
    /// a change.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_busy(&mut self, band: Band) -> Result<bool, Error> {
        tracing::debug!(?band, "reading busy state");
        let response = self.execute(Command::GetBusy { band }).await?;
        match response {
            Response::Busy { busy, .. } => Ok(busy),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "Busy".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Makes the radio transmit on its active band (`TX`).
    ///
    /// **The radio transmits until [`receive`](Self::receive) is called**, or until
    /// its time-out timer (Menu 111) stops it. It does not stop when your program
    /// ends or the connection is lost. You need a license for the frequency.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). After
    /// any of them but a refusal the radio may transmit nevertheless.
    pub async fn transmit(&mut self) -> Result<(), Error> {
        tracing::info!("keying transmitter on the current operating context");
        let response = self.execute(Command::Transmit).await?;
        match response {
            Response::TransmitAck => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "Transmit".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Ends a transmission that [`transmit`](Self::transmit) started (`RX`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). The
    /// radio may then still transmit.
    pub async fn receive(&mut self) -> Result<(), Error> {
        tracing::info!("returning the current operating context to receive");
        let response = self.execute(Command::Receive).await?;
        match response {
            Response::ReceiveAck => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "Receive".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the firmware version (`FV`).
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
    /// mock.expect(b"FV\r", b"FV 1.03.000\r");
    ///
    /// let mut radio = Radio::new(mock);
    /// assert_eq!(radio.get_firmware_version().await?.as_str(), "1.03.000");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_firmware_version(&mut self) -> Result<FirmwareIdentity, Error> {
        tracing::debug!("reading firmware version");
        let response = self.execute(Command::GetFirmwareVersion).await?;
        match response {
            Response::FirmwareVersion { version } => Ok(version),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "FirmwareVersion".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns whether the radio is switched on (`PS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_power_status(&mut self) -> Result<bool, Error> {
        tracing::debug!("reading power status");
        let response = self.execute(Command::GetPowerStatus).await?;
        match response {
            Response::PowerStatus { on } => Ok(on),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "PowerStatus".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the active band (`BC`).
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use kenwood_thd75::types::Band;
    /// use kenwood_thd75::Radio;
    /// use kenwood_transport::MockTransport;
    ///
    /// let mut mock = MockTransport::new();
    /// mock.expect(b"BC\r", b"BC 1\r");
    ///
    /// let mut radio = Radio::new(mock);
    /// assert_eq!(radio.get_band().await?, Band::B);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_band(&mut self) -> Result<Band, Error> {
        tracing::debug!("reading active band");
        let response = self.execute(Command::GetBand).await?;
        match response {
            Response::Band { band } => Ok(band),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "BandResponse".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Makes a band the active one (`BC`), as the key `[A/B]` does.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use kenwood_thd75::types::Band;
    /// use kenwood_thd75::Radio;
    /// use kenwood_transport::MockTransport;
    ///
    /// let mut mock = MockTransport::new();
    /// mock.expect(b"BC 1\r", b"BC 1\r");
    ///
    /// let mut radio = Radio::new(mock);
    /// radio.set_band(Band::B).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_band(&mut self, band: Band) -> Result<(), Error> {
        tracing::info!(?band, "setting active band");
        let response = self.execute(Command::SetBand { band }).await?;
        match response {
            Response::Band { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "BandResponse".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns whether a band shows its VFO, a memory channel, the call channel or
    /// a D-STAR repeater (`VM`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_tuning_mode(&mut self, band: Band) -> Result<TuningMode, Error> {
        tracing::debug!(?band, "reading tuning mode");
        let response = self.execute(Command::GetTuningMode { band }).await?;
        match response {
            Response::TuningMode { mode, .. } => Ok(mode),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "TuningMode".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Switches a band to its VFO, a memory channel, the call channel or a D-STAR
    /// repeater (`VM`). This changes what the band receives.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_tuning_mode(&mut self, band: Band, mode: TuningMode) -> Result<(), Error> {
        tracing::info!(?band, ?mode, "setting tuning mode");
        let response = self.execute(Command::SetTuningMode { band, mode }).await?;
        match response {
            Response::TuningMode { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "TuningMode".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the memory channel that a band shows (`MR`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). If the
    /// band does not show a memory channel, this is
    /// [`Error::NotAvailableInCurrentMode`].
    pub async fn get_current_channel(
        &mut self,
        band: Band,
    ) -> Result<CurrentMemorySelector, Error> {
        tracing::debug!(?band, "reading current memory selector");
        let response = self.execute(Command::GetCurrentChannel { band }).await?;
        match response {
            Response::CurrentChannel { selector } => Ok(selector),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "CurrentChannel".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Switches a band to a regular memory channel, 0 to 999 (`MR`).
    ///
    /// The band must be in memory mode. [`tune_channel`](Self::tune_channel) sees
    /// to that and refuses an empty channel.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn recall_channel(
        &mut self,
        band: Band,
        channel: RegularChannel,
    ) -> Result<(), Error> {
        self.recall_memory(band, channel.into()).await
    }

    /// Switches a band to a memory channel of any kind (`MR`), such as an edge of a
    /// program scan.
    ///
    /// The band must be in memory mode. The radio has no command that selects the
    /// priority channel.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn recall_memory(
        &mut self,
        band: Band,
        selector: MemoryChannelAddress,
    ) -> Result<(), Error> {
        tracing::info!(?band, %selector, "recalling memory selector");
        let response = self
            .execute(Command::RecallMemoryChannel { band, selector })
            .await?;
        match response {
            Response::MemoryRecallAck {
                band: response_band,
                selector: response_selector,
            } if response_band == band && response_selector == selector => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: format!("MemoryRecallAck {{ band: {band:?}, selector: {selector} }}"),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Moves the active band one step up (`UP`) and returns its new frequency.
    ///
    /// In VFO mode this is one tuning step. In the other modes it goes to another
    /// channel or repeater.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). The
    /// band may have moved nevertheless.
    pub async fn frequency_up(&mut self) -> Result<Frequency, Error> {
        let band = self.get_band().await?;
        tracing::info!(?band, "stepping current operating context up");
        let response = self.execute(Command::FrequencyUp).await?;
        match response {
            Response::FrequencyUpAck => {}
            other => {
                return Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                    expected: "FrequencyUpAck".into(),
                    actual: format!("{other:?}").into_bytes(),
                }));
            }
        }
        self.get_frequency(band).await
    }

    /// Moves the active band one step up (`UP`) without reading the new frequency.
    ///
    /// Steps that follow each other within 5 ms can be lost: the radio carries out
    /// only one of them.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn frequency_up_blind(&mut self) -> Result<(), Error> {
        tracing::info!("stepping current operating context up without read-back");
        let response = self.execute(Command::FrequencyUp).await?;
        match response {
            Response::FrequencyUpAck => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "FrequencyUpAck".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Moves the active band one step down (`DW`) and returns its new frequency.
    ///
    /// In VFO mode this is one tuning step. In the other modes it goes to another
    /// channel or repeater.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). The
    /// band may have moved nevertheless.
    pub async fn frequency_down(&mut self) -> Result<Frequency, Error> {
        let band = self.get_band().await?;
        tracing::info!(?band, "stepping current operating context down");
        let response = self.execute(Command::FrequencyDown).await?;
        match response {
            Response::FrequencyDownAck => {}
            other => {
                return Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                    expected: "FrequencyDownAck".into(),
                    actual: format!("{other:?}").into_bytes(),
                }));
            }
        }
        self.get_frequency(band).await
    }

    /// Moves the active band one step down (`DW`) without reading the new
    /// frequency.
    ///
    /// Steps that follow each other within 5 ms can be lost: the radio carries out
    /// only one of them.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn frequency_down_blind(&mut self) -> Result<(), Error> {
        tracing::info!("stepping current operating context down without read-back");
        let response = self.execute(Command::FrequencyDown).await?;
        match response {
            Response::FrequencyDownAck => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "FrequencyDownAck".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns whether the FM broadcast radio is on (`FR`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_fm_radio(&mut self) -> Result<bool, Error> {
        tracing::debug!("reading FM radio state");
        let response = self.execute(Command::GetFmRadio).await?;
        match response {
            Response::FmRadio { enabled } => Ok(enabled),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "FmRadio".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Switches the FM broadcast radio on or off (Menu 700).
    ///
    /// Writes the setting in [programming
    /// mode](super::programming#programming-mode), because the radio refuses it as
    /// a CAT command: the radio restarts its USB connection, and CAT works again
    /// when this returns.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a session](super::programming#errors-of-a-session).
    pub async fn set_fm_radio_via_mcp(&mut self, enabled: bool) -> Result<(), Error> {
        use super::mcp_offsets;

        tracing::info!(
            enabled,
            offset = mcp_offsets::FM_RADIO_MODE,
            "setting FM Radio mode via MCP"
        );
        self.modify_memory_page(
            programming::WritableMcpPage::new(mcp_offsets::page(mcp_offsets::FM_RADIO_MODE))?,
            |data| {
                data[const { mcp_offsets::byte_index(mcp_offsets::FM_RADIO_MODE) }] =
                    u8::from(enabled);
            },
        )
        .await
    }

    /// Returns the step of fine tuning (`FS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_fine_step(&mut self) -> Result<FineStep, Error> {
        tracing::debug!("reading fine step");
        let response = self.execute(Command::GetFineStep).await?;
        match response {
            Response::FineStep { step } => Ok(step),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "FineStep".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns whether fine tuning is on (`FT`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_fine_tune(&mut self) -> Result<bool, Error> {
        tracing::debug!("reading Fine Tune state");
        let response = self.execute(Command::GetFineTune).await?;
        match response {
            Response::FineTune { enabled } => Ok(enabled),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "FineTune".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Switches fine tuning on or off (`FT`), with the steps of [`FineStep`].
    ///
    /// It works on Band B only, in LSB, USB, CW and AM.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_fine_tune(&mut self, enabled: bool) -> Result<(), Error> {
        tracing::debug!(enabled, "setting Fine Tune state");
        let response = self.execute(Command::SetFineTune { enabled }).await?;
        match response {
            Response::FineTune { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "FineTune".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the width of the receive filter for SSB, CW or AM (`SH`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_filter_width(&mut self, mode: FilterMode) -> Result<FilterWidthIndex, Error> {
        tracing::debug!(?mode, "reading filter width");
        let response = self.execute(Command::GetFilterWidth { mode }).await?;
        match response {
            Response::FilterWidth { width } => Ok(width),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "FilterWidth".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Sets the width of the receive filter for the mode in `width`: SSB, CW or AM
    /// (`SH`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_filter_width(&mut self, width: FilterWidthIndex) -> Result<(), Error> {
        tracing::info!(mode = ?width.mode(), ?width, "setting filter width");
        let response = self.execute(Command::SetFilterWidth { width }).await?;
        match response {
            Response::FilterWidth { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "FilterWidth".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }
}
