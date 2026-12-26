# tmd750-panel

Files, commands and programs of the Linux system in the operation panel of the
Kenwood TM-D750.

The crate is offline: it reads and writes text and bytes that the caller has.
It opens no port and no file and starts no program. The facts are those of
firmware 1.02; what is not verified is marked in the documentation of the item.

To control a radio over USB or Bluetooth use
[`kenwood-tmd750`](https://github.com/swiftraccoon/kenwood/tree/main/crates/tmd750).

```rust
use tmd750_panel::config_file::ConfigFile;
use tmd750_panel::dstar_gateway::REPEATER_CALLSIGN;
use tmd750_panel::usb_gadget::Selection;

// Change a setting in a file.
let mut config = ConfigFile::from("repeaterCall1=\nrepeaterBand1=\n");
config.set(&REPEATER_CALLSIGN, "W1AW   B")?;
assert_eq!(config.to_string(), "repeaterCall1=W1AW   B\nrepeaterBand1=\n");

// Write the call of a program.
let [_stop, start] = Selection::MassStorage.commands();
assert_eq!(start.to_string(), "/sbin/stm32_usbotg_msc_config.sh start");
# Ok::<(), tmd750_panel::Error>(())
```

| Module | What it describes |
| --- | --- |
| `backup` | A backup of configuration files and the plan that restores it |
| `bluetooth` | The settings of `BlueZ` for the adapter and for paired devices |
| `config_file` | Files with lines of the form `name=value` and their settings |
| `dstar_gateway` | The settings of the D-STAR gateway `ircddbgateway` |
| `dstar_hosts` | The files with the hosts of D-STAR reflectors and repeaters |
| `gnss` | The sentences of the GNSS receiver and the program that starts it |
| `gpio` | The GPIO lines of the processor |
| `head` | The command server `ex5240-head` on the serial ports, and a client |
| `imgutil` | The program that copies boot snapshots |
| `services` | The services with their programs, units and files |
| `snapshot` | The script that makes boot snapshots, and the state of its driver |
| `usb_gadget` | The USB functions and the scripts that switch them |
| `wl` | The program for the RF test of the WLAN hardware |
| `wlan` | The settings of `wpa_supplicant` and `systemd-networkd` |

Text has `Display` and `FromStr`, binary data `from_bytes` and `to_bytes`. An
error has no password.
