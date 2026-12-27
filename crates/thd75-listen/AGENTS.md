# thd75-listen

A program for the terminal and for screen readers. It receives SSB, CW and AM
through the USB sound of a TH-D75, and plays D-STAR speech.

## Commands

```bash
cargo run -p thd75-listen -- --freq 162.550   # finds the radio; --port DEVICE chooses another port
echo status | cargo run -p thd75-listen 2>&1 | grep blocks   # without a terminal; never `> file`
```

- With stdin from a pipe **and** stdout in a file, macOS slows the process down,
  and the sound callbacks stop after about 3 blocks. A pipe on stdout keeps them
  going, and a real terminal does too. The cause is how the program is started,
  not `rustyline`, `cpal`, the device or the serial port.
- When there is no sound, look at `status` first. Block counters that stand
  still mean a process that is slowed down; counters that grow mean that the
  sound runs.
- For a test by ear, tune to 162.550 in the mode `usb`: a NOAA weather station
  is a steady warble.

## Command line

- It is read by hand in `src/main.rs`, without `clap`, before anything is
  opened. A wrong one, also one that is not Unicode text, ends with exit code 2.
- `output::usage` has every form. A test gives the forms and the commands of the
  README to the parser, so change them together.
- `--freq` takes the values of the command `tune` and refuses the others with
  the same text, before anything is opened.

## SSB, CW and AM

- `kenwood_thd75` saves the settings of the radio, checks that the IF is on, and
  sets everything back (`Radio::enter_if_tap`, `Radio::restore_if_tap`). Do not
  repeat any of that here.
- Tune with `retune_if_tap` only. It reads the frequency after each step before
  it sends the next one; never send several steps at once.
- No `tokio::signal` anywhere. Ctrl-C at the prompt comes from `rustyline` as
  `Interrupted` and ends the session like `quit`, which sets the radio back.
- A sound callback takes no lock, does not wait and does not print. Blocks go
  through `sync_channel`s, the volume and the level through `AtomicU32`s as the
  bits of an `f32`. Overruns and underruns are counted, and only the first
  underrun is announced.

## D-STAR

- Stdout is for the sound alone: 8 kHz, mono, signed 16 bits, low byte first.
  Calls and messages go to stderr.
- The decoder begins anew at each call and after each loss.
- `--dstar-ref` only listens. It ends the link after the time and after each
  error. Which calls belong to the module is decided in `dstar-gateway-core`.
- `--dstar-bt` is the only D-STAR source that opens a radio. It needs one that
  is in Reflector Terminal Mode already, and leaves the echo of `mmdvm` off.

## Texts and tests

- Print through `cli-console` in `Layout::Ascii`. Each line is understood by
  itself when it is spoken. Tests check every text with
  `cli_console::accessibility`.
- `tests/program.rs` runs the program only with arguments that open no radio,
  sound device or network connection.
