//! What becomes of the calls between the radio and a module of a reflector.
//!
//! [`Calls`] takes what either side sent and returns what to send and what to
//! tell. It neither waits nor sends.
//!
//! While the radio talks, it gets nothing. A call on the reflector that lasts
//! longer is heard from there on.

use std::fmt;
use std::mem;
use std::time::Duration;

use dstar_gateway::tokio_shell::fresh_stream_id;
use dstar_gateway_core::slowdata::filler;
use dstar_gateway_core::{
    AMBE_SILENCE, Callsign, DSTAR_SYNC_BYTES, DstarHeader, Event, FrameArrival, FrameOrder,
    FrameSequence, HeaderFlag, ProtocolKind, RelayRouting, RepeaterIdentity, SlowData,
    SlowDataCollector, SlowDataTextMessage, StreamId, Suffix, UrCallAction, VoiceEndReason,
    VoiceFrame,
};
use mmdvm::dstar::DstarEvent;

/// How long one voice frame lasts.
const FRAME: Duration = Duration::from_millis(20);

/// The link to a module of a reflector.
#[derive(Clone, Copy, Debug)]
pub(super) struct Route {
    /// The protocol of the link.
    pub(super) protocol: ProtocolKind,
    /// Its two ends.
    pub(super) ends: RelayRouting,
}

impl Route {
    /// Whether a call with this header is on the module.
    ///
    /// A `DPlus` reflector sends the calls of all its modules to every station
    /// (`xlxd/src/cdplusprotocol.cpp:294`). A gateway takes those that name its
    /// module as a repeater (`ircDDBGateway/Common/DPlusHandler.cpp:591`).
    fn has(&self, header: &DstarHeader) -> bool {
        let module = Callsign::from(RepeaterIdentity {
            callsign: self.ends.reflector,
            module: self.ends.reflector_module,
        });
        self.protocol != ProtocolKind::DPlus || [header.rpt1, header.rpt2].contains(&module)
    }
}

/// What to do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    /// Send this part of a call to the radio.
    Radio(Part),
    /// Send this part of a call to the reflector, in this stream.
    Reflector(StreamId, Part),
    /// Tell the person at the computer.
    Tell(News),
}

/// A part of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// The beginning.
    Header(DstarHeader),
    /// A voice frame with its number. A modem gets no number.
    Voice(FrameSequence, VoiceFrame),
    /// The end, with the number that the next frame would have had.
    End(FrameSequence),
}

/// The station that talks. It prints as `W1AW/ID51`, or as `W1AW` without a
/// suffix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Speaker {
    callsign: Callsign,
    suffix: Suffix,
}

impl Speaker {
    const fn of(header: &DstarHeader) -> Self {
        Self {
            callsign: header.my_call,
            suffix: header.my_suffix,
        }
    }
}

impl fmt::Display for Speaker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.callsign.text() == Ok("") {
            return formatter.write_str("a station without a callsign");
        }
        write!(formatter, "{}", self.callsign)?;
        if self.suffix == Suffix::EMPTY {
            Ok(())
        } else {
            write!(formatter, "/{}", self.suffix)
        }
    }
}

/// Where a call of the radio goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Destination {
    /// To the reflector.
    Reflector,
    /// To everybody, but there is no reflector.
    NoReflector,
    /// Back to the radio, when it has ended.
    Echo,
    /// To what this field names, which gets nothing.
    Other(Callsign),
}

/// What the person at the computer is told, in one line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum News {
    /// A station begins to talk on the reflector.
    StationTalks(Speaker),
    /// The radio begins to talk.
    RadioTalks(Speaker, Destination),
    /// The one who talks has sent this text along.
    Text(Speaker, SlowDataTextMessage),
    /// A call has ended.
    Ended {
        /// Who talked.
        speaker: Speaker,
        /// For how long.
        lasted: Duration,
        /// Whether the end of the call came, or only nothing more.
        is_complete: bool,
    },
    /// The echo does not repeat a call that lasts longer than this.
    TooLongForEcho(Duration),
}

impl fmt::Display for News {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StationTalks(speaker) => write!(formatter, "{speaker} talks."),
            Self::RadioTalks(speaker, destination) => match destination {
                Destination::Reflector => write!(formatter, "The radio talks as {speaker}."),
                Destination::NoReflector => write!(
                    formatter,
                    "The radio talks as {speaker}. No reflector is linked, so nobody hears it."
                ),
                Destination::Echo => write!(
                    formatter,
                    "The radio talks as {speaker} to the echo, which repeats it."
                ),
                Destination::Other(field) => write!(
                    formatter,
                    "The radio calls {} as {speaker}. Only calls to CQCQCQ go to the reflector.",
                    field.to_string().trim()
                ),
            },
            Self::Text(speaker, text) => write!(formatter, "{speaker} sends the text: {text}"),
            Self::Ended {
                speaker,
                lasted,
                is_complete,
            } => write!(
                formatter,
                "{speaker} {} after {:.1} seconds.",
                if *is_complete { "ended" } else { "broke off" },
                lasted.as_secs_f64()
            ),
            Self::TooLongForEcho(limit) => write!(
                formatter,
                "The echo repeats no call of more than {} seconds.",
                limit.as_secs()
            ),
        }
    }
}

/// A call that is running.
#[derive(Debug)]
struct Call {
    speaker: Speaker,
    lasted: Duration,
    slow_data: SlowDataCollector,
    /// The text that was told last.
    text: Option<SlowDataTextMessage>,
}

impl Call {
    const fn new(header: &DstarHeader) -> Self {
        Self {
            speaker: Speaker::of(header),
            lasted: Duration::ZERO,
            slow_data: SlowDataCollector::new(),
            text: None,
        }
    }

    /// Take a frame, and tell the text that it completes. Stations repeat their
    /// text during the call, but it is told once.
    fn hear(&mut self, number: FrameSequence, frame: &VoiceFrame) -> Vec<Action> {
        self.lasted = self.lasted.saturating_add(FRAME);
        let mut news = Vec::new();
        for received in self.slow_data.push(number, frame.slow_data) {
            if let Ok(SlowData::Text(text)) = received
                && text.text() != Ok("")
                && self.text.replace(text) != Some(text)
            {
                news.push(Action::Tell(News::Text(self.speaker, text)));
            }
        }
        news
    }

    /// Tell the end of the call.
    const fn end(&self, is_complete: bool) -> Action {
        Action::Tell(News::Ended {
            speaker: self.speaker,
            lasted: self.lasted,
            is_complete,
        })
    }
}

/// A call on the reflector.
#[derive(Debug)]
struct Heard {
    call: Call,
    stream: StreamId,
    /// The header for the radio.
    header: DstarHeader,
    order: FrameOrder,
    /// The number of the next frame.
    due: FrameSequence,
    /// Whether the radio has the header, and not yet the end.
    sounds: bool,
}

impl Heard {
    /// What the radio gets for a frame: silence for the frames that are missing
    /// before it, and the frame itself. Nothing for one that comes too late.
    fn in_order(&mut self, number: FrameSequence, frame: VoiceFrame) -> Vec<Part> {
        let arrival = self.order.observe(number);
        if arrival == FrameArrival::Late {
            return Vec::new();
        }
        let mut parts = Vec::new();
        for _ in 0..arrival.concealed() {
            let silence = VoiceFrame {
                ambe: AMBE_SILENCE,
                slow_data: filler(self.due),
            };
            parts.push(Part::Voice(self.due, silence));
            self.due = self.due.next();
        }
        self.due = number.next();
        parts.push(Part::Voice(number, frame));
        parts
    }
}

/// A call from the radio.
#[derive(Debug)]
struct Spoken {
    call: Call,
    /// The stream on the reflector, if the call goes there.
    stream: Option<StreamId>,
    /// The number of the next frame, which the modem does not send.
    due: FrameSequence,
}

/// The calls that are running.
#[derive(Debug)]
pub(super) struct Calls {
    link: Option<Route>,
    heard: Option<Heard>,
    spoken: Option<Spoken>,
}

impl Calls {
    /// No call is running. `link` is `None` without a reflector.
    pub(super) const fn new(link: Option<Route>) -> Self {
        Self {
            link,
            heard: None,
            spoken: None,
        }
    }

    /// Take an event of the link.
    pub(super) fn on_reflector(&mut self, event: &Event) -> Vec<Action> {
        match *event {
            Event::VoiceStart {
                stream_id, header, ..
            } => self.station_begins(stream_id, &header),
            Event::VoiceFrame {
                stream_id,
                seq,
                frame,
            } if self.hears(stream_id) => self.station_talks(seq, frame),
            Event::VoiceEnd { stream_id, reason } if self.hears(stream_id) => {
                self.station_ends(reason == VoiceEndReason::Eot)
            }
            _ => Vec::new(),
        }
    }

    /// Take an event of the radio's modem.
    pub(super) fn on_radio(&mut self, event: &DstarEvent) -> Vec<Action> {
        match event {
            DstarEvent::VoiceStart(header) => self.radio_begins(header),
            DstarEvent::VoiceData(frame) => self.radio_talks(*frame),
            DstarEvent::VoiceEnd => self.radio_ends(true),
            DstarEvent::VoiceLost => self.radio_ends(false),
            DstarEvent::EchoRecordingAborted { frame_limit } => {
                let frames = u32::try_from(*frame_limit).unwrap_or(u32::MAX);
                let limit = FRAME.saturating_mul(frames);
                vec![Action::Tell(News::TooLongForEcho(limit))]
            }
            _ => Vec::new(),
        }
    }

    /// End what is running, because the program ends.
    pub(super) fn end(&mut self) -> Vec<Action> {
        let mut actions = self.station_ends(false);
        actions.extend(self.radio_ends(false));
        actions
    }

    /// Whether this is the running call on the reflector.
    fn hears(&self, stream: StreamId) -> bool {
        self.heard
            .as_ref()
            .is_some_and(|heard| heard.stream == stream)
    }

    fn station_begins(&mut self, stream: StreamId, header: &DstarHeader) -> Vec<Action> {
        // A call whose end was lost is over when the next one begins.
        let mut actions = self.station_ends(false);
        let Some(link) = self.link.filter(|link| link.has(header)) else {
            return actions;
        };
        let RelayRouting {
            operator,
            local_module,
            ..
        } = link.ends;
        let call = Call::new(header);
        actions.push(Action::Tell(News::StationTalks(call.speaker)));
        self.heard = Some(Heard {
            call,
            stream,
            header: DstarHeader::for_radio_relay(operator, local_module, header),
            order: FrameOrder::new(),
            due: FrameSequence::ZERO,
            sounds: false,
        });
        actions
    }

    fn station_talks(&mut self, number: u8, frame: VoiceFrame) -> Vec<Action> {
        let (Some(heard), Some(number)) = (&mut self.heard, FrameSequence::new(number)) else {
            return Vec::new();
        };
        let parts = heard.in_order(number, frame);
        if parts.is_empty() {
            return Vec::new();
        }
        let mut actions = Vec::new();
        if self.spoken.is_none() {
            if !mem::replace(&mut heard.sounds, true) {
                actions.push(Action::Radio(Part::Header(heard.header)));
            }
            actions.extend(parts.into_iter().map(Action::Radio));
        }
        actions.extend(heard.call.hear(number, &frame));
        actions
    }

    fn station_ends(&mut self, is_complete: bool) -> Vec<Action> {
        let Some(heard) = self.heard.take() else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        if heard.sounds {
            actions.push(Action::Radio(Part::End(heard.due)));
        }
        actions.push(heard.call.end(is_complete));
        actions
    }

    fn radio_begins(&mut self, header: &DstarHeader) -> Vec<Action> {
        let mut actions = self.radio_ends(false);
        if let Some(heard) = &mut self.heard
            && mem::take(&mut heard.sounds)
        {
            actions.push(Action::Radio(Part::End(heard.due)));
        }
        let mut stream = None;
        let destination = match (UrCallAction::from(header.ur_call), self.link) {
            (UrCallAction::Cq, Some(link)) => {
                let id = fresh_stream_id();
                stream = Some(id);
                // MMDVMHost/DStarControl.cpp:607 clears this flag, too.
                let flags = header.flags.with(HeaderFlag::Repeater, false);
                let relayed = DstarHeader::for_relay(link.ends, header.my_call, header.my_suffix);
                let relayed = Part::Header(relayed.with_flags(flags));
                actions.push(Action::Reflector(id, relayed));
                Destination::Reflector
            }
            (UrCallAction::Cq, None) => Destination::NoReflector,
            (UrCallAction::Echo, _) => Destination::Echo,
            _ => Destination::Other(header.ur_call),
        };
        let call = Call::new(header);
        actions.push(Action::Tell(News::RadioTalks(call.speaker, destination)));
        self.spoken = Some(Spoken {
            call,
            stream,
            due: FrameSequence::ZERO,
        });
        actions
    }

    fn radio_talks(&mut self, frame: VoiceFrame) -> Vec<Action> {
        let Some(spoken) = &mut self.spoken else {
            return Vec::new();
        };
        if frame.slow_data == DSTAR_SYNC_BYTES {
            spoken.due = FrameSequence::ZERO;
        }
        let number = spoken.due;
        spoken.due = number.next();
        let mut actions = Vec::new();
        if let Some(stream) = spoken.stream {
            actions.push(Action::Reflector(stream, Part::Voice(number, frame)));
        }
        actions.extend(spoken.call.hear(number, &frame));
        actions
    }

    fn radio_ends(&mut self, is_complete: bool) -> Vec<Action> {
        let Some(spoken) = self.spoken.take() else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        if let Some(stream) = spoken.stream {
            actions.push(Action::Reflector(stream, Part::End(spoken.due)));
        }
        actions.push(spoken.call.end(is_complete));
        actions
    }
}
