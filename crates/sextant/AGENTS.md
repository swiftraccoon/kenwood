# sextant

A window (egui) to listen and to talk on D-STAR reflectors, without a radio.

The package has only a program. `cargo doc -p sextant --lib` fails, because
there is no library to document.

## Threads and stops

- The audio devices, the codec and the WAV files belong to the audio thread, a
  `std::thread`. The link belongs to a task of tokio. Keep the two apart.
- Requests to stop a transmission, a recording, a playback, the link or the
  program go through the counters of `audio::AudioControl` and
  `session::SessionHandle`. Never send them through a queue, which can be full.
- `Program::on_exit` waits for the audio thread, the session and the files, each
  with a limit. After Cmd+Q on macOS `run_native` does not return, so nothing
  that has to happen at the end may stand behind it. A signal closes the window
  and gets there, too.
- Closing a device or syncing a file can take any time, so wait for them nowhere
  else.
- The process tests use only arguments that end before the window opens. The
  tests of `program.rs` run what is beside the window, with made-up devices and
  a reflector of their own, and end it in every way.

## Audio

- `rubato` limits the bandwidth while it resamples. Do not add a filter against
  aliasing.
- A WAV file to play or to send has 16-bit integers, 1 to 8 channels, 8 to 192
  kHz, at most 64 MiB and five minutes. A sample that cannot be read is an
  error, never silence.
- Frames are sent, and files are played, in steps of 20 ms. The audio thread is
  a little late at every step, so `FramePacer` counts from the time when a frame
  was due, not from the time when it went out. A delay of 20 ms or more is not
  made up. Test with turns of 6 ms, as the thread has them.
- Samples and messages that find a buffer full are counted and reported.
- All that is transmitted comes from the audio thread, one `TxSource` at a time.
  A loop of the session would hold up its other commands.
- A microphone or a speaker that is missing never keeps the other one from
  working. Test that with `audio::computer`, a computer with made-up devices; no
  test opens a real one.

## Window

- All colors are constants of `theme.rs`; never write `Color32::from_rgb`
  anywhere else. `LIVE` (amber) is for what is received and for the page and
  the favorites that are chosen, `TX` (red) for audio that is sent, `OK` (green)
  for the link and the level meters.
- The window tells the state of the link and of the audio. Never let it say that
  something was sent on the air.
- At most one `Overlay` is open. Keep it an enum: Clippy counts every `bool` in
  `App` (`struct_excessive_bools`).
- `app::window_tests` draws the whole window in memory and clicks its buttons by
  their words. Test there what a button does and when it is shown. `App` gets
  the directory of its files from `main`, so that no test reaches the real one.
- Whatever begins a transmission also ends it (`TxControl`); only the end of the
  link and `Stop transmission` end every one. A new way to begin one needs its
  place there.
- Read keys only in `App::show`. While the window is hidden, only
  `App::take_reports` runs, and egui then repeats the keys of the last frame.
- The times of heard stations are in UTC and no `Instant`, since the file is
  read after a restart. The event log uses the clock that the user chose
  (`TimeMode`), local time at first.
- Build a text of several lines with `fold` and `writeln!`; Clippy refuses
  `.map(format!).collect()` (`format_collect`).
- `#[expect(dead_code)]` on an item that only a test uses fails in the build of
  the tests. Use the item in the program, or add it later.
- Messages, the log file and the exit code come from `cli-console`, and
  `main.rs` denies the print lints.

## Reflectors

- `dstar_gateway::tokio_shell` links to reflectors (`Connector`) and chooses the
  ID of a transmission (`fresh_stream_id`). Do neither here.
- The directory has POLARIS from `hosts.rs` and the answer of the DPlus login
  server. `dstar_gateway_core::hosts` checks and merges the entries, and the
  list shows where each one comes from. The user enters all others.
- Never load the XLX registry. Anyone can register an address there, and its
  server has only plain HTTP.
- `reflector_address_epoch` in the settings file says that its addresses are
  built in, entered by the user or given by the DPlus login server. A file
  without the present value is not used: the program starts with its defaults,
  says so and renames the file. Never read settings without this check. Change
  the value when one of the sources is no longer trusted.
- At most one request for the list of the login server is under way
  (`session::directory`), and only the end of the program drops it. The window
  says that the list is loading until the answer or a failure comes.
- No test asks the real login server: `session::run` gets its `AuthClient` from
  the caller.
- Send nothing before the user has entered a callsign, and never put a made-up
  one into the settings: the login server and the reflectors get to know it.

## License

`GPL-2.0-or-later OR GPL-3.0-or-later`, because `mbelib-rs` with the feature
`encoder` has code from OP25 under GPL-3.0-or-later.
