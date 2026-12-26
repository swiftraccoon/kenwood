# kenwood-thd75

Controls a Kenwood TH-D75 from Rust, over USB or Bluetooth: reads and tunes both
bands, follows what the radio does, changes menu settings and memory channels,
backs up and restores its memory, and uses it as a packet radio modem (TNC) or
as a D-STAR modem.

If you want a program instead of a library, use [`thd75-tui`], a dashboard for
the terminal, or [`thd75-repl`], which takes typed commands.

[`thd75-tui`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75-tui
[`thd75-repl`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/thd75-repl

## Start

You need:

- a TH-D75 with firmware 1.03;
- a USB-C cable that carries data, or [Bluetooth](#connect);
- Menu 980 (USB Function) at `COM+AF/IF Output`, which is the factory setting;
- Rust 1.99.

```toml
[dependencies]
kenwood-thd75 = { git = "https://github.com/swiftraccoon/kenwood" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

This program finds the radio on USB and prints the frequency of each band:

```rust,no_run
use kenwood_thd75::Radio;
use kenwood_thd75::transport::{SerialEndpoint, SerialTransport};
use kenwood_thd75::types::{Band, PcOutputInterface};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ports = SerialTransport::discover_usb()?;
    let port = SerialEndpoint::unique(ports, PcOutputInterface::Usb)?
        .ok_or("no TH-D75 on USB")?;
    let mut radio = Radio::new(port.open(SerialTransport::DEFAULT_BAUD)?);

    println!("{}", radio.identify().await?.model);
    for band in Band::ALL {
        println!("Band {band}: {}", radio.get_frequency(band).await?);
    }
    radio.disconnect().await?;
    Ok(())
}
```

```text
TH-D75
Band A: 146.520 MHz
Band B: 446.000 MHz
```

The example `identify` needs no project of your own. It also prints the
firmware, the serial number and some settings, and it says what to check when
the radio does not answer:

```sh
git clone https://github.com/swiftraccoon/kenwood
cd kenwood
cargo run -p kenwood-thd75 --example identify
```

## Connect

| System | USB | Bluetooth |
| --- | --- | --- |
| macOS | `SerialTransport`, `/dev/cu.usbmodem101` | `BluetoothTransport::open` with the name or address |
| Linux | `SerialTransport`, `/dev/ttyACM0` | `EitherTransport::connect_rfcomm` with the address |
| Windows | `SerialTransport`, `COM5` | `SerialTransport::open_bluetooth` with the COM port |

On Linux, your user must be allowed to open the port. On Debian, Ubuntu and
Fedora, the group `dialout` is.

For Bluetooth, set Menu 930 to `On` and open Menu 934 on the radio. Pair it from
the computer within 60 seconds and confirm the passkey on both. Menu 932
searches for headsets, and Menu 936 (Auto Connect) does not connect a computer.
Then try it with `cargo run -p kenwood-thd75 --example bluetooth`; on Linux and
Windows, add `--` and the address or the COM port.

`Radio<T>` works with each of these connections. The examples below use a serial
port.

## Tune

```rust,no_run
use kenwood_thd75::types::{Band, Frequency, RegularChannel};
use kenwood_thd75::{Radio, SerialTransport};

async fn tune(radio: &mut Radio<SerialTransport>) -> Result<(), Box<dyn std::error::Error>> {
    // Recalls memory channel 21, as the key [MR] does.
    radio.tune_channel(Band::A, RegularChannel::new(21)?).await?;
    // Moves the VFO step by step, from a frequency nearby.
    let frequency = Frequency::from_mhz_str("446.100")?;
    println!("Band B: {}", radio.step_tune(Band::B, frequency).await?);
    Ok(())
}
```

`Radio::direct_tune` jumps to a frequency in one step, within the ranges that
its documentation lists.

## Follow the radio

```rust,no_run
use kenwood_thd75::types::Band;
use kenwood_thd75::{Error, MonitorEvent, Radio, SerialTransport};

async fn follow(radio: &mut Radio<SerialTransport>) -> Result<(), Error> {
    let mut monitor = radio.monitor();
    monitor.enable_auto_info().await?;
    loop {
        if let MonitorEvent::Notification { change: Some(_), .. } = monitor.next_event().await? {
            println!("{:?}", monitor.band(Band::A));
        }
        // Reads the S-meter once after the squelch has opened.
        monitor.sample_pending().await?;
    }
}
```

`cargo run -p kenwood-thd75 --example monitor` prints both bands until Ctrl+C.

## Read and change menu settings

Everyday settings have methods, such as `Radio::set_squelch`. The 400 settings
of the menu have names, such as `radio.Beep`. These commands list names, read a
setting, show what a change would write, and write it:

```sh
cargo run -p kenwood-thd75 --example mcp_menu -- --list beep
cargo run -p kenwood-thd75 --example mcp_menu -- --read radio.Beep
cargo run -p kenwood-thd75 --example mcp_menu -- radio.Beep=off
cargo run -p kenwood-thd75 --example mcp_menu -- --write radio.Beep=off
```

In a program, `Radio::read_menu_snapshot` reads named settings and
`Radio::compare_exchange_menu_patches` changes them.

Named settings, backups and changes of memory channels need programming mode.
The radio then shows `PROG MCP`, takes no other command, and restarts its USB
port at the end; the library connects again. Charge the battery first, and leave
the radio alone while it shows `PROG MCP`.

## Back up and restore

```rust,no_run
use kenwood_thd75::file::{ConfigFileModel, ConfigHeader, RadioConfig};
use kenwood_thd75::{MemoryImage, Radio, SerialTransport};

async fn back_up(radio: &mut Radio<SerialTransport>) -> Result<(), Box<dyn std::error::Error>> {
    let image = radio.read_configuration().await?;
    std::fs::write("radio.bin", image.as_raw())?;
    // The same as a file for Menu 810 and for Kenwood's program MCP-D75.
    let config = RadioConfig::new(ConfigHeader::new(ConfigFileModel::ThD75A), image);
    std::fs::write("radio.d75", config.to_bytes())?;
    Ok(())
}

/// Replaces every setting and channel of the radio.
async fn restore(radio: &mut Radio<SerialTransport>) -> Result<(), Box<dyn std::error::Error>> {
    let image = MemoryImage::open("radio.bin")?;
    radio.write_configuration(&image).await?;
    Ok(())
}
```

Reading takes about a minute over USB. Over Bluetooth it takes about nine
minutes; this is calculated, not measured. A backup holds callsigns, positions
and messages, so keep it private.

`MemoryImage::open` reads both kinds of file, also a `.d75` file from Menu 800
or from MCP-D75. The example `backup` compares two files and searches their
channels, without a radio:

```sh
cargo run -p kenwood-thd75 --example backup -- diff before.bin after.d75
cargo run -p kenwood-thd75 --example backup -- channels before.bin --duplicates
```

## Change memory channels

```rust,no_run
use kenwood_thd75::memory::channel_plan::ChannelPlan;
use kenwood_thd75::{ChannelDisplayName, MemoryImage, Radio, RegularChannel, SerialTransport};

async fn rename(radio: &mut Radio<SerialTransport>) -> Result<(), Box<dyn std::error::Error>> {
    let slot = RegularChannel::new(42)?;
    let mut image = MemoryImage::open("radio.bin")?;
    image.refresh_channel_pages(radio, &[slot]).await?;

    let channel = image.channels().get(slot)?.with_name(ChannelDisplayName::new("LOCAL")?);
    let plan = ChannelPlan::edit(&image, &channel)?;
    // Writes only if the radio still has the channels of the image.
    let receipt = plan.apply(radio).await?;
    // Puts the old name back.
    receipt.rollback(radio).await?;
    Ok(())
}
```

A `ChannelPlan` also creates, copies, moves, sorts and deletes channels and
renames groups. `memory::repeaterbook` imports repeaters from a CSV file of
`RepeaterBook`, and `memory::profiles` keeps sets of display and sound settings.

## Use APRS and packet radio

`enter_kiss` makes the radio a modem for packet radio, and [`aprs-station`]
makes an APRS station of it. This one only listens, on Band A:

```rust,no_run
use aprs_station::{AprsStation, StationConfig, StationEvent};
use kenwood_thd75::types::TncDataBand;
use kenwood_thd75::{Radio, SerialTransport};

async fn listen(radio: Radio<SerialTransport>) -> Result<(), Box<dyn std::error::Error>> {
    let kiss = radio.enter_kiss(TncDataBand::A).await?;
    let mut station = AprsStation::new(kiss, StationConfig::default());
    for _ in 0..10 {
        if let StationEvent::PacketReceived { packet, .. } = station.next_event().await? {
            println!("{packet}");
        }
    }
    // The radio takes commands again.
    let radio = station.into_port().exit().await?;
    radio.disconnect().await?;
    Ok(())
}
```

Menu 983 has to name the interface of your connection, USB or Bluetooth, and
neither the data band nor the selected band may be in DV or DR mode.
`enter_kiss` says which of the two is wrong. With your callsign in its
configuration, the station also exchanges messages, sends positions, and works
as a digipeater or an Internet gateway: the radio transmits. The module
`radio::kiss` shows how to send and receive packets without the station.

[`aprs-station`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs-station

## Use D-STAR

```rust,no_run
use kenwood_thd75::types::PcOutputInterface;
use kenwood_thd75::{DstarGateway, Radio, SerialTransport, TerminalModeTransition};
use mmdvm::dstar::DstarModemConfig;

async fn listen(radio: Radio<SerialTransport>) -> Result<(), Box<dyn std::error::Error>> {
    let radio = radio
        .enter_reflector_terminal_mode(PcOutputInterface::Usb, TerminalModeTransition::RECOMMENDED)
        .await
        .map_err(|failure| failure.1)?;
    let config = DstarModemConfig::new("N0CALL")?;
    let mut gateway =
        DstarGateway::start_gateway_mode(radio, config).await.map_err(|failure| failure.1)?;
    loop {
        if let Some(event) = gateway.next_event().await? {
            println!("{event:?}");
        }
    }
}
```

This sets Menu 650 to Reflector Terminal mode, in which the radio is a D-STAR
modem and its USB port takes no other command. The mode stays until you set Menu
650 to `Off` on the radio. The configuration and the events are in the crate
`mmdvm`, which your project needs as well; `dstar-gateway` connects to
reflectors.

## Take pictures of the screen

A microphone key with the function `Screen Capture` (Menus 942 to 944) saves the
screen to the microSD card. [`kenwood-card`] reads these pictures and the other
files of the card.

Over a cable, only a radio with the modified firmware `1.03.AZM` sends its
screen and takes key presses. The module `radio::automation` has an example.

[`kenwood-card`]: https://github.com/swiftraccoon/kenwood/tree/main/crates/kenwood-card

## Cargo features

`dstar` adds `DstarGateway` and `MmdvmSession`. It is on by default.

## Limits

- Named settings, channels and backups follow the memory layout of firmware
  1.03.
- The TH-D75A was tested. The TH-D75E has other transmit ranges and was not.
- [`HARDWARE.md`] lists what ran on a radio, with its firmware and connection.

[`HARDWARE.md`]: https://github.com/swiftraccoon/kenwood/blob/main/crates/thd75/HARDWARE.md

Part of the [kenwood workspace](https://github.com/swiftraccoon/kenwood).
License: GPL-2.0-or-later.
