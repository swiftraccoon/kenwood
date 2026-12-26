//! Transmitting, the TNC, VOX, and switching the radio off.

use std::time::Duration;

use crate::error::{CommandName, Error, ProtocolError};
use crate::protocol::cat::{Command, Response};
use crate::types::{Band, SelectableTncMode, SelectableVoxMode, TncMode, TncState, VoxMode};
use kenwood_transport::Transport;

use super::{Radio, unexpected};

/// How long [`Radio::set_vox`] waits before it returns.
///
/// On firmware 1.02 the radio refuses a second change of VOX (`N`) that comes
/// at once. One that came 89 ms later was taken.
pub const VOX_SETTLE: Duration = Duration::from_millis(100);

impl<T: Transport> Radio<T> {
    /// Begin to transmit (`TX`), on the PTT band with its frequency, mode and
    /// power.
    ///
    /// [`Self::get_band_control`] says which band that is. The radio transmits
    /// until [`Self::receive`], until its time-out timer ends the transmission, or
    /// until it is switched off. It does not stop when this `Radio` is dropped or
    /// the connection ends. Use [`Self::transmit_for`] or [`Self::transmit_until`],
    /// which also end it.
    ///
    /// The person who runs the program is responsible for every transmission and
    /// needs the license for it.
    ///
    /// # Errors
    ///
    /// After [`ProtocolError::NotAvailable`] or [`ProtocolError::Rejected`] the
    /// radio does not transmit. After an [`Error::Timeout`] or a reply that cannot
    /// be read, it may. Call [`Self::receive`] then, the one command that is still
    /// sent. See also the [errors of every command](Self#errors).
    pub async fn transmit(&mut self) -> Result<(), Error> {
        self.require_write_target().await?;
        self.key().await
    }

    /// End the transmission (`RX`).
    ///
    /// It is sent to every radio, also when it is not transmitting and after a
    /// command that failed. When the radio answers, the connection takes commands
    /// again.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors). In programming mode, and
    /// after it, nothing is sent.
    pub async fn receive(&mut self) -> Result<(), Error> {
        match self.release_command().await? {
            Response::ReceiveAck => Ok(()),
            Response::Rejected => Err(ProtocolError::Rejected {
                command: CommandName::Rx,
            }
            .into()),
            Response::NotAvailable => Err(ProtocolError::NotAvailable {
                command: CommandName::Rx,
            }
            .into()),
            other => Err(unexpected(CommandName::Rx, &other)),
        }
    }

    /// Transmit until `stop` is ready.
    ///
    /// `stop` can be any future, such as a time limit or a key that is pressed. It
    /// is first asked after the radio has begun to transmit, and not at all when
    /// the radio refuses to.
    ///
    /// If it is not certain whether the radio has begun, this ends the transmission
    /// at once and returns the error. Await this to its end: when its future is
    /// dropped, the radio goes on transmitting until [`Self::receive`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::ReleaseUnconfirmed`] when the radio does not confirm the
    /// end. This is the only error after which it may still transmit. The others
    /// are those of [`Self::transmit`].
    pub async fn transmit_until(
        &mut self,
        stop: impl Future<Output = ()> + Send,
    ) -> Result<(), Error> {
        self.require_write_target().await?;
        match self.key().await {
            Ok(()) => {}
            Err(error) if refused(&error) => return Err(error),
            Err(error) => return self.release(Some(error)).await,
        }
        stop.await;
        self.release(None).await
    }

    /// Transmit for `duration`.
    ///
    /// ```rust,no_run
    /// use std::time::Duration;
    ///
    /// use kenwood_tmd750::types::{Frequency, PowerLevel};
    /// use kenwood_tmd750::{Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn short_test<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let band = radio.get_band_control().await?.ptt;
    ///     radio.set_power_level(band, PowerLevel::Low).await?;
    ///     radio.set_frequency(band, Frequency::from_mhz_str("223.440")?).await?;
    ///     radio.transmit_for(Duration::from_millis(250)).await
    /// }
    /// ```
    ///
    /// This is [`Self::transmit_until`] with a time.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::transmit_until`].
    pub async fn transmit_for(&mut self, duration: Duration) -> Result<(), Error> {
        self.transmit_until(tokio::time::sleep(duration)).await
    }

    /// Transmit one APRS beacon (`BE`).
    ///
    /// It has the callsign of [`Self::set_aprs_callsign`] and the position that
    /// [`Self::set_my_position_selection`] selects, and goes out on the data band
    /// of the TNC.
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) unless the TNC is in
    /// APRS mode ([`Self::set_tnc_mode`]).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn send_aprs_beacon(&mut self) -> Result<(), Error> {
        self.require_write_target().await?;
        self.query(Command::SendAprsBeacon, |response| {
            matches!(response, Response::AprsBeaconAck).then_some(())
        })
        .await
    }

    /// Turn the TNC off, or turn on APRS mode on `data_band` (`TN`).
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) while that band is in
    /// DV or AM mode, and while it transmits.
    ///
    /// In APRS mode, the radio receives and transmits packets itself. With the
    /// beacon methods Auto and `SmartBeaconing` it also transmits beacons by
    /// itself. Call [`Self::set_beacon_method`] with
    /// [`BeaconMethod::Manual`](crate::types::BeaconMethod::Manual) before, if it
    /// is to transmit only on [`Self::send_aprs_beacon`].
    ///
    /// [`Self::enter_kiss`] turns on KISS mode, in which a program has the packets.
    /// While another port of the radio is used for that, this ends it.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_tnc_mode(
        &mut self,
        mode: SelectableTncMode,
        data_band: Band,
    ) -> Result<(), Error> {
        self.apply(
            Command::SetTncMode { mode, data_band },
            Command::GetTncMode,
            TncState {
                mode: TncMode::from(mode),
                data_band,
            },
            tnc_reply,
        )
        .await
    }

    /// Turn VOX off, or on for a microphone or for data (Menu 150, `VX`).
    ///
    /// While it is on, sound that is louder than the gain ([`Self::set_vox_gain`])
    /// makes the radio transmit. [`SelectableVoxMode`] says from which inputs. This
    /// returns after [`VOX_SETTLE`].
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_vox(&mut self, mode: SelectableVoxMode) -> Result<(), Error> {
        self.apply(
            Command::SetVox { mode },
            Command::GetVox,
            VoxMode::from(mode),
            |response| match response {
                Response::Vox(mode) => Some(*mode),
                _ => None,
            },
        )
        .await?;
        tokio::time::sleep(VOX_SETTLE).await;
        Ok(())
    }

    /// Switch the radio off (`PS 0`).
    ///
    /// Firmware 1.02 does not take this command, so this returns
    /// [`ProtocolError::Rejected`].
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn power_off(&mut self) -> Result<(), Error> {
        self.require_write_target().await?;
        self.query(Command::PowerOff, |response| {
            matches!(response, Response::PowerStatus { on: false }).then_some(())
        })
        .await
    }

    /// Send `TX` without checking the radio first.
    async fn key(&mut self) -> Result<(), Error> {
        self.query(Command::Transmit, |response| {
            matches!(response, Response::TransmitAck { .. }).then_some(())
        })
        .await
    }

    /// Send `RX` after a `TX`. `transmit` is what went wrong with that.
    async fn release(&mut self, transmit: Option<Error>) -> Result<(), Error> {
        match (self.receive().await, transmit) {
            (Ok(()), None) => Ok(()),
            (Ok(()), Some(transmit)) => Err(transmit),
            (Err(release), transmit) => Err(Error::ReleaseUnconfirmed {
                transmit: transmit.map(Box::new),
                release: Box::new(release),
            }),
        }
    }
}

/// Whether `TX` was not sent or the radio refused it, so that it does not
/// transmit.
const fn refused(error: &Error) -> bool {
    matches!(
        error,
        Error::Mcp(_)
            | Error::Protocol(ProtocolError::Rejected { .. } | ProtocolError::NotAvailable { .. })
    )
}

/// What a reply to `TN` says.
pub(super) const fn tnc_reply(response: &Response) -> Option<TncState> {
    match response {
        Response::TncMode { mode, data_band } => Some(TncState {
            mode: *mode,
            data_band: *data_band,
        }),
        _ => None,
    }
}
