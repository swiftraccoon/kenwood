//! APRS settings of the radio itself, and its beacon.
//!
//! These are the settings for the APRS mode that runs on the radio. To send and
//! receive APRS with the computer, use [`kiss`](super::kiss).

use crate::error::{Error, ProtocolError};
use crate::protocol::{Command, Response};
use crate::types::{AprsCallsign, BeaconMode, MyPositionSelection, PacketDataRate};
use kenwood_transport::Transport;

use super::Radio;

impl<T: Transport> Radio<T> {
    /// Sends one APRS beacon (`BE`).
    ///
    /// **The radio transmits at once.** It sends its own callsign and position, on
    /// the frequency of its data band. You need a license for that.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command). If the
    /// TNC is not ready, this is [`Error::NotAvailableInCurrentMode`].
    pub async fn transmit_aprs_beacon(&mut self) -> Result<(), Error> {
        tracing::info!("requesting an immediate APRS beacon transmission");
        let response = self.execute(Command::TransmitAprsBeacon).await?;
        match response {
            Response::AprsBeaconTransmitAck => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "AprsBeaconTransmitAck".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the callsign that the radio sends in APRS packets (`CS`), or `None`
    /// if it has none.
    ///
    /// The callsign for D-STAR is another setting, see
    /// [`get_dstar_callsign`](Self::get_dstar_callsign).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_aprs_callsign(&mut self) -> Result<Option<AprsCallsign>, Error> {
        tracing::debug!("reading APRS My Callsign");
        let response = self.execute(Command::GetAprsCallsign).await?;
        match response {
            Response::AprsCallsign { callsign } => Ok(callsign),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "AprsCallsign".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Sets the callsign that the radio sends in APRS packets (`CS`).
    ///
    /// Whether the radio keeps it when it is switched off is unverified.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_aprs_callsign(&mut self, callsign: AprsCallsign) -> Result<(), Error> {
        tracing::info!(callsign = %callsign, "setting APRS My Callsign");
        let response = self.execute(Command::SetAprsCallsign { callsign }).await?;
        match response {
            Response::AprsCallsign { callsign: Some(_) } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "AprsCallsign".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns the speed of packet radio (`AS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_packet_data_rate(&mut self) -> Result<PacketDataRate, Error> {
        tracing::debug!("reading packet data rate");
        let response = self.execute(Command::GetPacketDataRate).await?;
        match response {
            Response::PacketDataRate { data_rate } => Ok(data_rate),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "PacketDataRate".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns when the radio sends beacons (`PT`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_beacon_mode(&mut self) -> Result<BeaconMode, Error> {
        tracing::debug!("reading beacon mode");
        let response = self.execute(Command::GetBeaconMode).await?;
        match response {
            Response::BeaconMode { mode } => Ok(mode),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "BeaconMode".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Returns which position the radio sends (`MS`): that of the GPS receiver or a
    /// saved one.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn get_my_position_selection(&mut self) -> Result<MyPositionSelection, Error> {
        tracing::debug!("reading My Position selection");
        let response = self.execute(Command::GetMyPositionSelection).await?;
        match response {
            Response::MyPositionSelection { selection } => Ok(selection),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "MyPositionSelection".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Sets the speed of packet radio (`AS`).
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_packet_data_rate(&mut self, data_rate: PacketDataRate) -> Result<(), Error> {
        tracing::info!(?data_rate, "setting packet data rate");
        let response = self
            .execute(Command::SetPacketDataRate { data_rate })
            .await?;
        match response {
            Response::PacketDataRate { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "PacketDataRate".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Sets when the radio sends beacons (`PT`).
    ///
    /// With any mode but [`BeaconMode::Manual`], **the radio can transmit by
    /// itself** while its APRS mode is on.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_beacon_mode(&mut self, mode: BeaconMode) -> Result<(), Error> {
        tracing::info!(?mode, "setting beacon mode");
        let response = self.execute(Command::SetBeaconMode { mode }).await?;
        match response {
            Response::BeaconMode { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "BeaconMode".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Selects the position that the radio sends (`MS`): that of the GPS receiver
    /// or a saved one.
    ///
    /// # Errors
    ///
    /// Returns the [errors of a CAT command](Self#errors-of-a-cat-command).
    pub async fn set_my_position_selection(
        &mut self,
        selection: MyPositionSelection,
    ) -> Result<(), Error> {
        tracing::info!(?selection, "setting My Position selection");
        let response = self
            .execute(Command::SetMyPositionSelection { selection })
            .await?;
        match response {
            Response::MyPositionSelection { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "MyPositionSelection".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }
}
