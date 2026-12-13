# kenwood-thd75

[![Rust 1.99+](https://img.shields.io/badge/rust-1.99%2B-blue.svg)](https://www.rust-lang.org)
[![License: GPL v2+](https://img.shields.io/badge/license-GPL--2.0--or--later-blue.svg)](https://github.com/swiftraccoon/kenwood/blob/main/LICENSE)

Async Rust library for typed control and inspection of the Kenwood TH-D75
amateur-radio transceiver. The public surface includes only operations whose
behavior has been checked against the radio or an exact, lossless file format.

## Features

- **Typed CAT control**: Read identity, frequency, operating state, menus, and
  channel records without exposing wire fields to callers. Validated types
  reject values the radio cannot represent. Memory recall and frequency
  stepping are available; unresolved or lossy writes are absent from the
  public API.
- **MCP programming**: Read the radio's complete programming image, including
  all standard and special channel slots, names, flags, and user settings.
  Page framing, acknowledgements, cleanup, reconnect, and read-back
  verification are handled as one workflow. Factory-calibration pages remain
  read-only.
- **Typed menu settings**: Read and update 400 user-facing menu fields by name.
  Sparse reads fetch only the needed pages. Batch updates preserve unrelated
  bits, enter programming mode once, and verify every changed page.
- **SD card parsing**: Read `.d75` configs, `.nme` GPS logs, callsign and QSO
  tables, `.wav` audio recordings, and `.bmp` screen captures. The repeater
  importer validates Kenwood's exact 31-column catalog, decodes official
  UTF-16LE and Shift-JIS downloads, then applies model/region selection before
  enforcing the radio's 1,500-entry capacity. QSO logs enforce the manual's
  exact 24-column schema and documented wire spellings while preserving every
  other field without reinterpretation.
- **Closed-loop V1.03.AZM automation**: Verify the hooks and ABI 3 runtime before
  accepting input or screen access. Guarded sessions can press front-panel
  keys, capture stable screen frames, verify checksums, and make exact pixel or
  macOS Vision OCR assertions.
- **APRS integration**: High-level `AprsClient` that owns `Radio<T>` + `KissSession` and threads `now: Instant` into the sans-io stack. Packet-radio protocol code (KISS framing, AX.25 codec, APRS parser/digipeater/SmartBeaconing/messaging/station-list, APRS-IS) lives in the sibling [`kiss-tnc`](https://github.com/swiftraccoon/kenwood/tree/main/kiss-tnc), [`ax25-codec`](https://github.com/swiftraccoon/kenwood/tree/main/ax25-codec), [`aprs`](https://github.com/swiftraccoon/kenwood/tree/main/aprs), [`aprs-is`](https://github.com/swiftraccoon/kenwood/tree/main/aprs-is) crates.
- **APRS settings bridge**: Convert the radio's `SmartBeaconing` speed settings
  from the configured display unit into the host-side APRS model.
- **Transport layer**: USB (CDC ACM) and Bluetooth SPP with auto-detection. On
  macOS, potentially unbounded native `IOBluetooth` calls are isolated in a
  killable helper process. Linux supports direct RFCOMM sockets and serial
  ports. Windows uses Bluetooth COM ports.
- **Session resilience**: `Radio::get_serial_information()` retains the first
  AE serial/model response. Recovery compares it before cached AI/GPS settings
  are replayed, including after MCP exit. A different identity keeps CAT
  blocked. Without an observed AE identity, reconnect permits only model-ID
  proof with no cached streaming state to restore. `RadioLinkRecovery` retries
  with capped exponential backoff and broadcasts typed link events. MCP writes
  verify by read-back before reporting success.
- **Live monitoring**: A borrowed `CatMonitor` receives typed notifications
  while the radio is idle. Per-band snapshots track changes and report gaps.
- **Backup tools**: Compare menu values, group names and regular channels,
  search and export programmed channels, and preview a selective menu restore.

## Cargo features

Both features are enabled by default; a CAT-only consumer can depend with
`default-features = false` for the core control surface alone.

| Feature | Adds | Stays in the core without it |
|---------|------|------------------------------|
| `aprs` | The `AprsClient` stack (radio + KISS session + APRS-IS uplink glue), the `KissSession` binary TNC session, and the `aprs-is`/`kiss-tnc` re-exports | CAT APRS settings, GPS position types, TNC mode commands, and the sans-io `aprs`/`ax25-codec` type layer |
| `dstar` | The `DstarGateway` lifecycle owner and `MmdvmSession` over the shared `mmdvm::dstar` runtime | The Menu 650 terminal-mode lifecycle, bounded `mmdvm::probe` diagnosis, and CAT D-STAR settings |

## API vocabulary

Generic `Transport`, `TransportError`, `MockTransport`, and `StreamAdapter`
types belong to
[`kenwood-transport`](https://github.com/swiftraccoon/kenwood/tree/main/kenwood-transport).
Import them directly from `kenwood_transport`. This crate owns TH-D75 serial
presets, USB discovery and identity-based reopening, native Bluetooth access,
and the model-specific `EitherTransport` choice. Opening a transport does not
establish CAT readiness; identify the radio first.

D-STAR framing, configuration, events, and voice processing live in
[`mmdvm::dstar`](https://github.com/swiftraccoon/kenwood/tree/main/mmdvm).
Import `DstarModemConfig` and `DstarEvent` there; protocol values such as
`DstarHeader` and `UrCallAction` come from `dstar-gateway-core`.
`DstarGateway` owns only the TH-D75 lifecycle around that shared runtime:
its startup configuration uses the Kenwood Terminal profile, whose
`SET_CONFIG` layout is unverified. Both startup methods return
`ConfigurationError::UnsupportedProfile` with the original radio before any
I/O. Generic MMDVM V1/V2 layouts are not selected for Kenwood hardware.
`MmdvmSession` remains available for raw framed I/O after verified binary entry.
Use `modem()` to inspect shared runtime state. Mutating operations such as
`next_event()` and `send_voice()` delegate through the gateway owner, keeping
the modem paired with its radio's recovery state. Call `stop()` on that owner
for lifecycle-specific cleanup. A transient stop still requires CAT
restoration; a persistent stop preserves binary mode without a CAT exit.

The public API follows these naming rules:

- `get_*` performs one CAT request/response exchange. `cached_*` performs no
  I/O. `read_*` and `write_*` are multi-exchange or bulk operations that may
  hold the link for their whole workflow.
- `enter_*` sends bytes to put the radio into an exclusive mode and returns a
  session that owns that mode. `into_*` is a local ownership conversion with
  no I/O.
- `Settings` means values resident in the radio. `Config` means host-side
  options or an owned configuration-file model. `Stored*` names values from a
  radio memory image, while `Cat*` names CAT text records.
- A `new` constructor returns `Result<_, ValidationError>` whenever its input
  can be outside the represented domain. Unit-bearing constructors and
  accessors state the unit, such as `from_khz` and `as_milliseconds`; raw
  representation access uses `as_raw`.
- `Default` is reserved for an empty, disabled, or representation-neutral
  value. A documented radio factory state is named `factory_default`; if that
  state depends on region, band, or display units, the required context is an
  argument instead of an implicit global default.
- Rust identifiers spell the acronym `Dstar`; operator-facing prose uses
  `D-STAR`.

## Quick start

```rust,no_run
use kenwood_thd75::radio::Radio;
use kenwood_thd75::transport::SerialTransport;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    use kenwood_thd75::{transport::SerialEndpoint, types::PcOutputInterface};
    let port = SerialEndpoint::unique(
        SerialTransport::discover_usb()?, PcOutputInterface::Usb,
    )?.ok_or("no TH-D75 USB port found")?;
    let mut radio = Radio::new(port.open(SerialTransport::DEFAULT_BAUD)?);
    let result = radio.inspect_cat().await;
    let health = radio.link_health();
    let closed = radio.disconnect().await;
    let report = result?;
    closed?;
    println!("{} firmware {}", report.model, report.firmware);
    println!("Menu schema supported? {}", report.supports_menu_schema());
    println!("Longest CAT exchange {:?}", health.max_latency);
    Ok(())
}
```

## Choosing a control path

| Task | Start here |
|------|------------|
| Connect | [Supported connections](#supported-connections) and [quick start](#quick-start) |
| Check firmware and operating state | `Radio::inspect_cat` and `radio::diagnostics::FirmwareCapabilities` |
| Tune and monitor | `Radio::get_frequency`, `Radio::tune_channel` and [live monitoring](#live-monitoring) |
| Compare backups and select settings | [Backup tools](#backup-tools) |
| Read and edit settings | [Offline memory](#offline-memory-and-table-values) and [batch writes](#batch-mcp-menu-writes) |
| Use APRS or KISS | `AprsClient` and `KissSession` with the `aprs` feature |
| Use D-STAR | `DstarGateway` and `MmdvmSession` with the `dstar` feature |
| Capture screens or navigate menus | [Automation guide](https://github.com/swiftraccoon/kenwood/blob/main/thd75/AUTOMATION.md) |

## Troubleshooting a connection

`Radio::new` starts at `LinkState::Unverified`. A successful CAT response
establishes framing. Use `inspect_cat` for model, firmware, serial/model code,
Bluetooth power and TNC routing. It stops at the first failure without sending
packet-mode recovery commands. An `FV` token selects a command profile.
Only a qualified automation session reports the verified ABI.

`CatInspection::firmware_capabilities` reports the CAT profile.
`active_aprs_band` returns a band only in firmware-managed APRS mode.
`bluetooth_control` records whether the transport reported a Bluetooth link,
independently of the power setting. `Radio::link_health` reports completed
CAT exchanges, errors, timeouts, last and maximum latency, reconnect attempts,
successful restorations and missed monitor notifications.

The USB loader also enumerates as `2166:9023`. If CAT is silent, check the
radio's operating screen, cable, routing and other applications using the port.
The USB ID and silence alone cannot identify the active protocol.
`connect_with_tnc_exit` can change TNC settings when its initial check fails.
Use it only when packet-mode recovery is intended.

## Live monitoring

Use [`Radio::monitor`] to borrow the connection. Save the existing
auto-information setting with `get_auto_info` and call
[`CatMonitor::enable_auto_info`] if needed. Each [`CatMonitor::next_event`]
waits for input without sending a command. Call [`CatMonitor::sample_pending`]
after each event to read the S-meter once when squelch opens. A closed
squelch keeps the meter at zero. Use an explicit `get_squelch` read for
the configured level. Unsolicited `SQ` remains unverified.

A lag event clears the snapshots and pending samples. Fields remain unknown
until updated. Cancel idle reception by dropping the pending read, finish
outstanding commands, then release the borrow and restore auto-information
if changed. See the `monitor` example for shutdown and cleanup.

## Backup tools

The `backup` example accepts raw MCP images and complete `.d75` files.
It writes JSON Lines to standard output. The output can contain private
settings, callsigns and positions.

```text
cargo run -p kenwood-thd75 --example backup -- diff before.bin after.d75
cargo run -p kenwood-thd75 --example backup -- channels before.bin --duplicates --sort frequency
cargo run -p kenwood-thd75 --example backup -- preview current.bin before.bin radio.Beep
```

Use [`memory::backup::ChannelQuery`] to filter regular channels by name,
group, mode or receive frequency. Duplicate detection groups matching
channels by receive frequency and mode. The stored APRS packet rate and
beacon method are available through `image.settings()`. Use
`image.gps().my_position_selection()` for the numeric position selector.

For a live restore, retain the inspected radio and call
[`Radio::read_menu_snapshot`] for the selected fields.
[`memory::backup::MenuRestore::plan`] validates the desired values and
returns a preview. Applying it checks the live model and firmware, compares
every patched page with its snapshot before writing, and verifies each
changed page by readback. A mismatch prevents all writes. A later failure
can leave earlier pages changed. Backup files alone provide no proof of
the connected radio's identity.

## Offline memory and table values

Snapshots validate complete windows before comparison. Table fields reject
embedded delimiters and transfer owned strings through `TryFrom<String>`:

```rust
use kenwood_thd75::sdcard::TsvField;
use kenwood_thd75::types::MemoryReadOffset;
use kenwood_thd75::verify::{OffsetMapping, RuntimeOffsetMap, StateSnapshot};

let offset = MemoryReadOffset::new(0x1000)?;
let before = StateSnapshot::from_windows(vec![(offset, vec![1, 2])])?;
let after = StateSnapshot::from_windows(vec![(offset, vec![1, 3])])?;
let changes = before.diff(&after)?;
assert_eq!(changes.len(), 1);

let mut offsets = RuntimeOffsetMap::default();
offsets.record(OffsetMapping::new("example", vec![offset])?);
let loaded = RuntimeOffsetMap::from_text(&offsets.to_text())?;
assert_eq!(loaded.get("example"), Some([offset].as_slice()));

let field = TsvField::try_from(String::from("one field"))?;
assert_eq!(String::from(field), "one field");
assert!(TsvField::new("two\tfields").is_err());
# Ok::<(), Box<dyn std::error::Error>>(())
```

Live IF capture uses `Radio::enter_if_tap`, `IfTapSession::step_to_frequency`
and explicit `IfTapSession::exit`. A detached `IfTapSavedState` belongs to
its original radio: borrow it for retuning and consume it for restoration.
The radio retains the pending restoration after session drop or cancellation.
Every restoration result lists failed and unattempted steps separately.

Ordinary bulk MCP failures carry `Error::McpWriteProgress`. Inspect
`mcp_write_progress()` for possibly-written and independently verified pages;
`Error::McpOperationAndCleanupFailed` retains both failures when cleanup also
fails. Recovery and readback still require the original connection and
supported model/firmware identity.

## API stability

The API is experimental. Construction and ownership corrections may break
workspace callers; migrate them to the checked APIs without compatibility
adapters. `AprsClient::queue_message` returns its ID before I/O; `next_event`
owns first transmission and retries. Messages use `DirectMessageAddressee`,
and generated packets retain the configured software tocall. Object sending
takes an `ObjectReport`; configuration-file codecs are
`sdcard::config::RadioConfig::{from_bytes,to_bytes}`. Automation snapshots,
metadata and transaction outcomes expose immutable accessors; consuming
projections transfer their owned data.

## Tests

Optional comparisons in `tests/spec_audit.rs` require an untracked,
third-party JSON fixture. They are ignored by default, so `cargo test` reports
the skipped coverage instead of counting unexecuted comparisons as passes.
Fixture-independent checks in that target still run normally.

Run only the external-spec comparisons with an explicit fixture:

```text
THD75_KI4LAX_SPEC=/absolute/path/to/ki4lax_cat_spec.json \
  cargo test -p kenwood-thd75 --test spec_audit -- --ignored
```

This explicit run fails if the variable is unset, the fixture cannot be read,
or its JSON/schema is malformed.

## Examples

Runnable examples live in [`examples/`](https://github.com/swiftraccoon/kenwood/tree/main/thd75/examples). Run any of them with `cargo run -p kenwood-thd75 --example <name>`:

| Example | Description |
|---------|-------------|
| `identify` | Print the typed radio model ID, firmware identity, serial number, model code, region, hardware variant, and power status. |
| `monitor` | Receive CAT updates on both bands and restore auto-information on ordinary shutdown. |
| `backup` | Compare images, export channels or preview selected settings offline. |
| `tune` | Recall a populated memory channel, switching the selected band into memory mode when needed. |
| `channel_dump` | Read memory channels 0-999 via CAT, optionally reading display names via MCP. |
| `config_backup` | Read the entire 500 KB radio memory via MCP and save it to a binary file. |
| `write_settings` | Temporarily change and restore squelch via CAT, then overwrite channel 0's display name via MCP. |
| `mcp_menu` | List, read, validate, and batch-write generated MCP-D75 menu fields using sparse page access. Writes are dry-run by default. |
| `read_validation` | Trace and compare live, read-only FV/AE/TY/FQ/FO/MR/ME/RT responses against their lossless typed results. |
| `if_tap` | Capture AF, 12 kHz IF, and detector audio from the current Band B frequency, then restore the original radio settings. The operator must tune Band B first. |
| `verify_state` | Attest and inspect supported modified-firmware memory-read targets for qualification and offset discovery. |
| `bluetooth` | Connect over native macOS or Linux Bluetooth or a Linux/Windows serial RFCOMM port. Use Menu 934 for PC pairing. |
| `bt_native` | Exercise the native `IOBluetooth` RFCOMM transport (macOS). |
| `pf_screen_capture` | Assign the front-panel PF1 key to Screen Capture via an MCP memory write. |
| `kiss_monitor` | Decode KISS frames, AX.25 packets, and APRS position reports from the TNC. |
| `automation_probe` | Qualify V1.03.AZM, retain authenticated screen BMPs, exercise MENU/navigation, restore the UI, and require exact OCR text (macOS only). |
| `automation_tap` | Execute one exact guarded key tap and retain before/after framebuffer captures and optional OCR output (macOS only). |
| `automation_audit` | Audit all 217 reviewed menu leaves, or an explicitly scoped subset, using guarded input and screen captures (macOS only). |
| `hardware_audit` | Run a fixed, read-only CAT capability audit; the automation profile exact-attests CAT identity `1.03.AZM` and excludes its `GM`/`GW` command collisions. |

## Batch MCP menu writes

List fields or filter them by name:

```text
cargo run -p kenwood-thd75 --example mcp_menu -- --list beep
```

Take a structurally read-only sparse snapshot, optionally filtered by field
name:

```text
cargo run -p kenwood-thd75 --example mcp_menu -- \
  --read interface --port /dev/cu.usbmodem1234
```

Snapshot values can contain private callsigns, saved coordinates, messages,
and Bluetooth device names. Keep the output local or send it only to a trusted
destination. Catchable termination signals trigger MCP recovery; an
uncatchable process kill or host power loss can still require power-cycling
the radio.

Build and validate a patch plan without touching the radio:

```text
cargo run -p kenwood-thd75 --example mcp_menu -- \
  radio.Beep=on radio.BluetoothOnOff=off
```

Apply multiple assignments in one MCP programming session:

```text
cargo run -p kenwood-thd75 --example mcp_menu -- \
  --write --port /dev/cu.usbmodem1234 \
  radio.Beep=on radio.BluetoothOnOff=off
```

Enum values accept the official English label, decompiled member name, decimal
raw value, or `0x` value. Numbers resolve as `0x` hex first, then as the
decimal raw value whenever the field accepts that raw, then as an option
label, so a numeric label can never capture a valid decimal raw. Fixed
strings accept text. Raw bitmap fields accept `hex:...` or `@FILE`. The
command reads only pages referenced by the patch, writes only pages that
actually change, and verifies each write by read-back.

Scalar codecs and atomic masked-bit claims come from
[`kenwood-schema`](https://github.com/swiftraccoon/kenwood/tree/main/kenwood-schema).
The memory API takes and returns those scalar types; import them from
`kenwood_schema`. TH-D75 retains generated
descriptor identity, finite menu domains, page geometry, factory-calibration
protection, and all radio I/O. Stored-value reads preserve off-menu numeric
values but still reject noncanonical booleans and malformed text. NUL-padded
text rejects non-NUL data after a terminator; full-width text needs no
terminator. Unrelated bits remain unchanged when a patch is applied.

`SchemaError::Codec` retains the field name and typed shared codec cause;
`SchemaError::Patch` retains conflicting field ownership and byte positions.
Offline validation and patch planning perform no I/O; the radio-side guards run
when the plan is applied.

## Screen capture and pairing

On `1.03.AZM`, `Radio::qualify_automation` verifies the automation hooks,
runtime and ABI before allowing guarded input. See the
[automation guide](https://github.com/swiftraccoon/kenwood/blob/main/thd75/AUTOMATION.md)
for the Menu 991 check, capture privacy and experimental Menu 934 workflow.

## Supported connections

| Platform | USB | Bluetooth |
|----------|-----|-----------|
| macOS | `/dev/cu.usbmodem*` | Native `IOBluetooth` RFCOMM |
| Linux | `/dev/ttyACM*` | `EitherTransport::connect_rfcomm` by address or `/dev/rfcomm*` |
| Windows | `COM*` | BT COM port via `SerialTransport` |

Use `SerialTransport::open_bluetooth` for a Bluetooth COM port. Both
`Radio::set_bluetooth(false)` and `Radio::set_bluetooth_via_mcp(false)`
return `Error::BluetoothControlActive` before I/O on a known Bluetooth link.
Menu patches and complete replacement buffers receive the same preflight.
Callback edits are checked after the page reads and before writing any page.
Page exchanges report `McpPageExchangeError::BluetoothControlActive`.
Implement `Transport::uses_bluetooth` on custom Bluetooth backends and
forward it through wrappers. Use USB to turn Bluetooth off.

On Linux, pass an exact paired address to `EitherTransport::connect_rfcomm`
for channel 2. Opening and reopening each have a 20-second deadline. A busy
socket permits one retry after one second within that deadline. The retry
only opens the socket. CAT inspection and immediate reconnect with matching
serial and model were verified on Fedora Asahi Remix 45 with TH-D75
firmware `1.03.AZM`.

Replace the sample address with the paired radio's address. The first
example reads radio state. The second enables auto-information if needed
and restores that setting on Ctrl+C.

```sh
cargo run -p kenwood-thd75 --example bluetooth -- 00:11:22:33:44:55
cargo run -p kenwood-thd75 --example monitor -- 00:11:22:33:44:55
```

Enable Bluetooth in Menu 930. For PC pairing, select Menu 934 and start
pairing on the computer during the 60-second countdown. Menu 932 searches
for headsets. Menu 936 does not reconnect a PC. Confirm the passkey on both
devices. A paired computer must still open the serial service and check CAT.

On macOS, `BluetoothTransport` runs a signed executable containing its private
RFCOMM helper constructor because Apple's synchronous and asynchronous write
paths can both block indefinitely when flow-control credit stalls. Command-line
clients use their current executable. Sandboxed applications embed a helper
signed for sandbox inheritance and pass its absolute path to
`BluetoothTransport::open_with_helper_executable`. Radio selection accepts an
exact paired-device name or Bluetooth address, with the address taking
precedence. A name shared by multiple paired devices is rejected so callers can
select the intended radio by its exact address.

The parent communicates through nonblocking raw pipes. A failed, timed-out, or
cancelled write retires the helper because the transmitted prefix is
ambiguous; close, reconnect, and drop also retire that connection. A command-response read
timeout instead leaves the byte stream available for the radio layer's
stale-response drain, while helper EOF or a read error retires it. Drop and
cancelled-write retirement transfer helper, pipes and connection lease to a
detached worker without waiting. Explicit close waits up to 600 ms for exit
plus 100 ms for reap checking; its typed error retains independent failures.
A dedicated liveness-pipe watchdog
also exits an orphaned helper if its parent disappears. Native startup uses one
20-second SDP/baseband/RFCOMM deadline beneath the parent's 22-second bound, and
buffers radio ingress until the readiness prefix is complete. One helper owns
the TH-D75 SPP channel per process.

The TH-D75 wrapper allows at most two open attempts, one second apart, on its
fixed-channel path. `BluetoothTransport::open()` and `reopen()` retry only for
an absent device or a failed native opening stage other than `StartupDeadline`
and `ServiceResolution`, including such a stage paired with `ChannelUnconfirmed`
after the helper has been reaped; both failures stay available to diagnostics. Cancellation, helper launch or framing errors,
and cleanup failures without that pairing return immediately. Probes and the
shared transport never retry. A reported opening stage records what the host
observed, not a cause in the radio's firmware. Recovery leaves the shared
baseband and macOS system Bluetooth services alone.

## Radio compatibility

The CAT and MCP schema is aligned with stock Kenwood V1.03. Live typed reads and
closed-loop automation are validated on a TH-D75A running exact `1.03.AZM`
(automation ABI 3). The TH-D75E (European model) has different TX frequency
ranges but uses the same protocol.

## License

GPL-2.0-or-later
