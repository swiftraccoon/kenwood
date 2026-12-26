//! Receives and transmits D-STAR with a modem.
//!
//! [`DstarModem::initialize`] configures the modem and switches it to D-STAR.
//! After that, [`DstarModem::next_event`] returns what is received, and the
//! `send_*` methods transmit. The crate `dstar-gateway` connects to reflectors.
//!
//! This function transmits a recorded call:
//!
//! ```rust,no_run
//! use std::time::Duration;
//!
//! use dstar_gateway_core::{DstarHeader, VoiceFrame};
//! use mmdvm::Transport;
//! use mmdvm::dstar::{DstarError, DstarModem};
//!
//! async fn play<S: Transport + 'static>(
//!     modem: &mut DstarModem<S>,
//!     header: &DstarHeader,
//!     voice: &[VoiceFrame],
//! ) -> Result<(), DstarError> {
//!     modem.send_header(header).await?;
//!     for frame in voice {
//!         modem.send_voice(frame).await?;
//!         tokio::time::sleep(Duration::from_millis(20)).await;
//!     }
//!     modem.send_eot().await
//! }
//! ```
//!
//! # Events
//!
//! | What arrives | Events, in this order |
//! | --- | --- |
//! | a header | [`VoiceStart`](DstarEvent::VoiceStart), [`StationHeard`](DstarEvent::StationHeard), and [`UrCallCommand`](DstarEvent::UrCallCommand) if the station asks for something |
//! | a header during a transmission | [`VoiceLost`](DstarEvent::VoiceLost) for that transmission, then the events of a header |
//! | a voice frame | [`VoiceData`](DstarEvent::VoiceData), and once [`EchoRecordingAborted`](DstarEvent::EchoRecordingAborted) if a recording gets too long |
//! | the end | [`VoiceEnd`](DstarEvent::VoiceEnd), and [`TextMessage`](DstarEvent::TextMessage) if there was a text |
//! | the loss of the signal | [`VoiceLost`](DstarEvent::VoiceLost) |
//! | any of the last three without a header | [`ProtocolViolation`](DstarEvent::ProtocolViolation) |
//! | a status | [`StatusUpdate`](DstarEvent::StatusUpdate), if it is the first or the transmitter was switched on or off |
//! | anything else | [`ModemEvent`](DstarEvent::ModemEvent) |
//!
//! When the program does not read fast enough, events are lost.
//! [`EventsDropped`](DstarEvent::EventsDropped) comes then, and
//! [`VoiceLost`](DstarEvent::VoiceLost) if a transmission was being received.
//!
//! # Echo
//!
//! With [`DstarModemConfig::with_echo`], a station that calls `E` (seven spaces
//! and the letter) hears its own voice: this module records the call and
//! **transmits** it after its end. Otherwise the modem transmits only what the
//! program sends.
//!
//! [`DstarModem::next_event`] and [`DstarModem::poll_status`] hand the voice
//! over, so call one of them at least every half second. The echo ends early if
//! you do not, and also when
//!
//! - the radio begins to transmit,
//! - the program sends a header, or
//! - [`DstarModem::into_modem`] is called, or the [`DstarModem`] is dropped.
//!
//! The end of the transmission is sent in each of these cases. Before the
//! program itself ends, call [`AsyncModem::shutdown`], which waits for that.
//!
//! No echo begins while the program transmits, from its header to its end.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use dstar_gateway_core::{
    Callsign, DSTAR_SYNC_BYTES, DstarHeader, FrameSequence, Module, ReflectorCallsign, SlowData,
    SlowDataCollector, SlowDataTextMessage, Suffix, TypeError, UrCallAction, VoiceFrame,
    WireTextError,
};
use mmdvm_core::{ModemMode, ModemStatus};

use crate::{AsyncModem, DstarConfiguration, Event, ShellError, Transport};

use echo::{Playback, Recording};

mod echo;

/// How long [`DstarModem::next_event`] waits if nothing else is set.
const EVENT_POLL_TIMEOUT: Duration = Duration::from_millis(500);

/// How many voice frames the [echo](self#echo) records: 60 seconds.
///
/// With one more, the recording is given up, see
/// [`DstarEvent::EchoRecordingAborted`].
pub const MAX_ECHO_RECORDING_FRAMES: usize = 3000;

/// How long [`DstarModem::poll_status`] takes at most.
const STATUS_POLL_TIMEOUT: Duration = Duration::from_secs(2);

/// How many stations are kept if nothing else is set.
const DEFAULT_MAX_LAST_HEARD: usize = 100;

/// The callsign that a [`DstarModem`] transmits with, and two settings.
///
/// ```
/// use mmdvm::dstar::DstarModemConfig;
///
/// let config = DstarModemConfig::new("N0CALL")?.with_suffix("/P")?;
/// assert_eq!(config.callsign().as_bytes(), b"N0CALL  ");
/// assert_eq!(config.suffix().as_bytes(), b"/P  ");
/// assert!(DstarModemConfig::new("N0CALL,/P").is_err()); // a comma
/// # Ok::<(), mmdvm::dstar::DstarConfigError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DstarModemConfig {
    callsign: Callsign,
    suffix: Suffix,
    echo: bool,
    /// How many stations [`DstarModem::last_heard`] keeps, 100 if you set nothing
    /// else. The one that was heard the longest time ago is removed first.
    pub max_last_heard: usize,
}

impl DstarModemConfig {
    /// Make a configuration with this callsign, without a suffix and without the
    /// echo.
    ///
    /// The callsign has 1 to 8 characters of printable ASCII, but no comma. Spaces
    /// at its end count.
    ///
    /// # Errors
    ///
    /// | Error | Reason |
    /// | --- | --- |
    /// | [`DstarConfigError::TooLong`] | It has more than 8 bytes. |
    /// | [`DstarConfigError::InvalidByte`] | It has a comma or a character outside of printable ASCII. |
    /// | [`DstarConfigError::Identity`] | It is empty or only spaces. |
    pub fn new(callsign: &str) -> Result<Self, DstarConfigError> {
        validate_identity(callsign, IdentityField::Callsign, 8)?;
        Ok(Self {
            callsign: callsign.parse()?,
            suffix: Suffix::EMPTY,
            echo: false,
            max_last_heard: DEFAULT_MAX_LAST_HEARD,
        })
    }

    /// Switch the [echo](self#echo) on: the modem **transmits** what it receives in
    /// a call to `E`.
    ///
    /// Without the echo, such a call is reported like any other one.
    #[must_use]
    pub const fn with_echo(mut self) -> Self {
        self.echo = true;
        self
    }

    /// Set the suffix behind the callsign, up to 4 characters such as `/P`.
    ///
    /// # Errors
    ///
    /// Returns [`DstarConfigError::TooLong`] or [`DstarConfigError::InvalidByte`]
    /// as [`Self::new`] does.
    pub fn with_suffix(mut self, suffix: &str) -> Result<Self, DstarConfigError> {
        validate_identity(suffix, IdentityField::Suffix, 4)?;
        self.suffix = suffix.parse()?;
        Ok(self)
    }

    /// Return the callsign, with spaces up to 8 bytes.
    #[must_use]
    pub const fn callsign(&self) -> Callsign {
        self.callsign
    }

    /// Return the suffix, with spaces up to 4 bytes.
    #[must_use]
    pub const fn suffix(&self) -> Suffix {
        self.suffix
    }
}

/// The part of a [`DstarModemConfig`] that was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IdentityField {
    /// The callsign, up to 8 bytes.
    Callsign,
    /// The suffix, up to 4 bytes.
    Suffix,
}

/// Why a callsign or a suffix is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DstarConfigError {
    /// The callsign is empty or only spaces.
    #[error(transparent)]
    Identity(#[from] TypeError),
    /// The text is too long.
    #[error("{field:?} contains {len} bytes; at most {max} are allowed")]
    TooLong {
        /// The part that is wrong.
        field: IdentityField,
        /// The length of the text in bytes.
        len: usize,
        /// The greatest length.
        max: usize,
    },
    /// The text has a comma or a character outside of printable ASCII.
    #[error("{field:?} byte {index} is not permitted: 0x{byte:02X}")]
    InvalidByte {
        /// The part that is wrong.
        field: IdentityField,
        /// The position of the byte, from 0.
        index: usize,
        /// The byte.
        byte: u8,
    },
}

/// Check a text before spaces are removed from its end.
fn validate_identity(
    value: &str,
    field: IdentityField,
    max: usize,
) -> Result<(), DstarConfigError> {
    if value.len() > max {
        return Err(DstarConfigError::TooLong {
            field,
            len: value.len(),
            max,
        });
    }
    for (index, byte) in value.bytes().enumerate() {
        if !(b' '..=b'~').contains(&byte) || byte == b',' {
            return Err(DstarConfigError::InvalidByte { field, index, byte });
        }
    }
    Ok(())
}

/// Why a [`DstarModem`] failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DstarError {
    /// The modem task refused or could not do something.
    #[error(transparent)]
    Shell(#[from] ShellError),
    /// The modem did not report its status within this time.
    #[error("D-STAR modem response timed out after {0:?}")]
    Timeout(Duration),
    /// The time that was set with [`DstarModem::set_event_timeout`] is too long for
    /// the clock.
    #[error("invalid D-STAR event timeout: {timeout:?}")]
    InvalidEventTimeout {
        /// The time.
        timeout: Duration,
    },
    /// The other end closed the stream, or the modem task has ended.
    #[error("D-STAR modem transport closed")]
    TransportClosed,
    /// The stream failed, and the modem task has ended.
    #[error("D-STAR modem loop failed: {message}")]
    Fatal {
        /// The text of the error.
        message: String,
    },
}

/// The reflector that [`DstarModem::send_status_header`] names.
///
/// ```
/// use mmdvm::dstar::DstarStatusReflector;
///
/// let reflector = DstarStatusReflector::new("REF030", 'C')?;
/// assert_eq!(reflector.name().to_string(), "REF030");
/// # Ok::<(), mmdvm::dstar::DstarStatusReflectorError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DstarStatusReflector {
    name: ReflectorCallsign,
    module: Module,
}

impl DstarStatusReflector {
    /// The longest name. The module takes the last of the eight characters.
    pub const MAX_NAME_LEN: usize = 7;

    /// Take the name of a reflector and its module.
    ///
    /// # Errors
    ///
    /// Returns [`DstarStatusReflectorError::InvalidValue`] when the name is no
    /// callsign or does not begin with `REF`, `XRF`, `XLX` or `DCS`, and when the
    /// module is no capital letter. Returns
    /// [`DstarStatusReflectorError::NameTooLong`] for a name with 8 characters.
    pub fn new(name: &str, module: char) -> Result<Self, DstarStatusReflectorError> {
        let name: ReflectorCallsign = name.parse()?;
        let module = Module::try_from(module)?;
        let name_len = Callsign::from(name)
            .as_bytes()
            .iter()
            .rposition(|byte| *byte != b' ')
            .map_or(0, |position| position + 1);
        if name_len > Self::MAX_NAME_LEN {
            return Err(DstarStatusReflectorError::NameTooLong {
                len: name_len,
                max: Self::MAX_NAME_LEN,
            });
        }
        Ok(Self { name, module })
    }

    /// Return the name.
    #[must_use]
    pub const fn name(&self) -> &ReflectorCallsign {
        &self.name
    }

    /// Return the module.
    #[must_use]
    pub const fn module(&self) -> Module {
        self.module
    }

    /// Return the name, with spaces up to 7 bytes, and the module.
    #[must_use]
    fn to_wire_bytes(self) -> [u8; 8] {
        let [
            first,
            second,
            third,
            fourth,
            fifth,
            sixth,
            seventh,
            _padding,
        ] = *Callsign::from(self.name).as_bytes();
        [
            first,
            second,
            third,
            fourth,
            fifth,
            sixth,
            seventh,
            self.module.as_byte(),
        ]
    }
}

/// Why a reflector cannot stand in a status header.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DstarStatusReflectorError {
    /// The name or the module is wrong.
    #[error(transparent)]
    InvalidValue(#[from] TypeError),
    /// The name has no space left for the module.
    #[error("reflector name is {len} bytes; status headers allow at most {max}")]
    NameTooLong {
        /// The length of the name in bytes.
        len: usize,
        /// The greatest length.
        max: usize,
    },
}

/// A callsign as it was received.
///
/// After a disturbed reception it can have bytes that are no text. They are
/// kept, and formatting shows them as escapes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObservedDstarCallsign(Callsign);

impl ObservedDstarCallsign {
    /// Return the eight bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 8] {
        self.0.as_bytes()
    }

    /// Return the callsign without the spaces at its end.
    ///
    /// # Errors
    ///
    /// Returns [`WireTextError`] when a byte is no printable ASCII.
    pub fn text(&self) -> Result<&str, WireTextError> {
        self.0.text()
    }
}

impl From<Callsign> for ObservedDstarCallsign {
    fn from(callsign: Callsign) -> Self {
        Self(callsign)
    }
}

impl From<ObservedDstarCallsign> for Callsign {
    fn from(callsign: ObservedDstarCallsign) -> Self {
        callsign.0
    }
}

impl AsRef<[u8]> for ObservedDstarCallsign {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl std::fmt::Display for ObservedDstarCallsign {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::fmt::Debug for ObservedDstarCallsign {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("ObservedDstarCallsign")
            .field(&self.0)
            .finish()
    }
}

/// A station that was heard, with its latest call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LastHeardEntry {
    /// The station (MY).
    pub callsign: ObservedDstarCallsign,
    /// The suffix of its callsign.
    pub suffix: Suffix,
    /// Whom it called (UR).
    pub destination: ObservedDstarCallsign,
    /// The first repeater (RPT1).
    pub repeater1: ObservedDstarCallsign,
    /// The second repeater (RPT2).
    pub repeater2: ObservedDstarCallsign,
    /// When [`DstarModem`] read the header of the call.
    pub timestamp: Instant,
}

impl LastHeardEntry {
    /// Return how long before `now` the station was heard, or zero if `now` is
    /// earlier than that.
    #[must_use]
    pub fn age(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.timestamp)
    }
}

/// A D-STAR frame that came without a header before it.
///
/// The beginning of the call was not received. The next header starts a new
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DstarProtocolViolation {
    /// A voice frame.
    #[error("D-STAR voice data arrived without an active header")]
    VoiceDataWithoutHeader {
        /// The frame.
        frame: VoiceFrame,
    },
    /// The end of a transmission.
    #[error("D-STAR end-of-transmission arrived without an active header")]
    EndOfTransmissionWithoutHeader,
    /// The loss of the signal.
    #[error("D-STAR signal-loss arrived without an active header")]
    SignalLostWithoutHeader,
}

/// What [`DstarModem::next_event`] returns.
///
/// The [module](self#events) has the order of the events.
#[derive(Debug)]
pub enum DstarEvent {
    /// A station begins to transmit.
    VoiceStart(DstarHeader),
    /// A voice frame was received, 20 ms of voice.
    VoiceData(VoiceFrame),
    /// The transmission has ended.
    VoiceEnd,
    /// The transmission broke off: the signal was lost, events were lost, or
    /// another transmission began. Its text message is lost, too.
    VoiceLost,
    /// A call to the [echo](self#echo) is too long. The whole recording is dropped,
    /// and nothing is sent back.
    ///
    /// The call goes on, and its other voice frames are reported.
    EchoRecordingAborted {
        /// [`MAX_ECHO_RECORDING_FRAMES`].
        frame_limit: usize,
    },
    /// The program was too slow: more than 256 events of the modem task were not
    /// read, and the oldest are lost.
    EventsDropped {
        /// The number of lost events.
        count: u64,
    },
    /// A D-STAR frame came without a header before it.
    ProtocolViolation(DstarProtocolViolation),
    /// The text message of the transmission that has just ended.
    TextMessage(SlowDataTextMessage),
    /// The station that begins to transmit, as it now stands first in
    /// [`DstarModem::last_heard`].
    StationHeard(LastHeardEntry),
    /// The station asks the program for something: to link a reflector, to end the
    /// link, or to say what is linked.
    ///
    /// A call to the echo is no such event.
    UrCallCommand(UrCallAction),
    /// The first status of the modem, or one after which its transmitter was
    /// switched on or off.
    StatusUpdate(ModemStatus),
    /// Any other event of the modem task, for example a debug message or a frame
    /// that does not fit its command.
    ModemEvent(Event),
}

/// The text message in the slow data of one received transmission.
#[derive(Debug, Clone)]
struct ReceivedText {
    collector: SlowDataCollector,
    /// Number of the next frame, which the modem does not send. A transmission
    /// begins with frame 0.
    next_sequence: FrameSequence,
    /// The last complete message.
    message: Option<SlowDataTextMessage>,
}

impl ReceivedText {
    const fn new() -> Self {
        Self {
            collector: SlowDataCollector::new(),
            next_sequence: FrameSequence::ZERO,
            message: None,
        }
    }

    /// Read the slow data of the next frame.
    fn push(&mut self, slow_data: [u8; 3]) {
        if slow_data == DSTAR_SYNC_BYTES && self.next_sequence != FrameSequence::ZERO {
            // The pattern marks frame 0, so frames are missing before it.
            self.collector = SlowDataCollector::new();
            self.next_sequence = FrameSequence::ZERO;
        }
        let sequence = self.next_sequence;
        self.next_sequence = sequence.next();
        for received in self.collector.push(sequence, slow_data) {
            if let Ok(SlowData::Text(message)) = received {
                self.message = Some(message);
            }
        }
    }
}

/// A modem in D-STAR.
///
/// [`initialize`](Self::initialize) makes one of a running [`AsyncModem`], and
/// [`into_modem`](Self::into_modem) gives that back to end it and get the
/// stream. When this value is dropped instead, the stream is lost.
pub struct DstarModem<S> {
    modem: AsyncModem<S>,
    config: DstarModemConfig,
    /// The text message of the transmission that is being received.
    text: ReceivedText,
    /// The newest station first.
    last_heard: Vec<LastHeardEntry>,
    /// Whether a transmission is being received.
    rx_active: bool,
    /// The header of this transmission.
    rx_header: Option<DstarHeader>,
    /// What the next calls of `next_event` return.
    pending_events: VecDeque<DstarEvent>,
    /// The call that is being recorded for the echo.
    recording: Option<Recording>,
    /// The echo that is being sent.
    playback: Option<Playback>,
    /// Whether the program transmits: it has sent a header, and no end yet.
    sending: bool,
    /// How long `next_event` waits.
    event_timeout: Duration,
    /// Whether the modem transmitted at its last status, `None` before the first
    /// one.
    last_tx_active: Option<bool>,
    /// The overflow and lockout flags of the last status. A flag is logged when it
    /// appears, and not with every status.
    last_health_bits: Option<u8>,
}

impl<S> std::fmt::Debug for DstarModem<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DstarModem")
            .field("config", &self.config)
            .field("rx_active", &self.rx_active)
            .field("last_heard_count", &self.last_heard.len())
            .finish_non_exhaustive()
    }
}

impl<S: Transport + 'static> DstarModem<S> {
    /// Configure the modem and switch it to D-STAR.
    ///
    /// The modem gets `wire_config` only if its version fits. It must confirm the
    /// configuration and then the mode, each within 2 seconds.
    ///
    /// # Errors
    ///
    /// Returns the modem with the error, which is a [`DstarError::Shell`]. See
    /// [`AsyncModem::configure_dstar`] and [`AsyncModem::set_mode`]. The modem task
    /// still runs; [`AsyncModem::shutdown`] ends it.
    ///
    /// # Cancellation
    ///
    /// When the future is dropped, the stream is lost. The modem may have got the
    /// configuration or the mode already.
    pub async fn initialize(
        mut modem: AsyncModem<S>,
        config: DstarModemConfig,
        wire_config: DstarConfiguration,
    ) -> Result<Self, (AsyncModem<S>, DstarError)> {
        if let Err(e) = init_dstar(&mut modem, wire_config).await {
            return Err((modem, e));
        }

        Ok(Self {
            modem,
            config,
            text: ReceivedText::new(),
            last_heard: Vec::new(),
            rx_active: false,
            rx_header: None,
            pending_events: VecDeque::new(),
            recording: None,
            playback: None,
            sending: false,
            event_timeout: EVENT_POLL_TIMEOUT,
            last_tx_active: None,
            last_health_bits: None,
        })
    }

    /// Return the modem, whose task goes on.
    ///
    /// [`AsyncModem::shutdown`] ends the task and returns the stream.
    ///
    /// An [echo](self#echo) is cut short: the task still sends the voice that it
    /// has got, 64 frames at most, and the end. After [`AsyncModem::shutdown`], it
    /// sends only the end.
    #[must_use]
    pub fn into_modem(self) -> AsyncModem<S> {
        self.modem
    }
}

impl<S: Transport + 'static> DstarModem<S> {
    /// Wait for the next event, 500 ms at most if nothing else is
    /// [set](Self::set_event_timeout).
    ///
    /// Returns `None` when nothing was received in this time. A status without news
    /// does not count.
    ///
    /// An [echo](self#echo) goes on meanwhile.
    ///
    /// # Errors
    ///
    /// | Error | Reason |
    /// | --- | --- |
    /// | [`DstarError::TransportClosed`] | The other end closed the stream, or the modem task has ended. |
    /// | [`DstarError::Fatal`] | The stream failed. |
    /// | [`DstarError::InvalidEventTimeout`] | The time that was set is too long for the clock. |
    ///
    /// # Cancellation
    ///
    /// No event and no voice of an echo is lost when the future is dropped.
    pub async fn next_event(&mut self) -> Result<Option<DstarEvent>, DstarError> {
        self.feed_echo();
        if let Some(evt) = self.pending_events.pop_front() {
            return Ok(Some(evt));
        }

        // One limit for all events that are read here. A status without news neither
        // ends the wait nor makes it longer.
        let timeout = self.event_timeout;
        let deadline = tokio::time::Instant::now()
            .checked_add(timeout)
            .ok_or(DstarError::InvalidEventTimeout { timeout })?;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            let raw = match tokio::time::timeout(remaining, self.next_raw_event()).await {
                Ok(Some(raw)) => raw,
                Ok(None) => {
                    // The modem task has ended, and all its events are read.
                    return Err(DstarError::TransportClosed);
                }
                Err(_elapsed) => return Ok(None),
            };
            if let Some(evt) = self.dispatch_event(raw)? {
                return Ok(Some(evt));
            }
        }
    }

    /// Wait for the next event of the modem task, and hand it the voice of an echo
    /// meanwhile.
    ///
    /// Only waiting takes time here. So no event and no voice is lost when the
    /// future is dropped.
    async fn next_raw_event(&mut self) -> Option<Event> {
        loop {
            self.feed_echo();
            let playback = self.playback.as_ref();
            let space_for_echo = async {
                match playback {
                    Some(playback) => playback.wait_for_space().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                event = self.modem.next_event() => return event,
                () = space_for_echo => {}
            }
        }
    }

    /// Hand the modem task as much voice of the echo as it takes.
    fn feed_echo(&mut self) {
        if self.playback.as_mut().is_some_and(|echo| !echo.feed()) {
            self.playback = None;
        }
    }

    /// Make the event for the program of one of the modem task, and queue those
    /// that follow it.
    fn dispatch_event(&mut self, raw: Event) -> Result<Option<DstarEvent>, DstarError> {
        if let Some(err) = terminal_event_error(&raw) {
            return Err(err);
        }
        match raw {
            Event::DstarHeaderRx { bytes } => {
                let header = DstarHeader::decode(&bytes);
                let interrupted = self.rx_active;
                let followup_start = self.pending_events.len();
                self.handle_voice_start(header);
                if interrupted {
                    // The queue has the events that follow the start already.
                    self.pending_events
                        .insert(followup_start, DstarEvent::VoiceStart(header));
                    Ok(Some(DstarEvent::VoiceLost))
                } else {
                    Ok(Some(DstarEvent::VoiceStart(header)))
                }
            }
            Event::DstarDataRx { bytes } => {
                let frame = VoiceFrame::from_bytes(bytes);
                if !self.rx_active {
                    return Ok(Some(DstarEvent::ProtocolViolation(
                        DstarProtocolViolation::VoiceDataWithoutHeader { frame },
                    )));
                }
                self.handle_voice_data(frame);
                Ok(Some(DstarEvent::VoiceData(frame)))
            }
            Event::DstarEot if self.rx_active => Ok(Some(self.on_eot())),
            Event::DstarEot => Ok(Some(DstarEvent::ProtocolViolation(
                DstarProtocolViolation::EndOfTransmissionWithoutHeader,
            ))),
            Event::DstarLost => {
                let interrupted = self.rx_active;
                self.reset_receive_state();
                if interrupted {
                    Ok(Some(DstarEvent::VoiceLost))
                } else {
                    Ok(Some(DstarEvent::ProtocolViolation(
                        DstarProtocolViolation::SignalLostWithoutHeader,
                    )))
                }
            }
            Event::EventsDropped { count } => {
                let interrupted = self.rx_active;
                tracing::warn!(
                    target: "mmdvm::dstar",
                    count,
                    interrupted,
                    "MMDVM event stream discontinuity"
                );
                self.reset_receive_state();
                if interrupted {
                    self.pending_events.push_back(DstarEvent::VoiceLost);
                }
                Ok(Some(DstarEvent::EventsDropped { count }))
            }
            event @ Event::TxDropped { frames } => {
                tracing::warn!(
                    target: "mmdvm::dstar",
                    frames,
                    "MMDVM session discarded queued TX frames; transmission truncated"
                );
                Ok(Some(DstarEvent::ModemEvent(event)))
            }
            Event::ProtocolViolation { command, detail } => {
                tracing::warn!(
                    target: "mmdvm::dstar",
                    command = format!("0x{command:02X}"),
                    detail = %detail,
                    "MMDVM protocol violation from radio"
                );
                Ok(Some(DstarEvent::ModemEvent(Event::ProtocolViolation {
                    command,
                    detail,
                })))
            }
            Event::Status(status) => {
                let event = self.handle_status(status);
                Ok(event)
            }
            other => {
                log_noise_event(&other);
                Ok(Some(DstarEvent::ModemEvent(other)))
            }
        }
    }

    /// Return an event for the first status, and when the transmitter was switched
    /// on or off.
    fn handle_status(&mut self, status: ModemStatus) -> Option<DstarEvent> {
        log_noise_event(&Event::Status(status));

        let flags = status.flags;
        // Without the transmitter (0x01) and the carrier (0x40).
        let health_now = flags.bits() & !0x01 & !0x40;
        let health_prev = self.last_health_bits.unwrap_or(0);
        let rising = health_now & !health_prev;
        if rising != 0 {
            tracing::warn!(
                adc_overflow = flags.adc_overflow(),
                rx_overflow = flags.rx_overflow(),
                tx_overflow = flags.tx_overflow(),
                dac_overflow = flags.dac_overflow(),
                lockout = flags.lockout(),
                "MMDVM modem health flag raised"
            );
        }
        self.last_health_bits = Some(health_now);

        let tx_now = flags.tx();
        let changed = self.last_tx_active != Some(tx_now);
        self.last_tx_active = Some(tx_now);
        changed.then_some(DstarEvent::StatusUpdate(status))
    }

    /// End the transmission, and begin its echo.
    fn on_eot(&mut self) -> DstarEvent {
        if let Some(text) = self.text.message.take() {
            self.pending_events.push_back(DstarEvent::TextMessage(text));
        }
        let recording = self.recording.take();
        self.reset_receive_state();
        if let Some(recording) = recording {
            self.play_echo(recording);
        }
        DstarEvent::VoiceEnd
    }

    /// Begin a transmission, and queue the events that follow its start.
    fn handle_voice_start(&mut self, header: DstarHeader) {
        self.reset_receive_state();
        // An echo ends when a call begins. The modem task has cut it short already,
        // unless the program reads this header very late.
        self.playback = None;
        self.rx_active = true;
        self.rx_header = Some(header);

        let entry = LastHeardEntry {
            callsign: header.my_call.into(),
            suffix: header.my_suffix,
            destination: header.ur_call.into(),
            repeater1: header.rpt1.into(),
            repeater2: header.rpt2.into(),
            timestamp: Instant::now(),
        };
        self.update_last_heard(entry);
        self.pending_events
            .push_back(DstarEvent::StationHeard(entry));

        let action = UrCallAction::from(header.ur_call);
        match action {
            UrCallAction::Cq | UrCallAction::Callsign(_) => {}
            UrCallAction::Echo => {
                if self.config.echo {
                    self.recording = Some(Recording::new(header));
                }
            }
            _ => {
                self.pending_events
                    .push_back(DstarEvent::UrCallCommand(action));
            }
        }
    }

    /// Take over a voice frame.
    fn handle_voice_data(&mut self, frame: VoiceFrame) {
        self.text.push(frame.slow_data);

        if self
            .recording
            .as_mut()
            .is_some_and(|call| !call.push(frame))
        {
            self.recording = None;
            self.pending_events
                .push_back(DstarEvent::EchoRecordingAborted {
                    frame_limit: MAX_ECHO_RECORDING_FRAMES,
                });
            tracing::warn!(
                frame_limit = MAX_ECHO_RECORDING_FRAMES,
                "D-STAR echo recording discarded after exceeding its frame limit"
            );
        }
    }

    /// Queue a header, the beginning of a transmission.
    ///
    /// Returns as soon as the frame is queued. The modem gets it when it has space.
    /// An [echo](self#echo) that is being sent ends before it.
    ///
    /// # Errors
    ///
    /// Returns [`DstarError::Shell`] with
    ///
    /// - [`ShellError::BufferFull`] when 64 frames wait already;
    /// - [`ShellError::SessionClosed`] when the modem task has ended.
    ///
    /// # Cancellation
    ///
    /// The frame can be sent although the future was dropped.
    pub async fn send_header(&mut self, header: &DstarHeader) -> Result<(), DstarError> {
        let was_sending = std::mem::replace(&mut self.sending, true);
        let result = self.queue_header(header).await;
        if result.is_err() {
            self.sending = was_sending;
        }
        result
    }

    /// Queue a header, and drop the rest of an echo. The modem task cuts the echo
    /// short before it takes the header.
    async fn queue_header(&mut self, header: &DstarHeader) -> Result<(), DstarError> {
        self.playback = None;
        self.modem
            .send_dstar_header(header.encode())
            .await
            .map_err(DstarError::from)
    }

    /// Queue a voice frame, 20 ms of a transmission.
    ///
    /// # Errors
    ///
    /// As [`Self::send_header`].
    ///
    /// # Cancellation
    ///
    /// As [`Self::send_header`].
    pub async fn send_voice(&mut self, frame: &VoiceFrame) -> Result<(), DstarError> {
        self.modem
            .send_dstar_data(frame.to_bytes())
            .await
            .map_err(DstarError::from)
    }

    /// Queue the end of a transmission.
    ///
    /// # Errors
    ///
    /// As [`Self::send_header`].
    ///
    /// # Cancellation
    ///
    /// As [`Self::send_header`].
    pub async fn send_eot(&mut self) -> Result<(), DstarError> {
        self.modem.send_dstar_eot().await?;
        self.sending = false;
        Ok(())
    }

    /// Queue a header that names the linked reflector, or `DIRECT` without one.
    ///
    /// The name and the module stand in RPT1 and RPT2, and the call goes to
    /// `CQCQCQ`. No voice and no end follow. What the radio shows is up to the
    /// radio.
    ///
    /// # Errors
    ///
    /// As [`Self::send_header`].
    ///
    /// # Cancellation
    ///
    /// As [`Self::send_header`].
    pub async fn send_status_header(
        &mut self,
        reflector: Option<DstarStatusReflector>,
    ) -> Result<(), DstarError> {
        let rpt_bytes = reflector.map_or(*b"DIRECT  ", DstarStatusReflector::to_wire_bytes);

        let header = DstarHeader {
            flags: dstar_gateway_core::HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(rpt_bytes),
            rpt1: Callsign::from_wire_bytes(rpt_bytes),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: self.config.callsign,
            my_suffix: self.config.suffix,
        };

        self.queue_header(&header).await
    }

    /// Set how long [`Self::next_event`] waits.
    ///
    /// With zero it returns only events that follow an earlier one, such as the
    /// text message after the end of a transmission.
    pub const fn set_event_timeout(&mut self, timeout: Duration) {
        self.event_timeout = timeout;
    }

    /// Return how long [`Self::next_event`] waits.
    #[must_use]
    pub const fn event_timeout(&self) -> Duration {
        self.event_timeout
    }

    /// Return the stations that were heard, the latest first. Each callsign is in
    /// the list once.
    #[must_use]
    pub fn last_heard(&self) -> &[LastHeardEntry] {
        &self.last_heard
    }

    /// Ask for the status and return the next one that arrives, within 2 seconds.
    ///
    /// What arrives before it is kept for [`Self::next_event`], in the same order.
    /// An [echo](self#echo) goes on meanwhile. The modem task asks for the status
    /// every 250 ms by itself.
    ///
    /// # Errors
    ///
    /// - [`DstarError::Timeout`]: no status came in time.
    /// - [`DstarError::TransportClosed`] and [`DstarError::Fatal`]: as
    ///   [`Self::next_event`].
    /// - [`DstarError::Shell`]: as [`AsyncModem::request_status`].
    ///
    /// # Cancellation
    ///
    /// As [`Self::next_event`].
    pub async fn poll_status(&mut self) -> Result<ModemStatus, DstarError> {
        let deadline = tokio::time::Instant::now() + STATUS_POLL_TIMEOUT;
        tokio::time::timeout_at(deadline, async {
            self.modem.request_status().await?;

            loop {
                // The timeout does not run while events are ready.
                if tokio::time::Instant::now() >= deadline {
                    return Err(DstarError::Timeout(STATUS_POLL_TIMEOUT));
                }
                let evt = self
                    .next_raw_event()
                    .await
                    .ok_or(DstarError::TransportClosed)?;
                if let Event::Status(status) = evt {
                    return Ok(status);
                }
                // Behind older events, and before those that follow this one.
                let insertion_index = self.pending_events.len();
                if let Some(dstar_event) = self.dispatch_event(evt)? {
                    self.pending_events.insert(insertion_index, dstar_event);
                }
            }
        })
        .await
        .map_err(|_| DstarError::Timeout(STATUS_POLL_TIMEOUT))?
    }

    /// Return whether a transmission is being received.
    #[must_use]
    pub const fn is_receiving(&self) -> bool {
        self.rx_active
    }

    /// Return the header of the transmission that is being received.
    #[must_use]
    pub const fn current_header(&self) -> Option<&DstarHeader> {
        self.rx_header.as_ref()
    }

    /// Return the configuration.
    #[must_use]
    pub const fn config(&self) -> &DstarModemConfig {
        &self.config
    }

    /// Forget the transmission that was being received, with its text and its
    /// recording.
    fn reset_receive_state(&mut self) {
        self.rx_active = false;
        self.rx_header = None;
        self.text = ReceivedText::new();
        self.recording = None;
    }

    /// Put a station first in the list, and remove its older entry. The list keeps
    /// its limit.
    fn update_last_heard(&mut self, entry: LastHeardEntry) {
        self.last_heard.retain(|e| e.callsign != entry.callsign);
        self.last_heard.insert(0, entry);
        if self.last_heard.len() > self.config.max_last_heard {
            self.last_heard.truncate(self.config.max_last_heard);
        }
    }

    /// Begin to send a recording back, unless the program transmits. The frames of
    /// both would mix.
    ///
    /// The header goes to the station that called. It has the own callsign, the
    /// RPT1 of the call, and the own callsign with `G` at its end as RPT2.
    fn play_echo(&mut self, recording: Recording) {
        if self.sending || recording.voice.is_empty() {
            return;
        }

        // `G` stands for the gateway.
        let mut rpt2_bytes = *self.config.callsign.as_bytes();
        if let Some(b) = rpt2_bytes.get_mut(7) {
            *b = b'G';
        }

        let header = DstarHeader {
            flags: recording.header.flags,
            rpt2: Callsign::from_wire_bytes(rpt2_bytes),
            rpt1: recording.header.rpt1,
            ur_call: recording.header.my_call,
            my_call: self.config.callsign,
            my_suffix: self.config.suffix,
        };

        let (playback, voice) = Playback::new(recording.voice);
        self.playback = Some(playback);
        // The modem task ends an echo without voice, so the queue is filled first.
        self.feed_echo();
        self.modem.play_echo(header.encode(), voice);
    }
}

/// Configure the modem and switch it to D-STAR.
async fn init_dstar<S: Transport + 'static>(
    modem: &mut AsyncModem<S>,
    wire_config: DstarConfiguration,
) -> Result<(), DstarError> {
    modem.configure_dstar(wire_config).await?;
    modem.set_mode(ModemMode::Dstar).await?;
    Ok(())
}

/// Return the error for an event after which the modem task has ended.
fn terminal_event_error(event: &Event) -> Option<DstarError> {
    match event {
        Event::TransportClosed => Some(DstarError::TransportClosed),
        Event::Fatal { message } => Some(DstarError::Fatal {
            message: message.clone(),
        }),
        _ => None,
    }
}

/// Log an event that no other code logs.
fn log_noise_event(event: &Event) {
    match event {
        Event::Status(status) => {
            tracing::trace!(
                target: "mmdvm::dstar",
                mode = ?status.mode,
                flags = format!("0x{:02X}", status.flags.bits()),
                tx = status.flags.tx(),
                cd = status.flags.cd(),
                lockout = status.flags.lockout(),
                adc_overflow = status.flags.adc_overflow(),
                rx_overflow = status.flags.rx_overflow(),
                tx_overflow = status.flags.tx_overflow(),
                dac_overflow = status.flags.dac_overflow(),
                dstar_space = status.dstar_space,
                "MMDVM status"
            );
        }
        Event::Ack { command } => tracing::debug!(
            target: "mmdvm::dstar",
            command = format!("0x{command:02X}"),
            "MMDVM ACK"
        ),
        Event::Nak { command, reason } => tracing::debug!(
            target: "mmdvm::dstar",
            command = format!("0x{command:02X}"),
            ?reason,
            "MMDVM NAK"
        ),
        Event::Version(v) => tracing::debug!(
            target: "mmdvm::dstar",
            protocol = v.protocol().get(),
            description = %v.description(),
            "MMDVM version"
        ),
        Event::Debug { command, payload } => tracing::trace!(
            target: "mmdvm::dstar",
            command = %command,
            ?payload,
            "MMDVM debug"
        ),
        Event::SerialData(data) => tracing::trace!(
            target: "mmdvm::dstar",
            len = data.len(),
            "MMDVM serial data"
        ),
        Event::TransparentData(data) => tracing::trace!(
            target: "mmdvm::dstar",
            len = data.len(),
            "MMDVM transparent data"
        ),
        Event::UnhandledResponse { command, payload } => tracing::debug!(
            target: "mmdvm::dstar",
            command = format!("0x{command:02X}"),
            payload_len = payload.len(),
            "MMDVM unhandled response"
        ),
        _ => tracing::trace!(
            target: "mmdvm::dstar",
            "MMDVM unrecognised event"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dstar_gateway_core::SlowDataBlock;
    use kenwood_transport::{MockTransport, StreamAdapter};
    use mmdvm_core::{Command, MmdvmFrame};

    /// A station with the echo.
    fn test_config() -> Result<DstarModemConfig, BoxTestErr> {
        Ok(DstarModemConfig::new("N0CALL")?.with_echo())
    }

    fn test_wire_config() -> Result<DstarConfiguration, BoxTestErr> {
        Ok(DstarConfiguration::new(
            crate::ConfigurationProfile::MmdvmV2,
            crate::TxDelay::try_from(10)?,
            crate::SignalLevels {
                receive: crate::SignalLevel::new(128),
                transmit: crate::SignalLevel::new(128),
            },
        )?)
    }

    fn test_header(my_call: &str, ur_call: [u8; 8]) -> Result<DstarHeader, BoxTestErr> {
        use dstar_gateway_core::{Callsign, Suffix};

        Ok(DstarHeader {
            flags: dstar_gateway_core::HeaderFlags::NONE,
            rpt2: "DIRECT".parse()?,
            rpt1: "DIRECT".parse()?,
            ur_call: Callsign::from_wire_bytes(ur_call),
            my_call: my_call.parse()?,
            my_suffix: Suffix::from_wire_bytes(*b"    "),
        })
    }

    #[test]
    fn config_defaults() -> Result<(), BoxTestErr> {
        let config = DstarModemConfig::new("W1AW")?;
        assert_eq!(config.callsign().text(), Ok("W1AW"));
        assert_eq!(config.suffix(), Suffix::EMPTY);
        assert_eq!(config.max_last_heard, 100);
        Ok(())
    }

    #[test]
    fn config_debug_formatting() -> Result<(), BoxTestErr> {
        let config = test_config()?;
        let debug = format!("{config:?}");
        assert!(debug.contains("N0CALL"), "debug should mention callsign");
        Ok(())
    }

    #[test]
    fn config_identity_converts_to_exact_wire_widths() -> Result<(), BoxTestErr> {
        let config = DstarModemConfig::new("W1AW")?.with_suffix("/P")?;

        assert_eq!(config.callsign().as_bytes(), b"W1AW    ");
        assert_eq!(config.suffix().as_bytes(), b"/P  ");
        Ok(())
    }

    #[test]
    fn config_identity_rejects_values_that_would_need_truncation() -> Result<(), BoxTestErr> {
        assert!(DstarModemConfig::new("N0CALL123").is_err());
        assert!(DstarModemConfig::new("W1AW     ").is_err());
        assert!(test_config()?.with_suffix("ABCDE").is_err());
        assert!(test_config()?.with_suffix("/P   ").is_err());
        Ok(())
    }

    #[test]
    fn a_callsign_that_is_blank_or_no_text_is_refused() -> Result<(), BoxTestErr> {
        for callsign in ["", "        ", "W1,AW", "W1\rAW", "W1\u{7f}AW", "é"] {
            assert!(
                DstarModemConfig::new(callsign).is_err(),
                "accepted {callsign:?}"
            );
        }
        for suffix in [",", "\n", "\u{7f}", "é"] {
            assert!(
                test_config()?.with_suffix(suffix).is_err(),
                "accepted {suffix:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn status_reflector_encodes_name_and_module_without_loss() -> Result<(), BoxTestErr> {
        let reflector = DstarStatusReflector::new("REF030", 'C')?;

        assert_eq!(reflector.name().to_string(), "REF030");
        assert_eq!(reflector.module(), Module::C);
        assert_eq!(reflector.to_wire_bytes(), *b"REF030 C");
        Ok(())
    }

    #[test]
    fn status_reflector_accepts_the_full_seven_byte_name_width() -> Result<(), BoxTestErr> {
        let reflector = DstarStatusReflector::new("REF1234", 'Z')?;

        assert_eq!(reflector.to_wire_bytes(), *b"REF1234Z");
        Ok(())
    }

    #[test]
    fn status_reflector_rejects_a_name_that_would_overwrite_its_module() -> Result<(), BoxTestErr> {
        let error = DstarStatusReflector::new("REF12345", 'C')
            .err()
            .ok_or("an eight-byte reflector name must be rejected")?;

        assert!(matches!(
            error,
            DstarStatusReflectorError::NameTooLong { len: 8, max: 7 }
        ));
        Ok(())
    }

    #[test]
    fn status_reflector_rejects_invalid_names_and_modules() {
        assert!(matches!(
            DstarStatusReflector::new("W1AW", 'C'),
            Err(DstarStatusReflectorError::InvalidValue(
                TypeError::InvalidReflectorCallsign
            ))
        ));
        assert!(matches!(
            DstarStatusReflector::new("REF030", 'c'),
            Err(DstarStatusReflectorError::InvalidValue(
                TypeError::InvalidModule { got: 'c' }
            ))
        ));
    }

    #[test]
    fn last_heard_entry_debug() -> Result<(), Box<dyn std::error::Error>> {
        let entry = LastHeardEntry {
            callsign: "W1AW".parse::<Callsign>()?.into(),
            suffix: Suffix::EMPTY,
            destination: "CQCQCQ".parse::<Callsign>()?.into(),
            repeater1: "DIRECT".parse::<Callsign>()?.into(),
            repeater2: "DIRECT".parse::<Callsign>()?.into(),
            timestamp: Instant::now(),
        };
        let debug = format!("{entry:?}");
        assert!(debug.contains("W1AW"), "debug should mention callsign");
        Ok(())
    }

    #[test]
    fn last_heard_entry_age_is_duration_since_timestamp() -> Result<(), Box<dyn std::error::Error>>
    {
        let t0 = Instant::now();
        let entry = LastHeardEntry {
            callsign: "W1AW".parse::<Callsign>()?.into(),
            suffix: Suffix::EMPTY,
            destination: "CQCQCQ".parse::<Callsign>()?.into(),
            repeater1: "DIRECT".parse::<Callsign>()?.into(),
            repeater2: "DIRECT".parse::<Callsign>()?.into(),
            timestamp: t0,
        };
        assert_eq!(
            entry.age(t0 + Duration::from_secs(30)),
            Duration::from_secs(30)
        );
        assert_eq!(entry.age(t0), Duration::ZERO);
        Ok(())
    }

    #[test]
    fn event_debug_formatting() {
        let event = DstarEvent::VoiceEnd;
        let debug = format!("{event:?}");
        assert!(debug.contains("VoiceEnd"), "debug should mention variant");
    }

    #[test]
    fn event_text_message_debug() {
        let event = DstarEvent::TextMessage(SlowDataTextMessage::from_wire_bytes(
            *b"Hello D-STAR        ",
        ));
        let debug = format!("{event:?}");
        assert!(debug.contains("Hello D-STAR"), "debug should mention text");
    }

    #[test]
    fn fatal_event_maps_to_transport_error() -> Result<(), Box<dyn std::error::Error>> {
        let event = Event::Fatal {
            message: "transport write timed out".to_owned(),
        };
        let err = terminal_event_error(&event).ok_or("Fatal must be terminal")?;
        assert!(
            matches!(err, DstarError::Fatal { .. }),
            "expected a fatal modem error, got {err:?}"
        );
        let mut source: Option<&dyn std::error::Error> = Some(&err);
        let mut found = false;
        while let Some(e) = source {
            if e.to_string().contains("transport write timed out") {
                found = true;
                break;
            }
            source = e.source();
        }
        assert!(
            found,
            "error chain must carry the modem loop's failure message: {err:?}"
        );
        Ok(())
    }

    #[test]
    fn transport_closed_maps_to_disconnected() -> Result<(), Box<dyn std::error::Error>> {
        let err = terminal_event_error(&Event::TransportClosed)
            .ok_or("TransportClosed must be terminal")?;
        assert!(
            matches!(err, DstarError::TransportClosed),
            "expected a transport error, got {err:?}"
        );
        Ok(())
    }

    /// A modem in D-STAR whose connection plays a script.
    ///
    /// `extra_reads` come after the answers to the configuration and the mode, each
    /// with its delay in milliseconds.
    async fn started_gateway(
        extra_reads: &[(&[u8], u64)],
    ) -> Result<DstarModem<StreamAdapter<MockTransport>>, BoxTestErr> {
        let mut mock = MockTransport::new();
        mock.expect_any_write();
        // The modem task reads all the time.
        mock.pend_when_empty();
        let mut version = vec![0_u8; 20];
        *version.first_mut().ok_or("version header byte")? = 2;
        version.extend_from_slice(b"TEST");
        let version = MmdvmFrame::with_payload(Command::GET_VERSION, version)?.to_bytes();
        mock.queue_read_delayed(&version, Duration::ZERO);
        // The answers to the configuration (0x02) and to the mode (0x03). An answer
        // counts only after its question was written.
        mock.queue_read_delayed(&[0xE0, 4, 0x70, 0x02], Duration::from_millis(20));
        mock.queue_read_delayed(&[0xE0, 4, 0x70, 0x03], Duration::from_millis(150));
        for (data, delay) in extra_reads {
            mock.queue_read_delayed(*data, Duration::from_millis(*delay));
        }

        let modem = AsyncModem::spawn(StreamAdapter::new(mock));
        let mut runtime = DstarModem::initialize(modem, test_config()?, test_wire_config()?)
            .await
            .map_err(|(_, error)| error)?;
        assert!(
            matches!(runtime.modem.next_event().await, Some(Event::Version(_))),
            "the version is an event, too"
        );
        assert!(
            matches!(
                runtime.modem.next_event().await,
                Some(Event::Ack {
                    command: Command::SET_CONFIG,
                })
            ),
            "the answer to the configuration is an event, too"
        );
        Ok(runtime)
    }

    type BoxTestErr = Box<dyn std::error::Error + Send + Sync>;

    /// A connection that expects the start of a modem, up to its configuration.
    fn initialization_transport(config_response: &[u8]) -> Result<MockTransport, BoxTestErr> {
        let mut mock = MockTransport::new();
        mock.pend_when_empty();
        let mut version = vec![0_u8; 20];
        *version.first_mut().ok_or("version header byte")? = 2;
        version.extend_from_slice(b"TEST");
        let version = MmdvmFrame::with_payload(Command::GET_VERSION, version)?.to_bytes();
        mock.expect(&[0xE0, 3, 0x00], &version);
        mock.expect(&[0xE0, 3, 0x01], &[]);
        mock.expect(
            &[
                0xE0, 40, 0x02, 0x80, 1, 0, 10, 0, 128, 128, 128, 0, 128, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
            config_response,
        );
        Ok(mock)
    }

    #[tokio::test(start_paused = true)]
    async fn initialization_configures_then_sets_the_mode() -> Result<(), BoxTestErr> {
        let mut mock = initialization_transport(&[0xE0, 4, 0x70, 0x02])?;
        mock.expect(&[0xE0, 4, 0x03, 1], &[0xE0, 4, 0x70, 0x03]);
        let modem = AsyncModem::spawn(StreamAdapter::new(mock));
        let runtime = DstarModem::initialize(modem, test_config()?, test_wire_config()?)
            .await
            .map_err(|(_, error)| error)?;
        let completed = runtime.into_modem().shutdown().await?;
        assert_eq!(completed.summary().dropped_frames(), Some(0));
        let adapter = completed.into_transport();
        let recovered = adapter.shutdown_and_recover().await?;
        recovered.assert_complete();
        assert_eq!(
            recovered.writes(),
            &[
                vec![0xE0, 3, 0x00],
                vec![0xE0, 3, 0x01],
                vec![
                    0xE0, 40, 0x02, 0x80, 1, 0, 10, 0, 128, 128, 128, 0, 128, 0, 0, 0, 0, 0, 0, 0,
                    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 0, 0, 0, 0, 0
                ],
                vec![0xE0, 4, 0x03, 1],
            ]
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn config_nak_returns_the_modem_without_issuing_set_mode() -> Result<(), BoxTestErr> {
        let mock = initialization_transport(&[0xE0, 5, 0x7F, 0x02, 4])?;
        let modem = AsyncModem::spawn(StreamAdapter::new(mock));
        let Err((modem, error)) =
            DstarModem::initialize(modem, test_config()?, test_wire_config()?).await
        else {
            return Err("rejected SetConfig must return the owned modem".into());
        };
        assert!(matches!(
            error,
            DstarError::Shell(ShellError::Nak {
                command: Command::SET_CONFIG,
                ..
            })
        ));
        let adapter = modem.shutdown().await?.into_transport();
        let recovered = adapter.shutdown_and_recover().await?;
        recovered.assert_complete();
        assert_eq!(recovered.writes().len(), 3);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn set_mode_nak_returns_the_modem_with_the_reason() -> Result<(), BoxTestErr> {
        let mut mock = initialization_transport(&[0xE0, 4, 0x70, 0x02])?;
        mock.expect(&[0xE0, 4, 0x03, 1], &[0xE0, 5, 0x7F, 0x03, 4]);
        let modem = AsyncModem::spawn(StreamAdapter::new(mock));
        let Err((modem, error)) =
            DstarModem::initialize(modem, test_config()?, test_wire_config()?).await
        else {
            return Err("rejected SetMode must return the owned modem".into());
        };
        assert!(matches!(
            error,
            DstarError::Shell(ShellError::Nak {
                command: Command::SET_MODE,
                ..
            })
        ));
        let adapter = modem.shutdown().await?.into_transport();
        let recovered = adapter.shutdown_and_recover().await?;
        recovered.assert_complete();
        assert_eq!(recovered.writes().len(), 4);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn unrelated_ack_does_not_satisfy_config_deadline() -> Result<(), BoxTestErr> {
        let mut mock = initialization_transport(&[0xE0, 4, 0x70, 0x03])?;
        mock.expect_any_write();
        let modem = AsyncModem::spawn(StreamAdapter::new(mock));
        let started = tokio::time::Instant::now();
        let Err((modem, error)) =
            DstarModem::initialize(modem, test_config()?, test_wire_config()?).await
        else {
            return Err("an unrelated ACK must not initialize D-STAR".into());
        };
        assert!(matches!(
            error,
            DstarError::Shell(ShellError::ResponseTimeout)
        ));
        assert_eq!(started.elapsed(), Duration::from_secs(2));
        let adapter = modem.shutdown().await?.into_transport();
        let recovered = adapter.shutdown_and_recover().await?;
        recovered.assert_complete();
        assert!(
            recovered
                .writes()
                .iter()
                .all(|bytes| bytes != &[0xE0, 4, 0x03, 1])
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_event_wait_does_not_consume_the_next_header() -> Result<(), BoxTestErr> {
        let header = test_header("W1AW", *b"CQCQCQ  ")?;
        let mut frame = vec![0xE0, 44, 0x10];
        frame.extend_from_slice(&header.encode());
        let mut runtime = started_gateway(&[(&frame, 1000)]).await?;
        assert!(matches!(
            runtime.next_event().await?,
            Some(DstarEvent::ModemEvent(Event::Ack {
                command: Command::SET_MODE
            }))
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(1), runtime.next_event())
                .await
                .is_err()
        );
        runtime.set_event_timeout(Duration::from_secs(2));
        assert!(
            matches!(runtime.next_event().await?, Some(DstarEvent::VoiceStart(actual)) if actual == header)
        );
        assert!(matches!(
            runtime.next_event().await?,
            Some(DstarEvent::StationHeard(_))
        ));
        Ok(())
    }

    #[tokio::test]
    async fn the_end_of_a_call_leaves_nothing_of_it() -> Result<(), BoxTestErr> {
        let mut runtime = started_gateway(&[]).await?;
        runtime.handle_voice_start(test_header("W1AW", *b"       E")?);
        runtime.pending_events.clear();
        runtime.handle_voice_data(VoiceFrame {
            ambe: [0x55; 9],
            slow_data: [0x11; 3],
        });
        assert_eq!(recorded(&runtime), Some(1), "the call is recorded");
        assert!(
            matches!(runtime.on_eot(), DstarEvent::VoiceEnd),
            "the event of the end"
        );
        assert!(!runtime.is_receiving(), "the call is over");
        assert_eq!(runtime.current_header(), None, "and its header is gone");
        assert_eq!(recorded(&runtime), None, "the recording is on its way");
        assert_eq!(
            runtime.text.next_sequence,
            FrameSequence::ZERO,
            "the next stream begins with frame 0"
        );
        assert!(
            runtime.pending_events.is_empty(),
            "nothing else follows: {:?}",
            runtime.pending_events
        );
        Ok(())
    }

    /// How many voice frames of the present call are recorded, `None` without a
    /// recording.
    fn recorded<S>(modem: &DstarModem<S>) -> Option<usize> {
        modem.recording.as_ref().map(|call| call.voice.len())
    }

    #[tokio::test(start_paused = true)]
    async fn echo_recording_overflow_discards_the_entire_recording() -> Result<(), BoxTestErr> {
        assert_eq!(MAX_ECHO_RECORDING_FRAMES, 3000);
        let mut runtime = started_gateway(&[]).await?;
        runtime.handle_voice_start(test_header("W1AW", *b"       E")?);
        runtime.pending_events.clear();
        let frame = VoiceFrame {
            ambe: [0x55; 9],
            slow_data: [0x11; 3],
        };
        for _ in 0..MAX_ECHO_RECORDING_FRAMES {
            runtime.handle_voice_data(frame);
        }
        assert_eq!(
            recorded(&runtime),
            Some(MAX_ECHO_RECORDING_FRAMES),
            "a call of this length is recorded"
        );

        runtime.handle_voice_data(frame);
        assert_eq!(recorded(&runtime), None, "no prefix may remain playable");
        assert!(
            runtime.is_receiving(),
            "recording policy must not discard RX"
        );
        assert!(matches!(
            runtime.pending_events.front(),
            Some(DstarEvent::EchoRecordingAborted { frame_limit })
                if *frame_limit == MAX_ECHO_RECORDING_FRAMES
        ));
        for _ in 0..MAX_ECHO_RECORDING_FRAMES {
            runtime.handle_voice_data(frame);
        }
        assert_eq!(recorded(&runtime), None, "the call is not recorded again");
        assert_eq!(runtime.pending_events.len(), 1, "abort is emitted once");
        assert!(
            matches!(runtime.on_eot(), DstarEvent::VoiceEnd),
            "the call ends as any other"
        );

        let adapter = runtime.into_modem().shutdown().await?.into_transport();
        let recovered = adapter.shutdown_and_recover().await?;
        assert!(
            recovered
                .writes()
                .iter()
                .all(|bytes| { !matches!(bytes.get(2), Some(0x10 | 0x11 | 0x13)) }),
            "an oversized echo must submit no header, voice, or EOT"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn echo_overflow_preserves_frame_order_and_allows_a_new_recording()
    -> Result<(), BoxTestErr> {
        let mut runtime = started_gateway(&[]).await?;
        runtime.handle_voice_start(test_header("W1AW", *b"       E")?);
        runtime.pending_events.clear();
        let frame = VoiceFrame {
            ambe: [0x55; 9],
            slow_data: [0x11; 3],
        };
        for _ in 0..MAX_ECHO_RECORDING_FRAMES {
            runtime.handle_voice_data(frame);
        }
        let bytes = [
            0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x11, 0x11, 0x11,
        ];
        assert!(matches!(
            runtime.dispatch_event(Event::DstarDataRx { bytes })?,
            Some(DstarEvent::VoiceData(actual)) if actual == frame
        ));
        assert!(matches!(
            runtime.next_event().await?,
            Some(DstarEvent::EchoRecordingAborted { .. })
        ));
        assert!(
            matches!(runtime.on_eot(), DstarEvent::VoiceEnd),
            "the call that was too long ends"
        );
        runtime.handle_voice_start(test_header("W1AW", *b"       E")?);
        runtime.pending_events.clear();
        runtime.handle_voice_data(frame);
        assert_eq!(recorded(&runtime), Some(1), "the next call is recorded");
        Ok(())
    }

    /// A connection whose writes no longer return after the first `remaining` ones.
    struct LimitedWrites {
        inner: MockTransport,
        remaining: usize,
    }

    impl kenwood_transport::Transport for LimitedWrites {
        async fn write(&mut self, bytes: &[u8]) -> Result<(), kenwood_transport::TransportError> {
            if self.remaining == 0 {
                return std::future::pending().await;
            }
            self.remaining -= 1;
            self.inner.write(bytes).await
        }

        async fn read(
            &mut self,
            bytes: &mut [u8],
        ) -> Result<usize, kenwood_transport::TransportError> {
            self.inner.read(bytes).await
        }

        async fn close(&mut self) -> Result<(), kenwood_transport::TransportError> {
            self.inner.close().await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn poll_status_deadline_includes_a_stalled_request_write() -> Result<(), BoxTestErr> {
        let mut mock = initialization_transport(&[0xE0, 4, 0x70, 0x02])?;
        mock.expect(&[0xE0, 4, 0x03, 1], &[0xE0, 4, 0x70, 0x03]);
        let modem = AsyncModem::spawn(StreamAdapter::new(LimitedWrites {
            inner: mock,
            remaining: 4,
        }));
        let mut runtime = DstarModem::initialize(modem, test_config()?, test_wire_config()?)
            .await
            .map_err(|(_, error)| error)?;
        let started = tokio::time::Instant::now();
        let result = runtime.poll_status().await;
        assert!(matches!(
            result,
            Err(DstarError::Timeout(STATUS_POLL_TIMEOUT))
        ));
        assert_eq!(started.elapsed(), STATUS_POLL_TIMEOUT);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn poll_status_deadline_includes_the_echo_and_keeps_the_voice_end()
    -> Result<(), BoxTestErr> {
        let mut mock = initialization_transport(&[0xE0, 4, 0x70, 0x02])?;
        mock.expect(&[0xE0, 4, 0x03, 1], &[0xE0, 4, 0x70, 0x03, 0xE0, 3, 0x13]);
        mock.expect_any_write();
        let modem = AsyncModem::spawn(StreamAdapter::new(LimitedWrites {
            inner: mock,
            remaining: 5,
        }));
        let mut runtime = DstarModem::initialize(modem, test_config()?, test_wire_config()?)
            .await
            .map_err(|(_, error)| error)?;
        runtime.handle_voice_start(test_header("W1AW", *b"       E")?);
        runtime.pending_events.clear();
        runtime.handle_voice_data(VoiceFrame {
            ambe: [0x55; 9],
            slow_data: [0x11; 3],
        });
        let started = tokio::time::Instant::now();
        // The question for the status is written. The next one of the modem task never
        // returns, so the echo waits.
        let result = runtime.poll_status().await;
        assert!(
            matches!(result, Err(DstarError::Timeout(STATUS_POLL_TIMEOUT))),
            "no status came: {result:?}"
        );
        assert_eq!(
            started.elapsed(),
            STATUS_POLL_TIMEOUT,
            "the echo makes the wait no longer"
        );
        assert!(!runtime.is_receiving(), "the call has ended");
        assert!(
            runtime
                .pending_events
                .iter()
                .any(|event| matches!(event, DstarEvent::VoiceEnd)),
            "and its end is kept: {:?}",
            runtime.pending_events
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn poll_status_unrelated_traffic_cannot_extend_the_deadline() -> Result<(), BoxTestErr> {
        let lost = &[0xE0, 3, 0x12][..];
        let mut runtime = started_gateway(&[(lost, 400); 6]).await?;
        let started = tokio::time::Instant::now();
        let result = runtime.poll_status().await;
        assert!(
            matches!(result, Err(DstarError::Timeout(duration)) if duration == Duration::from_secs(2))
        );
        assert_eq!(started.elapsed(), Duration::from_secs(2));
        assert!(
            runtime.pending_events.iter().any(|event| matches!(
                event,
                DstarEvent::ProtocolViolation(DstarProtocolViolation::SignalLostWithoutHeader)
            )),
            "unrelated receive events must remain available after timeout"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_limit_of_zero_keeps_no_station() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                use dstar_gateway_core::Suffix;

                let mut gateway = started_gateway(&[]).await?;
                gateway.config.max_last_heard = 0;
                gateway.handle_voice_start(DstarHeader {
                    flags: dstar_gateway_core::HeaderFlags::NONE,
                    rpt2: "DIRECT".parse()?,
                    rpt1: "DIRECT".parse()?,
                    ur_call: "CQCQCQ".parse()?,
                    my_call: "W1AW".parse()?,
                    my_suffix: Suffix::from_wire_bytes(*b"    "),
                });

                assert_eq!(gateway.last_heard(), []);
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn unrepresentable_event_timeout_returns_an_error_before_waiting()
    -> Result<(), BoxTestErr> {
        let mut gateway = started_gateway(&[]).await?;
        gateway.set_event_timeout(Duration::MAX);
        let result = gateway.next_event().await;
        assert!(
            matches!(result, Err(DstarError::InvalidEventTimeout { timeout })
            if timeout == Duration::MAX),
            "{result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn header_emits_voice_start_then_station_heard() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut gateway = started_gateway(&[]).await?;
                let header = test_header("W1AW", *b"CQCQCQ  ")?;

                let primary = gateway.dispatch_event(Event::DstarHeaderRx {
                    bytes: header.encode(),
                })?;
                assert!(matches!(primary, Some(DstarEvent::VoiceStart(got)) if got == header));

                let followup = gateway.pending_events.pop_front();
                assert!(matches!(
                    followup,
                    Some(DstarEvent::StationHeard(LastHeardEntry {
                        callsign,
                        destination,
                        ..
                    })) if callsign.text() == Ok("W1AW") && destination.text() == Ok("CQCQCQ")
                ));
                assert_eq!(gateway.last_heard().len(), 1);
                assert_eq!(
                    gateway
                        .last_heard()
                        .first()
                        .unwrap_or_else(|| unreachable!("one station was just recorded"))
                        .callsign,
                    "W1AW".parse::<Callsign>()?.into()
                );
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn station_heard_keeps_bytes_that_are_no_text() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut gateway = started_gateway(&[]).await?;
                let mut header = test_header("W1AW", *b"CQCQCQ  ")?;
                let my_call = [b'W', b'1', 0xFF, b'W', b' ', b' ', b' ', b' '];
                let my_suffix = [b'P', 0x00, b' ', b' '];
                header.my_call = Callsign::from_wire_bytes(my_call);
                header.my_suffix = Suffix::from_wire_bytes(my_suffix);

                gateway.handle_voice_start(header);
                let Some(DstarEvent::StationHeard(entry)) = gateway.pending_events.pop_front()
                else {
                    unreachable!("voice start must queue its exact last-heard entry");
                };
                assert_eq!(entry.callsign.as_bytes(), &my_call);
                assert_eq!(entry.suffix.as_bytes(), &my_suffix);
                assert!(entry.callsign.text().is_err());
                assert!(entry.suffix.text().is_err());
                let stored = gateway
                    .last_heard()
                    .first()
                    .unwrap_or_else(|| unreachable!("the heard station was stored"));
                assert_eq!(stored.callsign.as_bytes(), &my_call);
                assert_eq!(stored.suffix.as_bytes(), &my_suffix);
                Ok(())
            })
            .await
    }

    /// Receive frames with this slow data and return the text that follows the
    /// end of the transmission.
    async fn received_text(
        slow_data: impl IntoIterator<Item = [u8; 3]>,
    ) -> Result<Option<SlowDataTextMessage>, BoxTestErr> {
        let mut gateway = started_gateway(&[]).await?;
        gateway.handle_voice_start(test_header("W1AW", *b"CQCQCQ  ")?);
        gateway.pending_events.clear();
        for slow_data in slow_data {
            gateway.handle_voice_data(VoiceFrame {
                slow_data,
                ..VoiceFrame::silence()
            });
        }
        assert!(
            matches!(gateway.on_eot(), DstarEvent::VoiceEnd),
            "the end comes before the text"
        );
        Ok(gateway.pending_events.pop_front().and_then(|event| {
            if let DstarEvent::TextMessage(message) = event {
                Some(message)
            } else {
                None
            }
        }))
    }

    #[tokio::test]
    async fn text_event_preserves_invalid_slow_data_bytes() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let sent = SlowDataTextMessage::from_wire_bytes(*b"A\xFFCDEFGHIJKLMNOPQRST");
                let fragments = sent.blocks().into_iter().flat_map(SlowDataBlock::fragments);
                let message = received_text(std::iter::once(DSTAR_SYNC_BYTES).chain(fragments))
                    .await?
                    .ok_or("a complete text message must follow the voice end")?;
                assert_eq!(message, sent, "the bytes as received");
                assert_eq!(
                    message.text(),
                    Err(WireTextError {
                        index: 1,
                        byte: 0xFF,
                    }),
                    "no replacement character hides the byte"
                );
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn frames_are_numbered_from_the_synchronization_pattern() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let sent: SlowDataTextMessage = "a short message".parse()?;
                for frames_before in 0..=21 {
                    let filler = std::iter::repeat_n([0x16, 0x29, 0xF5], frames_before);
                    let fragments = sent.blocks().into_iter().flat_map(SlowDataBlock::fragments);
                    let frames = filler.chain([DSTAR_SYNC_BYTES]).chain(fragments);
                    assert_eq!(
                        received_text(frames).await?,
                        Some(sent),
                        "{frames_before} frames before the pattern"
                    );
                }
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn header_link_command_uses_validated_reflector_types() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut gateway = started_gateway(&[]).await?;
                let header = test_header("W1AW", *b"REF001AL")?;

                gateway.handle_voice_start(header);
                assert!(matches!(
                    gateway.pending_events.pop_front(),
                    Some(DstarEvent::StationHeard(_))
                ));
                let Some(DstarEvent::UrCallCommand(UrCallAction::Link { reflector, module })) =
                    gateway.pending_events.pop_front()
                else {
                    unreachable!("a link must be an event of its own");
                };
                assert_eq!(reflector, "REF001".parse()?, "reflector");
                assert_eq!(module, Module::A, "module");
                assert!(gateway.pending_events.is_empty());
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn a_urcall_that_is_no_text_is_no_command() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut gateway = started_gateway(&[]).await?;
                let opaque = [b'R', b'E', b'F', 0xff, b'0', b'1', b'A', b'L'];
                let header = test_header("W1AW", opaque)?;

                gateway.handle_voice_start(header);
                assert!(matches!(
                    gateway.pending_events.pop_front(),
                    Some(DstarEvent::StationHeard(_))
                ));
                assert!(gateway.pending_events.is_empty());
                assert_eq!(recorded(&gateway), None, "it is no call to the echo");
                assert_eq!(
                    gateway
                        .current_header()
                        .unwrap_or_else(|| unreachable!("the received stream is active"))
                        .ur_call
                        .as_bytes(),
                    &opaque
                );
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn a_second_header_ends_the_transmission_before_it() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut gateway = started_gateway(&[]).await?;
                let first = test_header("W1AW", *b"       E")?;
                let second = test_header("N0CALL", *b"CQCQCQ  ")?;

                let first_event = gateway.dispatch_event(Event::DstarHeaderRx {
                    bytes: first.encode(),
                })?;
                assert!(matches!(first_event, Some(DstarEvent::VoiceStart(_))));
                gateway.handle_voice_data(VoiceFrame {
                    ambe: [0x11; 9],
                    slow_data: [0x22; 3],
                });
                assert_eq!(recorded(&gateway), Some(1), "the first call is recorded");
                gateway.pending_events.clear();

                let boundary = gateway.dispatch_event(Event::DstarHeaderRx {
                    bytes: second.encode(),
                })?;
                assert!(matches!(boundary, Some(DstarEvent::VoiceLost)));
                assert!(matches!(
                    gateway.pending_events.pop_front(),
                    Some(DstarEvent::VoiceStart(got)) if got == second
                ));
                assert!(matches!(
                    gateway.pending_events.pop_front(),
                    Some(DstarEvent::StationHeard(entry)) if entry.callsign.text() == Ok("N0CALL")
                ));
                assert!(gateway.pending_events.is_empty());
                assert_eq!(gateway.current_header(), Some(&second));
                assert_eq!(recorded(&gateway), None, "the recording is dropped");
                assert_eq!(
                    gateway.text.next_sequence,
                    FrameSequence::ZERO,
                    "the next frame is the first of a stream"
                );
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn lost_clears_echo_and_slow_data_stream_state() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut gateway = started_gateway(&[]).await?;
                let header = test_header("W1AW", *b"       E")?;
                let _start = gateway.dispatch_event(Event::DstarHeaderRx {
                    bytes: header.encode(),
                })?;
                gateway.pending_events.clear();
                let _data = gateway.dispatch_event(Event::DstarDataRx { bytes: [0x55; 12] })?;
                assert_eq!(recorded(&gateway), Some(1), "the call is recorded");
                assert_eq!(
                    gateway.text.next_sequence,
                    FrameSequence::ZERO.next(),
                    "one frame came"
                );

                let lost = gateway.dispatch_event(Event::DstarLost)?;
                assert!(matches!(lost, Some(DstarEvent::VoiceLost)));
                assert!(!gateway.is_receiving());
                assert!(gateway.current_header().is_none());
                assert_eq!(recorded(&gateway), None, "the recording is dropped");
                assert_eq!(
                    gateway.text.next_sequence,
                    FrameSequence::ZERO,
                    "the next frame is the first of a stream"
                );
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn voice_end_and_loss_without_a_header_are_reported() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut gateway = started_gateway(&[]).await?;
                let bytes = [0xA5; 12];

                let data = gateway.dispatch_event(Event::DstarDataRx { bytes })?;
                assert!(matches!(
                    data,
                    Some(DstarEvent::ProtocolViolation(
                        DstarProtocolViolation::VoiceDataWithoutHeader { frame }
                    )) if frame.ambe == [0xA5; 9] && frame.slow_data == [0xA5; 3]
                ));
                assert!(!gateway.is_receiving());
                assert_eq!(
                    gateway.text.next_sequence,
                    FrameSequence::ZERO,
                    "a frame without a header does not count"
                );

                let eot = gateway.dispatch_event(Event::DstarEot)?;
                assert!(matches!(
                    eot,
                    Some(DstarEvent::ProtocolViolation(
                        DstarProtocolViolation::EndOfTransmissionWithoutHeader
                    ))
                ));
                assert!(!gateway.is_receiving());

                let lost = gateway.dispatch_event(Event::DstarLost)?;
                assert!(matches!(
                    lost,
                    Some(DstarEvent::ProtocolViolation(
                        DstarProtocolViolation::SignalLostWithoutHeader
                    ))
                ));
                assert!(!gateway.is_receiving());
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn other_modem_events_are_passed_on_as_they_are() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut gateway = started_gateway(&[]).await?;

                let dropped = gateway.dispatch_event(Event::TxDropped { frames: 7 })?;
                assert!(matches!(
                    dropped,
                    Some(DstarEvent::ModemEvent(Event::TxDropped { frames: 7 }))
                ));

                let violation = gateway.dispatch_event(Event::ProtocolViolation {
                    command: Command::P25_LDU,
                    detail: "expected 12 payload bytes, got 11".to_owned(),
                })?;
                assert!(matches!(
                    violation,
                    Some(DstarEvent::ModemEvent(Event::ProtocolViolation {
                        command: Command::P25_LDU,
                        detail,
                    })) if detail == "expected 12 payload bytes, got 11"
                ));

                let payload = vec![0x00, 0x7F, 0x80, 0xFF];
                let unhandled = gateway.dispatch_event(Event::UnhandledResponse {
                    command: Command::DMR_LOST1,
                    payload: payload.clone(),
                })?;
                assert!(matches!(
                    unhandled,
                    Some(DstarEvent::ModemEvent(Event::UnhandledResponse {
                        command: Command::DMR_LOST1,
                        payload: actual,
                    })) if actual == payload
                ));
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn raw_event_loss_resets_stream_and_queues_voice_lost() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut gateway = started_gateway(&[]).await?;
                let header = test_header("W1AW", *b"       E")?;
                let _start = gateway.dispatch_event(Event::DstarHeaderRx {
                    bytes: header.encode(),
                })?;
                gateway.pending_events.clear();
                let _data = gateway.dispatch_event(Event::DstarDataRx { bytes: [0x33; 12] })?;
                assert_eq!(recorded(&gateway), Some(1), "the call is recorded");

                let loss = gateway.dispatch_event(Event::EventsDropped { count: 17 })?;
                assert!(matches!(
                    loss,
                    Some(DstarEvent::EventsDropped { count: 17 })
                ));
                assert!(matches!(
                    gateway.pending_events.pop_front(),
                    Some(DstarEvent::VoiceLost)
                ));
                assert!(!gateway.is_receiving());
                assert!(gateway.current_header().is_none());
                assert_eq!(recorded(&gateway), None, "the recording is dropped");
                assert_eq!(
                    gateway.text.next_sequence,
                    FrameSequence::ZERO,
                    "the next frame is the first of a stream"
                );
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn every_call_after_the_end_of_the_stream_is_an_error() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                // A read of zero bytes is the end of the stream.
                let mut gateway = started_gateway(&[(&[], 300)]).await?;
                gateway.set_event_timeout(Duration::from_millis(200));

                let mut saw_error = false;
                for _ in 0..20 {
                    if gateway.next_event().await.is_err() {
                        saw_error = true;
                        break;
                    }
                }
                assert!(saw_error, "the end of the stream is an error");

                let after = gateway.next_event().await;
                assert!(
                    after.is_err(),
                    "the next call returns an error, too: {after:?}"
                );
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn poll_status_queues_voice_events_instead_of_discarding() -> Result<(), BoxTestErr> {
        tokio::task::LocalSet::new()
            .run_until(async {
                // The header arrives before the status.
                let header_frame = {
                    let mut f = vec![0xE0u8, 44, 0x10];
                    f.extend_from_slice(&[0x20u8; 41]);
                    f
                };
                let status_frame: &[u8] = &[0xE0, 15, 0x01, 1, 0, 0, 10, 0, 0, 0, 0, 0, 0, 0, 0];
                let mut gateway =
                    started_gateway(&[(header_frame.as_slice(), 300), (status_frame, 350)]).await?;
                gateway.set_event_timeout(Duration::from_millis(200));

                tokio::time::sleep(Duration::from_millis(250)).await;
                let status = gateway.poll_status().await?;
                assert_eq!(status.dstar_space, 10);

                let mut observed = Vec::new();
                for _ in 0..4 {
                    let Some(event) = gateway.next_event().await? else {
                        break;
                    };
                    let is_voice_start = matches!(event, DstarEvent::VoiceStart(_));
                    observed.push(event);
                    if is_voice_start {
                        break;
                    }
                }
                assert!(
                    observed
                        .iter()
                        .any(|event| matches!(event, DstarEvent::VoiceStart(_))),
                    "poll_status keeps the header for next_event: {observed:?}"
                );
                Ok(())
            })
            .await
    }

    #[test]
    fn non_terminal_events_map_to_none() {
        assert!(terminal_event_error(&Event::DstarEot).is_none());
        assert!(
            terminal_event_error(&Event::TxDropped { frames: 3 }).is_none(),
            "lost frames do not end the task"
        );
        assert!(
            terminal_event_error(&Event::ProtocolViolation {
                command: Command::GET_STATUS,
                detail: String::new(),
            })
            .is_none()
        );
        assert!(
            terminal_event_error(&Event::EventsDropped { count: 9 }).is_none(),
            "lost events do not end the task"
        );
    }

    #[test]
    fn shell_error_preserves_session_closed() {
        let err = DstarError::from(ShellError::SessionClosed);
        assert!(matches!(err, DstarError::Shell(ShellError::SessionClosed)));
    }

    #[test]
    fn shell_error_preserves_io_kind() {
        let err = DstarError::from(ShellError::Io(std::io::Error::from(
            std::io::ErrorKind::BrokenPipe,
        )));
        assert!(matches!(err, DstarError::Shell(ShellError::Io(error))
            if error.kind() == std::io::ErrorKind::BrokenPipe));
    }
}
