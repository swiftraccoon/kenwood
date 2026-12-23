//! What a station does with packets and with the time. It has no port and reads
//! no clock.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use aprs::{
    AprsData, AprsError, AprsMessage, AprsMessenger, AprsQuery, DigiAction, Digipeater,
    DirectMessageAddressee, Heading, MessageId, MessageText, PositionReport, SmartBeaconing, Speed,
    StationList,
};
use ax25_codec::{Ax25Address, Ax25Packet};
use kiss_link::Received;
use nmea_codec::Position;

use crate::config::StationConfig;
use crate::event::StationEvent;
use crate::station::StationError;

/// The time between two messages. A modem takes packets faster than it
/// transmits them, and drops those that find no room.
const MESSAGE_SPACING: Duration = Duration::from_secs(1);

/// How long a message without a number is taken for a copy of the same one.
/// Copies come through digipeaters, which use this time as well.
const COPY_WINDOW: Duration = Duration::from_secs(30);

/// The state of a station.
#[derive(Debug)]
pub(crate) struct Engine {
    config: StationConfig,
    /// `None` for a station that only receives.
    messenger: Option<AprsMessenger>,
    stations: StationList,
    beaconing: SmartBeaconing,
    /// Messages without a number, and when each came.
    unnumbered: Vec<(DirectMessageAddressee, AprsMessage, Instant)>,
    /// Packets to send once, in this order.
    queue: VecDeque<Outgoing>,
    /// What the port has taken and may not have sent yet.
    sending: Option<Sending>,
    events: VecDeque<StationEvent>,
    /// Before this, no other message is sent.
    next_message: Option<Instant>,
}

/// A packet that is sent once.
#[derive(Debug)]
struct Outgoing {
    packet: Ax25Packet,
    /// The event for the time when it was sent.
    event: Option<StationEvent>,
}

/// Where a packet comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Sending {
    /// It is the first one of the queue.
    Queued,
    /// It is this message.
    Message(MessageId),
}

impl Engine {
    pub(crate) fn new(config: StationConfig) -> Self {
        Self {
            messenger: config
                .header
                .clone()
                .map(|header| AprsMessenger::with_config(header, config.messages)),
            stations: StationList::new(config.max_stations, config.station_timeout),
            beaconing: SmartBeaconing::new(config.smart_beaconing.clone()),
            unnumbered: Vec::new(),
            queue: VecDeque::new(),
            sending: None,
            events: VecDeque::new(),
            next_message: None,
            config,
        }
    }

    pub(crate) const fn config(&self) -> &StationConfig {
        &self.config
    }

    pub(crate) const fn stations(&self) -> &StationList {
        &self.stations
    }

    pub(crate) fn waiting_messages(&self) -> usize {
        self.messenger
            .as_ref()
            .map_or(0, AprsMessenger::pending_count)
    }

    pub(crate) const fn set_query_position(&mut self, position: Option<Position>) {
        self.config.query_position = position;
    }

    pub(crate) fn next_event(&mut self) -> Option<StationEvent> {
        self.events.pop_front()
    }

    // What the program sends.

    pub(crate) fn queue_message(
        &mut self,
        to: &DirectMessageAddressee,
        text: &MessageText,
    ) -> Result<MessageId, StationError> {
        let limit = self.config.messages.max_pending();
        let messenger = self.messenger.as_mut().ok_or(StationError::ReceiveOnly)?;
        messenger
            .queue_message(to, text)
            .map_err(|_full| StationError::TooManyMessages(limit))
    }

    pub(crate) fn queue_packet(
        &mut self,
        packet: Ax25Packet,
        now: Instant,
    ) -> Result<(), StationError> {
        if self.messenger.is_none() {
            return Err(StationError::ReceiveOnly);
        }
        let is_own_position = self.is_own(&packet.header.source)
            && matches!(read_data(&packet), Ok(AprsData::Position(_)));
        if is_own_position {
            self.beaconing.beacon_sent(now);
        }
        self.send_once(packet, None);
        Ok(())
    }

    pub(crate) fn queue_position(
        &mut self,
        position: Position,
        now: Instant,
    ) -> Result<(), StationError> {
        let packet = self.position_report(position)?;
        self.queue_packet(packet, now)
    }

    pub(crate) fn update_motion(
        &mut self,
        speed: Speed,
        heading: Option<Heading>,
        position: Position,
        now: Instant,
    ) -> Result<bool, StationError> {
        let packet = self.position_report(position)?;
        if self.config.query_position.is_some() {
            self.config.query_position = Some(position);
        }
        let is_due = self.beaconing.should_beacon(speed, heading, now);
        if is_due {
            self.send_once(packet, None);
            self.beaconing.beacon_sent_with(speed, heading, now);
        }
        Ok(is_due)
    }

    /// Forgets the packets that wait, for a station that goes on later.
    pub(crate) fn pause(&mut self) {
        self.queue.clear();
        self.sending = None;
    }

    /// Goes on after a pause. What waited for the digipeater is too old by now.
    pub(crate) fn resume(&mut self, now: Instant) {
        if let Some(digipeater) = &mut self.config.digipeater {
            let _too_old = digipeater.drain_ready_viscous(now);
        }
    }

    // What the port sends.

    pub(crate) const fn is_sending(&self) -> bool {
        self.sending.is_some()
    }

    /// The next packet to send, if there is one now.
    pub(crate) fn packet_to_send(&self, now: Instant) -> Option<(Sending, &Ax25Packet)> {
        if let Some(first) = self.queue.front() {
            return Some((Sending::Queued, &first.packet));
        }
        if self.next_message.is_some_and(|at| now < at) {
            return None;
        }
        let (id, packet) = self.messenger.as_ref()?.packet_to_send(now)?;
        Some((Sending::Message(id), packet))
    }

    /// Notes that the port has taken a packet of [`Self::packet_to_send`].
    pub(crate) fn begin(&mut self, packet: Sending) {
        self.sending = Some(packet);
    }

    /// Notes that the port has sent this packet.
    pub(crate) fn sent(&mut self, now: Instant) {
        match self.sending.take() {
            Some(Sending::Queued) => {
                let sent = self.queue.pop_front();
                self.events.extend(sent.and_then(|sent| sent.event));
            }
            Some(Sending::Message(id)) => {
                let Some(messenger) = &mut self.messenger else {
                    return;
                };
                if let Ok(times) = messenger.commit_send(&id, now) {
                    self.next_message = now.checked_add(MESSAGE_SPACING);
                    self.events.push_back(StationEvent::MessageSent {
                        id,
                        times: times.get(),
                    });
                }
            }
            None => {}
        }
    }

    // What the time brings.

    /// Does what is due at `now`.
    pub(crate) fn advance(&mut self, now: Instant) {
        self.stations.purge_expired(now);
        if let Some(messenger) = &mut self.messenger {
            let given_up = messenger.cleanup_expired(now);
            self.events
                .extend(given_up.into_iter().map(StationEvent::MessageGivenUp));
        }
        if let Some(digipeater) = &mut self.config.digipeater {
            for packet in digipeater.drain_ready_viscous(now) {
                self.relay(packet);
            }
        }
    }

    /// When [`Self::advance`] or [`Self::packet_to_send`] has something to do
    /// again, if no packet comes before.
    pub(crate) fn next_due(&self, now: Instant) -> Option<Instant> {
        let messenger = self.messenger.as_ref();
        let message = messenger
            .and_then(|messenger| messenger.next_due(now))
            .map(|due| self.next_message.map_or(due, |at| at.max(due)));
        let relay = self
            .config
            .digipeater
            .as_ref()
            .and_then(Digipeater::next_due);
        [message, relay, self.stations.next_expiry()]
            .into_iter()
            .flatten()
            .min()
    }

    // What comes in.

    /// Takes something that came at `now`.
    pub(crate) fn receive(&mut self, received: Received, now: Instant) {
        let packet = match received {
            Received::Packet(packet) => packet,
            Received::NoPacket(other) => {
                self.events.push_back(StationEvent::NoPacket(other));
                return;
            }
        };
        let data = read_data(&packet);
        if let Ok(data) = &data {
            let header = &packet.header;
            let _entry = self
                .stations
                .update(&header.source, data, &header.digipeaters, now);
        }
        let relayed = self.digipeat(&packet, now);
        let message = data
            .as_ref()
            .ok()
            .and_then(|data| message_in(&packet.header.source, data))
            .filter(|(_, message)| self.is_for_this_station(message));

        self.events
            .push_back(StationEvent::PacketReceived { packet, data });
        match relayed {
            Some(DigiAction::Relay { modified_packet }) => self.relay(modified_packet),
            Some(DigiAction::CapacityExceeded { queue }) => {
                self.events.push_back(StationEvent::DigipeaterFull(queue));
            }
            _ => {}
        }
        if let Some((from, message)) = message {
            self.receive_message(from, message, now);
        }
    }

    /// Offers a packet to the digipeater, whose address can be another one than
    /// that of the station. It does not get the packets of the station.
    fn digipeat(&mut self, packet: &Ax25Packet, now: Instant) -> Option<DigiAction> {
        if self.messenger.is_none() || self.is_own(&packet.header.source) {
            return None;
        }
        let digipeater = self.config.digipeater.as_mut()?;
        Some(digipeater.process(packet, now))
    }

    fn relay(&mut self, packet: Ax25Packet) {
        let event = StationEvent::PacketRelayed(packet.clone());
        self.send_once(packet, Some(event));
    }

    /// Takes a message to this station.
    fn receive_message(
        &mut self,
        from: DirectMessageAddressee,
        message: AprsMessage,
        now: Instant,
    ) {
        let Some(messenger) = &mut self.messenger else {
            return;
        };
        let answers = messenger.process_incoming(&from, &message);
        if let Some(control) = message.control() {
            // One for a message that does not wait makes no event.
            if answers {
                let id = control.message_id().clone();
                self.events.push_back(if control.is_ack() {
                    StationEvent::MessageDelivered(id)
                } else {
                    StationEvent::MessageRejected(id)
                });
            }
            return;
        }

        let is_copy = if message.message_id().is_some() {
            let is_copy = messenger.is_duplicate_incoming(&from, &message, now);
            messenger.mark_incoming_seen(&from, &message, now);
            is_copy
        } else {
            self.is_unnumbered_copy(&from, &message, now)
        };
        self.acknowledge(&from, &message);
        let delivered = message.reply_ack().filter(|_| answers).cloned();
        if !is_copy {
            let answer = (message.query() == Some(AprsQuery::Position))
                .then_some(self.config.query_position)
                .flatten()
                .and_then(|position| self.position_report(position).ok());
            if let Some(answer) = answer {
                self.send_once(answer, Some(StationEvent::QueryAnswered { to: from }));
            } else {
                self.events
                    .push_back(StationEvent::MessageReceived { from, message });
            }
        }
        self.events
            .extend(delivered.map(StationEvent::MessageDelivered));
    }

    /// Whether the same message came a short time ago. Notes it if not.
    fn is_unnumbered_copy(
        &mut self,
        from: &DirectMessageAddressee,
        message: &AprsMessage,
        now: Instant,
    ) -> bool {
        self.unnumbered
            .retain(|(_, _, heard)| now.saturating_duration_since(*heard) < COPY_WINDOW);
        let is_copy = self
            .unnumbered
            .iter()
            .any(|(sender, earlier, _)| sender == from && earlier == message);
        if !is_copy {
            self.unnumbered.push((from.clone(), message.clone(), now));
        }
        is_copy
    }

    /// Acknowledges a message that has a number.
    fn acknowledge(&mut self, from: &DirectMessageAddressee, message: &AprsMessage) {
        if self.config.acknowledge
            && let Some(messenger) = &self.messenger
            && let Some(id) = message.message_id()
        {
            let packet = messenger.build_ack(from, id);
            self.send_once(packet, None);
        }
    }

    // Parts of the above.

    fn send_once(&mut self, packet: Ax25Packet, event: Option<StationEvent>) {
        self.queue.push_back(Outgoing { packet, event });
    }

    fn is_own(&self, address: &Ax25Address) -> bool {
        self.config
            .header
            .as_ref()
            .is_some_and(|header| header.source() == address)
    }

    fn is_for_this_station(&self, message: &AprsMessage) -> bool {
        self.config
            .header
            .as_ref()
            .is_some_and(|header| message.is_to(header.source()))
    }

    fn position_report(&self, position: Position) -> Result<Ax25Packet, StationError> {
        let header = self.config.header.clone();
        let report = PositionReport {
            position,
            symbol: self.config.symbol,
            comment: self.config.comment.clone(),
        };
        Ok(header
            .ok_or(StationError::ReceiveOnly)?
            .position_report(&report))
    }
}

/// Reads what an APRS packet says. Any other packet is not read.
fn read_data(packet: &Ax25Packet) -> Result<AprsData, AprsError> {
    if !packet.is_ui_without_layer_3() {
        return Err(AprsError::InvalidFormat);
    }
    AprsData::from_bytes_with_destination(
        packet.information(),
        packet.header.destination.callsign.as_str(),
    )
}

/// The message in a packet of `source` and who wrote it. A gateway puts a
/// message from the Internet into a packet of its own.
fn message_in(
    source: &Ax25Address,
    data: &AprsData,
) -> Option<(DirectMessageAddressee, AprsMessage)> {
    match data {
        AprsData::Message(message) => Some((source.try_into().ok()?, message.clone())),
        AprsData::ThirdParty(inner) => {
            let source = inner.source.parse().ok()?;
            let message = AprsMessage::from_bytes(&inner.information).ok()?;
            Some((source, message))
        }
        _ => None,
    }
}
