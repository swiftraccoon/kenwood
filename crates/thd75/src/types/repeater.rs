//! Repeater settings: offset, automatic offset and the 1750 Hz tone. The module
//! holds no types.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 140 | repeater offset, 0 to 29.95 MHz in steps of 50 kHz | | 600 kHz at 144 MHz, 5 MHz at 430 MHz |
//! | 141 | automatic offset | `radio.AutoOffset` | on |
//! | 142 | what `[CALL]` does, [`RepeaterCallKey`](crate::types::RepeaterCallKey) | `radio.CallKey` | call channel (TH-D75A), 1750 Hz tone (TH-D75E) |
//! | 143 | whether the radio goes on transmitting for 2 seconds, without the tone, after the key for the 1750 Hz tone | `radio.TxHold1750Hz` | off |
//!
//! Repeaters in Europe open at the 1750 Hz tone.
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
