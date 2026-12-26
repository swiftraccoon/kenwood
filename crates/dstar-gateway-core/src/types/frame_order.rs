//! Order of the voice frames of a received stream.

use super::FrameSequence;

/// Frames in one superframe; the numbers 0 through 20 repeat after it.
const SUPERFRAME: u8 = 21;

/// Places behind the due frame that still count as late.
const LATE_WINDOW: u8 = 3;

/// How a received voice frame follows the frames before it.
///
/// [`FrameOrder::observe`] returns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameArrival {
    /// The frame that was due, or the first one of a stream.
    InOrder,
    /// The first frame after a gap.
    AfterGap {
        /// Frames missing before it, 1 through 17.
        missing: u8,
    },
    /// A frame up to three places behind the one that was due: it came late or
    /// a second time, and the stream has passed its place.
    Late,
}

impl FrameArrival {
    /// Longest gap, in frames, that a player fills: ten frames or 200 ms.
    pub const MAX_CONCEALED: u8 = 10;

    /// Frames missing directly before this one.
    ///
    /// Zero for a frame in order and for a late one.
    #[must_use]
    pub const fn missing(self) -> u8 {
        match self {
            Self::AfterGap { missing } => missing,
            Self::InOrder | Self::Late => 0,
        }
    }

    /// Concealment frames a player inserts before this frame.
    ///
    /// All missing frames up to [`Self::MAX_CONCEALED`], and none after a
    /// longer gap: a sound held for more than 200 ms is worse than a pause.
    #[must_use]
    pub const fn concealed(self) -> u8 {
        let missing = self.missing();
        if missing <= Self::MAX_CONCEALED {
            missing
        } else {
            0
        }
    }
}

/// Compares the numbers of a stream's received frames with the number due.
///
/// Numbers repeat after 21 frames, so a frame slightly behind and one far
/// ahead look the same. The three places behind the due frame count as late,
/// all others as a gap. A loss of 21 frames or more therefore shows as its
/// remainder, and a loss of 18 through 20 as up to three late frames.
///
/// Use one value for each stream.
///
/// ```
/// use dstar_gateway_core::{FrameArrival, FrameOrder, FrameSequence};
///
/// let mut order = FrameOrder::new();
/// let arrivals = [19, 20, 2, 1, 3].map(|number| {
///     FrameSequence::new(number).map(|sequence| order.observe(sequence))
/// });
/// assert_eq!(
///     arrivals,
///     [
///         Some(FrameArrival::InOrder),
///         Some(FrameArrival::InOrder),
///         Some(FrameArrival::AfterGap { missing: 2 }), // 0 and 1
///         Some(FrameArrival::Late),
///         Some(FrameArrival::InOrder),
///     ]
/// );
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameOrder {
    /// The number that follows the last frame not late.
    due: Option<FrameSequence>,
}

impl FrameOrder {
    /// Starts a stream. Its first frame may have any number.
    #[must_use]
    pub const fn new() -> Self {
        Self { due: None }
    }

    /// Tells how the next received frame follows the ones before it.
    ///
    /// The frame after this one becomes due, except after a late frame, which
    /// leaves the due number as it is.
    pub const fn observe(&mut self, sequence: FrameSequence) -> FrameArrival {
        let ahead = match self.due {
            Some(due) => (sequence.get() + SUPERFRAME - due.get()) % SUPERFRAME,
            None => 0,
        };
        if ahead >= SUPERFRAME - LATE_WINDOW {
            return FrameArrival::Late;
        }
        self.due = Some(sequence.next());
        if ahead == 0 {
            FrameArrival::InOrder
        } else {
            FrameArrival::AfterGap { missing: ahead }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameArrival, FrameOrder};
    use crate::types::FrameSequence;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn frame(number: u8) -> Result<FrameSequence, &'static str> {
        FrameSequence::new(number).ok_or("a frame has a number from 0 to 20")
    }

    /// Order of a stream in which `due` is the next number.
    fn due(due: u8) -> Result<FrameOrder, Box<dyn std::error::Error>> {
        let mut order = FrameOrder::new();
        let previous = frame((due + 20) % 21)?;
        assert_eq!(
            order.observe(previous),
            FrameArrival::InOrder,
            "a stream may start at any number"
        );
        Ok(order)
    }

    #[test]
    fn every_distance_from_the_due_frame_has_one_class() -> TestResult {
        for due_number in 0..21_u8 {
            for ahead in 0..21_u8 {
                let expected = match ahead {
                    0 => FrameArrival::InOrder,
                    1..=17 => FrameArrival::AfterGap { missing: ahead },
                    _ => FrameArrival::Late,
                };
                let received = frame((due_number + ahead) % 21)?;
                assert_eq!(
                    due(due_number)?.observe(received),
                    expected,
                    "{received} received while {due_number} is due"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_late_frame_leaves_the_due_number() -> TestResult {
        let mut order = due(5)?;
        for late in [4, 4, 2] {
            assert_eq!(
                order.observe(frame(late)?),
                FrameArrival::Late,
                "{late} came after its successors"
            );
        }
        assert_eq!(
            order.observe(frame(5)?),
            FrameArrival::InOrder,
            "the due frame follows the late ones"
        );
        Ok(())
    }

    #[test]
    fn a_frame_after_a_gap_makes_its_successor_due() -> TestResult {
        let mut order = due(19)?;
        assert_eq!(
            order.observe(frame(1)?),
            FrameArrival::AfterGap { missing: 3 },
            "19, 20 and 0 are missing"
        );
        assert_eq!(
            order.observe(frame(2)?),
            FrameArrival::InOrder,
            "the stream continues behind the gap"
        );
        Ok(())
    }

    #[test]
    fn players_fill_gaps_of_up_to_ten_frames() {
        let concealed = |missing| FrameArrival::AfterGap { missing }.concealed();
        assert_eq!(concealed(1), 1, "one frame");
        assert_eq!(concealed(10), 10, "the longest gap that is filled");
        assert_eq!(concealed(11), 0, "a longer gap stays silent");
        assert_eq!(concealed(17), 0, "the longest gap");
        for arrival in [FrameArrival::InOrder, FrameArrival::Late] {
            assert_eq!(
                (arrival.missing(), arrival.concealed()),
                (0, 0),
                "no frame is missing before {arrival:?}"
            );
        }
    }
}
