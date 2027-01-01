# sextant

A window to listen and to talk on D-STAR reflectors. Sextant uses the microphone
and the speaker of your computer and needs no radio. It runs on macOS, Linux and
Windows.

## Listen to a reflector

```sh
cargo run -p sextant
```

1. Click `SET CALLSIGN` at the top right, enter your callsign and click `Done`.
   Before that, Sextant sends nothing.
2. Click `POLARIS C` at the top left. The list of the reflectors opens.
3. Choose the module of the reflector in the field `REFLECTOR`, A to E.
4. Click `↻` to load the REF reflectors, and type a part of the name into the
   search field, such as `030`.
5. Click `REF030`. Sextant links to it, and the dot at the top turns green.

Whoever talks appears in large amber letters, with the text and the position
that the station sends. A click on the callsign opens its page at QRZ.com. The
stations that were heard before stand on the right. `Unlink` ends the link. As
long as Sextant tries to link, `Cancel` stands in its place.

REF reflectors accept only callsigns that are registered for D-STAR:
<https://regist.dstargateway.org>. On Linux the build needs the headers of ALSA
(`libasound2-dev` or `alsa-lib-devel`).

## Try it without the Internet

The workspace has a reflector for tests, which runs on your computer. Start it,
start Sextant in a second terminal, enter your callsign, and click `POLARIS` in
the list with module C. Then let another station send 1.2 seconds of silence:

```sh
cargo run -p polaris
cargo run -p sextant
cargo run -p dstar-gateway --example send_voice -- N0CALL XRF000 127.0.0.1:30001 C --transmit
```

Sextant shows `N0CALL` that long. A reflector does not send your own voice back
to you, but [stargazer](../stargazer/README.md) can record it from the module.

## Talk

Click `TRANSMIT` to begin and again to end, or hold the space bar while no text
field has the cursor. Neither ends what the other one began. A transmission of
the space bar also ends when you switch to another program. The bar beside `MIC`
shows how loud you are. Every repeater that is linked to the module sends your
voice on the air.

`MSG` is a text of up to 20 characters that goes with each transmission.
`⌖ BEACON` opens a form for your position: latitude and longitude in degrees,
negative in the south and west, a symbol of the primary APRS table, such as `-`
for a house, and a comment of up to 43 characters. If the form is filled in,
Sextant also shows how far away a received station is.

## Reflectors that are not in the list

`Manual…` below the list takes the name of any reflector, its host name or IP
address, its port and its protocol; `Connect` links to it:

| Name | Protocol | Port |
| --- | --- | --- |
| `REF…` | DPlus | 20001 |
| `XRF…`, `XLX…` | DExtra | 30001 |
| `DCS…` | DCS | 30051 |

The last eight links stand above the list, and a click on one makes it again
with the same module. `☆` keeps a reflector at the top as a favorite, with the
module that is chosen at that moment.

Sextant does not load the public list of XLX reflectors: anyone can enter an
address there, and it comes without encryption.

## Record received audio, play and send files

The tools are on the page `DEBUG`, beside a log of what happened:

- `● Record RX to WAV` saves what you hear from now on, until you stop it or end
  Sextant: by closing the window, with Cmd+Q or with Ctrl-C in the terminal.
- `Play locally` and `Transmit` take the path of a WAV file with 16-bit samples,
  1 to 8 channels and 8 to 192 kHz, of at most five minutes and 64 MiB.
- `TX silence 2s` sends two seconds of silence, to test the link.

While a file or the silence is sent, your voice is not. `Stop transmission` ends
it earlier.

## Allow the microphone on macOS

macOS asks once whether a program may use the microphone, and gives it silence
if you refuse. For a program in a terminal it asks about the terminal. Sextant
gets an entry of its own as an application:

```sh
cargo run --release -p sextant -- --bundle
open target/Sextant.app
```

The switch is in System Settings > Privacy & Security > Microphone; see
[Apple's page](https://support.apple.com/en-us/102071). If the microphone was
silent or very quiet, the log file says so after the transmission.

## Settings

The gear at the top right opens them. Each change is saved at once.

| Setting | Meaning | At first |
| --- | --- | --- |
| Reconnect automatically if dropped | Makes a lost link again: at once, then after 3, 10 and always 20 seconds | off |
| Remember heard stations across launches | Saves the list of the last 100 stations | off |
| Enhance RX audio | Passes received voices through a model that improves their sound; they begin 20 ms later | off |
| Clock | Times in local time or UTC | local |
| Audio devices | The microphone and the speaker | those of the system |

The settings, the stations and the recordings are in the directory `sextant`
below `~/Library/Application Support` on macOS, `~/.config` on Linux and
`%APPDATA%` on Windows. If Sextant cannot use the settings file, it starts with
the defaults, says why and renames the file to `settings.toml.unused-1`, or to
the next free number.

Each run also has a log file, whose path it prints. It names stations and IP
addresses. On macOS and Linux only you can read it. Sextant never deletes an old
one. The option `--help` tells how to log more, and what the exit codes mean.

## Limits

- Without a microphone you can listen, and `TRANSMIT` says that it is missing.
  Without a speaker you can only talk. After you have connected a device, click
  `Refresh device list` in the settings and select it there.
- An attempt to link can take 35 seconds. A lost link is tried again until an
  attempt succeeds or you click `Cancel`.
- What the window calls `TX ACTIVE` is the audio that goes to the reflector.
  Whether a repeater sends it on the air is not known here.

## License

`GPL-2.0-or-later OR GPL-3.0-or-later`; see the
[LICENSE](../../LICENSE) of the workspace. The fonts have their own licenses:
[Inter](assets/LICENSE-Inter.txt) and
[JetBrains Mono](assets/OFL-JetBrainsMono.txt).
