# Changes of the D-STAR crates

What has changed for programs that use `dstar-gateway-core`, `dstar-gateway` or
`dstar-gateway-server`, newest first. The crates are not published, so a program
names a commit, and the headings here are days.

## 2026-12-28

### `dstar-gateway-core`

- The header that opens a stream is sent five times, because nobody hears a
  stream whose header got lost. `StreamEncoder::encode_start` returns the
  copies.
- The request to end a link goes out twice in `DPlus` and `DExtra`, and is sent
  again after a second.
- A `DExtra` link request asks the reflector to confirm the end of the link, and
  `Packet::Unlinked` is that answer. A `ServerSessionCore` gives it.
- An unlink of the reflector ends the link at once, with the reason
  `DisconnectReason::EndedByReflector`. `Packet::Unlink` also stands for the
  forms of `xlxd`, one of which names nobody.
- `disconnect_reason` of a session tells why it has ended, also before that
  event is read.
- `ServerEvent` has the module of a stream, the callsign of a station that
  unlinks, and the reason for each end: `UnlinkReason` or `VoiceEndReason`.
  `ClientUnlinked` also stands for a removed station; `ClientEvicted` is gone.
  `ClientStreamUnheard` reports a station that talks while another one has the
  module.
- A linked station that asks for another module, or with another callsign, gets
  that link, and the first one ends with `UnlinkReason::Replaced`. Until now
  `DExtra` and `DCS` stations got no answer, and `DPlus` stations a refusal.
- `ServerSessionCore::reflector_module` returns an `Option`. `stream_id` names
  the stream that the station sends.
- `UnlinkReason` and `RejectReason` print in words.
- `is_datagram_error` also knows the error of a closed port, which other systems
  than Windows report to a connected socket.
- The debug forms of callsigns, suffixes, modules and text messages are short,
  such as `Callsign("W1AW")` and `Module('C')`. A field that is no text shows
  all its bytes.
- `echo` and `DstarHeader::encode_for_dsvt` are gone.
  `mmdvm::dstar::DstarModemConfig::with_echo` switches on the echo of a modem.

### `dstar-gateway`

- `AsyncSession::join` always finds the reason for the end of the link. Until
  now, `disconnect_reason` sometimes returned `None` after it.
- If the link had ended before, `disconnect` returns
  `ShellError::DisconnectedBeforeUnlink` with the reason, whether or not the
  program has read that event. Both shells do the same.
- `ConnectError::Rejected` means that the reflector refused. For one that is
  only silent the error is `ConnectError::TimedOut`, whatever the limit.
- A handshake or a session goes on if a connected socket reports that the port
  of the reflector is closed.
- The limits of the login and of the request for the XLX registry run on
  tokio's clock, which a test can pause.

### `dstar-gateway-server`

- `polaris` is a package of its own: `cargo run -p polaris`. A program that uses
  the library does not build a command line and signals with it.
- `polaris` has the options `--bind`, `--callsign` and `--modules` in place of
  its environment variables. Without `--bind` it takes links from this computer
  only. SIGTERM ends it like Ctrl-C. After a wrong command line its exit code is
  2.
- `Reflector::events` tells a program who links and who talks, for all
  protocols. The log has the same at the level `info`, with the reason for each
  end, and the address at which the reflector takes links.
- A station can change its module or its callsign without an unlink.
- Every transmission has an end, also if its station falls silent, unlinks or is
  removed: the other stations get one, and it is reported.
- A station that begins while another one has the module is heard as soon as the
  module is free and its header comes again. In `DCS`, that is the next packet.
- The members of a module get the header that opens a stream five times. A
  `DExtra` station that links during the stream gets it at once.
- A link is reported once, however often the station repeats its request.
- `EndpointOutcome` has `events`, `datagrams` and `voice`, and `handle_tick`
  returns one, too. `VoiceRoute::packets` holds all that a member gets, and
  `VoiceRoute::talker` names the station that gets nothing.
- `ReflectorError::Receive` names the protocol.
- A reflector runs on tokio's clock, which a test can pause.
- A program can make a `LinkAttempt`, to test its own `ClientAuthorizer`.
- `TokenBucket` and the constants with the default limit are private.
  `ReflectorConfigBuilder::tx_rate_limit_frames_per_sec` sets the limit.

## 2026-12-27

### `dstar-gateway-core`

- A `DPlus` session reports the calls of the linked module only. A reflector
  sends those of its other modules, too. Until now they were reported as calls
  of the linked module, and one that ran hid a call there.
- `is_datagram_error` tells an error about one datagram from a socket that has
  failed. Only Windows has such errors.

### `dstar-gateway`

- On Windows, a session with a reflector that is gone ends as on other systems:
  with `DisconnectReason::KeepaliveInactivity`, not with `ShellError::Receive`.

### `dstar-gateway-server`

- On Windows, a station that is gone no longer stops the reflector.

## 2026-12-23

### `dstar-gateway-core`

- `codec::Packet` is the packet of all protocols, whoever sent it, and
  `Packet::decode` reads it. `codec::StreamEncoder` writes voice for all
  protocols, `codec::Poll` the keepalives. The functions for the other packets
  return arrays and cannot fail.
- `Session`, `SessionCore`, `ServerSessionCore`, `Event` and `ServerEvent` are
  the same for every protocol.
- A link request without an answer is sent again after one, two, four seconds
  and so on.
- A voice stream needs its header first. Without it, `send_voice` and `send_eot`
  return `StateError::StreamNotStarted`.
- After 500 ms of silence, another stream takes the place of a received one.
- The keepalive of 22 bytes that `DCS` reflectors send keeps the link alive. The
  last `DCS` packet of a stream is its end and no longer also a frame.
- `Event::VoiceStart` says what was odd in the packet with the header.
  `Event::Keepalive` reports each keepalive of the reflector.
- `DisconnectReason`, `VoiceEndReason` and `Diagnostic` print in words, and so
  do the errors of an operation that a session refuses.
- `SlowDataCollector` takes the frames with their numbers and returns text
  messages, GPS lines, repeated headers and damaged data. `SlowDataTextMessage`
  and `GpsLine` give the blocks to send.
- `FrameOrder` tells a gap from a late frame.
- `ProtocolKind::ALL` lists the protocols; each has its name, the first letters
  of its reflectors and its default port.
- `VoiceFrame::from_bytes` and `to_bytes` read and write the twelve bytes that a
  frame has in every protocol.
- A link request without a valid callsign is no packet.
- `hosts::HostDirectory` merges lists of reflectors and prefers the login server
  to a local file, and both to the XLX registry. A malformed line refuses its
  list.
- `UrCallAction` reads the destination as gateways do: `REF001AL` links module A
  of `REF001`, and an `L` alone links the reflector that the gateway links when
  it starts.
- D-PRS sentences are in `aprs::dprs`.
- `DecodeError`, `StateError`, `AuthResponseError` and `TextFieldError` each
  belong to one part. The core has no I/O error.
- There is one way to make each value. Text: `"W1AW".parse()`, for callsigns,
  modules, reflectors and text messages. Numbers: `StreamId::new` and
  `FrameSequence::new`, which return an `Option`. Bytes: `from_wire_bytes` or
  `from_bytes`. Another value: `From` or `TryFrom`.
- `Session::callsign` was `local_callsign`. `HeaderFlags::NONE` stands for the
  default. `BandLetter` is gone.

### `dstar-gateway`

- `tokio_shell::Connector` links to a reflector of any protocol: name lookup,
  login, and the handshake with one address after the other. A failed login does
  not end the attempt; the result has its error.
- `AsyncSession` is the same for every protocol.
- `disconnect` succeeds also when the reflector does not confirm the end, as
  `DExtra` reflectors do not. `disconnect_reason` tells the difference.
- `ShellError` tells a refused operation, a failed receive and a failed send
  apart. `AuthError` names the step of the login that failed, in words.
- The types of the core come from `dstar-gateway-core` only.
- The examples take their arguments from the command line. Those that send need
  an argument that says so.

### `dstar-gateway-server`

- `ProtocolEndpoint::new` takes the protocol as a value. `handle_tick` is
  public, so that a program with its own sockets can send keepalives and remove
  silent stations.
- A refused request always ends the session of its station.
- Members get the header of a running stream again also when the station that
  talks has another protocol, and always get the end of its stream.
- `Reflector::with_socket` takes a socket that is bound already.
- The error of a reflector is `ReflectorError`. It names the address that cannot
  be bound and the reason of each endpoint that failed.
- `ReflectorConfigBuilder::modules` takes any list of modules.
- The examples `access_list` and `json_log` are new.

## 2026-12-22

- `polaris` writes its log to stderr and names the variable of a wrong setting.
  Its exit code is 1 after a failure.

## 2026-10-22

- The crates need Rust 1.99.

## 2026-10-21

- Values are checked when they are made: `RoutingCallsign` for a callsign that
  leaves room for the module, `FrameSequence` for a number of a frame, and
  `RepeaterIdentity` for a station with its module.
- `DCS` needs the name of the reflector. `DCS001` is no longer assumed.
- `HeaderFlags` keeps the three received bytes and tells the flags that can be
  combined from the code for repeater control.
- An answer that comes late does not end the wait for the end of a link.
- One time limit covers the whole handshake. `AuthClient` limits the time of
  each step and the size of the answer.
- A send succeeds when the packet is with the socket, and fails after two
  seconds. `AsyncSession::join` returns why the session ended.
- `blocking_shell` also sends voice, ends the link and gives the socket back.
- `Reflector::run` binds every socket before it serves the first station, waits
  for all endpoints and returns every failure. `polaris` does so at Ctrl-C.
- The reflector refuses a configuration with rates or times that it cannot keep.

## 2026-09-11

- An `AsyncSession` goes on sending while its events wait to be read.

## 2026-08-20

- `AsyncSession::disconnect` waits until the link is over. After it was
  cancelled, a second call waits for the same end and sends no second request.

## 2026-08-15

- `echo::EchoUnit` records a transmission and gives it back. `fresh_stream_id`
  makes the number of a new stream.

## 2026-08-04

- Received callsigns, texts and GPS lines keep every byte. Datagrams of other
  senders are ignored.
- The list of the XLX registry needs the feature
  `insecure-plaintext-xlx-directory`, because it comes over plain HTTP.

## 2026-07-11

- A station that unlinks leaves the module. Before, it went on receiving voice
  and could not link again.
- The limits, rates and times of a `ReflectorConfig` take effect. A stranger can
  only ask for a link.
- A module carries one transmission at a time, whatever the protocol.
- With several protocols at one fixed port, each takes its standard port.

## 2026-07-09

- `DstarHeader::for_relay` writes the routing that reflectors expect: the
  station and its module in RPT1, the reflector and its module in RPT2.

## 2026-04-12

- First version: client and reflector for `DPlus`, `DExtra` and `DCS`.
