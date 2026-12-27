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
| `profile` | The login profile script that starts `ex5240-Head_main` |
| `services` | The services with their programs, units and files |
| `snapshot` | The script that makes boot snapshots, and the state of its driver |
| `usb_gadget` | The USB functions and the scripts that switch them |
| `wl` | The program for the RF test of the WLAN hardware |
| `wlan` | The settings of `wpa_supplicant` and `systemd-networkd` |

Text has `Display` and `FromStr`, binary data `from_bytes` and `to_bytes`. An
error has no password.

## Guard the panel profile

`/etc/profile` sources `/etc/profile.d/ex5240-head.sh` for every login shell.
The script starts `ex5240-Head_main`, so an interactive SSH login starts a
second panel program unless the script checks for a running one.

```rust
use tmd750_panel::profile::guard_head_launch;

let script = "/usr/bin/ex5240-Head_main -diSTM0 &\n";
let guarded = guard_head_launch(script)?;
assert!(guarded.contains("[e]x5240-Head_main"));
# Ok::<(), tmd750_panel::Error>(())
```

## `QuickBoot`

The panel boots with Ubiquitous `QuickBoot`. The `ubiquitous-snapshot` package
`1.0-r0.10` owns `/home/root/falcon.ko`, `/home/root/snap.sh` and
`/home/root/snap_platform`. The kernel also contains a built-in Falcon block
and storage driver (`drivers/falcon/block.c` and `storage_common.c`), and the
kernel package's boot file list names the A/B device trees
`stm32mp151a-ex5240-mx-falcon-a.dtb` and `stm32mp151a-ex5240-mx-falcon-b.dtb`.

`falcon.ko` is a newBSD snapshot driver built for kernel 6.1.158 with the
`jk-ex5240-0s` platform target. It is not in `/lib/modules`; `snap.sh` loads it
on demand with `insmod`, creates `/dev/falcon`, and controls it through
`/proc/falcon`. `imgutil` uses `/dev/falcon` for snapshot image operations, and
`ex5240-Head_main` runs `bash /home/root/snap.sh`. The `ubiquitous-biosfiles`
package lists `/boot/bios.bin` and `/boot/s-bios.bin`; the firmware 1.02 root
filesystem has an empty `/boot`.

`QuickBoot` resume preserves `boot_id` and uptime; it is not a cold boot.
