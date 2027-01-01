//! The four voice messages of the radio. The module holds no types.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 310 | list of the messages, to record, play and clear them | | |
//! | 311 | whether the speaker plays a message while the radio sends it | `radio.TxMonitor` | on |
//! | 312 | message that answers a D-STAR call by itself: none, or 1 to 4 | | none |
//!
//! Message 1 holds 30 seconds, the others 15 seconds each. A message has a name
//! of up to 8 characters. The radio can repeat it after a pause of 0 to 60
//! seconds.
//!
//! This library does not read or write the messages.
