//! DTMF settings, and the memories for DTMF and `EchoLink`.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 160 | length of a tone, [`DtmfToneDuration`](crate::types::DtmfToneDuration) | `radio.DtmfSpeed` | 100 ms |
//! | 161 | length of a pause, [`DtmfPause`] | `radio.DtmfPauseTime` | 500 ms |
//! | 162 | TX hold: the radio goes on transmitting for 2 seconds after a DTMF key | `radio.DtmfTxHold` | off |
//! | 163 | ten memories, each with a name of up to 16 characters and up to 16 digits | | |
//! | 164 | ten `EchoLink` memories, each with a name of up to 8 characters and a code of up to 8 digits | | |
//! | 961 | whether the DTMF keys are locked while `[PTT]` is pressed | `radio.DtmfKeys` | off |
//!
//! The digits are `0` to `9`, `A` to `D`, `*` and `#`. This library does not
//! read or write the memories of Menus 163 and 164.
//!
//! To send digits, press `[PTT]` and then the number keys. To send a memory,
//! press `[PTT]`, then `[ENT]`, choose the memory and press `[ENT]` again.
//!
//! # `EchoLink`
//!
//! `EchoLink` connects radio stations through the internet; DTMF tones to a
//! repeater control it. Its memories hold no frequency, tone or power.
//!
//! | Memory holds | The radio can send |
//! |--------------|--------------------|
//! | a code, such as a node number | the code |
//! | only a name | the callsign as digits, with `C` before it and `#` after it ("Connect by Call") |
//!
//! "Query by Call" sends the callsign as digits with `07` before it.

/// Length of a pause in a dialed number (Menu 161, default 500 ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DtmfPause {
    /// 100 ms.
    Ms100,
    /// 250 ms.
    Ms250,
    /// 500 ms.
    Ms500,
    /// 750 ms.
    Ms750,
    /// 1000 ms.
    Ms1000,
    /// 1500 ms.
    Ms1500,
    /// 2000 ms.
    Ms2000,
}

impl DtmfPause {
    /// All lengths, in the order of their stored numbers 0 to 6.
    pub const ALL: [Self; 7] = [
        Self::Ms100,
        Self::Ms250,
        Self::Ms500,
        Self::Ms750,
        Self::Ms1000,
        Self::Ms1500,
        Self::Ms2000,
    ];
}
