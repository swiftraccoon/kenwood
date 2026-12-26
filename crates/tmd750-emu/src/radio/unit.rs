//! The whole radio: the main unit, the operation panel, and the supply that
//! the panel switches off and on when the main unit wants to start again.

use std::time::{Duration, Instant};

use super::Port;
use super::machine::Machine;
#[cfg(test)]
use super::machine::WatchedWrites;
use super::panel::{Knob, Panel};
use super::storage::{Program, Storage};
use super::time::{COUNTS_PER_MILLISECOND, COUNTS_PER_SECOND};
use crate::error::{EmuError, Result};
use crate::panel_update::PanelLine;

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
    /// The serial line to the program of the operation panel, when the panel
    /// stand-in does not answer the main unit itself.
    line: Option<Box<dyn PanelLine + Send>>,
    /// When the main unit was powered up last.
    started_at: u64,
    /// Why the radio no longer runs.
    stopped: Option<String>,
}

impl Unit {
    /// Switch a radio on.
    pub(super) fn power_on(program: Program, storage: Storage) -> Result<Self> {
        Self::power_on_with_line(program, storage, None)
    }

    /// Switch a radio on, with a serial line to the program of the operation
    /// panel in place of the panel stand-in.
    pub(super) fn power_on_with_line(
        program: Program,
        storage: Storage,
        line: Option<Box<dyn PanelLine + Send>>,
    ) -> Result<Self> {
        let Storage {
            mut flash,
            pictures,
        } = storage;
        program.install(&mut flash);
        Ok(Self {
            machine: Machine::power_up(program.code(), flash)?,
            program,
            panel: Panel::new(pictures),
            line,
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
        if self.line.is_some() {
            return self.run_with_line(until, port);
        }
        while self.now() < until {
            if self.panel.takes_start_again() {
                self.start_again()?;
                continue;
            }
            let stop = until.min(self.panel.next_event());
            self.machine.run(stop - self.started_at)?;
            while let Some(message) = self.machine.next_message() {
                self.panel.take(&message, self.now());
            }
            for message in self.panel.follow(self.now()) {
                self.machine.send(&message);
            }
            if port.is_some_and(|port| self.panel.has_received(port)) {
                break;
            }
        }
        Ok(())
    }

    /// Let the main unit and the program of the operation panel run together.
    fn run_with_line(&mut self, until: u64, port: Option<Port>) -> Result<()> {
        while self.now() < until {
            if self.panel.takes_start_again() {
                self.start_again()?;
                continue;
            }
            if let Some(line) = &mut self.line {
                let bytes = line.receive(Instant::now())?;
                if !bytes.is_empty() {
                    self.machine.receive_from_panel(bytes);
                }
            }
            self.machine.run(until - self.started_at)?;
            let mut sent = false;
            while let Some((message, bytes)) = self.machine.next_message_and_bytes() {
                self.panel.take(&message, self.now());
                if let Some(line) = &mut self.line {
                    line.send(&bytes)?;
                    sent |= message.kind == 0x0010_0401;
                }
            }
            if sent && let Some(line) = &mut self.line {
                let deadline = Instant::now() + Duration::from_millis(10);
                let bytes = line.receive(deadline)?;
                if !bytes.is_empty() {
                    self.machine.receive_from_panel(bytes);
                }
            }
            if port.is_some_and(|port| self.panel.has_received(port)) {
                break;
            }
        }
        Ok(())
    }

    /// Send a computer's bytes to the main unit.
    pub(super) fn send(&mut self, port: Port, bytes: &[u8]) {
        for message in Panel::from_computer(port, bytes) {
            self.machine.send(&message);
        }
    }

    /// Turn a knob of band A (0) or band B (1) to a level.
    pub(super) fn turn(&mut self, knob: Knob, band: u8, level: u8) {
        for message in self.panel.turn(knob, band, level) {
            self.machine.send(&message);
        }
    }

    /// Press a key of the panel, or let it go.
    pub(super) fn press(&mut self, key: super::Key, is_down: bool) {
        self.machine.send(&Panel::key(key, is_down));
    }

    /// Let the GPS receiver report a sentence.
    pub(super) fn receive_gps_sentence(&mut self, sentence: &str) {
        if let Some(message) = self.panel.gps_sentence(sentence) {
            self.machine.send(&message);
        }
    }

    /// Send a message from the panel to the main unit.
    #[cfg(test)]
    pub(super) fn send_message(&mut self, message: &crate::link::Message) {
        self.machine.send(message);
    }

    /// Read memory of the main unit.
    pub(super) fn read_memory(&self, address: u32, size: usize) -> Result<Vec<u8>> {
        self.machine.read_memory(address, size)
    }

    /// Record the program counters that write to an address range.
    #[cfg(test)]
    pub(super) fn watch_writes(
        &mut self,
        begin: u32,
        end: u32,
    ) -> Result<std::sync::Arc<std::sync::Mutex<Vec<u64>>>> {
        self.machine.watch_writes(begin, end)
    }

    /// Record the program counters that write to an address range, with the
    /// values written.
    #[cfg(test)]
    pub(super) fn watch_writes_values(&mut self, begin: u32, end: u32) -> Result<WatchedWrites> {
        self.machine.watch_writes_values(begin, end)
    }

    /// Record the program counters that read an address range.
    pub(super) fn watch_reads(
        &mut self,
        begin: u32,
        end: u32,
    ) -> Result<std::sync::Arc<std::sync::Mutex<Vec<u64>>>> {
        self.machine.watch_reads(begin, end)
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
        self.machine = Machine::power_up(self.program.code(), flash)?;
        self.panel.count_start();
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
