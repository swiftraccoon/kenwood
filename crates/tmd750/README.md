# kenwood-tmd750

Controls a Kenwood TM-D750 from an async Rust program, over USB or Bluetooth:
its settings by menu number or name, both bands, the memory channels and lists,
and backups. It also reports what the radio is doing, as it happens.

To use the radio from a terminal without writing a program, take
[`tmd750-repl`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-repl).

## Start

Connect the main unit or the operation panel to a USB port of the computer, and
turn the radio on. The user manual wants no hub in between, and on Windows
[Kenwood's driver](https://www.kenwood.com/jp/cs/com/vup/) before you connect
the radio for the first time. With Rust 1.99 or later, try the examples. These
find the radio and change nothing:

```sh
git clone https://github.com/swiftraccoon/kenwood
cd kenwood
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
use std::time::UNIX_EPOCH;

use kenwood_tmd750::{Setting, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = TmD750::find()?;
    println!("{}", radio.read_status().await?);

    let quieter = Setting::BeepVolume.to("Level 3")?;
    let backup = format!("before-{}.d750", UNIX_EPOCH.elapsed()?.as_secs());
    let report = radio.change_settings(backup, [quieter]).await?;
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
The settings from before are in before-1800000000.d750.
```

A call that writes to the memory saves a backup first. It never overwrites a
file, so give each run a new name, as this one does with the time.

[Every example](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750/examples)
says in its first lines how to run it.

## One call for each thing

Each call of `TmD750` connects to the radio and checks that a TM-D750 answers.
All but `connect`, `watch`, `enter_kiss` and `start_terminal` end the connection
again:

| To | Call | The radio |
| --- | --- | --- |
| see what it is doing | `read_status`, `watch` | goes on receiving |
| know where it is | `read_position` | goes on receiving |
| tune, recall a channel, transmit | `connect`, then a method of `Radio` | goes on receiving |
| send and receive packets | `enter_kiss` | is a packet modem |
| talk to D-STAR reflectors | `run_terminal`, `start_terminal` | is a D-STAR modem |
| exchange data with D-STAR stations | `run_dstar_data` | is a data modem |
| turn [WLAN](#limits) off before several of the calls below, and on again | `turn_wlan_off`, `turn_wlan_on` | stops, and starts again |
| read or change settings | `read_settings`, `change_settings` | stops, and starts again |
| read or change channels and lists | `read_memory`, `change_memory` | stops, and starts again |
| save all of this, and put it back | `back_up`, `restore` | stops, and starts again |
| choose the picture it starts with | `change_startup_picture` | stops, and starts again |
| put it back to its defaults | `reset` | stops, and starts again |

A few settings have a command of their own. The radio goes on receiving while
only those are changed.

Everything else is in the
[index of tasks](https://swiftraccoon.github.io/kenwood/kenwood_tmd750/#tasks),
such as restoring in parts, lists on the memory card, and programming sessions
of your own.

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
that put the old values back. `Settings::differences_from_defaults` lists what
somebody has changed since the radio was new.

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

A `Tuning` is a frequency with its offset and its tone:

```rust,no_run
use kenwood_tmd750::types::{
    ChannelTone, ChannelTransmit, Frequency, OffsetFrequency, SelectableMode, ToneCode, Tuning,
};
use kenwood_tmd750::{Band, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut tm_d750 = TmD750::find()?;
    let mut radio = tm_d750.connect().await?;
    let simplex = Tuning::new(Frequency::from_mhz_str("146.520")?, SelectableMode::Fm);
    println!("Band A: {}", radio.tune(Band::A, &simplex).await?);

    let repeater = Tuning::new(Frequency::from_mhz_str("146.940")?, SelectableMode::Fm)
        .transmit(ChannelTransmit::Minus(OffsetFrequency::from_mhz_str("0.6")?))
        .tone(ChannelTone::Tone(ToneCode::from_hz_str("100.0")?));
    println!("Band B: {}", radio.tune(Band::B, &repeater).await?);
    Ok(())
}
```

`Radio::recall_channel` goes to a memory channel or a weather channel, and
`Radio::set_frequency` changes the frequency alone. `Radio` has a method for
each command that does something in normal operation: bands, squelch, volume,
power, channels, D-STAR callsigns, TNC, beacon, VOX, GPS and clock. Each setter
reads the value back. `Radio::transmit_for` transmits.

With the key lock on (hold F, or `Setting::KeyLock`), `Radio::step` returns an
error as long as the Frequency Lock of Menu 960 is on, as in a new radio. In DR
mode it cannot tell. Setting a frequency and recalling a channel still work.

## Use Bluetooth

Every call works over Bluetooth, too. Turn on the feature `bluetooth`, and take
`TmD750::bluetooth().await?` in place of `TmD750::find()?`. It finds a paired
radio on macOS. `TmD750::bluetooth_at` takes the address of the radio, on macOS
and Linux. On Windows a paired radio has a COM port: give that to `TmD750::at`,
which needs no feature.

```sh
cargo run -p kenwood-tmd750 --features bluetooth --example over_bluetooth
```

After programming mode the radio answers there after 20 to 24 seconds, and over
USB after 10 to 16. Each call waits for that.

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
program is stopped, KISS mode stays on. The next call at that port ends it, and
at another port `Radio::set_tnc_mode` does.
[`aprs-station`](https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs-station)
makes an APRS station of the session, with messages, a digipeater and a gateway.

The radio also does APRS by itself. This turns that on and transmits one beacon:

```rust,no_run
use kenwood_tmd750::types::{AprsCallsign, BeaconMethod, SelectableTncMode};
use kenwood_tmd750::{Band, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut tm_d750 = TmD750::find()?;
    let mut radio = tm_d750.connect().await?;
    radio.set_aprs_callsign(&AprsCallsign::new("N0CALL-9")?).await?;
    radio.set_beacon_method(BeaconMethod::Manual).await?;
    radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;
    radio.send_aprs_beacon().await?;
    Ok(())
}
```

`Radio::send_aprs_beacon` returns when the beacon is over, and with an error
when the radio sends none, for example because it has no position.

With every beacon method but Manual, `Radio::toggle_aprs_beacons` turns the
beacons that the radio sends by itself on or off. `AprsMessages::send`, in the
module `memory::aprs_messages`, adds a message to the list of the radio, which
transmits it until the other station acknowledges it.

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

This was tried with a radio with firmware 1.03 and a reflector on the same
computer: a call that PTT began arrived there, and one from there was passed on
to the radio. With a reflector on the internet, an earlier version passed calls
on to a radio with firmware 1.02.

## Change channels and lists

`change_memory` reads the memory of the radio, saves a backup and writes what
the closure has changed:

```rust,no_run
use kenwood_tmd750::memory::MemoryGroup;
use kenwood_tmd750::types::{Frequency, MemoryChannelAddress, SelectableMode, Tuning};
use kenwood_tmd750::{Channels, TmD750};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let channel = MemoryChannelAddress::regular(40)?;
    // With an offset and a tone as under "Tune", this is a repeater.
    let simplex = Tuning::new(Frequency::from_mhz_str("146.520")?, SelectableMode::Fm);
    let report = TmD750::find()?
        .change_memory("before.d750", move |memory| {
            let mut channels = Channels::read(memory)?;
            channels.set(channel, simplex)?;
            channels.set_name(channel, "Calling".parse()?);
            channels.set_group(channel, MemoryGroup::new(3)?)?;
            channels.store(memory)?;
            Ok(())
        })
        .await?;
    println!("{report}");
    Ok(())
}
```

`Channels::edit` takes a `memory::ChannelEdit` with everything about a channel:
its frequency, shift or split, tone, D-STAR callsigns, name, group and scan
lockout. A field that is left out stays as it is. An empty channel needs at
least a frequency.

Every list is read, changed and stored in this way. The module `memory` has a
type for each: channels with their names and groups, the callsign, repeater and
hotspot lists, DTMF and `EchoLink` memories, Mic-E codes, and the VFO of each
profile. `RepeaterList::nearest_to` lists the repeaters around a place, the
nearest first.

`memory.change_settings` changes settings in the same call,
`memory.copy_profile` copies a profile to another one, and
`memory.reset_profile` puts one back to its defaults. `memory::card` turns the
callsign, repeater and hotspot lists into files of the memory card, and back.

## Back up and restore

```rust,no_run
use kenwood_tmd750::TmD750;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = TmD750::find()?;
    let _saved = radio.back_up("saved.d750").await?;

    // Later: put it back. What the radio holds then goes into the first file.
    let report = radio.restore("before.d750", "saved.d750").await?;
    println!("{report}");
    Ok(())
}
```

A restore leaves some settings as they are in the radio, and its report names
them: those with which it transmits by itself, connects to other devices or
turns itself off, the profile in use, and an address with a command in it.

A standard backup leaves out the Wi-Fi networks, the paired devices, the stored
positions, the start-up pictures and what the radio received. `back_up_with`,
`change_memory_with` and `restore_with` take a list of the parts that you want
besides, each a `MemoryPart`. The file says which parts it holds. One with the
Wi-Fi networks holds their passwords as plain text.

The radio can also import a `.d750` file from its memory card (Menu 810). That
erases what the file lacks, so make it with `back_up_for_card`. Every import
empties the lists of D-STAR calls. The documentation of `D750File` says how to
keep them, and how to import a file.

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
  lists are saved in a new file. No file is ever overwritten. Only
  [WLAN](#limits) goes off and on again without a backup.
- A value that the radio does not accept is refused before anything is written.
- Only pages that change are written. Each is read again just before, and read
  back afterwards.
- A value with which the radio transmits by itself, loses the computer or runs a
  text as a command needs a permission, such as `Change::allow_transmit`.
- Programming mode does not begin while the radio transmits. The call waits up
  to ten seconds for the end of that.
- Writing needs firmware 1.02 or 1.03 and the type `K,2,1`.

A call that fails is neither repeated nor taken back by itself; only
`run_terminal` and `run_dstar_data` put their settings back. Its error says
whether anything was written, which settings are in doubt, where the backup is
and what to do next, also if WLAN is still off. While a call has stopped the
radio, no other program may use it, not even over Bluetooth: what it sends can
end the transfer. When both USB ports of the radio are connected, the call keeps
the other one open meanwhile, and does not begin if another program has it. If
the cable in use is pulled, it lets the radio go on through the other one.

## Limits

- Tested from a Mac with one TM-D750 of type `K,2,1`, on firmware 1.02 and 1.03,
  mostly at its USB ports. [`HARDWARE.md`] lists what was tried on it, and what
  never was.
- With WLAN on (Menu 710), the program of the operation panel can crash three to
  six seconds after a call has stopped the radio. The radio then answers
  nothing more, and switches itself off three minutes later: 3 of 37 such calls
  at the panel's USB port ended so with firmware 1.03, and none of more than
  1,200 with WLAN off. So a call that takes longer turns WLAN off first, and on
  again when the radio is back. That takes about 20 seconds more. To save them,
  turn WLAN off yourself before several calls, with `TmD750::turn_wlan_off` or
  at the radio. Do that also before `Radio::backup_mcp_until_exit` and a longer
  session of `Radio::enter_mcp`, which leave WLAN as it is.
- A program that is killed, or a computer that goes to sleep, while a call has
  stopped the radio leaves it silent. Turn the radio off and on. WLAN can be off
  then, as after a call that failed or was dropped: look at Menu 710. The
  firmware, running in an emulator, also started again by itself after 15
  minutes. `TmD750::stop_when` lets Ctrl-C end a call in order.
- On macOS, save backups on a disk of the computer. A network share may be
  unable to confirm that a file is stored, and the call then fails before it
  changes anything.
- You are responsible for what you transmit.
- A scan, a recording, DTMF tones, pairing a Bluetooth device and some other
  things need the keys of the radio.
  [This list](https://swiftraccoon.github.io/kenwood/kenwood_tmd750/radio/#what-only-the-radio-can-do)
  has them all. To hear the radio at the computer, use its
  [USB sound device](https://swiftraccoon.github.io/kenwood/kenwood_tmd750/radio/#sound).
- Do not turn the tuning dial in the moment when a program begins to transmit,
  turns on APRS mode, switches the attenuator or erases a channel. The firmware,
  running in an emulator, then answered nothing until it was started again. The
  library waits until nobody tunes the radio, but cannot see what comes next.
- Do not press PTT in the moment when programming mode begins. The firmware,
  running in an emulator, kept the transmitter on in programming mode, until it
  was started again.
- With WX Alert or Priority Scan on (Menus 107 and 134), the radio itself leaves
  the frequency of band B again and again. The same can happen then, so make
  band A the control band with `Radio::set_band_control`, and do not switch the
  attenuator of band B. `Radio::transmit` makes band A the control band itself,
  except with beacons by PTT (Menu 510) when band A is the data band of the TNC.
- In D-STAR data mode (the keys F, then FROM), with a band in DV or DR mode, the
  radio transmits what a program sends to the port of Menu 985, commands too.
  Let that menu name a port that no program uses for commands, and turn the mode
  off before `enter_kiss` and `read_position`, which can try the other USB port.
  `run_dstar_data`, which uses this mode, was tried only with the firmware in an
  emulator.
- On Linux, `ModemManager` opens the USB port of the operation panel each time
  the radio starts, to see whether it is a modem. For some 20 seconds a call can
  then fail because the port is in use. The line
  `ATTRS{idVendor}=="2166", ENV{ID_MM_DEVICE_IGNORE}="1"` in a file in
  `/etc/udev/rules.d` prevents that. This is what the documentation of
  `ModemManager` says; nobody has tried it with the radio.
- The API is experimental and changes without notice.

[`HARDWARE.md`]: https://github.com/swiftraccoon/kenwood/blob/main/crates/tmd750/HARDWARE.md

## More

- [`tmd750-emu`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-emu)
  runs the firmware of the radio on the computer, to try a program without a
  radio.
- [`kenwood-card`](https://github.com/swiftraccoon/kenwood/tree/main/crates/kenwood-card)
  and
  [`nmea-codec`](https://github.com/swiftraccoon/kenwood/tree/main/crates/nmea-codec)
  read the lists, logs, pictures, recordings and GPS tracks of the memory card.

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
