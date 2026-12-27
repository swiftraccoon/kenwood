//! What becomes of the calls between the radio and a module of a reflector.
//!
//! [`Calls`] takes what either side sent and returns what to send and what to
//! tell. It neither waits nor sends.
//!
//! While the radio talks, it gets nothing. A call on the reflector that lasts
//! longer is heard from there on.

use std::iter;
use std::mem;
use std::time::Duration;

use dstar_gateway::tokio_shell::fresh_stream_id;
use dstar_gateway_core::slowdata::filler;
use dstar_gateway_core::{
    AMBE_SILENCE, Callsign, DSTAR_SYNC_BYTES, DstarHeader, Event, FrameArrival, FrameOrder,
    FrameSequence, HeaderFlag, HeaderFlags, Module, RelayRouting, RepeaterIdentity, SlowData,
    SlowDataBlock, SlowDataCollector, SlowDataTextMessage, StreamId, Suffix, UrCallAction,
    VoiceEndReason, VoiceFrame,
};
use mmdvm::dstar::DstarEvent;

use crate::StationCallsign;
use crate::event::{Destination, DialedCommand, Speaker, StationEvent};

#[cfg(test)]
mod tests;

/// How long one voice frame lasts.
const FRAME: Duration = Duration::from_millis(20);

/// How many frames an answer to the radio has. A text takes nine, and the
/// numbers of the frames begin again after 21.
const ANSWER_FRAMES: usize = 21;

/// What to do next.
#[derive(Clone, Debug)]
pub(crate) enum Action {
    /// Send this part of a call to the radio.
    Radio(Part),
    /// Send this part of a call to the reflector, in this stream.
    Reflector(StreamId, Part),
    /// Tell the program.
    Tell(StationEvent),
}

/// A part of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// The beginning.
    Header(DstarHeader),
    /// A voice frame with its number. A modem gets no number.
    Voice(FrameSequence, VoiceFrame),
    /// The end, with the number that the next frame would have had.
    End(FrameSequence),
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
                let speaker = self.speaker;
                news.push(Action::Tell(StationEvent::Text { speaker, text }));
            }
        }
        news
    }

    /// Tell the end of the call.
    const fn end(&self, is_complete: bool) -> Action {
        Action::Tell(StationEvent::Ended {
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
    /// `None` for a command, of which nothing more is told.
    call: Option<Call>,
    /// The stream on the reflector, if the call goes there.
    stream: Option<StreamId>,
    /// The number of the next frame, which the modem does not send.
    due: FrameSequence,
}

/// The calls that are running.
#[derive(Debug)]
pub(crate) struct Calls {
    callsign: StationCallsign,
    link: Option<RelayRouting>,
    /// Without a radio, nothing is told of the calls on the reflector.
    has_radio: bool,
    heard: Option<Heard>,
    spoken: Option<Spoken>,
    /// What the radio gets as soon as it does not talk.
    answer: Option<SlowDataTextMessage>,
}

impl Calls {
    /// No call is running, and there is neither a link nor a radio.
    pub(crate) const fn new(callsign: StationCallsign) -> Self {
        Self {
            callsign,
            link: None,
            has_radio: false,
            heard: None,
            spoken: None,
            answer: None,
        }
    }

    /// The reflector is linked.
    pub(crate) const fn link(&mut self, routing: RelayRouting) {
        self.link = Some(routing);
    }

    /// The link ends, and with it every call there. The radio can go on talking.
    pub(crate) fn unlink(&mut self) -> Vec<Action> {
        let mut actions = self.station_ends(false);
        if let Some(spoken) = &mut self.spoken
            && let Some(stream) = spoken.stream.take()
        {
            actions.push(Action::Reflector(stream, Part::End(spoken.due)));
        }
        self.link = None;
        actions
    }

    /// The radio is there. It hears the rest of a call that is running.
    pub(crate) fn attach(&mut self) -> Vec<Action> {
        self.has_radio = true;
        let mut actions = Vec::new();
        if let Some(Heard { call, .. }) = &mut self.heard {
            call.text = None;
            actions.push(Action::Tell(StationEvent::StationTalks(call.speaker)));
        }
        actions
    }

    /// The radio goes, and both calls end for it. The next radio hears the rest of
    /// the call on the reflector.
    pub(crate) fn detach(&mut self) -> Vec<Action> {
        let mut actions = Vec::from_iter(self.cut());
        if let Some(Heard { call, .. }) = &self.heard
            && self.has_radio
        {
            actions.push(call.end(false));
        }
        actions.extend(self.radio_ends(false));
        self.has_radio = false;
        self.answer = None;
        actions
    }

    /// Say this to the radio, in a call without voice, as soon as it does not talk.
    pub(crate) fn answer(&mut self, text: SlowDataTextMessage) -> Vec<Action> {
        if self.has_radio {
            self.answer = Some(text);
        }
        self.give_answer()
    }

    /// Take an event of the link.
    pub(crate) fn on_reflector(&mut self, event: &Event) -> Vec<Action> {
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
    pub(crate) fn on_radio(&mut self, event: &DstarEvent) -> Vec<Action> {
        match event {
            DstarEvent::VoiceStart(header) => self.radio_begins(header),
            DstarEvent::VoiceData(frame) => self.radio_talks(*frame),
            DstarEvent::VoiceEnd | DstarEvent::VoiceLost => {
                let mut actions = self.radio_ends(matches!(event, DstarEvent::VoiceEnd));
                actions.extend(self.give_answer());
                actions
            }
            DstarEvent::EchoRecordingAborted { frame_limit } => {
                let frames = u32::try_from(*frame_limit).unwrap_or(u32::MAX);
                let limit = FRAME.saturating_mul(frames);
                vec![Action::Tell(StationEvent::TooLongForEcho(limit))]
            }
            _ => Vec::new(),
        }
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
        let Some(RelayRouting {
            operator,
            local_module,
            ..
        }) = self.link
        else {
            return actions;
        };
        let call = Call::new(header);
        if self.has_radio {
            actions.push(Action::Tell(StationEvent::StationTalks(call.speaker)));
        }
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
        if self.has_radio && self.spoken.is_none() {
            if !mem::replace(&mut heard.sounds, true) {
                actions.push(Action::Radio(Part::Header(heard.header)));
            }
            actions.extend(parts.into_iter().map(Action::Radio));
        }
        let news = heard.call.hear(number, &frame);
        if self.has_radio {
            actions.extend(news);
        }
        actions
    }

    fn station_ends(&mut self, is_complete: bool) -> Vec<Action> {
        let mut actions = Vec::from_iter(self.cut());
        if let Some(heard) = self.heard.take()
            && self.has_radio
        {
            actions.push(heard.call.end(is_complete));
        }
        actions
    }

    /// End the call on the reflector for the radio. The rest of it begins with its
    /// header again.
    fn cut(&mut self) -> Option<Action> {
        let heard = self.heard.as_mut()?;
        mem::take(&mut heard.sounds).then_some(Action::Radio(Part::End(heard.due)))
    }

    /// Give the radio the answer that waits for it, unless the radio talks.
    fn give_answer(&mut self) -> Vec<Action> {
        if self.spoken.is_some() {
            return Vec::new();
        }
        let Some(text) = self.answer.take() else {
            return Vec::new();
        };
        let hotspot = RepeaterIdentity {
            callsign: self.callsign.into(),
            module: self.link.map_or(Module::A, |link| link.local_module),
        };
        let header = DstarHeader {
            flags: HeaderFlags::NONE.with(HeaderFlag::Repeater, true),
            rpt2: hotspot.into(),
            rpt1: hotspot.into(),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: self.callsign.into(),
            my_suffix: Suffix::EMPTY,
        };
        let mut actions = Vec::from_iter(self.cut());
        actions.push(Action::Radio(Part::Header(header)));
        let blocks = text.blocks().into_iter().flat_map(SlowDataBlock::fragments);
        let mut fragments = iter::once(DSTAR_SYNC_BYTES).chain(blocks);
        let mut due = FrameSequence::ZERO;
        for _ in 0..ANSWER_FRAMES {
            let frame = VoiceFrame {
                ambe: AMBE_SILENCE,
                slow_data: fragments.next().unwrap_or_else(|| filler(due)),
            };
            actions.push(Action::Radio(Part::Voice(due, frame)));
            due = due.next();
        }
        actions.push(Action::Radio(Part::End(due)));
        actions
    }

    fn radio_begins(&mut self, header: &DstarHeader) -> Vec<Action> {
        let mut actions = self.radio_ends(false);
        actions.extend(self.cut());
        let action = UrCallAction::from(header.ur_call);
        if let Some(command) = DialedCommand::read(action) {
            actions.push(Action::Tell(StationEvent::Dialed(command)));
            self.spoken = Some(Spoken {
                call: None,
                stream: None,
                due: FrameSequence::ZERO,
            });
            return actions;
        }
        let mut stream = None;
        let to = match (action, self.link) {
            (UrCallAction::Cq, Some(link)) => {
                let id = fresh_stream_id();
                stream = Some(id);
                // MMDVMHost/DStarControl.cpp:607 clears this flag, too.
                let flags = header.flags.with(HeaderFlag::Repeater, false);
                let relayed = DstarHeader::for_relay(link, header.my_call, header.my_suffix);
                let relayed = Part::Header(relayed.with_flags(flags));
                actions.push(Action::Reflector(id, relayed));
                Destination::Reflector
            }
            (UrCallAction::Cq, None) => Destination::NoReflector,
            (UrCallAction::Echo, _) => Destination::Echo,
            _ => Destination::Other(header.ur_call),
        };
        let call = Call::new(header);
        let speaker = call.speaker;
        actions.push(Action::Tell(StationEvent::RadioTalks { speaker, to }));
        self.spoken = Some(Spoken {
            call: Some(call),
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
        if let Some(call) = &mut spoken.call {
            actions.extend(call.hear(number, &frame));
        }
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
        actions.extend(spoken.call.map(|call| call.end(is_complete)));
        actions
    }
}
