# pulsar

Receive-only recorder for DMR calls of BrandMeister on top of `dmr-rewind`: one
connection for each `[[master]]`, and for each call an archive of the raw AMBE+2
and a JSON file.

## Rules

- Never send DMR voice, and never present the program as a hotspot or a
  repeater.
- Never decode the audio or write a WAV file. The AMBE+2 of DMR is not the AMBE
  3600x2400 of D-STAR, and `mbelib-rs` does not implement AMBE+2; never pass
  these frames to its decoder.
- Save a call with `recorder_core::RecordingFiles`: the raw `.ambe` first, the
  JSON last. A recording exists if and only if its JSON exists. After
  `recorder_core::Error::MetadataVisible` it does; never save that call again.
- A failure to save stops the process. Never go on and lose later calls.
- Finished calls wait in a queue of fixed length, so that a slow disk holds up
  the connections and does not fill the memory.
- `max_capture_records_per_call` is one budget for the audio packets, the voice
  headers and the embedded link control of a call. A call that exceeds it is
  dropped whole and stops Pulsar with an error; never write a truncated
  recording.
- The layout of the `.ambe` file, described at `writer::ARCHIVE_HEADER`, is a
  contract with its readers. A change of the layout changes the version.
- The Hotspot Security password comes only from the environment variable that
  `password_env` names. Never put one into TOML, a log line or a fixture.
- `pulsar.toml` and `dmr-recordings/` are ignored by git; `pulsar.example.toml`
  in the workspace root is the tracked sample.
- Tests that need a server run one of their own on the loopback interface. No
  test reaches BrandMeister.
