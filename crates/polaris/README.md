# polaris

A D-STAR reflector for tests on your own computer. It needs neither the internet
nor a registered callsign. Stations link to one of its modules by `DExtra` and
hear each other.

## Start

```sh
cargo run -p polaris
```

It takes links from this computer on UDP port 30001. Link to its module A from a
second terminal:

```sh
cargo run -p dstar-gateway --example connect -- N0CALL XRF000 127.0.0.1:30001 A
```

This prints `linked to XRF000 A at 127.0.0.1:30001`, and then for one minute
what happens there. Let another station talk from a third terminal. This sends
1.2 seconds of silence:

```sh
cargo run -p dstar-gateway --example send_voice -- W1AW XRF000 127.0.0.1:30001 A --transmit
```

The log of `polaris` says who links and who talks, and the reason when that
ends. Ctrl-C ends the reflector.

[`sextant`](https://github.com/swiftraccoon/kenwood/tree/main/crates/sextant)
and
[`stargazer`](https://github.com/swiftraccoon/kenwood/tree/main/crates/stargazer)
say how to listen to it and how to record it.

## Take links from the network

```sh
cargo run -p polaris -- --bind 0.0.0.0:30001
```

Everybody who reaches this port can link and talk then.

## Other settings

This one has only the module C, and names itself `XRF000`:

```sh
cargo run -p polaris -- --callsign XRF000 --modules C
```

`cargo run -p polaris -- --help` has all options and the exit codes, and says
how to choose what goes to the log.

## Limits

It speaks `DExtra` only, and nobody is refused or may only listen. With the
library
[`dstar-gateway-server`](https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-gateway-server),
a program of your own can also take `DPlus` and `DCS` links and decide about
each station. The README of the library says what the stations hear and how many
can link.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
