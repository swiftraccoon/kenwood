//! KISS mode: a program sends and receives packets with the radio.
//!
//! The radio is a modem then (a TNC). It gives the program every packet that it
//! hears on one band, and transmits every packet that the program sends. It
//! does nothing else with them: no beacons, no APRS messages, no relaying.
//!
//! ```no_run
//! use kenwood_tmd750::{Band, TmD750};
//! use kiss_link::Received;
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let mut kiss = TmD750::find()?.enter_kiss(Band::A).await?;
//! for _ in 0..10 {
//!     if let Received::Packet(packet) = kiss.receive().await? {
//!         println!("{packet}");
//!     }
//! }
//! let radio = kiss.exit().await?;
//! # drop(radio);
//! # Ok(())
//! # }
//! ```
//!
//! [`aprs-station`] makes a whole APRS station of a [`KissSession`]: messages,
//! positions, a digipeater and a gateway.
//!
//! [`aprs-station`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs-station
//!
//! # Which port
//!
//! One port of the radio carries the packets and takes no commands meanwhile:
//! the one that Menu 984 names ([`Setting::KissInterface`]), which is the USB
//! port of the main unit, the USB port of the panel, or Bluetooth. All other
//! ports go on to take commands.
//!
//! [`TmD750::enter_kiss`] finds the right one of the ports that are connected.
//! On a connection of your own, call [`Radio::enter_kiss`].
//!
//! To give the packets to another program, and go on with commands here,
//! connect that program to the port of Menu 984, and call
//! [`Radio::start_kiss_on_other_port`] on a connection to another one.
//!
//! No command reads or sets Menu 984. Set it at the radio, or like this, which
//! stops the radio for about 15 seconds:
//!
//! ```no_run
//! use kenwood_tmd750::{Setting, TmD750};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let panel = Setting::KissInterface.to("USB (Panel)")?;
//! let _report = TmD750::find()?
//!     .change_settings("before-kiss.d750", [panel])
//!     .await?;
//! # Ok(())
//! # }
//! ```
//!
//! # When a program did not end KISS mode
//!
//! KISS mode stays on until something ends it, also when the radio is switched
//! off and on. Its port does not answer commands then. The next call of
//! [`TmD750`] at this port ends it. On a connection of your own, call
//! [`Radio::end_kiss`].
//!
//! If the program was stopped in the middle of a packet, **the radio transmits
//! the part that it has got**, as soon as something else comes in KISS mode:
//! the end of it, or its next beginning.
//!
//! The radio keeps the band of KISS mode as Menu 506
//! ([`Setting::AprsDataBand`]). [`KissSession::exit`] puts back the band from
//! before. After a program that did not come so far, the menu names the band of
//! that program.
//!
//! [`Setting::AprsDataBand`]: crate::Setting::AprsDataBand
//! [`Setting::KissInterface`]: crate::Setting::KissInterface
//! [`TmD750`]: crate::TmD750
//! [`TmD750::enter_kiss`]: crate::TmD750::enter_kiss

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_transport::Transport;
use kiss_link::{KissLink, KissLinkError, KissSettings, PacketPort, Received};
use kiss_tnc::{FEND, KissFrame};
use tokio::time::{Instant, sleep, timeout};

use super::transmit::tnc_reply;
use super::{ProtocolState, Radio};
use crate::error::{CommandName, Error, ProtocolError, TimeoutOperation};
use crate::pc_output::PcOutput;
use crate::protocol::cat::{Command, LINE_TERMINATOR};
use crate::radio::Identity;
use crate::transport::RadioPort;
use crate::types::{Band, OperatingMode, SelectableTncMode, TncMode, TncState};

/// How long the radio takes to hand the port over after it has answered the
/// command.
pub(super) const PORT_CHANGE: Duration = Duration::from_millis(50);

/// How long to wait after the end of KISS mode. The radio does not hear a
/// command that comes within about 3 ms.
const END_PAUSE: Duration = Duration::from_millis(100);

/// The frame that ends KISS mode.
const END: [u8; 3] = [FEND, 0xFF, FEND];

/// Ends KISS mode when [`END`] did not, because it came in the middle of a
/// frame.
///
/// Every second delimiter ends a frame for the radio. The first one of [`END`]
/// has ended that frame, and the second one has begun another, which has to end
/// first here.
const END_AFTER_A_PART: [u8; 4] = [FEND, FEND, 0xFF, FEND];

/// Packets from before the end of KISS mode have all come in when nothing has
/// come for this long.
const QUIET: Duration = Duration::from_millis(50);

/// The longest wait for that.
const QUIET_LIMIT: Duration = Duration::from_secs(2);

/// Asks a D-STAR modem for its version. Each of its messages begins with the
/// first byte, its length, and what it is.
const MODEM_VERSION_REQUEST: [u8; 3] = [0xE0, 0x03, 0x00];

/// How long a modem may take to answer that.
const MODEM_REPLY_TIME: Duration = Duration::from_millis(300);

/// A radio in KISS mode, from [`Radio::enter_kiss`].
///
/// # What the radio does with packets
///
/// It transmits each one when the channel is free. **The person who runs the
/// program is responsible for every transmission and needs the license for
/// it.**
///
/// It never says whether it has transmitted a packet, and **it can lose packets
/// that come close together**: what is more than about 3 KB at once, and one
/// that comes in the 20 ms in which it turns the transmitter on or off. It may
/// transmit nothing more after such a packet until KISS mode ends. So leave
/// time between packets: at 1,200 bit/s, 100 bytes take about 0.7 seconds on
/// the air.
///
/// A packet can have up to 4,096 bytes, in both directions.
///
/// # Dropped calls
///
/// The futures of all methods but [`exit`](Self::exit) can be dropped at any
/// time, as `tokio::select!` does. The radio still gets every packet whole,
/// once and in order, and no received packet is lost. [`KissLink`] says more.
///
/// # When the connection fails
///
/// Every method then returns an error, and the radio stays in KISS mode. Begin
/// anew with [`TmD750::enter_kiss`]. On a new connection of your own, call
/// [`Radio::end_kiss`] first.
///
/// [`TmD750::enter_kiss`]: crate::TmD750::enter_kiss
#[derive(Debug)]
pub struct KissSession<T: Transport + 'static = RadioPort> {
    link: KissLink<T>,
    data_band: Band,
    tnc_before: TncState,
    kept: Kept,
}

/// What a [`Radio`] knows apart from its connection, for the time after KISS
/// mode.
#[derive(Debug)]
struct Kept {
    timeout: Option<Duration>,
    identity: Option<Identity>,
    output: VecDeque<PcOutput>,
}

impl<T: Transport + 'static> KissSession<T> {
    /// The band on which the radio receives and transmits the packets.
    #[must_use]
    pub const fn data_band(&self) -> Band {
        self.data_band
    }

    /// What the TNC did before KISS mode.
    ///
    /// The end of KISS mode turns the TNC off. If it was in APRS mode before, turn
    /// that on again yourself, because the radio can transmit beacons in it:
    ///
    /// ```no_run
    /// # use kenwood_tmd750::radio::kiss::KissSession;
    /// use kenwood_tmd750::types::{SelectableTncMode, TncMode};
    ///
    /// # async fn example(kiss: KissSession) -> Result<(), kenwood_tmd750::Error> {
    /// let before = kiss.tnc_before();
    /// let mut radio = kiss.exit().await?;
    /// if before.mode == TncMode::Aprs {
    ///     radio.set_tnc_mode(SelectableTncMode::Aprs, before.data_band).await?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub const fn tnc_before(&self) -> TncState {
        self.tnc_before
    }

    /// Set how the radio transmits packets.
    ///
    /// The radio does not confirm the values. They hold until KISS mode ends. When
    /// it begins, the packet speed is that of Menu 505, and the transmission goes
    /// on for 30 ms after the last data.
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

    /// Send a packet. **The radio transmits it.**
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

    /// Send a KISS frame. **The radio transmits a data frame.**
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

    /// Put a packet into the queue, without waiting. The next call of a method that
    /// waits sends it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::queue_frame`].
    pub fn queue_packet(&mut self, packet: &Ax25Packet) -> Result<(), KissLinkError> {
        self.link.queue_packet(packet)
    }

    /// Put a KISS frame into the queue, like [`queue_packet`](Self::queue_packet).
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::queue_frame`].
    pub fn queue_frame(&mut self, frame: &KissFrame) -> Result<(), KissLinkError> {
        self.link.queue_frame(frame)
    }

    /// Wait until the connection has taken everything of the queue.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::flush`].
    pub async fn flush(&mut self) -> Result<(), KissLinkError> {
        self.link.flush().await
    }

    /// Wait for the next packet, however long that takes. This sends the queue
    /// first.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::receive`]. A damaged packet is no error,
    /// but a [`Received::NoPacket`].
    pub async fn receive(&mut self) -> Result<Received, KissLinkError> {
        self.link.receive().await
    }

    /// End KISS mode, and take the radio back for commands.
    ///
    /// The queue is sent first. **Then wait some seconds before you call this**, so
    /// that the radio can transmit the last packet. It can drop packets that came
    /// less than about 0.1 seconds ago. It transmits the others after KISS mode,
    /// and refuses to change the TNC or a mode meanwhile
    /// ([`ProtocolError::NotAvailable`]).
    ///
    /// The TNC is off after this, on the data band from before KISS mode
    /// ([`tnc_before`](Self::tnc_before)). The radio refuses that band while it is
    /// in DV, DR or AM or hidden, and while the radio transmits. Then the band of
    /// KISS mode stays, and this is no error.
    ///
    /// Await this to its end. Dropping its future closes the connection, and KISS
    /// mode may stay on.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Kiss`] when the connection has failed, and the
    /// [errors of a command](Radio#errors) when the radio does not answer again.
    /// KISS mode may be on then. [`Radio::end_kiss`] is the next step, on the radio
    /// that the error holds or on a new connection.
    pub async fn exit(mut self) -> Result<Radio<T>, KissModeError<T>> {
        let ended = self.link.end().await;
        let Self {
            link,
            tnc_before,
            kept,
            ..
        } = self;
        let mut radio = Radio::after_kiss(link.into_transport(), kept);
        let result = match ended {
            Ok(()) => radio.take_commands_again(tnc_before.data_band).await,
            Err(error) => Err(Error::Kiss(error)),
        };
        match result {
            Ok(()) => Ok(radio),
            Err(error) => Err(KissModeError::new(radio, error)),
        }
    }

    /// Give the connection back, to close it. The radio stays in KISS mode.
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

    /// What went wrong.
    #[must_use]
    pub const fn error(&self) -> &Error {
        &self.0.1
    }

    /// Take the radio, to go on with it.
    #[must_use]
    pub fn into_radio(self) -> Radio<T> {
        self.into_parts().0
    }

    /// Take the radio and the error.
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
    /// Use this connection for packets on `data_band`: put the radio into KISS mode
    /// (`TN 2`).
    ///
    /// The [module](self) shows how, and says which port of the radio this has to
    /// be. The band has to be in FM or NFM.
    ///
    /// Await this to its end. Dropping its future closes the connection, and KISS
    /// mode may stay on.
    ///
    /// # Errors
    ///
    /// The error holds the radio ([`KissModeError::into_radio`]).
    ///
    /// - [`Error::KissOnOtherPort`]: Menu 984 names another port than this one.
    /// - [`Error::KissNeedsFm`]: the band is in another mode.
    /// - [`ProtocolError::NotAvailable`]: the radio refuses for another reason. It
    ///   does so while it transmits, perhaps packets of the last KISS mode. Try
    ///   again some seconds later.
    /// - [`Error::UnsupportedWriteTarget`]: this crate does not change this radio.
    ///
    /// After these four the radio takes commands, and its TNC is as it was. If the
    /// radio refuses that, too, the TNC is off, on `data_band`.
    ///
    /// After any other of the [errors of a command](Self#errors), the connection
    /// has ended and KISS mode may be on. Once, the USB port of the panel vanished
    /// in this moment ([`Error::LostEnteringKiss`]). Open the port again and call
    /// [`end_kiss`](Self::end_kiss) before the next try.
    pub async fn enter_kiss(mut self, data_band: Band) -> Result<KissSession<T>, KissModeError<T>> {
        let tnc_before = match self.start_kiss(data_band).await {
            Ok(before) => before,
            Err(error) => return Err(KissModeError::new(self, error)),
        };
        // A packet can have come in together with the last answer.
        let received = self.receive_buffer.make_contiguous();
        let link = KissLink::with_received(self.transport, received);
        Ok(KissSession {
            link,
            data_band,
            tnc_before,
            kept: Kept {
                timeout: self.timeout,
                identity: self.identity,
                output: self.output,
            },
        })
    }
}

impl<T: Transport> Radio<T> {
    /// Put the radio into KISS mode for a program at another port, and go on with
    /// commands at this one.
    ///
    /// This is for a program that uses any modem in KISS mode and does not know the
    /// commands of this radio, such as `kissattach` on Linux. Connect it to the
    /// port that Menu 984 names. It has the packets on `data_band` after this call:
    ///
    /// ```no_run
    /// use kenwood_tmd750::types::SelectableTncMode;
    /// use kenwood_tmd750::{Band, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// // The other program uses the USB port of the main unit. This is the panel.
    /// let mut radio = TmD750::at("/dev/cu.usbmodem101")?.connect().await?;
    /// radio.start_kiss_on_other_port(Band::A).await?;
    /// // Tune, change the power, and so on. This ends KISS mode:
    /// radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// KISS mode stays on when this connection is closed, and when the radio is
    /// switched off and on. The radio keeps `data_band` as Menu 506. If KISS mode
    /// is already on for another port and this band, nothing changes.
    ///
    /// When a program at that port was stopped in the middle of a packet, the radio
    /// takes the packets of the next program for the gaps between two. This call
    /// cannot see or change that. [`enter_kiss`](Self::enter_kiss) at that port
    /// does.
    ///
    /// # Errors
    ///
    /// - [`Error::KissOnThisPort`]: Menu 984 names this port. KISS mode has ended
    ///   again.
    /// - [`Error::KissNeedsFm`], [`ProtocolError::NotAvailable`] and
    ///   [`Error::UnsupportedWriteTarget`], as for
    ///   [`enter_kiss`](Self::enter_kiss).
    ///
    /// After these four the radio takes commands, and its TNC is as it was. If the
    /// radio refuses that, too, the TNC is off, on `data_band`.
    ///
    /// After any other of the [errors of a command](Self#errors), and when this
    /// future is dropped, KISS mode may be on, at this port or another one. Call
    /// [`end_kiss`](Self::end_kiss) next.
    pub async fn start_kiss_on_other_port(&mut self, data_band: Band) -> Result<(), Error> {
        self.require_write_target().await?;
        let before = self.get_tnc_mode().await?;
        let requested = TncState {
            mode: TncMode::Kiss,
            data_band,
        };
        if before == requested {
            // This port has answered, so another one has the packets.
            return Ok(());
        }
        self.turn_on_kiss(data_band).await.map_err(lost)?;
        if self.end_kiss_here().await.map_err(lost)?.mode == TncMode::Kiss {
            return Ok(());
        }
        self.restore_tnc(before).await?;
        Err(Error::KissOnThisPort)
    }

    /// End KISS mode at this port, whatever has happened there before.
    ///
    /// Call this when the radio does not answer, because a program has not ended
    /// KISS mode. After `Ok` the port takes commands. When it did so already,
    /// nothing has changed: KISS mode at another port goes on, and
    /// [`set_tnc_mode`](Self::set_tnc_mode) ends that. Menu 506 keeps the data band
    /// of the KISS mode that has ended.
    ///
    /// ```no_run
    /// use kenwood_tmd750::Radio;
    /// use kenwood_tmd750::transport::{DEFAULT_BAUD, RadioPort};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let port = RadioPort::open("/dev/cu.usbmodem101", DEFAULT_BAUD)?;
    /// let mut radio = Radio::new(port);
    /// radio.end_kiss().await?;
    /// println!("{}", radio.identify().await?);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Like [`identify`](Self::identify), this is sent after a command that was not
    /// answered, too, and makes the connection usable again.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors). In programming mode, and
    /// after it, nothing is sent.
    pub async fn end_kiss(&mut self) -> Result<(), Error> {
        self.require_normal_operation()?;
        if self.unanswered.is_some() || self.protocol_state == ProtocolState::CatUncertain {
            // KISS mode can be about to begin. The radio does not hear an end that
            // comes before that.
            sleep(PORT_CHANGE).await;
        }
        self.protocol_state = ProtocolState::CatUncertain;
        let _tnc = self.end_kiss_here().await?;
        Ok(())
    }

    /// [`Self::identify`] for the first exchange on a connection to a TM-D750,
    /// whatever an earlier program has left at the port.
    ///
    /// - What stands in front of the first `ID` makes the radio refuse both. Then
    ///   [`Self::identify`] asks again.
    /// - The `?` for that can go to another port, so that nothing comes here. This
    ///   asks again then.
    /// - In KISS mode the radio answers nothing, but perhaps a packet comes. This
    ///   ends KISS mode when the second `ID` has no answer either, which takes
    ///   three to five seconds.
    ///
    /// ```no_run
    /// use kenwood_tmd750::Radio;
    /// use kenwood_tmd750::transport::{DEFAULT_BAUD, RadioPort, discover_serial};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// for port in discover_serial()?.iter().filter(|port| port.is_tmd750()) {
    ///     let mut radio = Radio::new(RadioPort::open(&port.path, DEFAULT_BAUD)?);
    ///     println!("{}: {}", port.path, radio.identify_or_end_kiss().await?);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`TmD750`](crate::TmD750) begins each connection with it, and so do
    /// [`Self::probe_mcp`] and [`Self::backup_mcp_until_exit`]. Do not send it to a
    /// port that can belong to another device: [`Self::identify`] only sends
    /// commands.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ModemOnThisPort`] when a D-STAR modem answers there,
    /// [`Error::Starting`] for a radio that is still starting, and
    /// [`Error::Silent`] when nothing answers, which takes about seven seconds. See
    /// also the [errors of every command](Self#errors).
    pub async fn identify_or_end_kiss(&mut self) -> Result<Identity, Error> {
        const ENDS: [&[u8]; 4] = [&[], &[], &END, &END_AFTER_A_PART];
        for end in ENDS {
            if !end.is_empty() {
                self.write_all(end).await?;
                self.drop_packets().await?;
                self.output.clear();
            }
            match self.identify().await {
                Err(Error::Timeout {
                    operation: TimeoutOperation::Command(CommandName::Id),
                    ..
                }) => {}
                identified => return identified,
            }
        }
        if self.is_modem().await? {
            Err(Error::ModemOnThisPort)
        } else {
            Err(Error::Silent)
        }
    }

    /// Whether a D-STAR modem answers at this port, which takes no commands.
    async fn is_modem(&mut self) -> Result<bool, Error> {
        self.receive_buffer.clear();
        self.write_all(&MODEM_VERSION_REQUEST).await?;
        let started = Instant::now();
        while started.elapsed() < MODEM_REPLY_TIME {
            let left = MODEM_REPLY_TIME.saturating_sub(started.elapsed());
            if let Ok(received) = timeout(left, self.receive_more()).await {
                received?;
            }
        }
        let received = self.receive_buffer.make_contiguous();
        // The answer has the version in it, so it is longer than the request, which
        // a port can send back.
        if received
            .windows(MODEM_VERSION_REQUEST.len())
            .any(|start| matches!(start, [0xE0, 4..=u8::MAX, 0x00]))
        {
            return Ok(true);
        }
        // If the radio takes commands after all, this ends the line that the request
        // has begun.
        self.write_all(&[LINE_TERMINATOR]).await?;
        self.drop_packets().await?;
        self.receive_buffer.clear();
        Ok(false)
    }

    /// The radio after KISS mode. It takes no commands before
    /// [`Self::take_commands_again`].
    fn after_kiss(transport: T, kept: Kept) -> Self {
        let mut radio = Self::new(transport);
        radio.timeout = kept.timeout;
        // The connection is not new, and the radio has answered on it.
        radio.next_reply_timeout = None;
        radio.identity = kept.identity;
        radio.output = kept.output;
        radio.protocol_state = ProtocolState::CatUncertain;
        radio
    }

    /// Turn KISS mode on, and make sure that this port has the packets. Returns
    /// what the TNC did before.
    async fn start_kiss(&mut self, data_band: Band) -> Result<TncState, Error> {
        self.require_write_target().await?;
        let before = self.get_tnc_mode().await?;
        if before.mode == TncMode::Kiss {
            // This port has answered, so another one has the packets.
            return Err(Error::KissOnOtherPort);
        }
        self.turn_on_kiss(data_band).await.map_err(lost)?;
        match self.turn_on_kiss_again(data_band).await.map_err(lost) {
            Ok(()) => Ok(before),
            Err(
                error @ (Error::KissOnOtherPort
                | Error::KissNeedsFm { .. }
                | Error::Protocol(ProtocolError::NotAvailable { .. })),
            ) => {
                self.restore_tnc(before).await?;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    /// Turn KISS mode off and on, which shows whether this port has the packets.
    ///
    /// It also brings the radio into step. When a program was stopped in the middle
    /// of a frame, the radio goes on with that in the next KISS mode, whenever that
    /// is. It would take every frame for the gap between two, and transmit nothing.
    async fn turn_on_kiss_again(&mut self, data_band: Band) -> Result<(), Error> {
        if self.end_kiss_here().await?.mode == TncMode::Kiss {
            return Err(Error::KissOnOtherPort);
        }
        self.turn_on_kiss(data_band).await
    }

    /// Turn KISS mode on, at whatever port.
    async fn turn_on_kiss(&mut self, data_band: Band) -> Result<(), Error> {
        let requested = TncState {
            mode: TncMode::Kiss,
            data_band,
        };
        let command = Command::EnterKiss { data_band };
        let echoed = match self.query(command.clone(), tnc_reply).await {
            Err(refusal @ Error::Protocol(ProtocolError::NotAvailable { .. })) => {
                return Err(match self.get_operating_mode(data_band).await? {
                    OperatingMode::Fm | OperatingMode::Nfm => refusal,
                    _ => Error::KissNeedsFm { band: data_band },
                });
            }
            echoed => echoed?,
        };
        if echoed != requested {
            return Err(ProtocolError::EchoMismatch {
                command: command.name(),
                requested: requested.to_string(),
                echoed: echoed.to_string(),
            }
            .into());
        }
        // Now the port that Menu 984 names stops taking commands.
        self.protocol_state = ProtocolState::CatUncertain;
        sleep(PORT_CHANGE).await;
        Ok(())
    }

    /// Take commands again after [`END`] was sent, with the TNC off and on the data
    /// band from before.
    async fn take_commands_again(&mut self, band_before: Band) -> Result<(), Error> {
        let off = TncState {
            mode: TncMode::Off,
            data_band: band_before,
        };
        if self.tnc_after_end().await? != off {
            self.put_tnc_back(SelectableTncMode::Off, band_before)
                .await?;
        }
        Ok(())
    }

    /// Put the TNC back to what it did before a KISS mode that has not begun as
    /// requested.
    async fn restore_tnc(&mut self, before: TncState) -> Result<(), Error> {
        let mode = match before.mode {
            TncMode::Aprs => SelectableTncMode::Aprs,
            _ => SelectableTncMode::Off,
        };
        self.put_tnc_back(mode, before.data_band).await
    }

    /// End KISS mode, which can still be on at another port, and put the TNC back
    /// to `mode` on the data band from before.
    ///
    /// The radio refuses a band that is in DV, DR or AM or hidden, and any band
    /// while it transmits. Then only KISS mode ends.
    async fn put_tnc_back(
        &mut self,
        mode: SelectableTncMode,
        band_before: Band,
    ) -> Result<(), Error> {
        match self.set_tnc_mode(mode, band_before).await {
            Err(Error::Protocol(ProtocolError::NotAvailable { .. })) => {
                let tnc = self.get_tnc_mode().await?;
                if tnc.mode == TncMode::Kiss {
                    self.set_tnc_mode(SelectableTncMode::Off, tnc.data_band)
                        .await?;
                }
                Ok(())
            }
            result => result,
        }
    }

    /// End KISS mode if this port has the packets, and find out what the TNC does
    /// then. It is in KISS mode only if another port has them.
    async fn end_kiss_here(&mut self) -> Result<TncState, Error> {
        self.write_all(&END).await?;
        self.tnc_after_end().await
    }

    /// Find out what the TNC does after [`END`] was sent.
    async fn tnc_after_end(&mut self) -> Result<TncState, Error> {
        self.drop_packets().await?;
        // If KISS mode was off, the bytes that end it stand in front of the first
        // question. The `?` for that can go to another port.
        for _ in 0..2 {
            match self.ask_after_end().await {
                Err(Error::Timeout {
                    operation: TimeoutOperation::Command(_),
                    ..
                }) => {}
                answer => return answer,
            }
        }
        // The radio was in the middle of a frame, and the questions are now in the
        // next one. More delimiters than needed must not be sent: those that come
        // after the end begin a frame for the next KISS mode.
        self.write_all(&END_AFTER_A_PART).await?;
        self.drop_packets().await?;
        self.ask_after_end().await
    }

    /// Ask what the TNC does, on a connection that may not take commands yet.
    async fn ask_after_end(&mut self) -> Result<TncState, Error> {
        self.unanswered = None;
        self.is_silent = true;
        self.mark_cat_ready();
        self.get_tnc_mode().await
    }

    /// After the end of KISS mode was sent, drop the packets that came before it,
    /// and keep the lines that have come after it.
    async fn drop_packets(&mut self) -> Result<(), Error> {
        sleep(END_PAUSE).await;
        let started = Instant::now();
        while started.elapsed() < QUIET_LIMIT {
            match timeout(QUIET, self.receive_more()).await {
                Ok(received) => received?,
                Err(_quiet) => break,
            }
        }
        if let Some(end) = self.receive_buffer.iter().rposition(|byte| *byte == FEND) {
            drop(self.receive_buffer.drain(..=end));
        }
        Ok(())
    }
}

/// Say what a lost connection means while KISS mode begins.
fn lost(error: Error) -> Error {
    match error {
        Error::Transport(error) => Error::LostEnteringKiss(error),
        error => error,
    }
}
