# lodestar-core

The Rust side of
[Lodestar](https://github.com/swiftraccoon/kenwood/tree/main/apps/lodestar), the
iPad and Mac app for D-STAR reflectors and the Kenwood TH-D75. It links to
reflectors, turns their voice into sound, and makes and reads the bytes that the
app exchanges with the radio. The Swift side of the app has the connection to
the radio.

## Quick start

On a Mac with Xcode and Rust, from the root of the repository:

```bash
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios \
    aarch64-apple-darwin x86_64-apple-darwin
./crates/lodestar-core/scripts/build-xcframework.sh
```

The script writes the library for iPad, simulator and Mac to
`apps/lodestar/LodestarKit.xcframework`, and its Swift interface to
`apps/lodestar/Generated/LodestarCore.swift`. The app compiles that file as one
of its own, so nothing is imported. Run the script again after a change in Rust,
and always use both files of the same run.

Link to a reflector and print what happens there for a minute, in Swift and
without a radio. The reflector sees the callsign, so put in your own, in capital
letters:

```swift
final class Printer: ReflectorObserver {
    func onEvent(event: ReflectorEvent) { print(event) }
}

let reflector = defaultReflectors().first { $0.name == "XRF030" }!
let configuration = try ReflectorConnectionConfig(
    candidate: ReflectorConnectionCandidate(
        callsign: "N0CALL", reflector: reflector,
        localModule: "B", reflectorModule: "C"))
let session = try await ReflectorSession.connect(
    configuration: configuration, observer: Printer())
try await Task.sleep(for: .seconds(60))
try await session.disconnect()
```

Xcode shows the description of each type and method (Option-click). Names in
these texts are those of Rust: `send_voice` is `sendVoice` in Swift, and a
result that can be missing is optional.

## Sound

Pass the events of a session to one `RxAudioPipeline`. It returns samples to
play, 8000 per second and one channel:

```swift
let audio = RxAudioPipeline()

func handle(_ event: ReflectorEvent) throws {
    switch event {
    case .voiceStart:
        audio.startStream()
    case .voiceFrame(_, let seq, let voiceBytes):
        play(try audio.pushVoice(seq: seq, voiceBytes: voiceBytes))
    case .voiceEnd:
        play(try audio.endStream().tailPcm)
    default:
        break
    }
}
```

## Transmit

Push what the radio sends into a `RadioFrameReader`, and hand its frames on to
the session, which puts in the route to the reflector:

```swift
let reader = RadioFrameReader()
let stream: UInt16 = 1 // another number for each transmission, never 0
var place: UInt8 = 0 // of the next voice frame: 0 to 20, and then 0 again

func transmit(_ received: Data) async throws {
    for frame in reader.push(bytes: received) {
        switch frame {
        case .header(_, _, _, let header):
            try await session.sendHeader(headerBytes: header, streamId: stream)
        case .voice(let voice):
            try await session.sendVoice(
                streamId: stream, seq: place, voiceBytes: voice)
            place = (place + 1) % 21
        case .end, .lost:
            _ = try await session.sendEot(streamId: stream, seq: place)
        case .version, .other:
            break
        }
    }
}
```

For the other direction, `mmdvmHeaderFrame`, `mmdvmVoiceFrame` and
`mmdvmEndFrame` make the bytes that the radio gets for `voiceStart`,
`voiceFrame` and `voiceEnd`.

## Reflectors

`defaultReflectors` returns the lists that come with the library, from 2019. The
login server has the present `REF` reflectors:

```swift
let bundled = defaultReflectors().map {
    DirectoryEntry(reflector: $0, source: .bundled)
}
let listed = try await fetchDplusDirectory(callsign: "N0CALL").map {
    DirectoryEntry(reflector: $0, source: .dPlusAuth)
}
let reflectors = mergeDirectories(entries: bundled + listed)
```

## Radio

In Reflector Terminal Mode (Menu 650) the radio speaks MMDVM, otherwise CAT.
These functions make the questions and read the answers:

```swift
send(mmdvmGetVersionProbe())
for case .version(_, let modem) in RadioFrameReader().push(bytes: received) {
    print(modem)
}

send(Data(encodeCat(command: .identify)))
if case .identify(let model) = parseCatLine(line: line) { print(model) }
```

`reflectorTerminalSettings` says which two bytes of the radio's memory turn the
mode on. `McpPage` and the functions with `Cmd` in their name read and write the
memory in programming mode. Compare the radio with `mcpD75SchemaTarget` first.

## Threads

- One background thread runs all sessions and calls their observers. Return from
  `onEvent` quickly, and do not wait in it for a session.
- Functions without `async` run on the thread that calls them.
- Cancelling a Swift task does not stop a call. It goes on and returns its
  result.
- `initTracing` passes the log of the library to your `LogSink`, which is called
  on the thread that logs.

## In Rust

```rust
let reflectors = lodestar_core::default_reflectors();
assert!(reflectors.iter().any(|reflector| reflector.name == "XRF030"));
```

The module `session` links to a reflector, and `audio` makes the sound.

## Limits

- The settings of the radio are known for the TH-D75 with firmware `1.03`,
  `1.03.000` and `1.03.AZM`.
- `REF` reflectors need a callsign that is registered at `dstargateway.org`;
  the others do not.
- iPadOS 26 and macOS 26 or later. There is no library for Mac Catalyst.
- The API is experimental and changes without notice.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later OR GPL-3.0-or-later.
