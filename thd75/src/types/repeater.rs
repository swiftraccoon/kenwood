//! Repeater settings: offset, automatic offset and the 1750 Hz tone.
//!
//! | Menu | Setting |
//! |------|---------|
//! | 140 | repeater offset, 0 to 29.95 MHz in steps of 50 kHz; in a new radio 600 kHz at 144 MHz and 5 MHz at 430 MHz |
//! | 141 | automatic offset; default on |
//! | 142 | what `[CALL]` does, see [`RepeaterCallKey`](crate::types::RepeaterCallKey) |
//! | 143 | TX hold for the 1750 Hz tone, see [`ToneBurstHold`] |
//!
//! `[F]`, `[REV]` changes the direction of the offset, see
//! [`ShiftDirection`](crate::types::ShiftDirection). The radio does not
//! transmit if the transmit frequency would be out of range.
//!
//! `[REV]` exchanges the receive and the transmit frequency, to hear the other
//! station directly; the display then shows `R`. It has no effect if one of the
//! two would be out of range. The automatic offset does not work meanwhile.
//!
//! # Automatic offset
//!
//! The radio chooses the offset by the frequency and switches the tone on. The
//! TH-D75A follows this table:
//!
//! | MHz | Offset |
//! |-----|--------|
//! | 145.100-145.499 | -600 kHz |
//! | 146.000-146.399 | +600 kHz |
//! | 146.600-146.999 | -600 kHz |
//! | 147.000-147.399 | +600 kHz |
//! | 147.600-147.999 | -600 kHz |
//! | 223.920-224.999 | -1.6 MHz |
//! | 442.000-444.999 | +5 MHz |
//! | 447.000-449.999 | -5 MHz |
//! | all others | none |
//!
//! The TH-D75E has an offset of -600 kHz at 145.600-145.799 MHz and none
//! elsewhere.

use super::Frequency;

/// Repeater settings as one value: Menus 140, 141 and 143.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepeaterSettings {
    /// Distance between the receive and the transmit frequency (Menu 140).
    pub offset_frequency: Frequency,
    /// Whether the radio chooses the offset by the frequency (Menu 141).
    pub auto_offset: bool,
    /// What happens after the 1750 Hz tone (Menu 143).
    pub tone_burst_1750hz: ToneBurstHold,
}

/// Whether the radio goes on transmitting after the key for the 1750 Hz tone
/// (Menu 143, default off).
///
/// Repeaters in Europe open at this tone. Menu 142 puts it on `[CALL]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToneBurstHold {
    /// The transmission ends when the key is released.
    Off,
    /// The transmission goes on for 2 seconds, without the tone.
    Hold,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeater_settings_require_an_explicit_band_offset() {
        let settings = RepeaterSettings {
            offset_frequency: Frequency::new(600_000),
            auto_offset: true,
            tone_burst_1750hz: ToneBurstHold::Off,
        };
        assert_eq!(settings.offset_frequency, Frequency::new(600_000));
        assert!(settings.auto_offset);
        assert_eq!(settings.tone_burst_1750hz, ToneBurstHold::Off);
    }

    #[test]
    fn repeater_settings_uhf_offset() {
        let settings = RepeaterSettings {
            offset_frequency: Frequency::new(5_000_000),
            auto_offset: false,
            tone_burst_1750hz: ToneBurstHold::Hold,
        };
        assert_eq!(settings.offset_frequency, Frequency::new(5_000_000));
        assert!(!settings.auto_offset);
        assert_eq!(settings.tone_burst_1750hz, ToneBurstHold::Hold);
    }
}
