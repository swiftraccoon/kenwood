//! Which received packets a digipeater repeats, and with which path.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

use ax25_codec::{Ax25Address, Ax25Packet, Callsign, DigipeaterPath, RouteEntry, Ssid};
use checked_newtype::checked_text_traits;
use thiserror::Error;

use crate::error::AprsError;

/// What is wrong with a [`DigipeaterAlias`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DigipeaterAliasError {
    /// It is empty.
    #[error("alias base must not be empty")]
    Empty,
    /// A byte is no ASCII letter or digit.
    #[error("invalid alias byte {byte:#04x} at index {index}")]
    InvalidByte {
        /// Where the byte is, counted from 0.
        index: usize,
        /// The byte.
        byte: u8,
    },
    /// It is no callsign.
    #[error("invalid AX.25 alias base: {0}")]
    Callsign(#[source] ax25_codec::Ax25Error),
    /// It has more than five characters.
    #[error("alias base must contain at most five bytes (got {bytes})")]
    TooLong {
        /// How many there are.
        bytes: usize,
    },
}

/// A name that stands in the path of a packet in place of a callsign, and to
/// which many digipeaters answer: `WIDE` in `WIDE2-1`.
///
/// The digit behind the name says how many digipeaters shall repeat the packet,
/// 1 to 7, and the SSID how many of them are left. The first digipeater makes
/// `WIDE2-1` of `WIDE2-2`, and the second one uses it up. The digit can be
/// missing: `CA-2`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DigipeaterAlias(Callsign);

impl DigipeaterAlias {
    /// The most characters that an alias can have, one less than a callsign.
    pub const MAX_LEN: usize = Callsign::MAX_LEN - 1;

    /// Make an alias of one to five letters and digits, without the number of
    /// digipeaters. Lowercase letters become uppercase.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidDigipeaterAlias`] for any other text.
    pub fn new(value: &str) -> Result<Self, AprsError> {
        Self::validate(value)?;
        Self::try_from(value.to_owned())
    }

    fn validate(candidate: &str) -> Result<(), AprsError> {
        if candidate.is_empty() {
            return Err(AprsError::InvalidDigipeaterAlias(
                DigipeaterAliasError::Empty,
            ));
        }
        if candidate.len() > Self::MAX_LEN {
            return Err(AprsError::InvalidDigipeaterAlias(
                DigipeaterAliasError::TooLong {
                    bytes: candidate.len(),
                },
            ));
        }
        if let Some((index, byte)) = candidate
            .bytes()
            .enumerate()
            .find(|(_, byte)| !byte.is_ascii_alphanumeric())
        {
            return Err(AprsError::InvalidDigipeaterAlias(
                DigipeaterAliasError::InvalidByte { index, byte },
            ));
        }
        Ok(())
    }

    /// Return the alias as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Return the alias as a callsign.
    #[must_use]
    pub const fn as_callsign(&self) -> &Callsign {
        &self.0
    }
}

checked_text_traits!(DigipeaterAlias, AprsError);

impl TryFrom<String> for DigipeaterAlias {
    type Error = AprsError;
    fn try_from(mut value: String) -> Result<Self, Self::Error> {
        Self::validate(&value)?;
        value.make_ascii_uppercase();
        Callsign::try_from(value).map(Self).map_err(|source| {
            AprsError::InvalidDigipeaterAlias(DigipeaterAliasError::Callsign(source))
        })
    }
}

impl From<DigipeaterAlias> for String {
    fn from(alias: DigipeaterAlias) -> Self {
        alias.0.into()
    }
}

/// The path entries to which a digipeater answers, in the three ways that the
/// TH-D75 has too.
///
/// The first entry of a path that is not used yet decides, and the fields are
/// tried in this order. The digipeater `N1GATE` makes of it:
///
/// | Field | Entry | Becomes |
/// |---|---|---|
/// | `uidigipeat` | `WIDE1-1` | `N1GATE*` |
/// | `uiflood` | `CA2-2` | `CA2-1` |
/// | `uitrace` | `WIDE2-2` | `N1GATE*,WIDE2-1` |
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DigipeaterAliases {
    /// Whole addresses that the own one replaces.
    pub uidigipeat: Vec<Ax25Address>,
    /// A name of which one hop is taken off.
    pub uiflood: Option<DigipeaterAlias>,
    /// A name of which one hop is taken off, with the own address in front of
    /// it. A path with eight entries has no room for that: the packet is not
    /// repeated.
    pub uitrace: Option<DigipeaterAlias>,
}

/// How many packets a [`Digipeater`] can have in its memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DigipeaterLimits {
    /// The packets that it remembers, with those that wait: 1,024 by default.
    pub dedup_entries: NonZeroUsize,
    /// The packets that wait for the
    /// [viscous delay](Digipeater::with_viscous_delay): 128 by default.
    pub pending_relays: NonZeroUsize,
}

impl Default for DigipeaterLimits {
    fn default() -> Self {
        Self {
            dedup_entries: const { NonZeroUsize::new(1024).unwrap() },
            pending_relays: const { NonZeroUsize::new(128).unwrap() },
        }
    }
}

/// Which of the [`DigipeaterLimits`] is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DigipeaterQueue {
    /// That of the packets that it remembers.
    Dedup,
    /// That of the packets that wait for the viscous delay.
    Viscous,
}

impl std::fmt::Display for DigipeaterQueue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Dedup => "memory",
            Self::Viscous => "queue",
        })
    }
}

/// What a digipeater does with a received packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DigiAction {
    /// It would repeat the packet, but has no room for one more.
    CapacityExceeded {
        /// The limit that is reached.
        queue: DigipeaterQueue,
    },
    /// Nothing: the first unused entry of the path is not for it.
    Drop,
    /// It waits for the [viscous delay](Digipeater::with_viscous_delay). Then
    /// [`Digipeater::drain_ready_viscous`] returns the packet, unless another
    /// digipeater was faster.
    Wait,
    /// Nothing: the packet is no APRS packet
    /// ([`Ax25Packet::is_ui_without_layer_3`]).
    NotUiFrame,
    /// Nothing: the packet comes from this digipeater or has been through it.
    LoopDetected,
    /// Nothing: the packet was repeated a short time ago, by this digipeater, or
    /// during the viscous delay by another one.
    Duplicate,
    /// It repeats the packet.
    Relay {
        /// The packet to transmit, with its new path.
        modified_packet: Ax25Packet,
    },
}

/// A digipeater: it decides which received packets are repeated and with which
/// path, and remembers them.
///
/// Its address and aliases are all that it needs. The rest has these defaults:
///
/// | Setting | Default |
/// |---|---|
/// | [time](Self::with_dedup_ttl) in which it repeats a packet only once | 30 seconds |
/// | [time](Self::with_viscous_delay) that it waits for other digipeaters | none |
/// | [size](Self::with_limits) of its memory | 1,024 packets, of which 128 can wait |
///
/// ```
/// use aprs::{DigiAction, Digipeater, DigipeaterAliases};
/// use ax25_codec::Ax25Packet;
/// use std::time::Instant;
///
/// let aliases = DigipeaterAliases {
///     uidigipeat: vec!["WIDE1-1".parse()?],
///     uitrace: Some("WIDE".parse()?),
///     ..DigipeaterAliases::default()
/// };
/// let mut digipeater = Digipeater::new("N1GATE".parse()?, aliases);
/// let packet = Ax25Packet::from_text(b"N0CALL-7>APZ001,WIDE1-1,WIDE2-1:>Mobile")?;
/// let now = Instant::now();
///
/// let DigiAction::Relay { modified_packet } = digipeater.process(&packet, now) else {
///     return Err("not repeated".into());
/// };
/// assert_eq!(modified_packet.to_string(), "N0CALL-7>APZ001,N1GATE*,WIDE2-1:>Mobile");
/// assert_eq!(digipeater.process(&packet, now), DigiAction::Duplicate);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct Digipeater {
    address: Ax25Address,
    aliases: DigipeaterAliases,
    dedup_ttl: Duration,
    viscous_delay: Duration,
    limits: DigipeaterLimits,
    /// When each packet was repeated, by its [identity](hash_packet_identity).
    dedup_cache: HashMap<u64, Instant>,
    /// When `dedup_cache` was last freed from old entries.
    last_prune: Option<Instant>,
    /// The packets that wait for the viscous delay, in the order in which they
    /// came.
    waiting: Vec<WaitingPacket>,
}

#[derive(Debug, Clone)]
struct WaitingPacket {
    /// Its [identity](hash_packet_identity).
    hash: u64,
    received_at: Instant,
    /// The packet to transmit, with its new path.
    packet: Ax25Packet,
}

impl Digipeater {
    /// Make a digipeater with this address, which answers to `aliases`.
    #[must_use]
    pub fn new(address: Ax25Address, aliases: DigipeaterAliases) -> Self {
        Self {
            address,
            aliases,
            // Other APRS digipeaters use the same time.
            dedup_ttl: Duration::from_secs(30),
            viscous_delay: Duration::ZERO,
            limits: DigipeaterLimits::default(),
            dedup_cache: HashMap::new(),
            last_prune: None,
            waiting: Vec::new(),
        }
    }

    /// Set how long it does not repeat the same packet again. With zero it
    /// repeats every copy.
    ///
    /// Two packets are the same if their source, destination and information
    /// are. Their paths do not matter.
    #[must_use]
    pub const fn with_dedup_ttl(mut self, dedup_ttl: Duration) -> Self {
        self.dedup_ttl = dedup_ttl;
        self
    }

    /// Set the viscous delay: how long it waits for others before it repeats a
    /// packet.
    ///
    /// If the packet is heard again in this time, another digipeater was faster
    /// and this one stays silent. Otherwise [`Self::drain_ready_viscous`]
    /// returns the packet. Without a delay, [`Self::process`] returns it at
    /// once.
    #[must_use]
    pub const fn with_viscous_delay(mut self, viscous_delay: Duration) -> Self {
        self.viscous_delay = viscous_delay;
        self
    }

    /// Set how many packets it can have in its memory. It repeats no packet that
    /// it has no room for.
    #[must_use]
    pub const fn with_limits(mut self, limits: DigipeaterLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Decide what to do with a packet that was received at `now`.
    ///
    /// A packet that is returned to be transmitted counts as repeated from now
    /// on, so keep it until it is transmitted.
    pub fn process(&mut self, packet: &Ax25Packet, now: Instant) -> DigiAction {
        if !packet.is_ui_without_layer_3() {
            return DigiAction::NotUiFrame;
        }

        let path = &packet.header.digipeaters;
        let was_here = path
            .iter()
            .any(|entry| entry.has_repeated && entry.address == self.address);
        if was_here || packet.header.source == self.address {
            return DigiAction::LoopDetected;
        }

        self.prune_dedup(now);
        let hash = hash_packet_identity(packet);
        if self.dedup_cache.get(&hash).is_some_and(|&t| {
            now.checked_duration_since(t)
                .is_none_or(|elapsed| elapsed < self.dedup_ttl)
        }) {
            return DigiAction::Duplicate;
        }

        // The packet waits here and is heard again: another digipeater was
        // faster.
        if let Some(index) = self.waiting.iter().position(|waiting| waiting.hash == hash) {
            drop(self.waiting.remove(index));
            self.remember(hash, now);
            return DigiAction::Duplicate;
        }

        let Some(path) = self.relayed_path(path) else {
            return DigiAction::Drop;
        };
        let mut modified_packet = packet.clone();
        modified_packet.header.digipeaters = path;
        self.record_relay(modified_packet, hash, now)
    }

    /// Return when [`Self::drain_ready_viscous`] has a packet to transmit, or
    /// `None` while none waits.
    #[must_use]
    pub fn next_due(&self) -> Option<Instant> {
        self.waiting
            .iter()
            .filter_map(|waiting| waiting.received_at.checked_add(self.viscous_delay))
            .min()
    }

    /// Return the packets to transmit whose viscous delay is over, in the order
    /// in which they came. [`Self::next_due`] says when there is one.
    ///
    /// The packets count as repeated from now on, so keep each one until it is
    /// transmitted.
    ///
    /// ```
    /// use aprs::{DigiAction, Digipeater, DigipeaterAliases};
    /// use ax25_codec::Ax25Packet;
    /// use std::time::{Duration, Instant};
    ///
    /// let aliases = DigipeaterAliases {
    ///     uitrace: Some("WIDE".parse()?),
    ///     ..DigipeaterAliases::default()
    /// };
    /// let delay = Duration::from_secs(5);
    /// let mut digipeater =
    ///     Digipeater::new("N1GATE".parse()?, aliases).with_viscous_delay(delay);
    /// let packet = Ax25Packet::from_text(b"N0CALL-7>APZ001,WIDE2-2:>Mobile")?;
    /// let now = Instant::now();
    ///
    /// assert_eq!(digipeater.process(&packet, now), DigiAction::Wait);
    /// assert_eq!(digipeater.next_due(), Some(now + delay));
    /// let ready = digipeater.drain_ready_viscous(now + delay);
    /// let [packet] = ready.as_slice() else {
    ///     return Err("not one packet".into());
    /// };
    /// assert_eq!(packet.to_string(), "N0CALL-7>APZ001,N1GATE*,WIDE2-1:>Mobile");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn drain_ready_viscous(&mut self, now: Instant) -> Vec<Ax25Packet> {
        self.prune_dedup(now);
        let delay = self.viscous_delay;
        let ready: Vec<_> = self
            .waiting
            .extract_if(.., |waiting| {
                now.checked_duration_since(waiting.received_at)
                    .is_some_and(|elapsed| elapsed >= delay)
            })
            .collect();
        ready
            .into_iter()
            .map(|waiting| {
                self.remember(waiting.hash, now);
                waiting.packet
            })
            .collect()
    }

    /// The new path of a packet, or `None` when it is not repeated.
    /// [`DigipeaterAliases`] says what happens to it.
    fn relayed_path(&self, path: &DigipeaterPath) -> Option<DigipeaterPath> {
        let index = path.iter().position(|entry| !entry.has_repeated)?;
        let mut path = path.clone();
        let entry = path.get_mut(index)?;
        let own_entry = RouteEntry {
            address: self.address.clone(),
            has_repeated: true,
        };
        if self.aliases.uidigipeat.contains(&entry.address) {
            *entry = own_entry;
            return Some(path);
        }

        let is_alias = |alias: &Option<DigipeaterAlias>| {
            alias
                .as_ref()
                .is_some_and(|alias| matches_new_n_alias(&entry.address.callsign, alias))
        };
        let floods = is_alias(&self.aliases.uiflood);
        let traces = !floods && is_alias(&self.aliases.uitrace);
        if entry.address.ssid == Ssid::ZERO || !(floods || traces) {
            return None;
        }
        entry.address.ssid = entry.address.ssid.saturating_decrement();
        entry.has_repeated = entry.address.ssid == Ssid::ZERO;
        if traces {
            path.try_insert(index, own_entry).ok()?;
        }
        Some(path)
    }

    /// Remember a packet and return it, or keep it for the viscous delay.
    fn record_relay(&mut self, modified_packet: Ax25Packet, hash: u64, now: Instant) -> DigiAction {
        let waits = !self.viscous_delay.is_zero();
        if waits && self.waiting.len() >= self.limits.pending_relays.get() {
            return DigiAction::CapacityExceeded {
                queue: DigipeaterQueue::Viscous,
            };
        }
        if (waits || !self.dedup_ttl.is_zero()) && !self.has_dedup_capacity(now) {
            return DigiAction::CapacityExceeded {
                queue: DigipeaterQueue::Dedup,
            };
        }
        if waits {
            self.waiting.push(WaitingPacket {
                hash,
                received_at: now,
                packet: modified_packet,
            });
            return DigiAction::Wait;
        }
        self.remember(hash, now);
        DigiAction::Relay { modified_packet }
    }

    fn remember(&mut self, hash: u64, now: Instant) {
        if !self.dedup_ttl.is_zero() {
            let _previous = self.dedup_cache.insert(hash, now);
        }
    }

    fn has_dedup_capacity(&mut self, now: Instant) -> bool {
        if self.remembered() >= self.limits.dedup_entries.get() {
            self.last_prune = None;
            self.prune_dedup(now);
        }
        self.remembered() < self.limits.dedup_entries.get()
    }

    /// How many packets are in memory, with those that wait.
    fn remembered(&self) -> usize {
        self.dedup_cache.len() + self.waiting.len()
    }

    /// Free the memory of the packets that are too old, at most once in every
    /// `dedup_ttl`. [`Self::process`] looks at the age itself.
    fn prune_dedup(&mut self, now: Instant) {
        let ttl = self.dedup_ttl;
        let due = self
            .last_prune
            .is_none_or(|last| now.checked_duration_since(last).is_none_or(|d| d >= ttl));
        if !due {
            return;
        }
        self.dedup_cache.retain(|_, t| {
            now.checked_duration_since(*t)
                .is_none_or(|elapsed| elapsed < ttl)
        });
        self.last_prune = Some(now);
    }
}

/// A hash of what makes two packets the same: source, destination and
/// information.
fn hash_packet_identity(packet: &Ax25Packet) -> u64 {
    let mut hasher = DefaultHasher::new();
    let header = &packet.header;
    (&header.source, &header.destination, packet.information()).hash(&mut hasher);
    hasher.finish()
}

/// Whether a callsign in a path is `base`, alone or with a digit from 1 to 7.
fn matches_new_n_alias(callsign: &Callsign, base: &DigipeaterAlias) -> bool {
    callsign
        .as_str()
        .strip_prefix(base.as_str())
        .is_some_and(|requested| matches!(requested.as_bytes(), [] | [b'1'..=b'7']))
}

#[cfg(test)]
mod tests {
    use ax25_codec::{Ax25Control, Ax25Pid};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// `MYDIGI`, which answers to `WIDE1-1`, `CA` and `WIDE`.
    fn digipeater() -> Result<Digipeater, Box<dyn std::error::Error>> {
        answering_to("WIDE1-1", "CA", "WIDE")
    }

    /// `MYDIGI` with these aliases. An empty text stands for none.
    fn answering_to(
        uidigipeat: &str,
        uiflood: &str,
        uitrace: &str,
    ) -> Result<Digipeater, Box<dyn std::error::Error>> {
        let alias = |name: &str| (!name.is_empty()).then(|| name.parse()).transpose();
        let addresses: DigipeaterPath = uidigipeat.parse()?;
        let aliases = DigipeaterAliases {
            uidigipeat: addresses.into_iter().map(|entry| entry.address).collect(),
            uiflood: alias(uiflood)?,
            uitrace: alias(uitrace)?,
        };
        Ok(Digipeater::new("MYDIGI".parse()?, aliases))
    }

    /// A packet with this path and text, as a station receives it.
    fn heard(path: &str, text: &str) -> Result<Ax25Packet, Box<dyn std::error::Error>> {
        let comma = if path.is_empty() { "" } else { "," };
        let packet =
            Ax25Packet::from_text(format!("N0CALL-7>APK005{comma}{path}:>{text}").as_bytes())?;
        Ok(Ax25Packet::from_bytes(&packet.to_bytes())?)
    }

    /// What `MYDIGI` transmits for a packet with this path, if anything.
    fn relayed(digipeater: &mut Digipeater, path: &str) -> Result<Option<String>, String> {
        let packet = heard(path, "test").map_err(|error| error.to_string())?;
        match digipeater.process(&packet, Instant::now()) {
            DigiAction::Relay { modified_packet } => Ok(Some(modified_packet.to_string())),
            DigiAction::Drop => Ok(None),
            other => Err(format!("{other:?}")),
        }
    }

    fn limits(
        dedup_entries: usize,
        pending_relays: usize,
    ) -> Result<DigipeaterLimits, &'static str> {
        Ok(DigipeaterLimits {
            dedup_entries: NonZeroUsize::new(dedup_entries).ok_or("zero")?,
            pending_relays: NonZeroUsize::new(pending_relays).ok_or("zero")?,
        })
    }

    const fn is_relay(action: &DigiAction) -> bool {
        matches!(action, DigiAction::Relay { .. })
    }

    const FULL_MEMORY: DigiAction = DigiAction::CapacityExceeded {
        queue: DigipeaterQueue::Dedup,
    };

    const NO_PACKETS: [Ax25Packet; 0] = [];

    #[test]
    fn the_first_unused_entry_of_the_path_decides() -> TestResult {
        for (path, expected) in [
            // A whole address.
            ("WIDE1-1,WIDE2-1", Some("MYDIGI*,WIDE2-1")),
            ("N1ABC*,WIDE1-1", Some("N1ABC*,MYDIGI*")),
            ("WIDE1-1,MYDIGI", Some("MYDIGI*,MYDIGI")),
            ("WIDE1-1*", None),
            ("RELAY", None),
            ("", None),
            // One hop less.
            ("N1ABC*,CA-3", Some("N1ABC*,CA-2")),
            ("CA7-3", Some("CA7-2")),
            ("CA-1", Some("CA*")),
            ("CA", None),
            // The own address and one hop less.
            ("WIDE-3", Some("MYDIGI*,WIDE-2")),
            ("WIDE2-2", Some("MYDIGI*,WIDE2-1")),
            ("WIDE-1", Some("MYDIGI*,WIDE*")),
            ("WIDE7-1", Some("MYDIGI*,WIDE7*")),
            ("WIDE1*,WIDE2-1", Some("WIDE1*,MYDIGI*,WIDE2*")),
            // The digit behind the name is 1 to 7.
            ("WIDE12-2", None),
            ("WIDE0-2", None),
            ("WIDE8-2", None),
            // Eight entries leave no room for one more.
            ("A1A,A2A,A3A,A4A,A5A,A6A,A7A*,WIDE-2", None),
            (
                "A1A,A2A,A3A,A4A,A5A,A6A*,WIDE-2",
                Some("A1A*,A2A*,A3A*,A4A*,A5A*,A6A*,MYDIGI*,WIDE-1"),
            ),
        ] {
            assert_eq!(
                relayed(&mut digipeater()?, path)?,
                expected.map(|path| format!("N0CALL-7>APK005,{path}:>test")),
                "{path}"
            );
        }
        Ok(())
    }

    #[test]
    fn the_first_alias_that_matches_an_entry_handles_it() -> TestResult {
        for (uidigipeat, uiflood, uitrace, path, expected) in [
            ("", "WIDE", "CA", "WIDE-2", Some("WIDE-1")),
            ("", "CA", "WIDE", "WIDE-2", Some("MYDIGI*,WIDE-1")),
            ("", "WIDE", "WIDE", "WIDE-2", Some("WIDE-1")),
            ("WIDE-2", "WIDE", "WIDE", "WIDE-2", Some("MYDIGI*")),
            ("RELAY,WIDE1-1", "", "", "WIDE1-1", Some("MYDIGI*")),
            ("WIDE1-1", "", "", "WIDE1-2", None),
            ("", "CA", "GATE", "WIDE2-2", None),
        ] {
            let mut digipeater = answering_to(uidigipeat, uiflood, uitrace)?;
            assert_eq!(
                relayed(&mut digipeater, path)?,
                expected.map(|path| format!("N0CALL-7>APK005,{path}:>test")),
                "{path} with {:?}",
                digipeater.aliases
            );
        }
        Ok(())
    }

    #[test]
    fn a_packet_that_was_here_or_comes_from_here_is_a_loop() -> TestResult {
        let now = Instant::now();
        for (packet, is_loop) in [
            ("N0CALL-7>APK005,MYDIGI*,WIDE2-1:>test", true),
            ("N0CALL-7>APK005,MYDIGI-1*,WIDE2-1:>test", false),
            ("MYDIGI>APK005,WIDE1-1:>test", true),
            ("MYDIGI>APK005,N1ABC*,WIDE2-1:>test", true),
            ("MYDIGI-1>APK005,WIDE1-1:>test", false),
        ] {
            let heard = Ax25Packet::from_text(packet.as_bytes())?;
            let action = digipeater()?.process(&heard, now);
            assert_eq!(action == DigiAction::LoopDetected, is_loop, "{packet}");
            assert_eq!(is_relay(&action), !is_loop, "{packet}");
        }
        Ok(())
    }

    #[test]
    fn only_a_ui_frame_without_layer_3_is_repeated() -> TestResult {
        let now = Instant::now();
        let heard = heard("WIDE1-1", "test")?;
        for (control, protocol, is_repeated) in [
            (0x03, Some(Ax25Pid::NoLayer3), true),
            (0x13, Some(Ax25Pid::NoLayer3), true),
            (0x03, Some(Ax25Pid::Ip), false),
            (0x01, None, false),
        ] {
            let packet = Ax25Packet::new(
                heard.header.clone(),
                Ax25Control::from(control),
                protocol,
                Vec::new(),
            )?;
            match digipeater()?.process(&packet, now) {
                DigiAction::Relay { modified_packet } if is_repeated => {
                    assert_eq!(modified_packet.control_byte(), control, "{packet}");
                }
                action => {
                    assert_eq!(action, DigiAction::NotUiFrame, "{packet}");
                    assert!(!is_repeated, "{packet}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_packet_is_repeated_once_in_30_seconds() -> TestResult {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut digipeater = digipeater()?;
        let packet = heard("WIDE1-1", "test")?;
        assert!(is_relay(&digipeater.process(&packet, start)));
        for path in ["WIDE1-1", "WIDE2-1", "N1ABC*,WIDE1-1"] {
            assert_eq!(
                digipeater.process(&heard(path, "test")?, after(29)),
                DigiAction::Duplicate,
                "the path {path} makes no other packet"
            );
        }
        let other = heard("WIDE1-1", "another text")?;
        assert!(is_relay(&digipeater.process(&other, after(29))));
        assert!(is_relay(&digipeater.process(&packet, after(30))));
        Ok(())
    }

    #[test]
    fn without_a_time_every_copy_is_repeated() -> TestResult {
        let now = Instant::now();
        let mut digipeater = digipeater()?.with_dedup_ttl(Duration::ZERO);
        let packet = heard("WIDE1-1", "test")?;
        for _ in 0..3 {
            assert!(is_relay(&digipeater.process(&packet, now)));
        }
        assert_eq!(digipeater.remembered(), 0);
        Ok(())
    }

    #[test]
    fn a_clock_that_goes_back_forgets_no_packet() -> TestResult {
        let earlier = Instant::now();
        let later = earlier + Duration::from_secs(10);
        let mut digipeater = digipeater()?;
        let packet = heard("WIDE1-1", "test")?;
        assert!(is_relay(&digipeater.process(&packet, later)));
        assert_eq!(digipeater.process(&packet, earlier), DigiAction::Duplicate);
        Ok(())
    }

    #[test]
    fn a_full_memory_keeps_its_packets_and_refuses_another() -> TestResult {
        let earlier = Instant::now();
        let now = earlier + Duration::from_secs(1);
        let mut digipeater = digipeater()?.with_limits(limits(2, 128)?);
        let [first, second, third] = ["1", "2", "3"].map(|text| heard("WIDE1-1", text));
        let (first, second, third) = (first?, second?, third?);
        assert!(is_relay(&digipeater.process(&first, now)));
        assert!(is_relay(&digipeater.process(&second, now)));
        for time in [now, earlier] {
            assert_eq!(digipeater.process(&third, time), FULL_MEMORY);
            assert_eq!(digipeater.process(&first, time), DigiAction::Duplicate);
            assert_eq!(digipeater.process(&second, time), DigiAction::Duplicate);
        }
        assert_eq!(digipeater.remembered(), 2);
        Ok(())
    }

    #[test]
    fn a_full_memory_forgets_old_packets_at_once() -> TestResult {
        let start = Instant::now();
        let mut digipeater = digipeater()?
            .with_dedup_ttl(Duration::from_secs(10))
            .with_limits(limits(2, 128)?);
        for (text, seconds) in [("1", 0), ("2", 5), ("3", 12), ("4", 16)] {
            let packet = heard("WIDE1-1", text)?;
            let action = digipeater.process(&packet, start + Duration::from_secs(seconds));
            assert!(is_relay(&action), "{text}: {action:?}");
        }
        assert_eq!(digipeater.remembered(), 2);
        Ok(())
    }

    #[test]
    fn a_packet_waits_for_other_digipeaters() -> TestResult {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut digipeater = digipeater()?.with_viscous_delay(Duration::from_secs(5));
        let packet = heard("WIDE1-1", "test")?;
        assert_eq!(digipeater.next_due(), None, "nothing waits");
        assert_eq!(digipeater.process(&packet, start), DigiAction::Wait);
        assert_eq!(digipeater.next_due(), Some(after(5)), "the packet waits");
        for seconds in [0, 4] {
            assert_eq!(
                digipeater.drain_ready_viscous(after(seconds)),
                NO_PACKETS,
                "after {seconds} seconds"
            );
        }
        let ready = digipeater.drain_ready_viscous(after(5));
        let ready: Vec<_> = ready.iter().map(ToString::to_string).collect();
        assert_eq!(ready, ["N0CALL-7>APK005,MYDIGI*:>test"]);
        assert_eq!(digipeater.drain_ready_viscous(after(5)), NO_PACKETS);
        assert_eq!(digipeater.next_due(), None, "it does not wait any longer");
        assert_eq!(
            digipeater.process(&packet, after(34)),
            DigiAction::Duplicate,
            "it is repeated from the end of the delay on"
        );
        Ok(())
    }

    #[test]
    fn a_waiting_packet_that_is_heard_again_is_not_repeated() -> TestResult {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut digipeater = digipeater()?.with_viscous_delay(Duration::from_secs(5));
        let packet = heard("WIDE1-1", "test")?;
        let copy = heard("N1ABC*", "test")?;
        assert_eq!(digipeater.process(&packet, start), DigiAction::Wait);
        assert_eq!(digipeater.process(&copy, after(1)), DigiAction::Duplicate);
        assert_eq!(digipeater.next_due(), None, "it does not wait any longer");
        assert_eq!(digipeater.drain_ready_viscous(after(10)), NO_PACKETS);
        assert_eq!(
            digipeater.process(&packet, after(10)),
            DigiAction::Duplicate
        );
        Ok(())
    }

    #[test]
    fn packets_that_waited_come_in_their_order() -> TestResult {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut digipeater = digipeater()?.with_viscous_delay(Duration::from_secs(5));
        for text in 0..20 {
            let packet = heard("WIDE1-1", &text.to_string())?;
            assert_eq!(digipeater.process(&packet, after(text)), DigiAction::Wait);
        }
        for (now, expected) in [(14, 0..10), (100, 10..20)] {
            let first = expected.start;
            assert_eq!(digipeater.next_due(), Some(after(first + 5)), "{first}");
            let ready = digipeater.drain_ready_viscous(after(now));
            let expected: Vec<_> = expected
                .map(|text| format!("N0CALL-7>APK005,MYDIGI*:>{text}"))
                .collect();
            let ready: Vec<_> = ready.iter().map(ToString::to_string).collect();
            assert_eq!(ready, expected, "after {now} seconds");
        }
        Ok(())
    }

    #[test]
    fn a_clock_that_goes_back_lets_a_packet_wait() -> TestResult {
        let earlier = Instant::now();
        let received_at = earlier + Duration::from_secs(10);
        let delay = Duration::from_secs(5);
        let mut digipeater = digipeater()?.with_viscous_delay(delay);
        let packet = heard("WIDE1-1", "test")?;
        assert_eq!(digipeater.process(&packet, received_at), DigiAction::Wait);
        assert_eq!(digipeater.drain_ready_viscous(earlier), NO_PACKETS);
        assert_eq!(digipeater.drain_ready_viscous(received_at + delay).len(), 1);
        Ok(())
    }

    #[test]
    fn a_full_queue_keeps_its_packets_and_refuses_another() -> TestResult {
        let now = Instant::now();
        let delay = Duration::from_secs(5);
        let mut digipeater = digipeater()?
            .with_viscous_delay(delay)
            .with_limits(limits(1024, 1)?);
        let first = heard("WIDE1-1", "first")?;
        assert_eq!(digipeater.process(&first, now), DigiAction::Wait);
        for text in 0..20 {
            assert_eq!(
                digipeater.process(&heard("WIDE1-1", &text.to_string())?, now),
                DigiAction::CapacityExceeded {
                    queue: DigipeaterQueue::Viscous
                },
                "{text}"
            );
        }
        let ready = digipeater.drain_ready_viscous(now + delay);
        let ready: Vec<_> = ready.iter().map(Ax25Packet::information).collect();
        assert_eq!(ready, [first.information()]);
        Ok(())
    }

    #[test]
    fn a_waiting_packet_has_its_place_in_the_memory() -> TestResult {
        let now = Instant::now();
        let delay = Duration::from_secs(5);
        let mut digipeater = digipeater()?
            .with_viscous_delay(delay)
            .with_limits(limits(2, 3)?);
        for text in ["1", "2"] {
            let packet = heard("WIDE1-1", text)?;
            assert_eq!(digipeater.process(&packet, now), DigiAction::Wait, "{text}");
        }
        let third = heard("WIDE1-1", "3")?;
        assert_eq!(digipeater.process(&third, now), FULL_MEMORY);
        assert_eq!(digipeater.drain_ready_viscous(now + delay).len(), 2);
        assert_eq!(
            digipeater.process(&third, now + delay),
            FULL_MEMORY,
            "the two are still remembered"
        );
        Ok(())
    }

    #[test]
    fn an_alias_from_a_string_uses_its_allocation() -> TestResult {
        let input = String::from("wide");
        let allocation = input.as_ptr();
        let alias = DigipeaterAlias::try_from(input)?;
        assert_eq!(alias.as_ref(), "WIDE");
        assert_eq!(alias.as_ref().as_ptr(), allocation);
        let output = String::from(alias);
        assert_eq!(output.as_ptr(), allocation);
        assert_eq!(output, "WIDE");
        Ok(())
    }

    #[test]
    fn alias_rejects_empty() {
        assert!(matches!(
            DigipeaterAlias::new(""),
            Err(AprsError::InvalidDigipeaterAlias(_))
        ));
    }

    #[test]
    fn alias_rejects_non_ascii() {
        assert!(matches!(
            DigipeaterAlias::new("CA\u{00E9}"),
            Err(AprsError::InvalidDigipeaterAlias(_))
        ));
    }

    #[test]
    fn an_alias_has_letters_and_digits_and_no_ssid() {
        for invalid in ["WIDE1-1", "WIDE_", "ABCDEF", "TOOLONG"] {
            assert!(matches!(
                DigipeaterAlias::new(invalid),
                Err(AprsError::InvalidDigipeaterAlias(_))
            ));
        }
    }

    #[test]
    fn an_alias_is_refused_with_the_reason() -> TestResult {
        for (text, expected) in [
            ("", DigipeaterAliasError::Empty),
            ("123456", DigipeaterAliasError::TooLong { bytes: 6 }),
            (
                "WI_DE",
                DigipeaterAliasError::InvalidByte {
                    index: 2,
                    byte: b'_',
                },
            ),
        ] {
            assert_eq!(
                DigipeaterAlias::new(text),
                Err(AprsError::InvalidDigipeaterAlias(expected.clone()))
            );
            assert_eq!(
                DigipeaterAlias::try_from(text.to_owned()),
                Err(AprsError::InvalidDigipeaterAlias(expected))
            );
        }
        let alias = DigipeaterAlias::new("wide")?;
        assert_eq!(alias.as_str(), "WIDE");
        Ok(())
    }

    #[test]
    fn an_alias_is_written_in_upper_case() -> TestResult {
        let alias = DigipeaterAlias::new("trace")?;
        assert_eq!(alias.as_str(), "TRACE");
        assert_eq!(alias.as_callsign().as_str(), "TRACE");
        assert_eq!(alias.as_str().len(), DigipeaterAlias::MAX_LEN);
        assert_eq!(format!("{alias}"), "TRACE");
        Ok(())
    }
}
