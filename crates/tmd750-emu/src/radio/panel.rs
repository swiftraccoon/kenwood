//! A stand-in for the operation panel: the clock, the start-up pictures, the
//! keys, the tuning dial, the volume and squelch knobs, the slot for a memory
//! card, the switches that the main unit asks for, and the ports that carry a
//! computer's bytes to the main unit and back.

use std::collections::VecDeque;

use kenwood_tmd750::types::{StepCount, StepDirection};

use super::Port;
use super::calendar::Calendar;
use super::card::{self, CardSlot};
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
    /// The display.
    pub(super) const DISPLAY: u16 = 0xA0;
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
    /// Its clock was set. The message has the time and the time zone.
    pub(super) const CLOCK_SET: u32 = 0x0010_0902;
    /// It turns the time service on or off that corrects the clock of the panel.
    pub(super) const TIME_SERVICE: u32 = 0x0010_0B02;
    /// It looks for a sign of life, about once a second.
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
    /// It begins a call over the network in Direct Mode, or ends it.
    pub(super) const GATEWAY_CALL: u32 = 0x0A30_0B01;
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
    /// The value of a setting, which the unit stores in the profile in use. It
    /// comes with the address that the setting has in PM Off.
    pub(super) const STORE_SETTING: u32 = 0x0030_0251;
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
    /// Whether a call over the network begins or ends.
    pub(super) const GATEWAY_CALL: u32 = 0x0A30_0B03;
    /// A sentence of the GPS receiver.
    pub(super) const GPS_SENTENCE: u32 = 0x10F0_0802;
    /// A new minute has begun.
    pub(super) const NEW_MINUTE: u32 = 0x1FF0_4032;
}

/// The messages that give texts to the display: the byte at which the first
/// text begins, and the bytes from one to the next. A text ends with a NUL. The
/// rows of a menu or a list come together, as do the lines of a box over the
/// display and what it says about a call. All others have one text.
const TEXT_FIELDS: [(u32, usize, usize); 7] = [
    (0x0A00_00F1, 24, usize::MAX),
    (0x0A00_0101, 18, 29),
    (0x0A00_0191, 36, 25),
    (0x0A00_01B1, 4, usize::MAX),
    (0x0A00_01D1, 28, 25),
    (0x0A00_0281, 8, usize::MAX),
    (0x0A00_0291, 287, 69),
];
/// Texts that are kept for a caller. A radio that scans gives the display some
/// every second.
const TEXT_LIMIT: usize = 1_000;
/// Address of the first start-up picture, as the main unit names it.
const PICTURES_START: usize = 0x6_0000;
/// Memory for the start-up pictures of six profiles, 256,000 bytes each.
pub(super) const PICTURE_BYTES: usize = 6 * 256_000;
/// Bytes of a picture message before its data: what to do, the length, the
/// part and the address.
const PICTURE_HEADER_BYTES: usize = 8;
/// First byte of a picture message that writes.
const WRITE_PICTURE: u8 = 1;
/// Where PM Off has the time zone (Menu 950).
const TIME_ZONE: u32 = 0x5_053E;
/// Where PM Off has NTP Auto Correction (Menu 951), which turns the time
/// service on.
const NTP_AUTO_CORRECTION: u32 = 0x5_1807;
/// Bytes of a message with the value of a setting: the address, the length, two
/// that have no meaning, and room for the value.
const SETTING_BYTES: usize = 72;
/// The answer to a call of Direct Mode while no reflector or repeater is
/// linked.
const NO_CONNECTION: u8 = 0x7F;
/// Most bytes from a computer in one message.
const PORT_BYTES: usize = 240;
/// Bytes of a port message before its data: the length and two zeros.
const PORT_HEADER_BYTES: usize = 4;

/// From the unit's question until the panel has started. The unit does not take
/// the position of the squelch knobs in the first second.
const START_COUNTS: u64 = 2 * COUNTS_PER_SECOND;
/// From power-up until the panel gives and takes start-up pictures. The unit
/// answers a computer some seconds earlier, in a real radio, too.
const PICTURES_COUNTS: u64 = 8 * COUNTS_PER_SECOND;
/// How long the panel works when the time service is turned on. A real one was
/// done 3 to 10 seconds after the first answer of the unit to a computer.
const TIME_SERVICE_COUNTS: u64 = 6 * COUNTS_PER_SECOND;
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

/// A key of the operation panel or of its microphone, for
/// [`EmulatedRadio::hold_key`](super::EmulatedRadio::hold_key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Key {
    /// `[PTT]` on the microphone. The radio transmits on the PTT band while it
    /// is held.
    Ptt,
    /// `[CALL]`, for CALL mode.
    Call,
    /// `[VFO]`, for VFO mode.
    Vfo,
    /// `[MR]`, for Memory mode.
    Memory,
    /// `[MENU]`, which opens the menu. In the menu it goes back by one level.
    Menu,
    /// `[TONE]`, which goes on to the next kind of tone: tone, CTCSS, DCS, cross
    /// tone, off.
    Tone,
    /// `[REV]`, which turns reverse on or off.
    Reverse,
    /// `[LOW]`, which goes on to the next transmit power.
    LowPower,
    /// `[PF1]`, which the display names `[OK]` when it asks something. Otherwise
    /// it does what Menu 940 says.
    Ok,
    /// `[PF2]`, which does what Menu 941 says.
    Pf2,
    /// `[PM]`, for the profiles. It closes the menu and lists.
    Pm,
    /// `[KEY]`, which gives the five keys from `[TONE]` to `[PF2]` the names and
    /// functions for APRS, then those for D-STAR, for GPS, and their own again.
    Names,
    /// `[F]`, which gives the next key its second function. When it is held it
    /// locks the keys.
    Function,
    /// `[BAND SEL A]`, which selects band A for operating and transmitting. When
    /// it is held the display shows one band, or both again.
    SelectA,
    /// `[BAND SEL B]`, which does the same for band B.
    SelectB,
    /// The `[ENC]` control, which is pushed here and turned with
    /// [`turn_dial`](super::EmulatedRadio::turn_dial). In the menu it opens or
    /// takes what is marked.
    Dial,
    /// `[0]` on the microphone, as the next nine are its other digits. In the menu
    /// three of them open the item with this number.
    Digit0,
    /// `[1]`.
    Digit1,
    /// `[2]`.
    Digit2,
    /// `[3]`.
    Digit3,
    /// `[4]`.
    Digit4,
    /// `[5]`.
    Digit5,
    /// `[6]`.
    Digit6,
    /// `[7]`.
    Digit7,
    /// `[8]`.
    Digit8,
    /// `[9]`.
    Digit9,
}

impl Key {
    /// The number of the key in the panel's messages. The panel does not report
    /// `[PTT]`, which has its own line to the main unit.
    const fn number(self) -> Option<u8> {
        Some(match self {
            Self::Ptt => return None,
            Self::Call => 0,
            Self::Vfo => 1,
            Self::Memory => 2,
            Self::Menu => 3,
            Self::Tone => 4,
            Self::Reverse => 5,
            Self::LowPower => 6,
            Self::Ok => 7,
            Self::Pf2 => 8,
            Self::Pm => 10,
            Self::Names => 11,
            Self::Function => 12,
            Self::Dial => 13,
            Self::SelectA => 14,
            Self::SelectB => 15,
            Self::Digit0 => 16,
            Self::Digit1 => 17,
            Self::Digit2 => 18,
            Self::Digit3 => 19,
            Self::Digit4 => 20,
            Self::Digit5 => 21,
            Self::Digit6 => 22,
            Self::Digit7 => 23,
            Self::Digit8 => 24,
            Self::Digit9 => 25,
        })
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
    /// Until when it works on the time service. A new time has to wait for that.
    clock_is_free_from: u64,
    /// Answers with the time at which they are given, the next one first.
    answers: VecDeque<(u64, Message)>,
    pictures: Vec<u8>,
    /// When it begins to give and take them.
    pictures_from: u64,
    card_slot: CardSlot,
    usb: Line,
    bluetooth: Line,
    /// Texts for the display that nobody has fetched, the oldest first.
    texts: VecDeque<String>,
    /// How often the main unit was powered up.
    starts: u32,
    start_again: bool,
}

/// The texts that a message puts on the display. They are in Latin-1.
fn texts(message: &Message) -> impl Iterator<Item = String> + '_ {
    let is_for_display = message.destination == part::DISPLAY;
    let fields = TEXT_FIELDS
        .iter()
        .find(|(kind, _, _)| is_for_display && *kind == message.kind)
        .and_then(|(_kind, start, bytes)| Some(message.data.get(*start..)?.chunks(*bytes)));
    fields.into_iter().flatten().filter_map(|field| {
        let text = field.split(|byte| *byte == 0).next()?;
        (!text.is_empty()).then(|| text.iter().copied().map(char::from).collect())
    })
}

/// The message with which the panel makes the unit store `value` as the setting
/// that PM Off has at `address`.
fn setting(address: u32, value: u8) -> Message {
    let mut data = [&address.to_le_bytes()[..], &[1, 0, 0, 0, value]].concat();
    data.resize(SETTING_BYTES, 0);
    Message::new(
        part::SYSTEM,
        unit_part::SETTINGS,
        to_unit::STORE_SETTING,
        &data,
    )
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
            clock_is_free_from: 0,
            answers: VecDeque::new(),
            pictures,
            pictures_from: PICTURES_COUNTS,
            card_slot: CardSlot::default(),
            usb: Line::default(),
            bluetooth: Line::default(),
            texts: VecDeque::new(),
            starts: 1,
            start_again: false,
        }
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

    /// The slot for a memory card.
    pub(super) const fn card_slot(&mut self) -> &mut CardSlot {
        &mut self.card_slot
    }

    /// Note that the main unit was powered up again at `now`. It has lost what
    /// the panel had to say before that, a new minute too.
    pub(super) fn count_start(&mut self, now: u64) {
        self.starts += 1;
        self.gps_is_on = false;
        self.started_at = None;
        self.clock_is_free_from = now;
        self.answers.clear();
        self.card_slot.count_start();
        self.pictures_from = now + PICTURES_COUNTS;
        let _new_minute = self.clock.follow(now);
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

    /// What the panel reports when a key is pressed, or let go. It says nothing
    /// about `[PTT]`.
    pub(super) fn key(key: Key, is_down: bool) -> Option<Message> {
        let data = [key.number()?, u8::from(is_down), 0, 0];
        Some(Message::new(
            part::KNOBS,
            unit_part::OPERATION,
            to_unit::KEY,
            &data,
        ))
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

    /// Take the texts that the unit has given to the display since the last call,
    /// the last [`TEXT_LIMIT`] at most.
    pub(super) fn take_texts(&mut self) -> Vec<String> {
        std::mem::take(&mut self.texts).into()
    }

    /// Take a message from the unit. [`Self::follow`] gives the answers.
    pub(super) fn take(&mut self, message: &Message, now: u64) {
        for text in texts(message) {
            if self.texts.len() == TEXT_LIMIT {
                let _oldest = self.texts.pop_front();
            }
            self.texts.push_back(text);
        }
        let answers = match (message.kind, message.data.as_slice()) {
            // With these routes of its second audio chip the panel takes both
            // volumes from the knobs again, whatever the unit has set.
            (from_unit::AUDIO_ROUTE, [1, 0 | 3, ..]) => self.positions(Knob::Volume),
            _ if message.destination == card::PART => self.card_slot.answer(message),
            _ => self.answer(message, now).into_iter().collect(),
        };
        let begins = match message.kind {
            from_unit::CLOCK_SET | from_unit::TIME_SERVICE => now.max(self.clock_is_free_from),
            _ => now,
        };
        let due = begins + ANSWER_COUNTS;
        let place = self.answers.partition_point(|(other, _)| *other <= due);
        let later = self.answers.split_off(place);
        let answers = answers.into_iter().map(|answer| (due, answer));
        self.answers.extend(answers.chain(later));
    }

    /// Do what a message asks for. Gives the answer if there is one.
    fn answer(&mut self, message: &Message, now: u64) -> Option<Message> {
        let data = message.data.as_slice();
        match message.kind {
            // No key is held.
            from_unit::STARTED | from_unit::KEY_REQUEST => Some(Message::new(
                part::SYSTEM,
                unit_part::SYSTEM,
                to_unit::HELD_KEYS_AND_TIME,
                &[&[0; 4][..], &self.clock.reading()].concat(),
            )),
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
            // The panel uses both of these and then gives them back. What the unit has
            // stored for them meanwhile is lost.
            from_unit::CLOCK_SET => {
                let (reading, [time_zone, ..]) = data.split_first_chunk()? else {
                    return None;
                };
                self.clock.set(*reading, now);
                Some(setting(TIME_ZONE, *time_zone))
            }
            from_unit::TIME_SERVICE => {
                let [is_on, 0, ..] = data else {
                    return None;
                };
                if *is_on == 1 {
                    self.clock_is_free_from = now + TIME_SERVICE_COUNTS;
                }
                Some(setting(NTP_AUTO_CORRECTION, *is_on))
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
            // Nothing connects this panel to the network. The name of a reflector
            // would follow.
            from_unit::GATEWAY_CALL => Some(Message::new(
                part::GATEWAY,
                message.source,
                to_unit::GATEWAY_CALL,
                &[*data.first()?, NO_CONNECTION, 0, 0, 0, 0, 0, 0, 0, 0, 0],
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
            from_unit::PICTURE if now >= self.pictures_from => self.use_picture(data),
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
    use crate::radio::MemoryCard;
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
        panel.count_start(DUE);
        assert_eq!(panel.follow(2 * DUE), [], "the unit has gone");
    }

    /// The main unit has no supply for a moment before it starts again. The
    /// panel's clock goes on.
    #[test]
    fn a_minute_can_end_while_the_unit_starts_again() {
        const START: u64 = 60 * COUNTS_PER_SECOND + 1;
        let mut panel = Panel::new(Vec::new());
        panel.count_start(START);
        assert_eq!(panel.follow(START), [], "nobody heard of the new minute");
        assert_eq!(
            panel.next_event(),
            61 * COUNTS_PER_SECOND,
            "nothing comes from before the start"
        );
        let answer = ask(&mut panel, from_unit::STARTED, &[]).map(|answer| answer.data);
        assert_eq!(
            answer.as_deref(),
            Some(&[0, 0, 0, 0, 26, 1, 1, 0, 1, 0][..]),
            "the time is right"
        );
    }

    #[test]
    fn a_starting_unit_gets_the_time() -> Result<(), &'static str> {
        let mut panel = Panel::new(Vec::new());
        assert_eq!(
            ask(
                &mut panel,
                from_unit::CLOCK_SET,
                &[27, 6, 15, 12, 30, 45, 36, 0]
            ),
            Some(setting(TIME_ZONE, 36)),
            "the unit gets its time zone back"
        );
        assert_eq!(ask(&mut panel, from_unit::CLOCK_SET, &[27; 6]), None);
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

    /// The unit gets each value back that the panel has used, one after the other.
    #[test]
    fn a_new_time_waits_for_the_time_service() {
        const DONE: u64 = TIME_SERVICE_COUNTS + ANSWER_COUNTS;
        let mut panel = Panel::new(Vec::new());
        let tell = |panel: &mut Panel, kind, data: &[u8], now| {
            panel.take(&Message::new(0x01, 0x81, kind, data), now);
        };
        tell(&mut panel, from_unit::TIME_SERVICE, &[1, 0], 0);
        tell(
            &mut panel,
            from_unit::CLOCK_SET,
            &[27, 6, 15, 12, 30, 45, 36, 0],
            7,
        );
        tell(&mut panel, from_unit::ALIVE, &[], 8);
        let first = panel.follow(8 + ANSWER_COUNTS);
        assert_eq!(first.len(), 1, "nothing else waits: {first:?}");
        assert_eq!(panel.follow(DONE - 1), [], "not yet");
        assert_eq!(panel.next_event(), DONE);
        assert_eq!(
            contents(&panel.follow(DONE)),
            [
                (
                    0x0003,
                    0x0030_0251,
                    &[&[0x07, 0x18, 5, 0, 1, 0, 0, 0, 1][..], &[0; 63]].concat()[..]
                ),
                (
                    0x0003,
                    0x0030_0251,
                    &[&[0x3E, 0x05, 5, 0, 1, 0, 0, 0, 36][..], &[0; 63]].concat()
                ),
            ]
        );
        tell(&mut panel, from_unit::TIME_SERVICE, &[0, 0], DONE);
        let off = panel.follow(DONE + ANSWER_COUNTS);
        assert_eq!(off, [setting(NTP_AUTO_CORRECTION, 0)], "at once");
        tell(&mut panel, from_unit::TIME_SERVICE, &[1, 1], DONE);
        tell(&mut panel, from_unit::TIME_SERVICE, &[1, 0], DONE);
        panel.count_start(DONE + 1);
        assert_eq!(panel.follow(2 * DONE), [], "the unit has gone");
        tell(&mut panel, from_unit::TIME_SERVICE, &[0, 0], 2 * DONE);
        assert_eq!(panel.next_event(), 2 * DONE + ANSWER_COUNTS);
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
        panel.count_start(0);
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
        let reports: Vec<Message> = [
            (Key::Vfo, true),
            (Key::Vfo, false),
            (Key::Ptt, true),
            (Key::SelectB, true),
            (Key::Digit9, true),
        ]
        .into_iter()
        .filter_map(|(key, is_down)| Panel::key(key, is_down))
        .collect();
        assert_eq!(
            contents(&reports),
            [
                (0x020E, 0x0110_2002, &[1, 1, 0, 0][..]),
                (0x020E, 0x0110_2002, &[1, 0, 0, 0]),
                (0x020E, 0x0110_2002, &[15, 1, 0, 0]),
                (0x020E, 0x0110_2002, &[25, 1, 0, 0]),
            ]
        );
    }

    #[test]
    fn the_texts_for_the_display_are_kept_until_they_are_fetched() {
        let mut panel = Panel::new(Vec::new());
        let question = b"\0\x01\x01\0Delete?\0\0OK\0";
        for (part, kind, data) in [
            (part::DISPLAY, 0x0A00_01B1, &question[..]),
            // No text begins there.
            (part::DISPLAY, 0x0A00_01B1, &question[..4]),
            (part::DISPLAY, 0x0A00_01B1, b"\0\x01\x01\0\0OK\0"),
            // Another part of the panel, and a message without a text.
            (part::SETTINGS, 0x0A00_01B1, question),
            (part::DISPLAY, 0x0A00_00C1, question),
        ] {
            panel.take(&Message::new(0x0A, part, kind, data), 0);
        }
        assert_eq!(panel.take_texts(), ["Delete?"], "up to the first NUL");
        assert_eq!(panel.take_texts(), [""; 0], "fetched");
        // Several texts in one message, each with its own bytes. One has none, one
        // has something after its end, and one fills its bytes.
        let several = |start, bytes, texts: [&[u8]; 4]| {
            let mut data = vec![b'_'; start];
            for text in texts {
                data.extend(text.iter().chain(&[0; 69]).take(bytes));
            }
            data
        };
        let rows = several(18, 29, [b"Name:", b"", b"Z\xFCrich\0OK", &[b'-'; 29]]);
        let lines = several(28, 25, [b"MCP Mode", b"", b"Clear?\0OK", &[b'='; 25]]);
        let notes = several(36, 25, [b"Stored", b"", b"Sure?\0OK", &[b'+'; 25]]);
        let call = several(287, 69, [b"N0CALL", b"", b"Hello\0OK", &[b'*'; 69]]);
        for (kind, data) in [
            (0x0A00_0101, &rows[..]),
            (0x0A00_01D1, &lines),
            (0x0A00_0191, &notes),
            (0x0A00_0291, &call),
            // What someone enters.
            (0x0A00_0281, b"\x01\0\0\0\0\0\0\0W1AW\0\0"),
        ] {
            panel.take(&Message::new(0x0E, part::DISPLAY, kind, data), 0);
        }
        let full = [('-', 29), ('=', 25), ('+', 25), ('*', 69)];
        let [row, line, note, text] = full.map(|(sign, count)| sign.to_string().repeat(count));
        let expected = [
            ["Name:", "Z\u{FC}rich", &row],
            ["MCP Mode", "Clear?", &line],
            ["Stored", "Sure?", &note],
            ["N0CALL", "Hello", &text],
        ];
        let shown = panel.take_texts();
        assert_eq!(
            shown,
            [&expected.concat()[..], &["W1AW"]].concat(),
            "every row of a list, every line of a box and all about a call"
        );
        for number in 0..=TEXT_LIMIT {
            let data = format!("\0\x01\x01\0{number}\0");
            let row = Message::new(0x0A, part::DISPLAY, 0x0A00_01B1, data.as_bytes());
            panel.take(&row, 0);
        }
        let texts = panel.take_texts();
        assert_eq!(texts.len(), TEXT_LIMIT, "the oldest is gone");
        assert_eq!(texts.first().map(String::as_str), Some("1"), "in order");
    }

    /// The part of the panel with the slot answers for itself, as late as the
    /// others. It has nothing to say about an empty slot.
    #[test]
    fn a_card_is_in_the_hands_of_its_own_part() {
        let files = Message::new(0x10, card::PART, 0x0101_3301, &[]);
        let mut panel = Panel::new(Vec::new());
        panel.take(&files, 0);
        assert_eq!(panel.follow(ANSWER_COUNTS), [], "an empty slot");
        panel.count_start(ANSWER_COUNTS);
        assert_eq!(panel.card_slot().insert(MemoryCard::new()), [], "not asked");
        panel.take(&files, ANSWER_COUNTS);
        assert_eq!(panel.follow(2 * ANSWER_COUNTS - 1), [], "not yet");
        assert_eq!(
            contents(&panel.follow(2 * ANSWER_COUNTS)),
            [(0x0010, 0x0101_4102, &[2, 0, 0, 0][..])],
            "a card without files is ready"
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
        panel.count_start(2 * START_COUNTS);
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
        let cases: [(u32, &[u8], u32, &[u8]); 7] = [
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
            (
                from_unit::GATEWAY_CALL,
                &[0],
                to_unit::GATEWAY_CALL,
                &[0, 0x7F, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            ),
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
        panel.count_start(0);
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

    /// A message that asks for four bytes of a picture.
    fn read(address: u32) -> Vec<u8> {
        [&[2, 128, 1, 0][..], &address.to_le_bytes(), &[0; 4]].concat()
    }

    /// The unit waits for none of them, and answers a computer meanwhile.
    #[test]
    fn a_panel_that_starts_gives_no_pictures_yet() {
        const START: u64 = 100 * COUNTS_PER_SECOND;
        let question = Message::new(0x05, 0x81, from_unit::PICTURE, &read(0x6_0000));
        let mut panel = Panel::new(Vec::new());
        assert_eq!(panel.answer(&question, PICTURES_COUNTS - 1), None);
        assert!(panel.answer(&question, PICTURES_COUNTS).is_some());
        panel.count_start(START);
        assert_eq!(panel.answer(&question, START + PICTURES_COUNTS - 1), None);
        assert!(panel.answer(&question, START + PICTURES_COUNTS).is_some());
    }

    #[test]
    fn pictures_are_written_and_read_in_parts() -> Result<(), &'static str> {
        let mut panel = Panel::new(vec![9]);
        panel.pictures_from = 0;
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
