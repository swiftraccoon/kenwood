//! The DMA controller (`EDMA3_0`) as far as the firmware uses it: it starts a
//! channel by hand, and the transfer runs to its end at once.

/// Registers as offsets from the controller's base address. Those from
/// `0x2000` on belong to shadow region 0, which the processor uses.
mod register {
    /// `ESR`: starts a channel for each bit.
    pub(super) const START: u32 = 0x2010;
    /// `IER`: channels whose completion interrupts.
    pub(super) const INTERRUPTING: u32 = 0x2050;
    /// `IECR`: clears bits of `IER`.
    pub(super) const CLEAR_INTERRUPTING: u32 = 0x2058;
    /// `IESR`: sets bits of `IER`.
    pub(super) const SET_INTERRUPTING: u32 = 0x2060;
    /// `IPR`: completed transfers.
    pub(super) const COMPLETED: u32 = 0x2068;
    /// `ICR`: clears bits of `IPR`.
    pub(super) const CLEAR_COMPLETED: u32 = 0x2070;
    /// `IEVAL`: asks for another interrupt while completions wait.
    pub(super) const EVALUATE: u32 = 0x2078;
    /// First of the parameter sets, one for each channel.
    pub(super) const PARAMETERS: u32 = 0x4000;
}

/// Words of a parameter set.
const SET_WORDS: usize = 8;
/// Channels of the controller.
const CHANNELS: usize = 32;
/// `OPT` bit: a transfer moves a whole frame for each event, which changes how
/// the address of the next frame follows.
const BY_FRAME: u32 = 1 << 2;
/// `OPT` bit: the end of the transfer sets the bit of its completion code.
const REPORTS_COMPLETION: u32 = 1 << 20;

/// What one channel moves: `frames` of `arrays` of `array_bytes` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Transfer {
    options: u32,
    source: Side,
    destination: Side,
    array_bytes: u16,
    arrays: u16,
    frames: u16,
}

/// One end of a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Side {
    address: u32,
    /// From one array of a frame to the next.
    array_step: i16,
    /// To the next frame, from the last array or from the first one if the
    /// transfer moves whole frames.
    frame_step: i16,
}

/// The lower and the upper half of a register.
const fn halves(word: u32) -> (u16, u16) {
    let [b0, b1, b2, b3] = word.to_le_bytes();
    (u16::from_le_bytes([b0, b1]), u16::from_le_bytes([b2, b3]))
}

impl Transfer {
    const fn from_words(words: [u32; SET_WORDS]) -> Self {
        let [
            options,
            source,
            sizes,
            destination,
            array_steps,
            _link,
            frame_steps,
            frames,
        ] = words;
        let (array_bytes, arrays) = halves(sizes);
        let (source_array_step, destination_array_step) = halves(array_steps);
        let (source_frame_step, destination_frame_step) = halves(frame_steps);
        Self {
            options,
            source: Side {
                address: source,
                array_step: source_array_step.cast_signed(),
                frame_step: source_frame_step.cast_signed(),
            },
            destination: Side {
                address: destination,
                array_step: destination_array_step.cast_signed(),
                frame_step: destination_frame_step.cast_signed(),
            },
            array_bytes,
            arrays,
            frames: halves(frames).0,
        }
    }

    /// Bytes of one array.
    pub(super) const fn array_bytes(&self) -> u16 {
        self.array_bytes
    }

    /// Where the transfer writes first.
    pub(super) const fn destination(&self) -> u32 {
        self.destination.address
    }

    /// Address of each array at the source, in the order of the transfer.
    pub(super) fn sources(&self) -> Vec<u32> {
        self.addresses(self.source)
    }

    /// Address of each array at the destination, in the order of the transfer.
    pub(super) fn destinations(&self) -> Vec<u32> {
        self.addresses(self.destination)
    }

    fn addresses(&self, side: Side) -> Vec<u32> {
        let mut addresses = Vec::with_capacity(usize::from(self.frames) * usize::from(self.arrays));
        let mut frame = side.address;
        for _frame in 0..self.frames {
            let mut array = frame;
            let mut last = frame;
            for _array in 0..self.arrays {
                addresses.push(array);
                last = array;
                array = array.wrapping_add_signed(side.array_step.into());
            }
            let from = if self.options & BY_FRAME == 0 {
                last
            } else {
                frame
            };
            frame = from.wrapping_add_signed(side.frame_step.into());
        }
        addresses
    }

    /// Bit of the completion code in `IPR`, or none if the end of the transfer
    /// is not reported.
    const fn completion(&self) -> u32 {
        if self.options & REPORTS_COMPLETION == 0 {
            0
        } else {
            1 << (self.options >> 12 & 0x1F)
        }
    }
}

/// What a write to a register sets off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Request {
    /// Start a channel for each bit.
    Start(u32),
    /// Interrupt the processor.
    Interrupt,
}

/// State of the controller.
#[derive(Debug)]
pub(super) struct DmaController {
    sets: [[u32; SET_WORDS]; CHANNELS],
    interrupting: u32,
    completed: u32,
}

impl DmaController {
    /// The controller after a reset.
    pub(super) const fn new() -> Self {
        Self {
            sets: [[0; SET_WORDS]; CHANNELS],
            interrupting: 0,
            completed: 0,
        }
    }

    /// The transfer that a channel is set up for.
    pub(super) fn transfer(&self, channel: usize) -> Option<Transfer> {
        self.sets.get(channel).copied().map(Transfer::from_words)
    }

    /// Whether a completion waits for the processor.
    const fn waits(&self) -> bool {
        self.completed & self.interrupting != 0
    }

    /// Note the end of a transfer. Tells whether it interrupts: only the first
    /// of several waiting completions does.
    pub(super) const fn complete(&mut self, transfer: &Transfer) -> bool {
        let waited = self.waits();
        self.completed |= transfer.completion();
        !waited && self.waits()
    }

    fn parameter(&mut self, offset: u32) -> Option<&mut u32> {
        let word = usize::try_from(offset.checked_sub(register::PARAMETERS)? / 4).ok()?;
        self.sets
            .get_mut(word / SET_WORDS)?
            .get_mut(word % SET_WORDS)
    }

    /// Read a register that this model keeps.
    pub(super) fn read(&mut self, offset: u32) -> Option<u32> {
        match offset {
            register::INTERRUPTING => Some(self.interrupting),
            register::COMPLETED => Some(self.completed),
            _ => self.parameter(offset).copied(),
        }
    }

    /// Write a register, if this model keeps it.
    pub(super) fn write(&mut self, offset: u32, value: u32) -> Option<Request> {
        let waited = self.waits();
        match offset {
            register::START => return Some(Request::Start(value)),
            register::EVALUATE => {
                return (waited && value & 1 != 0).then_some(Request::Interrupt);
            }
            register::SET_INTERRUPTING => self.interrupting |= value,
            register::CLEAR_INTERRUPTING => self.interrupting &= !value,
            register::CLEAR_COMPLETED => self.completed &= !value,
            _ => {
                if let Some(parameter) = self.parameter(offset) {
                    *parameter = value;
                }
            }
        }
        (!waited && self.waits()).then_some(Request::Interrupt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Completion code 13, reported.
    const OPTIONS: u32 = REPORTS_COMPLETION | 13 << 12;

    #[test]
    fn a_byte_transfer_follows_its_frames() {
        // As the firmware sends to a serial port: one byte for each event.
        let transfer = Transfer::from_words([
            OPTIONS,
            0xC000_1000,
            0x0001_0001,
            0x01D0_C000,
            0x0000_0001,
            0xFFFF,
            0x0000_0001,
            3,
        ]);
        assert_eq!(
            transfer.sources(),
            [0xC000_1000, 0xC000_1001, 0xC000_1002],
            "three bytes in a row"
        );
        assert_eq!(transfer.destination(), 0x01D0_C000, "the port");
        assert_eq!(transfer.destinations(), [0x01D0_C000; 3], "always the port");
        assert_eq!(transfer.array_bytes(), 1, "one byte at a time");
        assert_eq!(transfer.completion(), 1 << 13, "completion code");
    }

    #[test]
    fn the_next_frame_starts_from_the_last_array_or_from_the_first() {
        // Two frames of two arrays. Arrays are 10 bytes apart, and the next
        // frame is 5 bytes back.
        let words = [0, 100, 0x0002_0002, 0, 10, 0xFFFF, 0xFFFB, 2];
        let by_event = Transfer::from_words(words);
        assert_eq!(by_event.sources(), [100, 110, 105, 115], "from the last");
        let by_frame = Transfer {
            options: BY_FRAME,
            ..by_event
        };
        assert_eq!(by_frame.sources(), [100, 110, 95, 105], "from the first");
        assert_eq!(by_frame.completion(), 0, "its end is not reported");
    }

    #[test]
    fn a_channel_starts_with_the_parameters_that_were_written() -> Result<(), String> {
        let mut controller = DmaController::new();
        let set = register::PARAMETERS + 32 * 13;
        assert_eq!(controller.write(set, OPTIONS), None, "nothing starts");
        assert_eq!(controller.write(set + 0x1C, 4), None, "nothing starts");
        assert_eq!(controller.read(set), Some(OPTIONS), "read back");
        assert_eq!(
            controller.write(register::START, 1 << 13),
            Some(Request::Start(1 << 13)),
            "start"
        );
        let transfer = controller.transfer(13).ok_or("no channel 13")?;
        assert_eq!(transfer.frames, 4, "frames");
        assert_eq!(controller.transfer(32), None, "there are 32 channels");
        assert_eq!(controller.read(0x2030), None, "a register without a model");
        Ok(())
    }

    /// A controller whose channel 13 has the completion code 13.
    fn controller_and_transfer() -> Result<(DmaController, Transfer), String> {
        let mut controller = DmaController::new();
        let _request = controller.write(register::PARAMETERS + 32 * 13, OPTIONS);
        let transfer = controller.transfer(13).ok_or("no channel 13")?;
        Ok((controller, transfer))
    }

    #[test]
    fn only_the_first_waiting_completion_interrupts() -> Result<(), String> {
        let (mut controller, transfer) = controller_and_transfer()?;
        assert!(!controller.complete(&transfer), "not enabled");
        assert_eq!(controller.read(register::COMPLETED), Some(1 << 13), "noted");
        assert_eq!(
            controller.write(register::SET_INTERRUPTING, 1 << 13),
            Some(Request::Interrupt),
            "enabled while it waits"
        );
        assert!(!controller.complete(&transfer), "one waits already");
        let cleared = controller.write(register::CLEAR_COMPLETED, 1 << 13);
        assert_eq!(cleared, None, "nothing waits");
        assert!(controller.complete(&transfer), "the first one again");
        let _request = controller.write(register::CLEAR_INTERRUPTING, 1 << 13);
        assert_eq!(controller.read(register::INTERRUPTING), Some(0), "off");
        Ok(())
    }

    #[test]
    fn a_completion_that_still_waits_interrupts_when_asked() -> Result<(), String> {
        let (mut controller, transfer) = controller_and_transfer()?;
        let _request = controller.write(register::SET_INTERRUPTING, 1 << 13);
        assert_eq!(controller.write(register::EVALUATE, 1), None, "none waits");
        assert!(controller.complete(&transfer), "the interrupt");
        assert_eq!(
            controller.write(register::EVALUATE, 1),
            Some(Request::Interrupt),
            "another interrupt for the same completion"
        );
        assert_eq!(controller.write(register::EVALUATE, 0), None, "not asked");
        let _request = controller.write(register::CLEAR_COMPLETED, 1 << 13);
        assert_eq!(controller.write(register::EVALUATE, 1), None, "cleared");
        Ok(())
    }
}
