# dstar-gateway

Sockets, clock and tasks around `dstar-gateway-core`, for the side of a station.
How the three D-STAR crates share the work, and why, is in `ARCHITECTURE.md`.

## Shared by all programs: do not write it again

- `tokio_shell::Connector` links to a reflector of any protocol: name lookup,
  login, one handshake after the other, session. A step or a limit that one
  program needs goes into it.
- `tokio_shell::drive_connecting` does one handshake, for code that opens its
  socket itself.
- `tokio_shell::fresh_stream_id` makes the number of a stream to send.
- `AsyncSession` and `dstar_gateway_core::Event` are the same for every
  protocol. A program matches on `Event` and defines no copy of it.

## Sessions

- Everything but `blocking_shell` reads tokio's clock, so that a test can pause
  it. A session in `tokio_shell` gets the time from `tokio_shell::now`.
- An error of `Session::handle_input` ends the session. A datagram that cannot
  be read is not one: the core ignores it. Keep that decision in the core, and
  do not catch errors in the loop.
- Receiving fails when a sent datagram found no program: on Windows always, on
  other systems if the socket is connected. Ask `is_datagram_error` of the core
  before an error of a socket ends anything.
- These lines in the log tell what happened to a session:

| Line | Meaning |
|---|---|
| `session loop exited cleanly` | the link ended or the handle was dropped |
| `session loop exited with error` | it failed; the line has the error, usually of the socket |
| `ignored a datagram that is no packet of the protocol` (debug) | normal, reflectors send such packets |

- `AuthClient` tries the addresses of the server one after the other. It does
  not follow RFC 8305 (Happy Eyeballs).

## Documents

- The first lines of each document say what it is for. A fact stands in one of
  them and nowhere else.
- `CHANGELOG.md` covers all three D-STAR crates. The workflow `changelog.yml`
  refuses a pull request that changes their Rust files and not this one.
- `REFERENCES.md` has a row for each citation of a public source in the three
  crates. A new citation gets its row in the same change. Before you change a
  revision there, compare every cited line with the new one.
- `book/` is the only mdBook of the workspace, and `lint.sh` builds it. The page
  `first-link.md` includes `examples/connect.rs`, and the doctests compile the
  program of `own-program.md`.

To read the cited lines, clone the sources into the git-ignored directory `ref/`
and check out the revisions that `REFERENCES.md` names:

```bash
git clone https://github.com/g4klx/ircDDBGateway ref/ircDDBGateway
git clone https://github.com/LX3JL/xlxd ref/xlxd
```

## Tests

- Ordinary tests use fake reflectors on the loopback interface
  (`tests/common`).
- `tests/hardware.rs` links to real reflectors, and one test sends voice that
  others hear. It needs the feature `hardware-tests`, `--ignored` and, to send,
  `DSTAR_TEST_TX_OK=1`. Remove none of these conditions. The file lists its
  variables.
- `tests/conformance.rs` reads captured traffic, which is not committed; see
  `tests/conformance/corpus/README.md`.
- `tests/compile_fail/` holds programs that must not compile. After a change of
  an error message or of the API, write their `.stderr` files anew:

```bash
TRYBUILD=overwrite cargo test -p dstar-gateway --test trybuild_compile_fail
```

- The fuzz targets are in `crates/dstar-gateway-core/fuzz`.
- `examples/common` reads the arguments that describe a link. An example that
  sends to others does so only with an argument that says it.
