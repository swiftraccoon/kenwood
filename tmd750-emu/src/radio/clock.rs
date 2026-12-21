//! The unit's time, and the points at which the processor has to stop.

/// Counts that one block of instructions without a branch takes.
const BLOCK_COUNTS: u64 = 1;
/// Counts that one access to a device takes on top.
const ACCESS_COUNTS: u64 = 2;

/// Every register of the processor, for a comparison.
pub(super) type State = [u64; 17];

/// What the processor does at the start of a block of instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// It goes on.
    Run,
    /// It stops: the time has come.
    Stop,
    /// It has come back to the place that is watched. If its registers are
    /// also the same, the program only waits.
    Returned,
}

/// A place at which the program may be waiting.
#[derive(Debug)]
struct Watch {
    address: u64,
    state: State,
    /// The program has left the place.
    left: bool,
}

/// The time since power-up, in timer counts.
#[derive(Debug, Default)]
pub(super) struct Clock {
    now: u64,
    deadline: u64,
    watch: Option<Watch>,
    /// A device was used since the place is watched, so that the program may
    /// have waited for that device.
    device_used: bool,
}

impl Clock {
    /// The time.
    pub(super) const fn now(&self) -> u64 {
        self.now
    }

    /// Let the processor run until `deadline`.
    pub(super) const fn run_until(&mut self, deadline: u64) {
        self.deadline = deadline;
    }

    /// Stop the processor at the next block.
    pub(super) const fn stop_soon(&mut self) {
        self.deadline = 0;
    }

    /// Count an access to a device.
    pub(super) const fn use_device(&mut self) {
        self.device_used = true;
        self.now += ACCESS_COUNTS;
    }

    /// Note an access to a chip that takes no time worth counting.
    pub(super) const fn use_chip(&mut self) {
        self.device_used = true;
    }

    /// Count a block of instructions that starts at `address`.
    pub(super) const fn start_block(&mut self, address: u64) -> Step {
        self.now += BLOCK_COUNTS;
        if self.now >= self.deadline {
            return Step::Stop;
        }
        match &mut self.watch {
            Some(watch) if watch.address == address && watch.left => Step::Returned,
            Some(watch) => {
                watch.left = true;
                Step::Run
            }
            None => Step::Run,
        }
    }

    /// Watch the place where the processor has stopped.
    pub(super) const fn watch(&mut self, address: u64, state: State) {
        self.device_used = false;
        self.watch = Some(Watch {
            address,
            state,
            left: false,
        });
    }

    /// End the watch. Tells whether the program has only waited: it came back
    /// in the state `state` and used no device.
    pub(super) fn only_waited(&mut self, address: u64, state: &State) -> bool {
        self.watch
            .take()
            .is_some_and(|watch| watch.address == address && watch.left && watch.state == *state)
            && !self.device_used
    }

    /// Whether `state` is the one that the watch began with.
    pub(super) fn is_watched(&self, state: &State) -> bool {
        self.watch
            .as_ref()
            .is_some_and(|watch| watch.state == *state)
    }

    /// Jump ahead while the program only waits.
    pub(super) fn skip_to(&mut self, time: u64) {
        self.now = self.now.max(time);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATE: State = [7; 17];

    #[test]
    fn blocks_and_accesses_take_time() {
        let mut clock = Clock::default();
        clock.run_until(5);
        assert_eq!(clock.start_block(0x100), Step::Run, "count 1");
        clock.use_device();
        assert_eq!(clock.now(), 3, "an access takes two counts");
        clock.use_chip();
        assert_eq!(clock.start_block(0x100), Step::Run, "count 4");
        assert_eq!(clock.start_block(0x100), Step::Stop, "count 5");
        clock.run_until(100);
        clock.stop_soon();
        assert_eq!(clock.start_block(0x100), Step::Stop, "at once");
        clock.skip_to(50);
        assert_eq!(clock.now(), 50, "ahead");
        clock.skip_to(40);
        assert_eq!(clock.now(), 50, "never back");
    }

    #[test]
    fn a_program_that_comes_back_unchanged_only_waits() {
        let mut clock = Clock::default();
        clock.run_until(1_000);
        clock.watch(0x100, STATE);
        assert_eq!(clock.start_block(0x100), Step::Run, "the place itself");
        assert_eq!(clock.start_block(0x200), Step::Run, "elsewhere");
        assert_eq!(clock.start_block(0x100), Step::Returned, "back");
        assert!(clock.is_watched(&STATE), "the same registers");
        assert!(!clock.is_watched(&[8; 17]), "others");
        assert!(clock.only_waited(0x100, &STATE), "it waits");
        assert!(!clock.only_waited(0x100, &STATE), "the watch has ended");
    }

    #[test]
    fn a_program_that_does_something_does_not_only_wait() {
        let mut clock = Clock::default();
        clock.run_until(1_000);
        clock.watch(0x100, STATE);
        assert!(!clock.only_waited(0x100, &STATE), "nothing has run");
        clock.watch(0x100, STATE);
        let _first = clock.start_block(0x100);
        assert!(!clock.only_waited(0x100, &[8; 17]), "other registers");
        clock.watch(0x100, STATE);
        let _first = clock.start_block(0x100);
        assert!(!clock.only_waited(0x104, &STATE), "another place");
        clock.watch(0x100, STATE);
        let _first = clock.start_block(0x100);
        clock.use_chip();
        assert!(!clock.only_waited(0x100, &STATE), "it asked a chip");
    }
}
