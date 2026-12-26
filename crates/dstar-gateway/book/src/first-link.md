# A first link

The workspace has a reflector for tests, which needs neither the internet nor a
registered callsign. Start it in a terminal:

```bash
cargo run -p dstar-gateway-server --bin polaris
```

Link to its module A in a second one:

```bash
cargo run -p dstar-gateway --example connect -- N0CALL XRF000 127.0.0.1:30001 A
```

It prints for one minute what happens there. At first only the keepalives of the
reflector arrive, one in a second:

```text
linked to XRF000 A at 127.0.0.1:30001
Connected { peer: 127.0.0.1:30001 }
Keepalive { peer: 127.0.0.1:30001 }
```

Send something in a third terminal, 1.2 seconds of silence:

```bash
cargo run -p dstar-gateway --example send_voice -- W1AW XRF000 127.0.0.1:30001 A --transmit
```

The second one then shows a `VoiceStart` with the header, 60 times a
`VoiceFrame`, and a `VoiceEnd`.

## The program

This is `connect`:

```rust,no_run
{{#include ../../examples/connect.rs}}
```

- `Connector::connect` looks up the host, logs in if the protocol is `DPlus`,
  and asks one address after the other for the link. Its documentation has the
  time limit of each step.
- `next_event` returns what happens. It can be cancelled, as `timeout_at` does
  here, without losing an event. After the end of the session it returns `None`.
- `disconnect` ends the link and waits up to two seconds for the reflector to
  confirm. This reflector speaks `DExtra` and does not confirm; the link is over
  all the same.

## Another reflector

Give its name, its address with the port, and the module. A `REF` reflector
takes only callsigns that are registered with the `DPlus` login server. Use your
own callsign, and `send_voice` only when nobody minds: everybody on the module
hears it.

Next: [a program of your own](own-program.md).
