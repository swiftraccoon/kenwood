# aprs-station

The I/O shell over `aprs`, with Tokio: it owns the port and the clock. It works
with any `PacketPort` of `kiss-link` and knows no radio, band, data rate or TNC
mode.

## Rules

- `engine.rs` has no port and reads no clock. `station.rs` has both and decides
  nothing.
- Every future can be dropped at any `await`. `AprsStation::send` gives the port
  one packet, notes it in the engine, and notes that it was sent when `flush`
  returns. Between a value of the port and the engine there is no `await`.
- What happens at a certain time has to be in `Engine::next_due`, since nothing
  polls. `Engine::advance` has to do what is due, or `next_event` never sleeps
  again.
- The event of a packet comes first, and then what the station made of it. What
  goes out because of a packet is sent before its event is returned.
- A station without an address transmits nothing, whatever else is configured.
- The tocall belongs to the program, so it has no default. Examples use
  `APZ001`.
- Who wrote a message is a `DirectMessageAddressee`, never an `Ax25Address`: a
  message from the Internet can have a writer whose name is no address on the
  radio (APRS 1.2, chapter 17).
- `aprs-is` has the rules for a packet from the radio to the Internet, and
  `igate.rs` those for the other direction, from
  <https://www.aprs-is.net/IGating.aspx>. `IGate` has no port and no clock, so
  that a program can use it without a station.

## Tests

- `tests/station/radio.rs` is a port with which a test talks in text. The clock
  stands still there and jumps to the next time for which something waits.
- `tests/station/dropped.rs` uses a real link, and drops the calls of a station
  at every point where they can stop. A new kind of packet that the station
  sends gets a case there. The connection comes from the tests of `kiss-link`.
