//! The way of the messages between a computer and the main unit, how long they
//! take on the serial line inside the radio, and what goes wrong with them.

use std::collections::VecDeque;
use std::time::Duration;

use super::panel::{port_bytes, port_data};
use super::time::counts;
use crate::link::Message;

/// Which way a message goes between a computer and the main unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// From the computer to the main unit. Each write of a
    /// [`Connection`](super::Connection) begins a message, and the panel passes
    /// on at most 240 bytes in one.
    ToRadio,
    /// From the main unit to the computer. The main unit decides how much it
    /// sends in a message.
    ToComputer,
}

/// What a [`Fault`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Damage {
    /// The message does not arrive.
    Lost,
    /// This byte does not arrive.
    ByteLost(usize),
    /// This byte arrives with this value.
    ByteChanged(usize, u8),
    /// This byte gets lost on the line inside the radio.
    LineByteLost(usize),
    /// The message arrives later.
    Late(Duration),
}

/// Bytes on the line inside the radio beside those of the computer: 20 before
/// them and 4 behind them.
const LINE_BYTES: usize = 24;

/// Something that goes wrong with one message between a computer and the main
/// unit. [`EmulatedRadio::add_fault`](super::EmulatedRadio::add_fault) lets it
/// happen.
///
/// ```
/// use std::time::Duration;
/// use tmd750_emu::radio::{Direction, Fault};
///
/// // The third message to the radio is lost.
/// let _request = Fault::lost(Direction::ToRadio).after(2);
/// // The next answer that begins with a W comes half a second late.
/// let late = Fault::late(Direction::ToComputer, Duration::from_millis(500));
/// let _page = late.starting_with(b"W");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    direction: Direction,
    damage: Damage,
    start: Vec<u8>,
    passing: usize,
}

impl Fault {
    const fn new(direction: Direction, damage: Damage) -> Self {
        Self {
            direction,
            damage,
            start: Vec::new(),
            passing: 0,
        }
    }

    /// The message does not arrive.
    #[must_use]
    pub const fn lost(direction: Direction) -> Self {
        Self::new(direction, Damage::Lost)
    }

    /// The message arrives without the byte at `at`, which counts from zero. A
    /// message without such a byte passes, and the next one is looked at.
    #[must_use]
    pub const fn byte_lost(direction: Direction, at: usize) -> Self {
        Self::new(direction, Damage::ByteLost(at))
    }

    /// The byte at `at`, which counts from zero, arrives as `value`. A message
    /// without such a byte passes, and the next one is looked at.
    #[must_use]
    pub const fn byte_changed(direction: Direction, at: usize, value: u8) -> Self {
        Self::new(direction, Damage::ByteChanged(at, value))
    }

    /// One byte of a message to the main unit gets lost on the serial line inside
    /// the radio.
    ///
    /// The panel puts 20 bytes of its own before those of the computer and 4
    /// behind them. `at` counts all of them from zero. What the main unit makes
    /// of the rest is up to its firmware. A message without such a byte passes,
    /// and the next one is looked at.
    #[must_use]
    pub const fn line_byte_lost(at: usize) -> Self {
        Self::new(Direction::ToRadio, Damage::LineByteLost(at))
    }

    /// The message arrives after `delay`. The messages behind it in the same
    /// direction wait for it.
    #[must_use]
    pub const fn late(direction: Direction, delay: Duration) -> Self {
        Self::new(direction, Damage::Late(delay))
    }

    /// Let this many messages pass that the fault would fit.
    #[must_use]
    pub const fn after(mut self, messages: usize) -> Self {
        self.passing = messages;
        self
    }

    /// Look only at messages that begin with these bytes.
    #[must_use]
    pub fn starting_with(mut self, bytes: &[u8]) -> Self {
        self.start = bytes.to_vec();
        self
    }

    /// Whether the fault can happen to a message with these bytes.
    fn fits(&self, bytes: &[u8]) -> bool {
        let long_enough = match self.damage {
            Damage::Lost | Damage::Late(_) => true,
            Damage::ByteLost(at) | Damage::ByteChanged(at, _) => at < bytes.len(),
            Damage::LineByteLost(at) => at < bytes.len() + LINE_BYTES,
        };
        long_enough && bytes.starts_with(&self.start)
    }
}

/// A message that arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Arrival {
    pub(super) message: Message,
    /// Which of its bytes on the line inside the radio gets lost.
    pub(super) lost_byte: Option<usize>,
}

/// The way in one direction.
#[derive(Debug, Default)]
struct Lane {
    /// The faults that wait for their messages, in the order in which they
    /// happen.
    faults: VecDeque<Fault>,
    /// The messages on their way, with the time at which they arrive.
    messages: VecDeque<(u64, Arrival)>,
}

impl Lane {
    /// What goes wrong with a message that has these bytes.
    fn strike(&mut self, bytes: &[u8]) -> Option<Damage> {
        let fault = self.faults.front_mut().filter(|fault| fault.fits(bytes))?;
        if let Some(passing) = fault.passing.checked_sub(1) {
            fault.passing = passing;
            return None;
        }
        self.faults.pop_front().map(|fault| fault.damage)
    }

    /// Send a message at the time `now`, on a line where a byte takes
    /// `byte_counts`. It arrives with its last byte. The line takes one message
    /// after the other.
    fn send(&mut self, mut message: Message, now: u64, byte_counts: u64) {
        let mut start = now;
        let mut lost_byte = None;
        let mut bytes = port_bytes(&message.data).to_vec();
        match self.strike(&bytes) {
            None => {}
            Some(Damage::Lost) => return,
            Some(Damage::ByteLost(at)) => {
                let _lost = bytes.remove(at);
                // Without a byte there is nothing to pass on.
                if bytes.is_empty() {
                    return;
                }
                message.data = port_data(&bytes);
            }
            Some(Damage::ByteChanged(at, value)) => {
                if let Some(byte) = bytes.get_mut(at) {
                    *byte = value;
                }
                message.data = port_data(&bytes);
            }
            Some(Damage::LineByteLost(at)) => lost_byte = Some(at),
            Some(Damage::Late(delay)) => start = now.saturating_add(counts(delay)),
        }
        let before = self.messages.back().map_or(0, |(due, _arrival)| *due);
        let length = u64::try_from(bytes.len() + LINE_BYTES).unwrap_or(u64::MAX);
        let due = start
            .max(before)
            .saturating_add(length.saturating_mul(byte_counts));
        self.messages
            .push_back((due, Arrival { message, lost_byte }));
    }
}

/// The way of the messages between the ports for computers and the main unit.
#[derive(Debug, Default)]
pub(super) struct Passage {
    to_radio: Lane,
    to_computer: Lane,
}

impl Passage {
    const fn lane(&mut self, direction: Direction) -> &mut Lane {
        match direction {
            Direction::ToRadio => &mut self.to_radio,
            Direction::ToComputer => &mut self.to_computer,
        }
    }

    /// Let a fault happen when those before it have happened.
    pub(super) fn add_fault(&mut self, fault: Fault) {
        self.lane(fault.direction).faults.push_back(fault);
    }

    /// How many faults have not happened yet.
    pub(super) fn waiting_faults(&self) -> usize {
        self.to_radio.faults.len() + self.to_computer.faults.len()
    }

    /// Send a message of a port at the time `now`, on a line where a byte takes
    /// `byte_counts`. [`Self::arrival`] gives what arrives of it.
    pub(super) fn send(
        &mut self,
        direction: Direction,
        message: Message,
        now: u64,
        byte_counts: u64,
    ) {
        self.lane(direction).send(message, now, byte_counts);
    }

    /// When the next message arrives, if one is on its way.
    pub(super) fn next_arrival(&self) -> Option<u64> {
        [&self.to_radio, &self.to_computer]
            .into_iter()
            .filter_map(|lane| lane.messages.front())
            .map(|(due, _arrival)| *due)
            .min()
    }

    /// The next message that has arrived by `now`.
    pub(super) fn arrival(&mut self, direction: Direction, now: u64) -> Option<Arrival> {
        self.lane(direction)
            .messages
            .pop_front_if(|(due, _arrival)| *due <= now)
            .map(|(_due, arrival)| arrival)
    }

    /// Lose the messages that are on their way, because the main unit starts
    /// again. The faults stay.
    pub(super) fn lose_messages(&mut self) {
        self.to_radio.messages.clear();
        self.to_computer.messages.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radio::time::COUNTS_PER_MILLISECOND;

    use Direction::{ToComputer, ToRadio};

    fn message(bytes: &[u8]) -> Message {
        Message::new(0x89, 0x09, 0x0090_0102, &port_data(bytes))
    }

    /// Send messages with these bytes at once. Gives what arrives of them, and
    /// the byte of each that is lost on the line.
    fn pass(
        passage: &mut Passage,
        direction: Direction,
        messages: &[&[u8]],
    ) -> Vec<(Vec<u8>, Option<usize>)> {
        for bytes in messages {
            passage.send(direction, message(bytes), 0, 0);
        }
        std::iter::from_fn(|| passage.arrival(direction, u64::MAX))
            .map(|arrival| {
                let bytes = port_bytes(&arrival.message.data).to_vec();
                (bytes, arrival.lost_byte)
            })
            .collect()
    }

    #[test]
    fn faults_happen_one_after_the_other_in_each_direction() {
        let mut passage = Passage::default();
        passage.add_fault(Fault::lost(ToRadio).after(1));
        passage.add_fault(Fault::byte_changed(ToRadio, 0, b'x'));
        passage.add_fault(Fault::lost(ToComputer));
        assert_eq!(passage.waiting_faults(), 3, "all wait");
        assert_eq!(
            pass(&mut passage, ToRadio, &[b"1", b"2", b"3", b"4"]),
            [(b"1", None), (b"x", None), (b"4", None)]
                .map(|(bytes, lost): (&[u8; 1], _)| (bytes.to_vec(), lost)),
            "the second counts from after the first"
        );
        assert_eq!(passage.waiting_faults(), 1, "the other direction");
        assert_eq!(pass(&mut passage, ToComputer, &[b"1"]), [], "lost");
        assert_eq!(passage.waiting_faults(), 0, "all have happened");
    }

    #[test]
    fn a_fault_waits_for_a_message_that_fits() {
        let mut passage = Passage::default();
        passage.add_fault(Fault::byte_lost(ToRadio, 1));
        passage.add_fault(Fault::byte_changed(ToRadio, 0, 9).starting_with(b"W"));
        passage.add_fault(Fault::line_byte_lost(LINE_BYTES + 1));
        passage.add_fault(Fault::byte_lost(ToRadio, 0));
        assert_eq!(
            pass(
                &mut passage,
                ToRadio,
                &[b"1", b"RA", b"RB", b"W", b"2", b"RC", b"3"]
            ),
            [
                (b"1".to_vec(), None),
                (b"R".to_vec(), None),
                (b"RB".to_vec(), None),
                (vec![9], None),
                (b"2".to_vec(), None),
                (b"RC".to_vec(), Some(LINE_BYTES + 1)),
            ],
            "too short, short, another start, changed, too short, short on the line, nothing left"
        );
    }

    #[test]
    fn a_late_message_holds_up_those_behind_it() {
        const DELAY: Duration = Duration::from_millis(5);
        const DUE: u64 = 100 + 5 * COUNTS_PER_MILLISECOND;
        let mut passage = Passage::default();
        assert_eq!(passage.next_arrival(), None, "nothing on its way");
        passage.add_fault(Fault::late(ToComputer, DELAY));
        passage.send(ToComputer, message(b"1"), 100, 0);
        passage.send(ToComputer, message(b"2"), 200, 0);
        assert_eq!(passage.next_arrival(), Some(DUE), "the late one");
        assert_eq!(passage.arrival(ToComputer, DUE - 1), None, "not yet");
        let arrivals = [(); 3].map(|()| passage.arrival(ToComputer, DUE));
        assert_eq!(
            arrivals.map(|arrival| arrival.map(|arrival| arrival.message)),
            [Some(message(b"1")), Some(message(b"2")), None],
            "in turn"
        );
        passage.send(ToRadio, message(b"3"), 300, 0);
        assert_eq!(passage.next_arrival(), Some(300), "at once");
        passage.add_fault(Fault::lost(ToRadio));
        passage.lose_messages();
        assert_eq!(passage.next_arrival(), None, "lost at a new start");
        assert_eq!(passage.waiting_faults(), 1, "the fault stays");
    }

    #[test]
    fn a_message_takes_its_time_on_the_line() {
        const BYTE_COUNTS: u64 = 10;
        // Three bytes, with the 24 around them.
        const MESSAGE_COUNTS: u64 = 270;
        const DELAY: Duration = Duration::from_millis(5);
        const LATE: u64 = 1_000 + 5 * COUNTS_PER_MILLISECOND + MESSAGE_COUNTS;
        let mut passage = Passage::default();
        let mut dues = |direction, sent: &[u64]| {
            for now in sent {
                passage.send(direction, message(b"ID\r"), *now, BYTE_COUNTS);
            }
            let mut dues = Vec::new();
            while let Some(due) = passage.next_arrival() {
                assert_eq!(passage.arrival(direction, due - 1), None, "not yet");
                assert!(passage.arrival(direction, due).is_some(), "now");
                dues.push(due);
            }
            dues
        };
        assert_eq!(dues(ToRadio, &[100, 110, 700]), [370, 640, 970], "in turn");
        assert_eq!(dues(ToComputer, &[300]), [570], "a line of its own");
        passage.add_fault(Fault::late(ToRadio, DELAY));
        passage.send(ToRadio, message(b"ID\r"), 1_000, BYTE_COUNTS);
        assert_eq!(passage.next_arrival(), Some(LATE), "the delay comes before");
    }
}
