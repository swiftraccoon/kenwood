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
`DstarGateway::start_gateway_mode` requires an existing Terminal connection
with a successful MMDVM exchange. It checks protocol 1 and the exact modem
description `TH-D75 RTM1.00`, sends the seven-byte `SET_CONFIG` payload
`00 01 00 00 80 80 00` and waits for its ACK before selecting D-STAR mode.
Use `DstarModemConfig::without_automatic_echo` to disable echo playback
when monitoring. Transient `DstarGateway::start` returns the original radio
and `Error::TransientMmdvmUnsupported` without sending a command.
`MmdvmSession` remains available for raw framed I/O after verified binary entry.
Use `modem()` to inspect shared runtime state. Mutating operations such as
`next_event()` and `send_voice()` delegate through the gateway owner, keeping
the modem paired with its radio's recovery state. Call `stop()` on that owner
to reclaim the radio in binary mode. Stopping leaves the Gateway setting
unchanged.

On K01 firmware `1.03.AZM`, Menu 650 set to Reflector Terminal and
Menu 985 set to Bluetooth, Linux RFCOMM channel 2 returned the expected
identity, acknowledged both setup frames and reported D-STAR mode with
TX idle. Keep an independent USB CAT connection available to restore the
saved menu values after closing the modem connection.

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

[`Radio::get_battery_level_reconnecting`] can recover one definite link
loss during a battery read. Establish identity with `AE` first. The
20-second reconnect budget includes a five-second USB wait. The method
requires a clean CAT boundary and no cached streaming settings to replay.
Only a successful identity check permits the second battery read.

The USB loader also enumerates as `2166:9023`. If CAT is silent, check the
radio's operating screen, cable, routing and other applications using the port.
The USB ID and silence alone cannot identify the active protocol.
`connect_with_tnc_exit` can change TNC settings when its initial check fails.
Use it only when packet-mode recovery is intended.

## Live monitoring

Read [`Radio::get_serial_information`] before enabling streaming so recovery
can check the radio's identity. Save the auto-information setting with
`get_auto_info`, borrow the connection with [`Radio::monitor`] and call
[`CatMonitor::enable_auto_info`] if needed. Each [`CatMonitor::next_event`]
waits for input without sending a command. Call [`CatMonitor::sample_pending`]
after each event to read the S-meter once when squelch opens. A closed
squelch keeps the meter at zero. Use an explicit `get_squelch` read for
the configured level. Unsolicited `SQ` remains unverified.

Use [`CatMonitor::pause`] before issuing other commands. The returned
[`MonitorSubscription`] keeps its place in the notification queue, both
bands' observations and outstanding meter requests. [`Radio::resume_monitor`]
resumes delivery on the same connection. After a reconnect or on a different
radio it starts with empty observations. A lag event clears the snapshots and
pending meter requests.

Cancel idle reception by dropping the pending read, finish outstanding
commands, then release the borrow. If the monitor enabled auto-information,
call [`Radio::disable_auto_info_after_monitor`]. When an incomplete frame
prevents shutdown, it reopens the connection and checks the retained identity
before sending `AI 0`. See the `monitor` example.

### GPS reception

Enable the GPS receiver and PC output on the radio. Connect to the
interface selected for GPS PC output. Select GGA for fix
quality, satellites and altitude, and RMC for course and speed. On a CAT
connection, [`Radio::live_gps_fix`] and [`CatMonitor::live_gps_fix`] return
the latest measured location. [`Radio::gps_report_count`] also counts
valid sentences reporting no position. Monitor reads and command replies
share the same parser. GPS reports do not wake a pending notification
read, so use a timer to refresh a display during quiet periods.

The parser checks the NMEA checksum, status, coordinates and UTC time.
It combines fields only for identical positions and times. A void fix,
conflicting position or malformed GGA or RMC invalidates the location.
The fix expires ten seconds after its first receipt. Repeated timestamps
do not extend that deadline. Receiving a position sends no APRS traffic.

## Tuning and D-STAR

Read the current frequency with [`Radio::get_frequency`] or the complete
`FO` record with [`Radio::get_frequency_full`]. Use [`Radio::step_tune`] for
a reachable VFO frequency or [`Radio::tune_channel`] to recall a programmed
channel. [`Radio::get_regular_channel_record`] returns the CAT record.
Channel display names come from the MCP or SD card image.

[`Radio::direct_tune`] uses a short `FQ` write on the selected VFO. It
checks the frequency and the full `FO` record before and after the change.
Use a K01 radio on `1.03.AZM`. Keep both frequencies on the selected
receive grid, in one interval. The upper bounds are exclusive. Each
receive and transmit step is in kHz. Reverse is off except where shown.

| Band | Interval (MHz) | Mode and shift | RX / TX step | Tested start (MHz) |
|---|---|---|---|---|
| A | 146.600..147 | DV simplex, reverse on | 5 / 5 | 146.900 |
| A | 222..223.920 | FM or DV simplex | 20 / 20 | 223.000 |
| A | 445..447 | FM or DV simplex | 12.5 or 25 / 25 | 446.000 |
| B | 145.100..145.500 | FM or DV minus | 5 or 10 / 5 | 145.240 |
| B | 145.100..145.500 | FM minus | 20 / 5 | 145.240 |
| B | 174..216 | FM simplex | 25 or 50 / 50 | 180.750 |
| B | 445..447 | FM or DV simplex | 5 / 5 | 446.000 |

The 5 kHz two-meter round trips in DV on A and FM on B worked in
single and dual display modes over USB CDC and Linux Bluetooth RFCOMM.
The additional profiles were checked in single display mode. On K01
`1.03.AZM` over USB, changing the Band B mode or receive step can also
change MCP page 7. See [`Radio::set_operating_mode`] and
[`Radio::set_step_size`] for the affected offsets. The direct tuning
methods require an existing profile and leave its steps in place.
On the same USB configuration, a Band B `FQ` jump from 145.240 to
446.000 MHz changed the mode byte in the saved 446 MHz record at `0x639`
from `0x40` to `0x00`. Returning to 145.240 MHz restored both `FO`
replies but left that byte changed. Page 7 was identical throughout.
The driver requires a [`protocol::VfoFrequencyChange`] checked against
the source record before sending a short write, including during recovery.
Use [`MemoryImage::page_changes`] to check a complete backup after
switching ranges outside the driver.

On Band B, changing frequency from 223.020 to 223.040 MHz with either
`FQ` or `UP` can reload FM even when the active VFO reads DV. Use
[`Radio::direct_tune_223`] over USB for DV simplex in single display
from 223.000 through 223.060 MHz inclusive, with both steps at 20 kHz
and reverse off. Save a backup first. The driver reads MCP page 7,
reselects DV if the saved mode is FM and verifies the new frequency.
Restoring the FM byte requires an exact page comparison and readback.
Allow USB re-enumeration after each MCP session.

See the method for the required settings. Pass the receipt to
[`Radio::restore_direct_tune`] to check the radio identity, both bands'
tuning modes, display and tuned record before restoring. Dropping the
receipt leaves the new frequency in place.

Read D-STAR routing with `get_dstar_slot`, `get_urcall`, `get_rpt1` and
`get_rpt2`. Firmware `1.03.AZM` assigns other operations to the stock
`GM` and `GW` commands. Use the stored Menu 650 and 985 values to
inspect the gateway setting and port. Check the active connection with
[`Radio::probe_silent_link`] on a CAT-silent port before starting a modem.

## Backup tools

The `backup` example uses [`MemoryImage::from_backup_bytes`] to accept raw
MCP images and complete `.d75` files. A `.d75` extension requires a header.
It writes JSON Lines to standard output. The output can contain private
settings, callsigns and positions.

```text
cargo run -p kenwood-thd75 --example backup -- diff before.bin after.d75
cargo run -p kenwood-thd75 --example backup -- channels before.bin --duplicates --sort frequency
cargo run -p kenwood-thd75 --example backup -- preview current.bin before.bin radio.Beep
```

The `diff` command lists every changed page before the decoded changes.
[`MemoryImage::page_changes`] compares all bytes, including saved VFO
records outside the menu and regular channels. Each page has a zero-based
`first_offset` from the start of the raw image and a `changed_bytes` count.

Use [`memory::backup::ChannelQuery`] to filter regular channels by name,
group, mode or receive frequency. Duplicate detection groups matching
channels by receive frequency and mode.

[`memory::repeaterbook::RepeaterBook`] reads a local eleven-column CSV
export. Compare entries by callsign and receive frequency. Choose the
input frequency, tones or both for each unique FM match. Blank tone
fields leave that direction unchanged during correction. Review the
resulting page changes before applying them. Imports map each selected
CSV line to an explicitly chosen empty channel.

```rust,no_run
use kenwood_thd75::{MemoryImage, RegularChannel};
use kenwood_thd75::memory::repeaterbook::{Correction, RepeaterBook};

# fn preview(mut image: MemoryImage) -> Result<(), Box<dyn std::error::Error>> {
let book = RepeaterBook::parse(&std::fs::read_to_string("repeaters.csv")?)?;
let slot = RegularChannel::new(42)?;
let matches = book.compare(&image)?;
if matches.iter().any(|row| row.channel() == slot && row.input_differs()) {
    let plan = book.correct(&image, &[(slot, Correction::Input)])?;
    plan.apply_to_image(&mut image)?;
}
# Ok(())
# }
```

### Programming regular channels

Build a [`memory::channel_plan::ChannelDraft`] for a new channel or
edit the typed settings of an existing one. Use
[`memory::channel_plan::ChannelPlan`] to create an entry in an empty
slot, edit or delete a programmed entry, or restore selected slots from
a backup. Start with an image from the intended radio. Refreshing a slot
also refreshes the neighboring records on its flag, data and name pages.
The following example previews a rename, applies it and restores the name.

```rust,no_run
use kenwood_thd75::{ChannelDisplayName, MemoryImage, Radio, RegularChannel};
use kenwood_thd75::memory::channel_plan::ChannelPlan;
use kenwood_transport::Transport;

# async fn rename<T: Transport>(radio: &mut Radio<T>, image: &mut MemoryImage)
#     -> Result<(), Box<dyn std::error::Error>> {
let slot = RegularChannel::new(42)?;
image.refresh_channel_pages(radio, &[slot]).await?;
let renamed = image.channels().get(slot)?
    .with_name(ChannelDisplayName::new("LOCAL")?);
let plan = ChannelPlan::edit(image, &renamed)?;
let mut preview = image.clone();
plan.apply_to_image(&mut preview)?;
let receipt = plan.apply(radio).await?;
let restored_pages = receipt.rollback(radio).await?;
# Ok(())
# }
```

Applying a plan compares every selected page before writing and verifies
each changed page by readback. Rollback checks the same radio and the
expected page contents. A transfer can stop after a partial write. Restore
the connection, refresh all affected slots or group labels and use
[`memory::channel_plan::ChannelWriteFailure::recovery`] to check whether
the observed state permits rollback. Keep the original image until done.

### Recovery after restart

Use [`recovery::RecoveryJournal`] with
[`memory::channel_plan::ChannelPlan::apply_journaled`],
[`Radio::direct_tune_journaled`] or [`Radio::direct_tune_223_journaled`].
Each file holds one change. The driver syncs the radio identity and
original settings before the first write. A pending file blocks another
change at that path. Protect the directory as you would a radio backup.

```rust,no_run
use kenwood_thd75::{Radio, recovery::{RecoveryJournal, RecoveryKind}};
use kenwood_transport::Transport;

# async fn restore<T: Transport>(radio: &mut Radio<T>)
#     -> Result<(), Box<dyn std::error::Error>> {
let journal = RecoveryJournal::for_user(RecoveryKind::Channels)?;
if let Some(reviewed) = journal.summary()? {
    println!("{} guarded pages", reviewed.pages.len());
    let outcome = journal.recover_if(radio, &reviewed).await?;
    println!("{outcome:?}");
}
# Ok(())
# }
```

Resolve any interrupted CAT or MCP session before restoration. Channel
recovery requires all affected pages to match a complete sequence of
zero or more planned writes, then compares them again before reversal.
The driver syncs a confirmation after the original page comparisons and
before the first write. With an absent or partially written confirmation,
a valid journal remains available for review and explicit discard.
`ready == false` prevents restoration.
Direct tuning checks both the VFO and any saved mode page. An unrecognized
state stops recovery. Verified restoration removes the file. To keep the
current settings, call [`recovery::RecoveryJournal::discard_if`] with
the reviewed summary. Both methods reject a changed journal.

### Organizing memories

[`memory::channel_plan::ChannelPlan::reorder`] takes explicit source and
destination pairs. A programmed destination must also be a source, so a
swap or cycle keeps all records, including group assignments and opaque
fields. Use `sort` to sort only selected slots by frequency, name or group.
The `edit_many` and `delete_many` methods preview a whole selection before
any writes.

```rust
use kenwood_thd75::{MemoryImage, RegularChannel};
use kenwood_thd75::memory::channel_plan::ChannelPlan;

# fn swap(image: &MemoryImage) -> Result<(), Box<dyn std::error::Error>> {
let left = RegularChannel::new(10)?;
let right = RegularChannel::new(90)?;
let plan = ChannelPlan::reorder(image, &[(left, right), (right, left)])?;
let mut preview = image.clone();
plan.apply_to_image(&mut preview)?;
let difference = image.backup_delta(&preview)?;
assert_eq!(difference.edited, plan.changes().len());
# Ok(())
# }
```

[`memory::ChannelAccess::duplicate_groups`] groups channels by receive
frequency and mode. Members can have different offsets, tones and names.
Inspect the records before passing a keeper and explicit removal list to
`resolve_duplicates`. Every unselected member stays in place.

Use `rename_groups` or `restore_groups` to edit labels independently of
membership. Inspect `group_changes()` for label previews and `changes()` for
slot previews. A plan with only label changes still writes group-name pages.
[`MemoryImage::refresh_group_pages`] reads the complete pages for selected
labels. [`MemoryImage::backup_delta`] summarizes consecutive snapshots,
including changed pages outside the channel and group records.

### Operating profiles

Use [`memory::profiles::OperatingProfile`] to capture preferences from a
backup or the connected radio. Home, Mobile, Travel and Emergency are
names for user-selected settings. Selecting Emergency sends no alert.
[`memory::profiles::ProfileField::ALL`] covers backlight and display
preferences, beeps, voice guidance, measurement units and coordinate
formats. A subset decodes only the fields you select.

```rust
use kenwood_thd75::MemoryImage;
use kenwood_thd75::memory::profiles::{OperatingProfile, ProfileField, ProfileSlot};

# fn compare(backup: &MemoryImage, current: &MemoryImage)
#     -> Result<(), Box<dyn std::error::Error>> {
let selected = [ProfileField::Brightness, ProfileField::BeepVolume];
let travel = OperatingProfile::capture(ProfileSlot::Travel, backup, &selected)?;
let preview = travel.plan(current)?;
for change in preview.changes() {
    println!("{} from {} to {}", change.field.label(), change.before, change.after);
}
# Ok(())
# }
```

Before programming, charge the battery and save a full backup.
For live use, save the profile in [`memory::profiles::ProfileStore`],
then review [`memory::profiles::OperatingProfile::preview`] on the
intended radio. [`memory::profiles::ProfilePlan::apply_journaled`]
requires the same slot contents, radio identity and complete page
`0x10`. It syncs a recovery file before programming, preserves unrelated
bytes and checks the replacement by readback. An unchanged profile
requires no write.

After a restart, resolve any interrupted MCP session before using
[`memory::profiles::ProfileStore::pending`]. Inspect the original and
proposed values, then use `rollback` to restore the original settings or
`accept` to keep the current ones. A partial comparison marker permits
review and acceptance only. A pending change blocks all four
slots from applying another profile. Keep the directory private. A
journal contains the serial number and a full copy of the menu page.

### Restoring menu settings

For an offline preview, call [`MemoryImage::menu_snapshot`] on the current
image and pass the snapshot and desired backup to
[`memory::backup::MenuRestore::plan`]. Each selected page is copied once,
so later edits to the image leave the preview's original bytes intact.

For a live restore, retain the inspected radio and call
[`Radio::read_menu_snapshot`] for the selected fields.
[`memory::backup::MenuRestore::plan`] validates the desired values and
returns a preview. Applying it checks the live model and firmware, compares
every patched page with its snapshot before writing, and verifies each
changed page by readback. A mismatch prevents all writes. A later failure
can leave earlier pages changed. Backup files alone provide no proof of
the connected radio's identity.

Programming entry sends one `0M PROGRAM\r` line at 9600 baud. On firmware
`1.03.AZM` over USB CDC and Bluetooth RFCOMM, a leading carriage return
elicits its own `?\r` response. The driver accepts only `0M\r`, including
when split across reads. The host waits 50 ms after that reply before
allowing a page command or exit byte. This interval is a host policy.
An unexpected reply closes the connection. [`Error::McpTimeout`] identifies
the transfer and reports the byte count for incomplete entry and page
replies. If cleanup reports
[`Error::McpWireBoundaryUnproved`], fully power cycle the radio before
sending further commands.

## Stored APRS and GPS settings

Use `image.settings()` to read beacon control, interval, `SmartBeaconing`
parameters, packet data rate, selected packet path, status text, waypoint
format, DCD sense and transmit delay. The packet path reader decodes only
the selected variant. The stored speed unit accompanies the
`SmartBeaconing` values.

Use `image.gps()` for the position source and NMEA sentence selection.
`my_position_selection()` returns CAT `MS` order (GPS 0, saved positions
1-5). Use `as_mcp_byte()` for the raw menu value (saved positions 0-4,
GPS 5). Address each of the five saved names and altitudes with a
zero-based [`types::gps::MyPositionSlot`]. Altitude is in whole metres.
The coordinate flags' hemisphere mapping remains unverified.

```rust
use kenwood_thd75::{MemoryImage, types::gps::MyPositionSlot};

# fn inspect(image: &MemoryImage) -> Result<(), Box<dyn std::error::Error>> {
let settings = image.settings();
let control = settings.beacon_control()?;
let status = settings.status_text(settings.status_text_slot()?)?;
let first = MyPositionSlot::new(0)?;
let name = image.gps().my_position_name(first)?;
let altitude = image.gps().my_position_altitude(first)?;
# Ok(())
# }
```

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

## Protocol coverage

The ordinary CAT API covers 51 mnemonics. It includes the bare `BE`
beacon action. The MCP engine handles `0M` separately. Service entry
and exit (`0G` and `0E`), the unresolved write `US` and write-only
`SR` are outside the ordinary API. The external reference describes
`SR` as a reset. Use the independent analog and digital scan resume
settings in menus 130 and 131.

The MCP-D75 1.03 schema exposes 400 writable fields out of 406 public
fields. `radio.GpsLogBitmap` overlaps protected calibration pages.
The five `MyPositionChannel` bytes have no verified setting domain.
Two private record types have no public menu properties. The registry
omits all of these writes.

On firmware `1.03.AZM`, use the qualified automation interface for
the repurposed `GM` and `GW` operations. Stock reads are unavailable on
that profile.

## Tests

Optional comparisons in `tests/spec_audit.rs` require an untracked,
third-party JSON fixture. They are ignored by default, so `cargo test` reports
the skipped coverage instead of counting unexecuted comparisons as passes.
Fixture-independent checks in that target still run normally.

Run the hardware regression with a stable USB serial path and the
duration in seconds per interface. On Linux, keep the radio's
`/dev/serial/by-id/` or `/dev/serial/by-path/` link in `USB_PORT`.
Resolving it to a numbered `ttyACM` device can break the next open
after an image read. Append a paired Linux Bluetooth address to
include a second connection.

Each leg and the combined run
report CAT exchanges, errors, timeouts, reconnects, restorations and
missed notifications during the checks and timed sampling. Image reads
and the optional tuning trial are outside those counters. Battery call
latency includes recovery and failures. The bounded histogram reports
nearest-rank p50 and p95 upper bounds in microseconds with bucket steps
of one microsecond or at most 1%. The maximum rounds up to a microsecond.
Linux also samples process RSS in KiB and open descriptors before and
after each leg and after each battery call. Compare start, end, peak and
signed change with the separate disconnected series taken before opening
USB and after each close. Missing process data appears as unavailable.

```sh
cargo run -p kenwood-thd75 --example link_regression -- "$USB_PORT" 60
```

Start with manual beaconing, TNC and auto information off, and at least
two thirds battery or charging. Leave both bands idle. Two full image
reads each reset USB on exit. The check compares all 500,480 bytes
and verifies identity, firmware, TNC, display, selected band and both
VFO records. It also checks receiver, PC output and NMEA selection.
It reconnects once per interface per round and samples the battery
at one-second intervals. A failed comparison reports all changed page
numbers, the first differing offset and total number of changed bytes.

Pass `--baseline backup.bin` before all other arguments to compare the
first image with a saved raw or `.d75` backup. A mismatch stops the run
before any trial or sampling. The final image must match the first.
Prefix the port with `--rounds 3` for three rounds. The default run
performs no memory writes. To exercise one journaled VFO change before
sampling, add `--tune <MHz>` after the optional round count. Start on
the selected VFO and choose a different supported frequency. The test
reopens the USB link before restoring the saved VFO and checking both
bands. For the Band B DV test only, use `--dv-mcp 223.040` in place of
`--tune`. This can write page 7. Save a backup first. A failure can
leave the change in place. Inspect the direct tuning journal before
attempting another change.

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
| `link_regression` | Exercise USB and optional Linux Bluetooth reconnects between two full image reads. |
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

On Linux, the first `ID` query on a newly authorized USB CDC connection
can time out on firmware `1.03.AZM`. For a fresh, uniquely identified
USB endpoint starting with `ID`, [`SerialTransport`] waits 200 ms, closes
the descriptor for 500 ms and reopens the same interface before sending
the query once. Allow for this time in the write timeout.

On Linux, a USB reset can change the number in `/dev/ttyACM*`. For a direct
ACM path without a USB serial number, the transport uses the physical
interface resolved through `/sys/class/tty` to reopen the same port. If
that interface is missing or ambiguous, reopening fails. An explicitly
selected stable alias remains the anchor. Call [`Radio::inspect_cat`] before
programming to retain the radio's own serial and model for the reconnect.
If a Linux USB reconnect gets no bytes after a successful `ID` write,
the driver can close and reopen the port up to twice more. Each attempt
has a four-second deadline. Recovery requires a clean protocol boundary,
a retained identity and an exact `ID` reply followed by matching `AE`
before restoring streams. Partial replies and failed writes stop recovery.

On Linux, pass an exact paired address to `EitherTransport::connect_rfcomm`
for channel 2. The first open has a 20-second deadline with one retry after
one second on a busy socket. A radio reset can leave the previous socket
busy. Reopening retries that error at one-second intervals within a
30-second deadline. Retries only open the same socket address and channel.
CAT inspection and immediate reconnect with matching serial and model were
verified on Fedora Asahi Remix 45 with TH-D75 firmware `1.03.AZM`.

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
