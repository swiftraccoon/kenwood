# mmdvm-core

Reads and writes the frames of the MMDVM protocol, with which a computer
controls a modem for D-STAR, DMR and other digital voice modes. It also reads
the version, the status and the refusals that a modem sends. No I/O, no clock
and no session.

Depend on this crate for the frames, and on [`mmdvm`] for a session with a
modem.

[`mmdvm`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/mmdvm

## Start

```toml
[dependencies]
mmdvm-core = { git = "https://github.com/swiftraccoon/kenwood" }
```

Write a command, and take the replies out of the bytes that the modem sends:

```rust
use mmdvm_core::{Command, FrameReader, MmdvmFrame};

let command = MmdvmFrame::new(Command::GET_VERSION);
assert_eq!(command.to_bytes(), [0xE0, 3, 0x00]);

// One reply and the beginning of the next one.
let mut reader = FrameReader::new();
reader.push(&[0xE0, 4, 0x70, 0x02, 0xE0, 13]);
let reply = reader.next_frame().ok_or("incomplete")??;
assert_eq!(reply.command(), Command::ACK);
assert_eq!(reply.payload(), [Command::SET_CONFIG.get()]);
assert!(reader.next_frame().is_none()); // push more bytes first
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Version

The reply to `Command::GET_VERSION` tells which modem it is and which layout its
status has. With version 2 of the protocol it also lists the modes that the
modem offers.

```rust
use mmdvm_core::{HwType, ProtocolVersion, VersionResponse};

let payload = b"\x01MMDVM 20200101 (D-STAR)\0";
let version = VersionResponse::parse(payload)?;
assert_eq!(version.protocol(), ProtocolVersion::V1);
assert_eq!(version.description(), "MMDVM 20200101 (D-STAR)");
assert_eq!(HwType::from_description(version.description()), HwType::Mmdvm);
# Ok::<(), mmdvm_core::MmdvmError>(())
```

## Status

The reply to `Command::GET_STATUS` has the mode, the state of the transmitter
and the receiver, and the free space in the transmit buffer of each mode. Send a
frame of voice only while there is space for it.

```rust
use mmdvm_core::{ModemMode, ModemStatus};

let payload = [1, 0x41, 0, 12, 0, 0, 0, 0, 0, 0, 0, 0];
let status = ModemStatus::parse_v2(&payload)?; // `parse_v1` for version 1
assert_eq!(status.mode, ModemMode::Dstar);
assert!(status.flags.tx());
assert_eq!(status.dstar_space, 12);
# Ok::<(), mmdvm_core::MmdvmError>(())
```

## Refusals

A modem answers a command that it does not carry out with `Command::NAK`, the
command and a reason:

```rust
use mmdvm_core::{Command, MmdvmFrame, NakReason};

let received = [0xE0, 5, 0x7F, 0x11, 5];
let (reply, _) = MmdvmFrame::from_bytes(&received)?.ok_or("incomplete")?;
if reply.command() == Command::NAK && let [command, reason] = *reply.payload() {
    assert_eq!(Command::from(command), Command::DSTAR_DATA);
    assert_eq!(NakReason::from(reason), NakReason::QueueOrStateRejected);
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Limits

- D-STAR is the only mode that this workspace uses with a modem. The commands
  and modes of DMR, YSF, P25, NXDN, POCSAG and FM were not tried with one.
- The crate does not look into the payload of other commands and replies.
  `mmdvm` builds the configuration of a modem, and [`dstar-gateway-core`] has
  the headers and the voice frames of D-STAR.
- The API is experimental and changes without notice.

[`dstar-gateway-core`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-gateway-core

## Sources

| Subject | Source |
| --- | --- |
| frames, commands, version, status | [`MMDVMHost/Modem.cpp`] |
| refusals | [`MMDVM/SerialPort.cpp`], [`MMDVM/DStarTX.cpp`] |
| modes | [`MMDVM/Globals.h`] |

Portions of the crate are derived from `MMDVMHost` by Jonathan Naylor G4KLX,
2015-2026, under GPL-2.0-or-later.

[`MMDVMHost/Modem.cpp`]: https://github.com/g4klx/MMDVM-Host/blob/be804801ac33f5b5d93278a2ad1507db0c269023/Modem.cpp
[`MMDVM/SerialPort.cpp`]: https://github.com/g4klx/MMDVM/blob/57e692ad8ca380891b56a0988478ca76817e9f64/SerialPort.cpp
[`MMDVM/DStarTX.cpp`]: https://github.com/g4klx/MMDVM/blob/57e692ad8ca380891b56a0988478ca76817e9f64/DStarTX.cpp
[`MMDVM/Globals.h`]: https://github.com/g4klx/MMDVM/blob/57e692ad8ca380891b56a0988478ca76817e9f64/Globals.h

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
