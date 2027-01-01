//! The whole radio: the main unit, the operation panel, and the supply that
//! the panel switches off and on when the main unit wants to start again.

use kenwood_tmd750::types::{Band, StepCount, StepDirection};

use super::Port;
use super::card::MemoryCard;
use super::faults::{Direction, Fault, Passage};
use super::machine::Machine;
use super::panel::{Knob, Panel};
use super::signal_processor::{DataCall, SentCall};
use super::stand_ins::Transmission;
use super::storage::{Program, Storage};
use super::time::{COUNTS_PER_MILLISECOND, COUNTS_PER_SECOND};
use crate::error::{EmuError, Result};
use crate::link::Message;

/// From power-up until the main unit answers a computer.
const START_COUNTS: u64 = 4 * COUNTS_PER_SECOND;
/// From the main unit's request until the panel switches the supply off.
const SWITCHING_COUNTS: u64 = 5 * COUNTS_PER_MILLISECOND;
/// How long the main unit runs on without supply. It saves its changes then.
const SAVING_COUNTS: u64 = 20 * COUNTS_PER_MILLISECOND;

/// A radio that is switched on.
pub(super) struct Unit {
    program: Program,
    machine: Machine,
    panel: Panel,
    /// The way of a computer's messages between the panel and the main unit.
    passage: Passage,
    /// How long the flash takes to erase a sector, in timer counts.
    erase_counts: u64,
    /// The sectors that were erased before the last start.
    erased_sectors: u32,
    /// When the main unit was powered up last.
    started_at: u64,
    /// Why the radio no longer runs.
    stopped: Option<String>,
}

impl Unit {
    /// Switch a radio on.
    pub(super) fn power_on(program: Program, storage: Storage) -> Result<Self> {
        let Storage {
            mut flash,
            pictures,
        } = storage;
        program.install(&mut flash);
        Ok(Self {
            machine: Machine::power_up(program.code(), flash)?,
            program,
            panel: Panel::new(pictures),
            passage: Passage::default(),
            erase_counts: 0,
            erased_sectors: 0,
            started_at: 0,
            stopped: None,
        })
    }

    /// Time since the radio was switched on, in timer counts.
    fn now(&self) -> u64 {
        self.started_at + self.machine.now()
    }

    /// Expose the ports once the main unit has started and the panel has
    /// sent any knob positions requested during startup.
    pub(super) fn is_ready(&self) -> bool {
        self.machine.now() >= START_COUNTS && !self.panel.start_pending()
    }

    /// The operation panel.
    pub(super) const fn panel(&mut self) -> &mut Panel {
        &mut self.panel
    }

    /// Let time pass until `until`, or until the unit has sent something to
    /// the computer at `port`.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the program cannot go on or the
    /// radio was switched off. The radio does not run any more then.
    pub(super) fn run(&mut self, until: u64, port: Option<Port>) -> Result<()> {
        if let Some(reason) = &self.stopped {
            return Err(EmuError::RadioStopped {
                reason: reason.clone(),
            });
        }
        let result = self.run_both(until, port);
        if let Err(error) = &result {
            self.stopped = Some(match error {
                EmuError::RadioStopped { reason } => reason.clone(),
                other => other.to_string(),
            });
        }
        result
    }

    fn run_both(&mut self, until: u64, port: Option<Port>) -> Result<()> {
        while self.now() < until {
            if self.panel.takes_start_again() {
                self.start_again()?;
                continue;
            }
            let stop = self.next_arrival(until).min(self.panel.next_event());
            self.machine.run(stop - self.started_at)?;
            while let Some(message) = self.machine.next_message() {
                self.take(message);
            }
            for message in self.panel.follow(self.now()) {
                self.machine.send(&message);
            }
            self.deliver();
            if port.is_some_and(|port| self.panel.has_received(port)) {
                break;
            }
        }
        Ok(())
    }

    /// When the next message of a computer arrives, or `until` if that is
    /// earlier.
    fn next_arrival(&self, until: u64) -> u64 {
        self.passage
            .next_arrival()
            .map_or(until, |due| until.min(due))
    }

    /// Take a message from the main unit.
    fn take(&mut self, message: Message) {
        let now = self.now();
        if Panel::is_for_computer(&message) {
            let byte_counts = self.machine.panel_byte_counts();
            self.passage
                .send(Direction::ToComputer, message, now, byte_counts);
        } else {
            self.panel.take(&message, now);
        }
    }

    /// Hand over the messages of a computer that have arrived.
    fn deliver(&mut self) {
        let now = self.now();
        while let Some(arrival) = self.passage.arrival(Direction::ToRadio, now) {
            self.machine
                .send_with_loss(&arrival.message, arrival.lost_byte);
        }
        while let Some(arrival) = self.passage.arrival(Direction::ToComputer, now) {
            self.panel.take(&arrival.message, now);
        }
    }

    /// Send a computer's bytes to the main unit.
    pub(super) fn send(&mut self, port: Port, bytes: &[u8]) {
        let now = self.now();
        let byte_counts = self.machine.panel_byte_counts();
        for message in Panel::from_computer(port, bytes) {
            self.passage
                .send(Direction::ToRadio, message, now, byte_counts);
        }
        self.deliver();
    }

    /// Let a fault happen to a message of a computer.
    pub(super) fn add_fault(&mut self, fault: Fault) {
        self.passage.add_fault(fault);
    }

    /// How many faults have not happened yet.
    pub(super) fn waiting_faults(&self) -> usize {
        self.passage.waiting_faults()
    }

    /// Let the flash take this long to erase a sector.
    pub(super) fn set_erase_counts(&mut self, counts: u64) {
        self.erase_counts = counts;
        self.machine.set_erase_counts(counts);
    }

    /// How many sectors of the flash were erased since the radio was switched on.
    pub(super) fn erased_sectors(&self) -> u32 {
        self.erased_sectors + self.machine.erased_sectors()
    }

    /// Turn a knob of band A (0) or band B (1) to a level.
    pub(super) fn turn(&mut self, knob: Knob, band: u8, level: u8) {
        for message in self.panel.turn(knob, band, level) {
            self.machine.send(&message);
        }
    }

    /// Turn the tuning dial by some clicks.
    pub(super) fn turn_dial(&mut self, direction: StepDirection, clicks: StepCount) {
        self.machine.send(&Panel::dial(direction, clicks));
    }

    /// Press a key, or let it go.
    pub(super) fn press(&mut self, key: super::Key, is_down: bool) {
        match Panel::key(key, is_down) {
            Some(message) => self.machine.send(&message),
            None => self.machine.set_ptt(is_down),
        }
    }

    /// Put a memory card into the slot of the panel, in place of one that is there.
    pub(super) fn insert_card(&mut self, card: MemoryCard) {
        for message in self.panel.card_slot().insert(card) {
            self.machine.send(&message);
        }
    }

    /// Take the memory card out of the slot.
    pub(super) fn take_card(&mut self) -> Option<MemoryCard> {
        let (card, reports) = self.panel.card_slot().take();
        for message in reports {
            self.machine.send(&message);
        }
        card
    }

    /// Let the GPS receiver report a sentence.
    pub(super) fn receive_gps_sentence(&mut self, sentence: &str) {
        if let Some(message) = self.panel.gps_sentence(sentence) {
            self.machine.send(&message);
        }
    }

    /// Whether the main unit has its transmitter on.
    pub(super) fn is_transmitting(&self) -> bool {
        self.machine.is_transmitting()
    }

    /// Take the transmissions that have begun since the last call.
    pub(super) fn take_transmissions(&mut self) -> Vec<Transmission> {
        self.machine.take_transmissions()
    }

    /// Let the radio receive a packet.
    ///
    /// # Errors
    /// Returns [`EmuError::PacketTooLong`] when no radio could receive it.
    pub(super) fn receive_packet(&mut self, packet: &[u8]) -> Result<()> {
        self.machine.receive_packet(packet)
    }

    /// Take the packets that the radio has sent since the last call.
    pub(super) fn take_sent_packets(&mut self) -> Vec<Vec<u8>> {
        self.machine.take_sent_packets()
    }

    /// Let a band receive a D-STAR call with data.
    pub(super) fn receive_data_call(&mut self, band: Band, call: &DataCall) {
        self.machine.receive_data_call(band, call);
    }

    /// Take the D-STAR calls that the radio has sent since the last time.
    pub(super) fn take_sent_calls(&mut self) -> Vec<SentCall> {
        self.machine.take_sent_calls()
    }

    /// Let the main unit run on by itself for a while.
    fn run_alone(&mut self, counts: u64) -> Result<()> {
        let end = self.machine.now() + counts;
        while self.machine.now() < end {
            self.machine.run(end)?;
        }
        Ok(())
    }

    /// Switch the supply off, and take the flash when the unit has saved its
    /// changes.
    fn cut_supply(&mut self) -> Result<Vec<u8>> {
        self.machine.set_supply(false);
        self.run_alone(SAVING_COUNTS)?;
        Ok(self.machine.take_flash())
    }

    fn start_again(&mut self) -> Result<()> {
        self.run_alone(SWITCHING_COUNTS)?;
        let flash = self.cut_supply()?;
        self.started_at = self.now();
        self.erased_sectors = self.erased_sectors();
        self.machine = Machine::power_up(self.program.code(), flash)?;
        self.machine.set_erase_counts(self.erase_counts);
        self.passage.lose_messages();
        self.panel.count_start(self.started_at);
        Ok(())
    }

    /// Switch the radio off, and take out what it keeps.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] as [`Self::run`] does.
    pub(super) fn switch_off(&mut self, now: u64) -> Result<Storage> {
        self.run(now, None)?;
        let mut flash = self.cut_supply()?;
        self.program.remove(&mut flash);
        self.stopped = Some("it was switched off".to_owned());
        Ok(Storage {
            flash,
            pictures: self.panel.take_pictures(),
        })
    }
}
