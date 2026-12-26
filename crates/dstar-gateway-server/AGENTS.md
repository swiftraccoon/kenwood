# dstar-gateway-server

A D-STAR reflector. How the three D-STAR crates share the work, and why, is in
`crates/dstar-gateway/ARCHITECTURE.md`.

## The reflector

- `polaris` is a `DExtra` reflector for tests. The library enables all three
  protocols by default, so do not take the settings of the program for its
  defaults.
- The library prints nothing. The log and the exit code of `polaris` come from
  `cli-console`.
- `ProtocolEndpoint` is one pipeline for all protocols and reads each datagram
  once, with `Packet::decode`. What differs between the protocols belongs to the
  codec of `dstar-gateway-core`. Only three things are here: `wire.rs` chooses
  refusals and keepalives, `transcode.rs` writes voice for members who speak
  another protocol, `streams.rs` repeats headers.
- A module follows one stream, known by protocol, address and stream number,
  because stations can choose equal numbers. Every endpoint has its own table of
  streams, and follows those of the other protocols in it too.
- `streams.rs` counts received frames to know when a header is due. It does not
  look at the numbers in the frames, which a station can get wrong.
- Voice of all protocols counts for the one limit of a client,
  `tx_rate_limit_frames_per_sec`. Check it first when frames are missing.
- A refused request always ends the session of its station.
- A new packet or limit comes from `xlxd` or `ircDDBGateway`. Cite the line and
  add it to `crates/dstar-gateway/REFERENCES.md`.

## Tests

- Tests use loopback sockets and port 0, because another program can hold the
  standard ports.
- `tests/common/station.rs` writes the packets of a station for the integration
  test and for the tests of the endpoint, which include it by path. A test of
  the endpoint runs for every protocol unless its rule holds for some only.
- `tests/compile_fail/` holds a program that must not compile. After a change of
  an error message or of the API, write its `.stderr` file anew:

```bash
TRYBUILD=overwrite cargo test -p dstar-gateway-server --test trybuild_compile_fail
```
