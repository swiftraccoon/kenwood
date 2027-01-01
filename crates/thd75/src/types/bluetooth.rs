//! What the Bluetooth of the radio offers. The module holds no types.
//!
//! The radio has Bluetooth 3.0, class 2, with two profiles:
//!
//! | Profile | UUID | RFCOMM channel | Use |
//! |---------|------|----------------|-----|
//! | Headset (HSP) | `0x1112` | 1 | sound; PTT stays at the radio |
//! | Serial port (SPP) | `0x1101` | 2 | CAT commands, KISS, programming, Reflector Terminal Mode |
//!
//! There is no Bluetooth LE service for control (firmware `1.03.AZM`).
//! [`crate::transport`] opens the serial port. Linux pairs while it connects;
//! on macOS the radio must be paired already.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 930 | Bluetooth | `radio.BluetoothOnOff` | off |
//! | 931 | connect to a device of the list | | |
//! | 932 | search for a headset and pair it | | |
//! | 933 | disconnect | | |
//! | 934 | pairing with a computer, for 60 seconds | | |
//! | 935 | name of the radio, up to 19 characters | `radio.BluetoothDeviceName` | |
//! | 936 | connect again after power-on; never to a computer | `radio.BluetoothAutoConnect` | on |
//!
//! - The answer `BT 1` says that Bluetooth is on, not that a computer is
//!   connected. [`Radio::identify`](crate::Radio::identify) checks the
//!   connection.
//! - Data runs at up to 128 kbit/s, over USB at up to 12 Mbit/s.
//! - A computer with Bluetooth 2.0 or older asks for a PIN: `0000`.
//! - A headset gets sound up to 4 kHz, so broadcast FM sounds different. Its
//!   volume is set at the headset; `[VOL]` has no effect.
