# aprs

No I/O, no clock. Builds on `ax25-codec` and `nmea-codec`. The layering rule is
in the root `AGENTS.md` section `Workspace boundaries`.

## Rules

- What depends on the time takes an `Instant` from the caller, and says when it
  has something to do again: `next_due`, `next_expiry`. Building a packet and
  matching a path take none.
- Compare stations by callsign and SSID, also in the keys of caches. Their type
  is the one of `ax25-codec`. Only the messenger knows stations by a
  `DirectMessageAddressee`: a message from the Internet can have a sender whose
  name is no address on the radio.
- A place is an `nmea_codec::Position`. Each of its text forms has one reader
  and one writer, in the module `coordinates`. Mic-E takes its degrees and
  minutes from there.
- Builders, the messenger and the digipeater return an `Ax25Packet`. Who owns
  the link frames it; KISS does not belong here.
- The caller chooses source, tocall and path, and this crate names no program or
  radio of its own. A Mic-E report takes no tocall, as its destination is the
  latitude.
- What is sent has a type in the module `reports`, whose texts are checked. The
  types of received reports take none of these texts, and nothing changes them:
  the comment, weather and extensions of a position are read from the same text.
- A received report is not refused for its free text (comments, status texts,
  message texts). `free_text` reads it. Names, addressees, times and numbers are
  read strictly.
- Weather and telemetry are read up to the first text that is no measurement.
  The comment begins there, and the report is not refused for it.
- The reader of each report begins with `without_line_end`, because many modems
  add one. No packet that is sent ends with one.
- Direct messages and bulletins have an addressee and a text type each, because
  `{` begins an ID in the one and is text in the other.
- An `AprsQuery` is written as it was read, apart from spaces and a line end
  behind it. A text that its variant cannot give back is an `Other`.
- The text of a message or bulletin to send has at most 67 bytes, that of a
  `PARM.` or `UNIT.` message 68.
- A full queue of packets to send is an error, and what is in it stays. The
  oldest station of a full `StationList` and the oldest received message of the
  messenger leave for a new one. The digipeater does not repeat a packet that it
  has no room to remember.
- `packet_to_send` changes nothing, and `commit_send` counts the attempt after
  the packet is written. A caller that is cancelled between them loses nothing.
- After its last attempt a message waits one more interval for the
  acknowledgement.
- A clock that goes back ends no wait and forgets no duplicate.
- `!DAO!` begins with the datum. Keep the digits of an unknown one, without a
  scale. `AprsPosition::position` includes the digits of a known one.
- The module `frequency` is the one reader and writer of an announced frequency.
  The first text that is no field ends the reading and is no error. Its types
  hold only values that have a form in the text, so that each can be written.
- `dprs` has only what a D-PRS sentence adds to a packet: the checksum, sources
  that are no AX.25 addresses, and the limit of 300 bytes. How a line gets out
  of the slow data of D-STAR belongs to `dstar-gateway-core`.

## Tests

- Each file in `tests` names the dependencies it does not use:
  `use thiserror as _;`.
- `cargo nextest run -p aprs --test campaign_reference --no-capture` prints one
  packet of each form, to compare with what APRS-IS shows. It opens nothing.
- `fuzz` is a workspace of its own. A new target needs a `[[bin]]` in its
  `Cargo.toml` and a row in `.github/workflows/fuzz.yml`.
