//! Voice frames.
//!
//! A frame is 20 ms of voice in nine bytes, and three bytes of slow data. 21
//! frames are a superframe, which lasts 420 ms. The first one has
//! [`DSTAR_SYNC_BYTES`] in place of slow data (JARL D-STAR specification).

use crate::bytes::joined;

/// The voice bytes of a silent frame.
///
/// `MMDVMHost/DStarDefines.h:44` (`NULL_AMBE_DATA_BYTES`).
pub const AMBE_SILENCE: [u8; 9] = [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8];

/// What the first frame of a superframe has in place of slow data. A modem
/// finds the start of a superframe with it.
///
/// `MMDVMHost/DStarDefines.h:73` (`DSTAR_SYNC_BYTES`) and `:34`
/// (`DSTAR_NULL_SLOW_SYNC_BYTES`).
pub const DSTAR_SYNC_BYTES: [u8; 3] = [0x55, 0x2D, 0x16];

/// The slow data of a frame that has none: `66 66 66`, scrambled.
///
/// `MMDVMHost/DStarDefines.h:36` (`DSTAR_NULL_SLOW_DATA_BYTES`).
pub const DSTAR_NULL_SLOW_DATA_BYTES: [u8; 3] = [0x16, 0x29, 0xF5];

/// 20 ms of voice with its slow data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceFrame {
    /// The voice, compressed with the codec AMBE 3600x2400.
    pub ambe: [u8; 9],
    /// The slow data as they are sent, scrambled.
    /// [`SlowDataCollector`](crate::SlowDataCollector) reads them.
    pub slow_data: [u8; 3],
}

impl VoiceFrame {
    /// Reads a frame as modems and reflectors send it: nine bytes of voice, then
    /// three of slow data.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 12]) -> Self {
        let [a0, a1, a2, a3, a4, a5, a6, a7, a8, s0, s1, s2] = bytes;
        Self {
            ambe: [a0, a1, a2, a3, a4, a5, a6, a7, a8],
            slow_data: [s0, s1, s2],
        }
    }

    /// The bytes that [`Self::from_bytes`] reads.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; 12] {
        joined(&[&self.ambe, &self.slow_data])
    }

    /// A silent frame with [`DSTAR_SYNC_BYTES`] in place of slow data.
    #[must_use]
    pub const fn silence() -> Self {
        Self {
            ambe: AMBE_SILENCE,
            slow_data: DSTAR_SYNC_BYTES,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambe_silence_is_nine_bytes() {
        assert_eq!(AMBE_SILENCE.len(), 9);
    }

    #[test]
    fn ambe_silence_matches_mmdvmhost() {
        // MMDVMHost/DStarDefines.h:44
        assert_eq!(
            AMBE_SILENCE,
            [0x9E, 0x8D, 0x32, 0x88, 0x26, 0x1A, 0x3F, 0x61, 0xE8]
        );
    }

    #[test]
    fn dstar_sync_bytes_match_mmdvmhost() {
        // MMDVMHost/DStarDefines.h:73
        assert_eq!(DSTAR_SYNC_BYTES, [0x55, 0x2D, 0x16]);
    }

    #[test]
    fn dstar_null_slow_data_bytes_match_mmdvmhost() {
        // MMDVMHost/DStarDefines.h:36
        assert_eq!(DSTAR_NULL_SLOW_DATA_BYTES, [0x16, 0x29, 0xF5]);
    }

    #[test]
    fn a_frame_is_nine_bytes_of_voice_and_three_of_slow_data() {
        let bytes = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let frame = VoiceFrame::from_bytes(bytes);
        assert_eq!(frame.ambe, [1, 2, 3, 4, 5, 6, 7, 8, 9], "voice");
        assert_eq!(frame.slow_data, [10, 11, 12], "slow data");
        assert_eq!(frame.to_bytes(), bytes, "the same bytes");
    }

    #[test]
    fn voice_frame_silence_is_ambe_silence_plus_sync() {
        let frame = VoiceFrame::silence();
        assert_eq!(frame.ambe, AMBE_SILENCE);
        assert_eq!(frame.slow_data, DSTAR_SYNC_BYTES);
    }
}
