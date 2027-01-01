# stargazer

Receive-only recorder for D-STAR reflectors, with a survey of their activity and
a downloader for the recordings that they publish.

## Recordings

- `capture` reads no clock, no socket and no file: its caller gives it each
  packet with the time. `session` has the link and the clock, and saves
  recordings in blocking tasks.
- Keep the sequence byte, the AMBE and the slow data of a frame as received,
  also when they are damaged.
- Only sequence bytes from 0 to 20 tell of lost frames. A frame that came late
  or twice tells of none. `capture::GapInference` counts for the recording, the
  audio, the features and the import; never add a second count.
- Decode each transmission with a new `AmbeDecoder`, and let it fill in lost
  frames. The arithmetic, the tables and the tuning of the codec belong to
  `mbelib-rs`; never change them for the sake of an archive.
- Save a recording with `recorder_core::RecordingFiles`: the archive first,
  which takes the name, then the WAV if it is wanted, the metadata last. A
  failed WAV is noted in the metadata. Without an archive there is no metadata.
- After `recorder_core::Error::MetadataVisible` the recording is there and only
  a later step failed. Look at it before you save it again.
- Every other file is saved with `durable-file`. `writer::create_log` creates a
  log before lines are added to it.
- An imported recording has no protocol, host or peer. Never invent them.
- A packet log becomes a recording only if all its lines and its file name have
  the same stream ID, and if its header fields fit into a D-STAR header.
- The layout of the `.ambe` file, described at `features::FrameArchive`, is a
  contract with its readers. A change of the layout changes the version. The
  metadata has its version in `schema`, which changes when a field gets another
  content.

## Settings and documents

- `max_capture_seconds` and `max_concurrent_captures` have no default, and zero
  is refused.
- The name of a reflector is also the name of a directory, so `ReflectorName`
  refuses what a file system does not take. The local module is A to E, a choice
  of this program; the modules of a reflector are A to Z.
- `stargazer.example.toml` in this crate explains the settings, the
  table in the README the metadata, and the help the commands and options. A
  test compares the table with a document, and another one the sample with the
  defaults. A new setting, field or option needs its text there.
- `stargazer.toml`, `recordings/` and `survey/` are ignored by git.

## Sessions and control

- `Coordinator` keeps the task of a stopped target until it has ended, and hands
  out its `TargetSummary`. A target whose host, port or protocol changes ends
  before the new one starts.
- `dstar_gateway::tokio_shell::Connector` has its own time limit for an attempt
  to link. A stop request, or the end of the channel that brings it, ends the
  attempt at any point.
- The end of the recorder waits for the disk without a time limit. Never leave a
  task behind that still saves a recording.
- The recorder and the survey take Ctrl-C and SIGTERM from one `EndSignals`,
  which they make before their work and keep until the end. A new one for each
  wait would lose what comes between two waits. A signal drops the work where it
  waits, so it waits only where nothing is half written.
- Recording and `ctl` need Unix sockets. A lock in the recordings directory
  keeps a second recorder out. The path of the socket comes from
  `control::socket_path`, which refuses a directory that is too long for it.
- An answer to `ctl` says what the recorder does, never what the reflector
  knows.
- A command returns the error that ends it and `main` prints that error; events
  tell what happened before. Results are printed with `aprintln!` of
  `cli-console`, and `src/main.rs` denies the print lints.

## Websites

- Each request names the callsign of the operator, follows at most five
  redirects and refuses an answer above its size limit.
- `harvest` follows `robots.txt` as RFC 9309 says: the rules for this program
  before those for all, the longest match, `*` and `$`, and `Allow` before an
  equally long `Disallow`. If the server does not say that there is no such
  file (a status from 400 to 499), a failure to read it forbids everything.
- Downloads come one after the other, at least two seconds apart, also after a
  cancelled one. Three failures in a row end the run.
- A match says that station, stream ID and time agree. It never says that the
  frames are the same or which audio is better.
- The survey polls at most every 30 seconds, counted from the start of a poll,
  also of one that failed or was cancelled.
- Save a page before it is read, and never replace one. Keep its texts as they
  are.
- Add a line to a log of the survey under a lock and in one write, and sync it
  before its transmission counts as known. After a failed write, cut the file
  back to its old length; if that fails, too, return both errors.
- Never skip a damaged line or an unreadable directory entry without an error.
  Read the log line by line and export features row by row, since both can be
  larger than the memory.

## Tests

- Tests use servers on the loopback interface and temporary directories. None
  reaches a website, a reflector or a radio. Each ends the tasks that it starts.
- A frame of zeros has two bit errors. A test that needs a frame without errors
  uses `VoiceFrame::silence()`.
