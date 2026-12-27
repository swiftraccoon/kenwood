//! Transmitting, the TNC and VOX.

use std::time::Duration;

use crate::error::{Error, ProtocolError};
use crate::protocol::cat::{Command, Response};
use crate::types::{
    Band, BandDisplay, BeaconMethod, SelectableTncMode, SelectableVoxMode, TncMode, TncState,
    VoxMode,
};
use kenwood_transport::Transport;

use super::{Radio, value_in};

/// How long [`Radio::set_vox`] waits before it returns.
///
/// On firmware 1.02 the radio refuses a second change of VOX (`N`) that comes
/// at once. One that came 89 ms later was taken.
pub const VOX_SETTLE: Duration = Duration::from_millis(100);

impl<T: Transport> Radio<T> {
    /// Begin to transmit on `band` (`TX`), with its frequency, mode and power.
    ///
    /// The radio transmits until [`Self::receive`], until its time-out timer ends
    /// the transmission ([`Setting::TimeOutTimer`], Menu 111), or until it is
    /// switched off. It does not stop when this `Radio` is dropped or the
    /// connection ends. Use [`Self::transmit_for`] or [`Self::transmit_until`],
    /// which also end it.
    ///
    /// The person who runs the program is responsible for every transmission and
    /// needs the license for it.
    ///
    /// # When the radio transmits
    ///
    /// - `band` has to be the PTT band. [`Self::set_band_control`] sets that.
    /// - The display has to show it, because the radio switches a hidden band off.
    /// - The frequency on which it would transmit has to be in 144 to 148, 222 to
    ///   225 or 430 to 450 MHz. With a shift, that is not the one on which it
    ///   receives. These are the ranges of a radio of type K.
    /// - The band has to be in FM, NFM, DV or DR. DV and DR need a callsign MY
    ///   ([`Self::set_dstar_callsign`]).
    /// - TX Inhibit has to be off ([`Setting::TxInhibit`], Menu 110).
    /// - The radio must not scan or transmit already.
    /// - Nobody may tune the radio at that moment. This
    ///   [waits](Self#while-others-use-the-radio) until the control band has kept
    ///   its frequency for 80 ms.
    ///
    /// # Errors
    ///
    /// - [`Error::NotPttBand`] and [`Error::PttBandHidden`] for the first two
    ///   rules. No `TX` was sent.
    /// - [`ProtocolError::NotAvailable`] for the next four.
    /// - [`Error::ReleaseUnconfirmed`]: the radio may transmit. After every error
    ///   of `TX` an `RX` is sent, and the radio did not answer that either. Call
    ///   [`Self::receive`] again.
    ///
    /// After every other one of the [errors of a command](Self#errors) the radio
    /// does not transmit.
    ///
    /// [`Setting::TimeOutTimer`]: crate::Setting::TimeOutTimer
    /// [`Setting::TxInhibit`]: crate::Setting::TxInhibit
    pub async fn transmit(&mut self, band: Band) -> Result<(), Error> {
        self.key(band).await?;
        // Now it is for the caller to end it.
        self.release_owed = false;
        Ok(())
    }

    /// End the transmission (`RX`).
    ///
    /// This is sent to every radio, also when it does not transmit, and after a
    /// command that was not answered. If a program was stopped while the radio
    /// transmitted, connect and call this. The radio may take
    /// [`RELEASE_TIMEOUT`](super::RELEASE_TIMEOUT) to answer.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors). In programming mode, and
    /// after it, nothing is sent.
    pub async fn receive(&mut self) -> Result<(), Error> {
        let command = Command::Receive;
        let response = self.release_command().await?;
        value_in(&response, command.name(), |response| {
            matches!(response, Response::ReceiveAck).then_some(())
        })?;
        self.release_owed = false;
        Ok(())
    }

    /// Transmit on `band` until `stop` is ready.
    ///
    /// `stop` can be any future, such as a time limit or a key that is pressed. It
    /// is first asked after the radio has begun to transmit, and not at all when
    /// the radio refuses to. A `tokio::time::sleep` counts from the moment it is
    /// made, so make it in an `async` block, or use [`Self::transmit_for`]. This
    /// transmits until a line is entered, and for 30 seconds at most:
    ///
    /// ```no_run
    /// use std::time::Duration;
    ///
    /// use kenwood_tmd750::{Band, Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn talk<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let entered = tokio::task::spawn_blocking(|| std::io::stdin().lines().next());
    ///     let stop = async {
    ///         let _entered_or_late = tokio::time::timeout(Duration::from_secs(30), entered).await;
    ///     };
    ///     radio.transmit_until(Band::A, stop).await
    /// }
    /// ```
    ///
    /// Await this to its end. When its future is dropped, the radio goes on
    /// transmitting, until the next call of a method of this `Radio` ends that
    /// first or the time-out timer does ([`Setting::TimeOutTimer`], Menu 111).
    ///
    /// # Errors
    ///
    /// Returns [`Error::ReleaseUnconfirmed`] when the radio does not confirm the
    /// end. This is the only error after which it may still transmit. The others
    /// are those of [`Self::transmit`], which also says when the radio refuses.
    ///
    /// [`Setting::TimeOutTimer`]: crate::Setting::TimeOutTimer
    pub async fn transmit_until(
        &mut self,
        band: Band,
        stop: impl Future<Output = ()> + Send,
    ) -> Result<(), Error> {
        self.key(band).await?;
        stop.await;
        self.release(None).await
    }

    /// Transmit on `band` for `duration`.
    ///
    /// This transmits on band A for two seconds with low power, if nobody else does
    /// there:
    ///
    /// ```no_run
    /// use std::time::Duration;
    ///
    /// use kenwood_tmd750::types::{BandControl, Frequency, PowerLevel};
    /// use kenwood_tmd750::{Band, Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn short_test<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let band = Band::A;
    ///     radio.set_frequency(band, Frequency::from_mhz_str("223.440")?).await?;
    ///     radio.set_power_level(band, PowerLevel::Low).await?;
    ///     let roles = BandControl { control: band, ptt: band };
    ///     radio.set_band_control(roles).await?;
    ///     if !radio.get_busy(band).await? {
    ///         radio.transmit_for(band, Duration::from_secs(2)).await?;
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// This is [`Self::transmit_until`] with a time.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::transmit_until`].
    pub async fn transmit_for(&mut self, band: Band, duration: Duration) -> Result<(), Error> {
        // The time begins when this is first polled, which is after `TX`.
        let stop = async { tokio::time::sleep(duration).await };
        self.transmit_until(band, stop).await
    }

    /// Let the radio transmit one APRS beacon (`BE`).
    ///
    /// It has the callsign of [`Self::set_aprs_callsign`] and the position that
    /// [`Self::set_my_position_selection`] selects, and goes out on the data band
    /// of the TNC.
    ///
    /// The beacon method has to be Manual ([`Self::set_beacon_method`]). With
    /// every other one the same command turns the automatic beacons on or off,
    /// which [`Self::toggle_aprs_beacons`] does.
    ///
    /// `Ok` means that the radio has taken the command. It also takes it when it
    /// then transmits nothing: while its callsign is `NOCALL`, while the GPS
    /// receiver has no position and is selected, and while TX Inhibit
    /// ([`Setting::TxInhibit`], Menu 110) is on.
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) unless the TNC is in
    /// APRS mode ([`Self::set_tnc_mode`]), and while it transmits.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BeaconsNotManual`] when the method is another one, and the
    /// [errors of every command](Self#errors).
    ///
    /// [`Setting::TxInhibit`]: crate::Setting::TxInhibit
    pub async fn send_aprs_beacon(&mut self) -> Result<(), Error> {
        self.require_write_target().await?;
        match self.get_beacon_method().await? {
            BeaconMethod::Manual => self.press_beacon_key().await,
            method => Err(Error::BeaconsNotManual { method }),
        }
    }

    /// Turn the beacons that the radio sends by itself on, or off when they are on
    /// (`BE`, the BCON key).
    ///
    /// These are the beacons of the methods PTT, Auto and `SmartBeaconing`
    /// ([`Self::set_beacon_method`]). The radio sends them while the TNC is in
    /// APRS mode, and keeps the state while it is switched off.
    ///
    /// No command says whether they are on now. [`Setting::AprsBeaconTx`] does,
    /// and sets it to the one or the other.
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) unless the TNC is in
    /// APRS mode ([`Self::set_tnc_mode`]), and while it transmits.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BeaconsManual`] when the method is Manual, and the
    /// [errors of every command](Self#errors). After a
    /// [`Timeout`](Error::Timeout) the beacons can be on or off.
    ///
    /// [`Setting::AprsBeaconTx`]: crate::Setting::AprsBeaconTx
    pub async fn toggle_aprs_beacons(&mut self) -> Result<(), Error> {
        self.require_write_target().await?;
        match self.get_beacon_method().await? {
            BeaconMethod::Manual => Err(Error::BeaconsManual),
            BeaconMethod::Ptt | BeaconMethod::Auto | BeaconMethod::SmartBeaconing => {
                self.press_beacon_key().await
            }
        }
    }

    /// Send `BE`, which does what the BCON key does.
    ///
    /// Call this right after a reading. The radio carries out the command after a
    /// change of the volume twice, also when another program made the change.
    async fn press_beacon_key(&mut self) -> Result<(), Error> {
        self.query(Command::PressBeaconKey, |response| {
            matches!(response, Response::BeaconKeyAck).then_some(())
        })
        .await
    }

    /// Turn the TNC off, or turn on APRS mode on `data_band` (`TN`).
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) while that band is in
    /// DV, DR or AM or [hidden](Self::set_band_display), and while it transmits. To
    /// turn the TNC off, name a band that is shown and in FM or NFM.
    ///
    /// This does not tune the band, not even with Menu 507 on. Call
    /// [`Self::set_operating_mode`] and [`Self::set_frequency`] first. APRS mode
    /// begins when [nobody tunes the radio](Self#while-others-use-the-radio).
    ///
    /// # What the radio transmits by itself
    ///
    /// In APRS mode the radio receives and transmits packets by itself. It answers
    /// a message that has a number and is addressed to its callsign with an
    /// acknowledgement, whatever the beacon method. With the methods Auto and
    /// `SmartBeaconing` ([`Self::set_beacon_method`]) it also transmits beacons
    /// while these are on ([`Self::toggle_aprs_beacons`]); with Manual, only on
    /// [`Self::send_aprs_beacon`]. Turn on TX Inhibit ([`Setting::TxInhibit`],
    /// Menu 110) when it must not transmit at all.
    ///
    /// # KISS mode
    ///
    /// [`Self::enter_kiss`] turns on KISS mode, in which a program has the packets.
    /// While another port of the radio is used for that, this ends it.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    ///
    /// [`Setting::TxInhibit`]: crate::Setting::TxInhibit
    pub async fn set_tnc_mode(
        &mut self,
        mode: SelectableTncMode,
        data_band: Band,
    ) -> Result<(), Error> {
        let set = self.apply_tnc_mode(mode, data_band).await;
        if mode == SelectableTncMode::Off
            && matches!(
                set,
                Err(Error::Protocol(ProtocolError::ReadbackMismatch { .. }))
            )
        {
            // The APRS or KISS mode of a hidden band goes on at the band that gets
            // the TNC. It ends when the radio gets the command again.
            return self.apply_tnc_mode(mode, data_band).await;
        }
        set
    }

    async fn apply_tnc_mode(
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
    /// makes the radio transmit. [`SelectableVoxMode`] says from which inputs. The
    /// microphone can also pick up the loudspeaker, so the user manual asks for a
    /// headset. The Automatic Simplex Checker (ASC) is off while VOX is on.
    ///
    /// This returns after [`VOX_SETTLE`], because the radio refuses a second change
    /// that comes at once.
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

    /// Send `TX` if `band` is the PTT band and is shown. After an error, the radio
    /// does not transmit, unless it is [`Error::ReleaseUnconfirmed`].
    ///
    /// After `Ok`, the next method sends `RX` first if nothing else does.
    async fn key(&mut self, band: Band) -> Result<(), Error> {
        self.require_write_target().await?;
        self.ready_at_rest().await?;
        let roles = self.get_band_control().await?;
        let display = self.get_band_display().await?;
        if roles.ptt != band {
            return Err(Error::NotPttBand {
                band,
                ptt: roles.ptt,
            });
        }
        // The radio would answer nothing more until it is switched off.
        if display == BandDisplay::Single && roles.control != band {
            return Err(Error::PttBandHidden { ptt: band });
        }
        self.release_owed = true;
        match self.send_transmit().await {
            Ok(()) => Ok(()),
            Err(error) => self.release(Some(error)).await,
        }
    }

    async fn send_transmit(&mut self) -> Result<(), Error> {
        let command = Command::Transmit;
        let response = self.exchange(&command).await?;
        value_in(&response, command.name(), |response| {
            matches!(response, Response::TransmitAck { .. }).then_some(())
        })
    }

    /// Send `RX` after a `TX`. `transmit` is what went wrong with that.
    pub(super) async fn release(&mut self, transmit: Option<Error>) -> Result<(), Error> {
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
