//! Fields that the records of several lists have.

use crate::error::ValidationError;
use crate::types::{ClockComponents, RealTimeClock};

/// The `N` bytes of `record` from `start` on.
pub(super) fn field<const N: usize>(record: &[u8], start: usize) -> [u8; N] {
    record
        .get(start..start + N)
        .and_then(|bytes| bytes.try_into().ok())
        .unwrap_or_else(|| unreachable!("a record has all of its fields"))
}

/// Put `value` into `record` from `start` on.
pub(super) fn put(record: &mut [u8], start: usize, value: &[u8]) {
    record
        .get_mut(start..start + value.len())
        .unwrap_or_else(|| unreachable!("a record has all of its fields"))
        .copy_from_slice(value);
}

/// The time in six bytes: the year since 2000, month, day, hour, minute,
/// second.
pub(super) fn clock(time: [u8; 6]) -> Result<RealTimeClock, ValidationError> {
    let [year, month, day, hour, minute, second] = time;
    RealTimeClock::new(ClockComponents {
        year: 2000 + u16::from(year),
        month,
        day,
        hour,
        minute,
        second,
    })
}

/// The six bytes of `time`.
pub(super) fn clock_bytes(time: RealTimeClock) -> [u8; 6] {
    let ClockComponents {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = time.components();
    let year = u8::try_from(year - 2000).unwrap_or_else(|_| unreachable!("2099 is the last year"));
    [year, month, day, hour, minute, second]
}
