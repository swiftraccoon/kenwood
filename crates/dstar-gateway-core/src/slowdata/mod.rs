//! Slow data: the three bytes beside the voice of every frame.
//!
//! Frame 0 of a superframe carries the synchronization pattern in their place.
//! The other twenty frames form ten blocks of six bytes, a type byte and five
//! bytes of payload: the first half of a [`SlowDataBlock`] is in a frame with
//! an odd number, the second in the next one. The bytes are scrambled on the
//! wire.
//!
//! [`SlowDataCollector`] reads a received stream and returns [`SlowData`]: text
//! messages, lines of GPS data, repeated headers.
//! [`SlowDataTextMessage::blocks`] and [`GpsLine::blocks`] give the blocks for
//! a transmission. Put the four blocks of a message into one superframe, and
//! begin GPS data in another one. A TM-D750 with firmware 1.03 ignores a
//! message that goes on in the next superframe, and GPS data behind a message
//! in the same one.
//!
//! References: `ircDDBGateway/Common/DStarDefines.h:85-92, 111-113`,
//! `ircDDBGateway/Common/SlowDataEncoder.cpp`,
//! `ircDDBGateway/Common/TextCollector.cpp`,
//! `ircDDBGateway/Common/APRSCollector.cpp`.

pub use block::{SlowDataBlock, SlowDataBlockKind};
pub use collector::{SlowData, SlowDataCollector};
pub use error::SlowDataError;
pub use gps::{GpsLine, GpsLineError};
pub use scrambler::{descramble, scramble};
pub use text::SlowDataTextMessage;

use crate::types::FrameSequence;
use crate::voice::{DSTAR_NULL_SLOW_DATA_BYTES, DSTAR_SYNC_BYTES};

mod block;
mod collector;
mod error;
mod gps;
mod scrambler;
mod text;

/// The slow data of a frame when there is nothing to send: the synchronization
/// pattern in frame 0, scrambled filler in every other one.
///
/// ```
/// use dstar_gateway_core::{FrameSequence, slowdata};
///
/// let start = FrameSequence::ZERO;
/// assert_eq!(slowdata::filler(start), [0x55, 0x2D, 0x16]);
/// assert_eq!(slowdata::filler(start.next()), [0x16, 0x29, 0xF5]);
/// ```
#[must_use]
pub const fn filler(sequence: FrameSequence) -> [u8; 3] {
    if sequence.get() == 0 {
        DSTAR_SYNC_BYTES
    } else {
        DSTAR_NULL_SLOW_DATA_BYTES
    }
}
