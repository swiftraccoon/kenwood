//! The pins (GPIO) of the processor: what the unit drives, the levels that the
//! board around it sets, and the interrupts of their edges.

use super::interrupts::Interrupt;

/// Registers of one pair of banks, as offsets from the first of them.
mod register {
    /// `DIR`: a set bit makes the pin an input.
    pub(super) const DIRECTION: u32 = 0x00;
    /// `OUT_DATA`: levels that the unit drives.
    pub(super) const OUTPUT: u32 = 0x04;
    /// `SET_DATA`: drives pins high.
    pub(super) const SET_OUTPUT: u32 = 0x08;
    /// `CLR_DATA`: drives pins low.
    pub(super) const CLEAR_OUTPUT: u32 = 0x0C;
    /// `IN_DATA`: levels at the pins.
    pub(super) const INPUT: u32 = 0x10;
    /// `SET_RIS_TRIG`: rising edges interrupt.
    pub(super) const SET_RISING: u32 = 0x14;
    /// `CLR_RIS_TRIG`: rising edges no longer interrupt.
    pub(super) const CLEAR_RISING: u32 = 0x18;
    /// `SET_FAL_TRIG`: falling edges interrupt.
    pub(super) const SET_FALLING: u32 = 0x1C;
    /// `CLR_FAL_TRIG`: falling edges no longer interrupt.
    pub(super) const CLEAR_FALLING: u32 = 0x20;
    /// `INTSTAT`: edges that interrupted.
    pub(super) const EDGES: u32 = 0x24;
}

/// Offset of the first pair's registers.
const FIRST_PAIR: u32 = 0x10;
/// Distance between the registers of two pairs.
const PAIR_BYTES: u32 = 0x28;
/// Pins of one bank.
const BANK_PINS: u8 = 16;

/// A pin by its bank and its number there, as TI's manuals name it: `GP1[11]`
/// is bank 1, number 11.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pin {
    bank: u8,
    number: u8,
}

impl Pin {
    /// The pin `number` of `bank`.
    pub(super) const fn new(bank: u8, number: u8) -> Self {
        Self { bank, number }
    }

    /// Bit of the pin in the registers of its pair.
    const fn bit(self) -> u32 {
        1 << (self.bank % 2 * BANK_PINS + self.number)
    }
}

/// Two banks, which share their registers.
#[derive(Debug, Clone, Copy)]
struct BankPair {
    /// A set bit marks an input.
    direction: u32,
    output: u32,
    /// Levels that the board sets.
    board: u32,
    rising: u32,
    falling: u32,
    edges: u32,
}

impl BankPair {
    /// Both banks after a reset: every pin is an input.
    const fn new() -> Self {
        Self {
            direction: u32::MAX,
            output: 0,
            board: 0,
            rising: 0,
            falling: 0,
            edges: 0,
        }
    }

    const fn read(&self, offset: u32) -> Option<u32> {
        match offset {
            register::DIRECTION => Some(self.direction),
            register::OUTPUT | register::SET_OUTPUT | register::CLEAR_OUTPUT => Some(self.output),
            register::INPUT => Some(self.board & self.direction | self.output & !self.direction),
            register::SET_RISING | register::CLEAR_RISING => Some(self.rising),
            register::SET_FALLING | register::CLEAR_FALLING => Some(self.falling),
            register::EDGES => Some(self.edges),
            _ => None,
        }
    }

    const fn write(&mut self, offset: u32, value: u32) {
        match offset {
            register::DIRECTION => self.direction = value,
            register::OUTPUT => self.output = value,
            register::SET_OUTPUT => self.output |= value,
            register::CLEAR_OUTPUT => self.output &= !value,
            register::SET_RISING => self.rising |= value,
            register::CLEAR_RISING => self.rising &= !value,
            register::SET_FALLING => self.falling |= value,
            register::CLEAR_FALLING => self.falling &= !value,
            register::EDGES => self.edges &= !value,
            _ => {}
        }
    }
}

/// All pins of the processor.
#[derive(Debug)]
pub(super) struct Pins {
    pairs: [BankPair; 5],
}

impl Pins {
    /// The pins after a reset, with these inputs high.
    pub(super) fn new(high: &[Pin]) -> Self {
        let mut pins = Self {
            pairs: [BankPair::new(); 5],
        };
        for pin in high {
            if let Some(pair) = pins.pair_of(*pin) {
                pair.board |= pin.bit();
            }
        }
        pins
    }

    fn pair_of(&mut self, pin: Pin) -> Option<&mut BankPair> {
        self.pairs.get_mut(usize::from(pin.bank / 2))
    }

    /// The pair whose register is at `offset`, and the register's place there.
    fn locate(&mut self, offset: u32) -> Option<(&mut BankPair, u32)> {
        let from_first = offset.checked_sub(FIRST_PAIR)?;
        let pair = usize::try_from(from_first / PAIR_BYTES).ok()?;
        Some((self.pairs.get_mut(pair)?, from_first % PAIR_BYTES))
    }

    /// Set the level at an input, and give the interrupt if its edge makes one.
    pub(super) fn set_level(&mut self, pin: Pin, high: bool) -> Option<Interrupt> {
        let bit = pin.bit();
        let pair = self.pair_of(pin)?;
        let was_high = pair.board & bit != 0;
        if was_high == high {
            return None;
        }
        pair.board ^= bit;
        let watched = if high { pair.rising } else { pair.falling };
        if watched & bit == 0 {
            return None;
        }
        pair.edges |= bit;
        Some(Interrupt::Pins(pin.bank))
    }

    /// Read a register that this model keeps.
    pub(super) fn read(&mut self, offset: u32) -> Option<u32> {
        let (pair, register) = self.locate(offset)?;
        pair.read(register)
    }

    /// Write a register, if this model keeps it.
    pub(super) fn write(&mut self, offset: u32, value: u32) {
        if let Some((pair, register)) = self.locate(offset) {
            pair.write(register, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUPPLY: Pin = Pin::new(1, 11);
    /// Offset of the registers of banks 2 and 3.
    const SECOND_PAIR: u32 = FIRST_PAIR + PAIR_BYTES;

    #[test]
    fn inputs_show_the_board_and_outputs_what_is_driven() {
        let mut pins = Pins::new(&[SUPPLY, Pin::new(2, 8)]);
        let input = FIRST_PAIR + register::INPUT;
        assert_eq!(pins.read(input), Some(1 << 27), "supply");
        assert_eq!(
            pins.read(SECOND_PAIR + register::INPUT),
            Some(1 << 8),
            "banks 2 and 3"
        );
        pins.write(FIRST_PAIR + register::DIRECTION, !1);
        pins.write(FIRST_PAIR + register::SET_OUTPUT, 1);
        assert_eq!(pins.read(input), Some(1 << 27 | 1), "pin 0 is driven");
        pins.write(FIRST_PAIR + register::CLEAR_OUTPUT, 1);
        assert_eq!(pins.read(input), Some(1 << 27), "and released");
        pins.write(FIRST_PAIR + register::OUTPUT, 6);
        assert_eq!(pins.read(FIRST_PAIR + register::OUTPUT), Some(6), "levels");
        assert_eq!(pins.read(0x08), None, "a register without a model");
        assert_eq!(pins.read(FIRST_PAIR + 5 * PAIR_BYTES), None, "ten banks");
    }

    #[test]
    fn a_watched_edge_interrupts() {
        let mut pins = Pins::new(&[SUPPLY]);
        let edges = FIRST_PAIR + register::EDGES;
        assert_eq!(pins.set_level(SUPPLY, false), None, "nobody watches");
        assert_eq!(pins.set_level(SUPPLY, true), None, "nobody watches");
        pins.write(FIRST_PAIR + register::SET_FALLING, 1 << 27);
        assert_eq!(pins.set_level(SUPPLY, true), None, "no change");
        assert_eq!(
            pins.set_level(SUPPLY, false),
            Some(Interrupt::Pins(1)),
            "falling edge"
        );
        assert_eq!(pins.read(edges), Some(1 << 27), "noted");
        pins.write(edges, 1 << 27);
        assert_eq!(pins.read(edges), Some(0), "cleared by writing the bit");
        assert_eq!(pins.set_level(SUPPLY, true), None, "a rising edge is not");
        pins.write(FIRST_PAIR + register::CLEAR_FALLING, 1 << 27);
        pins.write(FIRST_PAIR + register::SET_RISING, 1 << 27);
        assert_eq!(pins.set_level(SUPPLY, false), None, "no longer watched");
        assert_eq!(
            pins.set_level(SUPPLY, true),
            Some(Interrupt::Pins(1)),
            "rising edge"
        );
        pins.write(FIRST_PAIR + register::CLEAR_RISING, 1 << 27);
        assert_eq!(
            pins.read(FIRST_PAIR + register::SET_RISING),
            Some(0),
            "both are off"
        );
    }
}
