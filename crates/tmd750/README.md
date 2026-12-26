# kenwood-tmd750

Controls a Kenwood TM-D750 from an async Rust program, over USB or Bluetooth:
its settings by menu number or name, both bands, the memory channels and lists,
and backups. It also reports what the radio is doing, as it happens.

To use the radio from a terminal without writing a program, take
[`tmd750-repl`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750-repl).

## Start

Connect the main unit or the operation panel to the computer by USB, and turn
the radio on. These examples find it and change nothing:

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
use kenwood_tmd750::{Setting, UsbRadio};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut radio = UsbRadio::find()?;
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

Each call of `UsbRadio` opens the port and checks that a TM-D750 answers. All
but `connect`, `watch` and `enter_kiss` close it again:

| To | Call | The radio |
| --- | --- | --- |
| see what it is doing | `read_status`, `watch` | goes on receiving |
| know where it is | `read_position` | goes on receiving |
| tune, recall a channel, transmit | `connect`, then a method of `Radio` | goes on receiving |
| send and receive packets | `enter_kiss` | is a packet modem |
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
use kenwood_tmd750::{StatusEvent, UsbRadio};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut live = UsbRadio::find()?.watch().await?;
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
use kenwood_tmd750::types::{Frequency, TuningMode};
use kenwood_tmd750::{Band, UsbRadio};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut usb = UsbRadio::find()?;
    let mut radio = usb.connect().await?;
    radio.set_tuning_mode(Band::A, TuningMode::Vfo).await?;
    radio.set_frequency(Band::A, Frequency::from_mhz_str("146.520")?).await?;
    println!("Band A: {}", radio.get_channel_record(Band::A).await?);
    Ok(())
}
```

`Radio` has a method for each command of the radio: bands, squelch, volume,
power, channels, D-STAR callsigns, TNC, beacon, VOX, GPS and clock. Each setter
reads the value back. `Radio::transmit_for` transmits, and
`Radio::send_aprs_beacon` sends a beacon.

The same methods work over Bluetooth: open the connection with
[`kenwood-transport`](https://github.com/swiftraccoon/kenwood/tree/main/crates/kenwood-transport)
and give it to `Radio::new_bluetooth`. The one-call API needs USB.

## Send and receive packets

In KISS mode the program gets every packet that the radio hears on a band, and
the radio transmits those of the program:

```rust,no_run
use kenwood_tmd750::{Band, UsbRadio};
use kiss_link::Received;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut kiss = UsbRadio::find()?.enter_kiss(Band::A).await?;
    loop {
        if let Received::Packet(packet) = kiss.receive().await? {
            println!("{packet}");
        }
    }
}
```

Menu 984 has to name a port to which the computer is connected. The module
`radio::kiss` says how to set it, and how to do this over Bluetooth. When the
program is stopped, KISS mode stays on, and the next call ends it.
[`aprs-station`](https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs-station)
makes an APRS station of the session, with messages, a digipeater and a gateway.

## Change channels and lists

`change_memory` reads the memory of the radio, saves a backup and writes what
the closure has changed:

```rust,no_run
use kenwood_tmd750::memory::{ChannelNameText, Channels};
use kenwood_tmd750::types::MemoryChannelAddress;
use kenwood_tmd750::UsbRadio;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let channel = MemoryChannelAddress::regular(40)?;
    let name = ChannelNameText::new("Club repeater")?;
    let report = UsbRadio::find()?
        .change_memory("before.d750", move |memory| {
            let mut channels = Channels::read(memory)?;
            channels.set_name(channel, &name);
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

To include all seven Wi-Fi networks in a programming mode backup, pass
`BackupExtra::AccessPoints` to `Radio::backup_mcp_with_extras_until_exit`.
Check `report.has_complete(BackupExtra::AccessPoints)` before reading
`memory::AccessPointList` from `Configuration::from_backup(&report)`.
Keep the report and any recordings private. These pages include plaintext
passwords. A standard backup omits them.

`UsbRadio::restore` leaves Wi-Fi networks alone when the access point list
contains a single repeated byte. An empty list can look like zero fill.
Use `restore_with_access_points` only with a backup known to include the
list. In that call a zeroed list removes every network.

## Use a file in place of the radio

`UsbRadio::back_up`, the radio (Menu 800) and the program MCP-D750 write `.d750`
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
- Writing needs firmware 1.02 or 1.03 and the type `K,2,1`, and in programming
  mode a radio with DV Gateway Mode (Menu 650) off.

No write is tried again or taken back by itself. If a call fails, its error says
whether anything was written, where the backup is, and whether you have to turn
the radio off and on. While a call has stopped the radio, no other program may
use it, not even over another port: what it sends can end the transfer.

## Limits

- Tested with one TM-D750, type `K,2,1`. Checks on firmware 1.03 cover
  fewer operations than those on 1.02.
  [`HARDWARE.md`] lists what was tried on it, and what never was.
- You are responsible for what you transmit.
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
