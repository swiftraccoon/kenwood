//! The devices of the main unit as its processor sees them, each behind its
//! memory addresses, and the time.

use std::collections::BTreeMap;

use dstar_gateway_core::DstarHeader;
use kenwood_tmd750::types::Band;

use super::clock::Clock;
use super::dma::{DmaController, Request, Transfer};
use super::flash::Flash;
use super::interrupts::{Interrupt, InterruptController};
use super::pins::{Pin, Pins};
use super::serial::{self, SerialPort};
use super::signal_processor::{
    CHANNEL_COUNTS, DataBlock, DataCall, FRAME_COUNTS, Playback, SignalProcessor,
};
use super::stand_ins::{RadioBoard, Transmission, converter_answer};
use super::time::COUNTS_PER_MILLISECOND;
use super::timer::{CompareTimer, LongTimer};
use crate::link::{Message, Receiver};

/// First address of the devices with a register block of their own.
pub(super) const DEVICES: u32 = 0x01C0_0000;
/// Bytes from the first device to the end of the last.
pub(super) const DEVICES_BYTES: usize = 0x0031_2000;

/// Base addresses of the register blocks.
mod base {
    /// `EDMA3_0` channel controller, the only block over 4 KiB.
    pub(super) const DMA: u32 = 0x01C0_0000;
    pub(super) const DMA_LAST: u32 = DMA + 0x7FFF;
    /// Power and sleep controller 0.
    pub(super) const POWER_0: u32 = 0x01C1_0000;
    /// Power and sleep controller 1.
    pub(super) const POWER_1: u32 = 0x01E2_7000;
    /// System configuration module 0.
    pub(super) const SYSTEM: u32 = 0x01C1_4000;
    pub(super) const SPI_0: u32 = 0x01C4_1000;
    pub(super) const SPI_1: u32 = 0x01F0_E000;
    pub(super) const UART_0: u32 = 0x01C4_2000;
    pub(super) const UART_1: u32 = 0x01D0_C000;
    pub(super) const UART_2: u32 = 0x01D0_D000;
    pub(super) const PINS: u32 = 0x01E2_6000;
    pub(super) const TIMER_2: u32 = 0x01F0_C000;
    pub(super) const TIMER_3: u32 = 0x01F0_D000;
}

/// Offsets of the few registers that are not kept by a model of their own.
mod register {
    /// `MDSTAT0`: state of a module, at both power controllers.
    pub(super) const MODULE_STATE: u32 = 0x800;
    /// `MDCTL0`: state asked for, at both power controllers.
    pub(super) const MODULE_CONTROL: u32 = 0xA00;
    /// `MDCTL15` of controller 0: the signal processor.
    pub(super) const SIGNAL_PROCESSOR_CONTROL: u32 = 0xA3C;
    /// `CHIPSIG`: interrupts between the two processors.
    pub(super) const CHIP_SIGNAL: u32 = 0x174;
    /// `SPIFLG`: state of a transfer.
    pub(super) const SPI_FLAGS: u32 = 0x10;
    /// `SPIDAT0`: the next word to send.
    pub(super) const SPI_DATA: u32 = 0x38;
}

/// Block of a register: the devices other than the DMA controller have 4 KiB.
const BLOCK: u32 = !0xFFF;
/// `MDSTAT` and `MDCTL` bits with the state of a module.
const MODULE_STATE_BITS: u32 = 0x1F;
/// `MDCTL` bit: the module is not held in reset.
const RELEASED: u32 = 1 << 8;
/// `CHIPSIG` bit: a command for the signal processor.
const COMMAND_SIGNAL: u32 = 1 << 3;
/// `SPIFLG` bits: a word can be sent, and one has been received.
const SPI_READY: u32 = 0x300;
/// DMA channel that receives from SPI 0.
const SPI_0_RECEIVE: usize = 14;

/// The supply of the unit is present while this pin is high.
const SUPPLY: Pin = Pin::new(1, 11);
/// `[PTT]` on the microphone pulls this pin low.
const PTT: Pin = Pin::new(0, 7);
/// Inputs that are high in a TM-D750 for the North American market while no
/// `[PTT]` is held: the supply, `[PTT]`, the locked synthesizers of both
/// receivers, a pulled-up input and the three that code the type `K,2,1`.
const HIGH_INPUTS: [Pin; 7] = [
    SUPPLY,
    PTT,
    Pin::new(0, 13),
    Pin::new(0, 15),
    Pin::new(2, 0),
    Pin::new(2, 8),
    Pin::new(3, 13),
];

/// Something that happens a while after its cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Event {
    /// The signal processor starts.
    SignalProcessorStarted,
    /// The signal processor takes the command that was given to it.
    CommandTaken,
    /// The signal processor wants to report something.
    ReportDue,
    /// The channel is free for the packets that wait.
    ChannelFree,
    /// A packet has been sent.
    PacketSent,
    /// The next part of the radio's D-STAR call is there.
    CallPart,
    /// The next part of a D-STAR call that a band receives is there.
    HeardPart,
    /// A part of a D-STAR call from a computer has been played.
    Played,
    /// The converter has exchanged its words.
    Converted,
}

/// Bytes that a transfer brings back into memory, with their address.
pub(super) type Received = Vec<(u32, [u8; 2])>;

/// Everything around the processor.
#[derive(Debug)]
pub(super) struct Devices {
    pub(super) clock: Clock,
    interrupts: InterruptController,
    timer: CompareTimer,
    long_timer: LongTimer,
    dma: DmaController,
    /// UART 1, the line to the operation panel.
    panel_port: SerialPort,
    /// UART 0, the line to the radio-frequency board.
    radio_board_port: SerialPort,
    /// UART 2, the connector for a weather station. Nothing is connected.
    weather_port: SerialPort,
    pins: Pins,
    flash: Flash,
    signal_processor: SignalProcessor,
    radio_board: RadioBoard,
    /// What the unit has sent to the panel.
    to_panel: Receiver,
    /// The unit has sent something to the panel since this was cleared.
    pub(super) spoke: bool,
    /// Why the radio cannot go on: its program failed, or it transmits in a place
    /// that nobody can tell.
    pub(super) failure: Option<String>,
    events: Vec<(u64, Event)>,
    /// Registers without a model: each holds what was written last.
    registers: BTreeMap<u32, u32>,
}

/// Part of a word that an access of `size` bytes at `address` covers: how far
/// it is shifted, and its bits after shifting back.
const fn lane(address: u32, size: usize) -> (u32, u32) {
    let bits = match size {
        1 => 0xFF,
        2 => 0xFFFF,
        _ => u32::MAX,
    };
    (8 * (address & 3), bits)
}

impl Devices {
    /// All devices at power-up, with these contents of the flash.
    pub(super) fn new(flash: Vec<u8>) -> Self {
        Self {
            clock: Clock::default(),
            interrupts: InterruptController::new(),
            timer: CompareTimer::default(),
            long_timer: LongTimer::default(),
            dma: DmaController::new(),
            panel_port: SerialPort::default(),
            radio_board_port: SerialPort::default(),
            weather_port: SerialPort::default(),
            pins: Pins::new(&HIGH_INPUTS),
            flash: Flash::new(flash),
            signal_processor: SignalProcessor::default(),
            radio_board: RadioBoard::default(),
            to_panel: Receiver::default(),
            spoke: false,
            failure: None,
            events: Vec::new(),
            registers: BTreeMap::new(),
        }
    }

    /// Take the contents of the flash from a unit that is no longer used.
    pub(super) fn take_flash(&mut self) -> Vec<u8> {
        self.flash.take_contents()
    }

    /// Let the flash take this long to erase a sector.
    pub(super) const fn set_erase_counts(&mut self, counts: u64) {
        self.flash.set_erase_counts(counts);
    }

    /// How many sectors of the flash the unit has erased.
    pub(super) const fn erased_sectors(&self) -> u32 {
        self.flash.erased_sectors()
    }

    /// Whether the processor has an interrupt to serve.
    pub(super) fn interrupted(&self) -> bool {
        self.interrupts.irq().is_some()
    }

    /// Raise an interrupt, and let the processor look for it soon.
    pub(super) fn raise(&mut self, interrupt: Interrupt) {
        self.interrupts.raise(interrupt);
        self.clock.stop_soon();
    }

    fn schedule(&mut self, counts: u64, event: Event) {
        self.events.push((self.clock.now() + counts, event));
        self.clock.stop_soon();
    }

    /// Schedule an event, unless the same one will happen already.
    fn schedule_once(&mut self, counts: u64, event: Event) {
        if !self.events.iter().any(|(_at, other)| *other == event) {
            self.schedule(counts, event);
        }
    }

    /// The next event that is due, if any.
    pub(super) fn take_due_event(&mut self) -> Option<Event> {
        let now = self.clock.now();
        let index = self.events.iter().position(|(at, _event)| *at <= now)?;
        Some(self.events.remove(index).1)
    }

    /// Hold the signal processor in reset. Everything that it does ends.
    fn reset_signal_processor(&mut self) {
        self.signal_processor.reset();
        self.events
            .retain(|(_at, event)| *event == Event::Converted);
    }

    /// Let the signal processor do something, and report what came of it.
    pub(super) fn signal_processor<R>(&mut self, act: impl FnOnce(&mut SignalProcessor) -> R) -> R {
        let result = act(&mut self.signal_processor);
        self.report_after(0);
        result
    }

    /// Let the signal processor report after this time, if there is something to
    /// report and no report is due before.
    pub(super) fn report_after(&mut self, counts: u64) {
        if self.signal_processor.has_reports() {
            self.schedule_once(counts, Event::ReportDue);
        }
    }

    /// Give the signal processor a packet to send.
    pub(super) fn send_packet(&mut self, packet: Vec<u8>) {
        if self.signal_processor(|processor| processor.take(packet)) {
            self.schedule(CHANNEL_COUNTS, Event::ChannelFree);
        }
    }

    /// The channel is free: send the packets that wait.
    pub(super) fn begin_transmission(&mut self) {
        if let Some(counts) = self.signal_processor(SignalProcessor::begin) {
            self.schedule(counts, Event::PacketSent);
        }
    }

    /// A packet is out: send the next one, or end the transmission.
    pub(super) fn finish_packet(&mut self) {
        if let Some(counts) = self.signal_processor(SignalProcessor::finish) {
            self.schedule(counts, Event::PacketSent);
        }
    }

    /// Let the signal processor begin a D-STAR call of the radio, with voice or
    /// with these data. Its header is out after `header_counts`. A call that has
    /// not ended goes on no more.
    pub(super) fn begin_call(
        &mut self,
        header: DstarHeader,
        data: Option<&DataBlock>,
        header_counts: u64,
    ) {
        self.signal_processor.begin_call(header, data);
        self.events.retain(|(_at, event)| *event != Event::CallPart);
        self.schedule(header_counts, Event::CallPart);
    }

    /// Let the signal processor report the next part of the D-STAR call. Gives
    /// the bytes that go into the shared memory with it, and their address.
    pub(super) fn continue_call(&mut self) -> Option<(u32, Vec<u8>)> {
        let transmits = self.is_transmitting();
        let part = self.signal_processor(|processor| processor.continue_call(transmits));
        if self.signal_processor.has_call() {
            self.schedule(FRAME_COUNTS, Event::CallPart);
        }
        part
    }

    /// Let a band receive a D-STAR call with data.
    pub(super) fn receive_call(&mut self, band: Band, call: &DataCall) {
        if let Some(counts) = self.signal_processor.receive_call(band, call) {
            self.schedule(counts, Event::HeardPart);
        }
    }

    /// The band that receives a D-STAR call now, if one does. A band that transmits
    /// itself receives none.
    fn receiving_band(&self) -> Option<Band> {
        let band = self.signal_processor.called_band()?;
        (self.radio_board.transmitting_band() != Some(band)).then_some(band)
    }

    /// Let the signal processor report the next part of the D-STAR calls that the
    /// bands receive. Gives the bytes that go into the shared memory with it, and
    /// their address.
    pub(super) fn hear(&mut self) -> Option<(u32, Vec<u8>)> {
        let listens = self.receiving_band().is_some();
        let part = self.signal_processor(|processor| processor.hear(listens));
        if let Some(counts) = self.signal_processor.next_heard() {
            self.schedule(counts, Event::HeardPart);
        }
        part
    }

    /// Let the signal processor play a part of a D-STAR call from a computer in
    /// this band.
    pub(super) fn play(&mut self, band: Band, part: Playback) {
        self.signal_processor.play(band, part);
        self.schedule_once(FRAME_COUNTS, Event::Played);
    }

    fn raise_timer_interrupts(&mut self) {
        for register in self.timer.met(self.clock.now()) {
            self.raise(Interrupt::Compare(register));
        }
    }

    /// Raise the interrupts of the timer and of the lines on which bytes wait.
    pub(super) fn raise_due_interrupts(&mut self) {
        self.raise_timer_interrupts();
        if self.panel_port.interrupts() {
            self.raise(Interrupt::Panel);
        }
        if self.radio_board_port.interrupts() {
            self.raise(Interrupt::RadioBoard);
        }
    }

    /// When something happens next without the processor's doing.
    pub(super) fn next_event(&self) -> Option<u64> {
        let scheduled = self.events.iter().map(|(at, _event)| *at).min();
        scheduled.into_iter().chain(self.timer.next()).min()
    }

    /// Let the supply come or go. The unit saves its changes when it goes.
    pub(super) fn set_supply(&mut self, present: bool) {
        if let Some(interrupt) = self.pins.set_level(SUPPLY, present) {
            self.raise(interrupt);
        }
    }

    /// Press `[PTT]` on the microphone, or let it go.
    pub(super) fn set_ptt(&mut self, is_down: bool) {
        if let Some(interrupt) = self.pins.set_level(PTT, !is_down) {
            self.raise(interrupt);
        }
    }

    /// Whether the unit has a transmitter on.
    pub(super) const fn is_transmitting(&self) -> bool {
        self.radio_board.is_transmitting()
    }

    /// Take the transmissions that have begun since the last call.
    pub(super) fn take_transmissions(&mut self) -> Vec<Transmission> {
        self.radio_board.take_transmissions()
    }

    /// Bytes for the unit from the operation panel.
    pub(super) fn receive_from_panel(&mut self, bytes: Vec<u8>) {
        self.panel_port.deliver(bytes);
        self.clock.stop_soon();
    }

    /// The next message that the unit has sent to the operation panel.
    pub(super) fn next_message(&mut self) -> Option<Message> {
        self.to_panel.next_message()
    }

    /// How long a byte takes on the line to the operation panel, in timer counts,
    /// with the speed that the unit has set.
    pub(super) fn panel_byte_counts(&self) -> u64 {
        serial::byte_counts(|offset| self.plain_register(base::UART_1 + offset))
    }

    /// Read from a device.
    pub(super) fn read(&mut self, address: u32, size: usize) -> u32 {
        self.clock.use_device();
        let (shift, bits) = lane(address, size);
        let word = address & !3;
        let value = self
            .read_model(word)
            .unwrap_or_else(|| self.plain_register(word));
        value >> shift & bits
    }

    /// Read a register that has a model.
    fn read_model(&mut self, address: u32) -> Option<u32> {
        let now = self.clock.now();
        if let base::DMA..=base::DMA_LAST = address {
            return self.dma.read(address - base::DMA);
        }
        let offset = address & !BLOCK;
        match address & BLOCK {
            base::TIMER_2 => self.timer.read(offset, now),
            base::TIMER_3 => self.long_timer.read(offset, now),
            base::UART_0 => self.radio_board_port.read(offset),
            base::UART_1 => self.panel_port.read(offset),
            base::UART_2 => self.weather_port.read(offset),
            base::PINS => self.pins.read(offset),
            base::SPI_0 | base::SPI_1 if offset == register::SPI_FLAGS => Some(SPI_READY),
            base::POWER_0 | base::POWER_1
                if (register::MODULE_STATE..register::MODULE_STATE + 0x80).contains(&offset) =>
            {
                // A module is at once in the state that was asked for.
                let control = address - register::MODULE_STATE + register::MODULE_CONTROL;
                Some(self.plain_register(control) & MODULE_STATE_BITS)
            }
            _ => None,
        }
    }

    fn plain_register(&self, address: u32) -> u32 {
        self.registers.get(&address).copied().unwrap_or(0)
    }

    /// Write to a device. The result has a bit for each DMA channel that
    /// starts: its bytes are in the memory, which the processor owns.
    pub(super) fn write(&mut self, address: u32, size: usize, value: u32) -> u32 {
        self.clock.use_device();
        let (shift, bits) = lane(address, size);
        let word = address & !3;
        if let base::DMA..=base::DMA_LAST = word {
            let offset = word - base::DMA;
            let before = self.dma.read(offset).unwrap_or(0);
            let value = before & !(bits << shift) | (value & bits) << shift;
            return match self.dma.write(offset, value) {
                Some(Request::Start(channels)) => channels,
                Some(Request::Interrupt) => {
                    self.raise(Interrupt::TransferComplete);
                    0
                }
                None => 0,
            };
        }
        let before = self.plain_register(word);
        let value = before & !(bits << shift) | (value & bits) << shift;
        let _before = self.registers.insert(word, value);
        self.write_model(word, before, value);
        0
    }

    /// Let a register write have its effect.
    fn write_model(&mut self, address: u32, before: u32, value: u32) {
        let offset = address & !BLOCK;
        match address & BLOCK {
            base::TIMER_2 => {
                // A new value counts from now on.
                self.raise_timer_interrupts();
                self.timer.write(offset, value);
                self.clock.stop_soon();
            }
            base::PINS => self.pins.write(offset, value),
            base::UART_0 => {
                if let Some(byte) = serial::sent(offset, value) {
                    self.tell_radio_board(&[byte]);
                }
            }
            base::POWER_0 if offset == register::SIGNAL_PROCESSOR_CONTROL => {
                if value & RELEASED == 0 {
                    self.reset_signal_processor();
                } else if before & RELEASED == 0 {
                    self.schedule(COUNTS_PER_MILLISECOND, Event::SignalProcessorStarted);
                }
            }
            base::SYSTEM if offset == register::CHIP_SIGNAL && value & COMMAND_SIGNAL != 0 => {
                self.schedule(COUNTS_PER_MILLISECOND / 10, Event::CommandTaken);
            }
            _ => {}
        }
    }

    fn tell_radio_board(&mut self, bytes: &[u8]) {
        for byte in bytes {
            match self.radio_board.take(*byte) {
                Ok(None) => {}
                Ok(Some(answer)) => {
                    self.radio_board_port.deliver(answer);
                    self.clock.stop_soon();
                }
                Err(reason) => {
                    let _first = self.failure.get_or_insert(reason);
                    self.clock.stop_soon();
                }
            }
        }
    }

    /// The transfer that a DMA channel is set up for.
    pub(super) fn transfer(&self, channel: usize) -> Option<Transfer> {
        self.dma.transfer(channel)
    }

    /// Hand the bytes of a transfer to the device that it goes to. What the
    /// device sends back at the same time is the result.
    ///
    /// # Errors
    /// Returns the destination when no device there takes transfers.
    pub(super) fn deliver(&mut self, transfer: &Transfer, bytes: &[u8]) -> Result<Received, u32> {
        const CONVERTER: u32 = base::SPI_0 + register::SPI_DATA;
        match transfer.destination() {
            base::UART_1 => {
                self.to_panel.extend(bytes);
                self.spoke = true;
                self.clock.stop_soon();
            }
            base::UART_0 => self.tell_radio_board(bytes),
            CONVERTER => {
                self.schedule(COUNTS_PER_MILLISECOND / 50, Event::Converted);
                let back = self
                    .transfer(SPI_0_RECEIVE)
                    .map(|receive| receive.destinations())
                    .unwrap_or_default();
                let words = converter_answer(back.len(), self.receiving_band());
                return Ok(back
                    .into_iter()
                    .zip(words.into_iter().map(u16::to_le_bytes))
                    .collect());
            }
            other => return Err(other),
        }
        if self.dma.complete(transfer) {
            self.raise(Interrupt::TransferComplete);
        }
        Ok(Received::new())
    }

    /// Both channels of the converter have reached their end.
    pub(super) fn finish_conversion(&mut self) {
        for channel in [SPI_0_RECEIVE, SPI_0_RECEIVE + 1] {
            if let Some(transfer) = self.dma.transfer(channel)
                && self.dma.complete(&transfer)
            {
                self.raise(Interrupt::TransferComplete);
            }
        }
    }

    /// Read a register of the interrupt controller.
    pub(super) fn read_interrupts(&mut self, offset: u32) -> u32 {
        self.clock.use_chip();
        self.interrupts.read(offset)
    }

    /// Write a register of the interrupt controller.
    pub(super) fn write_interrupts(&mut self, offset: u32, value: u32) {
        self.clock.use_chip();
        self.interrupts.write(offset, value);
        if self.interrupted() {
            self.clock.stop_soon();
        }
    }

    /// Read from the flash.
    pub(super) fn read_flash(&mut self, address: usize, size: usize) -> u32 {
        self.clock.use_chip();
        self.flash.read(self.clock.now(), address, size)
    }

    /// Write a half word of a command to the flash.
    pub(super) fn write_flash(&mut self, address: usize, value: u16) {
        self.clock.use_chip();
        self.flash.write(self.clock.now(), address, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), &'static str>;

    /// `OPT` bit: the end of a transfer is reported.
    const REPORTED: u32 = 1 << 20;
    /// `IESR` and `IPR` of the DMA controller.
    const DMA_ENABLE: u32 = base::DMA + 0x2060;
    const DMA_COMPLETED: u32 = base::DMA + 0x2068;
    /// Somewhere in the memory of the program.
    const MEMORY: u32 = 0xC000_1000;

    fn devices() -> Devices {
        Devices::new(Vec::new())
    }

    /// Let an interrupt reach the processor.
    fn enable(devices: &mut Devices, interrupt: Interrupt) {
        let number = interrupt.number().into();
        // Its channel, the interrupt, the processor's input, the controller.
        for (offset, value) in [(0x400 + number, 2), (0x28, number), (0x34, 1), (0x10, 1)] {
            devices.write_interrupts(offset, value);
        }
    }

    /// Set a DMA channel up to move half words: three, one for each event.
    fn set_up(devices: &mut Devices, channel: u32, source: u32, destination: u32, steps: u32) {
        let options = REPORTED | channel << 12;
        let words = [
            options,
            source,
            0x0001_0002,
            destination,
            0,
            0xFFFF,
            steps,
            3,
        ];
        for (address, value) in (base::DMA + 0x4000 + 32 * channel..).step_by(4).zip(words) {
            assert_eq!(devices.write(address, 4, value), 0, "nothing starts");
        }
    }

    #[test]
    fn a_narrow_write_changes_only_its_bytes() {
        // A register without a model, and one of the DMA controller.
        for address in [base::SYSTEM + 0x120, base::DMA + 0x41A4] {
            let mut devices = devices();
            for (address, size, value) in [
                (address, 4, 0x1122_3344),
                (address + 1, 1, 0xAA),
                (address + 2, 2, 0xBBCC),
            ] {
                assert_eq!(devices.write(address, size, value), 0, "nothing starts");
            }
            assert_eq!(devices.read(address, 4), 0xBBCC_AA44, "the word");
            assert_eq!(devices.read(address + 3, 1), 0xBB, "the last byte");
            assert_eq!(devices.read(address, 2), 0xAA44, "the first half");
        }
    }

    #[test]
    fn a_module_takes_the_state_that_is_asked_for() {
        let mut devices = devices();
        for controller in [base::POWER_0, base::POWER_1] {
            let module = controller + 4 * 13;
            let _starts = devices.write(module + register::MODULE_CONTROL, 4, 0x103);
            assert_eq!(devices.read(module + register::MODULE_STATE, 4), 3, "on");
        }
        assert_eq!(devices.next_event(), None, "no more comes of it");
    }

    #[test]
    fn the_signal_processor_starts_once_after_its_release() -> TestResult {
        let mut devices = devices();
        let control = base::POWER_0 + register::SIGNAL_PROCESSOR_CONTROL;
        let _starts = devices.write(control, 4, 0x003);
        assert_eq!(devices.next_event(), None, "it is held in reset");
        let _starts = devices.write(control, 4, 0x103);
        let due = devices.next_event().ok_or("no start")?;
        let now = devices.clock.now();
        assert_eq!(due, now + COUNTS_PER_MILLISECOND, "a millisecond later");
        assert_eq!(devices.take_due_event(), None, "not yet");
        devices.clock.skip_to(due);
        let started = Some(Event::SignalProcessorStarted);
        assert_eq!(devices.take_due_event(), started, "now");
        let _starts = devices.write(control, 4, 0x103);
        assert_eq!(devices.next_event(), None, "it runs already");
        Ok(())
    }

    #[test]
    fn a_reset_ends_what_the_signal_processor_does() -> TestResult {
        let mut devices = devices();
        let control = base::POWER_0 + register::SIGNAL_PROCESSOR_CONTROL;
        let _starts = devices.write(control, 4, 0x103);
        let _starts = devices.write(control, 4, 0x003);
        assert_eq!(devices.next_event(), None, "it does not start");
        let _starts = devices.write(control, 4, 0x103);
        assert!(devices.next_event().is_some(), "it starts again");
        devices.signal_processor(SignalProcessor::start);
        devices.send_packet(vec![0; 11]);
        devices.schedule(1, Event::Converted);
        let _starts = devices.write(control, 4, 0x003);
        let left = next(&mut devices).ok_or("the converter has not finished")?;
        assert_eq!(left.1, Event::Converted, "another device goes on");
        assert_eq!(devices.next_event(), None, "nothing else does");
        let report = devices.signal_processor(SignalProcessor::next_report);
        assert_eq!(report, None, "nothing to report");
        Ok(())
    }

    #[test]
    fn a_command_is_taken_after_its_signal() -> TestResult {
        let mut devices = devices();
        let _starts = devices.write(base::SYSTEM + register::CHIP_SIGNAL, 4, 1 << 2);
        assert_eq!(devices.next_event(), None, "a signal for something else");
        let _starts = devices.write(base::SYSTEM + register::CHIP_SIGNAL, 4, 1 << 3);
        let due = devices.next_event().ok_or("no event")?;
        devices.clock.skip_to(due);
        assert_eq!(devices.take_due_event(), Some(Event::CommandTaken), "taken");
        Ok(())
    }

    /// Let time pass until the next event, which it gives with that time.
    fn next(devices: &mut Devices) -> Option<(u64, Event)> {
        let before = devices.clock.now();
        devices.clock.skip_to(devices.next_event()?);
        let event = devices.take_due_event()?;
        Some((devices.clock.now() - before, event))
    }

    #[test]
    fn one_report_after_the_other() {
        let mut devices = devices();
        let _none = devices.signal_processor(SignalProcessor::next_report);
        assert_eq!(devices.next_event(), None, "nothing to report");
        for _start in 0..2 {
            devices.signal_processor(SignalProcessor::start);
        }
        assert_eq!(next(&mut devices), Some((0, Event::ReportDue)), "at once");
        assert_eq!(devices.next_event(), None, "one for both");
        devices.report_after(100);
        devices.report_after(50);
        let report = Some((100, Event::ReportDue));
        assert_eq!(next(&mut devices), report, "the first one counts");
        assert_eq!(devices.next_event(), None, "no other");
        let first = devices.signal_processor(SignalProcessor::next_report);
        assert!(first.is_some(), "a report");
        assert_eq!(next(&mut devices), Some((0, Event::ReportDue)), "the next");
        let second = devices.signal_processor(SignalProcessor::next_report);
        assert!(second.is_some(), "another report");
        assert_eq!(devices.next_event(), None, "that was all");
    }

    #[test]
    fn packets_go_out_when_the_channel_is_free() {
        // Eleven bytes with flags and checksum are 120 bits at 1,200 bit/s.
        const PACKET_COUNTS: u64 = 100 * COUNTS_PER_MILLISECOND;
        let mut devices = devices();
        for _packet in 0..2 {
            devices.send_packet(vec![0; 11]);
        }
        let taken = Some((0, Event::ReportDue));
        assert_eq!(next(&mut devices), taken, "both are taken");
        let free = Some((CHANNEL_COUNTS, Event::ChannelFree));
        assert_eq!(next(&mut devices), free, "once for both");
        devices.begin_transmission();
        assert_eq!(next(&mut devices), taken, "the transmission begins");
        let ring = SignalProcessor::default().room();
        for (packet, waiting) in [("first", 22), ("second", 11)] {
            let room = devices.signal_processor.room();
            assert_eq!(room, ring - waiting, "until the {packet} is out");
            let sent = Some((PACKET_COUNTS, Event::PacketSent));
            assert_eq!(next(&mut devices), sent, "the {packet}");
            // Take away the reports that nobody has asked for.
            while devices.signal_processor.next_report().is_some() {}
            devices.finish_packet();
        }
        assert_eq!(devices.signal_processor.room(), ring, "a whole ring again");
        assert_eq!(next(&mut devices), taken, "the transmission ends");
        assert_eq!(devices.next_event(), None, "nothing is left");
    }

    #[test]
    fn a_call_goes_on_until_its_end() {
        let part = Some((FRAME_COUNTS, Event::CallPart));
        let report = Some((0, Event::ReportDue));
        let header_counts = 7 * FRAME_COUNTS;
        let mut devices = devices();
        // The second call takes the place of the first.
        for _call in 0..2 {
            devices.begin_call(DstarHeader::decode(&[0; 41]), None, header_counts);
        }
        for (expected, counts) in [
            ("the header", header_counts),
            ("a frame", FRAME_COUNTS),
            ("another frame", FRAME_COUNTS),
        ] {
            let due = Some((counts, Event::CallPart));
            assert_eq!(next(&mut devices), due, "{expected} takes its time");
            assert!(devices.continue_call().is_some(), "{expected}");
            assert_eq!(next(&mut devices), report, "{expected}");
            assert!(devices.signal_processor.next_report().is_some(), "taken");
        }
        devices.signal_processor(SignalProcessor::end_call);
        assert_eq!(next(&mut devices), part, "the end takes as long");
        assert_eq!(devices.continue_call(), None, "the end has no bytes");
        assert_eq!(next(&mut devices), report, "the end");
        assert!(devices.signal_processor.next_report().is_some(), "taken");
        assert_eq!(devices.next_event(), None, "nothing is left");
    }

    #[test]
    fn a_band_hears_one_call_after_the_other() {
        let report = Some((0, Event::ReportDue));
        let call = DataCall {
            header: DstarHeader::decode(&[0; 41]),
            data: b"nine byte".to_vec(),
        };
        let mut devices = devices();
        devices.receive_call(Band::A, &call);
        assert_eq!(devices.next_event(), None, "nothing is received yet");
        devices.signal_processor(SignalProcessor::start);
        assert_eq!(next(&mut devices), report, "the start");
        assert!(devices.signal_processor.next_report().is_some(), "taken");
        for _call in 0..2 {
            devices.receive_call(Band::A, &call);
        }
        for expected in ["the first call", "the second call"] {
            for (part, has_bytes) in [false, true, true, false].into_iter().enumerate() {
                let (counts, event) = next(&mut devices).unwrap_or((0, Event::Played));
                assert_eq!(event, Event::HeardPart, "part {part} of {expected}");
                assert!(counts >= FRAME_COUNTS, "it takes its time");
                assert_eq!(devices.hear().is_some(), has_bytes, "{expected}");
                assert_eq!(next(&mut devices), report, "{expected}");
                assert!(devices.signal_processor.next_report().is_some(), "taken");
            }
        }
        assert_eq!(devices.next_event(), None, "nothing is left");
    }

    #[test]
    fn a_band_hears_nothing_while_it_transmits() {
        let call = DataCall {
            header: DstarHeader::decode(&[0; 41]),
            data: Vec::new(),
        };
        for (lines, listens) in [
            (&b"E1465200000\rD88\r"[..], false),
            (b"E4400000001\rD88\r", true),
            (b"E1465200000\rD88\rD00\r", true),
        ] {
            let mut devices = devices();
            devices.signal_processor(SignalProcessor::start);
            assert!(devices.signal_processor.next_report().is_some(), "taken");
            devices.receive_call(Band::A, &call);
            assert_eq!(devices.receiving_band(), Some(Band::A), "it is called");
            devices.tell_radio_board(lines);
            let lines = lines.escape_ascii();
            let band = listens.then_some(Band::A);
            assert_eq!(devices.receiving_band(), band, "{lines}");
            assert_eq!(devices.hear(), None, "the beginning has no bytes");
            let is_told = devices.signal_processor.has_reports();
            assert_eq!(is_told, listens, "{lines}: the beginning of the call");
        }
    }

    #[test]
    fn a_part_of_a_call_is_played_for_as_long_as_a_frame() {
        let mut devices = devices();
        // The second part takes the place of the first.
        for part in [Playback::End, Playback::Header([0; 41])] {
            devices.play(Band::A, part);
        }
        let played = Some((FRAME_COUNTS, Event::Played));
        assert_eq!(next(&mut devices), played, "20 ms later");
        let received = devices.signal_processor(SignalProcessor::finish_playback);
        assert!(received.is_some(), "the header");
        let report = Some((0, Event::ReportDue));
        assert_eq!(next(&mut devices), report, "it is told");
        assert!(devices.signal_processor.next_report().is_some(), "taken");
        assert_eq!(devices.next_event(), None, "nothing is left");
    }

    #[test]
    fn a_conversion_brings_words_back_and_ends_both_channels() -> TestResult {
        let mut devices = devices();
        set_up(&mut devices, 14, base::SPI_0 + 0x40, MEMORY, 0x0002_0000);
        let data = base::SPI_0 + register::SPI_DATA;
        set_up(&mut devices, 15, MEMORY + 0x100, data, 0x0000_0002);
        let transfer = devices.transfer(15).ok_or("no channel 15")?;
        let words = [MEMORY, MEMORY + 2, MEMORY + 4].map(|address| (address, [0; 2]));
        let received = devices.deliver(&transfer, &[0; 6]);
        assert_eq!(received.as_deref(), Ok(&words[..]), "as many as were sent");
        assert_eq!(devices.read(DMA_COMPLETED, 4), 0, "it takes its time");
        let due = devices.next_event().ok_or("no end")?;
        devices.clock.skip_to(due);
        assert_eq!(devices.take_due_event(), Some(Event::Converted), "the end");
        devices.finish_conversion();
        assert_eq!(devices.read(DMA_COMPLETED, 4), 0b11 << 14, "both channels");
        Ok(())
    }

    #[test]
    fn a_transfer_to_the_panel_is_a_message() -> TestResult {
        let message = Message::new(0x09, 0x89, 0x0070_0401, b"\x01\0\0\0a");
        let mut devices = devices();
        enable(&mut devices, Interrupt::TransferComplete);
        set_up(&mut devices, 13, MEMORY, base::UART_1, 0x0000_0002);
        let _starts = devices.write(DMA_ENABLE, 4, 1 << 13);
        let transfer = devices.transfer(13).ok_or("no channel 13")?;
        assert!(!devices.interrupted(), "it has not begun");
        let received = devices.deliver(&transfer, &message.to_bytes(1));
        assert_eq!(received.as_deref(), Ok(&[][..]), "nothing comes back");
        assert!(devices.spoke, "the panel should look");
        assert_eq!(devices.next_message(), Some(message), "the message");
        assert!(devices.interrupted(), "the transfer has ended");
        Ok(())
    }

    #[test]
    fn the_line_to_the_panel_has_the_speed_of_its_own_port() {
        let mut devices = devices();
        assert_eq!(devices.panel_byte_counts(), 0, "not set up");
        for (port, low) in [(base::UART_2, 7), (base::UART_1, 10)] {
            // `LCR` for eight bits, and `DLL`.
            for (register, value) in [(0x0C, 0x03), (0x20, low)] {
                let _starts = devices.write(port + register, 1, value);
            }
        }
        // Ten bits, each sampled 16 times.
        assert_eq!(devices.panel_byte_counts(), 1_600, "divided by 10");
    }

    #[test]
    fn the_radio_frequency_board_answers_a_whole_line() -> TestResult {
        let mut devices = devices();
        enable(&mut devices, Interrupt::RadioBoard);
        let _starts = devices.write(base::UART_0, 1, b'@'.into());
        devices.raise_due_interrupts();
        assert!(!devices.interrupted(), "the line goes on");
        set_up(&mut devices, 9, MEMORY, base::UART_0, 0x0000_0002);
        let transfer = devices.transfer(9).ok_or("no channel 9")?;
        let received = devices.deliver(&transfer, b"\r");
        assert_eq!(
            received.as_deref(),
            Ok(&[][..]),
            "nothing comes back at once"
        );
        devices.raise_due_interrupts();
        assert!(devices.interrupted(), "the answer");
        let first = devices.read(base::UART_0, 1);
        assert_eq!(first, u32::from(b'@'), "the first byte of it");
        Ok(())
    }

    #[test]
    fn other_devices_take_no_transfers() -> TestResult {
        let mut devices = devices();
        set_up(&mut devices, 1, MEMORY, base::UART_2, 0x0000_0002);
        let transfer = devices.transfer(1).ok_or("no channel 1")?;
        let refused = devices.deliver(&transfer, &[0; 6]);
        assert_eq!(refused, Err(base::UART_2), "it says where to");
        Ok(())
    }

    #[test]
    fn the_timer_interrupts_at_its_compare_value() {
        const DUE: u64 = 500;
        let mut devices = devices();
        enable(&mut devices, Interrupt::Compare(0));
        let _starts = devices.write(base::TIMER_2 + 0x18, 4, 999_999);
        let _starts = devices.write(base::TIMER_2 + 0x60, 4, 500);
        assert_eq!(devices.next_event(), Some(DUE), "from power-up");
        devices.raise_due_interrupts();
        assert!(!devices.interrupted(), "not yet");
        devices.clock.skip_to(DUE);
        devices.raise_due_interrupts();
        assert!(devices.interrupted(), "now");
    }

    #[test]
    fn the_unit_notices_that_its_supply_goes() {
        let mut devices = devices();
        enable(&mut devices, Interrupt::Pins(1));
        // A falling edge at pin 11 of bank 1 interrupts.
        let _starts = devices.write(base::PINS + 0x2C, 4, 1 << 27);
        devices.set_supply(true);
        assert!(!devices.interrupted(), "it was there");
        devices.set_supply(false);
        assert!(devices.interrupted(), "it goes");
    }

    #[test]
    fn the_unit_notices_ptt() {
        let mut devices = devices();
        enable(&mut devices, Interrupt::Pins(0));
        // A falling edge at pin 7 of bank 0 interrupts.
        let _starts = devices.write(base::PINS + 0x2C, 4, 1 << 7);
        devices.set_ptt(false);
        assert!(!devices.interrupted(), "it was not held");
        devices.set_ptt(true);
        assert!(devices.interrupted(), "it is held");
    }
}
