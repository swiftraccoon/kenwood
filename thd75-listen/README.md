# thd75-listen

Listen to D-STAR speech from a REF reflector, a recording or a TH-D75
Bluetooth Terminal. The USB IF listener demodulates SSB, CW and AM and
reads back the frequency after each UP/DW tuning step.

## D-STAR playback

All three D-STAR inputs write callsigns and status to standard error.
Pipe standard output to a local speaker or headphones through a player
configured for 8000 Hz, mono, signed 16-bit little-endian PCM. Output to
an interactive terminal is refused. Each decoded AMBE frame produces
320 bytes of audio. Silent intervals between calls produce no samples.
Live inputs stop with an error if the 25-frame output queue fills.

### Incoming reflector calls

Browse the `DPlus` directory with `--dstar-list <callsign> [prefix]`.
This authenticates the supplied callsign and prints matching reflector
names and UDP addresses. The optional prefix is `REF` followed by zero
to three digits. It defaults to `REF`.

```sh
cargo run -p thd75-listen -- --dstar-list "$CALLSIGN" REF03
```

Use `--dstar-ref <host:port> <callsign> <module> <seconds>`. Set `REF_PEER`
to the reflector hostname or IP address with its UDP port, normally 20001.
Enclose IPv6 addresses in brackets. Supply your registered D-STAR callsign
in `CALLSIGN` (up to seven characters). Choose one uppercase module letter.
This example listens to module C for 60 seconds through ALSA on Linux.

```sh
cargo run -p thd75-listen -- --dstar-ref "$REF_PEER" "$CALLSIGN" C 60 | aplay -q -t raw -r 8000 -c 1 -f S16_LE
```

The listener selects the first resolved address, authenticates your
callsign with `auth.dstargateway.org:20001` over TCP, and opens a `DPlus`
session with the requested UDP peer. The window of 1 through 65535 seconds
starts after the link succeeds. The client exchanges link, keepalive and
unlink messages. It opens no radio and sends no voice, headers or slow data.
Let the window finish to complete the unlink handshake.

Append `--controls` to accept commands from standard input during a
reflector session. Enter `volume 50` to halve the PCM amplitude, `mute`
to output silence, or `unmute` to resume at the selected level. Volume
accepts 0 through 100 and starts at 100. Enter `history` to review the
last 20 calls or `stop` to unlink early. End of input leaves the timed
session running. The listener reports the number of filtered headers
separately from the number of calls played.

Append `--history` to any D-STAR playback command for the last 20 calls
and their decoded frame counts on standard error. The history stays in
memory until the command ends.

Only a header carrying `REFnnn X` in RPT1 or RPT2 starts playback, where
`nnn` is a three-digit number and `X` is the requested module. Other stream
IDs and immediately repeated sequence numbers are skipped. A sequence gap
resets the decoder before the next sample. An invalid index, end of call
or inactivity timeout stops playback until another matching header.

### Local recordings

Use `--dstar-file <path>` to play one call offline. The input starts with
a 41-byte D-STAR radio header including its two-byte CRC, followed by
one or more nine-byte AMBE frames in order. Omit transport framing and
slow data. A bad header checksum or incomplete frame fails playback.
Complete frames preceding a truncated final frame may already have played.

```sh
cargo run -p thd75-listen -- --dstar-file call.bin | aplay -q -t raw -r 8000 -c 1 -f S16_LE
```

### Bluetooth Terminal input

Start with a paired TH-D75 in Reflector Terminal mode (Menu 650) with
Bluetooth selected for Menu 985. Keep USB available to restore the radio.
Use `--dstar-bt <peer> <seconds>` for a receive window of 1 to 65535
seconds after modem setup. Supply the paired address on Linux or the
paired device name on macOS. This path plays modem input from the radio.
For incoming reflector calls use `--dstar-ref`.

For Linux with ALSA, set `PEER` to the paired address and `SPEAKERS`
to the playback device.

```sh
cargo run -p thd75-listen -- --dstar-bt "$PEER" 60 | aplay -D "$SPEAKERS" -t raw -r 8000 -c 1 -f S16_LE
```

The listener requires a CAT timeout followed by a positive modem probe,
the TH-D75 protocol and identity, and idle D-STAR status. Automatic echo
is disabled. No reflector connection is opened. Each header starts a
fresh AMBE decoder.
Loss or end of transmission stops decoding until another header arrives.
Closing the listener leaves Menu 650 set.

## IF over USB

- Tunes and configures the radio over the USB CDC serial interface through
  [`kenwood-thd75`](https://github.com/swiftraccoon/kenwood/tree/main/thd75). Startup and interactive retunes use bounded,
  individually verified UP/DW step walks.
- Captures the 12 kHz IF from the radio's USB audio interface
  (the "ADC stream IN" device).
- Demodulates USB/LSB/CW/AM at baseband and plays the result;
  volume and signal level are adjustable live from the prompt.
- Every radio setting the session may touch is saved first. Exit performs a
  best-effort, read-back-checked restore and reports each failed field;
  the saved tuning step is restored before the original frequency is walked
  back on its original raster.

## Accessibility

Follows the same conventions as [`thd75-repl`](https://github.com/swiftraccoon/kenwood/tree/main/thd75-repl): plain
line-oriented prompt output with no cursor-addressed UI, written to work
well with screen readers.

## Usage

```sh
cargo run -p thd75-listen -- [--port /dev/tty.usbmodem...] [--freq <MHz>]
```

Without `--port` the serial device is auto-detected. The radio must expose its
`ADC stream IN` USB audio interface. A target must be reachable from both the
current frequency and the saved frequency within the bounded step-walk limit.

## Library workflow

The library (`thd75_listen`) validates commands and formats spoken output.
The binary owns radio/session state, audio streams, serial I/O and the terminal.
Command construction uses checked frequency, filter and volume values; the
selected mode imposes a further DSP passband limit before execution.

```rust
use thd75_listen::parser::{Command, FilterWidth, ParseError, SignalLevel, Volume};
use thd75_listen::output::{self, StreamHealth};

let command: Command = "tune 435.640".parse()?;
let Command::Tune(frequency) = command else { unreachable!() };
assert_eq!(output::tuned(frequency), "Tuned to 435.64 megahertz.");
assert!(matches!("tune 435.641".parse::<Command>(), Err(ParseError::OffRaster { .. })));
assert!("status extra".parse::<Command>().is_err());
assert!(Volume::new(101).is_err());
assert!(FilterWidth::new(f32::NAN).is_err());
assert!(SignalLevel::new(f32::INFINITY).is_err());
assert_eq!(
    output::signal(SignalLevel::new(-12.34)?),
    "Signal: 12.3 decibels below full scale."
);
let status = output::status(
    frequency, if_dsp::DemodMode::Usb, FilterWidth::new(2400.0)?,
    Volume::new(60)?, &StreamHealth::default(),
);
assert!(status.contains("Volume: 60 percent"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Signal readouts reject nonfinite values and clamp finite values to -120 through
zero dBFS. Formatting accepts checked domain values. Text labels and general
error displays are supplied by the caller; they appear verbatim in the output.

On ordinary quit, EOF or a terminal interrupt, the binary stops the audio
streams, joins the DSP worker, then asks `kenwood-thd75` to restore saved radio
settings. Restoration is best effort, with a warning for each failed/skipped
field. Process termination cannot run this asynchronous restoration. Audio
callback failures do not perform I/O or lock state in the callback.

## Status

Pre-release; the API is experimental. `Command` implements `FromStr` with a
typed `ParseError`; numeric payloads and formatting inputs use private validated
types. Consumers replace free command parsing and raw numeric payloads with
those checked constructors. Extra command arguments are rejected.

Part of the [kenwood](https://github.com/swiftraccoon/kenwood) workspace.
License: GPL-2.0-or-later.
