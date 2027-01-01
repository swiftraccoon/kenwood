# kenwood

[![Rust](https://img.shields.io/badge/rust-1.99%2B-orange.svg)](https://www.rust-lang.org)
[![License](https://img.shields.io/badge/license-GPL--2.0--or--later-blue.svg)](LICENSE)
[![Docs](https://img.shields.io/badge/docs-github.io-blue)](https://swiftraccoon.github.io/kenwood/)

[![Ubuntu](https://img.shields.io/github/actions/workflow/status/swiftraccoon/kenwood/ubuntu.yml?label=Ubuntu&logo=ubuntu)](https://github.com/swiftraccoon/kenwood/actions/workflows/ubuntu.yml)
[![Fedora](https://img.shields.io/github/actions/workflow/status/swiftraccoon/kenwood/fedora.yml?label=Fedora&logo=fedora)](https://github.com/swiftraccoon/kenwood/actions/workflows/fedora.yml)
[![macOS](https://img.shields.io/github/actions/workflow/status/swiftraccoon/kenwood/macos.yml?label=macOS&logo=apple)](https://github.com/swiftraccoon/kenwood/actions/workflows/macos.yml)
[![Windows](https://img.shields.io/github/actions/workflow/status/swiftraccoon/kenwood/windows.yml?label=Windows&logo=windows)](https://github.com/swiftraccoon/kenwood/actions/workflows/windows.yml)

[![Security](https://img.shields.io/github/actions/workflow/status/swiftraccoon/kenwood/security.yml?label=Security&logo=githubactions)](https://github.com/swiftraccoon/kenwood/actions/workflows/security.yml)
[![codecov](https://codecov.io/gh/swiftraccoon/kenwood/graph/badge.svg?token=TVW1UKPRMW)](https://codecov.io/gh/swiftraccoon/kenwood)

Control a Kenwood TH-D75 or TM-D750 from Rust or a terminal. The TH-D75 also
has apps for macOS and iPadOS. Without a radio you can decode packets and GPS
logs, listen to D-STAR reflectors or record DMR calls from BrandMeister.

> **Hardware risk.** This code changes the settings and memory of real radios.
> Do not use it on a radio that you are not prepared to reset or to send in for
> service. No warranty; see [LICENSE](LICENSE).

> **No stable API.** Everything here is experimental and changes without notice.
> Nothing is on crates.io: name a commit when you depend on a crate.

## Quick start

Install [Rust](https://rustup.rs), connect the radio by USB and turn it on.
After cloning the repository, choose the command for your radio.

```sh
git clone https://github.com/swiftraccoon/kenwood
cd kenwood
cargo run -p tmd750-repl -- status   # TM-D750: what the radio is doing
cargo run -p tmd750-repl             # TM-D750: control by typed commands
cargo run -p thd75-repl              # TH-D75: control by typed commands
cargo run -p thd75-tui               # TH-D75: full screen
```

Type `help` at either command prompt or press `?` in the full-screen program.
For a first Rust program, see the [TM-D750](crates/tmd750/README.md) or
[TH-D75](crates/thd75/README.md) quick start. Browse the
[API documentation for all crates](https://swiftraccoon.github.io/kenwood/).

## Radios

| | TH-D75 | TM-D750 |
| --- | --- | --- |
| Control the radio from Rust | [`kenwood-thd75`](crates/thd75/) | [`kenwood-tmd750`](crates/tmd750/) |
| Type commands or use a screen reader | [`thd75-repl`](crates/thd75-repl/) | [`tmd750-repl`](crates/tmd750-repl/) |
| Use a full-screen terminal | [`thd75-tui`](crates/thd75-tui/) | |
| Talk on D-STAR reflectors with the radio | [Lodestar](apps/lodestar/) | [`tmd750-repl dstar start`](crates/tmd750-repl/README.md#d-star-reflectors) |
| Firmware accepted for memory writes | `1.03`, `1.03.000` or patched `1.03.AZM` | `1.02` or `1.03`, radio type `K,2,1` |

What was tried on a radio is listed for the [TH-D75](crates/thd75/HARDWARE.md)
and the [TM-D750](crates/tmd750/HARDWARE.md). The TH-D75E has different transmit
ranges than the TH-D75A and remains untested.

### TH-D75 apps for macOS and iPadOS

| App | What it does | Rust library |
| --- | --- | --- |
| [Azimuth](apps/azimuth/) | Manages memories, settings and APRS. With firmware `1.03.AZM` it also shows the radio's screen and sends key presses. | [`azimuth-core`](crates/azimuth-core/) |
| [Lodestar](apps/lodestar/) | Plays calls from D-STAR reflectors without a radio or relays voice in both directions with a TH-D75. | [`lodestar-core`](crates/lodestar-core/) |

### TM-D750 firmware and emulation

| Crate | What it does |
| --- | --- |
| [`tmd750-fw`](crates/tmd750-fw/) | Reads firmware releases, verifies images and compares filesystems |
| [`tmd750-fw-cli`](crates/tmd750-fw-cli/) | Inspects firmware files and extracts components from the command line |
| [`tmd750-panel`](crates/tmd750-panel/) | Parses commands and configuration files for the Linux operation panel |
| [`tmd750-emu`](crates/tmd750-emu/) | Runs main-unit firmware on an emulated radio with the `unicorn` feature |
| [`tmd750-emu-cli`](crates/tmd750-emu-cli/) | Sends commands to the emulated radio and prepares or runs panel programs in QEMU |

### Libraries and tools for both radios

| Crate | What it does |
| --- | --- |
| [`kenwood-transport`](crates/kenwood-transport/) | Provides serial, Bluetooth and scripted test connections |
| [`kenwood-schema`](crates/kenwood-schema/) | Encodes and decodes memory fields and looks up CTCSS tones and DCS codes by index |
| [`kenwood-card`](crates/kenwood-card/) | Reads and writes microSD card formats, including repeater lists and screen captures |
| [`mcp-d75-extract`](crates/mcp-d75-extract/) | Generates menu schemas and Rust field tables from Kenwood's programming software |

## Packet radio and GPS

| Crate | What it does |
| --- | --- |
| [`ax25-codec`](crates/ax25-codec/) | Reads and writes AX.25 packets as bytes or text (`no_std` with `alloc`) |
| [`kiss-tnc`](crates/kiss-tnc/) | Encodes and decodes KISS frames (`no_std` with `alloc`) |
| [`kiss-link`](crates/kiss-link/) | Sends and receives AX.25 packets through a KISS modem with Tokio |
| [`nmea-codec`](crates/nmea-codec/) | Parses GPS sentences and tracks and calculates distance and bearing |
| [`aprs`](crates/aprs/) | Reads and builds APRS packets and D-PRS sentences, tracks stations and schedules messages and beacons |
| [`aprs-is`](crates/aprs-is/) | Connects to APRS-IS servers over TCP |
| [`aprs-station`](crates/aprs-station/) | Runs a station over a packet port and provides digipeater and Internet gateway rules |

## Digital voice modems

| Crate | What it does |
| --- | --- |
| [`mmdvm-core`](crates/mmdvm-core/) | Encodes and decodes MMDVM frames and parses modem version and status replies |
| [`mmdvm`](crates/mmdvm/) | Runs a modem session with Tokio. The optional `dstar` feature adds D-STAR reception and transmission. |

## Audio and signal processing

| Crate | What it does |
| --- | --- |
| [`if-dsp`](crates/if-dsp/) | Demodulates SSB, CW and AM from an intermediate frequency and computes spectra |
| [`mbelib-rs`](crates/mbelib-rs/) | Decodes D-STAR AMBE 3600×2400 voice frames, with optional encoding and audio enhancement |
| [`thd75-listen`](crates/thd75-listen/) | Receives SSB, CW and AM over TH-D75 USB audio and D-STAR voice over Bluetooth. Plays DPlus reflectors and D-STAR recordings without a radio. |

## D-STAR reflectors

| Crate | What it does |
| --- | --- |
| [`dstar-gateway-core`](crates/dstar-gateway-core/) | Handles DPlus, DExtra and DCS packets, sessions and slow data without I/O |
| [`dstar-gateway`](crates/dstar-gateway/) | Connects to reflectors with Tokio or the optional `blocking` feature |
| [`dstar-gateway-server`](crates/dstar-gateway-server/) | Lets a program be a reflector for all three protocols, with Tokio |
| [`polaris`](crates/polaris/) | Runs a reflector for tests on your own computer |
| [`dstar-station`](crates/dstar-station/) | Passes calls on between a reflector and a radio that is an MMDVM modem, with Tokio |
| [`sextant`](crates/sextant/) | Lets you listen and talk on a reflector from a desktop computer |
| [`stargazer`](crates/stargazer/) | Records calls and surveys reflector activity |

## DMR over BrandMeister

| Crate | What it does |
| --- | --- |
| [`dmr-rewind-core`](crates/dmr-rewind-core/) | Encodes and decodes REWIND packets without I/O |
| [`dmr-rewind`](crates/dmr-rewind/) | Receives calls from a BrandMeister server with Tokio |
| [`pulsar`](crates/pulsar/) | Records talkgroup calls and private calls to selected DMR IDs |

## Shared utilities and development tools

| Crate | What it does |
| --- | --- |
| [`cli-console`](crates/cli-console/) | Handles terminal output, log files, environment variables and exit codes |
| [`durable-file`](crates/durable-file/) | Creates, replaces and locks files |
| [`recorder-core`](crates/recorder-core/) | Shares archive formats, recording files and reconnect delays between Pulsar and Stargazer |
| [`checked-newtype`](crates/checked-newtype/) | Implements standard traits for validated values through macros |
| [`workspace-policy`](crates/workspace-policy/) | Checks the package list, lint settings, feature sets, documentation and commits |

## Building

`rust-toolchain.toml` selects Rust 1.99.1; the crates need 1.99 or later. On
Linux the whole workspace also needs the headers of ALSA (`libasound2-dev` or
`alsa-lib-devel`).

```sh
cargo build --workspace
cargo test --workspace
./lint.sh                 # every check; `./lint.sh --help` explains them
```

[CONTRIBUTING.md](CONTRIBUTING.md) leads from a change to a commit, and
[RUST_STANDARDS.md](RUST_STANDARDS.md) has the rules for code and documents.

## License

GPL-2.0-or-later. Work of others:

- [`mmdvm`](crates/mmdvm/) and [`mmdvm-core`](crates/mmdvm-core/) use parts of
  [MMDVMHost](https://github.com/g4klx/MMDVMHost) by Jonathan Naylor G4KLX
  (2015–2026, GPL-2.0-or-later).
- [`dstar-gateway-core`](crates/dstar-gateway-core/) uses protocol constants
  and session timings from
  [ircDDBGateway](https://github.com/g4klx/ircDDBGateway) by Jonathan Naylor
  G4KLX (GPL-2.0-or-later) and [xlxd](https://github.com/LX3JL/xlxd) by LX3JL
  and contributors (GPL-3.0-or-later).
- [`mbelib-rs`](crates/mbelib-rs/) is a port of
  [mbelib](https://github.com/szechyjs/mbelib) and
  [DSD](https://github.com/szechyjs/dsd) by szechyjs (ISC), passed on under the
  GPL as in [mbelib-neo](https://github.com/arancormonk/mbelib-neo) by
  arancormonk. The optional encoder has code of OP25 (GPL-3.0-or-later).
- [`aprs`](crates/aprs/) uses the SmartBeaconing algorithm of Tony Arnerich
  KD7TA and Steve Bragg KA9MVA (HamHUD).
- [`dmr-rewind-core`](crates/dmr-rewind-core/) was written for this repository
  and compared with BrandMeister's
  [go-brandmeister](https://github.com/BrandMeister/go-brandmeister),
  [DigestPlay](https://github.com/BrandMeister/DigestPlay) and
  [callrec](https://github.com/BrandMeister/callrec).
- [`kiss-tnc`](crates/kiss-tnc/) and [`ax25-codec`](crates/ax25-codec/) follow
  the public specifications of KISS (Chepponis and Karn, 1987) and AX.25 2.2
  (TAPR, 1998).
