//! The broadcast FM receiver, 76.0 to 108.0 MHz in steps of 50 or 100 kHz. The
//! module holds no types.
//!
//! There are two ways to hear a station:
//!
//! - Band B in the mode WFM, tuned to 76-108 MHz.
//! - FM radio mode. It runs beside the two bands, APRS and D-STAR, and is
//!   silent while a band receives and for the time in Menu 701 after that.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 700 | FM radio mode | `radio.FmRadioMode` | off |
//! | 701 | 1 to 10 seconds, [`AutoMuteReturnDelay`](crate::types::AutoMuteReturnDelay) | `radio.AutoMuteRetTime` | 3 |
//! | 710 | ten station memories, FM0 to FM9, each with a frequency and a name of up to 8 characters | | |
//!
//! [`Radio::get_fm_radio`](crate::Radio::get_fm_radio) reads whether FM radio
//! mode is on. The radio answers `N` when the command `FR` tries to switch it,
//! so write the setting with
//! [`Radio::apply_menu_patches`](crate::Radio::apply_menu_patches). This
//! library does not read or write the station memories.
//!
//! FM radio mode cannot be switched on while Band B is in the range LF/MF, HF,
//! 50 or FMBC, or while priority scan, the weather alert or the IF or Detect
//! output is on. While it is on, Menus 105, 134, 200, 203, 204, 210 and 220 are
//! blocked, and the display shows `WFM`.
//!
//! At the radio, `[ENT]` and the number keys enter a frequency, `[MODE]`
//! changes between tuning and the station memories (if there are any), and
//! `[A/B]` searches for the next station and then shows `<<Tuned>>`. Menu 181
//! has a setting of its own for the LED.
