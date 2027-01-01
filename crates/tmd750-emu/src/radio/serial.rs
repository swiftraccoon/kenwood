//! A serial port (UART) as the firmware's driver sees it. There is always room
//! to send, and everything that has arrived can be read at once.
//! [`byte_counts`] says how long a byte takes on the line, for those who let it
//! arrive.

use std::collections::VecDeque;

/// Registers as offsets from a port's base address.
mod register {
    /// `RBR` when read, `THR` when written: the next byte.
    pub(super) const DATA: u32 = 0x00;
    /// `IIR`: why the port interrupts.
    pub(super) const INTERRUPT_REASON: u32 = 0x08;
    /// `LCR`: how the bits of a byte follow one another.
    pub(super) const LINE_CONTROL: u32 = 0x0C;
    /// `LSR`: line status.
    pub(super) const LINE_STATUS: u32 = 0x14;
    /// `DLL`: the lower byte of the divisor.
    pub(super) const DIVISOR_LOW: u32 = 0x20;
    /// `DLH`: the upper byte of the divisor.
    pub(super) const DIVISOR_HIGH: u32 = 0x24;
    /// `MDR`: how often a bit is sampled.
    pub(super) const MODE: u32 = 0x34;
}

/// `IIR` when the port has a byte to read.
const DATA_AVAILABLE: u32 = 4;
/// `IIR` when the port does not interrupt.
const NO_INTERRUPT: u32 = 1;
/// `LSR` bit: a byte can be read.
const DATA_READY: u32 = 1;
/// `LSR` bits `THRE` and `TEMT`: everything has been sent.
const ALL_SENT: u32 = 0x60;

/// Bytes on their way to the unit through one of its serial ports.
#[derive(Debug, Default)]
pub(super) struct SerialPort {
    arrived: VecDeque<u8>,
}

impl SerialPort {
    /// Whether the port interrupts because bytes wait to be read.
    pub(super) fn interrupts(&self) -> bool {
        !self.arrived.is_empty()
    }

    /// Let bytes arrive at the unit.
    pub(super) fn deliver(&mut self, bytes: impl IntoIterator<Item = u8>) {
        self.arrived.extend(bytes);
    }

    /// Read a register that this model keeps.
    pub(super) fn read(&mut self, offset: u32) -> Option<u32> {
        match offset {
            register::DATA => Some(self.arrived.pop_front().map_or(0, u32::from)),
            register::INTERRUPT_REASON if self.interrupts() => Some(DATA_AVAILABLE),
            register::INTERRUPT_REASON => Some(NO_INTERRUPT),
            register::LINE_STATUS if self.interrupts() => Some(ALL_SENT | DATA_READY),
            register::LINE_STATUS => Some(ALL_SENT),
            _ => None,
        }
    }
}

/// The byte that a register write sends, if it sends one.
pub(super) fn sent(offset: u32, value: u32) -> Option<u8> {
    (offset == register::DATA).then(|| value.to_le_bytes()[0])
}

/// How long a byte takes on the line of UART 1 or 2, in timer counts.
/// `register` gives what the firmware has written to the register at an offset.
///
/// Both ports have the same clock as the timers. Before the firmware has set
/// the divisor, a byte takes no time.
pub(super) fn byte_counts(register: impl Fn(u32) -> u32) -> u64 {
    let byte = |offset| u64::from(register(offset) & 0xFF);
    let control = byte(register::LINE_CONTROL);
    let data_bits = 5 + (control & 3);
    let stop_bits = 1 + (control >> 2 & 1);
    let parity_bits = control >> 3 & 1;
    let samples = match byte(register::MODE) & 1 {
        0 => 16,
        _ => 13,
    };
    let divisor = byte(register::DIVISOR_HIGH) << 8 | byte(register::DIVISOR_LOW);
    (1 + data_bits + parity_bits + stop_bits) * samples * divisor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_read_in_the_order_of_their_arrival() {
        let mut port = SerialPort::default();
        assert_eq!(port.read(register::INTERRUPT_REASON), Some(1), "quiet");
        assert_eq!(port.read(register::LINE_STATUS), Some(0x60), "empty");
        port.deliver(*b"ID");
        assert!(port.interrupts(), "bytes wait");
        assert_eq!(port.read(register::INTERRUPT_REASON), Some(4), "a byte");
        assert_eq!(port.read(register::LINE_STATUS), Some(0x61), "ready");
        assert_eq!(port.read(register::DATA), Some(0x49), "first");
        assert_eq!(port.read(register::DATA), Some(0x44), "second");
        assert_eq!(port.read(register::DATA), Some(0), "none left");
        assert!(!port.interrupts(), "quiet again");
        assert_eq!(port.read(0x0C), None, "a register without a model");
    }

    #[test]
    fn only_the_data_register_sends() {
        assert_eq!(sent(register::DATA, 0x41), Some(0x41), "a byte");
        assert_eq!(sent(0x04, 0x41), None, "the interrupt enable register");
    }

    #[test]
    fn a_byte_takes_as_long_as_the_registers_say() {
        // LCR, MDR, DLH and DLL, and the bits, samples and divisor in them.
        for ([control, mode, high, low], [bits, samples, divisor], what) in [
            ([0, 0, 0, 0], [7, 16, 0], "not set up"),
            ([0x03, 0, 0, 1], [10, 16, 1], "eight bits"),
            ([0x00, 0, 0, 1], [7, 16, 1], "five bits"),
            ([0x1B, 0, 0, 10], [11, 16, 10], "with a parity bit"),
            ([0x07, 1, 5, 0xCF], [11, 13, 1_487], "two stop bits"),
        ] {
            let counts = byte_counts(|offset| match offset {
                register::LINE_CONTROL => control,
                register::MODE => mode,
                register::DIVISOR_HIGH => high,
                register::DIVISOR_LOW => low,
                _ => u32::MAX,
            });
            assert_eq!(counts, bits * samples * divisor, "{what}");
        }
    }
}
