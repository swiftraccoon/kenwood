//! Remote control of another Kenwood transceiver by radio, with the TH-D75A
//! only.
//!
//! The TH-D75A sends DTMF tones to a mobile transceiver that has the function
//! Remote Control and the same secret code (Menu 946). In the United States,
//! the FCC allows such codes in the 440 MHz band only.
//!
//! | Menu | Setting | Name |
//! |------|---------|------|
//! | 946 | secret code, three digits | `radio.RemoteContorolCode`, spelled so |
//!
//! The tones are `AXXX#YA#`: `XXX` is the secret code, `Y` one of these
//! commands:
//!
//! | Y | Name on the display | What the other radio does |
//! |---|---------------------|---------------------------|
//! | 0 | LOW | changes its transmit power |
//! | 1 | On | DCS on, reverse on, tone alert on |
//! | 2 | TONE On | tone on |
//! | 3 | CTCSS On | CTCSS on |
//! | 4 | Off | DCS off, reverse off, tone alert off |
//! | 5 | TONE Off | tone off |
//! | 6 | CTCSS Off | CTCSS off |
//! | 7 | CALL | goes to the call channel |
//! | 8 | VFO | goes to VFO mode |
//! | 9 | MR | goes to memory mode |
//! | A | Freq. Enter | takes a frequency or channel number |
//! | B | Tone Select | takes a DCS code, a tone or a CTCSS tone |
//! | C | REPEATER On | repeater on |
//! | D | REPEATER Off | repeater off |
//! | \* | DOWN | one step or channel down |
//! | # | UP | one step or channel up |
