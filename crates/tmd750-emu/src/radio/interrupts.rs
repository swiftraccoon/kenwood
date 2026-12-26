//! The interrupt controller (AINTC) between the peripherals and the processor.
//!
//! Every interrupt belongs to a channel, and a lower channel goes first.
//! Channels 0 and 1 reach the processor's FIQ input, which the firmware does
//! not use and this model leaves out. All others reach IRQ.

/// Interrupts that the controller tells apart.
const SOURCES: u8 = 101;
/// Channels that reach the IRQ input.
const IRQ_CHANNELS: std::ops::Range<u8> = 2..32;
/// Nesting level that holds no channel back.
const NO_NESTING: u32 = 0x100;
/// Reading of a prioritized index register when no interrupt is pending.
const NONE_PENDING: u32 = 1 << 31;
/// Bit of a nesting level register that puts the written level in force.
const OVERRIDE: u32 = 1 << 31;

/// Registers as offsets from the controller's base address.
mod register {
    /// `CR`: nesting mode in bits 2 and 3.
    pub(super) const CONTROL: u32 = 0x004;
    /// `GER`: enables both processor inputs.
    pub(super) const GLOBAL_ENABLE: u32 = 0x010;
    /// `SISR`: sets the status of one interrupt.
    pub(super) const SET_STATUS: u32 = 0x020;
    /// `SICR`: clears the status of one interrupt.
    pub(super) const CLEAR_STATUS: u32 = 0x024;
    /// `EISR`: enables one interrupt.
    pub(super) const ENABLE: u32 = 0x028;
    /// `EICR`: disables one interrupt.
    pub(super) const DISABLE: u32 = 0x02C;
    /// `HIEISR`: enables one processor input.
    pub(super) const ENABLE_INPUT: u32 = 0x034;
    /// `HIEICR`: disables one processor input.
    pub(super) const DISABLE_INPUT: u32 = 0x038;
    /// `SRSR1`: sets the status of 32 interrupts by a bit each.
    pub(super) const SET_STATUS_WORDS: u32 = 0x200;
    /// `SECR1`: clears the status of 32 interrupts by a bit each.
    pub(super) const CLEAR_STATUS_WORDS: u32 = 0x280;
    /// `ESR1`: enables 32 interrupts by a bit each.
    pub(super) const ENABLE_WORDS: u32 = 0x300;
    /// `ECR1`: disables 32 interrupts by a bit each.
    pub(super) const DISABLE_WORDS: u32 = 0x380;
    /// `CMR0`: one byte for the channel of each interrupt.
    pub(super) const CHANNELS: u32 = 0x400;
    /// `HIPIR1`: the first interrupt for FIQ.
    pub(super) const FIRST_FIQ: u32 = 0x900;
    /// `HIPIR2`: the first interrupt for IRQ.
    pub(super) const FIRST_IRQ: u32 = 0x904;
    /// `HINLR2`: the nesting level of IRQ.
    pub(super) const IRQ_NESTING: u32 = 0x1104;
    /// `HIER`: enables the processor inputs by a bit each.
    pub(super) const INPUT_ENABLE: u32 = 0x1500;
}

/// An interrupt that a modeled part raises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Interrupt {
    /// `EDMA3_0_CC0_INT0`: a DMA transfer is complete.
    TransferComplete,
    /// `UART0_INT`: a byte has come from the radio-frequency board.
    RadioBoard,
    /// `SYSCFG_CHIPINT1`: the signal processor has taken a command.
    CommandTaken,
    /// `SYSCFG_CHIPINT2`: the signal processor reports an event.
    SignalProcessor,
    /// `GPIO_B0INT` to `GPIO_B8INT`: an edge at a pin of this bank.
    Pins(u8),
    /// `UART1_INT`: a byte has come from the operation panel.
    Panel,
    /// `T64P2_CMPINT0` to `T64P2_CMPINT7`: the main timer has reached the
    /// value of this compare register.
    Compare(u8),
}

impl Interrupt {
    /// Number of the interrupt at the controller.
    pub(super) const fn number(self) -> u8 {
        match self {
            Self::TransferComplete => 11,
            Self::RadioBoard => 25,
            Self::CommandTaken => 29,
            Self::SignalProcessor => 30,
            Self::Pins(bank) => 42 + bank,
            Self::Panel => 53,
            Self::Compare(register) => 74 + register,
        }
    }
}

/// State of the controller.
#[derive(Debug)]
pub(super) struct InterruptController {
    /// One bit for each interrupt that has occurred and was not cleared.
    status: u128,
    /// One bit for each enabled interrupt.
    enabled: u128,
    /// Channel of each interrupt.
    channels: [u8; SOURCES as usize],
    /// Interrupts of the channel in service hold back their equals.
    nests: bool,
    /// Channel of the interrupt that was read last.
    in_service: u32,
    /// Nesting level that the program has put in force.
    level: Option<u32>,
    outputs_enabled: bool,
    irq_enabled: bool,
}

/// The bit of an interrupt, or none for a number that no interrupt has.
fn bit(number: u32) -> u128 {
    if number < u32::from(SOURCES) {
        1 << number
    } else {
        0
    }
}

/// The bits of a register that holds 32 interrupts, `offset` bytes after the
/// first register of its kind.
fn bits(offset: u32, value: u32) -> u128 {
    u128::from(value) << (8 * (offset & 0xC))
}

impl InterruptController {
    /// The controller after a reset: everything is off.
    pub(super) const fn new() -> Self {
        Self {
            status: 0,
            enabled: 0,
            channels: [0; SOURCES as usize],
            nests: false,
            in_service: NO_NESTING,
            level: None,
            outputs_enabled: false,
            irq_enabled: false,
        }
    }

    /// Record that an interrupt has occurred.
    pub(super) fn raise(&mut self, interrupt: Interrupt) {
        self.status |= bit(u32::from(interrupt.number()));
    }

    /// Number of the interrupt that the IRQ input shows to the processor.
    pub(super) fn irq(&self) -> Option<u8> {
        if self.outputs_enabled && self.irq_enabled {
            self.first().map(|(_channel, number)| number)
        } else {
            None
        }
    }

    /// The enabled interrupt that goes first, with its channel.
    fn first(&self) -> Option<(u8, u8)> {
        let waiting = self.status & self.enabled;
        if waiting == 0 {
            return None;
        }
        let level = if self.nests {
            self.nesting_level()
        } else {
            NO_NESTING
        };
        self.channels
            .iter()
            .zip(0..SOURCES)
            .filter(|(channel, number)| {
                waiting & bit(u32::from(*number)) != 0
                    && IRQ_CHANNELS.contains(*channel)
                    && u32::from(**channel) < level
            })
            .map(|(channel, number)| (*channel, number))
            .min()
    }

    /// Channels from this one on are held back.
    fn nesting_level(&self) -> u32 {
        self.level.unwrap_or(self.in_service)
    }

    /// Read a register, given as an offset from the base address. A register
    /// that the firmware does not read gives zero.
    pub(super) fn read(&mut self, offset: u32) -> u32 {
        match offset {
            register::FIRST_FIQ => NONE_PENDING,
            register::FIRST_IRQ => match self.first() {
                Some((channel, number)) => {
                    self.in_service = u32::from(channel);
                    u32::from(number)
                }
                None => NONE_PENDING,
            },
            register::IRQ_NESTING => self.nesting_level(),
            _ => 0,
        }
    }

    /// Write a register, given as an offset from the base address. The channel
    /// of an interrupt is written as a byte, every other register as a word.
    pub(super) fn write(&mut self, offset: u32, value: u32) {
        match offset {
            register::CONTROL => self.nests = value >> 2 & 3 == 1,
            register::GLOBAL_ENABLE => self.outputs_enabled = value & 1 == 1,
            register::SET_STATUS => self.status |= bit(value),
            register::CLEAR_STATUS => self.status &= !bit(value),
            register::ENABLE => self.enabled |= bit(value),
            register::DISABLE => self.enabled &= !bit(value),
            register::ENABLE_INPUT if value == 1 => self.irq_enabled = true,
            register::DISABLE_INPUT if value == 1 => self.irq_enabled = false,
            register::INPUT_ENABLE => self.irq_enabled = value & 2 == 2,
            register::IRQ_NESTING => {
                self.level = (value & OVERRIDE != 0).then_some(value & 0x1FF);
            }
            _ => match offset & !0xF {
                register::SET_STATUS_WORDS => self.status |= bits(offset, value),
                register::CLEAR_STATUS_WORDS => self.status &= !bits(offset, value),
                register::ENABLE_WORDS => self.enabled |= bits(offset, value),
                register::DISABLE_WORDS => self.enabled &= !bits(offset, value),
                _ => self.set_channel(offset, value),
            },
        }
    }

    fn set_channel(&mut self, offset: u32, value: u32) {
        let channel = offset
            .checked_sub(register::CHANNELS)
            .and_then(|number| usize::try_from(number).ok())
            .and_then(|number| self.channels.get_mut(number));
        if let Some(channel) = channel {
            *channel = value.to_le_bytes()[0];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A controller set up as the firmware does it: automatic nesting, and
    /// these interrupts enabled in channel 10.
    fn controller(interrupts: &[Interrupt]) -> InterruptController {
        let mut controller = InterruptController::new();
        controller.write(register::CONTROL, 1 << 2);
        for interrupt in interrupts {
            let number = u32::from(interrupt.number());
            controller.write(register::CHANNELS + number, 10);
            controller.write(register::ENABLE, number);
        }
        controller.write(register::IRQ_NESTING, OVERRIDE | NO_NESTING);
        controller.write(register::GLOBAL_ENABLE, 1);
        controller.write(register::ENABLE_INPUT, 1);
        controller
    }

    #[test]
    fn an_interrupt_waits_until_it_is_cleared() {
        let mut controller = controller(&[Interrupt::Panel]);
        assert_eq!(controller.irq(), None, "nothing has occurred");
        assert_eq!(controller.read(register::FIRST_IRQ), NONE_PENDING, "none");
        controller.raise(Interrupt::Panel);
        assert_eq!(controller.irq(), Some(53), "it is shown");
        assert_eq!(controller.read(register::FIRST_IRQ), 53, "and can be read");
        controller.write(register::CLEAR_STATUS, 53);
        assert_eq!(controller.irq(), None, "it was cleared");
        assert_eq!(controller.read(register::FIRST_FIQ), NONE_PENDING, "FIQ");
    }

    #[test]
    fn a_disabled_interrupt_is_kept_but_not_shown() {
        let mut controller = controller(&[Interrupt::Panel]);
        controller.write(register::DISABLE, 53);
        controller.raise(Interrupt::Panel);
        assert_eq!(controller.irq(), None, "disabled");
        controller.write(register::ENABLE, 53);
        assert_eq!(controller.irq(), Some(53), "enabled again");
        controller.write(register::DISABLE_INPUT, 1);
        assert_eq!(controller.irq(), None, "the IRQ input is off");
        controller.write(register::INPUT_ENABLE, 2);
        assert_eq!(controller.irq(), Some(53), "and on again");
        controller.write(register::GLOBAL_ENABLE, 0);
        assert_eq!(controller.irq(), None, "both inputs are off");
    }

    #[test]
    fn the_lower_channel_goes_first_and_then_the_lower_number() {
        let mut controller = controller(&[Interrupt::RadioBoard, Interrupt::Panel]);
        controller.raise(Interrupt::Panel);
        controller.raise(Interrupt::RadioBoard);
        assert_eq!(controller.irq(), Some(25), "same channel, lower number");
        controller.write(register::CHANNELS + 53, 9);
        assert_eq!(controller.irq(), Some(53), "lower channel");
        controller.write(register::CHANNELS + 53, 1);
        assert_eq!(controller.irq(), Some(25), "channel 1 reaches FIQ only");
        controller.write(register::CHANNELS + 25, 32);
        assert_eq!(controller.irq(), None, "there is no channel 32");
    }

    #[test]
    fn an_interrupt_in_service_holds_back_its_own_channel() {
        let mut controller = controller(&[Interrupt::Panel, Interrupt::Compare(0)]);
        controller.raise(Interrupt::Panel);
        // What the firmware does on entry: read the interrupt, keep the level,
        // let the controller show its own, and put that in force.
        assert_eq!(controller.read(register::FIRST_IRQ), 53, "taken");
        assert_eq!(controller.read(register::IRQ_NESTING), NO_NESTING, "before");
        controller.write(register::IRQ_NESTING, NO_NESTING);
        assert_eq!(controller.read(register::IRQ_NESTING), 10, "in service");
        controller.write(register::IRQ_NESTING, OVERRIDE | 0xA);
        controller.write(register::CLEAR_STATUS, 53);
        controller.raise(Interrupt::Compare(0));
        assert_eq!(controller.irq(), None, "the same channel waits");
        controller.write(register::CHANNELS + 74, 9);
        assert_eq!(controller.irq(), Some(74), "a lower channel does not");
        controller.write(register::CHANNELS + 74, 10);
        controller.write(register::IRQ_NESTING, OVERRIDE | NO_NESTING);
        assert_eq!(controller.irq(), Some(74), "the service has ended");
    }

    #[test]
    fn without_nesting_no_channel_is_held_back() {
        let mut controller = controller(&[Interrupt::Panel]);
        controller.write(register::CONTROL, 0);
        controller.write(register::IRQ_NESTING, OVERRIDE);
        controller.raise(Interrupt::Panel);
        assert_eq!(controller.irq(), Some(53), "the level does not count");
    }

    #[test]
    fn registers_with_a_bit_for_each_interrupt_cover_all_words() {
        let mut controller = controller(&[]);
        controller.write(register::CHANNELS + 53, 10);
        controller.write(register::CHANNELS + 74, 10);
        controller.write(register::ENABLE_WORDS + 4, 1 << (53 - 32));
        controller.write(register::ENABLE_WORDS + 8, 1 << (74 - 64));
        controller.write(register::SET_STATUS_WORDS + 8, 1 << (74 - 64));
        assert_eq!(controller.irq(), Some(74), "third word");
        controller.write(register::SET_STATUS_WORDS + 4, 1 << (53 - 32));
        assert_eq!(controller.irq(), Some(53), "second word");
        controller.write(register::CLEAR_STATUS_WORDS + 4, 1 << (53 - 32));
        assert_eq!(controller.irq(), Some(74), "cleared");
        controller.write(register::DISABLE_WORDS + 8, 1 << (74 - 64));
        assert_eq!(controller.irq(), None, "disabled");
        controller.write(register::DISABLE_WORDS + 8, 0);
        controller.write(register::SET_STATUS, 300);
        controller.write(register::ENABLE, 300);
        assert_eq!(controller.irq(), None, "there is no interrupt 300");
    }
}
