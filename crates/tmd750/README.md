# kenwood-tmd750

Controls a Kenwood TM-D750 from an async Rust program, over USB or Bluetooth:
its settings by menu number or name, both bands, the memory channels and lists,
and backups. It also reports what the radio is doing, as it happens.

To use the radio from a terminal without writing a program, take
[`tmd750-repl`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-repl).

## Start

Connect the main unit or the operation panel to the computer by USB, and turn
the radio on. Turn its WLAN off (Menu 710), for the reason under
[Limits](#limits). These examples find the radio and change nothing:

```sh
# What it is doing; every change of that, until Ctrl-C; settings with "beep"
cargo run -p kenwood-tmd750 --example status
cargo run -p kenwood-tmd750 --example watch
cargo run -p kenwood-tmd750 --example settings -- beep
```

A program of your own needs:

```toml
[dependencies]
kenwood-tmd750 = { git = "https://github.com/swiftraccoon/kenwood" }
tokio = { version = "1", features = ["macros", "rt", "time"] }
```

This one prints what the radio is doing, and then makes its beep quieter:

```rust,no_run
use kenwood_tmd750::{Setting, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = TmD750::find()?;
    println!("{}", radio.read_status().await?);

    let quieter = Setting::BeepVolume.to("Level 3")?;
    let report = radio.change_settings("before.d750", [quieter]).await?;
    println!("{report}");
    Ok(())
}
```

```text
Band A (PTT)
  145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz
  VFO, squelch closed, signal S0
  power High, squelch level 7, volume 40, attenuator off
Band B (control)
  446.000000 MHz DV, simplex, step 12.5 kHz, UR CQCQCQ
  Memory 021, squelch open, signal S9
  power Low, squelch level 31, volume 0, attenuator on
Display: dual band
TNC: APRS on band A
...
Menu 921 Beep Volume: Level 5 -> Level 3
The settings from before are in before.d750.
```

## One call for each thing

Each call of `TmD750` opens the port and checks that a TM-D750 answers. All but
`connect`, `watch`, `enter_kiss` and `start_terminal` close it again:

| To | Call | The radio |
| --- | --- | --- |
| see what it is doing | `read_status`, `watch` | goes on receiving |
| know where it is | `read_position` | goes on receiving |
| tune, recall a channel, transmit | `connect`, then a method of `Radio` | goes on receiving |
| send and receive packets | `enter_kiss` | is a packet modem |
| talk to D-STAR reflectors | `run_terminal`, `start_terminal` | is a D-STAR modem |
| read or change settings | `read_settings`, `change_settings` | stops, and starts again |
| read or change channels and lists | `read_memory`, `change_memory` | stops, and starts again |
| save all of this, and put it back | `back_up`, `restore` | stops, and starts again |
| choose the picture it starts with | `change_startup_picture` | stops, and starts again |

A few settings have a command of their own. The radio goes on receiving while
only those are changed.

## Find and change settings

```rust
use kenwood_tmd750::{Profile, Setting};

// By menu number, by name, or all with a word in their name.
assert_eq!("921".parse(), Ok(Setting::BeepVolume));
assert_eq!("beep volume".parse(), Ok(Setting::BeepVolume));
for setting in Setting::matching("dns") {
    println!("{setting}: {}", setting.description());
}

// What it accepts, and what a new radio has.
assert_eq!(Setting::VoxGain.accepts().to_string(), "0 to 9");
assert_eq!(Setting::VoxGain.factory_default(), Some("4"));

// A change takes the words that the radio shows.
let _now = Setting::Beep.to("Off")?;
let _in_pm1 = Setting::Beep.to("Off")?.in_profile(Profile::Pm1);
# Ok::<(), Box<dyn std::error::Error>>(())
```

The radio has most settings six times: for each profile PM1 to PM5, and for use
without one (PM Off). A change goes to the profile in use if it names no other.
The report of a change prints what was changed, and its `undo` has the changes
that put the old values back.

## Follow the radio

```rust,no_run
use kenwood_tmd750::{StatusEvent, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut live = TmD750::find()?.watch().await?;
    while let Some(event) = live.next().await {
        match event? {
            StatusEvent::Frequency { band, to, .. } => println!("Band {band} is on {to}"),
            StatusEvent::Busy { band, to: true, .. } => println!("Band {band} hears a signal"),
            other => println!("{other}"),
        }
    }
    Ok(())
}
```

A change is reported wherever it is made: at the radio, by another program or
through `live.radio()`, which gives commands meanwhile. The library has to ask
for the values again and again, so it misses a change that is over between two
readings.

## Tune

```rust,no_run
use kenwood_tmd750::types::Frequency;
use kenwood_tmd750::{Band, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut tm_d750 = TmD750::find()?;
    let mut radio = tm_d750.connect().await?;
    radio.set_frequency(Band::A, Frequency::from_mhz_str("146.520")?).await?;
    println!("Band A: {}", radio.get_channel_record(Band::A).await?);
    Ok(())
}
```

`Radio` has a method for each command of the radio: bands, squelch, volume,
power, channels, D-STAR callsigns, TNC, beacon, VOX, GPS and clock. Each setter
reads the value back. `Radio::transmit_for` transmits, and
`Radio::send_aprs_beacon` sends a beacon.

All of this works over Bluetooth, too. With the feature `bluetooth`,
`TmD750::bluetooth` finds a paired radio on macOS, and `TmD750::bluetooth_at`
takes its address, on macOS and Linux. On Windows a paired radio has a COM port:
give that to `TmD750::at`.

## Send and receive packets

In KISS mode the program gets every packet that the radio hears on a band, and
the radio transmits those of the program:

```rust,no_run
use kenwood_tmd750::{Band, TmD750};
use kiss_link::Received;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut kiss = TmD750::find()?.enter_kiss(Band::A).await?;
    loop {
        if let Received::Packet(packet) = kiss.receive().await? {
            println!("{packet}");
        }
    }
}
```

In your `Cargo.toml` it needs `kiss-link` from the same repository, too. Menu
984 has to name a port to which the computer is connected. The module
`radio::kiss` says how to set it, and how to do this over Bluetooth. When the
program is stopped, KISS mode stays on, and the next call ends it.
[`aprs-station`](https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs-station)
makes an APRS station of the session, with messages, a digipeater and a gateway.

## Talk to D-STAR reflectors

In Terminal Mode the radio is a D-STAR modem: its calls go to your program and
not over the air. `run_terminal` turns this mode on, runs your program, and puts
the settings back when it ends, also when it fails or panics.
[`dstar-station`](https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-station)
links to a reflector and passes the calls on:

```rust,no_run
use dstar_station::{DstarStation, StationConfig};
use kenwood_tmd750::TmD750;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = TmD750::find()?;
    let station = DstarStation::new(StationConfig::new("N0CALL".parse()?));
    station.link(&"REF030C".parse()?).await?;

    radio.stop_when(tokio::signal::ctrl_c());
    let run = radio.run_terminal("before.d750", async |terminal| {
        station.attach(terminal.modem).await?;
        loop {
            println!("{}", station.next_event().await?);
        }
    });
    let ended = run.await;
    station.stop().await;
    Ok(ended?)
}
```

It prints lines such as `W1AW/ID51 talks.` until Ctrl-C. To talk yourself, press
PTT and speak. In your `Cargo.toml` it needs `dstar-station` from the same
repository, too, and the feature `signal` of `tokio`.

- Connect both USB ports of the radio: one becomes the modem, and the other one
  goes on taking commands. For a paired radio, which `TmD750::bluetooth` finds,
  one USB port is enough.
- Enter your callsign in Menu 651. The radio does not transmit without one.
- The radio starts again when this begins and when it ends. That takes about
  half a minute each.
- The Reflector menu of the radio says what PTT does (press and hold the key TO,
  and select Reflector). "Use Reflector" is to talk. "Link to Reflector" and
  "Unlink Reflector" reach your program as events, and the example `reflector`
  follows them.
- To leave the mode on after your program, take `start_terminal`.

An earlier version passed the calls of a reflector on to a radio with firmware
1.02. A call from the radio was tried only with its firmware in an emulator.

## Change channels and lists

`change_memory` reads the memory of the radio, saves a backup and writes what
the closure has changed:

```rust,no_run
use kenwood_tmd750::memory::Channels;
use kenwood_tmd750::types::MemoryChannelAddress;
use kenwood_tmd750::TmD750;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let channel = MemoryChannelAddress::regular(40)?;
    let report = TmD750::find()?
        .change_memory("before.d750", move |memory| {
            let mut channels = Channels::read(memory)?;
            channels.set_name(channel, "Club repeater".parse()?);
            channels.store(memory)?;
            Ok(())
        })
        .await?;
    println!("{report}");
    Ok(())
}
```

Use [`Channels::edit`] with a [`memory::ChannelEdit`] to program the shift or
split, signaling, D-STAR fields, name, group and scan lockout together. Omit
the source to edit a stored channel in place.

Every list is read, changed and stored in this way. The module `memory` has a
type for each: channels with their names and groups, the callsign, repeater and
hotspot lists, DTMF and `EchoLink` memories, Mic-E codes, and the VFO of each
profile. `memory.change_settings` changes settings in the same call.
`memory::card` turns the callsign, repeater and hotspot lists into files of the
memory card, and back.

A standard backup leaves out the Wi-Fi networks, the paired devices, the stored
positions, the start-up pictures and what the radio received. `back_up_with`,
`change_memory_with` and `restore_with` take a list of the parts that you want
besides (`memory::MemoryPart`). The file says which parts it holds. One with the
Wi-Fi networks holds their passwords as plain text.

## Use a file in place of the radio

`TmD750::back_up`, the radio (Menu 800) and the program MCP-D750 write `.d750`
files:

```rust,no_run
use kenwood_tmd750::Settings;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let before = Settings::from_d750(&std::fs::read("before.d750")?)?;
    let after = Settings::from_d750(&std::fs::read("after.d750")?)?;
    for difference in before.differences(&after) {
        println!("{difference}");
    }
    Ok(())
}
```

## What protects the radio

- Before the first write in programming mode, the old settings, channels and
  lists are saved in a new file. No file is ever overwritten.
- A value that the radio does not accept is refused before anything is written.
- Only pages that change are written. Each is read again just before, and read
  back afterwards.
- A setting with which the radio transmits by itself, or loses the computer,
  needs `Change::allow_transmit` or `Change::allow_disconnect`.
- Writing needs firmware 1.02 or 1.03 and the type `K,2,1`.

A call that fails is neither repeated nor taken back by itself. Its error says
whether anything was written, which settings are in doubt, where the backup is
and what to do next. While a call has stopped the radio, no other program may
use it, not even over Bluetooth: what it sends can end the transfer. When both
USB ports of the radio are connected, the call keeps the other one open
meanwhile, and does not begin if another program has it.

## Limits

- Tested with one TM-D750 of type `K,2,1`, on firmware 1.02 and 1.03, mostly at
  the USB port of its operation panel. [`HARDWARE.md`] lists what was tried on
  it, and what never was.
- Turn WLAN off at the radio (Menu 710) before a program reads or changes its
  settings, channels or lists. With WLAN on, 2 of 27 such calls ended because
  the radio answered nothing more while it was read, and three minutes later it
  switched itself off. With WLAN off, none of about 175 did. The cause is not
  proven.
- You are responsible for what you transmit.
- Do not turn the tuning dial in the moment when a program begins to transmit,
  turns on APRS mode, switches the attenuator or erases a channel. The firmware,
  running in an emulator, then answered nothing until it was started again. The
  library waits until nobody tunes the radio, but cannot see what comes next.
- With WX Alert or Priority Scan on (Menus 107 and 134), the radio itself leaves
  the frequency of band B again and again. The same can happen then, so make
  band A the control band with `Radio::set_band_control`. Band B can still be
  the PTT band. Do not switch the attenuator of band B.
- In D-STAR data mode (the keys F, then FROM), with a band in DV or DR mode, the
  radio transmits what a program sends to the port of Menu 985, commands too.
  Let that menu name a port that no program uses for commands.
- On Linux, `ModemManager` opens the USB port of the operation panel each time
  the radio starts, to see whether it is a modem. For some 20 seconds a call can
  then fail because the port is in use. The line
  `ATTRS{idVendor}=="2166", ENV{ID_MM_DEVICE_IGNORE}="1"` in a file in
  `/etc/udev/rules.d` prevents that. This is what the documentation of
  `ModemManager` says; nobody has tried it with the radio.
- The API is experimental and changes without notice.

[`HARDWARE.md`]: https://github.com/swiftraccoon/kenwood/blob/main/crates/tmd750/HARDWARE.md

## More

- [Index of tasks](https://swiftraccoon.github.io/kenwood/kenwood_tmd750/#tasks)
  for everything else, such as restoring in parts, Reflector Terminal mode, and
  programming sessions of your own.
- [`tmd750-emu`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-emu)
  runs the firmware of the radio on the computer, to try a program without a
  radio.
- [`kenwood-card`](https://github.com/swiftraccoon/kenwood/tree/main/crates/kenwood-card)
  and
  [`nmea-codec`](https://github.com/swiftraccoon/kenwood/tree/main/crates/nmea-codec)
  read the lists, logs, pictures and GPS tracks of the memory card.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
