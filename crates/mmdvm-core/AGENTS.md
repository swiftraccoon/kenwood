# mmdvm-core (sans-io)

Codec for the MMDVM protocol: frames, commands, version, status and refusals. No
I/O, no async, no clock. `mmdvm` is its tokio shell, and `lodestar-core` uses it
directly. The layering rule is in the root `AGENTS.md` section
`Workspace boundaries`.

## Rules

- `MMDVMHost` (`Modem.cpp`, `Modem.h`) is the reference byte for byte; a
  divergence is a bug. Cite it de-pathed per the root `AGENTS.md` section
  `Reference hierarchy`, and keep the attribution header of each file that is
  derived from it.
- `ModemMode::from_byte` turns an unknown byte into `Idle`, pinned by
  `unknown_byte_maps_to_idle`. A caller that must not read an unknown mode as
  idle uses `ModemMode::try_from`, or compares the byte as `mmdvm::probe` does.
  Never change `from_byte` to suit one caller.
- The fields of `MmdvmFrame` stay private, so that no frame has more than 506
  bytes of payload. Both forms decode from any prefix, and encoding takes the
  short form up to 252 bytes. Restrictions on single commands belong to `mmdvm`.
- `FrameReader` skips damage in a stream; do not write that search again. To
  leave everything behind a frame in the stream, push single bytes until it
  returns the frame, as `mmdvm::probe` does.
- `VersionResponse` accepts versions 1 and 2 only. Version 2 needs all twenty
  bytes before the description. A description that is not UTF-8 is an error;
  never put replacement characters into it.
- A status that is too short for its version is
  `MmdvmError::InvalidStatusLength`; never fill it up.
- Parsing logs nothing. The caller decides what to report of the flags in a
  status.
- The crate has no type for the configuration of a modem.
  `mmdvm::DstarConfiguration` makes the payload of `SET_CONFIG`, for D-STAR
  only.
- Only D-STAR runs with a modem. Treat the commands and modes of DMR, YSF, P25,
  NXDN, POCSAG and FM as unverified.
