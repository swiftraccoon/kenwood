# dstar-gateway-server

A D-STAR reflector. How the three D-STAR crates share the work, and why, is in
`crates/dstar-gateway/ARCHITECTURE.md`.

## The reflector

- The library prints nothing. It logs with `tracing`, and leaves the command
  line and the signals to the program, such as `polaris`.
- The time of a reflector comes from one place, `ProtocolEndpoint::run`. This
  reads tokio's clock, which a test can put forward, and passes the time on.
- `ProtocolEndpoint` is one pipeline for all protocols and reads each datagram
  once, with `Packet::decode`. What differs between the protocols belongs to the
  codec of `dstar-gateway-core`. Only three things are here: `wire.rs` chooses
  refusals and keepalives, `transcode.rs` writes voice for members who speak
  another protocol, `streams.rs` says which header a station gets that links
  during a stream.
- A module follows one stream, known by protocol, address and stream number,
  because stations can choose equal numbers. Every endpoint has its own table of
  streams, and follows those of the other protocols in it too.
- A station that began while another one had the module starts late, with the
  next header of its stream: `late_start` in `endpoint.rs`. Voice on the bus
  between the endpoints has the header with every part, so that the others can
  do the same.
- `streams.rs` counts received frames to know when `DPlus` members get the
  header again. It does not look at the numbers in the frames, which a station
  can get wrong.
- Voice of all protocols counts for the one limit of a client,
  `tx_rate_limit_frames_per_sec`. Check it first when frames are missing.
- A refused request always ends the session of its station.
- Every stream that a module carries has one start and one end, in the events
  and for the members, also if its station falls silent, unlinks or is removed.
  `streams.rs` knows which streams these are; a session knows only what its
  station sends. Each endpoint ends a stream for its own members, so no end
  depends on the bus between the endpoints.
- A station has one link at a time, because its unlink can get lost and it can
  begin anew with other settings. `xlxd` links it to both modules then.
- The lines of the log about stations are made from the events, in `report.rs`.
  So the log and `Reflector::events` tell the same.
- A new packet or limit comes from `xlxd` or `ircDDBGateway`. Cite the line and
  add it to `crates/dstar-gateway/REFERENCES.md`.

## Tests

- Tests use loopback sockets and port 0, because another program can hold the
  standard ports. The log of a reflector has the port that it got.
- A test with sockets does not leave tokio's clock paused: it would jump to the
  next limit while a datagram is on its way. `skip` in `tests/reflector.rs` puts
  it forward and lets it run again.
- `tests/common/station.rs` writes the packets of a station for the integration
  test and for the tests of the endpoint, which include it by path. A test of
  the endpoint runs for every protocol unless its rule holds for some only.
- `tests/compile_fail/` holds a program that must not compile. After a change of
  an error message or of the API, write its `.stderr` file anew:

```bash
TRYBUILD=overwrite cargo test -p dstar-gateway-server --test trybuild_compile_fail
```
