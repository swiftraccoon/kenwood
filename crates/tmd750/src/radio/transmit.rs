//! Transmitting, the TNC and VOX.

use std::future::{pending, poll_fn};
use std::pin::{Pin, pin};
use std::task::Poll;
use std::time::Duration;

use crate::error::{CommandName, Error, ProtocolError};
use crate::protocol::cat::{Command, Response};
use crate::types::{
    Band, BandDisplay, BeaconMethod, DvGatewayMode, OperatingMode, SelectableTncMode,
    SelectableVoxMode, TncMode, TncState, VoxMode,
};
use kenwood_transport::Transport;
use tokio::time::Instant;

use super::exchange::Look;
use super::programming::TRANSMISSION_POLL_INTERVAL;
use super::{Radio, Transmission, value_in};

/// How long [`Radio::set_vox`] waits before it returns.
///
/// On firmware 1.02 the radio refuses a second change of VOX (`N`) that comes
/// at once. One that came 89 ms later was taken.
pub const VOX_SETTLE: Duration = Duration::from_millis(100);

/// How long the end of a transmission waits for the end of a packet that the
/// radio sends right afterwards, before it leaves the rest to the next method.
///
/// The longest packet takes some 2.4 seconds at 1200 bit/s, and the delay of
/// Menu 509 comes before that.
pub(super) const PACKET_LIMIT: Duration = Duration::from_secs(3);

/// How often the bands get their roles at most for one transmission, when the
/// radio sends a packet on the other band each time.
const ROUNDS: usize = 3;

/// How long after its answer to `TX` the radio gets a change that it refuses
/// while it transmits.
///
/// A packet that it got in KISS mode just before can end the transmission some
/// 40 ms after its beginning. The radio then takes changes until it sends the
/// packet. In the emulator, it always did so from 33 to 57 ms after that answer
/// with firmware 1.02, and to 149 ms with 1.03. A slow connection can miss
/// that.
pub(super) const STILL_TRANSMITS: Duration = Duration::from_millis(40);

/// How long nothing changes after the `RX` for a transmission that a packet can
/// have ended, which is each one until [`STILL_TRANSMITS`] is over.
///
/// The radio prepares the packet then. When its band was hidden again at that
/// moment, firmware 1.02 answered nothing more at that port, and 1.03 lost the
/// packet. After this time the packet was on the air, and the radio refused to
/// hide its band. This was tried in an emulator.
pub(super) const PACKET_BEGINNING: Duration = Duration::from_millis(150);

/// What ends a transmission, or keeps it from beginning, when it is ready.
type Stop<'stop> = Pin<&'stop mut (dyn Future<Output = ()> + Send)>;

impl<T: Transport> Radio<T> {
    /// Begin to transmit on `band` (`TX`), with its frequency, mode and power.
    ///
    /// `band` becomes the PTT band and stays that: the PTT key and VOX then
    /// transmit there, too.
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
    /// - The display has to show `band`, because the radio switches a hidden band
    ///   off.
    /// - It has to be [able to transmit](Band::transmits) on its
    ///   [transmit frequency](crate::types::CatChannelRecord::transmit_frequency).
    ///   With a shift or reverse, that is not the one on which it receives.
    /// - The band has to be in FM, NFM, DV or DR. DV and DR need a callsign MY
    ///   ([`Self::set_dstar_callsign`]), and [`Setting::DvDataMode`] has to be off.
    /// - TX Inhibit has to be off ([`Setting::TxInhibit`], Menu 110).
    /// - The radio must not be too hot. The user manual says that it can also
    ///   transmit with less power then.
    /// - The radio must not transmit already, scan on either band, or stay on a
    ///   busy priority channel ([`Setting::PriorityScan`], Menu 134). This ends a
    ///   scan, on whatever frequency it has reached.
    /// - Nobody may tune the radio or select a band at that moment. This waits
    ///   until the bands have stayed as they are for 80 ms, for one second at most.
    ///   It looks again after the `TX`, and ends the transmission when that has
    ///   gone out elsewhere.
    /// - In [KISS mode](super::kiss), no other program may send a packet at that
    ///   moment. The radio can refuse to transmit then, or begin to and end that at
    ///   once. This looks for that, too, but it can miss it on a slow connection.
    ///
    /// While the DV Gateway is on ([`Setting::DvGatewayMode`], Menu 650), a call on
    /// band A does not go over the air:
    ///
    /// - In Terminal Mode it goes to the modem, with the callsign of Menu 651.
    /// - In Direct Mode it goes to the network, and only the PTT key begins one.
    ///   After a `TX` without a connection to the network, the radio would answer
    ///   nothing more at any port until it is switched off.
    ///
    /// # The control band
    ///
    /// Band A is the control band while the radio transmits, because it can stop
    /// answering when it begins to transmit
    /// [while band B is](Self#while-others-use-the-radio). [`Self::receive`] puts
    /// this back, unless someone has selected another band by then. If the
    /// connection ends while the radio transmits, band A stays the control band. So
    /// end a connection with [`Self::close`], or call [`Self::finish`] first.
    ///
    /// If one band is shown, both are for a moment, and for band B until the end.
    /// APRS mode is off on the hidden one meanwhile. In [KISS mode](super::kiss)
    /// that one goes on with the packets, and both bands stay shown after this,
    /// because the radio can stop answering when a band is hidden
    /// [just before a packet](Self#as-a-transmission-begins).
    ///
    /// With the beacon method PTT ([`BeaconMethod::Ptt`]) and band A as the data
    /// band of the TNC, band B is the control band instead. Otherwise the radio can
    /// wait for its beacon after `RX`, and go on transmitting until its time-out
    /// timer ends that, also when APRS mode is off by then. Only a transmission on
    /// band A in APRS mode ends together with the beacon. So turn WX Alert and
    /// Priority Scan off if you use this method: the radio can stop answering
    /// otherwise. In APRS mode, `band` stays the control band when the beacon
    /// follows on the other one.
    ///
    /// A beacon stays due when another method is selected, and no command says so.
    /// A `Radio` knows of it only if it has seen the method PTT. So when someone
    /// else has changed the method, or your program on an earlier connection, make
    /// the radio start again before a program transmits: that drops the beacon.
    /// Switch it off and on, or begin programming mode and
    /// [end it](super::programming::McpSession::exit).
    ///
    /// # Errors
    ///
    /// - [`Error::BandHidden`] for the first rule, [`Error::BeingTuned`] for the
    ///   last one, and [`Error::DirectModeNeedsPtt`] for band A in Direct Mode. No
    ///   `TX` was sent.
    /// - [`Error::KissModeOn`]: `band` is shown alone and in KISS mode. No `TX` was
    ///   sent.
    /// - [`Error::TransmittedElsewhere`]: for a moment the radio has transmitted on
    ///   another band or frequency.
    /// - [`Error::TransmissionEnded`]: the radio has transmitted for a moment, and
    ///   sends a packet now.
    /// - [`ProtocolError::NotAvailable`] for the others, in Terminal Mode while
    ///   Menu 651 has no callsign, and in Direct and Terminal Mode while band B is
    ///   shown alone.
    /// - [`Error::ReleaseUnconfirmed`]: the radio may transmit. It did not confirm
    ///   the `RX` that follows an error. Call [`Self::receive`] again.
    ///
    /// After every other one of the [errors of a command](Self#errors) the radio
    /// does not transmit. This also ends a transmission that an earlier call has
    /// begun.
    ///
    /// [`Setting::DvDataMode`]: crate::Setting::DvDataMode
    /// [`Setting::DvGatewayMode`]: crate::Setting::DvGatewayMode
    /// [`Setting::PriorityScan`]: crate::Setting::PriorityScan
    /// [`Setting::TimeOutTimer`]: crate::Setting::TimeOutTimer
    /// [`Setting::TxInhibit`]: crate::Setting::TxInhibit
    pub async fn transmit(&mut self, band: Band) -> Result<(), Error> {
        let _since = self.key(band, pin!(pending())).await?;
        self.transmission = Transmission::Begun;
        Ok(())
    }

    /// End the transmission (`RX`), and put back the control band and the display
    /// that the radio had before it. [`Self::transmit`] says what it changes there.
    ///
    /// This is sent to every radio, also when it does not transmit, and after a
    /// command that was not answered. If a program was stopped while the radio
    /// transmitted, connect and call this. The radio may take
    /// [`RELEASE_TIMEOUT`](super::RELEASE_TIMEOUT) to answer.
    ///
    /// The radio refuses to put them back while it sends a packet that has waited
    /// for the end of the transmission. This tries for three seconds, and then
    /// leaves it to the next method, to [`Self::finish`] or to [`Self::close`].
    ///
    /// When this fails, or its future is dropped, the next method first sends `RX`
    /// again.
    ///
    /// After [`DataSession::send`](super::dstar_data::DataSession::send) this first
    /// waits for the end of the D-STAR call, which an `RX` would not change. It
    /// returns [`Error::DataBlocked`] without an `RX` when the data has
    /// [blocked the radio](super::dstar_data#a-blocked-radio).
    ///
    /// A program that sends the lines itself has to turn the TNC off after this
    /// (`TN 0`), and wait for 100 ms before it turns APRS or KISS mode on (`TN 1`,
    /// `TN 2`). Without that, the radio can send the next packet on the frequency
    /// of this transmission, and go on transmitting.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors). In programming mode, and
    /// after it, nothing is sent.
    pub async fn receive(&mut self) -> Result<(), Error> {
        self.end_transmission().await?;
        self.put_back_or_later(PACKET_LIMIT).await
    }

    /// Find out on which band the radio transmits now. This is `None` while it
    /// transmits on neither.
    ///
    /// It does not matter who has begun the transmission: this program, another
    /// one, the PTT key, VOX, or the radio itself, as with a beacon. A D-STAR call
    /// in Direct Mode or Terminal Mode does not count, because it goes to the
    /// network or to the modem and not over the air.
    ///
    /// No command says it, but the radio refuses every change while it transmits.
    /// So this sends back what it has just read: the squelch level of band A, and
    /// after a refusal also the delay of VOX and the settings of the GPS receiver.
    /// When someone changes one of them at that moment, it can go back to what it
    /// was.
    ///
    /// After [`Self::transmit`], this also notices that the time-out timer of the
    /// radio has ended the transmission.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn transmitting_band(&mut self) -> Result<Option<Band>, Error> {
        self.require_write_target().await?;
        if !self.refuses_every_change().await? {
            if self.transmission == Transmission::Begun {
                self.transmission = Transmission::Ended;
            }
            return Ok(None);
        }
        if self.calls_over_the_gateway().await? {
            return Ok(None);
        }
        Ok(Some(self.get_band_control().await?.ptt))
    }

    /// Send `RX` and wait until the radio confirms it. When a packet can have ended
    /// the transmission before, also wait until that is on the air.
    async fn end_transmission(&mut self) -> Result<(), Error> {
        self.require_normal_operation()?;
        let _outcome = self.await_data().await?;
        self.transmission = Transmission::EndOwed;
        let command = Command::Receive;
        let response = self.exchange(&command).await?;
        value_in(&response, command.name(), |response| {
            matches!(response, Response::ReceiveAck).then_some(())
        })?;
        if self.may_prepare_a_packet {
            // The end is still owed meanwhile, so all of this comes again after a drop.
            tokio::time::sleep(PACKET_BEGINNING).await;
            self.may_prepare_a_packet = false;
        }
        self.transmission = Transmission::Ended;
        Ok(())
    }

    /// Transmit on `band` until `stop` is ready.
    ///
    /// Returns how long the radio has transmitted. When `stop` is ready before
    /// that, the radio does not transmit, and this returns `None`. Its PTT band is
    /// `band` after both.
    ///
    /// `stop` can be any future, such as a time limit or a key that is pressed. It
    /// is first asked after all checks, right before the radio is told to transmit,
    /// and not at all when a check fails. The checks can take some seconds. So a
    /// signal has to be listened for before this is called: `tokio::signal::ctrl_c`
    /// only begins to when it is first asked. A `tokio::time::sleep` counts from
    /// the moment it is made, so make it in an `async` block, or use
    /// [`Self::transmit_for`]. This transmits until a line is entered, and for 30
    /// seconds at most:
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
    ///     match radio.transmit_until(Band::A, stop).await? {
    ///         Some(time) => println!("Transmitted for {} seconds.", time.as_secs()),
    ///         None => println!("Nothing was transmitted."),
    ///     }
    ///     Ok(())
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
    ) -> Result<Option<Duration>, Error> {
        let mut stop = pin!(stop);
        let Some(since) = self.key(band, stop.as_mut()).await? else {
            return Ok(None);
        };
        stop.await;
        let time = since.elapsed();
        self.release().await?;
        Ok(Some(time))
    }

    /// Transmit on `band` for `duration`.
    ///
    /// This transmits on band A for two seconds with low power, if nobody else does
    /// there:
    ///
    /// ```no_run
    /// use std::time::Duration;
    ///
    /// use kenwood_tmd750::types::{Frequency, PowerLevel, SelectableMode, Tuning};
    /// use kenwood_tmd750::{Band, Error, Radio};
    /// use kenwood_transport::Transport;
    ///
    /// async fn short_test<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
    ///     let band = Band::A;
    ///     // This also turns a shift off.
    ///     let simplex = Tuning::new(Frequency::from_mhz_str("223.440")?, SelectableMode::Fm);
    ///     let _record = radio.tune(band, &simplex).await?;
    ///     radio.set_power_level(band, PowerLevel::Low).await?;
    ///     if !radio.get_busy(band).await? {
    ///         radio.transmit_for(band, Duration::from_secs(2)).await?;
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// This is [`Self::transmit_until`] with a time, which begins with the answer
    /// to the `TX`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::transmit_until`].
    pub async fn transmit_for(&mut self, band: Band, duration: Duration) -> Result<(), Error> {
        let since = self.key(band, pin!(pending())).await?;
        let so_far = since.map_or(Duration::ZERO, |since| since.elapsed());
        tokio::time::sleep(duration.saturating_sub(so_far)).await;
        self.release().await
    }

    /// Turn the TNC off, or turn on APRS mode on `data_band` (`TN`).
    ///
    /// The band has to be [shown](Self::set_band_display) and in FM or NFM, also to
    /// turn the TNC off.
    ///
    /// This does not tune the band, not even with Menu 507 on. Call
    /// [`Self::set_operating_mode`] and [`Self::set_frequency`] first.
    ///
    /// When APRS mode is on for this band, nothing changes. Otherwise the TNC is
    /// off for about 0.2 seconds before it begins, because APRS mode that begins
    /// right after a transmission can transmit on the frequency of the other band.
    /// It also waits until
    /// [nobody tunes the radio](Self#while-others-use-the-radio).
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
    /// The TNC stays as it was after these:
    ///
    /// - [`Error::BandHidden`]: the band is not shown.
    /// - [`Error::TncNeedsFm`]: the band is in DV, DR or AM.
    /// - [`ProtocolError::NotAvailable`]: the radio refuses for another reason. It
    ///   does so while it transmits. This waits for up to three seconds, after
    ///   which a packet is over.
    ///
    /// After [`Error::TncChanged`] the TNC is off: a transmission has begun during
    /// the call and has gone on for too long, or someone has hidden the band or
    /// has changed its mode.
    ///
    /// See also the [errors of every command](Self#errors). After one of them, and
    /// when this future is dropped, the TNC can be off, too.
    ///
    /// [`Setting::TxInhibit`]: crate::Setting::TxInhibit
    pub async fn set_tnc_mode(
        &mut self,
        mode: SelectableTncMode,
        data_band: Band,
    ) -> Result<(), Error> {
        if mode == SelectableTncMode::Off {
            return self.turn_tnc_off(data_band).await;
        }
        self.require_write_target().await?;
        let requested = TncState {
            mode: TncMode::from(mode),
            data_band,
        };
        let before = self.get_tnc_mode().await?;
        if before == requested {
            return Ok(());
        }
        // Nothing has changed when the radio refuses this.
        self.turn_tnc_off(data_band).await?;
        let now = TncState {
            mode: TncMode::Off,
            data_band,
        };
        match self.turn_aprs_on(data_band).await {
            Err(reason) if is_refusal(&reason) => Err(tnc_changed(before, now, reason)),
            set => set,
        }
    }

    /// Turn APRS mode on after [`Self::turn_tnc_off`].
    ///
    /// That is refused when a transmission has begun in the meantime. The pause has
    /// to follow the end of that, so this then begins again, once.
    async fn turn_aprs_on(&mut self, data_band: Band) -> Result<(), Error> {
        match self.begin_aprs(data_band).await {
            Err(Error::Protocol(ProtocolError::NotAvailable { .. })) => {
                self.turn_tnc_off(data_band).await?;
                self.begin_aprs(data_band).await
            }
            begun => begun,
        }
    }

    /// Turn APRS mode on when no transmission has just ended.
    async fn begin_aprs(&mut self, data_band: Band) -> Result<(), Error> {
        // Someone can tune the radio for longer. So this comes before the look at the
        // transmitter, although `TN 1` waits for it, too.
        let _at_rest = self.await_rest().await?;
        self.await_quiet(CommandName::Tn).await?;
        self.apply_tnc_mode(SelectableTncMode::Aprs, data_band)
            .await
    }

    /// Turn the TNC off, and give it to `data_band`.
    ///
    /// The radio takes this only when it does not transmit, so this waits for the
    /// end of a packet. When the radio refuses it, nothing has changed.
    pub(super) async fn turn_tnc_off(&mut self, data_band: Band) -> Result<(), Error> {
        self.turn_tnc_off_within(data_band, PACKET_LIMIT).await
    }

    /// [`Self::turn_tnc_off`], but wait for the end of a transmission for
    /// `patience` at most.
    pub(super) async fn turn_tnc_off_within(
        &mut self,
        data_band: Band,
        patience: Duration,
    ) -> Result<(), Error> {
        let started = Instant::now();
        let mut is_second = false;
        loop {
            match self.apply_tnc_mode(SelectableTncMode::Off, data_band).await {
                Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
                    if started.elapsed() < patience =>
                {
                    tokio::time::sleep(TRANSMISSION_POLL_INTERVAL).await;
                }
                // The APRS or KISS mode of a hidden band goes on at the band that
                // gets the TNC. It ends when the radio gets the command again.
                Err(Error::Protocol(ProtocolError::ReadbackMismatch { .. })) if !is_second => {
                    is_second = true;
                }
                set => return set,
            }
        }
    }

    /// Why the radio does not use the TNC on `data_band`, which it has answered
    /// with `refusal`: the state of the band, or else `refusal`.
    pub(super) async fn tnc_refusal(
        &mut self,
        data_band: Band,
        refusal: Error,
    ) -> Result<Error, Error> {
        // First whether it is hidden, because the radio then refuses another mode.
        let roles = self.get_band_control().await?;
        if self.get_band_display().await? == BandDisplay::Single && roles.control != data_band {
            return Ok(Error::BandHidden { band: data_band });
        }
        Ok(match self.get_operating_mode(data_band).await? {
            OperatingMode::Fm | OperatingMode::Nfm => refusal,
            _ => Error::TncNeedsFm { band: data_band },
        })
    }

    async fn apply_tnc_mode(
        &mut self,
        mode: SelectableTncMode,
        data_band: Band,
    ) -> Result<(), Error> {
        let set = self
            .apply(
                Command::SetTncMode { mode, data_band },
                Command::GetTncMode,
                TncState {
                    mode: TncMode::from(mode),
                    data_band,
                },
                tnc_reply,
            )
            .await;
        match set {
            Err(refusal @ Error::Protocol(ProtocolError::NotAvailable { .. })) => {
                Err(self.tnc_refusal(data_band, refusal).await?)
            }
            set => set,
        }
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

    /// Make `band` the PTT band and send `TX`, if the band is shown and Direct Mode
    /// does not use it. Returns when the radio has answered that. After an error,
    /// the radio does not transmit, unless it is [`Error::ReleaseUnconfirmed`].
    ///
    /// Returns `None` when `stop` is ready right before the `TX`. That is not sent
    /// then, and `band` stays the PTT band. The control band and the display are as
    /// before.
    ///
    /// After `Some`, the next method sends `RX` first if nothing else does. So it
    /// does when this is dropped while the radio may transmit, also for an earlier
    /// call.
    async fn key(&mut self, band: Band, stop: Stop<'_>) -> Result<Option<Instant>, Error> {
        let _outcome = self.await_data().await?;
        if self.transmission == Transmission::EndOwed {
            self.release().await?;
        }
        let error = match EndsEarlier(self).0.key_if_allowed(band, stop).await {
            Ok(Some(since)) => return Ok(Some(since)),
            Ok(None) => None,
            Err(error) => Some(error),
        };
        if self.transmission == Transmission::EndOwed
            && let Err(release) = self.end_transmission().await
        {
            return Err(Error::ReleaseUnconfirmed {
                transmit: error.map(Box::new),
                release: Box::new(release),
            });
        }
        let is_back = self.put_back_or_later(PACKET_LIMIT).await;
        let Some(error) = error else {
            return is_back.map(|()| None);
        };
        if let Err(later) = is_back {
            tracing::debug!(%later, "the control band is not put back");
        }
        Err(error)
    }

    /// [`Self::key`] without what follows when the radio does not transmit.
    async fn key_if_allowed(
        &mut self,
        band: Band,
        mut stop: Stop<'_>,
    ) -> Result<Option<Instant>, Error> {
        self.require_write_target().await?;
        self.ready_with_all_back().await?;
        if band == Band::A && self.get_dv_gateway_mode().await? == DvGatewayMode::Direct {
            return Err(Error::DirectModeNeedsPtt);
        }
        for _ in 0..ROUNDS {
            let given = self.take_bands_for_tx(band).await?;
            // Nothing may come between this and `TX`.
            let look = self.require_rest().await?;
            if look.roles == given {
                if poll_fn(|context| Poll::Ready(stop.as_mut().poll(context).is_ready())).await {
                    return Ok(None);
                }
                return self.key_as_seen(&look).await.map(Some);
            }
            if look.roles.control != given.control {
                // Someone has selected a band.
                break;
            }
            // A packet has gone out on the other band, or another program has set the
            // PTT band. Both look the same.
        }
        Err(Error::BeingTuned)
    }

    /// Send `TX`, and check that the radio transmits as it was to by the last
    /// `look` at its bands. Returns when it has answered the `TX`.
    ///
    /// Someone can tune the radio or select a band after the last look. While it
    /// transmits it refuses that, and names the band on which it does. A packet can
    /// come just then, too, and end the transmission.
    async fn key_as_seen(&mut self, look: &Look) -> Result<Instant, Error> {
        self.transmission = Transmission::EndOwed;
        self.may_prepare_a_packet = true;
        let command = Command::Transmit;
        let response = self.ask_now(&command).await?;
        value_in(&response, command.name(), |response| {
            matches!(response, Response::TransmitAck { .. }).then_some(())
        })?;
        let since = Instant::now();
        let now = self.look().await?;
        // The frequency of a control band that does not transmit makes no difference.
        let is_as_seen = now.is_some_and(|now| {
            now.roles == look.roles
                && (now.tuned == look.tuned || look.roles.control != look.roles.ptt)
        });
        if !is_as_seen {
            return Err(Error::TransmittedElsewhere);
        }
        if !self.transmits_at(since + STILL_TRANSMITS).await? {
            return Err(Error::TransmissionEnded);
        }
        self.may_prepare_a_packet = false;
        Ok(since)
    }

    /// Whether the radio transmits at `moment`, or now when that has passed.
    ///
    /// No reply says so, but it refuses every change then. This sends back the
    /// squelch level of band A, which it takes at any other time, also when it
    /// scans. Only in DV Gateway Mode it refuses that as well, while band A is the
    /// control band.
    ///
    /// Each command goes out once. [`Self::command`] sends one again after a
    /// refusal, and [`Self::ready`] can take longer than a packet.
    pub(super) async fn transmits_at(&mut self, moment: Instant) -> Result<bool, Error> {
        let band = Band::A;
        let reading = Command::GetSquelch { band };
        let response = self.ask_now(&reading).await?;
        let level = value_in(&response, reading.name(), |response| match response {
            Response::Squelch { level, .. } => Some(*level),
            _ => None,
        })?;
        tokio::time::sleep_until(moment).await;
        let change = Command::SetSquelch { band, level };
        let response = self.ask_now(&change).await?;
        Ok(matches!(response, Response::NotAvailable))
    }

    /// Send `RX`, and put back what [`Self::key`] has changed.
    pub(super) async fn release(&mut self) -> Result<(), Error> {
        if let Err(release) = self.end_transmission().await {
            return Err(Error::ReleaseUnconfirmed {
                transmit: None,
                release: Box::new(release),
            });
        }
        self.put_back_or_later(PACKET_LIMIT).await
    }
}

/// A radio that is to transmit for a new call. When that call is over or
/// dropped, nobody ends the transmission of an earlier one any more.
struct EndsEarlier<'a, T: Transport>(&'a mut Radio<T>);

impl<T: Transport> Drop for EndsEarlier<'_, T> {
    fn drop(&mut self) {
        if self.0.transmission == Transmission::Begun {
            self.0.transmission = Transmission::EndOwed;
        }
    }
}

/// Whether the radio has refused to use the TNC on a band. Nothing has changed
/// then.
pub(crate) const fn is_refusal(error: &Error) -> bool {
    matches!(
        error,
        Error::BandHidden { .. }
            | Error::TncNeedsFm { .. }
            | Error::Protocol(ProtocolError::NotAvailable { .. })
    )
}

/// The error of a call that has not done with the TNC what it was asked for,
/// for this `reason`. It also names what the TNC did `before`, if it does not
/// do that `now`.
pub(super) fn tnc_changed(before: TncState, now: TncState, reason: Error) -> Error {
    if now == before {
        return reason;
    }
    Error::TncChanged {
        before,
        now,
        reason: Box::new(reason),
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

/// What a reply to `PT` says.
pub(super) const fn beacon_method_reply(response: &Response) -> Option<BeaconMethod> {
    match response {
        Response::BeaconMethod(method) => Some(*method),
        _ => None,
    }
}
