# dmr-rewind-core (sans-io)

Codec for the datagrams of BrandMeister REWIND on the service Open DMR Terminal.
`dmr-rewind` is its tokio shell and owns the socket, the clock, the login and
the session.

## Rules

- Open DMR Terminal is the only access mode. The service Simple External
  Application (UDP 54005, credentials from an administrator) stays
  unimplemented: its packets decode as opaque bytes, and no API builds that
  mode's configuration.
- The implementation is independent. `go-brandmeister` (MIT) is the reference
  for the structure. `DigestPlay`'s `Rewind.h` and DJ4CK's `pyspot_rx` are
  GPL-3.0 and serve for comparison only; no code from them may enter this
  GPL-2.0-or-later crate.
- The declared payload length must equal the rest of the datagram. A bad
  signature, a truncated payload, trailing bytes, an oversized datagram and a
  wrong length of a fixed payload are errors. An unknown packet type is none: it
  keeps its bytes.
- The two DMR IDs of a full link control are 24-bit big-endian. All other
  numbers are little-endian.
- A code without a name keeps its value and is written back unchanged. An
  `Unknown` variant never holds a code that has a name.
