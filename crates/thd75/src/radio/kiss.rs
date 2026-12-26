//! KISS mode: a program sends and receives packets with the radio.
//!
//! The radio is a modem for packet radio then (a TNC). It gives the program
//! every packet that it hears on one band, and transmits every packet that the
//! program sends. The connection takes no commands meanwhile.
//!
//! ```rust,no_run
//! use kenwood_thd75::types::TncDataBand;
//! use kenwood_thd75::{Error, Radio, SerialTransport};
//! use kiss_link::Received;
//!
//! /// Prints what the radio hears on Band A, and gives it back for commands.
//! async fn listen(radio: Radio<SerialTransport>) -> Result<Radio<SerialTransport>, Error> {
//!     let mut kiss = radio.enter_kiss(TncDataBand::A).await?;
//!     for _ in 0..10 {
//!         if let Received::Packet(packet) = kiss.receive().await? {
//!             println!("{packet}");
//!         }
//!     }
//!     Ok(kiss.exit().await?)
//! }
//! ```
//!
//! [`aprs-station`] makes a whole APRS station of a [`KissSession`]: messages,
//! positions, a digipeater and a gateway.
//!
//! [`aprs-station`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs-station
//!
//! # Which connection
//!
//! Menu 983 selects the interface for the packets, USB or Bluetooth. Only a
//! connection over that one can use KISS mode. Over the other one,
//! [`Radio::enter_kiss`] returns [`Error::KissOnOtherPort`].
//!
//! To give the packets to another program, and go on with commands here, connect
//! that program over the interface of Menu 983, and call
//! [`Radio::start_kiss_on_other_port`] on a connection over the other one.
//!
//! While the radio charges over USB, it receives packets on 2 m less well. Menu
//! 923 switches charging off for a radio that is on.
//!
//! # The TNC of the radio
//!
//! It works at 1200 bps (AFSK) or 9600 bps (GMSK), and has 4 KB for packets to
//! send and 4 KB for received ones. The command `TN 2,0` begins KISS mode on
//! Band A, `TN 2,1` on Band B, and the bytes `C0 FF C0` end it. There is no
//! command mode and no converse mode. Sources: User Manual, chapter 15, and
//! Operating Tips, section 2.7.2.
//!
//! DV and DR mode exclude KISS mode. The radio refuses it while its data band
//! or the selected band is in one of them, and changing to one ends it.
//!
//! The radio keeps the data band as Menu 506. [`KissSession::exit`] puts back
//! the one from before.
//!
//! # When a program did not end KISS mode
//!
//! The radio does not answer commands then. [`Radio::connect_with_tnc_exit`]
//! ends KISS mode on a new connection, and [`Radio::recover_cat`] on one that
//! you have. They cannot know which data band the radio had before that
//! program.
//!
//! For the radio every second `C0` ends a frame, and it goes on counting when
//! KISS mode has ended. After a program that was stopped in the middle of a
//! frame, it would miss every frame of the next one. [`Radio::enter_kiss`] and
//! the end of KISS mode take care of that.

use std::fmt;
use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_transport::Transport;
use kiss_link::{KissLink, KissLinkError, KissSettings, PacketPort, Received};
use kiss_tnc::{FEND, KissFrame};
use tokio::time::{Instant, sleep, timeout};

use crate::error::Error;
use crate::protocol::{self, Command, Response};
use crate::types::{Band, OperatingMode, TncControlMode, TncDataBand, TncMode, TncState};

use super::cat_restore_state::CatRestoreState;
use super::{BinaryProtocolProof, CatState, Radio};

/// Time that the radio gets to hand the interface over, after it has answered
/// the command that turns KISS mode on.
const INTERFACE_CHANGE: Duration = Duration::from_millis(50);

/// How long to wait for the first answer after KISS mode. Over USB it came
/// within 4 ms. This was not tried over Bluetooth.
const FIRST_ANSWER: Duration = Duration::from_secs(1);

/// The frame that ends KISS mode.
const END: [u8; 3] = [FEND, 0xFF, FEND];

/// Ends KISS mode when [`END`] did not, because it came in the middle of a
/// frame.
///
/// Every second delimiter ends a frame for the radio. The first one of [`END`]
/// has ended that frame, and the second one has begun another, which has to end
/// first here.
const END_AFTER_A_PART: [u8; 4] = [FEND, FEND, 0xFF, FEND];

/// A radio in KISS mode, from [`Radio::enter_kiss`].
///
/// # What the radio does with packets
///
/// It transmits each one when the channel is free. **The person who runs the
/// program is responsible for every transmission and needs the license for
/// it.**
///
/// It never says whether it has transmitted a packet. It has 4 KB for those
/// that wait, so leave time between packets: at 1200 bps, 100 bytes take about
/// 0.7 seconds on the air.
///
/// # Dropped calls
///
/// The futures of all methods but [`exit`](Self::exit) can be dropped at any
/// time, as `tokio::select!` does. The radio still gets every packet whole,
/// once and in order, and no received packet is lost. [`KissLink`] says more.
///
/// # When the connection fails
///
/// Every method then returns an error, and the radio stays in KISS mode.
/// [`exit`](Self::exit) gives the radio back, and shows how to go on.
pub struct KissSession<T: Transport + 'static> {
    link: KissLink<T>,
    data_band: TncDataBand,
    tnc_before: TncState,
    /// What the [`Radio`] knew before, for the way back.
    cat_restore: CatRestoreState,
}

impl<T: Transport + 'static> fmt::Debug for KissSession<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KissSession")
            .field("link", &self.link)
            .field("data_band", &self.data_band)
            .field("tnc_before", &self.tnc_before)
            .finish_non_exhaustive()
    }
}

impl<T: Transport + 'static> KissSession<T> {
    /// Returns the band on which the radio receives and transmits the packets.
    #[must_use]
    pub const fn data_band(&self) -> TncDataBand {
        self.data_band
    }

    /// Returns what the TNC did before KISS mode.
    ///
    /// The end of KISS mode turns the TNC off. If it was in the APRS mode of the
    /// radio before, turn that on again yourself, because the radio can transmit
    /// beacons in it:
    ///
    /// ```rust,no_run
    /// # use kenwood_thd75::radio::kiss::KissSession;
    /// use kenwood_thd75::types::{TncControlMode, TncMode};
    ///
    /// # async fn example(
    /// #     kiss: KissSession<kenwood_thd75::SerialTransport>,
    /// # ) -> Result<(), kenwood_thd75::Error> {
    /// let before = kiss.tnc_before();
    /// let mut radio = kiss.exit().await?;
    /// if before.mode == TncMode::Aprs {
    ///     radio.set_tnc_mode(TncControlMode::Aprs, before.data_band).await?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub const fn tnc_before(&self) -> TncState {
        self.tnc_before
    }

    /// Sets how the radio transmits packets.
    ///
    /// The radio does not confirm the values. A new radio has these:
    ///
    /// | Field | Value |
    /// | --- | --- |
    /// | `tx_delay` | 200 ms (Menu 508) |
    /// | `persistence` | 128 |
    /// | `slot_time` | 100 ms |
    /// | `tx_tail` | 30 ms |
    /// | `duplex` | half |
    /// | `data_rate` | that of Menu 505 |
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::flush`].
    pub fn configure(
        &mut self,
        settings: &KissSettings,
    ) -> impl Future<Output = Result<(), KissLinkError>> + Send + use<'_, T> {
        self.link.configure(settings)
    }

    /// Sends a packet. **The radio transmits it.**
    ///
    /// This returns when the connection has taken the packet, not when it was
    /// transmitted.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::flush`].
    pub fn send_packet(
        &mut self,
        packet: &Ax25Packet,
    ) -> impl Future<Output = Result<(), KissLinkError>> + Send + use<'_, T> {
        self.link.send_packet(packet)
    }

    /// Sends a KISS frame. **The radio transmits a data frame.**
    ///
    /// To end KISS mode, use [`exit`](Self::exit), not a frame.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::flush`].
    pub fn send_frame(
        &mut self,
        frame: &KissFrame,
    ) -> impl Future<Output = Result<(), KissLinkError>> + Send + use<'_, T> {
        self.link.send_frame(frame)
    }

    /// Puts a packet into the queue, without waiting. The next call of a method
    /// that waits sends it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::queue_frame`].
    pub fn queue_packet(&mut self, packet: &Ax25Packet) -> Result<(), KissLinkError> {
        self.link.queue_packet(packet)
    }

    /// Puts a KISS frame into the queue, like [`queue_packet`](Self::queue_packet).
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::queue_frame`].
    pub fn queue_frame(&mut self, frame: &KissFrame) -> Result<(), KissLinkError> {
        self.link.queue_frame(frame)
    }

    /// Waits until the connection has taken everything of the queue.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::flush`].
    pub async fn flush(&mut self) -> Result<(), KissLinkError> {
        self.link.flush().await
    }

    /// Waits for the next packet, however long that takes. This sends the queue
    /// first.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::receive`]. A damaged packet is no error,
    /// but a [`Received::NoPacket`].
    pub async fn receive(&mut self) -> Result<Received, KissLinkError> {
        self.link.receive().await
    }

    /// Ends KISS mode, and takes the radio back for commands.
    ///
    /// The queue is sent first. It is not known whether the radio still transmits
    /// what it has not transmitted by then, so wait some seconds after the last
    /// packet. Packets that you have not received yet are dropped.
    ///
    /// The radio is ready when this returns `Ok`. Its TNC is off, on the data band
    /// from before KISS mode ([`tnc_before`](Self::tnc_before)). The radio refuses
    /// that band while it is in DV or DR mode. Then the band of KISS mode stays,
    /// and this is no error.
    ///
    /// Over USB this takes some milliseconds. If the radio does not answer, the
    /// connection is closed and opened again once.
    ///
    /// Await this to its end. Dropping its future closes the connection, and KISS
    /// mode may stay on.
    ///
    /// # Errors
    ///
    /// The error holds the radio, which takes no commands yet. It is
    /// [`Error::Kiss`] if the connection has failed, and otherwise an error of
    /// [`Radio::restore_cat_after_mode_exit`]. [`Radio::recover_cat`] opens the
    /// connection again if this is needed, and ends KISS mode:
    ///
    /// ```rust,no_run
    /// # use kenwood_thd75::radio::kiss::KissSession;
    /// # use kenwood_thd75::{Error, Radio, SerialTransport};
    /// # async fn end(
    /// #     kiss: KissSession<SerialTransport>,
    /// # ) -> Result<Radio<SerialTransport>, Error> {
    /// let radio = match kiss.exit().await {
    ///     Ok(radio) => radio,
    ///     Err(failed) => {
    ///         let mut radio = failed.into_radio();
    ///         radio.recover_cat().await?;
    ///         radio
    ///     }
    /// };
    /// # Ok(radio)
    /// # }
    /// ```
    pub async fn exit(mut self) -> Result<Radio<T>, KissModeError<T>> {
        tracing::info!("ending KISS mode");
        let ended = self.link.end().await;
        let transport = self.link.into_transport();
        let mut radio = self.cat_restore.rebuild_desynchronized(transport);
        let result = match ended {
            Ok(()) => radio.take_commands_again(self.tnc_before.data_band).await,
            Err(error) => Err(Error::Kiss(error)),
        };
        match result {
            Ok(()) => Ok(radio),
            Err(error) => Err(KissModeError::new(radio, error)),
        }
    }

    /// Gives the connection back, to close it. The radio stays in KISS mode.
    #[must_use]
    pub fn into_transport(self) -> T {
        self.link.into_transport()
    }
}

impl<T: Transport + 'static> PacketPort for KissSession<T> {
    type Error = KissLinkError;

    fn queue_packet(&mut self, packet: &Ax25Packet) -> Result<(), Self::Error> {
        self.queue_packet(packet)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        self.flush().await
    }

    async fn receive(&mut self) -> Result<Received, Self::Error> {
        self.receive().await
    }
}

/// KISS mode did not begin or did not end. Holds the error and the radio.
///
/// Its text is that of the error. In a function that returns [`enum@Error`],
/// `?` keeps the error and drops the radio.
pub struct KissModeError<T: Transport>(Box<(Radio<T>, Error)>);

impl<T: Transport> KissModeError<T> {
    fn new(radio: Radio<T>, error: Error) -> Self {
        Self(Box::new((radio, error)))
    }

    /// Returns what went wrong.
    #[must_use]
    pub const fn error(&self) -> &Error {
        &self.0.1
    }

    /// Returns the radio, to go on with it.
    #[must_use]
    pub fn into_radio(self) -> Radio<T> {
        self.into_parts().0
    }

    /// Returns the radio and the error.
    #[must_use]
    pub fn into_parts(self) -> (Radio<T>, Error) {
        *self.0
    }
}

impl<T: Transport> From<KissModeError<T>> for Error {
    fn from(failed: KissModeError<T>) -> Self {
        failed.into_parts().1
    }
}

/// Writes the message too, because a `main` function that returns the error
/// prints this form.
impl<T: Transport> fmt::Debug for KissModeError<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("KissModeError")
            .field(&self.to_string())
            .finish()
    }
}

impl<T: Transport> fmt::Display for KissModeError<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error().fmt(formatter)
    }
}

impl<T: Transport> std::error::Error for KissModeError<T> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.error().source()
    }
}

impl<T: Transport + 'static> Radio<T> {
    /// Uses this connection for packets on `data_band`: switches the TNC to KISS
    /// mode (`TN 2`).
    ///
    /// The [module](self) shows how, and says what Menu 983 has to do with
    /// it.
    ///
    /// # Errors
    ///
    /// The error holds the radio ([`KissModeError::into_radio`]).
    ///
    /// - [`Error::KissOnOtherPort`]: Menu 983 names the other interface.
    /// - [`Error::KissNeedsFm`]: the data band or the selected band is in DV or DR
    ///   mode.
    /// - [`Error::NotAvailableInCurrentMode`]: the radio refuses for another
    ///   reason, for example while Menu 650 (DV Gateway) is on.
    ///
    /// After these three the radio takes commands, and its TNC is as it was. Only
    /// the data band can stay `data_band` after the first one, as after
    /// [`KissSession::exit`].
    ///
    /// After any other of the [errors of a CAT
    /// command](Self#errors-of-a-cat-command) the radio may be in KISS mode: call
    /// [`recover_cat`](Self::recover_cat).
    pub async fn enter_kiss(
        mut self,
        data_band: TncDataBand,
    ) -> Result<KissSession<T>, KissModeError<T>> {
        match self.start_kiss(data_band).await {
            Ok(()) => self.into_kiss_session(),
            Err(error) => Err(KissModeError::new(self, error)),
        }
    }

    /// Makes a session of a radio on which
    /// [`AutomationSession::transition_to_kiss`] has succeeded. This sends
    /// nothing.
    ///
    /// # Errors
    ///
    /// Returns the radio with [`Error::BinaryModeNotProven`] if it did not.
    ///
    /// [`AutomationSession::transition_to_kiss`]: super::automation::AutomationSession::transition_to_kiss
    pub fn into_kiss_session(self) -> Result<KissSession<T>, KissModeError<T>> {
        let CatState::BinaryProven(
            proof @ BinaryProtocolProof::Kiss {
                data_band,
                tnc_before,
            },
        ) = self.cat_state
        else {
            return Err(KissModeError::new(self, Error::BinaryModeNotProven));
        };
        let (transport, mut cat_restore) =
            self.into_binary_mode_parts(proof).map_err(KissModeError)?;
        // A packet can have come in together with the answer to `TN`.
        let link = KissLink::with_received(transport, &cat_restore.take_received());
        Ok(KissSession {
            link,
            data_band,
            tnc_before,
            cat_restore,
        })
    }
}

impl<T: Transport> Radio<T> {
    /// Puts the radio into KISS mode for a program on the other interface, and goes
    /// on with commands on this one.
    ///
    /// This is for a program that uses any modem in KISS mode and does not know the
    /// commands of this radio, such as `kissattach` on Linux. Connect it over the
    /// interface that Menu 983 names. It has the packets on `data_band` after this
    /// call:
    ///
    /// ```rust,no_run
    /// use kenwood_thd75::types::{TncControlMode, TncDataBand};
    /// use kenwood_thd75::{Error, Radio, SerialTransport};
    ///
    /// /// The other program is connected over Bluetooth, and this one over USB.
    /// async fn lend(radio: &mut Radio<SerialTransport>) -> Result<(), Error> {
    ///     radio.start_kiss_on_other_port(TncDataBand::A).await?;
    ///     // Tune, change the power, and so on. This ends KISS mode:
    ///     radio.set_tnc_mode(TncControlMode::Off, TncDataBand::A).await
    /// }
    /// ```
    ///
    /// KISS mode stays on when this connection is closed. The radio keeps
    /// `data_band` as Menu 506. If KISS mode is already on for the other interface
    /// and this band, nothing changes.
    ///
    /// When a program on that interface was stopped in the middle of a packet, the
    /// radio takes the packets of the next program for the gaps between two. This
    /// call cannot see or change that. [`enter_kiss`](Self::enter_kiss) on that
    /// interface does.
    ///
    /// # Errors
    ///
    /// - [`Error::KissOnThisPort`]: Menu 983 names the interface of this connection.
    ///   KISS mode has ended again.
    /// - [`Error::KissNeedsFm`] and [`Error::NotAvailableInCurrentMode`], as for
    ///   [`enter_kiss`](Self::enter_kiss).
    ///
    /// After these three the radio takes commands, and its TNC is as it was. Only
    /// the data band can stay `data_band` after the first one, as after
    /// [`KissSession::exit`].
    ///
    /// After any other of the [errors of a CAT
    /// command](Self#errors-of-a-cat-command) this connection may be in KISS mode:
    /// call [`recover_cat`](Self::recover_cat).
    pub async fn start_kiss_on_other_port(&mut self, data_band: TncDataBand) -> Result<(), Error> {
        let before = self.get_tnc_mode().await?;
        let requested = TncState {
            mode: TncMode::Kiss,
            data_band,
        };
        if before == requested {
            // This connection has answered, so the other interface has the packets.
            return Ok(());
        }
        self.turn_on_kiss(data_band).await?;
        let tnc = self.end_kiss_mode().await?;
        self.allow_commands();
        if tnc.mode == TncMode::Kiss {
            return Ok(());
        }
        self.restore_tnc(before).await?;
        Err(Error::KissOnThisPort)
    }

    /// Turns KISS mode on, and makes sure that this connection has the packets.
    /// After this only [`into_kiss_session`](Self::into_kiss_session) may use it.
    pub(super) async fn start_kiss(&mut self, data_band: TncDataBand) -> Result<(), Error> {
        tracing::info!(?data_band, "beginning KISS mode");
        let tnc_before = self.get_tnc_mode().await?;
        if tnc_before.mode == TncMode::Kiss {
            // This connection has answered, so the other interface has the packets.
            return Err(Error::KissOnOtherPort);
        }
        self.turn_on_kiss(data_band).await?;
        if let Err(error) = self.turn_on_kiss_again(data_band).await {
            if !self.cat_recovery_required() {
                self.restore_tnc(tnc_before).await?;
            }
            return Err(error);
        }
        self.cat_state = CatState::BinaryProven(BinaryProtocolProof::Kiss {
            data_band,
            tnc_before,
        });
        Ok(())
    }

    /// Turns KISS mode off and on, which shows whether this connection has the
    /// packets.
    ///
    /// It also brings the radio into step. When a program was stopped in the middle
    /// of a frame, the radio goes on with that in the next KISS mode, whenever that
    /// is. It would take every frame for the gap between two, and transmit nothing.
    async fn turn_on_kiss_again(&mut self, data_band: TncDataBand) -> Result<(), Error> {
        let tnc = self.end_kiss_mode().await?;
        self.allow_commands();
        if tnc.mode == TncMode::Kiss {
            return Err(Error::KissOnOtherPort);
        }
        self.turn_on_kiss(data_band).await
    }

    /// Turns KISS mode on, at whatever interface.
    async fn turn_on_kiss(&mut self, data_band: TncDataBand) -> Result<(), Error> {
        let command = Command::SetTncMode {
            mode: TncMode::Kiss,
            data_band,
        };
        // This takes no other answer than one with the same mode and band.
        match self.execute(command).await {
            Ok(_answer) => {}
            Err(refusal @ Error::NotAvailableInCurrentMode { .. }) => {
                let band = self.digital_band(data_band).await?;
                return Err(band.map_or(refusal, |band| Error::KissNeedsFm { band }));
            }
            Err(error) => return Err(error),
        }
        // Now the interface that Menu 983 names stops taking commands.
        self.cat_state = CatState::RecoveryRequired;
        sleep(INTERFACE_CHANGE).await;
        Ok(())
    }

    /// Returns the band that excludes KISS mode: the data band or the selected one,
    /// if it is in DV or DR mode.
    async fn digital_band(&mut self, data_band: TncDataBand) -> Result<Option<Band>, Error> {
        let data_band = match data_band {
            TncDataBand::A => Band::A,
            TncDataBand::B => Band::B,
        };
        let selected = self.get_band().await?;
        for band in [data_band, selected] {
            let mode = self.get_operating_mode(band).await?;
            if matches!(mode, OperatingMode::Dv | OperatingMode::Dr) {
                return Ok(Some(band));
            }
        }
        Ok(None)
    }

    /// Ends KISS mode if this connection has its packets, and returns what the TNC
    /// does then.
    ///
    /// After `Ok` the radio takes commands here, but [`Self::allow_commands`] is
    /// left to the caller.
    pub(super) async fn end_kiss_mode(&mut self) -> Result<TncState, Error> {
        self.write_within_limit(&END).await?;
        self.tnc_after_end().await
    }

    /// Finds out what the TNC does after [`END`] was sent.
    async fn tnc_after_end(&mut self) -> Result<TncState, Error> {
        if let Some(tnc) = self.ask_tnc(self.timeout.min(FIRST_ANSWER)).await? {
            return Ok(tnc);
        }
        // The radio was in the middle of a frame, and the question is now in the next
        // one. More delimiters than needed must not be sent: those that come after the
        // end begin a frame for the next KISS mode.
        self.write_within_limit(&END_AFTER_A_PART).await?;
        // The first answer could also be late.
        self.drain_cat_recovery_residue().await?;
        self.codec.clear();
        let limit = self.timeout;
        self.ask_tnc(limit).await?.ok_or(Error::Timeout(limit))
    }

    /// Asks what the TNC does. Returns `None` if no answer comes within `limit`.
    ///
    /// Packets that were on the way can come before the answer. What the radio
    /// reports by itself goes to the subscribers.
    async fn ask_tnc(&mut self, limit: Duration) -> Result<Option<TncState>, Error> {
        self.write_tnc_question().await?;
        let asked = Instant::now();
        let mut can_ask_again = true;
        loop {
            let left = limit.saturating_sub(asked.elapsed());
            match timeout(left, self.read_cat_chunk()).await {
                Ok(received) => received?,
                Err(_elapsed) => return Ok(None),
            }
            self.codec.drop_through_last(FEND);
            while let Some(line) = self.codec.next_frame() {
                if self.live_gps.consume(&line) {
                    continue;
                }
                match protocol::parse(&line) {
                    Ok(Response::TncMode { mode, data_band }) => {
                        return Ok(Some(TncState { mode, data_band }));
                    }
                    // KISS mode was off here, so the bytes that end it began the line
                    // of the question.
                    Ok(Response::Error) if can_ask_again => {
                        can_ask_again = false;
                        self.write_tnc_question().await?;
                    }
                    Ok(Response::Error | Response::NotAvailableInCurrentMode) | Err(_) => {}
                    Ok(report) => drop(self.notifications.send(report)),
                }
            }
        }
    }

    async fn write_tnc_question(&mut self) -> Result<(), Error> {
        self.wait_for_cat_spacing().await;
        self.write_within_limit(b"TN\r").await
    }

    /// Takes commands again after [`END`] was sent, with the TNC off and on the
    /// data band from before.
    async fn take_commands_again(&mut self, band_before: TncDataBand) -> Result<(), Error> {
        self.last_cmd_time = Some(Instant::now());
        let tnc = match self.tnc_after_end().await {
            Ok(tnc) => {
                self.allow_commands();
                tnc
            }
            Err(error) => {
                self.reopen_and_restore_cat(error).await?;
                self.get_tnc_mode().await?
            }
        };
        let off = TncState {
            mode: TncMode::Off,
            data_band: band_before,
        };
        if tnc != off {
            self.put_tnc_back(TncControlMode::Off, band_before).await?;
        }
        Ok(())
    }

    /// Puts the TNC back to what it did before a KISS mode that has not begun as
    /// requested.
    async fn restore_tnc(&mut self, before: TncState) -> Result<(), Error> {
        let mode = match before.mode {
            TncMode::Aprs => TncControlMode::Aprs,
            TncMode::Off | TncMode::Kiss | TncMode::Mmdvm => TncControlMode::Off,
        };
        self.put_tnc_back(mode, before.data_band).await
    }

    /// Ends KISS mode, and puts the TNC back to `mode` on the data band from
    /// before.
    ///
    /// The radio refuses a band that is in DV or DR mode. Then only KISS mode ends,
    /// which can still be on for the other interface.
    async fn put_tnc_back(
        &mut self,
        mode: TncControlMode,
        band_before: TncDataBand,
    ) -> Result<(), Error> {
        match self.set_tnc_mode(mode, band_before).await {
            Err(Error::NotAvailableInCurrentMode { .. }) => {
                let tnc = self.get_tnc_mode().await?;
                if tnc.mode == TncMode::Kiss {
                    self.set_tnc_mode(TncControlMode::Off, tnc.data_band)
                        .await?;
                }
                Ok(())
            }
            result => result,
        }
    }
}

#[cfg(test)]
mod tests;
