# dstar-gateway-core

Packets, sessions and slow data of D-STAR reflectors, without I/O. How the three
D-STAR crates share the work, and why, is in
`crates/dstar-gateway/ARCHITECTURE.md`.

## Boundaries

- **The crate must never call `Instant::now()`.** Whatever needs the time takes
  `now`. `dstar-gateway` and `dstar-gateway-server` read the clock.
- All programs read slow data with `SlowDataCollector` and send the blocks of
  `SlowDataTextMessage` and `GpsLine`. None pairs or scrambles fragments itself.
- A line of GPS data leaves this crate as text. What it says belongs to
  `aprs::dprs` (D-PRS) and `nmea-codec`; no coordinate type belongs here.
- `mmdvm::dstar` records the echo of a modem itself, with its own limit. `echo`
  here records and returns a stream and nothing more.
- `ircDDBGateway` and `xlxd` are the reference for the protocols of
  **reflectors**, never for CAT or MCP of a radio.
  `crates/dstar-gateway/REFERENCES.md` has the revisions. Cite them as
  `ircDDBGateway/Common/HeaderData.cpp:590`.

## Conversions

There is one way for each. No trait stands beside a function that does the same,
and no accessor beside a `From`.

| Between a value and | In | Out |
|---|---|---|
| text | `str::parse`; rules and errors stand at `impl FromStr` | `Display`; `text` where received bytes can be no text |
| the bytes of a packet | `from_wire_bytes`, `from_bytes`, `from_padded_bytes` | `as_bytes`, `to_bytes` |
| a number | `const fn new`, which returns an `Option` for use in constants | `get` |
| another value | `From`, `TryFrom` | `From`, `TryFrom` |

- `Module` is a letter: `TryFrom<char>` and `TryFrom<u8>` take a capital, as it
  stands in a packet. `parse` takes both cases, as people type it.
- `HostName` and `GpsLine` take `checked_text_traits!` and therefore have a
  public `new(&str)`, like every text value of the workspace. Texts and examples
  show `parse`.

## Reading packets: do not make it stricter

- `Packet::decode` reads the packets of both directions, because the bytes do
  not tell who sent them. What is odd in a packet goes to the `DiagnosticSink`.
- `SessionCore::handle_input` writes a debug line for a datagram that is no
  packet, and goes on. **Never** pass a `DecodeError` on with `?` there: it ends
  the loop of the session.
- Unknown lengths are normal: `REF030` sends ten bytes after the end of every
  voice stream.

## Protocol facts for changes

- RPT1 of a header is the station with its module, RPT2 the reflector with its
  module. `DstarHeader::for_relay` writes them; do not swap them.
- `Module` allows A to Z. Each reflector has its own choice: `xlxd` at `bf5d014`
  has A to J (`main.h:64`, `creflector.cpp:559-566`), compares the module in
  RPT1 with them, and logs another one (`cdplusprotocol.cpp:209-250`).
- The packets of `DCS` name the reflector. The program has to give that name;
  never derive it from the address or assume one.

## Lists of reflectors

- `hosts` is the one place that reads and merges lists of reflectors.
  `HostDirectory::insert` decides which of two entries counts.
- A malformed line refuses its whole list. Never skip it or guess a port.
- Anybody can change the list of the XLX registry on its way, because it comes
  over plain HTTP. Its entries have the lowest rank and never replace another
  one. No program of this workspace fetches it.
- Names, default ports and the first letters of reflector names are in
  `ProtocolKind`, and in no program.

## Tests

- The tests of both sessions run for every protocol, with the packets of
  `src/session/fixtures.rs`. The control packets there and all packets in
  `tests/codec.rs` are written by hand, so that no encoder checks itself.
- `tests/compile_fail/` holds programs that must not compile. After a change of
  an error message or of the API, write their `.stderr` files anew and read the
  difference:

```bash
TRYBUILD=overwrite cargo test -p dstar-gateway-core --test trybuild_compile_fail
```

- The fuzz targets in `fuzz/` need nightly: `cargo +nightly fuzz list`, then
  `cargo +nightly fuzz run <target>`.
