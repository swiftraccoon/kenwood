//! A stand-in for the operation panel: the clock, the start-up pictures, the
//! tuning dial, the volume and squelch knobs, the switches that the main unit
//! asks for, and the ports that carry a computer's bytes to the main unit and
//! back.

use std::collections::VecDeque;

use kenwood_tmd750::types::{StepCount, StepDirection};

use super::Port;
use super::calendar::Calendar;
use super::time::{COUNTS_PER_MILLISECOND, COUNTS_PER_SECOND};
use crate::link::Message;

/// Parts of the panel, as the messages name them.
mod part {
    /// Keys, clock and pictures.
    pub(super) const SYSTEM: u16 = 0x81;
    /// The panel's copy of the settings.
    pub(super) const SETTINGS: u16 = 0x83;
    /// The USB port.
    pub(super) const USB: u16 = 0x89;
    /// The volume of the loudspeakers.
    pub(super) const VOLUME: u16 = 0x8B;
    /// The GPS receiver.
    pub(super) const GPS: u16 = 0x8F;
    /// The keys and knobs.
    pub(super) const KNOBS: u16 = 0x91;
    /// Bluetooth.
    pub(super) const BLUETOOTH: u16 = 0xA1;
    /// The DV gateway.
    pub(super) const GATEWAY: u16 = 0xA3;
}

/// Parts of the main unit, as the messages name them.
mod unit_part {
    pub(super) const SYSTEM: u16 = 0x01;
    pub(super) const SETTINGS: u16 = 0x03;
    /// The serial ports for computers.
    pub(super) const PORTS: u16 = 0x09;
    pub(super) const VOLUME: u16 = 0x0B;
    /// Transfers with a computer in programming mode.
    pub(super) const PICTURES: u16 = 0x010E;
    /// The position.
    pub(super) const GPS: u16 = 0x010F;
    /// What the user operates.
    pub(super) const OPERATION: u16 = 0x020E;
}

/// What the main unit asks or reports.
mod from_unit {
    /// It has started and asks for the keys that are held, and for the time.
    pub(super) const STARTED: u32 = 0x0010_0401;
    /// It asks for the keys that are held.
    pub(super) const KEY_REQUEST: u32 = 0x0110_2502;
    /// It waits until the panel has started too.
    pub(super) const WAITS_FOR_PANEL: u32 = 0x0010_0501;
    /// Its clock was set.
    pub(super) const CLOCK_SET: u32 = 0x0010_0902;
    /// It looks for a sign of life, every ten seconds.
    pub(super) const ALIVE: u32 = 0x0010_0D01;
    /// It writes or reads a part of a start-up picture.
    pub(super) const PICTURE: u32 = 0x0010_0E01;
    /// It was told to reset.
    pub(super) const RESET: u32 = 0x0010_1302;
    /// It has stored everything and wants to start again.
    pub(super) const START_AGAIN: u32 = 0x0030_01D1;
    /// It sends a part of its settings.
    pub(super) const SETTINGS: u32 = 0x0030_0211;
    /// It sends bytes to the computer at the USB port.
    pub(super) const TO_USB: u32 = 0x0070_0401;
    /// It connects the inputs and outputs of an audio chip of the panel in one of
    /// several ways.
    pub(super) const AUDIO_ROUTE: u32 = 0x00B2_6001;
    /// It changes the volume of a band.
    pub(super) const VOLUME: u32 = 0x00B2_6201;
    /// It switches Bluetooth on.
    pub(super) const BLUETOOTH_ON: u32 = 0x0A10_0101;
    /// It switches Bluetooth off.
    pub(super) const BLUETOOTH_OFF: u32 = 0x0A10_0201;
    /// It sends bytes to the computer at the Bluetooth port.
    pub(super) const TO_BLUETOOTH: u32 = 0x0A10_4801;
    /// It sends the settings of the DV gateway. Before the panel has taken them,
    /// it passes no call of the radio on to the modem.
    pub(super) const GATEWAY: u32 = 0x0A30_0001;
    /// It switches the GPS receiver on or off.
    pub(super) const GPS: u32 = 0x10F0_0001;
}

/// What the panel answers or reports.
mod to_unit {
    pub(super) const HELD_KEYS_AND_TIME: u32 = 0x0010_0403;
    pub(super) const PANEL_HAS_STARTED: u32 = 0x0010_0503;
    pub(super) const ALIVE: u32 = 0x0010_0D03;
    pub(super) const PICTURE: u32 = 0x0010_0E03;
    pub(super) const SETTINGS_TAKEN: u32 = 0x0030_0223;
    /// Bytes from a computer.
    pub(super) const FROM_COMPUTER: u32 = 0x0090_0102;
    /// The volume of a band, after a change by the unit or at the knob.
    pub(super) const VOLUME_SET: u32 = 0x00B2_6303;
    /// The position of a squelch knob.
    pub(super) const SQUELCH: u32 = 0x0110_2302;
    /// Someone turned a knob.
    pub(super) const KNOB_TURNED: u32 = 0x0110_2602;
    /// Someone pressed a key, or let it go.
    pub(super) const KEY: u32 = 0x0110_2002;
    /// Someone turned the tuning dial.
    pub(super) const DIAL: u32 = 0x0110_2202;
    pub(super) const BLUETOOTH_ON: u32 = 0x0A10_0103;
    pub(super) const BLUETOOTH_OFF: u32 = 0x0A10_0203;
    pub(super) const GATEWAY_TAKEN: u32 = 0x0A30_0003;
    /// A sentence of the GPS receiver.
    pub(super) const GPS_SENTENCE: u32 = 0x10F0_0802;
    /// A new minute has begun.
    pub(super) const NEW_MINUTE: u32 = 0x1FF0_4032;
}

/// Address of the first start-up picture, as the main unit names it.
const PICTURES_START: usize = 0x6_0000;
/// Memory for the start-up pictures of six profiles, 256,000 bytes each.
pub(super) const PICTURE_BYTES: usize = 6 * 256_000;
/// Bytes of a picture message before its data: what to do, the length, the
/// part and the address.
const PICTURE_HEADER_BYTES: usize = 8;
/// First byte of a picture message that writes.
const WRITE_PICTURE: u8 = 1;
/// Most bytes from a computer in one message.
const PORT_BYTES: usize = 240;
/// Bytes of a port message before its data: the length and two zeros.
const PORT_HEADER_BYTES: usize = 4;

/// From the unit's question until the panel has started. The unit does not take
/// the position of the squelch knobs in the first second.
const START_COUNTS: u64 = 2 * COUNTS_PER_SECOND;
/// From any other message until the panel's answer. The firmware behaves in
/// another way when the answer is there at once: it runs the command after a
/// volume change twice, as in a real radio, only if it had to wait.
const ANSWER_COUNTS: u64 = COUNTS_PER_MILLISECOND;

/// A port of the panel with the computer at its other end.
#[derive(Debug, Default)]
struct Line {
    /// The start of the main unit after which a program opened the port. The
    /// port vanishes with the supply, so a later start finds it free.
    opened_in: Option<u32>,
    /// What the unit has sent and the program has not read.
    received: Vec<u8>,
}

/// A knob of the panel. There is one of each kind for each band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Knob {
    Volume,
    Squelch,
}

/// A key of the operation panel that selects how the control band is tuned, for
/// [`EmulatedRadio::hold_key`](super::EmulatedRadio::hold_key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Key {
    /// `[CALL]`, for CALL mode.
    Call,
    /// `[VFO]`, for VFO mode.
    Vfo,
    /// `[MR]`, for Memory mode.
    Memory,
}

impl Key {
    /// The number of the key in the panel's messages.
    const fn number(self) -> u8 {
        match self {
            Self::Call => 0,
            Self::Vfo => 1,
            Self::Memory => 2,
        }
    }
}

/// The levels at which the knobs of a band stand.
#[derive(Debug, Clone, Copy)]
struct Knobs {
    volume: u8,
    squelch: u8,
}

impl Knobs {
    /// Not turned up far, with a closed squelch.
    const AT_POWER_ON: Self = Self {
        volume: 40,
        squelch: 5,
    };

    /// The message with the position of a knob.
    fn report(self, knob: Knob, band: u8) -> Message {
        match knob {
            Knob::Volume => Message::new(
                part::VOLUME,
                unit_part::VOLUME,
                to_unit::VOLUME_SET,
                &[band, self.volume, 0, 0],
            ),
            Knob::Squelch => Message::new(
                part::KNOBS,
                unit_part::OPERATION,
                to_unit::SQUELCH,
                &[band, self.squelch, 0, 0],
            ),
        }
    }
}

/// The operation panel.
#[derive(Debug)]
pub(super) struct Panel {
    clock: Calendar,
    /// The knobs of band A and band B.
    knobs: [Knobs; 2],
    /// The unit has switched the GPS receiver on.
    gps_is_on: bool,
    /// When the panel has started, while the unit waits for that.
    started_at: Option<u64>,
    /// Answers with the time at which they are given.
    answers: VecDeque<(u64, Message)>,
    pictures: Vec<u8>,
    usb: Line,
    bluetooth: Line,
    /// Keys held at power-on, as the panel reports them.
    held_keys: [u8; 4],
    /// How often the main unit was powered up.
    starts: u32,
    start_again: bool,
    #[cfg(test)]
    messages: Vec<u32>,
    #[cfg(test)]
    details: Vec<(u32, Vec<u8>)>,
}

/// A range of a slice that starts at a byte of the memory for pictures.
fn picture_range(start: [u8; 4], length: usize) -> Option<std::ops::Range<usize>> {
    let start = usize::try_from(u32::from_le_bytes(start))
        .ok()?
        .checked_sub(PICTURES_START)?;
    Some(start..start.checked_add(length)?)
}

impl Panel {
    /// A panel with these start-up pictures. Its clock starts at the first
    /// second of 2026.
    pub(super) fn new(mut pictures: Vec<u8>) -> Self {
        pictures.resize(PICTURE_BYTES, 0);
        Self {
            clock: Calendar::new(0),
            knobs: [Knobs::AT_POWER_ON; 2],
            gps_is_on: false,
            started_at: None,
            answers: VecDeque::new(),
            pictures,
            usb: Line::default(),
            bluetooth: Line::default(),
            held_keys: [0; 4],
            starts: 1,
            start_again: false,
            #[cfg(test)]
            messages: Vec::new(),
            #[cfg(test)]
            details: Vec::new(),
        }
    }

    /// Set the keys that the panel reports as held at power-on.
    #[cfg(test)]
    pub(super) const fn set_held_keys(&mut self, keys: u16) {
        let [low, high] = keys.to_le_bytes();
        self.held_keys = [low, high, 0, 0];
    }

    /// The kinds of the messages that the unit has sent.
    #[cfg(test)]
    pub(super) fn messages(&self) -> &[u32] {
        &self.messages
    }

    /// The kinds and data of the messages that the unit has sent.
    #[cfg(test)]
    pub(super) fn details(&self) -> &[(u32, Vec<u8>)] {
        &self.details
    }

    /// Take the start-up pictures out of a panel that is no longer used.
    pub(super) fn take_pictures(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pictures)
    }

    const fn line(&mut self, port: Port) -> &mut Line {
        match port {
            Port::PanelUsb => &mut self.usb,
            Port::Bluetooth => &mut self.bluetooth,
        }
    }

    /// Open a port for a program, which gets everything that the unit sends
    /// from now on. Gives the number of the unit's start, or nothing if
    /// another program has the port.
    pub(super) fn open(&mut self, port: Port) -> Option<u32> {
        let starts = self.starts;
        let line = self.line(port);
        if line.opened_in == Some(starts) {
            return None;
        }
        *line = Line {
            opened_in: Some(starts),
            received: Vec::new(),
        };
        Some(starts)
    }

    /// Close a port that was opened after the unit's start number `start`.
    pub(super) fn close(&mut self, port: Port, start: u32) {
        let line = self.line(port);
        if line.opened_in == Some(start) {
            *line = Line::default();
        }
    }

    /// Bytes from the unit for the computer at a port. They are lost unless a
    /// program has opened it.
    fn pass_on(&mut self, port: Port, data: &[u8]) {
        let starts = self.starts;
        let line = self.line(port);
        if line.opened_in == Some(starts) {
            line.received.extend(port_bytes(data));
        }
    }

    /// Whether the unit has sent something that nobody has fetched.
    pub(super) const fn has_received(&mut self, port: Port) -> bool {
        !self.line(port).received.is_empty()
    }

    /// Fetch what has arrived at a port that was opened after the unit's start
    /// number `start`. Nothing comes back once the unit has started again and
    /// all bytes from before have been fetched.
    pub(super) fn fetch(&mut self, port: Port, start: u32) -> Option<Vec<u8>> {
        let starts = self.starts;
        let line = self.line(port);
        let received = if line.opened_in == Some(start) {
            std::mem::take(&mut line.received)
        } else {
            Vec::new()
        };
        (start == starts || !received.is_empty()).then_some(received)
    }

    /// How often the main unit was powered up.
    pub(super) const fn starts(&self) -> u32 {
        self.starts
    }

    /// Whether the main unit is waiting for the initial knob reports.
    pub(super) const fn start_pending(&self) -> bool {
        self.started_at.is_some()
    }

    /// Note that the main unit was powered up again.
    pub(super) fn count_start(&mut self) {
        self.starts += 1;
        self.gps_is_on = false;
        self.started_at = None;
        self.answers.clear();
    }

    /// Whether the unit has asked for a new start since the last call.
    pub(super) const fn takes_start_again(&mut self) -> bool {
        std::mem::replace(&mut self.start_again, false)
    }

    /// When the panel does something next: it answers, its clock goes on, or
    /// its start ends.
    pub(super) fn next_event(&self) -> u64 {
        let answer = self.answers.front().map(|(due, _answer)| *due);
        [answer, self.started_at]
            .into_iter()
            .flatten()
            .fold(self.clock.next_second(), u64::min)
    }

    /// Follow the time. Gives what the panel sends until then: its answers, a
    /// report of every new minute, and the end of its start.
    pub(super) fn follow(&mut self, now: u64) -> Vec<Message> {
        let mut messages = Vec::new();
        while let Some((_due, answer)) = self.answers.pop_front_if(|(due, _answer)| *due <= now) {
            messages.push(answer);
        }
        if self.clock.follow(now) {
            let data = [&self.clock.reading()[..], &[0; 2]].concat();
            messages.push(Message::new(
                part::SYSTEM,
                unit_part::SYSTEM,
                to_unit::NEW_MINUTE,
                &data,
            ));
        }
        if self.started_at.is_some_and(|start| start <= now) {
            self.started_at = None;
            messages.extend(self.started());
        }
        messages
    }

    /// The positions of this knob of band A and of band B.
    fn positions(&self, knob: Knob) -> Vec<Message> {
        (0..)
            .zip(self.knobs)
            .map(|(band, knobs)| knobs.report(knob, band))
            .collect()
    }

    /// The end of the panel's start: the positions of all knobs, and that the
    /// unit can go on.
    fn started(&self) -> Vec<Message> {
        let mut reports = self.positions(Knob::Volume);
        reports.extend(self.positions(Knob::Squelch));
        reports.push(Message::new(
            part::SYSTEM,
            unit_part::SYSTEM,
            to_unit::PANEL_HAS_STARTED,
            &[],
        ));
        reports
    }

    /// What the panel reports when a key is pressed, or let go.
    pub(super) fn key(key: Key, is_down: bool) -> Message {
        Message::new(
            part::KNOBS,
            unit_part::OPERATION,
            to_unit::KEY,
            &[key.number(), u8::from(is_down), 0, 0],
        )
    }

    /// What the panel reports when the tuning dial is turned by some clicks.
    pub(super) fn dial(direction: StepDirection, clicks: StepCount) -> Message {
        Message::new(
            part::KNOBS,
            unit_part::OPERATION,
            to_unit::DIAL,
            &[u8::from(direction == StepDirection::Up), clicks.get(), 0, 0],
        )
    }

    /// Turn a knob of band A (0) or band B (1) to a level. Gives what the panel
    /// reports.
    pub(super) fn turn(&mut self, knob: Knob, band: u8, level: u8) -> Vec<Message> {
        let Some(knobs) = self.knobs.get_mut(usize::from(band)) else {
            return Vec::new();
        };
        let number = match knob {
            Knob::Volume => {
                knobs.volume = level;
                2 * band
            }
            Knob::Squelch => {
                knobs.squelch = level;
                2 * band + 1
            }
        };
        let turned = Message::new(
            part::KNOBS,
            unit_part::OPERATION,
            to_unit::KNOB_TURNED,
            &[number, level, 0, 0],
        );
        vec![knobs.report(knob, band), turned]
    }

    /// A sentence of the GPS receiver on its way to the unit. A receiver that is
    /// switched off has none.
    pub(super) fn gps_sentence(&self, sentence: &str) -> Option<Message> {
        self.gps_is_on.then(|| {
            Message::new(
                part::GPS,
                unit_part::GPS,
                to_unit::GPS_SENTENCE,
                &[sentence.as_bytes(), b"\r\n"].concat(),
            )
        })
    }

    /// Take a message from the unit. [`Self::follow`] gives the answers.
    pub(super) fn take(&mut self, message: &Message, now: u64) {
        #[cfg(test)]
        {
            self.messages.push(message.kind);
            self.details.push((message.kind, message.data.clone()));
        }
        let answers = match (message.kind, message.data.as_slice()) {
            // With these routes of its second audio chip the panel takes both
            // volumes from the knobs again, whatever the unit has set.
            (from_unit::AUDIO_ROUTE, [1, 0 | 3, ..]) => self.positions(Knob::Volume),
            _ => self.answer(message, now).into_iter().collect(),
        };
        self.answers.extend(
            answers
                .into_iter()
                .map(|answer| (now + ANSWER_COUNTS, answer)),
        );
    }

    /// Do what a message asks for. Gives the answer if there is one.
    fn answer(&mut self, message: &Message, now: u64) -> Option<Message> {
        let data = message.data.as_slice();
        match message.kind {
            from_unit::STARTED | from_unit::KEY_REQUEST => {
                let held_keys = self.held_keys;
                Some(Message::new(
                    part::SYSTEM,
                    unit_part::SYSTEM,
                    to_unit::HELD_KEYS_AND_TIME,
                    &[&held_keys[..], &self.clock.reading()].concat(),
                ))
            }
            from_unit::WAITS_FOR_PANEL => {
                self.started_at = Some(now + START_COUNTS);
                None
            }
            from_unit::ALIVE => Some(Message::new(
                part::SYSTEM,
                unit_part::SYSTEM,
                to_unit::ALIVE,
                &[0, 0, 1, 0],
            )),
            from_unit::CLOCK_SET => {
                if let Some(reading) = data.first_chunk() {
                    self.clock.set(*reading, now);
                }
                None
            }
            from_unit::SETTINGS => {
                let [_, _, first, second, ..] = data else {
                    return None;
                };
                Some(Message::new(
                    part::SETTINGS,
                    unit_part::SETTINGS,
                    to_unit::SETTINGS_TAKEN,
                    &[*first, *second, 0, 0],
                ))
            }
            from_unit::VOLUME => {
                let [first, second, ..] = data else {
                    return None;
                };
                Some(Message::new(
                    part::VOLUME,
                    unit_part::VOLUME,
                    to_unit::VOLUME_SET,
                    &[*first, *second, 0, 0],
                ))
            }
            from_unit::BLUETOOTH_ON => Some(Message::new(
                part::BLUETOOTH,
                message.source,
                to_unit::BLUETOOTH_ON,
                &[0; 4],
            )),
            from_unit::BLUETOOTH_OFF => Some(Message::new(
                part::BLUETOOTH,
                message.source,
                to_unit::BLUETOOTH_OFF,
                &[0; 4],
            )),
            from_unit::GATEWAY => Some(Message::new(
                part::GATEWAY,
                message.source,
                to_unit::GATEWAY_TAKEN,
                &[0],
            )),
            from_unit::TO_USB => {
                self.pass_on(Port::PanelUsb, data);
                None
            }
            from_unit::TO_BLUETOOTH => {
                self.pass_on(Port::Bluetooth, data);
                None
            }
            from_unit::GPS => {
                self.gps_is_on = data.first() == Some(&1);
                None
            }
            from_unit::PICTURE => self.use_picture(data),
            from_unit::START_AGAIN | from_unit::RESET => {
                self.start_again = true;
                None
            }
            _ => None,
        }
    }

    /// Write or read a part of a start-up picture. The answer holds the data
    /// in both cases.
    fn use_picture(&mut self, data: &[u8]) -> Option<Message> {
        let (header, bytes) = data.split_first_chunk::<PICTURE_HEADER_BYTES>()?;
        let [action, _, _, _, start @ ..] = *header;
        let stored = self.pictures.get_mut(picture_range(start, bytes.len())?)?;
        if action == WRITE_PICTURE {
            stored.copy_from_slice(bytes);
        }
        let answer = [header, &*stored].concat();
        Some(Message::new(
            part::SYSTEM,
            unit_part::PICTURES,
            to_unit::PICTURE,
            &answer,
        ))
    }

    /// The messages that carry a computer's bytes to the unit.
    pub(super) fn from_computer(port: Port, bytes: &[u8]) -> impl Iterator<Item = Message> {
        let source = match port {
            Port::PanelUsb => part::USB,
            Port::Bluetooth => part::BLUETOOTH,
        };
        bytes.chunks(PORT_BYTES).map(move |chunk| {
            Message::new(
                source,
                unit_part::PORTS,
                to_unit::FROM_COMPUTER,
                &port_data(chunk),
            )
        })
    }

    /// Whether a message from the unit carries bytes for a computer.
    pub(super) const fn is_for_computer(message: &Message) -> bool {
        matches!(message.kind, from_unit::TO_USB | from_unit::TO_BLUETOOTH)
    }
}

/// The data of a port message that carries these bytes.
pub(super) fn port_data(bytes: &[u8]) -> Vec<u8> {
    let length = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
    [&length.to_le_bytes()[..], &[0; 2], bytes].concat()
}

/// The bytes that a port message with this data carries.
pub(super) fn port_bytes(data: &[u8]) -> &[u8] {
    let Some(([l0, l1, _, _], bytes)) = data.split_first_chunk::<PORT_HEADER_BYTES>() else {
        return &[];
    };
    let length = usize::from(u16::from_le_bytes([*l0, *l1]));
    bytes.get(..length).unwrap_or(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radio::time::COUNTS_PER_SECOND;
    use kenwood_tmd750::error::ValidationError;

    fn ask(panel: &mut Panel, kind: u32, data: &[u8]) -> Option<Message> {
        panel.answer(&Message::new(0x05, 0x81, kind, data), 0)
    }

    #[test]
    fn an_answer_takes_its_time() {
        const ASKED: u64 = 1_000;
        const DUE: u64 = ASKED + ANSWER_COUNTS;
        let mut panel = Panel::new(Vec::new());
        for kind in [from_unit::ALIVE, 0x1234, from_unit::BLUETOOTH_ON] {
            panel.take(&Message::new(0x05, 0x81, kind, &[]), ASKED);
        }
        assert_eq!(panel.next_event(), DUE, "a millisecond later");
        assert_eq!(panel.follow(DUE - 1), [], "not yet");
        let answers: Vec<u32> = panel.follow(DUE).iter().map(|answer| answer.kind).collect();
        assert_eq!(answers, [to_unit::ALIVE, to_unit::BLUETOOTH_ON], "in turn");
        assert_eq!(panel.next_event(), COUNTS_PER_SECOND, "only the clock");
        panel.take(&Message::new(0x05, 0x81, from_unit::ALIVE, &[]), DUE);
        panel.count_start();
        assert_eq!(panel.follow(2 * DUE), [], "the unit has gone");
    }

    #[test]
    fn a_starting_unit_gets_the_time() -> Result<(), &'static str> {
        let mut panel = Panel::new(Vec::new());
        assert_eq!(
            ask(
                &mut panel,
                from_unit::CLOCK_SET,
                &[27, 6, 15, 12, 30, 45, 0, 0]
            ),
            None,
            "no answer"
        );
        let answer = ask(&mut panel, from_unit::STARTED, &[]).ok_or("no answer")?;
        assert_eq!(answer.destination, unit_part::SYSTEM, "to the unit");
        assert_eq!(
            answer.data,
            [0, 0, 0, 0, 27, 6, 15, 12, 30, 45],
            "no key, time"
        );
        let next = panel.next_event();
        assert_eq!(panel.follow(next), [], "the minute has not ended");
        let reports = panel.follow(15 * COUNTS_PER_SECOND);
        let [minute] = reports.as_slice() else {
            return Err("one report");
        };
        assert_eq!(minute.data, [27, 6, 15, 12, 31, 0, 0, 0], "a new minute");
        Ok(())
    }

    #[test]
    fn a_receiver_that_is_off_reports_no_sentences() {
        let mut panel = Panel::new(Vec::new());
        assert_eq!(panel.gps_sentence("$GPGGA"), None, "off at first");
        let answer = ask(&mut panel, from_unit::GPS, &[1, 0, 0, 0]);
        assert_eq!(answer, None, "the panel says nothing to that");
        let sentence = panel.gps_sentence("$GPGGA");
        assert_eq!(
            contents(sentence.as_slice()),
            [(0x010F, 0x10F0_0802, &b"$GPGGA\r\n"[..])],
            "a whole line for the unit"
        );
        let _none = ask(&mut panel, from_unit::GPS, &[0, 0, 0, 0]);
        assert_eq!(panel.gps_sentence("$GPGGA"), None, "off again");
        let _none = ask(&mut panel, from_unit::GPS, &[1, 0, 0, 0]);
        panel.count_start();
        assert_eq!(panel.gps_sentence("$GPGGA"), None, "until the unit asks");
    }

    /// Where the messages go, what they are about, and their data.
    fn contents(messages: &[Message]) -> Vec<(u16, u32, &[u8])> {
        messages
            .iter()
            .map(|message| (message.destination, message.kind, message.data.as_slice()))
            .collect()
    }

    #[test]
    fn a_key_is_reported_when_it_goes_down_and_up() {
        let reports = [(Key::Vfo, true), (Key::Vfo, false), (Key::Memory, true)]
            .map(|(key, is_down)| Panel::key(key, is_down));
        assert_eq!(
            contents(&reports),
            [
                (0x020E, 0x0110_2002, &[1, 1, 0, 0][..]),
                (0x020E, 0x0110_2002, &[1, 0, 0, 0]),
                (0x020E, 0x0110_2002, &[2, 1, 0, 0]),
            ]
        );
    }

    #[test]
    fn the_dial_reports_its_direction_and_its_clicks() -> Result<(), ValidationError> {
        let reports = [
            Panel::dial(StepDirection::Up, StepCount::ONE),
            Panel::dial(StepDirection::Down, StepCount::new(5)?),
        ];
        assert_eq!(
            contents(&reports),
            [
                (0x020E, 0x0110_2202, &[1, 1, 0, 0][..]),
                (0x020E, 0x0110_2202, &[0, 5, 0, 0]),
            ]
        );
        Ok(())
    }

    #[test]
    fn a_starting_unit_gets_the_positions_of_the_knobs() {
        let mut panel = Panel::new(Vec::new());
        let turned = panel.turn(Knob::Squelch, 1, 9);
        assert_eq!(
            contents(&turned),
            [
                (0x020E, 0x0110_2302, &[1, 9, 0, 0][..]),
                (0x020E, 0x0110_2602, &[3, 9, 0, 0]),
            ],
            "the squelch of band B"
        );
        let turned = panel.turn(Knob::Volume, 0, 200);
        assert_eq!(
            contents(&turned),
            [
                (0x000B, 0x00B2_6303, &[0, 200, 0, 0][..]),
                (0x020E, 0x0110_2602, &[0, 200, 0, 0]),
            ],
            "the volume of band A"
        );
        assert_eq!(panel.turn(Knob::Volume, 2, 1).len(), 0, "no such band");
        assert_eq!(ask(&mut panel, 0x0010_0501, &[2, 1, 0xFF, 0]), None);
        assert_eq!(panel.follow(START_COUNTS - 1), [], "it takes its time");
        assert!(panel.start_pending(), "the knobs are still pending");
        assert_eq!(panel.next_event(), START_COUNTS, "the end of the start");
        let started = panel.follow(START_COUNTS);
        assert!(
            !panel.start_pending(),
            "the panel has sent the knob positions"
        );
        assert_eq!(
            contents(&started),
            [
                (0x000B, 0x00B2_6303, &[0, 200, 0, 0][..]),
                (0x000B, 0x00B2_6303, &[1, 40, 0, 0]),
                (0x020E, 0x0110_2302, &[0, 5, 0, 0]),
                (0x020E, 0x0110_2302, &[1, 9, 0, 0]),
                (0x0001, 0x0010_0503, &[]),
            ],
            "every knob, then the end of the start"
        );
        assert_eq!(panel.follow(2 * START_COUNTS), [], "only once");
        assert_eq!(ask(&mut panel, 0x0010_0501, &[2, 1, 0xFF, 0]), None);
        panel.count_start();
        assert!(!panel.start_pending(), "a restart cancels the old reports");
        assert_eq!(panel.follow(4 * START_COUNTS), [], "the unit has gone");
    }

    /// The unit has set another volume than the knobs have. It gets the levels of
    /// the knobs back with some routes of the second audio chip only.
    #[test]
    fn a_unit_that_routes_the_audio_gets_the_volumes_of_the_knobs() {
        let mut panel = Panel::new(Vec::new());
        assert_eq!(panel.turn(Knob::Volume, 1, 7).len(), 2, "band B");
        let set = ask(&mut panel, from_unit::VOLUME, &[1, 99, 0, 0]);
        assert_eq!(
            contents(set.as_slice()),
            [(0x000B, 0x00B2_6303, &[1, 99, 0, 0][..])],
            "the volume that the unit has set"
        );
        let of_the_knobs = [
            (0x000B, 0x00B2_6303, &[0, 40, 0, 0][..]),
            (0x000B, 0x00B2_6303, &[1, 7, 0, 0]),
        ];
        for (route, takes_the_knobs) in [
            ([0, 2, 0, 0], false),
            ([0, 0, 0, 0], false),
            ([0, 3, 0, 0], false),
            ([1, 5, 0, 0], false),
            ([1, 0, 0, 0], true),
            ([1, 3, 0, 0], true),
        ] {
            panel.take(&Message::new(0x05, 0x8B, from_unit::AUDIO_ROUTE, &route), 0);
            let volumes = panel.follow(ANSWER_COUNTS);
            let expected = if takes_the_knobs {
                &of_the_knobs[..]
            } else {
                &[]
            };
            assert_eq!(contents(&volumes), expected, "route {route:?}");
        }
    }

    #[test]
    fn requests_with_an_answer_get_one() -> Result<(), &'static str> {
        let mut panel = Panel::new(Vec::new());
        let cases: [(u32, &[u8], u32, &[u8]); 6] = [
            (from_unit::ALIVE, &[], to_unit::ALIVE, &[0, 0, 1, 0]),
            (
                from_unit::SETTINGS,
                &[1, 2, 3, 4, 5],
                to_unit::SETTINGS_TAKEN,
                &[3, 4, 0, 0],
            ),
            (
                from_unit::VOLUME,
                &[1, 2, 3, 4],
                to_unit::VOLUME_SET,
                &[1, 2, 0, 0],
            ),
            (from_unit::BLUETOOTH_ON, &[], to_unit::BLUETOOTH_ON, &[0; 4]),
            (
                from_unit::BLUETOOTH_OFF,
                &[],
                to_unit::BLUETOOTH_OFF,
                &[0; 4],
            ),
            (from_unit::GATEWAY, &[0; 108], to_unit::GATEWAY_TAKEN, &[0]),
        ];
        for (kind, data, answer_kind, answer_data) in cases {
            let answer = ask(&mut panel, kind, data).ok_or("no answer")?;
            assert_eq!(answer.kind, answer_kind, "answer to {kind:#010x}");
            assert_eq!(answer.data, answer_data, "answer to {kind:#010x}");
            assert!(answer.source & 0x80 != 0, "from the panel");
            assert!(answer.destination & 0x80 == 0, "to the unit");
        }
        assert_eq!(
            ask(&mut panel, from_unit::SETTINGS, &[1]),
            None,
            "too short"
        );
        assert_eq!(ask(&mut panel, from_unit::VOLUME, &[1]), None, "too short");
        assert_eq!(ask(&mut panel, 0x1234, &[]), None, "unknown");
        Ok(())
    }

    #[test]
    fn a_new_start_is_asked_for_once() {
        let mut panel = Panel::new(Vec::new());
        assert!(!panel.takes_start_again(), "not asked");
        for kind in [from_unit::START_AGAIN, from_unit::RESET] {
            assert_eq!(ask(&mut panel, kind, &[0; 4]), None, "no answer");
            assert!(panel.takes_start_again(), "asked");
            assert!(!panel.takes_start_again(), "only once");
        }
    }

    #[test]
    fn bytes_reach_the_computer_at_their_port() {
        let mut panel = Panel::new(Vec::new());
        assert_eq!(ask(&mut panel, from_unit::TO_USB, b"\x01\0\0\0-"), None);
        assert_eq!(panel.open(Port::PanelUsb), Some(1), "free");
        assert_eq!(panel.open(Port::Bluetooth), Some(1), "free");
        assert!(!panel.has_received(Port::PanelUsb), "nothing from before");
        assert_eq!(ask(&mut panel, from_unit::TO_USB, b"\x03\0\0\0ID\rX"), None);
        assert_eq!(
            ask(&mut panel, from_unit::TO_BLUETOOTH, b"\x02\0\0\0?\r"),
            None
        );
        assert_eq!(ask(&mut panel, from_unit::TO_USB, b"\x09\0\0\0+"), None);
        assert_eq!(ask(&mut panel, from_unit::TO_USB, b"\x09"), None);
        assert!(panel.has_received(Port::PanelUsb), "something is there");
        let usb = panel.fetch(Port::PanelUsb, 1);
        assert_eq!(usb.as_deref(), Some(&b"ID\r+"[..]), "USB");
        assert!(!panel.has_received(Port::PanelUsb), "fetched");
        let bluetooth = panel.fetch(Port::Bluetooth, 1);
        assert_eq!(bluetooth.as_deref(), Some(&b"?\r"[..]), "Bluetooth");
        assert_eq!(panel.fetch(Port::Bluetooth, 1), Some(Vec::new()), "no more");
    }

    #[test]
    fn a_port_belongs_to_one_program_and_to_one_start() {
        const PORT: Port = Port::PanelUsb;
        let mut panel = Panel::new(Vec::new());
        assert_eq!(panel.open(PORT), Some(1), "free");
        assert_eq!(panel.open(PORT), None, "taken");
        panel.close(PORT, 1);
        assert_eq!(panel.open(PORT), Some(1), "free again");
        assert_eq!(ask(&mut panel, from_unit::TO_USB, b"\x01\0\0\0a"), None);
        panel.count_start();
        assert_eq!(panel.starts(), 2, "the second start");
        assert_eq!(ask(&mut panel, from_unit::TO_USB, b"\x01\0\0\0b"), None);
        let last = panel.fetch(PORT, 1);
        assert_eq!(last.as_deref(), Some(&b"a"[..]), "sent before the start");
        assert_eq!(panel.fetch(PORT, 1), None, "the connection is broken");
        assert_eq!(panel.open(PORT), Some(2), "free after the start");
        assert_eq!(ask(&mut panel, from_unit::TO_USB, b"\x01\0\0\0c"), None);
        panel.close(PORT, 1);
        assert_eq!(panel.fetch(PORT, 1), None, "still broken");
        let new = panel.fetch(PORT, 2);
        assert_eq!(new.as_deref(), Some(&b"c"[..]), "for the new program");
    }

    #[test]
    fn a_computers_bytes_are_split_into_messages() {
        let bytes = [7; 241];
        let messages: Vec<_> = Panel::from_computer(Port::PanelUsb, &bytes).collect();
        let lengths: Vec<_> = messages.iter().map(|message| message.data.len()).collect();
        assert_eq!(lengths, [244, 5], "header and data");
        assert!(
            messages.iter().all(|message| message.source == part::USB),
            "from the USB port"
        );
        let last = messages.last().map(|message| message.data.as_slice());
        assert_eq!(last, Some(&[1, 0, 0, 0, 7][..]), "the rest");
        assert!(
            Panel::from_computer(Port::Bluetooth, b"ID\r")
                .all(|message| message.source == part::BLUETOOTH),
            "from Bluetooth"
        );
    }

    #[test]
    fn pictures_are_written_and_read_in_parts() -> Result<(), &'static str> {
        let mut panel = Panel::new(vec![9]);
        let read = |address: u32| [&[2, 128, 1, 0][..], &address.to_le_bytes(), &[0; 4]].concat();
        let first = ask(&mut panel, from_unit::PICTURE, &read(0x6_0000)).ok_or("no answer")?;
        assert_eq!(first.data.get(8..), Some(&[9, 0, 0, 0][..]), "as given");
        let last = 0x6_0000_u32 + 6 * 256_000 - 4;
        let write = [&[1, 128, 1, 0][..], &last.to_le_bytes()[..], &[1, 2, 3, 4]].concat();
        let written = ask(&mut panel, from_unit::PICTURE, &write).ok_or("no answer")?;
        assert_eq!(written.data, write, "the same comes back");
        assert_eq!(written.destination, unit_part::PICTURES, "to its asker");
        let stored = ask(&mut panel, from_unit::PICTURE, &read(last)).ok_or("no answer")?;
        assert_eq!(stored.data.get(8..), Some(&[1, 2, 3, 4][..]), "read back");
        for outside in [0x5_FFFF, last + 1] {
            assert_eq!(
                ask(&mut panel, from_unit::PICTURE, &read(outside)),
                None,
                "{outside:#x} is outside"
            );
        }
        let pictures = panel.take_pictures();
        assert_eq!(pictures.len(), PICTURE_BYTES, "six pictures");
        assert_eq!(pictures.last(), Some(&4), "the last byte");
        Ok(())
    }
}
