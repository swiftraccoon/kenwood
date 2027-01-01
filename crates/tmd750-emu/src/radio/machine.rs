//! The main unit from power-up on: its processor, the memory, the devices, and
//! the loop that lets time pass.
//!
//! Time goes by the program: one count for each block of instructions without a
//! branch, and more for each access to a device. While the program only waits,
//! the clock jumps to the next event.

use dstar_gateway_core::{DstarHeader, ENCODED_LEN as HEADER_BYTES, VoiceFrame};
use kenwood_tmd750::types::Band;
use unicorn_engine::unicorn_const::{Arch, Mode, Permission, uc_error};
use unicorn_engine::{ArmCpuModel, RegisterARM, Unicorn};

use super::clock::{State, Step};
use super::devices::{DEVICES, DEVICES_BYTES, Devices, Event};
use super::flash::FLASH_BYTES;
use super::interrupts::Interrupt;
use super::signal_processor::{
    CALL_TO_SEND, COMMAND_WORD, Command, DATA_TO_SEND, DataBlock, DataCall, HAS_DATA_TO_SEND,
    HEADER_TO_PLAY, INCOMING, OUTGOING, Order, Playback, REPORT_COUNTS, REPORT_WORD, RING_BYTES,
    ROOM, SentCall, SignalProcessor, TRANSMIT_MODE, VOICE_TO_PLAY, sent_header_counts,
};
use super::stand_ins::Transmission;
use crate::error::{EmuError, Result};
use crate::link::Message;

/// The processor, which owns the memory and carries the devices along.
type Processor<'a> = Unicorn<'a, Devices>;

/// Where the program runs.
const PROGRAM_MEMORY: u32 = 0xC000_0000;
/// The processor's own memory. The program puts the vectors there.
const VECTORS: u32 = 0xFFFF_0000;
/// Memories with their sizes. The last two blocks are registers of the memory
/// controllers, which need no model.
const MEMORIES: [(u32, usize); 8] = [
    (PROGRAM_MEMORY, 0x0400_0000),
    (VECTORS, 0x2000),
    // Shared with the signal processor.
    (0x8000_0000, 0x2_0000),
    // The signal processor's own.
    (0x1180_0000, 0x4_0000),
    (0x11E0_0000, 0x8000),
    (0x11F0_0000, 0x8000),
    (0x6800_0000, 0x1000),
    (0xB000_0000, 0x1000),
];
/// The interrupt controller.
const INTERRUPTS: u32 = 0xFFFE_E000;
const INTERRUPTS_BYTES: usize = 0x2000;
/// The flash.
const FLASH: u32 = 0x6000_0000;
/// A chip that the program writes to and never reads.
const WRITE_ONLY: u32 = 0x6400_0000;
const WRITE_ONLY_BYTES: usize = 0x0200_0000;

/// Status register bits: IRQ is off.
const IRQ_OFF: u64 = 0x80;
/// Status register bit: the program runs 16-bit instructions.
const THUMB: u64 = 0x20;
/// Status register bits with the mode, and the bit for 16-bit instructions.
const MODE_BITS: u64 = 0x3F;

/// Why the processor leaves its program.
#[derive(Debug, Clone, Copy)]
enum Exception {
    /// The program calls its own system.
    SystemCall,
    /// The interrupt controller calls.
    Interrupt,
}

impl Exception {
    /// Processor mode and vector.
    const fn mode_and_vector(self) -> (u64, u64) {
        match self {
            Self::SystemCall => (0x13, 0x08),
            Self::Interrupt => (0x12, 0x18),
        }
    }
}

/// Exception number that the engine gives for a system call.
const SYSTEM_CALL: u32 = 2;

/// Registers that tell one state of a waiting program from another.
const STATE: [RegisterARM; 17] = [
    RegisterARM::R0,
    RegisterARM::R1,
    RegisterARM::R2,
    RegisterARM::R3,
    RegisterARM::R4,
    RegisterARM::R5,
    RegisterARM::R6,
    RegisterARM::R7,
    RegisterARM::R8,
    RegisterARM::R9,
    RegisterARM::R10,
    RegisterARM::R11,
    RegisterARM::R12,
    RegisterARM::SP,
    RegisterARM::LR,
    RegisterARM::PC,
    RegisterARM::CPSR,
];

/// Counts that the program runs after an interrupt before the loop looks
/// whether it only waits. As long as it does something, the stretches double.
const FIRST_STRETCH: u64 = 64;
/// Longest stretch between two such looks.
const LONGEST_STRETCH: u64 = 2_048;
/// Counts that the program runs between two looks at a waiting interrupt.
const INTERRUPT_STRETCH: u64 = 20;

/// The main unit since its last power-up.
#[derive(Debug)]
pub(super) struct Machine {
    processor: Processor<'static>,
    /// Sequence number of the last message to the unit.
    sequence: u16,
}

/// Leave the program for an exception's vector. The program goes on at `link`
/// afterwards, as the vector's code counts it.
fn enter(
    processor: &mut Processor<'_>,
    exception: Exception,
    link: u64,
) -> std::result::Result<(), uc_error> {
    let (mode, vector) = exception.mode_and_vector();
    let status = processor.reg_read(RegisterARM::CPSR)?;
    processor.reg_write(RegisterARM::CPSR, status & !MODE_BITS | mode | IRQ_OFF)?;
    processor.reg_write(RegisterARM::SPSR, status)?;
    processor.reg_write(RegisterARM::LR, link)?;
    processor.reg_write(RegisterARM::PC, u64::from(VECTORS) + vector)
}

/// Run a DMA channel to its end.
fn run_channel(processor: &mut Processor<'_>, channel: usize) -> std::result::Result<(), String> {
    let Some(transfer) = processor.get_data().transfer(channel) else {
        return Err(format!("there is no DMA channel {channel}"));
    };
    let mut bytes = Vec::new();
    for source in transfer.sources() {
        let array = processor
            .mem_read_as_vec(source.into(), transfer.array_bytes().into())
            .map_err(|error| format!("DMA channel {channel} at {source:#010x}: {error:?}"))?;
        bytes.extend(array);
    }
    let received = processor
        .get_data_mut()
        .deliver(&transfer, &bytes)
        .map_err(|address| format!("no device takes DMA transfers at {address:#010x}"))?;
    for (address, word) in received {
        processor
            .mem_write(address.into(), &word)
            .map_err(|error| format!("DMA to {address:#010x}: {error:?}"))?;
    }
    Ok(())
}

/// Stop the program with a reason.
fn fail(processor: &mut Processor<'_>, reason: &str) {
    let place = STATE
        .iter()
        .rev()
        .take(3)
        .filter_map(|register| processor.reg_read(*register).ok())
        .map(|value| format!("{value:08x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let _first = processor
        .get_data_mut()
        .failure
        .get_or_insert_with(|| format!("{reason} (status, place, caller: {place})"));
    let _stopped = processor.emu_stop();
}

/// The part of `value` that an engine address or value has on the unit's
/// 32-bit bus.
const fn low(value: u64) -> u32 {
    let [b0, b1, b2, b3, ..] = value.to_le_bytes();
    u32::from_le_bytes([b0, b1, b2, b3])
}

fn map_devices(processor: &mut Processor<'static>) -> Result<()> {
    processor.mmio_map(
        DEVICES.into(),
        DEVICES_BYTES,
        Some(|processor: &mut Processor<'_>, offset, size| {
            let address = DEVICES + low(offset);
            u64::from(processor.get_data_mut().read(address, size))
        }),
        Some(|processor: &mut Processor<'_>, offset, size, value| {
            let address = DEVICES + low(offset);
            let started = processor.get_data_mut().write(address, size, low(value));
            for channel in (0..32).filter(|channel| started >> channel & 1 == 1) {
                if let Err(reason) = run_channel(processor, channel) {
                    fail(processor, &reason);
                }
            }
        }),
    )?;
    processor.mmio_map(
        INTERRUPTS.into(),
        INTERRUPTS_BYTES,
        Some(|processor: &mut Processor<'_>, offset, _size| {
            u64::from(processor.get_data_mut().read_interrupts(low(offset)))
        }),
        Some(|processor: &mut Processor<'_>, offset, _size, value| {
            processor
                .get_data_mut()
                .write_interrupts(low(offset), low(value));
        }),
    )?;
    processor.mmio_map(
        FLASH.into(),
        FLASH_BYTES,
        Some(|processor: &mut Processor<'_>, offset, size| {
            let address = usize::try_from(offset).unwrap_or(usize::MAX);
            u64::from(processor.get_data_mut().read_flash(address, size))
        }),
        Some(|processor: &mut Processor<'_>, offset, _size, value: u64| {
            let address = usize::try_from(offset).unwrap_or(usize::MAX);
            let [b0, b1, ..] = value.to_le_bytes();
            processor
                .get_data_mut()
                .write_flash(address, u16::from_le_bytes([b0, b1]));
        }),
    )?;
    processor.mmio_map_wo(
        WRITE_ONLY.into(),
        WRITE_ONLY_BYTES,
        |_processor: &mut Processor<'_>, _offset, _size, _value| {},
    )?;
    Ok(())
}

/// Count the time, and stop the program where the loop wants it back.
fn start_block(processor: &mut Processor<'_>, address: u64) {
    let stops = match processor.get_data_mut().clock.start_block(address) {
        Step::Run => false,
        Step::Stop => true,
        Step::Returned => {
            state(processor).is_ok_and(|state| processor.get_data().clock.is_watched(&state))
        }
    };
    if stops {
        let _stopped = processor.emu_stop();
    }
}

/// Every register, with the place and the status.
fn state(processor: &Processor<'_>) -> std::result::Result<State, uc_error> {
    let mut state = State::default();
    for (value, register) in state.iter_mut().zip(STATE) {
        *value = processor.reg_read(register)?;
    }
    Ok(state)
}

impl Machine {
    /// Power up with this program in memory and these contents of the flash.
    pub(super) fn power_up(program: &[u8], flash: Vec<u8>) -> Result<Self> {
        let mut processor = Unicorn::new_with_data(Arch::ARM, Mode::ARM, Devices::new(flash))?;
        processor.ctl_set_cpu_model(ArmCpuModel::UC_CPU_ARM_926.into())?;
        for (address, size) in MEMORIES {
            processor.mem_map(address.into(), size, Permission::ALL)?;
        }
        map_devices(&mut processor)?;
        processor.mem_write(PROGRAM_MEMORY.into(), program)?;
        let _exceptions = processor.add_intr_hook(|processor, number| {
            let entered = if number == SYSTEM_CALL {
                processor
                    .reg_read(RegisterARM::PC)
                    .and_then(|next| enter(processor, Exception::SystemCall, next))
                    .map_err(|error| format!("system call: {error:?}"))
            } else {
                Err(format!("exception {number}"))
            };
            if let Err(reason) = entered {
                fail(processor, &reason);
            }
        })?;
        let _blocks = processor.add_block_hook(1, 0, |processor, address, _size| {
            start_block(processor, address);
        })?;
        processor.reg_write(RegisterARM::PC, PROGRAM_MEMORY.into())?;
        Ok(Self {
            processor,
            sequence: 0,
        })
    }

    fn devices(&self) -> &Devices {
        self.processor.get_data()
    }

    fn devices_mut(&mut self) -> &mut Devices {
        self.processor.get_data_mut()
    }

    /// Time since power-up, in timer counts.
    pub(super) fn now(&self) -> u64 {
        self.devices().clock.now()
    }

    /// Take the contents of the flash from a unit that is no longer used.
    pub(super) fn take_flash(&mut self) -> Vec<u8> {
        self.devices_mut().take_flash()
    }

    /// Let the supply come or go. The unit saves its changes when it goes.
    pub(super) fn set_supply(&mut self, present: bool) {
        self.devices_mut().set_supply(present);
    }

    /// Press `[PTT]` on the microphone, or let it go.
    pub(super) fn set_ptt(&mut self, is_down: bool) {
        self.devices_mut().set_ptt(is_down);
    }

    /// Whether the unit has its transmitter on.
    pub(super) fn is_transmitting(&self) -> bool {
        self.devices().is_transmitting()
    }

    /// Take the transmissions that have begun since the last call.
    pub(super) fn take_transmissions(&mut self) -> Vec<Transmission> {
        self.devices_mut().take_transmissions()
    }

    /// Let the flash take this long to erase a sector.
    pub(super) fn set_erase_counts(&mut self, counts: u64) {
        self.devices_mut().set_erase_counts(counts);
    }

    /// How many sectors of the flash the unit has erased.
    pub(super) fn erased_sectors(&self) -> u32 {
        self.devices().erased_sectors()
    }

    /// How long a byte takes on the line to the operation panel, in timer counts.
    pub(super) fn panel_byte_counts(&self) -> u64 {
        self.devices().panel_byte_counts()
    }

    /// Send a message to the unit.
    pub(super) fn send(&mut self, message: &Message) {
        self.send_with_loss(message, None);
    }

    /// Send a message to the unit, of which the byte at `lost` gets lost on the
    /// line.
    pub(super) fn send_with_loss(&mut self, message: &Message, lost: Option<usize>) {
        self.sequence = self.sequence.wrapping_add(1);
        let mut bytes = message.to_bytes(self.sequence);
        if let Some(at) = lost.filter(|at| *at < bytes.len()) {
            let _lost = bytes.remove(at);
        }
        self.devices_mut().receive_from_panel(bytes);
    }

    /// The next message that the unit has sent.
    pub(super) fn next_message(&mut self) -> Option<Message> {
        self.devices_mut().next_message()
    }

    /// Let time pass until `until`, or until the unit has sent something.
    ///
    /// # Errors
    /// Returns [`EmuError::RadioStopped`] when the program cannot go on.
    pub(super) fn run(&mut self, until: u64) -> Result<()> {
        let mut stretch = FIRST_STRETCH;
        self.devices_mut().spoke = false;
        while self.now() < until && !self.devices().spoke {
            self.let_events_happen()?;
            let now = self.now();
            if self.devices().interrupted() {
                stretch = FIRST_STRETCH;
                self.interrupt()?;
                self.run_program(now + INTERRUPT_STRETCH)?;
                continue;
            }
            let next = self.next_event(until);
            self.run_program(next.min(now + stretch))?;
            if self.now() < next && !self.devices().interrupted() {
                self.skip_waiting(stretch, until)?;
                stretch = LONGEST_STRETCH.min(2 * stretch);
            }
        }
        Ok(())
    }

    /// When something happens next, but not later than `until`.
    fn next_event(&self, until: u64) -> u64 {
        self.devices()
            .next_event()
            .map_or(until, |next| next.min(until))
    }

    fn let_events_happen(&mut self) -> Result<()> {
        while let Some(event) = self.devices_mut().take_due_event() {
            match event {
                Event::SignalProcessorStarted => {
                    self.tell_room()?;
                    self.devices_mut().signal_processor(SignalProcessor::start);
                }
                Event::CommandTaken => self.take_command()?,
                Event::ReportDue => self.report()?,
                Event::ChannelFree => self.devices_mut().begin_transmission(),
                Event::PacketSent => {
                    self.devices_mut().finish_packet();
                    self.tell_room()?;
                }
                Event::CallPart => {
                    let part = self.devices_mut().continue_call();
                    self.hand_over(part)?;
                }
                Event::HeardPart => {
                    let part = self.devices_mut().hear();
                    self.hand_over(part)?;
                }
                Event::Played => {
                    let part = self
                        .devices_mut()
                        .signal_processor(SignalProcessor::finish_playback);
                    self.hand_over(part)?;
                }
                Event::Converted => self.devices_mut().finish_conversion(),
            }
        }
        self.devices_mut().raise_due_interrupts();
        Ok(())
    }

    /// Write what the signal processor hands over with a report into the shared
    /// memory: an address, and the bytes for it.
    fn hand_over(&mut self, part: Option<(u32, Vec<u8>)>) -> Result<()> {
        if let Some((address, bytes)) = part {
            self.processor.mem_write(address.into(), &bytes)?;
        }
        Ok(())
    }

    /// Let the signal processor take the command that the unit gave it.
    fn take_command(&mut self) -> Result<()> {
        let mut command = Command::default();
        self.processor.mem_read(COMMAND_WORD.into(), &mut command)?;
        let [b0, b1, b2, b3, ..] = command;
        let taken = SignalProcessor::taken(u32::from_le_bytes([b0, b1, b2, b3]));
        self.processor
            .mem_write(COMMAND_WORD.into(), &taken.to_le_bytes())?;
        self.devices_mut().raise(Interrupt::CommandTaken);
        match Order::of(command) {
            Some(Order::SendPacket(place)) => {
                let mut packet = Vec::new();
                for (offset, length) in place.pieces() {
                    let address = OUTGOING + u32::from(offset);
                    let piece = self
                        .processor
                        .mem_read_as_vec(address.into(), length.into())?;
                    packet.extend(piece);
                }
                self.devices_mut().send_packet(packet);
                self.tell_room()?;
            }
            Some(Order::Transmit) => {
                let mut mode = [0];
                self.processor.mem_read(TRANSMIT_MODE.into(), &mut mode)?;
                let [mode] = mode;
                if let Some(counts) = sent_header_counts(mode) {
                    self.begin_call(counts)?;
                } else {
                    self.devices_mut()
                        .signal_processor(SignalProcessor::drop_call);
                }
            }
            Some(Order::SendData) => {
                let data = self.data_to_send()?;
                self.devices_mut()
                    .signal_processor(|processor| processor.send_data(&data));
            }
            Some(Order::EndCall) => self
                .devices_mut()
                .signal_processor(SignalProcessor::end_call),
            Some(Order::PlayHeader(band)) => {
                let mut header = [0; HEADER_BYTES];
                self.processor
                    .mem_read(HEADER_TO_PLAY.into(), &mut header)?;
                self.devices_mut().play(band, Playback::Header(header));
            }
            Some(Order::PlayVoice(band)) => {
                let mut frame = [0; 12];
                self.processor.mem_read(VOICE_TO_PLAY.into(), &mut frame)?;
                let frame = VoiceFrame::from_bytes(frame);
                self.devices_mut().play(band, Playback::Voice(frame));
            }
            Some(Order::PlayEnd(band)) => self.devices_mut().play(band, Playback::End),
            None => {}
        }
        Ok(())
    }

    /// Let the signal processor say how much room it has for packets to send.
    fn tell_room(&mut self) -> Result<()> {
        let room = self
            .devices_mut()
            .signal_processor(|processor| processor.room());
        self.processor.mem_write(ROOM.into(), &room.to_le_bytes())?;
        Ok(())
    }

    /// Let the signal processor begin the D-STAR call that the unit gives it. The
    /// header is out after this many counts.
    fn begin_call(&mut self, header_counts: u64) -> Result<()> {
        let mut header = [0; HEADER_BYTES];
        self.processor.mem_read(CALL_TO_SEND.into(), &mut header)?;
        let mut has_data = [0];
        self.processor
            .mem_read(HAS_DATA_TO_SEND.into(), &mut has_data)?;
        let data = if has_data == [1] {
            Some(self.data_to_send()?)
        } else {
            None
        };
        let header = DstarHeader::decode(&header);
        self.devices_mut()
            .begin_call(header, data.as_ref(), header_counts);
        Ok(())
    }

    /// The data that the unit gives the signal processor for a D-STAR call.
    fn data_to_send(&self) -> Result<DataBlock> {
        let mut block = [0; size_of::<DataBlock>()];
        self.processor.mem_read(DATA_TO_SEND.into(), &mut block)?;
        Ok(block)
    }

    /// Give the unit the next report of the signal processor, unless it has not
    /// taken the one before.
    fn report(&mut self) -> Result<()> {
        let mut word = [0; 4];
        self.processor.mem_read(REPORT_WORD.into(), &mut word)?;
        if SignalProcessor::is_unread(u32::from_le_bytes(word)) {
            self.devices_mut().report_after(REPORT_COUNTS);
        } else if let Some(report) = self
            .devices_mut()
            .signal_processor(SignalProcessor::next_report)
        {
            self.processor.mem_write(REPORT_WORD.into(), &report)?;
            self.devices_mut().raise(Interrupt::SignalProcessor);
        }
        Ok(())
    }

    /// Let the signal processor receive a packet. Before it has started, the
    /// packet is lost.
    ///
    /// # Errors
    /// Returns [`EmuError::PacketTooLong`] when it does not fit in the ring.
    pub(super) fn receive_packet(&mut self, packet: &[u8]) -> Result<()> {
        let too_long = || EmuError::PacketTooLong {
            length: packet.len(),
        };
        let length = u16::try_from(packet.len())
            .ok()
            .filter(|length| *length <= RING_BYTES)
            .ok_or_else(too_long)?;
        let place = self
            .devices_mut()
            .signal_processor(|processor| processor.receive(length));
        let Some(place) = place else {
            return Ok(());
        };
        let mut rest = packet;
        for (offset, length) in place.pieces() {
            let (piece, later) = rest.split_at_checked(length.into()).unwrap_or_default();
            let address = INCOMING + u32::from(offset);
            self.processor.mem_write(address.into(), piece)?;
            rest = later;
        }
        Ok(())
    }

    /// Take the packets that the signal processor has sent since the last call.
    pub(super) fn take_sent_packets(&mut self) -> Vec<Vec<u8>> {
        self.devices_mut()
            .signal_processor(SignalProcessor::take_sent)
    }

    /// Let a band receive a D-STAR call with data. Before the signal processor has
    /// started, the call is lost.
    pub(super) fn receive_data_call(&mut self, band: Band, call: &DataCall) {
        self.devices_mut().receive_call(band, call);
    }

    /// Take the D-STAR calls that the signal processor has sent since the last
    /// time.
    pub(super) fn take_sent_calls(&mut self) -> Vec<SentCall> {
        self.devices_mut()
            .signal_processor(SignalProcessor::take_sent_calls)
    }

    /// Interrupt the program, unless it has interrupts switched off.
    fn interrupt(&mut self) -> Result<()> {
        if self.processor.reg_read(RegisterARM::CPSR)? & IRQ_OFF == 0 {
            // The interrupt's code returns to four bytes before its link.
            let link = self.processor.reg_read(RegisterARM::PC)? + 4;
            enter(&mut self.processor, Exception::Interrupt, link)?;
        }
        Ok(())
    }

    /// Jump to the next event if the program only waits for it: within
    /// `stretch` counts it comes back to the same place with the same
    /// registers, and asks no device.
    fn skip_waiting(&mut self, stretch: u64, until: u64) -> Result<()> {
        let before = state(&self.processor)?;
        let place = self.processor.reg_read(RegisterARM::PC)?;
        self.devices_mut().clock.watch(place, before);
        let limit = self.next_event(until).min(self.now() + stretch);
        self.run_program(limit)?;
        let after = state(&self.processor)?;
        let place = self.processor.reg_read(RegisterARM::PC)?;
        if self.devices_mut().clock.only_waited(place, &after) {
            let next = self.next_event(until);
            self.devices_mut().clock.skip_to(next);
        }
        Ok(())
    }

    /// Let the processor run until the clock reaches `deadline`, or until
    /// something else stops it.
    fn run_program(&mut self, deadline: u64) -> Result<()> {
        self.devices_mut().clock.run_until(deadline);
        let place = self.processor.reg_read(RegisterARM::PC)?;
        let thumb = self.processor.reg_read(RegisterARM::CPSR)? & THUMB != 0;
        let ended = self.processor.emu_start(place | u64::from(thumb), 0, 0, 0);
        if let Err(error) = ended {
            fail(&mut self.processor, &format!("{error:?}"));
        }
        self.devices().failure.as_ref().map_or(Ok(()), |reason| {
            Err(EmuError::RadioStopped {
                reason: reason.clone(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radio::signal_processor::{HEARD_HEADER, block_with};
    use crate::radio::time::{COUNTS_PER_MILLISECOND, COUNTS_PER_SECOND};

    /// UART 1, the line to the panel.
    const PANEL: u32 = 0x01D0_C000;
    /// UART 0, the line to the radio-frequency board.
    const RADIO_BOARD: u32 = 0x01C4_2000;
    /// `CHIPSIG`, with the signal for the signal processor.
    const CHIP_SIGNAL: (u32, u32) = (0x01C1_4174, 1 << 3);
    /// `MDCTL15`, with the release of the signal processor.
    const RELEASE: (u32, u32) = (0x01C1_0A3C, 0x103);
    /// A program that only waits.
    const WAITING: [u32; 1] = [0xEAFF_FFFE]; // wait: b wait

    /// A program that lets DMA channel 0 move one byte, and then waits.
    const fn moving(source: u32, destination: u32) -> [u32; 17] {
        [
            0xE59F_0028, // ldr r0, parameters
            0xE59F_1030, // ldr r1, source
            0xE580_1004, // str r1, [r0, #0x04]
            0xE59F_1024, // ldr r1, sizes
            0xE580_1008, // str r1, [r0, #0x08]
            0xE59F_1024, // ldr r1, destination
            0xE580_100C, // str r1, [r0, #0x0c]
            0xE3A0_1001, // mov r1, #1
            0xE580_101C, // str r1, [r0, #0x1c]
            0xE59F_0008, // ldr r0, starts
            0xE580_1000, // str r1, [r0]
            0xEAFF_FFFE, // wait: b wait
            0x01C0_4000, // parameters
            0x01C0_2010, // starts
            0x0001_0001, // sizes: one array of one byte
            source,
            destination,
        ]
    }

    fn machine(program: &[u32]) -> Result<Machine> {
        let words = program.iter().copied();
        let program: Vec<u8> = words.flat_map(u32::to_le_bytes).collect();
        Machine::power_up(&program, Vec::new())
    }

    /// Run a program for a second.
    fn run(program: &[u32]) -> Result<()> {
        machine(program)?.run(COUNTS_PER_SECOND)
    }

    #[test]
    fn a_program_decides_whether_it_is_interrupted() -> Result<()> {
        const WAITING: u64 = 0xC000_000C;
        const VECTOR: u64 = 0xFFFF_0018;
        let mut machine = machine(&[
            0xE59F_0008, // ldr r0, vectors
            0xE59F_1000, // ldr r1, wait
            0xE580_1018, // str r1, [r0, #0x18]
            0xEAFF_FFFE, // wait: b wait
            0xFFFF_0000, // vectors
        ])?;
        let status = machine.processor.reg_read(RegisterARM::CPSR)?;
        assert_ne!(status & IRQ_OFF, 0, "off at power-up");
        // Everything that lets the interrupt of the panel through.
        for (offset, value) in [(0x435, 2), (0x28, 53), (0x34, 1), (0x10, 1)] {
            machine.devices_mut().write_interrupts(offset, value);
        }
        machine.devices_mut().raise(Interrupt::Panel);
        machine.run(1_000)?;
        let place = machine.processor.reg_read(RegisterARM::PC)?;
        assert_eq!(place, WAITING, "it is not interrupted");
        let on = status & !IRQ_OFF;
        machine.processor.reg_write(RegisterARM::CPSR, on)?;
        machine.run(2_000)?;
        for (register, expected, what) in [
            (RegisterARM::PC, VECTOR, "the vector"),
            (RegisterARM::LR, WAITING + 4, "the way back"),
            (RegisterARM::SPSR, on, "the status before"),
            (
                RegisterARM::CPSR,
                on & !MODE_BITS | 0x12 | IRQ_OFF,
                "the status",
            ),
        ] {
            assert_eq!(machine.processor.reg_read(register)?, expected, "{what}");
        }
        Ok(())
    }

    #[test]
    fn a_program_may_wait_forever() -> Result<()> {
        run(&moving(PROGRAM_MEMORY, PANEL))
    }

    #[test]
    fn the_signal_processor_starts_with_room_for_packets() -> Result<()> {
        let mut machine = machine(&WAITING)?;
        let (register, release) = RELEASE;
        let _starts = machine.devices_mut().write(register, 4, release);
        machine.run(2 * COUNTS_PER_MILLISECOND)?;
        let room = machine.processor.mem_read_as_vec(ROOM.into(), 2)?;
        assert_eq!(room, RING_BYTES.to_le_bytes(), "a whole ring");
        let report = machine.processor.mem_read_as_vec(REPORT_WORD.into(), 5)?;
        assert_eq!(report, [0x80, 0x80, 1, 1, 0], "it has started");
        Ok(())
    }

    #[test]
    fn received_packets_are_reported_one_by_one() -> Result<()> {
        let mut machine = machine(&WAITING)?;
        machine.receive_packet(b"lost")?;
        machine
            .devices_mut()
            .signal_processor(SignalProcessor::start);
        machine.receive_packet(b"one")?;
        machine.receive_packet(b"two!")?;
        for (step, expected) in [
            &[0x80, 0x80, 1, 1, 0][..],
            &[0x83, 0x91, 2, 4, 0, 0, 3, 0],
            &[0x83, 0x91, 3, 4, 3, 0, 4, 0],
        ]
        .into_iter()
        .enumerate()
        {
            for _wait in 0..2 {
                machine.run(machine.now() + COUNTS_PER_MILLISECOND)?;
                let report = machine
                    .processor
                    .mem_read_as_vec(REPORT_WORD.into(), expected.len())?;
                assert_eq!(report, expected, "report {step}, until it is taken");
            }
            // The unit takes a report by clearing its highest bit.
            machine.processor.mem_write(REPORT_WORD.into(), &[0])?;
        }
        let ring = machine.processor.mem_read_as_vec(INCOMING.into(), 7)?;
        assert_eq!(ring, b"onetwo!", "both packets");
        Ok(())
    }

    #[test]
    fn a_received_packet_goes_around_the_end_of_the_ring() -> Result<()> {
        let mut machine = machine(&WAITING)?;
        machine
            .devices_mut()
            .signal_processor(SignalProcessor::start);
        machine.receive_packet(&[0; 4_094])?;
        machine.receive_packet(b"across")?;
        let end = u64::from(INCOMING + 4_094);
        assert_eq!(machine.processor.mem_read_as_vec(end, 2)?, b"ac", "the end");
        let start = machine.processor.mem_read_as_vec(INCOMING.into(), 5)?;
        assert_eq!(start, b"ross\0", "the start");
        let longest = machine.receive_packet(&[1; 4_096]);
        assert!(longest.is_ok(), "the whole ring: {longest:?}");
        for length in [4_097, 0x1_0001] {
            let refused = machine.receive_packet(&vec![1; length]);
            assert!(
                matches!(refused, Err(EmuError::PacketTooLong { length: told }) if told == length),
                "{refused:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_packet_to_send_is_taken_from_the_ring() -> Result<()> {
        let mut machine = machine(&WAITING)?;
        let end = u64::from(OUTGOING + 4_094);
        machine.processor.mem_write(end, b"ac")?;
        machine.processor.mem_write(OUTGOING.into(), b"ross")?;
        let command = [0x82, 0x11, 1, 4, 0xFE, 0x0F, 6, 0];
        machine.processor.mem_write(COMMAND_WORD.into(), &command)?;
        let (register, signal) = CHIP_SIGNAL;
        let _starts = machine.devices_mut().write(register, 4, signal);
        // 100 ms until the channel is free, then 80 bits at 1,200 bit/s.
        machine.run(166 * COUNTS_PER_MILLISECOND)?;
        let word = machine.processor.mem_read_as_vec(COMMAND_WORD.into(), 4)?;
        assert_eq!(word, [0x02, 0x11, 1, 4], "the command is taken");
        let report = machine.processor.mem_read_as_vec(REPORT_WORD.into(), 6)?;
        assert_eq!(report, [0x80, 0x92, 1, 2, 2, 0], "the unit is told");
        let sent = machine.take_sent_packets();
        assert_eq!(sent, Vec::<Vec<u8>>::new(), "it is on the air");
        let room = machine.processor.mem_read_as_vec(ROOM.into(), 2)?;
        assert_eq!(room, (RING_BYTES - 6).to_le_bytes(), "it keeps its place");
        machine.run(167 * COUNTS_PER_MILLISECOND)?;
        assert_eq!(machine.take_sent_packets(), [b"across"], "it is out");
        let room = machine.processor.mem_read_as_vec(ROOM.into(), 2)?;
        assert_eq!(room, RING_BYTES.to_le_bytes(), "a whole ring again");
        Ok(())
    }

    #[test]
    fn a_call_to_play_is_taken_from_the_shared_memory() -> Result<()> {
        let mut machine = machine(&WAITING)?;
        let header = [b'A'; HEADER_BYTES];
        machine
            .processor
            .mem_write(HEADER_TO_PLAY.into(), &header)?;
        for (part, expected) in [
            (0, &[0x84, 0xA4, 1, 1, 0][..]),
            (1, &[0x84, 0xAE, 2, 0]),
            (2, &[0x84, 0xA1, 3, 0]),
        ] {
            let command = [0x84, 0x21, 1, 1, part];
            machine.processor.mem_write(COMMAND_WORD.into(), &command)?;
            let (register, signal) = CHIP_SIGNAL;
            let _starts = machine.devices_mut().write(register, 4, signal);
            machine.run(machine.now() + 21 * COUNTS_PER_MILLISECOND)?;
            let report = machine
                .processor
                .mem_read_as_vec(REPORT_WORD.into(), expected.len())?;
            assert_eq!(report, expected, "part {part} has been played");
            // The unit takes the report.
            machine.processor.mem_write(REPORT_WORD.into(), &[0])?;
        }
        let received = machine
            .processor
            .mem_read_as_vec(HEARD_HEADER.into(), HEADER_BYTES)?;
        assert_eq!(received, header, "band A has the header");
        Ok(())
    }

    #[test]
    fn the_shared_memory_says_what_the_unit_transmits() -> Result<()> {
        let mut machine = machine(&WAITING)?;
        for byte in b"E1465200000\rD88\r" {
            let _starts = machine.devices_mut().write(RADIO_BOARD, 4, (*byte).into());
        }
        let header = DstarHeader::decode(&[b'A'; HEADER_BYTES]);
        let memory = &mut machine.processor;
        memory.mem_write(CALL_TO_SEND.into(), &header.encode())?;
        let order = |machine: &mut Machine, command: [u8; 5], data: &[u8]| {
            let memory = &mut machine.processor;
            memory.mem_write(DATA_TO_SEND.into(), &block_with(data.to_vec()))?;
            memory.mem_write(COMMAND_WORD.into(), &command)?;
            let (register, signal) = CHIP_SIGNAL;
            let _starts = machine.devices_mut().write(register, 4, signal);
            machine.run(machine.now() + 100 * COUNTS_PER_MILLISECOND)
        };
        let voice = SentCall { header, data: None };
        let data = SentCall {
            header,
            data: Some(b"first, second".to_vec()),
        };
        for (mode, has_data, expected) in [
            (0, 0, None),
            (1, 1, None),
            (2, 0, Some(&voice)),
            (2, 1, Some(&data)),
            (2, 2, Some(&voice)),
            (3, 1, Some(&data)),
            (4, 0, None),
        ] {
            let memory = &mut machine.processor;
            memory.mem_write(TRANSMIT_MODE.into(), &[mode])?;
            memory.mem_write(HAS_DATA_TO_SEND.into(), &[has_data])?;
            order(&mut machine, [0x82, 0x04, 1, 1, 1], b"first, ")?;
            order(&mut machine, [0x82, 0x20, 2, 0, 0], b"second")?;
            order(&mut machine, [0x82, 0x22, 3, 0, 0], b"never")?;
            let sent = machine.take_sent_calls();
            let sent: Vec<_> = sent.iter().collect();
            assert_eq!(sent, Vec::from_iter(expected), "mode {mode}, {has_data}");
        }
        Ok(())
    }

    #[test]
    fn a_call_that_a_band_receives_is_in_the_shared_memory() -> Result<()> {
        let mut machine = machine(&WAITING)?;
        let call = DataCall {
            header: DstarHeader::decode(&[b'A'; HEADER_BYTES]),
            data: b"some data".to_vec(),
        };
        machine
            .devices_mut()
            .signal_processor(SignalProcessor::start);
        machine.run(COUNTS_PER_MILLISECOND)?;
        machine.receive_data_call(Band::B, &call);
        for expected in [
            &[0x85, 0xA0, 2, 1, 0][..],
            &[0x85, 0xA4, 3, 1, 0],
            &[0x85, 0xA4, 4, 1, 1],
            &[0x85, 0xA1, 5, 0],
        ] {
            // The unit takes the report before.
            machine.processor.mem_write(REPORT_WORD.into(), &[0])?;
            let next = machine.devices().next_event().unwrap_or_default();
            machine.run(next + COUNTS_PER_MILLISECOND)?;
            let report = machine
                .processor
                .mem_read_as_vec(REPORT_WORD.into(), expected.len())?;
            assert_eq!(report, expected, "the next part");
        }
        let place = u64::from(HEARD_HEADER) + 0x400;
        let header = machine.processor.mem_read_as_vec(place, HEADER_BYTES)?;
        assert_eq!(header, call.header.encode(), "the header");
        let place = place + u64::try_from(HEADER_BYTES).unwrap_or_default() + 20;
        let data = machine.processor.mem_read_as_vec(place, 10)?;
        assert_eq!(data, b"some data\0", "the data, behind a text");
        Ok(())
    }

    #[test]
    fn a_program_that_cannot_go_on_stops_the_radio() {
        // The first instruction is one that no processor has.
        let undefined = run(&[0xE7F0_00F0]);
        let from_nowhere = run(&moving(0x7000_0000, PANEL));
        let to_nobody = run(&moving(PROGRAM_MEMORY, 0x01E1_0000));
        for (result, expected) in [
            (undefined, ""),
            (from_nowhere, "DMA channel 0 at 0x70000000"),
            (to_nobody, "no device takes DMA transfers at 0x01e10000"),
        ] {
            assert!(
                matches!(&result, Err(EmuError::RadioStopped { reason }) if reason.starts_with(expected)),
                "{result:?} instead of {expected}"
            );
        }
    }

    #[test]
    fn a_transmission_in_an_unknown_place_stops_the_radio() -> Result<()> {
        let mut machine = machine(&WAITING)?;
        let mut tell = |lines: &[u8]| {
            for byte in lines {
                let _starts = machine.devices_mut().write(RADIO_BOARD, 4, (*byte).into());
            }
            machine.run(machine.now() + COUNTS_PER_MILLISECOND)
        };
        tell(b"E1465200001\rD88\rD00\r")?;
        for lines in [&b"E1465200002\rD88\r"[..], b""] {
            let result = tell(lines);
            assert!(
                matches!(&result, Err(EmuError::RadioStopped { reason }) if reason.contains("1465200002")),
                "{result:?}"
            );
        }
        Ok(())
    }
}
