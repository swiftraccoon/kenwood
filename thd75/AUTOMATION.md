## V1.03.AZM closed-loop automation

`Radio::qualify_automation()` requires the V1.03.AZM identity and ABI 3
runtime. It checks the regions listed below without hashing the entire image.
Qualification verifies the exact model and firmware identity, every patched
hook, the complete 1,300-byte runtime, the ABI 3 reply, crossing-read refusal,
and stable metadata before returning an exclusive `AutomationSession`.

The session can issue a complete 40 ms key tap and capture one stable 240×180
RGB565 frame. Capture acceptance requires an advancing generation, identical
even-seqlock metadata around the transfer, exact geometry/format fields, and a
matching host-computed IEEE CRC-32. The compressed path must decode to exactly
86,400 bytes; malformed RLE poisons the session, while an explicit firmware
overflow selects the raw aperture.

On macOS, `ScreenFrame::recognize_text()` combines native-resolution and
deterministically enlarged Vision passes. `require_unique_text()` then applies
case-sensitive exact text, confidence, and normalized-screen ROI conditions.
A successful key reply alone is never a UI assertion.

Run the retained MENU round trip:

```text
cargo run -p kenwood-thd75 --release --example automation_probe -- \
  --exercise-menu --expect-baseline-text 146.940 --expect-menu-text Menu
```

Probe one selected-menu transition:

```text
cargo run -p kenwood-thd75 --release --example automation_probe -- \
  --menu-navigation-key 05 --expect-navigation-text APRS
```

The separate `automation_tap` recovery helper requires exact qualification;
use it to execute one key when deliberately recovering an already-known UI state:

```text
cargo run -p kenwood-thd75 --release --example automation_tap -- \
  01 146.940 /private/tmp/thd75-menu-recovery
```

### Guarded input and menu audit

The exact ABI query is also the guarded-input session boundary: it seqlock-
invalidates any snapshot retained from an earlier qualified session before it
replies. Requalification therefore never inherits a stale input lease, and a
new `capture_screen()` must precede every guarded operation after qualification.

After `capture_screen()`, V1.03.AZM gives that session one short-lived guarded-input
lease. `guarded_tap_key()` or `guarded_tap_keys()` consumes the lease exactly
once. The latter accepts one to three keys. Before each press, the firmware
byte-compares the live 86,400-byte framebuffer with the frozen raw snapshot. A
match dispatches the press and the host always attempts its
release; a mismatch returns an authenticated `ContextChanged` outcome without
pressing or releasing that key. A 1.5-second dispatch-exchange deadline starts
as the first guarded press begins; post-ACK metadata validation is outside that
bound. After transfer, metadata, and CRC validation, the host may hold the
lease for at most five seconds while performing semantic checks before I/O;
raw frame-transfer time is excluded because firmware's live comparison is the
actual context guard. Exact command-count and seqlock continuity authenticate
every receipt and the final outcome. Cancelling after
a successful press can prevent its release, poisons the session, and requires
reconnect plus explicit UI recovery.

`guarded_decimal_route()` sends all three decimal digits in one
`GM RDDD,SS` exchange. Firmware performs one full-frame guard before any input,
then emits all three press/release pairs synchronously with zero hold. One
command-4 metadata receipt authenticates the packed route, guard count `1`,
either completed taps/event mask `3`/`0x3F` or `0`/`0x00`, status,
command-count +1, and seqlock +2. This removes all host transport, OCR, and
filesystem gaps between digits. It does not remove the residual race in which
a concurrent writer changes an already-compared framebuffer word. An
authenticated refusal is always before the first digit and leaves the session
usable; ABI 3 rejects every partial-refusal receipt. Recovery never assumes an
undocumented numeric-entry timeout.
Zero-hold behavior counts as verified only after the live runner opens harmless
information page 991, matches the exact Version / V1.03.AZM screen, and
restores the exact baseline frame.

After independently validating the snapshot's screen semantics, the core host
sequence is:

```rust,no_run
use kenwood_thd75::radio::automation::{
    GuardedDecimalRoute, GuardedKeyResult,
};

# async fn guarded_route_example<T: kenwood_transport::Transport>(
#     mut radio: kenwood_thd75::Radio<T>,
# ) -> Result<(), Box<dyn std::error::Error>> {
let mut session = radio.qualify_automation().await?;
let menu = session.capture_screen().await?;
// Establish the expected screen with an application-specific pixel/OCR check
// before using `menu` as the guarded-input lease.
let outcome = session
    .guarded_decimal_route(&menu, GuardedDecimalRoute::new([9, 2, 0])?)
    .await?;

if outcome.result() != GuardedKeyResult::Dispatched {
    return Err("guarded menu route was not fully dispatched".into());
}
# Ok(())
# }
```

`automation_audit` uses that one-command path for complete decimal menu routes;
it never sends overloaded numeric keys through the ordinary tap path. The
runner derives and validates this exact partition from the reviewed V1.03
manual: 162 typed value or information pages are entered and validated, 14
row-only safe-inspection pages are entered under page-specific read-only screen
oracles, and 41 leaves are located but never entered (16 destructive or
external actions and 25 multi-record or editor pages). Together those classes
cover all 217 menu rows
without overlap. Startup canaries and home-profile checks use three captures;
ordinary menu checks use one firmware-authenticated stable capture after the
settle delay. Exact menu titles, numbered-row or singleton-submenu locators,
typed values, BMP, OCR and metadata captures, and restoration to the reviewed
dual-band home profile are recorded in JSONL. The audit hashes body and
selected OCR text with SHA-256 for menus 516 (APRS Object),
651 (My Callsign), 934 (Pairing Mode), 935 (Bluetooth Device Information), and 946 (Secret Access
Code). Redaction follows the known menu-audit context, so missing or duplicate
title OCR cannot disable it. Incidental callsigns, messages, and device data
can remain elsewhere, so treat all JSONL, BMP, and binary-snapshot artifacts as
private.

The home oracle compares every RGB565 pixel except full-width row ranges
`y=[0,20)`, `y=[31,45)`, and `y=[131,145)`, plus the live RF S-meter rectangle
`x=[0,151), y=[90,101)` on the 240x180 framebuffer. The S-meter exclusion is
only that exact 151x11 rectangle, not its full-width rows. Ordered frequency
and mode text anchors remain mandatory.

An entered current-value page receives `[MODE]` as the next and only ordinary
key, followed by an exact numbered-row proof. A safe-inspection page is even
more restrictive: OCR must first prove the literal `Back` in the bottom-left
soft-key region, with every matching high-confidence observation overlapping
at one rendered locus. Only then may the runner interpret `[MODE]` as Back and
dispatch it once. A missing Back locus or matching candidates at distinct loci
fails closed without a key press. Character-editor leaves 564 (Reply Message
Text), 583 (`UIdigi Aliases`), 594 (Message Group Code), 595 (Bulletin Group
Code), 652 (RPT1), 653 (RPT2), 654 (Device Information), 903 (Power-on Message),
and 946 (Secret Access Code) are therefore never entered. Menu 654 is
explicitly locate-only, not a safe inspection: its page exposes `Space` and
`Clear` editor controls. Menu 946 is likewise locate-only because its Secret
Access Code page is a character editor, not a read-only inspection surface.
These editor-specific soft-key surfaces can put an operation such as `Space`,
rather than `Back`, at bottom left; locating their exact numbered rows does not
authenticate a safe exit from the editor.

Menu 710 is the stock V1.03 singleton-submenu exception. `FM Radio List` is the
only reviewed leaf beneath the exact `FM Broadcasting` / `71-` / selected
`Memory` page. Activating that selection can enter the multi-record list, so
the runner treats the exact title, prefix, 24-pixel selection band, Back/OK
controls, and one-leaf manifest relationship as the terminal non-entry locator.
It does not send the activation key.

Before and after the screen audit, the runner byte-compares the 350 complete
MCP pages spanned by all 400 generated menu-field descriptors. That comparison
covers final state only: an intermediate write followed by a restoring write is
invisible to it, and it excludes the other 1,605 MCP pages and non-MCP
transient or volatile state.

Menu 134 has one stock V1.03 prerequisite: its Priority Scan page refuses to
open when the Pri special-memory record is empty. The runner requires Priority
Scan to be Off, fsyncs owner-private copies of complete MCP pages `0x0031` and
`0x00F7`, and leaves an existing valid Pri record unchanged. If Pri is empty,
it temporarily copies only stock WX1's retained flag byte and exact 40-byte
162.550 MHz FM simplex record. Compare-and-exchange writes the data page before
the validity flag; cleanup invalidates Pri first, restores the data page, and
then rereads both full pages for byte-exact equality. Those two pages are
verified independently because they are outside the 350-page menu-field
snapshot. The durable `menu-134-pri-pages-before.bin` artifact remains the
recovery source if power or the process is lost between the ordered writes.

The runner's first CAT/MCP operation is exact `1.03.AZM` qualification. It then runs the
missing-snapshot, changed-context, and live zero-hold 991 canaries before any
MCP access. After the before-audit MCP snapshot it requalifies V1.03.AZM and requires
the exact initial home framebuffer before auditing leaves.

Those menu numbers, labels, option order, setting semantics, UI resources, and
generated MCP offsets remain applicable to stock V1.03. The custom-overlay-only
parts are the `GM`/`GW` transport, framebuffer/key guard, absolute runtime
addresses, and Menu 980 USB-storage apply behavior.

Run the full audit into a new owner-private absolute directory:

```text
cargo run -p kenwood-thd75 --release --example automation_audit -- \
  --port /dev/cu.usbmodem1234 --output-dir /private/path/new-audit-directory
```

Use `--device TH-D75` instead of `--port PATH` for native Bluetooth. The two
endpoint options are mutually exclusive; omitting both preserves the existing
`TH-D75` Bluetooth default.

Use `--menu 991` for one leaf, or `--start NUMBER --limit COUNT` for a bounded
slice. Only complete 217-leaf coverage can report `FULL_PASS`; explicit subsets
report `SCOPED_PASS`. The runner requires macOS Vision; radio transport may be
an explicit USB CDC path or native Bluetooth. It writes its captures only
beneath the requested owner-private output directory.

### Exact-screen round trips

`AutomationSession::guarded_round_trip` takes one or more steps. Each step
pairs an independently checked reference frame with a MENU, MODE, Up or
Down key. Use only known navigation screens where these keys have a
verified effect. Keep pairing and passkey prompts outside the sequence.

This example uses previously captured reference frames for the home and
top-level Menu screens. Every pixel must match, including meter and clock
indicators. The session captures the current display before each guarded
tap and waits 140 ms after each authenticated release before capturing
again. The returned snapshot must equal the starting pixels.

```rust,no_run
use kenwood_thd75::radio::automation::{
    AutomationSession, AutomationSnapshot,
    workflow::{NavigationError, NavigationKey, NavigationStep},
};
use kenwood_thd75::screen::ScreenFrame;
use kenwood_transport::Transport;

async fn check_menu<T: Transport>(
    session: &mut AutomationSession<'_, T>,
    home: &ScreenFrame,
    menu: &ScreenFrame,
) -> Result<AutomationSnapshot, NavigationError> {
    let open = NavigationStep { before: home, key: NavigationKey::Menu };
    let close = NavigationStep { before: menu, key: NavigationKey::Menu };
    session.guarded_round_trip(open, &[close]).await
}
```

At the first mismatch, refusal, timeout or transport error the sequence
stops. No cleanup keys are sent. A tap may have run even if its receipt
failed. Inspect the display before further input and reconnect if the
session is invalid. Cancelling during a key exchange can leave a key held.

### Experimental PC pairing on macOS

Use USB with Menu 930 enabled and the English top-level Menu visible.
First verify zero-hold routing with the Menu 991 round trip above.
`AutomationSession::enter_bluetooth_pairing_mode` checks two matching
frames, sends Menu 934 once, and requires a recognizable countdown.
Use `PairingWindow::observe` to read the display. Confirm passkeys manually.
Afterward return to the original Menu to check for identical pixels.
The monitor sends no confirmation or exit keys. If a check fails after
dispatch, inspect the radio before further input. Pairing screen recognition
is unverified on hardware. Check the serial connection separately with CAT.
