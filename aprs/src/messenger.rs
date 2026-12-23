//! Messages that are sent until they are acknowledged.

use std::collections::{HashMap, HashSet};
use std::num::{NonZeroU8, NonZeroU16, NonZeroUsize};
use std::time::{Duration, Instant};

use ax25_codec::Ax25Packet;

use crate::error::AprsError;
use crate::message::{AprsMessage, DirectMessageAddressee, MessageControl};
use crate::reports::AprsFrameHeader;
use crate::text::MessageText;
use crate::units::MessageId;

/// How long [`MessengerConfig::default`] remembers a received message.
pub const INCOMING_DEDUP_WINDOW: Duration = Duration::from_mins(5);

/// How often [`MessengerConfig::default`] sends a message at most, the first
/// transmission included.
pub const MAX_ATTEMPTS: u8 = 5;

/// How long [`MessengerConfig::default`] waits for an acknowledgement before it
/// sends a message again.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(30);

/// The times and limits of an [`AprsMessenger`].
///
/// | Setting | Default |
/// |---|---|
/// | [transmissions](Self::max_attempts) of a message | 5 |
/// | [time](Self::retry_interval) between them | 30 seconds |
/// | [messages](Self::max_pending) that can wait for their acknowledgement | 256 |
/// | [time](Self::incoming_dedup_window) that a received message is remembered | 5 minutes |
/// | [received messages](Self::max_incoming) that are remembered | 1,024 |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessengerConfig {
    max_attempts: NonZeroU8,
    retry_interval: Duration,
    incoming_dedup_window: Duration,
    max_pending: NonZeroU16,
    max_incoming: NonZeroUsize,
}

impl MessengerConfig {
    /// Set how many messages can wait for their acknowledgement, and leave the
    /// rest at its default.
    #[must_use]
    pub const fn new(max_pending: NonZeroU16) -> Self {
        Self {
            max_attempts: const { NonZeroU8::new(MAX_ATTEMPTS).unwrap() },
            retry_interval: RETRY_INTERVAL,
            incoming_dedup_window: INCOMING_DEDUP_WINDOW,
            max_pending,
            max_incoming: const { NonZeroUsize::new(1024).unwrap() },
        }
    }

    /// Set how often a message is sent at most, and how long it waits for its
    /// acknowledgement each time.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidMessengerInterval`] for an interval of zero.
    pub const fn with_retry_policy(
        mut self,
        max_attempts: NonZeroU8,
        retry_interval: Duration,
    ) -> Result<Self, AprsError> {
        if retry_interval.is_zero() {
            return Err(AprsError::InvalidMessengerInterval);
        }
        self.max_attempts = max_attempts;
        self.retry_interval = retry_interval;
        Ok(self)
    }

    /// Set how long received messages are remembered, and how many.
    ///
    /// When that many are remembered, a new one takes the place of the oldest. A
    /// late copy of the oldest is a new message then.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidMessengerInterval`] for a time of zero.
    pub const fn with_incoming_deduplication(
        mut self,
        window: Duration,
        capacity: NonZeroUsize,
    ) -> Result<Self, AprsError> {
        if window.is_zero() {
            return Err(AprsError::InvalidMessengerInterval);
        }
        self.incoming_dedup_window = window;
        self.max_incoming = capacity;
        Ok(self)
    }

    /// Return how often a message is sent at most, the first transmission
    /// included.
    #[must_use]
    pub const fn max_attempts(&self) -> NonZeroU8 {
        self.max_attempts
    }

    /// Return how long a message waits for its acknowledgement before it is sent
    /// again.
    #[must_use]
    pub const fn retry_interval(&self) -> Duration {
        self.retry_interval
    }

    /// Return how long a received message is remembered.
    #[must_use]
    pub const fn incoming_dedup_window(&self) -> Duration {
        self.incoming_dedup_window
    }

    /// Return how many messages can wait for their acknowledgement.
    #[must_use]
    pub const fn max_pending(&self) -> NonZeroU16 {
        self.max_pending
    }

    /// Return how many received messages are remembered.
    #[must_use]
    pub const fn max_incoming(&self) -> NonZeroUsize {
        self.max_incoming
    }

    /// Whether a message may be sent at `now`. One that was never sent has
    /// nothing to wait for, and a clock that went back keeps a message waiting.
    fn is_due(&self, last_sent: Option<Instant>, now: Instant) -> bool {
        last_sent.is_none_or(|last| {
            now.checked_duration_since(last)
                .is_some_and(|elapsed| elapsed >= self.retry_interval)
        })
    }

    /// Whether a received message is still remembered. A clock that went back
    /// keeps it.
    fn remembers(&self, seen_at: Instant, now: Instant) -> bool {
        now.checked_duration_since(seen_at)
            .is_none_or(|elapsed| elapsed < self.incoming_dedup_window)
    }
}

impl Default for MessengerConfig {
    fn default() -> Self {
        Self::new(const { NonZeroU16::new(256).unwrap() })
    }
}

/// A message that waits for its acknowledgement.
#[derive(Debug)]
struct PendingMessage {
    message_id: MessageId,
    addressee: DirectMessageAddressee,
    /// What every attempt sends.
    packet: Ax25Packet,
    attempts: u8,
    last_sent: Option<Instant>,
}

/// Sends messages again until they are acknowledged, and tells new messages
/// from repeated ones.
///
/// It neither transmits nor reads a clock. The program does this:
///
/// 1. It gives each received message to [`Self::process_incoming`]. If the
///    message is for this station and has an ID, the program transmits
///    [`Self::build_ack`] every time, and shows the message once
///    ([`Self::is_new_incoming`]).
/// 2. It transmits what [`Self::packet_to_send`] returns, and then calls
///    [`Self::commit_send`].
/// 3. It reports the messages that [`Self::cleanup_expired`] returns as not
///    delivered.
///
/// [`Self::next_due`] says when to do 2 and 3 again.
///
/// A clock that goes back drops nothing.
///
/// ```
/// use aprs::{AprsFrameHeader, AprsMessage, AprsMessenger, standard_path};
/// use std::time::Instant;
///
/// let header = AprsFrameHeader::new("N0CALL-7".parse()?, "APZ001".parse()?, standard_path());
/// let mut messenger = AprsMessenger::new(header);
/// messenger.queue_message(&"W1AW-3".parse()?, &"Hello".parse()?)?;
///
/// let now = Instant::now();
/// if let Some((id, packet)) = messenger.packet_to_send(now) {
///     assert_eq!(packet.information(), b":W1AW-3   :Hello{1");
///     // Transmit the packet, then:
///     messenger.commit_send(&id, now)?;
/// }
///
/// let answer = AprsMessage::from_bytes(b":N0CALL-7 :ack1")?;
/// assert!(messenger.process_incoming(&"W1AW-3".parse()?, &answer));
/// assert_eq!(messenger.pending_count(), 0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct AprsMessenger {
    /// The addresses of every packet.
    header: AprsFrameHeader,
    pending_messages: Vec<PendingMessage>,
    next_message_id: NonZeroU16,
    /// When a message with an ID came from a station.
    incoming_seen: HashMap<(DirectMessageAddressee, MessageId), Instant>,
    config: MessengerConfig,
}

impl AprsMessenger {
    /// Make a messenger with the default configuration, whose packets have the
    /// addresses in `header`.
    #[must_use]
    pub fn new(header: AprsFrameHeader) -> Self {
        Self::with_config(header, MessengerConfig::default())
    }

    /// Make a messenger with a configuration.
    #[must_use]
    pub fn with_config(header: AprsFrameHeader, config: MessengerConfig) -> Self {
        Self {
            header,
            pending_messages: Vec::new(),
            next_message_id: NonZeroU16::MIN,
            incoming_seen: HashMap::new(),
            config,
        }
    }

    /// Add a message to those that are sent, and return the ID that it gets.
    ///
    /// The IDs count from 1 to 65535 and then start again.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::PendingMessageCapacity`] while as many messages wait
    /// as the configuration allows.
    pub fn queue_message(
        &mut self,
        addressee: &DirectMessageAddressee,
        text: &MessageText,
    ) -> Result<MessageId, AprsError> {
        let capacity = self.config.max_pending;
        if self.pending_messages.len() >= usize::from(capacity.get()) {
            return Err(AprsError::PendingMessageCapacity { capacity });
        }
        let occupied: HashSet<_> = self
            .pending_messages
            .iter()
            .map(|message| &message.message_id)
            .collect();
        let mut available = None;
        for _ in 0..=occupied.len() {
            let candidate = MessageId::from_sequence_number(self.next_message_id);
            self.next_message_id = self
                .next_message_id
                .checked_add(1)
                .unwrap_or(NonZeroU16::MIN);
            if !occupied.contains(&candidate) {
                available = Some(candidate);
                break;
            }
        }
        let message_id = available.ok_or(AprsError::PendingMessageCapacity { capacity })?;

        let packet = self
            .header
            .clone()
            .message(addressee, text, Some(&message_id));

        self.pending_messages.push(PendingMessage {
            message_id: message_id.clone(),
            addressee: addressee.clone(),
            packet,
            attempts: 0,
            last_sent: None,
        });

        Ok(message_id)
    }

    /// Return the ID and the packet of the next message to transmit, or `None`
    /// while none is new or due again.
    ///
    /// The messenger does not count this as a transmission: [`Self::commit_send`]
    /// does. Until then the same packet comes again, also after a transmission
    /// that failed or was cancelled.
    #[must_use]
    pub fn packet_to_send(&self, now: Instant) -> Option<(MessageId, &Ax25Packet)> {
        let max_attempts = self.config.max_attempts.get();
        self.pending_messages
            .iter()
            .find(|message| {
                message.attempts < max_attempts && self.config.is_due(message.last_sent, now)
            })
            .map(|message| (message.message_id.clone(), &message.packet))
    }

    /// Count a transmission of a message at `now`, and return how many there
    /// were.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::UnknownPendingMessage`] for a message that does not
    /// wait for an acknowledgement, [`AprsError::MessageAttemptsExhausted`] for
    /// one that was sent as often as the configuration allows, and
    /// [`AprsError::MessageRetryNotDue`] for one that was sent less than a retry
    /// interval ago. The transmission is not counted then.
    pub fn commit_send(
        &mut self,
        message_id: &MessageId,
        now: Instant,
    ) -> Result<NonZeroU8, AprsError> {
        let msg = self
            .pending_messages
            .iter_mut()
            .find(|m| &m.message_id == message_id)
            .ok_or(AprsError::UnknownPendingMessage)?;
        if msg.attempts >= self.config.max_attempts.get() {
            return Err(AprsError::MessageAttemptsExhausted);
        }
        if !self.config.is_due(msg.last_sent, now) {
            return Err(AprsError::MessageRetryNotDue);
        }
        msg.attempts += 1;
        msg.last_sent = Some(now);
        NonZeroU8::new(msg.attempts).ok_or(AprsError::MessageAttemptsExhausted)
    }

    /// Return whether a message from `source` is new, and remember it.
    ///
    /// It is a repetition while a message with the same ID from the same station
    /// is remembered. One without an ID is always new.
    ///
    /// A program that can be interrupted before it has shown the message asks
    /// [`Self::is_duplicate_incoming`] first, and calls
    /// [`Self::mark_incoming_seen`] when the message is shown.
    pub fn is_new_incoming(
        &mut self,
        source: &DirectMessageAddressee,
        msg: &AprsMessage,
        now: Instant,
    ) -> bool {
        let is_new = !self.is_duplicate_incoming(source, msg, now);
        if is_new {
            self.mark_incoming_seen(source, msg, now);
        }
        is_new
    }

    /// Return whether a message from `source` is a repetition, without
    /// remembering it.
    #[must_use]
    pub fn is_duplicate_incoming(
        &self,
        source: &DirectMessageAddressee,
        msg: &AprsMessage,
        now: Instant,
    ) -> bool {
        let Some(id) = msg.message_id() else {
            return false;
        };
        let key = (source.clone(), id.clone());
        self.incoming_seen
            .get(&key)
            .is_some_and(|seen_at| self.config.remembers(*seen_at, now))
    }

    /// Remember a message from `source` that was received at `now`, and forget
    /// those that are too old. A repetition is remembered from `now` on.
    ///
    /// If as many are remembered as the configuration allows, the oldest is
    /// forgotten for a new one.
    pub fn mark_incoming_seen(
        &mut self,
        source: &DirectMessageAddressee,
        msg: &AprsMessage,
        now: Instant,
    ) {
        let config = self.config;
        self.incoming_seen
            .retain(|_, seen_at| config.remembers(*seen_at, now));
        let Some(id) = msg.message_id() else {
            return;
        };
        let key = (source.clone(), id.clone());
        if let Some(seen_at) = self.incoming_seen.get_mut(&key) {
            *seen_at = now.max(*seen_at);
            return;
        }
        if self.incoming_seen.len() >= config.max_incoming.get() {
            self.forget_oldest_incoming();
        }
        let _seen_at = self.incoming_seen.insert(key, now);
    }

    fn forget_oldest_incoming(&mut self) {
        let oldest = self
            .incoming_seen
            .iter()
            .min_by_key(|(_, seen_at)| **seen_at)
            .map(|(key, _)| key.clone());
        if let Some(oldest) = oldest {
            let _seen_at = self.incoming_seen.remove(&oldest);
        }
    }

    /// Take a message from `source` as the answer to one that waits, and return
    /// whether it was that. The message does not wait any longer then.
    ///
    /// Two kinds of messages answer: [`AprsMessage::control`], and
    /// [`AprsMessage::reply_ack`], which is also a message of its own that the
    /// program shows and acknowledges.
    ///
    /// The answer has to come from the station that the message was sent to, and
    /// go to that of this messenger, both with their SSIDs. The ID alone would
    /// let any station on the channel stop the transmissions.
    pub fn process_incoming(&mut self, source: &DirectMessageAddressee, msg: &AprsMessage) -> bool {
        if !msg.is_to(&self.header.source) {
            return false;
        }
        let control = msg.control();
        let Some(acknowledged) = control
            .as_ref()
            .map(MessageControl::message_id)
            .or_else(|| msg.reply_ack())
        else {
            return false;
        };
        let sender = source.as_str();
        let before = self.pending_messages.len();
        self.pending_messages.retain(|pending| {
            pending.message_id != *acknowledged
                || !pending.addressee.as_str().eq_ignore_ascii_case(sender)
        });
        self.pending_messages.len() < before
    }

    /// Make the packet that acknowledges the message `message_id` of the station
    /// `from`.
    #[must_use]
    pub fn build_ack(&self, from: &DirectMessageAddressee, message_id: &MessageId) -> Ax25Packet {
        let text = MessageText::acknowledgement(message_id);
        self.header.clone().message(from, &text, None)
    }

    /// Make the packet that refuses the message `message_id` of the station
    /// `from`.
    #[must_use]
    pub fn build_rej(&self, from: &DirectMessageAddressee, message_id: &MessageId) -> Ax25Packet {
        let text = MessageText::rejection(message_id);
        self.header.clone().message(from, &text, None)
    }

    /// Give up the messages that were sent as often as the configuration allows
    /// and have no answer a retry interval after the last transmission. Returns
    /// their IDs.
    pub fn cleanup_expired(&mut self, now: Instant) -> Vec<MessageId> {
        let mut expired = Vec::new();
        let config = self.config;
        self.pending_messages.retain(|m| {
            let is_expired =
                m.attempts >= config.max_attempts.get() && config.is_due(m.last_sent, now);
            if is_expired {
                expired.push(m.message_id.clone());
            }
            !is_expired
        });
        expired
    }

    /// Return when [`Self::packet_to_send`] or [`Self::cleanup_expired`] has
    /// something to return again: `now` if it has already, and `None` while no
    /// message waits.
    #[must_use]
    pub fn next_due(&self, now: Instant) -> Option<Instant> {
        self.pending_messages
            .iter()
            .filter_map(|message| {
                message.last_sent.map_or(Some(now), |last| {
                    last.checked_add(self.config.retry_interval)
                })
            })
            .min()
            .map(|due| due.max(now))
    }

    /// Return how many messages wait for their acknowledgement, with those that
    /// were not transmitted yet.
    #[must_use]
    pub const fn pending_count(&self) -> usize {
        self.pending_messages.len()
    }
}

#[cfg(test)]
mod tests {
    use ax25_codec::Ax25Address;

    use super::*;
    use crate::reports::standard_path;
    use crate::units::Tocall;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn parse_msg(bytes: &[u8]) -> Result<AprsMessage, AprsError> {
        AprsMessage::from_bytes(bytes)
    }

    fn test_callsign() -> Ax25Address {
        Ax25Address::new("N0CALL", 0)
            .unwrap_or_else(|_| unreachable!("N0CALL is a valid static test address"))
    }

    fn test_header() -> AprsFrameHeader {
        let tocall =
            Tocall::new("APZ001").unwrap_or_else(|_| unreachable!("APZ001 is a valid tocall"));
        AprsFrameHeader::new(test_callsign(), tocall, standard_path())
    }

    fn test_messenger() -> AprsMessenger {
        AprsMessenger::new(test_header())
    }

    /// Writes the next packet, if there is one, and records the attempt.
    fn send_next(
        messenger: &mut AprsMessenger,
        now: Instant,
    ) -> Result<Option<Ax25Packet>, AprsError> {
        let Some((id, packet)) = messenger.packet_to_send(now) else {
            return Ok(None);
        };
        let packet = packet.clone();
        let _attempt = messenger.commit_send(&id, now)?;
        Ok(Some(packet))
    }

    fn test_addressee(value: &str) -> DirectMessageAddressee {
        DirectMessageAddressee::new(value)
            .unwrap_or_else(|_| unreachable!("test callers provide valid addressees"))
    }

    fn test_text(value: &str) -> MessageText {
        MessageText::new(value)
            .unwrap_or_else(|_| unreachable!("test callers provide valid message text"))
    }

    fn queue_test_message(messenger: &mut AprsMessenger, addressee: &str, text: &str) -> MessageId {
        messenger
            .queue_message(&test_addressee(addressee), &test_text(text))
            .unwrap_or_else(|_| unreachable!("test queues remain within their configured capacity"))
    }

    #[test]
    fn send_message_assigns_incrementing_ids() {
        let mut m = test_messenger();
        let id1 = queue_test_message(&mut m, "W1AW", "Hello");
        let id2 = queue_test_message(&mut m, "W1AW", "World");
        assert_eq!(id1.as_str(), "1");
        assert_eq!(id2.as_str(), "2");
        assert_eq!(m.pending_count(), 2);
    }

    #[test]
    fn a_new_message_gets_a_free_id_and_a_full_queue_is_an_error() -> TestResult {
        let config = MessengerConfig::new(NonZeroU16::new(2).ok_or("pending capacity")?)
            .with_retry_policy(NonZeroU8::new(2).ok_or("attempt count")?, RETRY_INTERVAL)?;
        let mut messenger = AprsMessenger::with_config(test_header(), config);
        let first = messenger.queue_message(&test_addressee("W1AW"), &test_text("one"))?;
        let second = messenger.queue_message(&test_addressee("W1AW"), &test_text("two"))?;
        let rejected = messenger.queue_message(&test_addressee("W1AW"), &test_text("three"));
        assert!(
            matches!(rejected, Err(AprsError::PendingMessageCapacity { capacity }) if capacity.get() == 2)
        );
        assert_eq!(messenger.pending_count(), 2);
        assert_eq!(messenger.next_message_id.get(), 3);
        let removed = messenger.pending_messages.remove(0);
        assert_eq!(removed.message_id, first);
        messenger.next_message_id = NonZeroU16::new(2).ok_or("occupied counter")?;
        let next = messenger.queue_message(&test_addressee("W1AW"), &test_text("three"))?;
        assert_eq!(second.as_str(), "2");
        assert_eq!(next.as_str(), "3");
        Ok(())
    }

    #[test]
    fn a_commit_is_refused_when_nothing_was_to_be_sent() -> TestResult {
        let now = Instant::now();
        let later = now + RETRY_INTERVAL;
        let config = MessengerConfig::new(NonZeroU16::MIN)
            .with_retry_policy(NonZeroU8::new(2).ok_or("attempt count")?, RETRY_INTERVAL)?;
        let mut messenger = AprsMessenger::with_config(test_header(), config);
        let id = messenger.queue_message(&test_addressee("W1AW"), &test_text("hello"))?;
        assert_eq!(messenger.commit_send(&id, later)?.get(), 1);
        assert_eq!(
            messenger.commit_send(&id, now),
            Err(AprsError::MessageRetryNotDue)
        );
        assert_eq!(
            messenger.commit_send(&id, later),
            Err(AprsError::MessageRetryNotDue)
        );
        assert_eq!(messenger.commit_send(&id, later + RETRY_INTERVAL)?.get(), 2);
        assert_eq!(
            messenger.commit_send(&id, later + RETRY_INTERVAL * 2),
            Err(AprsError::MessageAttemptsExhausted)
        );
        assert_eq!(messenger.cleanup_expired(later), Vec::<MessageId>::new());
        assert_eq!(
            messenger.cleanup_expired(later + RETRY_INTERVAL),
            Vec::<MessageId>::new()
        );
        assert_eq!(
            messenger.cleanup_expired(later + RETRY_INTERVAL * 2),
            std::slice::from_ref(&id)
        );
        assert_eq!(
            messenger.commit_send(&id, later),
            Err(AprsError::UnknownPendingMessage)
        );
        Ok(())
    }

    #[test]
    fn a_configuration_has_no_time_of_zero() {
        assert_eq!(
            MessengerConfig::new(NonZeroU16::MIN).with_retry_policy(NonZeroU8::MIN, Duration::ZERO),
            Err(AprsError::InvalidMessengerInterval)
        );
        assert_eq!(
            MessengerConfig::new(NonZeroU16::MIN)
                .with_incoming_deduplication(Duration::ZERO, NonZeroUsize::MIN),
            Err(AprsError::InvalidMessengerInterval)
        );
    }

    #[test]
    fn a_full_memory_forgets_the_oldest_message_for_a_new_one() -> TestResult {
        let capacity = NonZeroUsize::new(2).ok_or("two is nonzero")?;
        let config = MessengerConfig::default()
            .with_incoming_deduplication(INCOMING_DEDUP_WINDOW, capacity)?;
        let mut messenger = AprsMessenger::with_config(test_header(), config);
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let source = test_addressee("W1AW-1");
        let first = parse_msg(b":N0CALL   :first{1")?;
        let second = parse_msg(b":N0CALL   :second{2")?;
        let third = parse_msg(b":N0CALL   :third{3")?;
        assert!(messenger.is_new_incoming(&source, &first, at(0)));
        assert!(messenger.is_new_incoming(&source, &second, at(1)));
        // A copy makes the first message younger than the second.
        messenger.mark_incoming_seen(&source, &first, at(2));

        let without_id = parse_msg(b":N0CALL   :no identifier")?;
        assert!(messenger.is_new_incoming(&source, &without_id, at(3)));
        for (message, name) in [(&first, "first"), (&second, "second")] {
            assert!(
                messenger.is_duplicate_incoming(&source, message, at(3)),
                "a message without an ID takes no place: {name}"
            );
        }

        assert!(messenger.is_new_incoming(&source, &third, at(4)));
        assert!(messenger.is_duplicate_incoming(&source, &first, at(4)));
        assert!(!messenger.is_duplicate_incoming(&source, &second, at(4)));
        assert!(messenger.is_duplicate_incoming(&source, &third, at(4)));
        assert_eq!(messenger.incoming_seen.len(), 2);
        Ok(())
    }

    #[test]
    fn a_repeated_message_is_remembered_longer_also_when_the_clock_goes_back() -> TestResult {
        let mut messenger = test_messenger();
        let earlier = Instant::now();
        let now = earlier + Duration::from_secs(1);
        let repeated_at = now + Duration::from_secs(2);
        let source = test_addressee("W1AW-1");
        let message = parse_msg(b":N0CALL   :first{1")?;
        for time in [now, earlier, repeated_at, earlier] {
            messenger.mark_incoming_seen(&source, &message, time);
        }
        let end = repeated_at + INCOMING_DEDUP_WINDOW;
        let before_end = now + INCOMING_DEDUP_WINDOW;
        assert!(messenger.is_duplicate_incoming(&source, &message, before_end));
        assert!(!messenger.is_duplicate_incoming(&source, &message, end));

        let other = parse_msg(b":N0CALL   :second{2")?;
        messenger.mark_incoming_seen(&source, &other, end);
        assert_eq!(
            messenger.incoming_seen.len(),
            1,
            "the old message leaves the memory"
        );
        Ok(())
    }

    #[test]
    fn messages_and_answers_have_the_header_of_the_messenger() -> TestResult {
        let source = Ax25Address::new("N0CALL", 7)?;
        let header = AprsFrameHeader::new(source, Tocall::new("APTEST")?, standard_path());
        let mut messenger = AprsMessenger::new(header);
        let addressee = DirectMessageAddressee::new("W1AW-3")?;
        let id = messenger.queue_message(&addressee, &MessageText::new("hello")?)?;
        let (_, message) = messenger
            .packet_to_send(Instant::now())
            .ok_or("queued packet must be eligible")?;
        for (packet, text) in [
            (message.clone(), "hello{1"),
            (messenger.build_ack(&addressee, &id), "ack1"),
            (messenger.build_rej(&addressee, &id), "rej1"),
        ] {
            assert_eq!(
                packet.to_string(),
                format!("N0CALL-7>APTEST,WIDE1-1,WIDE2-1::W1AW-3   :{text}"),
                "{text}"
            );
        }
        Ok(())
    }

    #[test]
    fn an_acknowledgement_counts_only_between_the_two_stations() -> TestResult {
        let sender = test_addressee("W1AW-3");
        let mut messenger = AprsMessenger::new(AprsFrameHeader::new(
            "N0CALL-7".parse()?,
            "APZ001".parse()?,
            standard_path(),
        ));
        let id = messenger.queue_message(&test_addressee("W1AW-3"), &test_text("hello"))?;
        let incoming = parse_msg(format!(":N0CALL   :ack{id}").as_bytes())?;
        assert!(
            !messenger.process_incoming(&sender, &incoming),
            "base callsign consumed an SSID-specific acknowledgement"
        );
        let incoming = parse_msg(format!(":N0CALL-7 :ack{id}").as_bytes())?;
        assert!(
            !messenger.process_incoming(&test_addressee("W1AW"), &incoming),
            "different sender SSID consumed the acknowledgement"
        );
        let bulletin = parse_msg(format!(":BLN4ABCDE:ack{id}{{05}}{id}").as_bytes())?;
        assert!(
            !messenger.process_incoming(&sender, &bulletin),
            "bulletin body consumed a pending message"
        );
        assert!(messenger.process_incoming(&sender, &incoming));
        assert_eq!(messenger.pending_count(), 0);
        Ok(())
    }

    #[test]
    fn the_same_id_from_another_ssid_is_a_new_message() -> TestResult {
        let now = Instant::now();
        let mut messenger = test_messenger();
        let message = parse_msg(b":N0CALL   :hello{42")?;
        assert!(messenger.is_new_incoming(&test_addressee("W1AW-1"), &message, now));
        assert!(messenger.is_new_incoming(&test_addressee("W1AW-2"), &message, now));
        assert!(!messenger.is_new_incoming(&test_addressee("W1AW-1"), &message, now));
        Ok(())
    }

    #[test]
    fn a_queued_message_is_the_packet_to_send() -> TestResult {
        let mut m = test_messenger();
        let id = queue_test_message(&mut m, "W1AW", "Test");

        let (message_id, packet) = m
            .packet_to_send(Instant::now())
            .ok_or("expected a packet to send")?;
        assert_eq!(message_id, id, "ID of the queued message");
        let msg = parse_msg(packet.information())?;
        assert_eq!(msg.addressee().as_str(), "W1AW");
        assert_eq!(msg.text(), "Test");
        assert_eq!(msg.message_id().map(MessageId::as_str), Some("1"));
        Ok(())
    }

    #[test]
    fn only_a_commit_counts_as_an_attempt() -> TestResult {
        let t0 = Instant::now();
        let mut m = test_messenger();
        let id = queue_test_message(&mut m, "W1AW", "Test");

        for _ in 0..=MAX_ATTEMPTS {
            assert!(
                m.packet_to_send(t0).is_some(),
                "looking at the packet is no attempt"
            );
        }

        assert_eq!(m.commit_send(&id, t0)?.get(), 1, "the first attempt");
        assert!(
            m.packet_to_send(t0).is_none(),
            "the next attempt waits for the interval"
        );
        Ok(())
    }

    #[test]
    fn duplicate_check_and_mark_are_separate() -> TestResult {
        // A caller that is cancelled between the two gets the message again with
        // its next transmission.
        let t0 = Instant::now();
        let mut m = test_messenger();
        let msg = parse_msg(b":N0CALL   :Hello{7")?;

        assert!(!m.is_duplicate_incoming(&test_addressee("W1AW"), &msg, t0));
        assert!(
            !m.is_duplicate_incoming(&test_addressee("W1AW"), &msg, t0),
            "a check marks nothing"
        );

        m.mark_incoming_seen(&test_addressee("W1AW"), &msg, t0);
        assert!(m.is_duplicate_incoming(&test_addressee("W1AW"), &msg, t0));
        Ok(())
    }

    #[test]
    fn a_clock_that_goes_back_sends_nothing_again() -> TestResult {
        let earlier = Instant::now();
        let t0 = earlier + Duration::from_secs(1);
        let mut messenger = test_messenger();
        let _id = queue_test_message(&mut messenger, "W1AW", "Test");

        assert!(
            send_next(&mut messenger, t0)?.is_some(),
            "a new message is sent at once"
        );
        assert!(
            messenger.packet_to_send(earlier).is_none(),
            "an earlier time does not end the interval"
        );
        Ok(())
    }

    #[test]
    fn process_incoming_ack_removes_pending() -> TestResult {
        let mut m = test_messenger();
        let id = queue_test_message(&mut m, "W1AW", "Hello");
        assert_eq!(m.pending_count(), 1);

        let ack = parse_msg(format!(":N0CALL   :ack{id}").as_bytes())?;
        assert!(m.process_incoming(&test_addressee("W1AW"), &ack));
        assert_eq!(m.pending_count(), 0);
        Ok(())
    }

    #[test]
    fn process_incoming_ack_from_a_third_party_does_not_clear_pending() -> TestResult {
        let mut m = test_messenger();
        let id = queue_test_message(&mut m, "W1AW", "Hello");
        assert_eq!(m.pending_count(), 1);

        let spoofed = parse_msg(format!(":N0CALL   :ack{id}").as_bytes())?;
        assert!(
            !m.process_incoming(&test_addressee("K9XYZ"), &spoofed),
            "an ack from a station we never messaged must not clear the pending message"
        );
        assert_eq!(
            m.pending_count(),
            1,
            "the message must still be pending after a spoofed ack"
        );

        let genuine = parse_msg(format!(":N0CALL   :ack{id}").as_bytes())?;
        assert!(
            m.process_incoming(&test_addressee("w1aw"), &genuine),
            "callsign match is case-insensitive"
        );
        assert_eq!(m.pending_count(), 0);
        Ok(())
    }

    #[test]
    fn process_incoming_reply_ack_from_a_third_party_does_not_clear_pending() -> TestResult {
        let mut m = test_messenger();
        let id = queue_test_message(&mut m, "W1AW", "Hello");

        let spoofed = parse_msg(format!(":N0CALL   :hi{{07}}{id}").as_bytes())?;
        assert!(
            !m.process_incoming(&test_addressee("K9XYZ"), &spoofed),
            "a reply-ack from a third party must not clear the pending message"
        );
        assert_eq!(m.pending_count(), 1);

        let genuine = parse_msg(format!(":N0CALL   :hi{{08}}{id}").as_bytes())?;
        assert!(m.process_incoming(&test_addressee("W1AW"), &genuine));
        assert_eq!(m.pending_count(), 0);
        Ok(())
    }

    #[test]
    fn process_incoming_rej_removes_pending() -> TestResult {
        let mut m = test_messenger();
        let id = queue_test_message(&mut m, "W1AW", "Hello");

        let rej = parse_msg(format!(":N0CALL   :rej{id}").as_bytes())?;
        assert!(m.process_incoming(&test_addressee("W1AW"), &rej));
        assert_eq!(m.pending_count(), 0);
        Ok(())
    }

    #[test]
    fn process_incoming_unrelated_message_returns_false() -> TestResult {
        let mut m = test_messenger();
        let _id = queue_test_message(&mut m, "W1AW", "Hello");

        let unrelated = parse_msg(b":N0CALL   :Just a regular message{42")?;
        assert!(!m.process_incoming(&test_addressee("W1AW"), &unrelated));
        assert_eq!(m.pending_count(), 1);
        Ok(())
    }

    #[test]
    fn cleanup_expired_removes_maxed_messages() -> TestResult {
        let t0 = Instant::now();
        let mut m = test_messenger();
        let id = queue_test_message(&mut m, "W1AW", "Test");

        let mut clock = t0;
        for _ in 0..MAX_ATTEMPTS {
            clock += RETRY_INTERVAL;
            assert!(send_next(&mut m, clock)?.is_some(), "an attempt is left");
        }

        assert_eq!(m.pending_count(), 1, "the last attempt can be answered");
        assert_eq!(m.cleanup_expired(clock), Vec::<MessageId>::new());
        let expired = m.cleanup_expired(clock + RETRY_INTERVAL);
        assert_eq!(expired, vec![id]);
        assert_eq!(m.pending_count(), 0);
        Ok(())
    }

    #[test]
    fn oversized_message_text_is_rejected_before_queueing() {
        let m = test_messenger();
        let long = "x".repeat(100);
        assert!(MessageText::new(&long).is_err());
        assert_eq!(m.pending_count(), 0);
    }

    #[test]
    fn send_message_accepts_boundary_length() {
        let mut m = test_messenger();
        let text = "x".repeat(67);
        let _id = queue_test_message(&mut m, "W1AW", &text);
        assert_eq!(m.pending_count(), 1);
    }

    #[test]
    fn is_new_incoming_dedup_matches_source_msgno() -> TestResult {
        let t0 = Instant::now();
        let mut m = test_messenger();
        let msg = parse_msg(b":N0CALL   :hello{42")?;
        assert!(m.is_new_incoming(&test_addressee("W1AW"), &msg, t0));
        assert!(!m.is_new_incoming(&test_addressee("W1AW"), &msg, t0));
        assert!(m.is_new_incoming(&test_addressee("W2AW"), &msg, t0));
        Ok(())
    }

    #[test]
    fn is_new_incoming_no_id_always_new() -> TestResult {
        let t0 = Instant::now();
        let mut m = test_messenger();
        let msg = parse_msg(b":N0CALL   :hello")?;
        assert!(m.is_new_incoming(&test_addressee("W1AW"), &msg, t0));
        assert!(m.is_new_incoming(&test_addressee("W1AW"), &msg, t0));
        Ok(())
    }

    #[test]
    fn is_new_incoming_expires_stale_entries() -> TestResult {
        let t0 = Instant::now();
        let mut m = test_messenger();
        let msg = parse_msg(b":N0CALL   :hello{42")?;
        assert!(m.is_new_incoming(&test_addressee("W1AW"), &msg, t0));
        let later = t0 + INCOMING_DEDUP_WINDOW + Duration::from_secs(1);
        assert!(m.is_new_incoming(&test_addressee("W1AW"), &msg, later));
        Ok(())
    }

    #[test]
    fn a_clock_that_goes_back_forgets_no_message() -> TestResult {
        let earlier = Instant::now();
        let t0 = earlier + Duration::from_secs(1);
        let mut messenger = test_messenger();
        let message = parse_msg(b":N0CALL   :hello{42")?;

        messenger.mark_incoming_seen(&test_addressee("W1AW"), &message, t0);
        assert!(messenger.is_duplicate_incoming(&test_addressee("W1AW"), &message, earlier));

        messenger.mark_incoming_seen(&test_addressee("W1AW"), &message, earlier);
        let inside_window_offset = INCOMING_DEDUP_WINDOW
            .checked_sub(Duration::from_secs(1))
            .ok_or("incoming dedup window must exceed one second")?;
        let still_inside_original_window = t0
            .checked_add(inside_window_offset)
            .ok_or("test instant must support the dedup-window offset")?;
        assert!(messenger.is_duplicate_incoming(
            &test_addressee("W1AW"),
            &message,
            still_inside_original_window,
        ));
        Ok(())
    }

    #[test]
    fn process_incoming_ignores_false_positive_message() -> TestResult {
        let mut m = test_messenger();
        let _id = queue_test_message(&mut m, "W1AW", "Hello");

        let false_ack = parse_msg(b":N0CALL   :acknowledge receipt")?;
        assert!(!m.process_incoming(&test_addressee("W1AW"), &false_ack));
        assert_eq!(m.pending_count(), 1);
        Ok(())
    }

    #[test]
    fn process_incoming_reply_ack_clears_pending() -> TestResult {
        let mut m = test_messenger();
        let id = queue_test_message(&mut m, "W1AW", "ping");
        assert_eq!(id.as_str(), "1");
        assert_eq!(m.pending_count(), 1);

        // The message 05, with the acknowledgement of the message 1.
        let reply_ack = parse_msg(format!(":N0CALL   :hi{{05}}{id}").as_bytes())?;
        assert!(
            m.process_incoming(&test_addressee("W1AW"), &reply_ack),
            "reply-ack should clear the matching pending message",
        );
        assert_eq!(m.pending_count(), 0);
        Ok(())
    }

    #[test]
    fn process_incoming_reply_ack_message_is_still_new_incoming() -> TestResult {
        let t0 = Instant::now();
        let mut m = test_messenger();
        let id = queue_test_message(&mut m, "W1AW", "ping");

        let reply_ack = parse_msg(format!(":N0CALL   :hi{{05}}{id}").as_bytes())?;
        assert!(
            m.is_new_incoming(&test_addressee("W1AW"), &reply_ack, t0),
            "reply-ack message id 05 must be surfaced as a new incoming",
        );
        assert!(m.process_incoming(&test_addressee("W1AW"), &reply_ack));
        assert_eq!(m.pending_count(), 0);
        assert!(!m.is_new_incoming(&test_addressee("W1AW"), &reply_ack, t0));
        Ok(())
    }

    #[test]
    fn process_incoming_reply_ack_no_match_does_not_panic() -> TestResult {
        let t0 = Instant::now();
        let mut m = test_messenger();
        let _id = queue_test_message(&mut m, "W1AW", "ping");

        let reply_ack = parse_msg(b":N0CALL   :unrelated{07}99")?;
        assert!(
            !m.process_incoming(&test_addressee("W1AW"), &reply_ack),
            "reply-ack with no matching pending clears nothing",
        );
        assert_eq!(m.pending_count(), 1);
        assert!(
            m.is_new_incoming(&test_addressee("W1AW"), &reply_ack, t0),
            "non-matching reply-ack message is still surfaced as new incoming",
        );
        Ok(())
    }

    #[test]
    fn a_name_that_is_no_radio_address_can_answer() -> TestResult {
        let t0 = Instant::now();
        let mut m = test_messenger();
        let sender = test_addressee("n0call-WX");
        let _id = queue_test_message(&mut m, "n0call-WX", "ping");

        let answer = parse_msg(b":N0CALL   :hi{05}1")?;
        assert!(m.process_incoming(&sender, &answer), "it answers");
        assert!(m.is_new_incoming(&sender, &answer, t0), "the first copy");
        assert!(!m.is_new_incoming(&sender, &answer, t0), "the second copy");
        Ok(())
    }

    #[test]
    fn a_message_is_due_at_once_and_after_each_interval() -> TestResult {
        let t0 = Instant::now();
        let after = |seconds| t0 + Duration::from_secs(seconds);
        let config = MessengerConfig::default()
            .with_retry_policy(NonZeroU8::new(2).ok_or("zero")?, Duration::from_secs(30))?;
        let mut m = AprsMessenger::with_config(test_header(), config);
        assert_eq!(m.next_due(t0), None, "nothing waits");

        let first = queue_test_message(&mut m, "W1AW", "one");
        assert_eq!(m.next_due(t0), Some(t0), "a new message is due at once");
        let _attempt = m.commit_send(&first, t0)?;
        assert_eq!(m.next_due(after(1)), Some(after(30)), "the next attempt");

        let second = queue_test_message(&mut m, "W1AW", "two");
        assert_eq!(m.next_due(after(1)), Some(after(1)), "another new message");
        let _attempt = m.commit_send(&second, after(10))?;
        assert_eq!(m.next_due(after(10)), Some(after(30)), "the earlier one");
        assert_eq!(m.next_due(after(35)), Some(after(35)), "it is overdue");

        let _attempt = m.commit_send(&first, after(30))?;
        let _attempt = m.commit_send(&second, after(40))?;
        assert_eq!(m.next_due(after(41)), Some(after(60)), "it is given up");
        assert_eq!(m.cleanup_expired(after(60)), [first], "at that time");
        assert_eq!(m.next_due(after(60)), Some(after(70)), "the other one");
        assert_eq!(m.cleanup_expired(after(70)), [second], "at that time");
        assert_eq!(m.next_due(after(70)), None, "nothing waits any longer");
        Ok(())
    }

    #[test]
    fn a_message_is_sent_at_once_and_again_after_the_interval() -> TestResult {
        let t0 = Instant::now();
        let mut m = test_messenger();
        let _id = queue_test_message(&mut m, "W1AW", "ping");

        let first = send_next(&mut m, t0)?;
        assert!(first.is_some(), "a new message has nothing to wait for");
        for early in [t0, t0 + Duration::from_millis(1)] {
            assert!(
                m.packet_to_send(early).is_none(),
                "the interval is not over"
            );
        }
        assert_eq!(
            send_next(&mut m, t0 + RETRY_INTERVAL)?,
            first,
            "the same packet is sent again"
        );
        Ok(())
    }

    #[test]
    fn message_id_wraps_around_skipping_zero() {
        let mut m = test_messenger();
        m.next_message_id = NonZeroU16::MAX;
        let id1 = queue_test_message(&mut m, "W1AW", "A");
        assert_eq!(id1.as_str(), u16::MAX.to_string());
        let id2 = queue_test_message(&mut m, "W1AW", "B");
        assert_eq!(id2.as_str(), "1");
    }
}
