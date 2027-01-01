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
//! # With firmware 1.02
//!
//! **Update a radio with firmware 1.02 to 1.03 before it transmits packets.**
//! It can go on transmitting after one, and then only switching it off ends
//! that. The fault is in the program of the radio, and nothing in this crate
//! avoids it. In an emulator it happened after 5 of about 12,900 packets. In
//! APRS mode it can happen after a packet that the radio relays.
//!
//! # When the radio switches itself off
//!
//! Auto Power Off (Menu 991, [`Setting::AutoPowerOff`]) does not count packets
//! as use of the radio. While it is on, a radio in KISS mode switches itself
//! off when nobody has used it for the time that is set. So turn it off for a
//! station that nobody attends. This was seen with the firmware running in an
//! emulator.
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
//! [`Setting::AutoPowerOff`]: crate::Setting::AutoPowerOff
//! [`Setting::KissInterface`]: crate::Setting::KissInterface
//! [`TmD750`]: crate::TmD750
//! [`TmD750::enter_kiss`]: crate::TmD750::enter_kiss

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_transport::Transport;
use kiss_link::{DataRate, KissLink, KissLinkError, KissSettings, PacketPort, Received};
use kiss_tnc::{FEND, KissCommand, KissFrame, KissPort};
use tokio::time::{Instant, sleep, sleep_until, timeout, timeout_at};

use super::programming::TRANSMISSION_LIMIT;
use super::transmit::{is_refusal, tnc_changed, tnc_reply};
use super::{ProtocolState, Radio, Transmission};
use crate::error::{CommandName, Error, ProtocolError, TimeoutOperation};
use crate::pc_output::PcOutput;
use crate::protocol::cat::{Command, LINE_TERMINATOR};
use crate::radio::Identity;
use crate::transport::RadioPort;
use crate::types::{Band, SelectableTncMode, TncMode, TncState};

/// How long the radio takes to hand the port over after it has answered the
/// command.
pub(super) const PORT_CHANGE: Duration = Duration::from_millis(50);

/// How long to wait after the end of KISS mode. The radio does not hear a
/// command that comes within about 3 ms.
const END_PAUSE: Duration = Duration::from_millis(100);

/// How long the radio takes at most from the end of a packet at its port until
/// its transmitter is on, when it does not wait for the channel or for another
/// slot. A radio with firmware 1.03 began within 50 ms, and one in an emulator,
/// which does not have the signal processor, after 110.
const BEGINS_WITHIN: Duration = Duration::from_millis(300);

/// The longest TX delay of Menu 509. A session cannot read the one that is set.
const LONGEST_TX_DELAY: Duration = Duration::from_secs(1);

/// One transmission in this many can take longer than a session waits for it.
const ODDS: u64 = 10_000;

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
/// It never says whether it has transmitted a packet. In an emulator it loses
/// one that comes at the wrong moment: in the about 30 ms in which it turns the
/// transmitter on for another one or, with firmware 1.02, in the 20 ms before
/// it turns that off. After that it transmits nothing more until KISS mode
/// begins again. So a session gives it one packet at a time, and the next one
/// when that must be over on a free channel
/// ([how long that takes](Self::send_packet)).
///
/// **On a busy channel nobody can know that time, and the radio could still
/// lose a packet.** When nothing goes out any more, [end](Self::exit) KISS mode
/// and begin it again.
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
    /// The frames that the link has not got yet.
    waiting: VecDeque<KissFrame>,
    pace: Pace,
    /// A call has returned an error of the connection.
    has_failed: bool,
    /// The frame that ends KISS mode was put into the queue.
    has_ended: bool,
    data_band: Band,
    tnc_before: TncState,
    kept: Kept,
}

/// When a [`KissSession`] gives the radio its next frame.
///
/// The radio throws dice for each transmission: at once when the channel is
/// free, and then in every slot, until it transmits. This was tried with
/// firmware 1.02 and 1.03 in an emulator.
#[derive(Debug)]
struct Pace {
    tx_delay: Duration,
    persistence: u8,
    slot_time: Duration,
    tx_tail: Duration,
    bits_per_second: u32,
    /// The time for the packet that the link has got, until the connection has
    /// taken it.
    given: Option<Duration>,
    /// When the radio has transmitted every packet that it has got.
    over_at: Instant,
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

    /// Set how the radio transmits the packets that follow. Those that wait in the
    /// queue go out first, with the values from before.
    ///
    /// The radio does not confirm the values. They hold until KISS mode ends. It
    /// begins with these, as the user manual says:
    ///
    /// | Field | Value |
    /// |---|---|
    /// | `data_rate` | that of Menu 505 ([`Setting::AprsDataSpeed`]) |
    /// | `tx_delay` | that of Menu 509 ([`Setting::AprsTxDelay`]) |
    /// | `persistence` | 128 |
    /// | `slot_time` | 100 ms |
    /// | `tx_tail` | 30 ms |
    /// | `duplex` | half: the radio waits for a free channel |
    ///
    /// The session calculates from them when a packet must be over on a free
    /// channel. One in 10,000 takes longer. The session cannot read the two menus,
    /// and counts with 1,200 bit/s and a TX delay of 1 second until they are set
    /// here.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::flush`].
    ///
    /// [`Setting::AprsDataSpeed`]: crate::Setting::AprsDataSpeed
    /// [`Setting::AprsTxDelay`]: crate::Setting::AprsTxDelay
    pub fn configure(
        &mut self,
        settings: &KissSettings,
    ) -> impl Future<Output = Result<(), KissLinkError>> + Send + use<'_, T> {
        let queued = frames_of(settings).try_for_each(|frame| self.queue_frame(&frame));
        self.send_queued(queued)
    }

    /// Send a packet. **The radio transmits it.**
    ///
    /// This returns when the connection has taken the packet, not when it was
    /// transmitted. The connection gets it when the one before it must be over on a
    /// free channel. With nothing set, that is 3.5 seconds after a packet of 100
    /// bytes. Two values of [`configure`](Self::configure) make it shorter:
    ///
    /// - `tx_delay`: 2.7 seconds with 200 ms, the default of Menu 509.
    /// - `persistence`: 1.4 seconds with 255 as well. The radio then transmits as
    ///   soon as the channel is free, even when other stations wait for that, too.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::flush`].
    pub fn send_packet(
        &mut self,
        packet: &Ax25Packet,
    ) -> impl Future<Output = Result<(), KissLinkError>> + Send + use<'_, T> {
        self.send_frame(&KissFrame::data(packet.to_bytes()))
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
        let queued = self.queue_frame(frame);
        self.send_queued(queued)
    }

    /// Put a packet into the queue, without waiting. The next call of a method that
    /// waits sends it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::queue_frame`].
    pub fn queue_packet(&mut self, packet: &Ax25Packet) -> Result<(), KissLinkError> {
        self.queue_frame(&KissFrame::data(packet.to_bytes()))
    }

    /// Put a KISS frame into the queue, like [`queue_packet`](Self::queue_packet).
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::queue_frame`].
    pub fn queue_frame(&mut self, frame: &KissFrame) -> Result<(), KissLinkError> {
        if self.has_failed {
            return Err(KissLinkError::Failed);
        }
        if self.has_ended {
            return Err(KissLinkError::Ended);
        }
        self.has_ended = frame.command == KissCommand::Return;
        self.waiting.push_back(frame.clone());
        Ok(())
    }

    /// Wait until the connection has taken everything of the queue. That takes some
    /// [seconds for each packet](Self::send_packet). Those that the radio receives
    /// meanwhile are not lost.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::flush`].
    pub async fn flush(&mut self) -> Result<(), KissLinkError> {
        while let Some(over_at) = self.write_next().await? {
            sleep_until(over_at).await;
        }
        Ok(())
    }

    /// Wait for the next packet, however long that takes. This also sends the
    /// queue.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`KissLink::receive`]. A damaged packet is no error,
    /// but a [`Received::NoPacket`].
    pub async fn receive(&mut self) -> Result<Received, KissLinkError> {
        loop {
            let received = match self.write_next().await? {
                None => self.link.receive().await,
                Some(over_at) => match timeout_at(over_at, self.link.receive()).await {
                    Ok(received) => received,
                    Err(_elapsed) => continue,
                },
            };
            self.has_failed |= received.is_err();
            return received;
        }
    }

    /// Send the queue, unless putting the frames of this call into it has failed.
    async fn send_queued(
        &mut self,
        queued: Result<(), KissLinkError>,
    ) -> Result<(), KissLinkError> {
        queued?;
        self.flush().await
    }

    /// Write the frames that the radio can get now. Returns when it can get the
    /// next one, if there is one.
    async fn write_next(&mut self) -> Result<Option<Instant>, KissLinkError> {
        loop {
            // A dropped call can have left one there.
            let written = self.link.flush().await;
            self.has_failed |= written.is_err();
            written?;
            self.pace.is_taken();
            if self.waiting.is_empty() {
                return Ok(None);
            }
            if self.pace.over_at > Instant::now() {
                return Ok(Some(self.pace.over_at));
            }
            if let Some(frame) = self.waiting.pop_front() {
                self.pace.give(&frame);
                self.link.queue_frame(&frame)?;
            }
        }
    }

    /// End KISS mode, and take the radio back for commands.
    ///
    /// The queue is sent first, and the end follows when the last packet must be
    /// over on a free channel, [seconds later](Self::send_packet). On a busy one
    /// the radio can still have packets then. It transmits them after KISS mode, on
    /// the same band, and refuses to change the TNC or a mode meanwhile
    /// ([`ProtocolError::NotAvailable`]). In an emulator, firmware 1.03 started
    /// again when it received a packet before they were out.
    ///
    /// The TNC is off after this, on the data band from before KISS mode
    /// ([`tnc_before`](Self::tnc_before)). The radio refuses that band while it
    /// transmits, so this waits for the end of these packets, for ten seconds at
    /// most. The radio also refuses a band that is in DV, DR or AM or hidden. When
    /// it goes on refusing, the band of KISS mode stays, and this is no error.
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
        let ended = if self.has_ended {
            self.flush().await
        } else {
            self.send_frame(&KissFrame::return_command()).await
        };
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

    /// Give the connection back, to close it. The radio stays in KISS mode. Packets
    /// that wait in the queue are not sent.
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

impl Pace {
    /// A radio in a new KISS mode, with the slowest values that its menus can have.
    fn new() -> Self {
        Self {
            tx_delay: LONGEST_TX_DELAY,
            persistence: 128,
            slot_time: Duration::from_millis(100),
            tx_tail: Duration::from_millis(30),
            bits_per_second: 1_200,
            given: None,
            over_at: Instant::now(),
        }
    }

    /// Take note of a frame that the link gets now: a packet, or a new value.
    fn give(&mut self, frame: &KissFrame) {
        if frame.command == KissCommand::Data {
            self.given = Some(self.time_for(frame.data.len()));
            return;
        }
        let Some(&value) = frame.data.first() else {
            return;
        };
        let time = Duration::from_millis(10) * u32::from(value);
        match frame.command {
            KissCommand::TxDelay => self.tx_delay = time,
            KissCommand::Persistence => self.persistence = value,
            KissCommand::SlotTime => self.slot_time = time,
            KissCommand::TxTail => self.tx_tail = time,
            KissCommand::SetHardware => {
                let is_fast = value == DataRate::Bps9600.to_wire_byte();
                self.bits_per_second = if is_fast { 9_600 } else { 1_200 };
            }
            KissCommand::Data | KissCommand::FullDuplex | KissCommand::Return => {}
        }
    }

    /// The connection has taken everything that the link has got.
    fn is_taken(&mut self) {
        if let Some(time) = self.given.take() {
            self.over_at = Instant::now() + time;
        }
    }

    /// How long the radio takes to transmit a packet of this many bytes on a free
    /// channel, but for one packet in [`ODDS`].
    fn time_for(&self, bytes: usize) -> Duration {
        let slots = throws(self.persistence) - 1;
        // With a checksum of two bytes, a flag on both sides, and after five equal bits
        // one more at most.
        let bits = u32::try_from((bytes + 4) * 8 * 6 / 5).unwrap_or(u32::MAX);
        let packet = Duration::from_secs(bits.into()) / self.bits_per_second;
        BEGINS_WITHIN + self.slot_time * slots + self.tx_delay + packet + self.tx_tail
    }
}

/// How often the radio throws its dice until it transmits, but for one time in
/// [`ODDS`]. Of 255 throws, `persistence + 1` succeed.
fn throws(persistence: u8) -> u32 {
    const ALL: u64 = 1_000_000_000_000;
    let fails = u64::from(254_u8.saturating_sub(persistence));
    let mut left = ALL;
    let mut throws = 0;
    while left > ALL / ODDS {
        left = left * fails / 255;
        throws += 1;
    }
    throws
}

/// The frames that set these values.
fn frames_of(settings: &KissSettings) -> impl Iterator<Item = KissFrame> + use<> {
    let KissSettings {
        tx_delay,
        persistence,
        slot_time,
        tx_tail,
        duplex,
        data_rate,
    } = *settings;
    let values = [
        (KissCommand::TxDelay, tx_delay.map(u8::from)),
        (KissCommand::Persistence, persistence.map(u8::from)),
        (KissCommand::SlotTime, slot_time.map(u8::from)),
        (KissCommand::TxTail, tx_tail.map(u8::from)),
        (KissCommand::FullDuplex, duplex.map(u8::from)),
        (KissCommand::SetHardware, data_rate.map(u8::from)),
    ];
    values.into_iter().filter_map(|(command, value)| {
        Some(KissFrame {
            port: KissPort::ZERO,
            command,
            data: vec![value?],
        })
    })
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
    /// be. The band has to be [shown](Self::set_band_display) and in FM or NFM.
    ///
    /// Update a radio with firmware 1.02 first: with that it can go on transmitting
    /// after a packet until it is switched off ([more](self#with-firmware-102)).
    ///
    /// Await this to its end. Dropping its future closes the connection, and KISS
    /// mode may stay on.
    ///
    /// # Errors
    ///
    /// The error holds the radio ([`KissModeError::into_radio`]).
    ///
    /// - [`Error::KissOnOtherPort`]: Menu 984 names another port than this one.
    /// - [`Error::BandHidden`]: the band is not shown.
    /// - [`Error::TncNeedsFm`]: the band is in another mode than FM or NFM.
    /// - [`ProtocolError::NotAvailable`]: the radio refuses for another reason. It
    ///   does so while it transmits. This waits for up to three seconds, after
    ///   which a packet of the last KISS mode is over.
    /// - [`Error::UnsupportedWriteTarget`]: this crate does not change this radio.
    ///
    /// After these five the radio takes commands, and its TNC does what it did
    /// before. This returns [`Error::TncChanged`] in place of the error when the
    /// radio refuses that by now: it transmits for longer than a packet takes, or
    /// the band of before is hidden or in another mode. So it does when this crate
    /// does not know the mode of before.
    ///
    /// After any other of the [errors of a command](Self#errors), the connection
    /// has ended, and KISS mode may be on or the TNC off. Once, the USB port of the
    /// panel vanished in this moment ([`Error::LostEnteringKiss`]). Open the port
    /// again and call [`end_kiss`](Self::end_kiss) before the next try.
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
            waiting: VecDeque::new(),
            pace: Pace::new(),
            has_failed: false,
            has_ended: false,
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
    /// The other program has to leave time between its packets, as [`KissSession`]
    /// does. The radio can lose one that comes too early, and transmits nothing
    /// more until KISS mode begins again
    /// ([more](KissSession#what-the-radio-does-with-packets)). With firmware 1.02
    /// it can go on transmitting after a packet ([more](self#with-firmware-102)).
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
    /// **Do not [transmit](Self::transmit) while the other program sends packets.**
    /// Firmware 1.02 loses those that come meanwhile, and transmits no other one
    /// until KISS mode ends. Firmware 1.03 transmits them afterwards. This was seen
    /// in an emulator.
    ///
    /// # Errors
    ///
    /// - [`Error::KissOnThisPort`]: Menu 984 names this port. KISS mode has ended
    ///   again.
    /// - [`Error::BandHidden`], [`Error::TncNeedsFm`],
    ///   [`ProtocolError::NotAvailable`] and [`Error::UnsupportedWriteTarget`], as
    ///   for [`enter_kiss`](Self::enter_kiss).
    ///
    /// After these five the radio takes commands, and its TNC does what it did
    /// before, or this returns [`Error::TncChanged`], as
    /// [`enter_kiss`](Self::enter_kiss) does.
    ///
    /// After any other of the [errors of a command](Self#errors), and when this
    /// future is dropped, KISS mode may be on, at this port or another one, or the
    /// TNC off. Call [`end_kiss`](Self::end_kiss) next.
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
        // Nothing has changed when the radio refuses this.
        self.turn_tnc_off(data_band).await?;
        let error = match self.turn_on_kiss(data_band).await.map_err(lost) {
            Ok(()) => {
                if self.end_kiss_here().await.map_err(lost)?.mode == TncMode::Kiss {
                    return Ok(());
                }
                Error::KissOnThisPort
            }
            Err(error) => error,
        };
        Err(self.not_begun(error, before).await)
    }

    /// End KISS mode at this port, whatever has happened there before.
    ///
    /// Call this when the radio does not answer, because a program has not ended
    /// KISS mode. After `Ok` the port takes commands. When it did so already,
    /// nothing has changed: KISS mode at another port goes on, and
    /// [`set_tnc_mode`](Self::set_tnc_mode) ends that. Menu 506 keeps the data band
    /// of the KISS mode that has ended.
    ///
    /// The radio still sends the packets that it had taken from the program. One
    /// that came less than 0.2 seconds before this can be lost.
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
    /// While the end of a transmission [is missing](Self#dropped-futures), `RX`
    /// goes in front of each of up to three questions, and each may take
    /// [`RELEASE_TIMEOUT`](super::RELEASE_TIMEOUT). At a silent port that is over
    /// 24 seconds in all.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors). In programming mode, and
    /// after it, nothing is sent.
    pub async fn end_kiss(&mut self) -> Result<(), Error> {
        self.require_normal_operation()?;
        if self.transmission == Transmission::EndOwed {
            // Unless the port is in KISS mode, this ends the transmission at once.
            // It is sent again below, for its answer.
            self.write_all(&Command::Receive.encode()).await?;
        }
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
    /// While the end of a transmission [is missing](Self#dropped-futures), `RX`
    /// goes in front of each `ID`, and each may take
    /// [`RELEASE_TIMEOUT`](super::RELEASE_TIMEOUT).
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
                Err(error)
                    if matches!(unanswered(&error), Some(CommandName::Id | CommandName::Rx)) => {}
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
        // Nothing has changed when the radio refuses this.
        self.turn_tnc_off(data_band).await?;
        match self.turn_on_kiss_twice(data_band).await.map_err(lost) {
            Ok(()) => Ok(before),
            Err(error) => Err(self.not_begun(error, before).await),
        }
    }

    /// Turn KISS mode on, off, and on again, which shows whether this port has the
    /// packets.
    ///
    /// It also brings the radio into step. When a program was stopped in the middle
    /// of a frame, the radio goes on with that in the next KISS mode, whenever that
    /// is. It would take every frame for the gap between two, and transmit nothing.
    async fn turn_on_kiss_twice(&mut self, data_band: Band) -> Result<(), Error> {
        self.turn_on_kiss(data_band).await?;
        if self.end_kiss_here().await?.mode == TncMode::Kiss {
            return Err(Error::KissOnOtherPort);
        }
        self.turn_tnc_off(data_band).await?;
        self.turn_on_kiss(data_band).await
    }

    /// Turn KISS mode on, at whatever port, after [`Self::turn_tnc_off`].
    ///
    /// The radio refuses it when a transmission has begun in the meantime. The
    /// pause has to follow the end of that, so this then begins again, once.
    async fn turn_on_kiss(&mut self, data_band: Band) -> Result<(), Error> {
        match self.begin_kiss(data_band).await {
            Err(Error::Protocol(ProtocolError::NotAvailable { .. })) => {
                self.turn_tnc_off(data_band).await?;
                self.begin_kiss(data_band).await
            }
            begun => begun,
        }
    }

    /// Turn KISS mode on when no transmission has just ended.
    ///
    /// The program of the main unit can stop when `TN 2` is the first command after
    /// a change of the volume, which another program can make in the pause. So a
    /// reading comes right before it.
    async fn begin_kiss(&mut self, data_band: Band) -> Result<(), Error> {
        self.await_quiet(CommandName::Tn).await?;
        let _still_off = self.get_tnc_mode().await?;
        let requested = TncState {
            mode: TncMode::Kiss,
            data_band,
        };
        let command = Command::EnterKiss { data_band };
        let echoed = match self.query(command.clone(), tnc_reply).await {
            Err(refusal @ Error::Protocol(ProtocolError::NotAvailable { .. })) => {
                return Err(self.tnc_refusal(data_band, refusal).await?);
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
            let _tnc = self
                .put_tnc_back(SelectableTncMode::Off, band_before)
                .await?;
        }
        Ok(())
    }

    /// The error of a call with which KISS mode has not begun as requested, for
    /// this `reason`. If the radio takes commands at this port, the TNC does what
    /// it did `before` again, or the error says what it does.
    async fn not_begun(&mut self, reason: Error, before: TncState) -> Error {
        let takes_commands = matches!(reason, Error::KissOnOtherPort | Error::KissOnThisPort);
        if !takes_commands && !is_refusal(&reason) {
            return reason;
        }
        let mode = match before.mode {
            TncMode::Aprs => SelectableTncMode::Aprs,
            _ => SelectableTncMode::Off,
        };
        match self.put_tnc_back(mode, before.data_band).await {
            Ok(now) => tnc_changed(before, now, reason),
            Err(error) => error,
        }
    }

    /// End KISS mode, which can still be on at another port, and put the TNC back
    /// to `mode` on the data band from before. Returns what it does then.
    ///
    /// The radio refuses a band that is in DV, DR or AM or hidden, and any band
    /// while it transmits. Then only KISS mode ends.
    ///
    /// All packets that the radio has got go out as one transmission after KISS
    /// mode. When the TNC is to be off, this waits for its end, for
    /// [`TRANSMISSION_LIMIT`] at most.
    async fn put_tnc_back(
        &mut self,
        mode: SelectableTncMode,
        band_before: Band,
    ) -> Result<TncState, Error> {
        let put_back = match mode {
            SelectableTncMode::Off => {
                self.turn_tnc_off_within(band_before, TRANSMISSION_LIMIT)
                    .await
            }
            SelectableTncMode::Aprs => self.set_tnc_mode(mode, band_before).await,
        };
        match put_back {
            Ok(()) => Ok(TncState {
                mode: TncMode::from(mode),
                data_band: band_before,
            }),
            Err(error) if is_refusal(&error) || matches!(error, Error::TncChanged { .. }) => {
                let mut tnc = self.get_tnc_mode().await?;
                if tnc.mode == TncMode::Kiss {
                    self.turn_tnc_off(tnc.data_band).await?;
                    tnc.mode = TncMode::Off;
                }
                Ok(tnc)
            }
            Err(error) => Err(error),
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
                Err(error) if unanswered(&error).is_some() => {}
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

/// The command that was not answered, if that is the `error`. It can be the
/// `RX` that goes out first after a dropped transmission.
fn unanswered(error: &Error) -> Option<CommandName> {
    match error {
        Error::Timeout {
            operation: TimeoutOperation::Command(name),
            ..
        } => Some(*name),
        Error::ReleaseUnconfirmed { release, .. } => unanswered(release),
        _ => None,
    }
}

/// Say what a lost connection means while KISS mode begins.
fn lost(error: Error) -> Error {
    match error {
        Error::Transport(error) => Error::LostEnteringKiss(error),
        error => error,
    }
}
