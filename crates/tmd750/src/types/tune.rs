//! Where a band or a channel transmits, and its tones.

use crate::types::{DcsCode, Frequency, OffsetFrequency, ToneCode};

/// How a band or a channel selects its transmit frequency before Reverse is
/// applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelTransmit {
    /// Receive and transmit on the same frequency, with zero offset.
    Simplex,
    /// Transmit above the receive frequency by this offset.
    Plus(OffsetFrequency),
    /// Transmit below the receive frequency by this offset.
    Minus(OffsetFrequency),
    /// Use an independent transmit frequency, with no shift.
    Split(Frequency),
}

/// The active analog signaling and the codes it uses. Other codes are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelTone {
    /// No signaling.
    Off,
    /// Send a tone.
    Tone(ToneCode),
    /// Send and require the same tone.
    Ctcss(ToneCode),
    /// Send and require the same DCS code.
    Dcs(DcsCode),
    /// Send DCS and require no code.
    DcsOff(DcsCode),
    /// Send a tone and require DCS.
    ToneDcs(ToneCode, DcsCode),
    /// Send DCS and require a tone.
    DcsCtcss(DcsCode, ToneCode),
    /// Send one tone and require another.
    ToneCtcss(ToneCode, ToneCode),
}
