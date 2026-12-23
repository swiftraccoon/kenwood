//! Slow data that could not be used.

use super::gps::GpsLine;

/// Received slow data that is incomplete or damaged.
///
/// [`SlowDataCollector`](super::SlowDataCollector) drops it and reads on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SlowDataError {
    /// Voice frames are missing within a GPS line.
    #[error("GPS line dropped: {missing} voice frames are missing in it")]
    GpsGap {
        /// Number of missing frames, 1 through 17.
        missing: u8,
    },
    /// A GPS line holds a byte that is not printable ASCII.
    #[error("GPS line dropped: byte {byte:#04x} is not printable ASCII")]
    GpsByte {
        /// The byte.
        byte: u8,
    },
    /// A GPS line is longer than [`GpsLine::MAX_LEN`].
    #[error("GPS line dropped: it is longer than {} bytes", GpsLine::MAX_LEN)]
    GpsTooLong,
    /// The checksum of a repeated header is wrong.
    #[error("repeated header dropped: its checksum is {on_wire:#06x}, not {computed:#06x}")]
    HeaderChecksum {
        /// Checksum in the header.
        on_wire: u16,
        /// Checksum of its other bytes.
        computed: u16,
    },
}
