# tmd750-panel

Files, commands and programs of the Linux system in the operation panel of the
Kenwood TM-D750.

The crate is offline: it reads and writes text and bytes that the caller has.
It opens no port and no file and starts no program. The facts are those of
firmware 1.02 unless a different version is named. Items mark unverified
behavior.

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
| `dstar_hosts` | The files with the hosts of D-STAR reflectors and repeaters, and how the panel downloads them |
| `gnss` | The sentences of the GNSS receiver and the program that starts it |
| `gpio` | The GPIO lines of the processor |
| `head` | The command server `ex5240-head` on the serial ports, and a client |
| `imgutil` | The program that copies boot snapshots |
| `overlay` | The partition that keeps changed files, and where each one is on it |
| `profile` | The login profile script that starts `ex5240-Head_main` |
| `services` | The services with their programs, units and files |
| `snapshot` | The script that makes boot snapshots, and the state of its driver |
| `usb_gadget` | The USB functions and the scripts that switch them |
| `wl` | The program for the RF test of the WLAN hardware |
| `wlan` | The settings of `wpa_supplicant` and `systemd-networkd` |

Text has `Display` and `FromStr`, binary data `from_bytes` and `to_bytes`. An
error has no password.

## Check a reflector list

The reflector cache on a panel running 1.03 contained a letter between the
reflector name and the address. The following example reads that form and
keeps both entries. Check the HTTP status and transfer length before passing
a download to `replace`. A malformed or empty file leaves the old list intact.

```rust
use tmd750_panel::dstar_hosts::{ReflectorCache, ReflectorName};

let mut cache = ReflectorCache::from_bytes(b"XLX001 A 192.0.2.1\nXLX001 B 192.0.2.2\n")?;
assert!(cache.replace(b"<html>Unavailable</html>").is_err());
assert_eq!(cache.lookup(&ReflectorName::new("XLX001")?).count(), 2);
# Ok::<(), tmd750_panel::Error>(())
```

## Find a changed file

The root file system is read-only. The panel keeps changed files of `/etc` on a
partition of its own, `/dev/mmcblk1p19`, and mounts it over `/etc` when
`ex5240-Head_main` starts. The update from firmware 1.02 to 1.03 leaves this
partition as it is.

```rust
use tmd750_panel::overlay::{Overlay, stored_path};

let mounts = "overlay /etc overlay rw,upperdir=/mnt/upper,workdir=/mnt/work 0 0";
assert!(Overlay::Etc.is_mounted(mounts));
let stored = stored_path(&"/etc/ntp.conf".parse()?);
assert_eq!(stored, Some("/mnt/upper/ntp.conf".parse()?));
# Ok::<(), tmd750_panel::Error>(())
```

`systemd` reads its units before that. So a unit that is only on the partition
does not start with the system. The panel restarts
`wpa_supplicant@wlan0.service` each time WLAN is turned on, and `systemd` reads
a drop-in for that unit from the partition.

## Guard the panel profile

`/etc/profile` sources `/etc/profile.d/ex5240-head.sh` for every login shell.
The script makes the system partition writable for a moment and starts
`ex5240-Head_main`. An interactive SSH login does both once more, also after the
panel program has ended, unless the script begins with a guard:

```rust
use tmd750_panel::profile::{guard_head_profile, unguard_head_profile};

let script = "#!/bin/sh\n/usr/bin/ex5240-Head_main -diSTM0 &\n";
let guarded = guard_head_profile(script)?;
assert!(guarded.starts_with("#!/bin/sh\nif ps -ef | grep"));
assert_eq!(unguard_head_profile(&guarded).as_deref(), Some(script));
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
