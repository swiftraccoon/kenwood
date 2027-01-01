# nmea-codec

No I/O, no clock. Leaf crate: no workspace path dependencies. The layering rule
is in the root `AGENTS.md` section `Workspace boundaries`.

## Rules

- This crate alone frames sentences, computes their checksum and holds
  `Latitude`, `Longitude` and `Position`, with the grid square of one and the
  distance and the bearing between two of them. Another crate that needs a
  sentence, in a test too, makes it with `RawSentence::new`.
- A decoded sentence says what the line says. What a receiver's sentences mean
  together belongs to `FixReader`; how old a fix is belongs to the caller, who
  has the clock.
- `Waypoint` reads a line from both ends, because the radio writes commas and
  asterisks of a name as they are. Keep it apart from `RawSentence`, which
  refuses a second asterisk.
- State a fact about a radio with its model and firmware.
- Tests use made-up positions.
