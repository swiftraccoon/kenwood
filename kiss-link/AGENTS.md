# kiss-link

KISS over a connection, with Tokio. It joins `kiss-tnc`, `ax25-codec` and
`kenwood-transport`. `aprs-station` and both radio libraries build on it.

## Rules

- Every future can be dropped at any `await`. A method that sends puts its frame
  into the queue before it returns the future, and only `flush` writes.
- `Transport::write` cannot go on after it was dropped. `KissLink` therefore
  keeps the future of a write that has begun, and nothing else touches the
  transport until that is done.
- After a failed write nothing may follow: the modem takes a part of a frame and
  the start of the next one for a whole frame, and transmits it.
- An error means that the connection is gone. What the modem sends is a
  `Received`, however broken it is.
- No command to start KISS mode, no port names, no pauses for a certain modem.
  These belong to the library of the radio. The limits and values in
  `settings.rs` are those that both radios have in common.

## Tests

- `tests/link/dropped.rs` drops a call at every point where it can stop. A new
  method that waits gets a line in the table of its first test.
- `poll_times` returns to the runtime before each call. Without that, the budget
  that Tokio gives a task runs out, and every later poll returns `Pending`.
