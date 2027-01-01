# How the D-STAR crates share the work

For people who change `dstar-gateway-core`, `dstar-gateway` or
`dstar-gateway-server`, or who build a driver of their own: which crate does
what, and why. What an item does stands in its documentation. The public source
of each rule of the protocols stands in [REFERENCES](REFERENCES.md).

## The three crates

| Crate | Does | Leaves to others |
|---|---|---|
| `dstar-gateway-core` | reads and writes packets, follows a link from both sides, reads and writes slow data, merges lists of reflectors | sockets, clock, tasks |
| `dstar-gateway` | runs a link for a station: name lookup, login, UDP socket, clock, task | |
| `dstar-gateway-server` | runs a reflector: UDP sockets, clock, who may link, limits, who hears whom | |

`dstar-gateway` and `dstar-gateway-server` do not know each other. Neither
exports the types of the core again, so a program depends on the core as well.

## A link from the side of a station

```text
program  <-- commands, events -->  task  <-- datagrams -->  reflector
         AsyncSession                Session<P, Connected>
```

The task owns the session and the socket. `AsyncSession` reaches it through two
queues. With the feature `blocking` there is no task: each call of
`BlockingSession` moves the session on.

`Connector` does everything before that: lookup, login, and the handshake with
one address after the other. `drive_connecting` is the handshake alone.

## A reflector

```text
datagram --> ProtocolEndpoint --> ServerSessionCore of the station
                   |                      |
                   |<------ events -------+
                   +--> stations on the module with the same protocol
                   +--> endpoints of the other protocols --> their stations
                   +--> log, and the program: who links, who talks
```

There is one endpoint for each protocol, with its own socket and task. It
decides who may link, and which station a module carries. Stations with the same
protocol get a voice datagram as it came. For the others, the endpoint of their
protocol writes it anew.

A session reports what its station sends. The endpoint adds what follows from
the time and from its decisions, such as the end of a stream that stopped.

## Errors

| Error | Of |
|---|---|
| `DecodeError` | a datagram that is no packet |
| `TypeError`, `TextFieldError` | a value or a text that does not fit |
| `StateError` | an operation that the state of a session does not allow |
| `AuthResponseError` | the answer of the login server |
| `dstar_gateway::tokio_shell::ShellError` | a running session: refused operation, socket, task |
| `ConnectError`, `LinkError`, `AuthError` | the way to a link |
| `dstar_gateway_server::ReflectorError` | a reflector or one of its endpoints |

The core has no I/O error. An error of the other two holds the one that caused
it.

## Decisions

### The core does no I/O and reads no clock

A test passes in the bytes and the time and compares what comes out, without a
network and without waiting. The tokio task, the blocking session and the
reflector follow the same rules.

The price: a program without `dstar-gateway` writes the loop itself, and has to
empty the queues of the session, which have no limit.

Rejected: a session with a socket, because its tests would need a runtime and
real time. Rejected: a trait for sockets, because time and cancellation would
need traits as well, and the drivers that exist do without.

### The state of a link is in the type and is checked as well

`Session<P, S>` has only the methods that its state allows: voice cannot be sent
before the link stands, and `DPlus` cannot link before its login. The compiler
finds these mistakes.

A datagram or a timeout can still end the link behind the type. So every method
also checks the state and returns `StateError::WrongState`.

The type parameters end where they rule out nothing. `SessionCore`, `Event`,
`AsyncSession` and the whole server have the protocol as a value, so a program
that reads its reflector from a file has one path for all protocols.

Rejected: one type with an enum for the state, because every method would exist
in every state. Rejected: a server session with its state in the type, because
the next datagram decides that state, not the program.

### One packet type for both directions

A reflector returns polls unchanged, and in `DPlus` also link and unlink
requests, so the bytes do not tell who sent them. `Packet` therefore covers
both directions, and each session ignores what its side never receives.

A test that encodes and decodes cannot find a mistake that both share. The
packets in the tests are therefore written by hand.

Rejected: a packet type for each direction, because the common packets would
stand in both, and reading a recording would need two decoders.

### Odd packets are read and reported

Reflectors send flags and frame numbers that no document describes. The decoder
returns such a packet with its bytes and reports what is odd to a
`DiagnosticSink`. The caller decides whether it matters. A session ignores a
datagram that is no packet; the link goes on.

Rejected: a strict and a lenient decoder, because they would drift apart.
Rejected: a Cargo feature, because it would decide for every user of the crate
in the same build.
