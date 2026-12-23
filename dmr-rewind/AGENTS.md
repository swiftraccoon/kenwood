# dmr-rewind (tokio shell)

Receive-only Tokio client for the service Open DMR Terminal of BrandMeister
REWIND. It owns the socket, the clock and the session of `dmr-rewind-core`. The
program that uses it (`pulsar`) chooses the server, resolves its name and
connects again after a failure.

## Rules

- The client never transmits DMR and never decodes AMBE+2.
- Return a timeout or a failure of the socket; never retry it here.
- Send one subscription at a time and wait for its confirmation before the next.
  A new challenge during a session leads to a new login and to all subscriptions
  again.
- One connection carries at most one active call. Its subscriptions filter this
  one call and are no concurrent receivers.
- Never log the password or the variable that it came from. A type that holds it
  has a `Debug` implementation without it.
- Connect the UDP socket to the server, so that the operating system drops
  datagrams from other addresses.
- An event keeps the datagram, the time of receipt, the sequence number and
  every flag bit. Never normalize them away.
- `tests/open_terminal.rs` runs a server of its own on the loopback interface.
  No test reaches BrandMeister.
