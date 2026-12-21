//! The two timers that the firmware reads: `Timer64P2`, whose compare
//! registers time everything that the unit does, and the 64-bit `Timer64P3`.
//! Both count from power-up at the same rate and are never stopped.

/// Registers as offsets from a timer's base address.
mod register {
    /// `TIM12`: the count, or its lower half.
    pub(super) const COUNT: u32 = 0x10;
    /// `TIM34`: the upper half of a 64-bit count.
    pub(super) const COUNT_HIGH: u32 = 0x14;
    /// `PRD12`: the last count before the timer starts over.
    pub(super) const PERIOD: u32 = 0x18;
    /// `CMP0`: the first of eight compare registers.
    pub(super) const COMPARE: u32 = 0x60;
}

/// `Timer64P2`: a 32-bit count with a period and eight compare registers.
#[derive(Debug, Default)]
pub(super) struct CompareTimer {
    period: u32,
    compare: [u32; 8],
    /// The compare registers have been looked at up to this time.
    seen: u64,
}

impl CompareTimer {
    /// Counts from one start of the timer to the next.
    fn cycle(&self) -> u64 {
        u64::from(self.period) + 1
    }

    /// Read a register that this model keeps.
    pub(super) fn read(&self, offset: u32, now: u64) -> Option<u32> {
        match offset {
            register::COUNT => u32::try_from(now % self.cycle()).ok(),
            register::PERIOD => Some(self.period),
            _ => self.compare.get(compare_number(offset)?).copied(),
        }
    }

    /// Write a register, if this model keeps it.
    pub(super) fn write(&mut self, offset: u32, value: u32) {
        if offset == register::PERIOD {
            self.period = value;
        } else if let Some(register) =
            compare_number(offset).and_then(|number| self.compare.get_mut(number))
        {
            *register = value;
        }
    }

    /// The compare registers that the count has met since the last call.
    pub(super) fn met(&mut self, now: u64) -> impl Iterator<Item = u8> + use<> {
        let last = std::mem::replace(&mut self.seen, now);
        let next = self.compare.map(|value| self.next_match(value, last));
        (0..8).zip(next).filter_map(move |(register, next)| {
            next.is_some_and(|next| next <= now).then_some(register)
        })
    }

    /// When the count will next meet a compare register.
    pub(super) fn next(&self) -> Option<u64> {
        self.compare
            .iter()
            .filter_map(|value| self.next_match(*value, self.seen))
            .min()
    }

    /// First time after `from` at which the count is `value`.
    fn next_match(&self, value: u32, from: u64) -> Option<u64> {
        // The hardware does not report that the count is zero.
        if value == 0 || value > self.period {
            return None;
        }
        let cycle = self.cycle();
        let ahead = (u64::from(value) + cycle - from % cycle) % cycle;
        Some(from + if ahead == 0 { cycle } else { ahead })
    }
}

/// Number of the compare register at `offset`.
fn compare_number(offset: u32) -> Option<usize> {
    offset
        .checked_sub(register::COMPARE)
        .and_then(|bytes| usize::try_from(bytes / 4).ok())
}

/// `Timer64P3`: a 64-bit count, read in two halves.
#[derive(Debug, Default)]
pub(super) struct LongTimer {
    /// The upper half that belongs to the lower half read last.
    high: u32,
}

impl LongTimer {
    /// Read a register that this model keeps. Reading the lower half keeps the
    /// upper half for the next read, as the hardware does.
    pub(super) const fn read(&mut self, offset: u32, now: u64) -> Option<u32> {
        let [b0, b1, b2, b3, b4, b5, b6, b7] = now.to_le_bytes();
        match offset {
            register::COUNT => {
                self.high = u32::from_le_bytes([b4, b5, b6, b7]);
                Some(u32::from_le_bytes([b0, b1, b2, b3]))
            }
            register::COUNT_HIGH => Some(self.high),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A timer that starts over after `period`, with compare registers 0 and 2
    /// set and all others out of reach.
    fn timer(period: u32, first: u32, third: u32) -> CompareTimer {
        let mut timer = CompareTimer::default();
        timer.write(register::PERIOD, period);
        for number in 0..8 {
            timer.write(register::COMPARE + 4 * number, u32::MAX);
        }
        timer.write(register::COMPARE, first);
        timer.write(register::COMPARE + 8, third);
        timer
    }

    #[test]
    fn the_count_starts_over_after_the_period() {
        let timer = timer(99, 0, 0);
        assert_eq!(timer.read(register::COUNT, 99), Some(99), "last count");
        assert_eq!(timer.read(register::COUNT, 100), Some(0), "over again");
        assert_eq!(timer.read(register::COUNT, 250), Some(50), "third round");
        assert_eq!(timer.read(register::PERIOD, 0), Some(99), "the period");
        assert_eq!(timer.read(0x20, 0), None, "a register without a model");
    }

    #[test]
    fn a_compare_register_is_met_once_in_each_round() {
        let mut timer = timer(99, 10, 60);
        assert_eq!(timer.next(), Some(10), "the first is ahead");
        assert_eq!(timer.met(9).count(), 0, "not yet");
        assert_eq!(timer.met(10).collect::<Vec<_>>(), [0], "met");
        assert_eq!(timer.met(59).count(), 0, "once only");
        assert_eq!(timer.next(), Some(60), "the third is ahead");
        assert_eq!(timer.met(110).collect::<Vec<_>>(), [0, 2], "both");
        assert_eq!(timer.next(), Some(160), "next round");
    }

    #[test]
    fn zero_and_values_beyond_the_period_are_never_met() {
        let mut timer = timer(99, 100, 0);
        assert_eq!(timer.next(), None, "out of reach");
        assert_eq!(timer.met(1_000).count(), 0, "never");
        timer.write(register::COMPARE, 99);
        assert_eq!(timer.next(), Some(1_099), "the last count is in reach");
        assert_eq!(timer.read(register::COMPARE, 0), Some(99), "read back");
        assert_eq!(timer.read(register::COMPARE + 32, 0), None, "eight only");
    }

    #[test]
    fn both_halves_of_a_long_count_belong_together() {
        let mut timer = LongTimer::default();
        assert_eq!(
            timer.read(register::COUNT, 0x1_FFFF_FFFF),
            Some(u32::MAX),
            "lower half"
        );
        assert_eq!(
            timer.read(register::COUNT_HIGH, 0x2_0000_0001),
            Some(1),
            "upper half of the same moment"
        );
        assert_eq!(timer.read(register::PERIOD, 0), None, "no model");
    }
}
