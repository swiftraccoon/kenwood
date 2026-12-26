//! The gateway between the radio and the Internet.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

use aprs::{AprsData, AprsError, AprsFrameHeader, AprsMessage, MessageKind};
use aprs_is::{
    AprsIsLine, AprsIsLineError, AprsIsUplinkLine, IGateFormatError, IGateMessaging,
    is_internet_marker,
};
use ax25_codec::{Ax25Address, Ax25Header, Ax25Packet, CommandResponse, MAX_INFORMATION_LEN, Ssid};
use thiserror::Error;

use crate::heard::{HeardStations, WhenFull};

/// How many stations each memory of a gateway has room for. A server that sends
/// all packets of the world names more than this within an hour.
const MAX_STATIONS: NonZeroUsize = NonZeroUsize::new(10_000).unwrap();

/// When a gateway transmits a message from the Internet.
///
/// The rules of APRS-IS leave these values to the operator of the gateway, so
/// there is no default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IGateRules {
    /// How many digipeaters may stand between the receiver of the message and the
    /// gateway. With 0, the gateway has to hear the receiver directly.
    pub max_digipeaters: u8,
    /// How long ago the receiver was heard on the radio, at the longest. At most
    /// one hour.
    pub receiver_heard_within: Duration,
    /// For how long the sender was not heard on the radio, at the shortest. A
    /// sender that is on the radio itself needs no gateway.
    pub sender_not_heard_for: Duration,
    /// For how long the receiver was not heard on the Internet, at the shortest. A
    /// receiver that is there gets the message without the radio.
    pub receiver_not_online_for: Duration,
}

/// A time in [`IGateRules`] with which a gateway cannot work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum IGateRulesError {
    /// [`IGateRules::receiver_heard_within`] is zero or longer than one hour.
    #[error("the time within which a receiver was heard must be at most one hour, not {0:?}")]
    ReceiverHeardWithin(Duration),
    /// [`IGateRules::sender_not_heard_for`] is zero.
    #[error("the time for which a sender was not heard must be longer than zero")]
    SenderNotHeardFor,
    /// [`IGateRules::receiver_not_online_for`] is zero.
    #[error("the time for which a receiver was not on the Internet must be longer than zero")]
    ReceiverNotOnlineFor,
}

/// Why a line from the Internet is not transmitted.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum NotTransmitted {
    /// The gateway was made with [`IGate::receive_only`].
    #[error("the gateway does not transmit")]
    ReceiveOnly,
    /// The line is no packet, for example a comment of the server.
    #[error("the line is no packet: {0}")]
    NoPacket(#[source] AprsIsLineError),
    /// The packet cannot be read.
    #[error("the packet cannot be read: {0}")]
    Unreadable(#[source] AprsError),
    /// The packet is no message to a station, and no position that follows one.
    #[error("the packet is no message to a station and no position that follows one")]
    NoMessage,
    /// The message is for the gateway itself.
    ///
    /// The program can show it. The acknowledgement goes to the Internet too.
    #[error("the message is for this gateway")]
    ForThisGateway,
    /// The path forbids it ([`AprsIsLine::blocks_gating_to_rf`]).
    #[error("the path of the packet forbids it")]
    PathForbidsIt,
    /// The receiver was not heard on the radio, or too long ago or too far away.
    #[error("the receiver is not near on the radio")]
    ReceiverNotNear,
    /// The receiver was heard on the Internet a short time ago.
    #[error("the receiver is on the Internet")]
    ReceiverOnline,
    /// The sender was heard on the radio a short time ago.
    #[error("the sender is on the radio itself")]
    SenderOnRadio,
    /// The packet would have more than [`MAX_INFORMATION_LEN`] bytes of
    /// information.
    #[error("the packet would have {0} bytes, and {MAX_INFORMATION_LEN} are allowed")]
    TooLong(usize),
}

/// The rules of a gateway between the radio and the servers of APRS-IS, an
/// `IGate`.
///
/// It decides which packets go to the other side, and writes them for that
/// side. It has no connection and no clock: the program gives it all packets of
/// both sides with the time.
///
/// ```
/// use std::time::{Duration, Instant};
///
/// use aprs::{AprsFrameHeader, standard_path};
/// use aprs_station::{IGate, IGateRules};
/// use ax25_codec::Ax25Packet;
///
/// let header = AprsFrameHeader::new("N0CALL-10".parse()?, "APZ001".parse()?, standard_path());
/// let rules = IGateRules {
///     max_digipeaters: 1,
///     receiver_heard_within: Duration::from_mins(30),
///     sender_not_heard_for: Duration::from_mins(10),
///     receiver_not_online_for: Duration::from_mins(10),
/// };
/// let mut gateway = IGate::new(header, rules)?;
///
/// let heard = Ax25Packet::from_text(b"W1AW-3>APZ001:>On the radio")?;
/// let line = gateway.pass_to_internet(&heard, Instant::now())?;
/// assert_eq!(
///     line.as_bytes(),
///     b"W1AW-3>APZ001,qAR,N0CALL-10:>On the radio\r\n",
/// );
///
/// let line = "N0TEST-WX>APRS,TCPIP*,qAC,T2TEST::W1AW-3   :Hello{1";
/// let packet = gateway.pass_to_radio(line, Instant::now())?;
/// assert_eq!(
///     packet.to_string(),
///     "N0CALL-10>APZ001,WIDE1-1,WIDE2-1:}N0TEST-WX>APRS,TCPIP,N0CALL-10*::W1AW-3   :Hello{1",
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # From the radio to the Internet
///
/// Everything goes there that [`AprsIsUplinkLine::gated_from_rf`] allows. `qAR`
/// in the path says that the gateway can pass a message to the station, and
/// `qAO` that it cannot: because it does not transmit, or because the station
/// is too far away for [`IGateRules::max_digipeaters`].
///
/// # From the Internet to the radio
///
/// A message goes out if all of this is true
/// ([rules](https://www.aprs-is.net/IGating.aspx) of APRS-IS):
///
/// - The receiver is near on the radio.
/// - The receiver is not on the Internet.
/// - The sender is not on the radio.
/// - Nothing in the path forbids it.
///
/// [`IGateRules`] says what near, on the radio and on the Internet mean. The
/// same holds for an acknowledgement and a rejection. After each of the three,
/// the next position of its sender goes out as well. Everything else stays off
/// the radio: other positions, weather, bulletins and queries to all stations.
#[derive(Debug)]
pub struct IGate {
    address: Ax25Address,
    /// `None` for a gateway that does not transmit.
    radio: Option<RadioSide>,
}

impl IGate {
    /// Makes a gateway for both directions.
    ///
    /// `header` has the address of the gateway, the name of the program, and the
    /// digipeaters that its packets ask for.
    ///
    /// # Errors
    ///
    /// Returns [`IGateRulesError`] for a time that is not allowed.
    pub fn new(header: AprsFrameHeader, rules: IGateRules) -> Result<Self, IGateRulesError> {
        let heard_within = rules.receiver_heard_within;
        if heard_within.is_zero() || heard_within > Duration::from_hours(1) {
            return Err(IGateRulesError::ReceiverHeardWithin(heard_within));
        }
        if rules.sender_not_heard_for.is_zero() {
            return Err(IGateRulesError::SenderNotHeardFor);
        }
        if rules.receiver_not_online_for.is_zero() {
            return Err(IGateRulesError::ReceiverNotOnlineFor);
        }
        Ok(Self {
            address: header.source().clone(),
            radio: Some(RadioSide::new(header, rules)),
        })
    }

    /// Makes a gateway that only passes packets from the radio to the Internet.
    #[must_use]
    pub const fn receive_only(address: Ax25Address) -> Self {
        Self {
            address,
            radio: None,
        }
    }

    /// Returns the line with which a packet from the radio goes to the Internet,
    /// for
    /// [`AprsIsClient::send_uplink_line`](aprs_is::AprsIsClient::send_uplink_line).
    ///
    /// Call this with every packet that the station receives, also while no server
    /// is connected: the gateway learns from it who is near.
    ///
    /// # Errors
    ///
    /// Returns the rule that keeps the packet off the Internet, or what is wrong
    /// with it. Go on with the next packet.
    pub fn pass_to_internet(
        &mut self,
        packet: &Ax25Packet,
        now: Instant,
    ) -> Result<AprsIsUplinkLine, IGateFormatError> {
        let can_answer = self
            .radio
            .as_mut()
            .is_some_and(|radio| radio.hear(packet, now));
        let messaging = if can_answer {
            IGateMessaging::Bidirectional
        } else {
            IGateMessaging::ReceiveOnly
        };
        AprsIsUplinkLine::gated_from_rf(packet, &self.address, messaging)
    }

    /// Returns the packet with which a line from the Internet goes to the radio,
    /// for [`AprsStation::queue_packet`](crate::AprsStation::queue_packet).
    ///
    /// The line is an [`AprsIsPacket`](aprs_is::AprsIsPacket), or text or bytes.
    /// Its packet goes out inside of one of the gateway (APRS 1.2, chapter 17).
    /// The names of sender and destination stay as they are, also one such as
    /// `N0CALL-WX`, which is no address on the radio.
    ///
    /// Call this with every line of the server: the gateway learns from it who is
    /// on the Internet. It assumes that a packet that it returns is transmitted.
    ///
    /// # Errors
    ///
    /// Returns [`NotTransmitted`] with the reason why the line stays off the radio.
    /// That is so for most lines. Go on with the next one.
    pub fn pass_to_radio(
        &mut self,
        line: impl AsRef<[u8]>,
        now: Instant,
    ) -> Result<Ax25Packet, NotTransmitted> {
        let radio = self.radio.as_mut().ok_or(NotTransmitted::ReceiveOnly)?;
        let line = AprsIsLine::parse(line).map_err(NotTransmitted::NoPacket)?;
        let sender = line.source().as_str();
        if line.is_from_internet() {
            radio.on_internet.record(sender, now);
        }
        let destination = line.destination().as_str();
        let data = AprsData::from_bytes_with_destination(line.information(), destination)
            .map_err(NotTransmitted::Unreadable)?;
        match data {
            AprsData::Message(message) => {
                if message.is_to(&self.address) {
                    return Err(NotTransmitted::ForThisGateway);
                }
                radio.check_message(&line, &message, now)?;
                let packet = radio.wrap(&line)?;
                radio.expect_position(sender, message.addressee().as_str(), now);
                Ok(packet)
            }
            AprsData::Position(_) => {
                radio.check_position(&line, now)?;
                radio.wrap(&line)
            }
            _ => Err(NotTransmitted::NoMessage),
        }
    }
}

/// What a gateway knows to transmit by the rules.
#[derive(Debug)]
struct RadioSide {
    /// That of the packets of the gateway.
    header: AprsFrameHeader,
    max_digipeaters: u8,
    /// Stations that are near on the radio.
    near: HeardStations,
    /// Stations on the radio at any distance, except gateways with a packet from
    /// the Internet.
    on_radio: HeardStations,
    on_internet: HeardStations,
    /// Senders of messages that went out and whose position has not followed.
    positions: HashMap<String, ExpectedPosition>,
}

/// The next position of a sender.
#[derive(Debug)]
struct ExpectedPosition {
    /// Who has got the messages.
    receivers: HashSet<String>,
    since: Instant,
}

impl RadioSide {
    fn new(header: AprsFrameHeader, rules: IGateRules) -> Self {
        let heard = |max_age, when_full| HeardStations::new(MAX_STATIONS, max_age, when_full);
        Self {
            header,
            max_digipeaters: rules.max_digipeaters,
            near: heard(rules.receiver_heard_within, WhenFull::ForgetOldest),
            on_radio: heard(rules.sender_not_heard_for, WhenFull::MatchAll),
            on_internet: heard(rules.receiver_not_online_for, WhenFull::MatchAll),
            positions: HashMap::new(),
        }
    }

    /// Notes who sent a packet on the radio, and returns whether a message can go
    /// back.
    fn hear(&mut self, packet: &Ax25Packet, now: Instant) -> bool {
        let source = packet.header.source.to_string();
        let path = &packet.header.digipeaters;
        let digipeaters = path.iter().filter(|entry| entry.has_repeated).count();
        let is_near = digipeaters <= usize::from(self.max_digipeaters);
        if is_near {
            self.near.record(&source, now);
        }

        let Ok(AprsData::ThirdParty(inner)) = AprsData::from_bytes(packet.information()) else {
            self.on_radio.record(&source, now);
            return is_near;
        };
        // A station that transmits packets from the Internet is a gateway, and so on
        // the Internet itself.
        if inner.path.iter().any(|name| is_internet_marker(name)) {
            self.on_internet.record(&source, now);
        } else {
            self.on_radio.record(&source, now);
        }
        // The sender of the inner packet was not heard.
        false
    }

    fn check_message(
        &self,
        line: &AprsIsLine,
        message: &AprsMessage,
        now: Instant,
    ) -> Result<(), NotTransmitted> {
        if !matches!(message.kind(), MessageKind::Direct | MessageKind::AckRej) {
            return Err(NotTransmitted::NoMessage);
        }
        let receiver = message.addressee().as_str();
        self.check_sender(line, now)?;
        self.check_receiver(receiver, now)
    }

    fn check_position(&mut self, line: &AprsIsLine, now: Instant) -> Result<(), NotTransmitted> {
        // Only the next position goes out. One that is refused below was the next
        // one too, so it is taken here.
        let sender = line.source().as_str().to_ascii_uppercase();
        let expected = self
            .positions
            .remove(&sender)
            .ok_or(NotTransmitted::NoMessage)?;
        self.check_sender(line, now)?;
        expected
            .receivers
            .iter()
            .map(|receiver| self.check_receiver(receiver, now))
            .reduce(Result::or)
            .unwrap_or(Err(NotTransmitted::NoMessage))
    }

    fn check_sender(&self, line: &AprsIsLine, now: Instant) -> Result<(), NotTransmitted> {
        if line.blocks_gating_to_rf() {
            return Err(NotTransmitted::PathForbidsIt);
        }
        if self.on_radio.contains(line.source().as_str(), now) {
            return Err(NotTransmitted::SenderOnRadio);
        }
        Ok(())
    }

    fn check_receiver(&self, receiver: &str, now: Instant) -> Result<(), NotTransmitted> {
        if !self.near.contains(receiver, now) {
            return Err(NotTransmitted::ReceiverNotNear);
        }
        if self.on_internet.contains(receiver, now) {
            return Err(NotTransmitted::ReceiverOnline);
        }
        Ok(())
    }

    /// Notes that a message of `sender` goes out, so that its next position
    /// follows.
    fn expect_position(&mut self, sender: &str, receiver: &str, now: Instant) {
        let expected = self
            .positions
            .entry(sender.to_ascii_uppercase())
            .or_insert_with(|| ExpectedPosition {
                receivers: HashSet::new(),
                since: now,
            });
        let _is_new = expected.receivers.insert(receiver.to_ascii_uppercase());
        expected.since = now;

        if self.positions.len() > MAX_STATIONS.get()
            && let Some(oldest) = self
                .positions
                .iter()
                .min_by_key(|(_, expected)| expected.since)
                .map(|(sender, _)| sender.clone())
        {
            let _forgotten = self.positions.remove(&oldest);
        }
    }

    /// The packet of the gateway that carries a line from the Internet.
    ///
    /// The path of the line does not go out. `TCPIP,IGATE*` in its place keeps
    /// other gateways from sending the packet back to the Internet.
    fn wrap(&self, line: &AprsIsLine) -> Result<Ax25Packet, NotTransmitted> {
        let gateway = self.header.source();
        let (source, destination) = (line.source(), line.destination());
        let mut information = format!("}}{source}>{destination},TCPIP,{gateway}*:").into_bytes();
        information.extend_from_slice(line.information());
        if information.len() > MAX_INFORMATION_LEN {
            return Err(NotTransmitted::TooLong(information.len()));
        }
        let header = Ax25Header {
            source: gateway.clone(),
            destination: Ax25Address {
                callsign: self.header.tocall().clone().into(),
                ssid: Ssid::ZERO,
            },
            digipeaters: self.header.path().clone(),
            command_response: CommandResponse::Command,
        };
        Ok(Ax25Packet::ui(header, information))
    }
}
