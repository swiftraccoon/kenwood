//! The station: the engine with a port and a clock.

use std::fmt;
use std::num::NonZeroU16;
use std::time::Instant;

use aprs::{DirectMessageAddressee, Heading, MessageId, MessageText, Speed, StationList};
use ax25_codec::Ax25Packet;
use kiss_link::PacketPort;
use nmea_codec::Position;
use thiserror::Error;

use crate::config::StationConfig;
use crate::engine::Engine;
use crate::event::StationEvent;

/// Why a station does not take something to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum StationError {
    /// The station has no address, because [`StationConfig::header`] is not set.
    #[error("the station has no address, so it only receives")]
    ReceiveOnly,
    /// This many messages wait for their acknowledgement, and
    /// [`StationConfig::messages`] allows no more.
    #[error("{0} messages already wait for their acknowledgement")]
    TooManyMessages(NonZeroU16),
}

/// An APRS station at a modem.
///
/// ```no_run
/// use aprs_station::{AprsStation, StationConfig, StationEvent};
/// use kenwood_transport::SerialTransport;
/// use kiss_link::KissLink;
///
/// # async fn example(serial: SerialTransport) -> Result<(), Box<dyn std::error::Error>> {
/// let config = StationConfig::new("N0CALL-9".parse()?, "APZ001".parse()?);
/// let mut station = AprsStation::new(KissLink::new(serial), config);
///
/// let hello = station.queue_message(&"W1AW-3".parse()?, &"Hello".parse()?)?;
/// loop {
///     match station.next_event().await? {
///         StationEvent::MessageDelivered(id) if id == hello => break,
///         StationEvent::MessageReceived { from, message } => {
///             println!("{from}: {}", message.text());
///         }
///         _ => {}
///     }
/// }
/// # Ok(())
/// # }
/// ```
///
/// Only [`next_event`](Self::next_event) and [`flush`](Self::flush) use the
/// modem. The methods whose names begin with `queue` return at once, and what
/// they send goes out with the next call of one of these two.
///
/// # Dropped calls
///
/// Both can be dropped at any time, for example by `tokio::select!`. The modem
/// still gets every packet whole, once and in order, and no event is lost.
pub struct AprsStation<P: PacketPort> {
    port: P,
    engine: Engine,
    /// An error of the port that waits until all events are returned.
    failure: Option<P::Error>,
}

/// Shows how many stations the list has and how many messages wait.
impl<P: PacketPort> fmt::Debug for AprsStation<P> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AprsStation")
            .field("stations", &self.stations().len())
            .field("waiting_messages", &self.waiting_messages())
            .finish_non_exhaustive()
    }
}

impl<P: PacketPort> AprsStation<P> {
    /// Makes a station. This sends nothing.
    #[must_use]
    pub fn new(port: P, config: StationConfig) -> Self {
        Self {
            port,
            engine: Engine::new(config),
            failure: None,
        }
    }

    /// Waits until a packet comes or the station has done something, however long
    /// that takes, and says what it was.
    ///
    /// Call this in a loop. While it waits, the station
    ///
    /// - sends what is queued,
    /// - sends a message again when it is time for it, until it is acknowledged,
    /// - acknowledges the messages that come,
    /// - passes packets on as a digipeater,
    /// - keeps the list of [`stations`](Self::stations).
    ///
    /// Two messages go out at least a second apart, since a modem drops what it
    /// has no room for. When this returns, the acknowledgement and the relay of a
    /// packet that it reports are sent.
    ///
    /// # Errors
    ///
    /// Returns the error of the port when the connection has failed. No more
    /// packets come then; [`pause`](Self::pause) lets the station go on with
    /// another connection. A damaged frame is no error, but
    /// [`StationEvent::NoPacket`].
    pub async fn next_event(&mut self) -> Result<StationEvent, P::Error> {
        loop {
            if self.failure.is_none() {
                self.failure = self.send().await.err();
            }
            if let Some(event) = self.engine.next_event() {
                return Ok(event);
            }
            if let Some(error) = self.failure.take() {
                return Err(error);
            }
            let received = match self.engine.next_due(now()) {
                Some(due) => tokio::time::timeout_at(due.into(), self.port.receive())
                    .await
                    .ok(),
                None => Some(self.port.receive().await),
            };
            if let Some(received) = received {
                self.engine.receive(received?, now());
            }
        }
    }

    /// Waits until the modem has everything that is due now, without receiving.
    ///
    /// `next_event` does the same before it waits for a packet. This is for a
    /// program that sends something and ends.
    ///
    /// # Errors
    ///
    /// Returns the error of the port when the connection has failed.
    pub async fn flush(&mut self) -> Result<(), P::Error> {
        match self.failure.take() {
            Some(error) => Err(error),
            None => self.send().await,
        }
    }

    /// Sends a message until it is acknowledged, and returns the ID that its events
    /// have.
    ///
    /// By default the station sends it up to five times, 30 seconds apart
    /// ([`StationConfig::messages`]). The last event for it is
    /// [`MessageDelivered`](StationEvent::MessageDelivered),
    /// [`MessageRejected`](StationEvent::MessageRejected) or
    /// [`MessageGivenUp`](StationEvent::MessageGivenUp).
    ///
    /// # Errors
    ///
    /// Returns [`StationError::ReceiveOnly`] for a station without an address, and
    /// [`StationError::TooManyMessages`] while too many others wait, by default
    /// 256.
    pub fn queue_message(
        &mut self,
        to: &DirectMessageAddressee,
        text: &MessageText,
    ) -> Result<MessageId, StationError> {
        self.engine.queue_message(to, text)
    }

    /// Sends the position of the station once, with the symbol and the comment of
    /// the configuration.
    ///
    /// ```no_run
    /// use nmea_codec::Position;
    ///
    /// # fn example<P: kiss_link::PacketPort>(
    /// #     station: &mut aprs_station::AprsStation<P>,
    /// # ) -> Result<(), Box<dyn std::error::Error>> {
    /// station.queue_position(Position::new(35.25, -97.75)?)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`StationError::ReceiveOnly`] for a station without an address.
    pub fn queue_position(&mut self, position: Position) -> Result<(), StationError> {
        self.engine.queue_position(position, now())
    }

    /// Sends a packet once, as it is.
    ///
    /// [`AprsFrameHeader`](aprs::AprsFrameHeader) and
    /// [`MiceReport`](aprs::MiceReport) make packets of all kinds:
    ///
    /// ```no_run
    /// # fn example<P: kiss_link::PacketPort>(
    /// #     station: &mut aprs_station::AprsStation<P>,
    /// # ) -> Result<(), Box<dyn std::error::Error>> {
    /// use aprs::{AprsFrameHeader, standard_path};
    ///
    /// let header = AprsFrameHeader::new("N0CALL-9".parse()?, "APZ001".parse()?, standard_path());
    /// station.queue_packet(header.status(&"Listening on 144.39 MHz".parse()?))?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`StationError::ReceiveOnly`] for a station without an address.
    pub fn queue_packet(&mut self, packet: Ax25Packet) -> Result<(), StationError> {
        self.engine.queue_packet(packet, now())
    }

    /// Tells the station where it is and how it moves. Returns whether it is time
    /// to send the position, which the station then does.
    ///
    /// Call this with every position of a GPS receiver, with `None` for a heading
    /// that it does not know. The first position goes out. After that the speed, a
    /// turn and the time since the last position decide, as
    /// [`SmartBeaconing`](aprs::SmartBeaconing) describes. A position that the
    /// program sends otherwise counts as well.
    ///
    /// If [`StationConfig::query_position`] is set, this replaces it.
    ///
    /// # Errors
    ///
    /// Returns [`StationError::ReceiveOnly`] for a station without an address.
    pub fn update_motion(
        &mut self,
        speed: Speed,
        heading: Option<Heading>,
        position: Position,
    ) -> Result<bool, StationError> {
        self.engine.update_motion(speed, heading, position, now())
    }

    /// Changes [`StationConfig::query_position`].
    pub const fn set_query_position(&mut self, position: Option<Position>) {
        self.engine.set_query_position(position);
    }

    /// Returns the stations that were heard on the radio.
    ///
    /// [`next_event`](Self::next_event) keeps the list. The entry of a station
    /// includes the packet of the last event.
    #[must_use]
    pub const fn stations(&self) -> &StationList {
        self.engine.stations()
    }

    /// Returns how many messages wait for their acknowledgement, with those that
    /// were not sent yet.
    #[must_use]
    pub fn waiting_messages(&self) -> usize {
        self.engine.waiting_messages()
    }

    /// Returns the configuration, with the changes since the start.
    #[must_use]
    pub const fn config(&self) -> &StationConfig {
        self.engine.config()
    }

    /// Ends the station and returns the port. What still waits is not sent: call
    /// [`flush`](Self::flush) before.
    #[must_use]
    pub fn into_port(self) -> P {
        self.port
    }

    /// Returns the port, and the rest of the station to go on with later.
    ///
    /// Use this when the connection has failed, or to do something else with the
    /// radio for a moment:
    ///
    /// ```
    /// use aprs_station::{AprsStation, StationConfig};
    /// use kenwood_transport::MockTransport;
    /// use kiss_link::KissLink;
    ///
    /// let link = KissLink::new(MockTransport::new());
    /// let station = AprsStation::new(link, StationConfig::default());
    ///
    /// let (link, paused) = station.pause();
    /// drop(link);
    /// // Later, with the same connection or another one:
    /// let link = KissLink::new(MockTransport::new());
    /// let station = paused.resume(link);
    /// # drop(station);
    /// ```
    ///
    /// The messages that wait for their acknowledgement stay, and so do the list of
    /// stations, the events and the memory of what was received. Other packets that
    /// still wait are not sent: call [`flush`](Self::flush) before.
    #[must_use]
    pub fn pause(self) -> (P, PausedStation) {
        let Self {
            port, mut engine, ..
        } = self;
        engine.pause();
        (port, PausedStation { engine })
    }

    /// Sends what is due.
    async fn send(&mut self) -> Result<(), P::Error> {
        loop {
            if !self.engine.is_sending() {
                let now = now();
                self.engine.advance(now);
                let Some((what, packet)) = self.engine.packet_to_send(now) else {
                    return Ok(());
                };
                self.port.queue_packet(packet)?;
                self.engine.begin(what);
            }
            self.port.flush().await?;
            self.engine.sent(now());
        }
    }
}

/// A station without a port, from [`AprsStation::pause`].
#[derive(Debug)]
pub struct PausedStation {
    engine: Engine,
}

impl PausedStation {
    /// Goes on with a port, the earlier one or another.
    ///
    /// Messages that have become due go out with the next call of
    /// [`AprsStation::next_event`].
    #[must_use]
    pub fn resume<P: PacketPort>(self, port: P) -> AprsStation<P> {
        let Self { mut engine } = self;
        engine.resume(now());
        AprsStation {
            port,
            engine,
            failure: None,
        }
    }
}

/// The time by Tokio's clock, which a test can stop.
fn now() -> Instant {
    tokio::time::Instant::now().into_std()
}
