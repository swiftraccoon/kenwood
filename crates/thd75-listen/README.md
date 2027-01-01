# thd75-listen

Plays D-STAR reflectors and recordings on your computer, and receives SSB, CW
and AM with a Kenwood TH-D75. It runs in a terminal, and its messages suit a
screen reader.

## Start

Listen to a reflector for a minute. You need no radio, but a callsign that is
[registered for D-STAR](https://regist.dstargateway.org). Put in your own for
`N0CALL`, in capital letters:

```sh
cargo run -p thd75-listen -- --dstar-list N0CALL REF03
cargo run -p thd75-listen -- --dstar-ref ref030.dstargateway.org:20001 N0CALL C 60 | aplay -q -t raw -r 8000 -c 1 -f S16_LE
```

The first command lists the reflectors whose names begin with `REF03`, with
their addresses. The second one plays module `C` of one of them for 60 seconds.

The program writes the sound to standard output: 8000 samples per second, one
channel, 16 bits signed, low byte first. `aplay` plays it on Linux. On a Mac,
install `SoX` and put its player behind the `|` instead:

```sh
play -q -t raw -r 8000 -e signed-integer -b 16 -c 1 -
```

This lists all forms of the command line, what each one needs, and the exit
codes:

```sh
cargo run -p thd75-listen -- --help
```

## Reflectors

The program logs in, links and plays. It sends no voice.

- It plays only the calls on the module that you chose.
- If the login fails, it warns you and links all the same. A reflector accepts
  that if it knows you from an earlier login.
- With `--controls` at the end of the command, you can type `volume 50`, `mute`,
  `unmute`, `history` and `stop` while it plays.
- `--history` lists the last 20 calls at the end, also for the two sources
  below.
- Let the time run out or enter `stop`. After Ctrl-C, the reflector is not told
  that you have left.

```sh
cargo run -p thd75-listen -- --dstar-ref ref030.dstargateway.org:20001 N0CALL C 3600 --controls --history | aplay -q -t raw -r 8000 -c 1 -f S16_LE
```

## Recordings

```sh
cargo run -p thd75-listen -- --dstar-file call.bin | aplay -q -t raw -r 8000 -c 1 -f S16_LE
```

The file has one call: the header of 41 bytes with its checksum, and then the
AMBE frames of 9 bytes each, without slow data. In Rust, `DstarHeader::encode`
and the field `ambe` of `VoiceFrame` in `dstar-gateway-core` give these bytes.
If the last frame is not complete, the program plays the others and then reports
the error.

## Voice from a TH-D75

In Reflector Terminal Mode the radio sends what is spoken into it to the
computer. Pair it over Bluetooth, set Menu 650 to `Reflector TERM Mode` and Menu
985 to `Bluetooth`, and name it by its address or, on a Mac, by its name:

```sh
cargo run -p thd75-listen -- --dstar-bt TH-D75 60 | aplay -q -t raw -r 8000 -c 1 -f S16_LE
```

The radio stays in this mode afterwards. To end it, set Menu 650 to `Off`.

## SSB, CW and AM

Connect a TH-D75 with a USB cable that carries data. Then

- set Menu 980 to `COM+AF/IF Output`;
- set Band B to VFO mode, at most 5 MHz from the frequency that you want;
- set the sound output of the computer to 48000 Hz.

```sh
cargo run -p thd75-listen -- --freq 435.640
```

The radio sends its intermediate frequency (IF) to the computer, which makes the
sound. Type commands at the prompt:

| Command | Effect |
| --- | --- |
| `tune 435.645` | Tune, in steps of 5 kHz |
| `mode cw` | Receive `usb`, `lsb`, `cw` or `am` |
| `filter 0.5` | Set the width in kHz, from 0.2 to 6 |
| `volume 50` | Set the volume, from 0 to 100 |
| `signal`, `status` | Show the level, or everything |
| `help`, `quit` | List the commands, or end |

If the radio does not reach the frequency of a `tune`, it goes back to the one
before. If it cannot do that either, the session ends like after `quit`, but
with exit code 1.

`quit`, Ctrl-C and Ctrl-D end the session and set the radio back. So does a
signal such as SIGTERM, with an exit code of 128 plus its number. If the radio
cannot be set back, lines that begin with `Warning:` give the old settings and
the keys or the menu for them, and the exit code is 1. If the program ends in
another way, for example by SIGKILL, the radio stays as it is: Band B alone,
upper sideband, squelch open, steps of 5 kHz, and the IF on USB (Menu 102).

## Limits

- The IF comes from the VHF and UHF receiver. You can tune to 0.1 MHz, but on
  medium and short wave there is only noise.
- The radio tunes step by step. A frequency must be a whole number of steps
  away, at most 1000, from the present one in steps of 5 kHz, and also from the
  one before the start in the steps that the radio had then.
- Of the reflectors, only `REF` ones can be played. `sextant` and Lodestar also
  link to `XRF` and `DCS` reflectors.
- `--dstar-bt` needs Linux or macOS.
- If the player stops taking sound, a live source ends with an error.

The library of this crate has the commands of the prompt (`parser`) and the
texts of the program (`output`).

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
