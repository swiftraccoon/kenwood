# aprs-is

Tokio client of APRS-IS. It owns the socket and the clock. The layering rule is
in the root `AGENTS.md` section `Workspace boundaries`.

## Rules

- `ax25-codec` divides a line at its separators (`PacketText`) and writes the
  addresses of a packet. This crate checks the names, which on APRS-IS are more
  than AX.25 addresses, and keeps each asterisk where it stands.
- The information stays bytes here. Whoever wants to know what a packet says
  decodes it with `aprs`.
- `gated_from_rf` follows <https://www.aprs-is.net/IGating.aspx>. Each of its
  rules holds for the packet that was heard and for the one inside of a
  third-party packet. The names of the inner one are those of APRS-IS.
- The default server and port are set in `AprsIsConfig::new`.
- `AprsIsFilter` has only some of the clauses that servers know. Look into the
  documentation of the servers before you add one.
- `AprsIsFilter::raw` and `with_raw_filter` check that a text cannot leave its
  place in the login line, and not whether a server understands it.
- The client connects again only when its caller asks for it.
- A packet needs `LoginState::Verified`, which only the answer of the server
  gives. `Passcode::Number` is not enough.
- `next_event` can be cancelled at any time without losing bytes. A send that
  was cancelled ends all sending until `reconnect`, since a part of the line may
  be with the server.

## Tests

- The tests connect to servers on `127.0.0.1` that they start themselves. No
  test connects to the network.
- `examples/monitor.rs` has the name of an example of `kenwood-thd75`, and both
  use one target directory. Always name the package:
  `cargo run -p aprs-is --example monitor`.
