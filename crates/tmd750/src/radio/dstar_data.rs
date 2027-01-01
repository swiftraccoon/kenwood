//! D-STAR data mode: a program exchanges data with other stations.
//!
//! A D-STAR call can carry data in the place of the voice. In data mode the
//! radio transmits what a program writes to one of its ports, and gives the
//! program what other stations send. The user manual calls this Fast Data
//! Communication.
//!
//! [`TmD750::run_dstar_data`] turns the mode on, runs a program with a
//! [`DataSession`], and puts the settings back. With band A in DV mode, this
//! sends a text, and then shows what comes in:
//!
//! ```no_run
//! use kenwood_tmd750::{Band, TmD750};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let mut radio = TmD750::find()?;
//! radio.stop_when(tokio::signal::ctrl_c());
//! let run = radio.run_dstar_data("before.d750", async |data| {
//!     data.send(Band::A, b"Hello").await?;
//!     loop {
//!         let received = data.receive().await?;
//!         println!("{}", String::from_utf8_lossy(&received));
//!     }
//! });
//! # Ok(run.await?)
//! # }
//! ```
//!
//! # What the radio needs
//!
//! It sends data on a band in DV or DR, with the frequency, the power and the
//! destination of that band and with the selected callsign MY. With both bands
//! in one of these modes, the program gets what the control band receives. It
//! can set all of that:
//!
//! ```no_run
//! use kenwood_tmd750::radio::dstar_data::DataSession;
//! use kenwood_tmd750::types::{BandControl, Frequency, PowerLevel, SelectableMode, Tuning};
//! use kenwood_tmd750::{Band, Error};
//! use kenwood_transport::Transport;
//!
//! async fn use_band_a<T: Transport>(data: &mut DataSession<T>) -> Result<(), Error> {
//!     let band = Band::A;
//!     let simplex = Tuning::new(Frequency::from_mhz_str("145.670")?, SelectableMode::Dv);
//!     let radio = data.radio();
//!     let _tuned = radio.tune(band, &simplex).await?;
//!     radio.set_power_level(band, PowerLevel::Low).await?;
//!     let roles = BandControl { control: band, ptt: band };
//!     radio.set_band_control(roles).await
//! }
//! ```
//!
//! # Sharing a channel
//!
//! [`DataSession::send`] waits until the band is free. For that, keep its
//! squelch closed ([`Radio::set_squelch`]): with an open one the radio shows
//! every channel as busy, and nothing is sent.
//!
//! A station with much to send makes several calls, and others answer. So the
//! next call often begins within a second after the last one, and the channel
//! looks free in between. Send only when nothing has come in for some seconds.
//!
//! # What gets lost
//!
//! D-STAR confirms nothing and sends nothing again. So a program that has to
//! know whether its data has arrived needs an answer from the other station,
//! and something in the data that shows damage, such as a checksum.
//!
//! The radio also drops data that comes while it transmits something else, such
//! as an APRS beacon, or while the band receives a call. [`DataSession::send`]
//! waits for the end of both. When one of them begins just before the data
//! comes, it sees that the data did not go out, and sends it again.
//!
//! # A blocked radio
//!
//! Data that comes 10 to 57 ms after the band has begun to receive a call
//! blocks the radio. The data does not go out, and the radio transmits nothing
//! any more and refuses every change. It still answers questions, and gives the
//! program what it receives. The radio shows a call only after 7 to 26 ms, so
//! no look before the data can rule this out.
//!
//! [`DataSession::send`] notices it. The next call that the band receives ends
//! this, and then it sends the data. When none has come after some seconds, it
//! returns [`Error::DataBlocked`]. A start of the radio ends this, too, and
//! [`TmD750::run_dstar_data`] sees to that when the program returns.
//!
//! Meanwhile an `RX` gets no answer, and after it nothing at that port does. So
//! [`Radio::receive`] and [`Radio::transmit`] send nothing then and return the
//! same error. Let no other program send commands to the radio.
//!
//! All of this was tried with firmware 1.02 and 1.03 in an emulator, where the
//! signal processor is a stand-in, and not on a radio.
//!
//! [`TmD750::run_dstar_data`]: crate::TmD750::run_dstar_data

use std::convert::Infallible;
use std::future;
use std::io;
use std::mem;
use std::time::Duration;

use kenwood_transport::{Transport, TransportError};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use super::programming::TRANSMISSION_LIMIT;
use super::roles::other;
use super::{DEFAULT_TIMEOUT, ProtocolState, Radio, Transmission};
use crate::error::{Error, ProtocolError, TimeoutOperation};
use crate::protocol::cat::{Command, Response};
use crate::transport::RadioPort;
use crate::types::{Band, OperatingMode, SquelchLevel};

#[cfg(test)]
mod tests;

/// How many bytes [`DataSession::send`] puts into one D-STAR call at most.
///
/// So the radio is on the air for some seconds at a time, and stops soon after
/// a program was stopped.
pub const MAX_CALL_BYTES: usize = 2_000;

/// How long [`DataSession::send`] tries at most to send the data of one call,
/// while the band is busy or the radio does not transmit the data. Then it
/// returns [`Error::ChannelBusy`] or [`Error::DataNotTaken`].
pub const CHANNEL_LIMIT: Duration = Duration::from_secs(30);

/// When to ask, after the radio got data, whether the band receives a call. The
/// radio says so 7 to 26 ms after the beginning of a call. The second answer
/// makes up for one that comes late with what the radio knew before.
const LISTENS: [Duration; 2] = [Duration::from_millis(50), Duration::from_millis(100)];

/// For how long after the data the band is busy at least, when a call has kept
/// that from going out. The shortest call takes 217 ms, has begun 57 ms before
/// the data at most, and shows for 41 ms after its end.
const SHOWS_A_CALL: Duration = Duration::from_millis(200);

/// When to look, after the radio got data, whether that is on the air. The
/// transmitter goes on after 498 to 528 ms, whatever the length of the data,
/// and the radio takes changes again after 735 ms at the earliest.
const ON_THE_AIR: Duration = Duration::from_millis(580);

/// For how long after the data the radio refuses changes at least when it sends
/// it, with [`SHORTEST_BYTE`] for each byte. It took 735 ms with one byte and
/// 5,211 ms with 2,000.
const SHORTEST_CALL: Duration = Duration::from_millis(650);
const SHORTEST_BYTE: Duration = Duration::from_micros(1_666);

/// For how long after the data the radio refuses changes at most when it sends
/// it, with [`LONGEST_BYTE`] for each byte. It took 755 ms with one byte and
/// 5,253 ms with 2,000, and Menu 614 can add two seconds.
const LONGEST_CALL: Duration = Duration::from_secs(5);
const LONGEST_BYTE: Duration = Duration::from_millis(10);

/// How long to wait before looking again whether the radio transmits or the
/// band is busy. The shortest packet took 320 ms in the emulator.
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How long after the end of a transmission the radio gets data. In the
/// emulator it lost what came in the first 50 ms.
const CALL_GAP: Duration = Duration::from_millis(100);

/// How many received bytes are kept while the program sends. The rest waits in
/// the system.
const MAX_KEPT: usize = 65_536;

/// Data for a D-STAR call that the radio got, until it is certain what became
/// of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GivenData {
    /// Where the data is to go out.
    band: Band,
    /// How many bytes it has.
    length: u32,
    /// When the radio got it.
    since: Instant,
    heard: Heard,
}

/// What a band has received when the radio got data for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heard {
    /// The radio has not said so in time.
    Unknown,
    Nothing,
    /// A call. The data does not go out then.
    ACall,
}

/// What became of the data of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The radio has sent it.
    Sent,
    /// The radio has not sent it, because the band has begun to receive a call.
    MetACall,
    /// The radio has not sent it, and does not say why. It can have kept the data
    /// for the next call.
    NotSent,
    /// The radio has sent it on the other band.
    Elsewhere,
    /// The radio can have sent it or not.
    Unknown,
}

impl GivenData {
    /// The `data` for `band` that the radio gets now.
    fn now(band: Band, data: &[u8]) -> Self {
        Self {
            band,
            length: u32::try_from(data.len()).unwrap_or(u32::MAX),
            since: Instant::now(),
            heard: Heard::Unknown,
        }
    }

    /// The radio takes no change before this when it sends the data.
    fn earliest_end(&self) -> Instant {
        self.since + SHORTEST_CALL + SHORTEST_BYTE * self.length
    }

    /// The radio takes changes again after this when it has sent the data.
    fn latest_end(&self) -> Instant {
        self.since + LONGEST_CALL + LONGEST_BYTE * self.length
    }

    /// What became of the data, now that it is not on the air. `was_on_the_air`
    /// says whether it seemed to be before.
    fn outcome_now(&self, was_on_the_air: bool) -> Outcome {
        if self.heard == Heard::ACall {
            Outcome::MetACall
        } else if Instant::now() < self.earliest_end() {
            Outcome::NotSent
        } else if was_on_the_air && self.heard == Heard::Nothing {
            Outcome::Sent
        } else {
            Outcome::Unknown
        }
    }
}

/// The radio in D-STAR data mode, from [`TmD750::run_dstar_data`].
///
/// One port of the radio carries the data. [`Self::radio`] takes commands at
/// another one.
///
/// [`TmD750::run_dstar_data`]: crate::TmD750::run_dstar_data
#[derive(Debug)]
pub struct DataSession<T: Transport = RadioPort> {
    /// The port of the data. The radio transmits whatever is written to it.
    port: T,
    radio: Radio<T>,
    /// What has come in and was not returned yet.
    received: Vec<u8>,
    /// Whether the radio can have kept data that it did not send. It would send
    /// that in front of the next data.
    may_keep_data: bool,
}

impl<T: Transport> DataSession<T> {
    /// Use a radio that is in data mode at `port`, and takes commands on the
    /// connection of `radio`. DV Gateway Mode has to be off.
    pub(crate) const fn new(port: T, radio: Radio<T>) -> Self {
        Self {
            port,
            radio,
            received: Vec::new(),
            may_keep_data: false,
        }
    }

    /// Send `data` on `band`, and wait until the radio has done so. **The radio
    /// transmits it.**
    ///
    /// The person who runs the program is responsible for every transmission and
    /// needs the license for it.
    ///
    /// `Ok` says that the radio has transmitted all of the data, and not that a
    /// station has received it.
    ///
    /// A call carries up to [`MAX_CALL_BYTES`]. More data goes out in several
    /// calls, one right after the other. So send a long file in parts, to let the
    /// other station answer. 1,000 bytes take at least two seconds. Without data,
    /// this transmits nothing.
    ///
    /// # When the radio transmits
    ///
    /// - The band has to be in DV or DR, and the display has to show it. It becomes
    ///   the PTT band and stays that. If it is shown alone, both bands are for a
    ///   moment, and stay so when the other one is
    ///   [in KISS mode](Radio#as-a-transmission-begins).
    /// - A callsign MY has to be selected ([`Radio::set_dstar_callsign`],
    ///   [`Radio::set_dstar_slot`]).
    /// - TX Inhibit has to be off ([`Setting::TxInhibit`], Menu 110), and the radio
    ///   has to transmit on the frequency. [`Radio::transmit`] says on which it
    ///   does.
    /// - The band must not scan, because the data would go out on whatever
    ///   frequency the scan has reached. This ends a scan of either band.
    /// - The band has to be free, with a closed squelch. While it receives a call,
    ///   this waits.
    /// - While the radio transmits something else, such as a beacon on the other
    ///   band, this waits, too, for [`TRANSMISSION_LIMIT`] at most.
    ///
    /// When a call or a beacon begins just as the radio gets the data, that does
    /// not go out. This notices it and tries again, for [`CHANNEL_LIMIT`] at most.
    ///
    /// Once the radio has the data of a call, only switching it off ends that call.
    /// [`Radio::receive`] does not: it returns when the call is over.
    ///
    /// # Dropping the future
    ///
    /// The radio goes on with the call that it has begun, and the next call of this
    /// method waits for its end.
    ///
    /// # Errors
    ///
    /// - [`Error::DataNeedsDv`], [`Error::BandHidden`] and
    ///   [`Error::NoDstarCallsign`] for the first two rules, and
    ///   [`ProtocolError::NotAvailable`] while the band scans. The radio has not
    ///   got the data, and the scan is over.
    /// - [`Error::ChannelBusy`]: the band stayed busy, or its squelch is open. The
    ///   data did not go out.
    /// - [`Error::DataBlocked`]: a received call has kept the data from going out,
    ///   and the radio [transmits nothing any more](self#a-blocked-radio).
    /// - [`Error::DataNotTaken`]: it was not seen to transmit the data.
    /// - [`Error::TransmittedElsewhere`]: it has sent the data on the other band,
    ///   because someone selected that or another mode just before.
    /// - [`Error::Timeout`]: another transmission did not end in time, or the radio
    ///   did not answer a command.
    ///
    /// See also the [errors of a command](Radio#errors). When the data needs
    /// several calls, those before the error are out.
    ///
    /// [`Setting::TxInhibit`]: crate::Setting::TxInhibit
    pub async fn send(&mut self, band: Band, data: &[u8]) -> Result<(), Error> {
        // The data of a future that was dropped.
        let _outcome = self.with_radio(Radio::await_data).await?;
        for part in data.chunks(MAX_CALL_BYTES) {
            self.send_call(band, part).await?;
        }
        Ok(())
    }

    /// Wait for data from other stations, however long that takes, and return what
    /// has come: at least one byte.
    ///
    /// These are the bytes that the other station has sent. They come in pieces
    /// that have nothing to do with how it sent them, and nothing tells one call or
    /// one station from the next. So a program that has to know where a message
    /// begins and ends marks that in the data.
    ///
    /// The radio receives on a band in DV or DR. When both bands are in one of
    /// these and the display shows them, the data is that of the control band
    /// ([`Radio::set_band_control`]). What comes in during [`Self::send`] is kept.
    ///
    /// Stations that send voice can send data with it, such as their position,
    /// which comes here, too. Menu 618 ([`Setting::DvDataFrameOutput`]) can leave
    /// out the calls that do not open the digital squelch.
    ///
    /// # Cancellation safety
    ///
    /// The future may be dropped at any time, as `tokio::select!` does. No data is
    /// lost.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Transport`] when the connection fails. It has ended then.
    ///
    /// [`Setting::DvDataFrameOutput`]: crate::Setting::DvDataFrameOutput
    pub async fn receive(&mut self) -> Result<Vec<u8>, Error> {
        if self.received.is_empty() {
            read(&mut self.port, &mut self.received).await?;
        }
        Ok(mem::take(&mut self.received))
    }

    /// The radio, which takes commands at its other port meanwhile: to tune it, to
    /// see whether the channel is busy, and so on.
    ///
    /// What is changed here stays when the data mode ends.
    pub const fn radio(&mut self) -> &mut Radio<T> {
        &mut self.radio
    }

    /// Finish what a stopped program has left: wait for the end of its last call,
    /// end any other transmission, and put the bands back. This goes on after an
    /// error, and returns the first one.
    ///
    /// Afterwards [`Radio::given_data`] says whether the end of that call is still
    /// not certain.
    pub(crate) async fn finish(&mut self) -> Result<(), Error> {
        let ended = self.radio.receive().await;
        let put_back = self.radio.finish().await;
        ended.and(put_back)
    }

    /// Take both connections back: that of the data, and the radio.
    pub(crate) fn into_parts(self) -> (T, Radio<T>) {
        (self.port, self.radio)
    }

    /// Send `data` in one call. **The radio transmits it.**
    ///
    /// This tries again only when the data did not go out for certain.
    async fn send_call(&mut self, band: Band, data: &[u8]) -> Result<(), Error> {
        let end = Instant::now() + CHANNEL_LIMIT;
        loop {
            let received = self.received.len();
            let outcome = self.try_call(band, data, end).await?;
            let is_busy = match outcome {
                Outcome::Sent => {
                    self.may_keep_data = false;
                    return Ok(());
                }
                Outcome::Elsewhere => return Err(Error::TransmittedElsewhere),
                Outcome::Unknown => return Err(Error::DataNotTaken),
                Outcome::MetACall => true,
                // The radio does not show the call for which it keeps data, but its data
                // comes in.
                Outcome::NotSent => self.received.len() > received,
            };
            tracing::debug!(?band, is_busy, "the radio did not send the data");
            if Instant::now() >= end {
                return Err(if is_busy {
                    Error::ChannelBusy { band }
                } else {
                    Error::DataNotTaken
                });
            }
        }
    }

    /// Give the radio the data of a call as soon as the band is free, and see what
    /// it does.
    async fn try_call(&mut self, band: Band, data: &[u8], end: Instant) -> Result<Outcome, Error> {
        let may_keep_data = self.may_keep_data;
        let is_ready = self
            .with_radio(async |radio| radio.prepare_for_data(band, may_keep_data, end).await)
            .await?;
        if !is_ready {
            return Ok(Outcome::NotSent);
        }
        self.write(band, data).await?;
        self.with_radio(Radio::await_data).await
    }

    /// Write to the port of the data. **The radio transmits it** on `band`, which
    /// has to be the PTT band.
    async fn write(&mut self, band: Band, data: &[u8]) -> Result<(), Error> {
        // The radio can have got a part of it when this fails or is dropped.
        self.radio.transmission = Transmission::Data(GivenData::now(band, data));
        self.may_keep_data = true;
        let written = timeout(DEFAULT_TIMEOUT, self.port.write(data)).await;
        self.radio.transmission = Transmission::Data(GivenData::now(band, data));
        written.map_err(|_elapsed| Error::Timeout {
            operation: TimeoutOperation::SerialWrite,
            timeout: DEFAULT_TIMEOUT,
        })??;
        Ok(())
    }

    /// Let the radio do `step`, and keep what comes in at the port of the data
    /// meanwhile.
    async fn with_radio<R>(&mut self, step: impl AsyncFnOnce(&mut Radio<T>) -> R) -> R {
        tokio::select! {
            // The commands have to go out at the right moment.
            biased;
            done = step(&mut self.radio) => done,
            never = keep(&mut self.port, &mut self.received) => match never {},
        }
    }
}

/// Keep what comes in at `port`, until this is dropped.
async fn keep<T: Transport>(port: &mut T, received: &mut Vec<u8>) -> Infallible {
    // A connection that has failed fails again when the program uses it.
    while received.len() < MAX_KEPT && read(port, received).await.is_ok() {}
    future::pending().await
}

/// Wait until something comes in at `port`, and add it to `received`. This can
/// be dropped without losing anything.
async fn read<T: Transport>(port: &mut T, received: &mut Vec<u8>) -> Result<(), Error> {
    let mut buffer = [0; 1_024];
    let count = port.read(&mut buffer).await?;
    match buffer.get(..count) {
        Some(read) if !read.is_empty() => received.extend(read),
        _ => {
            let closed = "connection closed while waiting for data";
            let closed = io::Error::new(io::ErrorKind::UnexpectedEof, closed);
            return Err(TransportError::Disconnected(closed).into());
        }
    }
    Ok(())
}

/// What the radio is asked before and after it gets D-STAR data.
impl<T: Transport> Radio<T> {
    /// Data that the radio got, when it is not certain yet what became of it.
    pub(crate) const fn given_data(&self) -> Option<GivenData> {
        match self.transmission {
            Transmission::Data(given) => Some(given),
            Transmission::Ended | Transmission::Begun | Transmission::EndOwed => None,
        }
    }

    /// Finish the call with the data that an earlier connection has given to this
    /// radio. When that has [blocked](self#a-blocked-radio) the radio, make it
    /// start again, and return `true`.
    pub(crate) async fn finish_data(&mut self, given: GivenData) -> Result<bool, Error> {
        self.transmission = Transmission::Data(given);
        match self.await_data().await {
            Ok(_outcome) => Ok(false),
            Err(Error::DataBlocked { .. }) => self.restart().await.map(|()| true),
            Err(error) => Err(error),
        }
    }

    /// Wait until it is certain what became of the data that the radio got last. If
    /// it got none, this sends nothing.
    ///
    /// Whatever sends an `RX` calls this before, because a radio that is
    /// [blocked](self#a-blocked-radio) answers nothing after one. The error for
    /// that comes again until the radio takes changes.
    ///
    /// When the future is dropped, the next one goes on.
    pub(super) async fn await_data(&mut self) -> Result<Outcome, Error> {
        let Transmission::Data(given) = self.transmission else {
            return Ok(Outcome::NotSent);
        };
        // On the heap, because the futures of other methods hold this one, and that
        // of `read_model` is one of them.
        let outcome = Box::pin(async {
            if self.protocol_state == ProtocolState::CatUncertain && self.unanswered.is_none() {
                // The radio may answer again after a command that it has not answered.
                let _model = self.read_model().await?;
            }
            self.ready_but_lent().await?;
            self.outcome_of(given).await
        })
        .await?;
        self.transmission = Transmission::Ended;
        Ok(outcome)
    }

    /// Find out what becomes of the data that the radio got.
    async fn outcome_of(&mut self, given: GivenData) -> Result<Outcome, Error> {
        let band = given.band;
        let given = self.listen_after(given).await?;
        let looks_at = given.since + ON_THE_AIR;
        if !self.refuses_power_at(band, looks_at).await? {
            return Ok(given.outcome_now(false));
        }
        // The radio names the band of a transmission as soon as it refuses changes
        // for it.
        let on = self.get_band_control().await?.ptt;
        if on != band && !self.can_have_data(on).await? {
            // It sends a packet there, and has dropped data that came just before.
            return Ok(given.outcome_now(false));
        }
        loop {
            sleep(LOOK_INTERVAL).await;
            if !self.refuses_power_at(band, Instant::now()).await? {
                break;
            }
            if Instant::now() >= given.latest_end() {
                let still_on = self.get_band_control().await?.ptt;
                if self.can_have_data(still_on).await? {
                    return Err(Error::DataBlocked { band });
                }
                // The data is out, and something else follows on the other band.
                break;
            }
        }
        if on == band {
            Ok(given.outcome_now(true))
        } else {
            Ok(Outcome::Elsewhere)
        }
    }

    /// Ask whether the band receives a call, right after the radio got the data.
    ///
    /// Nothing else tells data that has gone out from data that has blocked the
    /// radio until another call came.
    async fn listen_after(&mut self, mut given: GivenData) -> Result<GivenData, Error> {
        for listen in LISTENS {
            if given.heard == Heard::ACall || Instant::now() >= given.since + ON_THE_AIR {
                break;
            }
            sleep_until(given.since + listen).await;
            if self.hears(given.band).await? {
                given.heard = Heard::ACall;
            } else if Instant::now() <= given.since + SHOWS_A_CALL {
                given.heard = Heard::Nothing;
            }
            self.transmission = Transmission::Data(given);
        }
        Ok(given)
    }

    /// Wait until `band` is free, and see to it that the radio sends data there
    /// when it comes now. Nothing may be sent between this and the data.
    ///
    /// `may_keep_data` says whether the radio can have kept earlier data. This
    /// returns `false` when a packet has begun meanwhile, and
    /// [`Error::ChannelBusy`] when the band is still busy at `end`.
    async fn prepare_for_data(
        &mut self,
        band: Band,
        may_keep_data: bool,
        end: Instant,
    ) -> Result<bool, Error> {
        self.ready().await?;
        self.require_write_target().await?;
        loop {
            self.await_end_beside(band).await?;
            // After that wait, in which someone can have selected another mode.
            self.check_for_data(band).await?;
            if self.await_free(band, end).await? {
                continue;
            }
            if !self.take_band_for_data(band, may_keep_data).await? {
                return Ok(false);
            }
            // After a change of the roles, the first answer comes late and is what the
            // radio knew before.
            let _before = self.hears(band).await?;
            if !self.hears(band).await? {
                return Ok(true);
            }
        }
    }

    /// Wait until the radio transmits on neither band and takes data for `band`.
    async fn await_end_beside(&mut self, band: Band) -> Result<(), Error> {
        let end = Instant::now() + TRANSMISSION_LIMIT;
        while self.refuses_power_at(band, Instant::now()).await? {
            if Instant::now() >= end {
                return Err(Error::Timeout {
                    operation: TimeoutOperation::EndOfTransmission,
                    timeout: TRANSMISSION_LIMIT,
                });
            }
            sleep(LOOK_INTERVAL).await;
        }
        sleep(CALL_GAP).await;
        Ok(())
    }

    /// Check that the radio would send data on `band`.
    ///
    /// It drops data without a word when it cannot send it. When only the other
    /// band is in DV or DR, it transmits there, whatever the PTT band is.
    async fn check_for_data(&mut self, band: Band) -> Result<(), Error> {
        if !self.can_have_data(band).await? {
            return Err(Error::DataNeedsDv { band });
        }
        let slot = self.get_dstar_slot().await?;
        match self.get_dstar_callsign(slot).await {
            Ok(entry) if !entry.is_set() => Err(Error::NoDstarCallsign),
            // The radio takes a memo at its keys that its reply cannot hold.
            Ok(_) | Err(Error::Protocol(_)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Whether `band` is in DV or DR. The radio sends data on no other one, and no
    /// packets on this one.
    async fn can_have_data(&mut self, band: Band) -> Result<bool, Error> {
        let mode = self.get_operating_mode(band).await?;
        Ok(matches!(mode, OperatingMode::Dv | OperatingMode::Dr))
    }

    /// Wait until `band` receives no call. Returns whether there was one, and
    /// [`Error::ChannelBusy`] when it is not over at `end`. With an open squelch
    /// this does not wait, because the radio never shows an end then.
    async fn await_free(&mut self, band: Band, end: Instant) -> Result<bool, Error> {
        let mut was_busy = false;
        while self.hears(band).await? {
            let is_open = self.get_squelch(band).await? == SquelchLevel::OPEN;
            if is_open || Instant::now() >= end {
                return Err(Error::ChannelBusy { band });
            }
            was_busy = true;
            sleep(LOOK_INTERVAL).await;
        }
        Ok(was_busy)
    }

    /// Make `band` the PTT band, on which the radio sends data, and make the radio
    /// drop the data that it can have kept. Returns `false` when it has begun to
    /// send a packet.
    ///
    /// One band is shown again after this if it was so before.
    async fn take_band_for_data(&mut self, band: Band, may_keep_data: bool) -> Result<bool, Error> {
        match self.give_band_for_data(band, may_keep_data).await {
            Ok(()) => Ok(true),
            // The band scans, and the data would go out on whatever frequency the scan
            // has reached. Or the radio has just begun to send a packet.
            Err(refusal @ Error::Protocol(ProtocolError::NotAvailable { .. })) => {
                let packet_began = self.refuses_power_at(band, Instant::now()).await?;
                self.put_back_or_later(Duration::ZERO).await?;
                if packet_began {
                    Ok(false)
                } else {
                    Err(refusal)
                }
            }
            Err(error) => Err(error),
        }
    }

    /// [`Self::take_band_for_data`], with an error when the radio refuses a change.
    async fn give_band_for_data(&mut self, band: Band, may_keep_data: bool) -> Result<(), Error> {
        let _taken = self.take_ptt_band(band).await?;
        if may_keep_data {
            self.drop_kept_data(band).await?;
        }
        self.put_back().await
    }

    /// Make the radio drop data for `band` that it has kept, while both bands are
    /// shown.
    ///
    /// Selecting the tuning mode of the other band does that, also when the band
    /// has that mode already. It also brings a band back to its channel or its
    /// repeater that was tuned away from it. [`Self::put_back`] tunes it again.
    ///
    /// During a received call the radio shows the band as free from then on, and
    /// drops data, until that call is over.
    ///
    /// A squelch level that comes just as a call ends, or that ends the reception
    /// itself, makes the radio keep or drop all later data until it gets another
    /// one. So this sends the present level again. The band has to be free.
    async fn drop_kept_data(&mut self, band: Band) -> Result<(), Error> {
        self.renew_tuning_mode(other(band)).await?;
        let reading = Command::GetSquelch { band };
        let level = self.ask_for(&reading, |response| match response {
            Response::Squelch { level, .. } => Some(*level),
            _ => None,
        });
        let level = level.await?;
        let same = Command::SetSquelch { band, level };
        let _same = self.ask_now(&same).await?;
        Ok(())
    }

    /// Select the tuning mode of `band` that it has already.
    async fn renew_tuning_mode(&mut self, band: Band) -> Result<(), Error> {
        let mode_in: fn(&Response) -> _ = |response| match response {
            Response::TuningMode { mode, .. } => Some(*mode),
            _ => None,
        };
        let reading = Command::GetTuningMode { band };
        let mode = self.ask_for(&reading, mode_in).await?;
        self.keep_tuned(band).await?;
        let change = Command::SetTuningMode { band, mode };
        let _selected = self.retune(&change, mode_in).await?;
        Ok(())
    }

    /// Whether `band` receives a call or has an open squelch (`BY`).
    pub(super) async fn hears(&mut self, band: Band) -> Result<bool, Error> {
        let reading = Command::GetBusy { band };
        let busy = self.ask_for(&reading, |response| match response {
            Response::Busy { busy, .. } => Some(*busy),
            _ => None,
        });
        busy.await
    }

    /// Whether the radio refuses changes at `moment`, or now when that has passed.
    /// So it has data for `band` that it sends, transmits something else, or is
    /// [blocked](self#a-blocked-radio).
    ///
    /// This sends back the transmit power of the other band. The radio takes that
    /// also while `band` scans or receives a call, and while it hides the other
    /// one. When the other one scans, it refuses that once, and the scan is over.
    /// The squelch level, as in [`Self::transmits_at`], would not do: when that of
    /// the band with the data comes at the end of a received call, the radio keeps
    /// all data that follows.
    async fn refuses_power_at(&mut self, band: Band, moment: Instant) -> Result<bool, Error> {
        let band = other(band);
        let reading = Command::GetPowerLevel { band };
        let level = self.ask_for(&reading, |response| match response {
            Response::PowerLevel { level, .. } => Some(*level),
            _ => None,
        });
        let level = level.await?;
        sleep_until(moment).await;
        let change = Command::SetPowerLevel { band, level };
        let response = self.ask_now(&change).await?;
        Ok(matches!(response, Response::NotAvailable))
    }
}
