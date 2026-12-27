//! The update of the operation panel from firmware 1.02 to 1.03.
//!
//! The panel's own program of firmware 1.02 installs the update on images of
//! the partitions, and a `MainUnit` asks for the steps. Then the test compares
//! every partition with the images that the program unpacked from the archive.
//! The program runs in `bwrap` without a network, and sees no files of this
//! computer but its own.
//!
//! It takes Linux with `bwrap` 0.11 or later, `qemu-arm-static`, `mke2fs`,
//! `debugfs`, `ssh`, `ssh-keygen`, `nsenter` and `pgrep` in `PATH` (the Debian
//! packages `bubblewrap`, `qemu-user-static`, `e2fsprogs`, `openssh-client`,
//! `util-linux` and `procps`), and 8 GB in the directory for temporary files.
//! Three variables name the firmware files and the Dropbear bundle: a release
//! of firmware 1.02, an update archive of firmware 1.03, and the Dropbear
//! binary, host key and libraries from the radio's p19 overlay. Optional
//! `TMD750_P19_IMAGE` names the live p19 image and `TMD750_SSH_KEY` names the
//! private key whose public key is in its `authorized_keys`; set them together.
//! The test then boots v1.03 with pristine `/etc`, applies the p19 upper tree
//! after systemd starts, and checks the panel's WLAN restart starts Dropbear.
//! No key is necessary without those variables:
//!
//! ```text
//! TMD750_V102_RELEASE=release.bin.gz TMD750_V103_ZIP=update.zip \
//!     TMD750_DROPBEAR_BUNDLE=dropbear-bundle \
//!     cargo test --release -p tmd750-emu --test panel_update -- --ignored
//! ```
//!
//! On a Mac it runs in a Linux container. There, `bwrap` needs the options
//! `--security-opt unmask=ALL --security-opt label=disable` of `podman run`.
//! `TMPDIR` has to name a directory on a volume.

use ax25_codec as _;
#[cfg(feature = "unicorn")]
use checked_newtype as _;
use dstar_gateway as _;
#[cfg(feature = "unicorn")]
use dstar_gateway_core as _;
use dstar_gateway_server as _;
use dstar_station as _;
use durable_file as _;
use flate2 as _;
#[cfg(feature = "unicorn")]
use kenwood_tmd750 as _;
#[cfg(feature = "unicorn")]
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mmdvm as _;
use nmea_codec as _;
use serde as _;
use serde_json as _;
use thiserror as _;
use tmd750_panel as _;
use tokio as _;
#[cfg(feature = "unicorn")]
use unicorn_engine as _;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use {tempfile as _, tmd750_emu as _, tmd750_fw as _};

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod update {
    use std::collections::BTreeMap;
    #[cfg(feature = "unicorn")]
    use std::collections::VecDeque;
    use std::error::Error;
    use std::ffi::OsStr;
    use std::fs::{self, File, Permissions};
    use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
    use std::os::fd::OwnedFd;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::{FileExt as _, PermissionsExt as _, symlink};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Output, Stdio};
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::thread;
    use std::time::{Duration, Instant};

    use rustix::fs::{Mode, OFlags};
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};
    #[cfg(feature = "unicorn")]
    use std::sync::{Arc, Mutex};
    use tmd750_emu::panel_update::{MainUnit, Outcome, PanelLine};
    #[cfg(feature = "unicorn")]
    use tmd750_emu::radio::{EmulatedRadio, Storage};
    use tmd750_emu::update::{AbsentWorkPolicy, MaterializeOptions};
    use tmd750_emu::{EmmcHarness, PreparedPartitions};
    use tmd750_fw::artifact::ArtifactDigest;
    use tmd750_fw::firmware::{
        BOOT_INFO_PARTITION, PARTITION_DATA2, PARTITION_DATA3, PARTITION_FIP_B, PARTITION_KERNEL2,
        PARTITION_METADATA1, PARTITION_METADATA2, PARTITION_OVERLAY, PARTITION_QBBANK2,
        PARTITION_RESERVE, PARTITION_ROOTFS2, PARTITION_WORK, PARTITIONS, Partition, partition,
    };
    use tmd750_fw::image::read_range;
    use tmd750_fw::release::{FirmwareFile, FirmwareVersion, Part};
    use tmd750_fw::rootfs::{Content, Inventory};
    use tmd750_fw::testing::{boot_info, boot_metadata};

    type Result<T, E = Box<dyn Error>> = std::result::Result<T, E>;

    /// Offset of the decrypted images in the workspace of the panel's program:
    /// the deck image, then the panel image.
    const DECRYPTED_OFFSET: u64 = 0x3C00_0000;
    /// Offset of the first image in a panel image.
    const FIRST_IMAGE_OFFSET: u64 = 0x2C4;

    /// The Dropbear unit that starts the server from the p19 overlay.
    const DROPBEAR_SERVICE: &str = r"[Unit]
Description=Dropbear SSH server
After=network.target

[Service]
Environment=LD_LIBRARY_PATH=/etc/dropbear/lib
ExecStart=/etc/dropbear/dropbear -F -R -p 22
Restart=always

[Install]
WantedBy=multi-user.target
";

    /// The drop-in that starts Dropbear after the panel restarts WLAN.
    const WPA_DROPIN: &str = "[Service]
ExecStartPost=/bin/systemctl start dropbear.service
ExecStopPost=/bin/systemctl start dropbear.service
";

    /// Starts the panel's program. It uses message queues longer than Linux
    /// allows by itself, and starts programs of the radio, which Linux then
    /// hands to QEMU.
    const SETUP: &str = r"echo 1024 > /proc/sys/fs/mqueue/msg_max || exit 7
/emu/qemu-arm -L / /bin/mount.util-linux -t binfmt_misc none /proc/sys/fs/binfmt_misc || exit 9
echo ':arm:M::\x7fELF\x01\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\x28\x00:\xff\xff\xff\xff\xff\xff\xff\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff:/emu/qemu-arm:F' > /proc/sys/fs/binfmt_misc/register || exit 8
: > /run/mounts
ln -sf /run/mounts /etc/mtab
exec /emu/qemu-arm -L / /usr/bin/ex5240-Head_main -diSTM0
";

    /// Starts the v1.03 systemd in the root filesystem, after the same setup
    /// that the panel's program needs.
    const SETUP_SYSTEMD: &str = r"echo 1024 > /proc/sys/fs/mqueue/msg_max || exit 7
/emu/qemu-arm -L / /bin/mount.util-linux -t binfmt_misc none /proc/sys/fs/binfmt_misc || exit 9
echo ':arm:M::\x7fELF\x01\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\x28\x00:\xff\xff\xff\xff\xff\xff\xff\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff:/emu/qemu-arm:F' > /proc/sys/fs/binfmt_misc/register || exit 8
exec /emu/qemu-arm -L / /lib/systemd/systemd --system --unit=multi-user.target
";

    /// In place of `mount`: it only keeps the list of what is mounted, which
    /// the panel's program looks at.
    const MOUNT: &str = r#"#!/bin/sh
if [ $# -eq 0 ]; then
    while read -r device on type options rest; do
        echo "$device on $on type $type ($options)"
    done < /run/mounts
elif [ $# -eq 2 ]; then
    echo "$1 $2 ext4 rw,relatime 0 0" >> /run/mounts
elif [ "$1" = -t ]; then
    for last; do :; done
    echo "$2 $last $2 rw,relatime 0 0" >> /run/mounts
fi
"#;

    /// In place of `umount`.
    const UNMOUNT: &str = r#"#!/bin/sh
for last; do :; done
grep -v " $last " /run/mounts > /run/mounts.new
cat /run/mounts.new > /run/mounts
"#;

    /// A host file for the reflector host update.
    const CURL: &str = r#"#!/bin/sh
out=
while [ $# -gt 0 ]; do
    case "$1" in
        -o|--output) shift; out=$1 ;;
    esac
    shift
done
if [ -n "$out" ]; then
    printf 'XLX001 1.2.3.4\n' > "$out"
else
    printf 'XLX001 1.2.3.4\n'
fi
"#;

    /// Commands that need a device or a service of the radio. They do nothing.
    const WITHOUT_EFFECT: [&str; 22] = [
        "aplay",
        "arecord",
        "avahi-daemon",
        "bluealsa",
        "bluetoothctl",
        "curl",
        "dmesg",
        "fdisk",
        "hciconfig",
        "hcitool",
        "ifconfig",
        "ip",
        "ircddbgatewayd",
        "modprobe",
        "reboot",
        "sdptool",
        "sudo",
        "systemctl",
        "timeserverd",
        "wl",
        "wpa_cli",
        "wpa_supplicant",
    ];

    /// Devices that are empty files.
    const EMPTY_DEVICES: [&str; 12] = [
        "gpiochip",
        "i2c-0",
        "kmsg",
        "mmcblk0",
        "mmcblk0p1",
        "mmcblk1",
        "mmcblk1p20",
        "spidev4.0",
        "spidev4.1",
        "ttyGS0",
        "ttySTM0",
        "ttySTM5",
    ];

    /// Files of zeros with the lengths that the panel's program maps or reads:
    /// the memory, the display, and the font.
    const ZEROS: [(&str, &str, u64); 3] = [
        ("mem", "/dev/mem", 0x6000_0000),
        ("fb0", "/dev/fb0", 0x0100_0000),
        ("font", "/usr/fontdata/kw_font.bin", 751_976),
    ];

    /// The panel's program in its sandbox, at one end of a serial line.
    struct Panel {
        program: Child,
        line: File,
        received: mpsc::Receiver<Vec<u8>>,
        /// The other end of the line, and a clock without an alarm. Both would
        /// be at their end if nothing had them open.
        _open: (OwnedFd, File),
    }

    impl Panel {
        /// Start the program of the root filesystem in `root`. Its workspace is
        /// `tmp` in the directory.
        fn start(
            directory: &Path,
            root: &Path,
            archive: &Path,
            partitions: &PreparedPartitions,
        ) -> Result<Self> {
            let (line, other_end, device) = serial_line()?;
            let clock = directory.join("rtc0");
            run(Command::new("mkfifo").arg(&clock))?;
            let commands = directory.join("commands");
            write_commands(&commands)?;
            fs::create_dir(directory.join("tmp"))?;
            let empty = directory.join("empty");
            fs::create_dir(&empty)?;

            let mut program = Command::new("bwrap");
            let _options = program
                .args(["--unshare-all", "--clearenv", "--new-session"])
                .args(["--die-with-parent", "--uid", "0", "--gid", "0"])
                .args(["--cap-add", "CAP_SYS_ADMIN", "--overlay-src"])
                .arg(root)
                .args(["--tmp-overlay", "/", "--proc", "/proc", "--dev", "/dev"])
                .args(["--mqueue", "/dev/mqueue"]);
            let mut bind = |option: &str, file: &Path, target: &str| {
                let _options = program.arg(option).arg(file).arg(target);
            };
            bind("--ro-bind", &find("qemu-arm-static")?, "/emu/qemu-arm");
            bind("--ro-bind", &commands, "/usr/local/bin");
            bind("--bind", &directory.join("tmp"), "/tmp");
            if let Some(library) = std::env::var_os("TMD750_I2C_LIB") {
                bind("--ro-bind", Path::new(&library), "/usr/lib/libi2clog.so");
            }
            let card = "/sdHd/1/KENWOOD/TM-D750/FIRMWARE/update.zip";
            bind("--ro-bind", &archive.canonicalize()?, card);
            bind("--dev-bind", &device, "/dev/ttySTM4");
            bind("--bind", &clock, "/dev/rtc0");
            for name in EMPTY_DEVICES {
                let file = empty.join(name);
                drop(File::create_new(&file)?);
                bind("--bind", &file, &format!("/dev/{name}"));
            }
            for (name, target, length) in ZEROS {
                let file = directory.join(name);
                File::create_new(&file)?.set_len(length)?;
                bind("--bind", &file, target);
            }
            for image in partitions.images() {
                bind("--bind", image.path(), &image.partition().device_path());
            }
            let search = "/usr/local/bin:/usr/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin";
            let setup = if std::env::var_os("TMD750_QEMU_STRACE").is_some() {
                SETUP.replace("/emu/qemu-arm -L /", "/emu/qemu-arm -strace -L /")
            } else {
                SETUP.to_owned()
            };
            let setup = if std::env::var_os("TMD750_STRACE").is_some() {
                setup.replace(
                    "/usr/bin/ex5240-Head_main",
                    "/usr/bin/strace -f -e trace=ioctl -v -s 256 /usr/bin/ex5240-Head_main",
                )
            } else {
                setup
            };
            let program = program
                .args(["--setenv", "PATH", search])
                .args(["--setenv", "LD_LIBRARY_PATH", "/etc/dstar/wx/lib/:"])
                .args(["--setenv", "HOME", "/home/root", "--chdir", "/home/root"]);
            let program = if std::env::var_os("TMD750_I2C_LIB").is_some() {
                program.args(["--setenv", "LD_PRELOAD", "/usr/lib/libi2clog.so"])
            } else {
                program
            };
            let program = program
                .args(["/emu/qemu-arm", "-L", "/", "/bin/busybox.nosuid"])
                .args(["sh", "-c", &setup])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;

            let (sender, received) = mpsc::channel();
            let mut reader = line.try_clone()?;
            let _reader = thread::spawn(move || {
                let mut buffer = [0; 4096];
                while let Ok(count) = reader.read(&mut buffer) {
                    let bytes = buffer.get(..count).unwrap_or_default().to_vec();
                    if sender.send(bytes).is_err() {
                        break;
                    }
                }
            });
            let clock = File::options().read(true).write(true).open(clock)?;
            Ok(Self {
                program,
                line,
                received,
                _open: (other_end, clock),
            })
        }
    }

    impl PanelLine for Panel {
        fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.line.write_all(bytes)
        }

        fn receive(&mut self, deadline: Instant) -> io::Result<Vec<u8>> {
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                match self.received.recv_timeout(left.min(Duration::from_secs(1))) {
                    Ok(bytes) => return Ok(bytes),
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(io::Error::other("the serial line has ended"));
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if let Some(status) = self.program.try_wait()? {
                    let message = format!("the panel's program has ended: {status}");
                    return Err(io::Error::other(message));
                }
                if left.is_zero() {
                    return Ok(Vec::new());
                }
            }
        }
    }

    impl Drop for Panel {
        fn drop(&mut self) {
            let _result = self.program.kill();
            let _result = self.program.wait();
        }
    }

    /// The panel's program at the end of the line, with logs of the messages
    /// in both directions, keys that the panel reports as held, and messages
    /// to give to the main unit in place of the panel's own.
    #[cfg(feature = "unicorn")]
    struct PanelLog {
        panel: Panel,
        log: Arc<Mutex<Vec<u32>>>,
        sent: Arc<Mutex<Vec<u32>>>,
        inject: Arc<Mutex<VecDeque<Vec<u8>>>>,
        gpio_keys: Vec<u8>,
        held_keys: Option<u16>,
        flags: u8,
        startup_held: u32,
        buffer: Vec<u8>,
        sent_buffer: Vec<u8>,
    }

    #[cfg(feature = "unicorn")]
    const PENDING_FPM: u8 = 1;
    #[cfg(feature = "unicorn")]
    const PENDING_MODE5: u8 = 2;
    #[cfg(feature = "unicorn")]
    const PENDING_RELEASE: u8 = 4;
    #[cfg(feature = "unicorn")]
    const FPM_RESPONSE_SENT: u8 = 8;

    #[cfg(feature = "unicorn")]
    impl PanelLog {
        fn take_messages(
            buffer: &mut Vec<u8>,
            log: &Arc<Mutex<Vec<u32>>>,
            held_keys: Option<u16>,
            drop_timer: bool,
        ) -> Vec<u8> {
            let mut out = Vec::new();
            while let Some(start) = buffer.windows(4).position(|window| window == b"Head") {
                if start > 0 {
                    let _noise = buffer.drain(..start);
                }
                if buffer.len() < 16 {
                    break;
                }
                let kind = buffer
                    .get(8..12)
                    .and_then(<[u8]>::first_chunk)
                    .copied()
                    .map(u32::from_le_bytes)
                    .unwrap_or_default();
                let length = buffer
                    .get(14..16)
                    .and_then(<[u8]>::first_chunk)
                    .copied()
                    .map(u16::from_le_bytes)
                    .map_or(0, usize::from);
                let end = 16 + length + 4;
                if buffer.len() < end {
                    break;
                }
                let mut message = buffer.drain(..end).collect::<Vec<u8>>();
                if let Ok(mut log) = log.lock() {
                    log.push(kind);
                }
                if let Some(keys) = held_keys
                    && kind == 0x0010_0403
                    && length >= 2
                    && let Some(field) = message.get_mut(16..18)
                {
                    field.copy_from_slice(&keys.to_le_bytes());
                }
                if kind == 0x0A30_0003 {
                    println!("panel 0a300003: {message:02x?}");
                }
                if kind == 0x0010_0201 {
                    println!("panel 00100201: {message:02x?}");
                }
                if drop_timer && kind == 0x0010_0302 {
                    continue;
                }
                out.extend_from_slice(&message);
            }
            out
        }
    }

    #[cfg(feature = "unicorn")]
    impl PanelLog {
        /// Answer a key request with the held MENU key.
        fn inject_held_keys(queue: &mut VecDeque<Vec<u8>>) {
            queue.push_back(panel_message(
                0x0081,
                0x0001,
                0x0010_0403,
                &[0x00, 0x01, 0, 0, 26, 1, 1, 0, 0, 0],
            ));
        }
    }

    #[cfg(feature = "unicorn")]
    impl PanelLine for PanelLog {
        fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
            let kind = bytes
                .get(8..12)
                .and_then(<[u8]>::first_chunk)
                .copied()
                .map(u32::from_le_bytes)
                .unwrap_or_default();
            if kind == 0x0110_2502 {
                if let Ok(mut queue) = self.inject.lock() {
                    for code in &self.gpio_keys {
                        queue.push_back(panel_message(
                            0x0091,
                            0x020E,
                            0x0110_2202,
                            &[1, *code, 0, 0],
                        ));
                    }
                }
                self.flags |= PENDING_RELEASE;
            }
            if kind == 0x0010_0501
                && let Ok(mut queue) = self.inject.lock()
            {
                queue.push_back(panel_message(0x0081, 0x0001, 0x0010_0503, &[]));
            }
            if kind == 0x0010_0401 || kind == 0x0110_2502 {
                if let Ok(mut queue) = self.inject.lock() {
                    Self::inject_held_keys(&mut queue);
                }
                self.flags |= PENDING_FPM;
            }
            if kind == 0x0A30_0001 && self.flags & FPM_RESPONSE_SENT == 0 {
                self.flags |= FPM_RESPONSE_SENT;
                if let Ok(mut queue) = self.inject.lock() {
                    queue.push_back(panel_message(
                        0x00A3,
                        0x000E,
                        0x0A30_0003,
                        &[0x01, 0, 0, 0, 0, 0x01],
                    ));
                }
            }
            self.sent_buffer.extend_from_slice(bytes);
            let _messages = Self::take_messages(&mut self.sent_buffer, &self.sent, None, false);
            self.panel.send(bytes)
        }

        fn receive(&mut self, deadline: Instant) -> io::Result<Vec<u8>> {
            let mut out = Vec::new();
            if self.startup_held < 30 {
                self.startup_held += 1;
                if let Ok(mut queue) = self.inject.lock() {
                    Self::inject_held_keys(&mut queue);
                }
                if self.startup_held == 30 {
                    self.flags |= PENDING_FPM;
                }
            }
            if self.flags & PENDING_FPM != 0 {
                self.flags &= !PENDING_FPM;
                if let Ok(mut queue) = self.inject.lock() {
                    queue.push_back(panel_message(0x0081, 0x0001, 0x0010_0201, &[]));
                }
                self.flags |= PENDING_MODE5;
            }
            if self.flags & PENDING_MODE5 != 0 {
                self.flags &= !PENDING_MODE5;
                if let Ok(mut queue) = self.inject.lock() {
                    queue.push_back(panel_message(0x0081, 0x0001, 0x0110_1402, &[]));
                }
            }
            if self.flags & PENDING_RELEASE != 0 {
                self.flags &= !PENDING_RELEASE;
                if let Ok(mut queue) = self.inject.lock() {
                    for code in &self.gpio_keys {
                        queue.push_back(panel_message(
                            0x0091,
                            0x020E,
                            0x0110_2202,
                            &[0, *code, 0, 0],
                        ));
                    }
                }
            }
            if let Ok(mut inject) = self.inject.lock() {
                while let Some(message) = inject.pop_front() {
                    out.extend_from_slice(&message);
                }
            }
            if !out.is_empty() {
                return Ok(out);
            }
            let bytes = self.panel.receive(deadline)?;
            if bytes.is_empty() {
                return Ok(Vec::new());
            }
            self.buffer.extend_from_slice(&bytes);
            Ok(Self::take_messages(
                &mut self.buffer,
                &self.log,
                self.held_keys,
                true,
            ))
        }
    }

    /// A message from one part of the radio to another, as the serial line
    /// carries it.
    #[cfg(feature = "unicorn")]
    fn panel_message(source: u16, destination: u16, kind: u32, data: &[u8]) -> Vec<u8> {
        let length = u16::try_from(data.len()).unwrap_or(u16::MAX);
        [
            b"Head",
            &source.to_le_bytes()[..],
            &destination.to_le_bytes()[..],
            &kind.to_le_bytes()[..],
            &0_u16.to_le_bytes()[..],
            &length.to_le_bytes()[..],
            data,
            b"Tail",
        ]
        .concat()
    }

    /// Both ends of a serial line, and the path of the second one.
    fn serial_line() -> Result<(File, OwnedFd, PathBuf)> {
        let line = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        grantpt(&line)?;
        unlockpt(&line)?;
        let name = ptsname(&line, Vec::new())?;
        let flags = OFlags::RDWR | OFlags::NOCTTY;
        let other_end = rustix::fs::open(&name, flags, Mode::empty())?;
        let mut attributes = tcgetattr(&other_end)?;
        attributes.make_raw();
        tcsetattr(&other_end, OptionalActions::Now, &attributes)?;
        let path = PathBuf::from(OsStr::from_bytes(name.as_bytes()));
        Ok((File::from(line), other_end, path))
    }

    /// The commands that the panel's program finds before those of the radio.
    fn write_commands(directory: &Path) -> io::Result<()> {
        fs::create_dir(directory)?;
        let nothing = WITHOUT_EFFECT.map(|name| (name, "#!/bin/sh\n"));
        for (name, script) in
            nothing
                .into_iter()
                .chain([("mount", MOUNT), ("umount", UNMOUNT), ("curl", CURL)])
        {
            let path = directory.join(name);
            fs::write(&path, script)?;
            fs::set_permissions(&path, Permissions::from_mode(0o755))?;
        }
        Ok(())
    }

    /// Run a command of this computer to its end.
    fn run(command: &mut Command) -> Result<()> {
        let status = command.status()?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{}: {status}", command.get_program().display()).into())
        }
    }

    /// The file of a command in `PATH`.
    fn find(command: &str) -> Result<PathBuf> {
        let path = std::env::var_os("PATH").ok_or("PATH is not set")?;
        std::env::split_paths(&path)
            .map(|directory| directory.join(command))
            .find(|file| file.is_file())
            .ok_or_else(|| format!("{command} is not in PATH").into())
    }

    fn input(variable: &str) -> Result<PathBuf> {
        Ok(std::env::var_os(variable)
            .ok_or_else(|| format!("set {variable}"))?
            .into())
    }

    /// Put a representative Dropbear runtime, unit and account on the p19
    /// overlay. The files stay under `/upper`, which the radio mounts as `/etc`.
    fn write_overlay(configuration: &Path, rootfs: &Path, public_key: &str) -> Result<()> {
        let upper = configuration.join("upper");
        let dropbear = upper.join("dropbear");
        let lib = dropbear.join("lib");
        let home = dropbear.join("home");
        let ssh = home.join(".ssh");
        let unit = upper.join("systemd/system");
        let wants = unit.join("multi-user.target.wants");
        let wpa = unit.join("wpa_supplicant@wlan0.service.d");
        let ld = upper.join("ld.so.conf.d");
        let profile = upper.join("profile.d");
        for directory in [&lib, &ssh, &wants, &wpa, &ld, &profile] {
            fs::create_dir_all(directory)?;
        }
        fs::write(unit.join("dropbear.service"), DROPBEAR_SERVICE)?;
        fs::write(wpa.join("10-dropbear.conf"), WPA_DROPIN)?;
        symlink(
            "/etc/systemd/system/dropbear.service",
            wants.join("dropbear.service"),
        )?;
        fs::write(dropbear.join("authorized_keys"), public_key)?;
        fs::write(ssh.join("authorized_keys"), public_key)?;
        let passwd = fs::read_to_string(rootfs.join("etc/passwd"))?.replace(
            "root:x:0:0:root:/home/root:",
            "root:x:0:0:root:/etc/dropbear/home:",
        );
        assert!(
            passwd.contains("root:x:0:0:root:/etc/dropbear/home:"),
            "root home is on p19"
        );
        fs::write(upper.join("passwd"), passwd)?;
        let _shadow = fs::copy(rootfs.join("etc/shadow"), upper.join("shadow"))?;
        let _cache = fs::copy(rootfs.join("etc/ld.so.cache"), upper.join("ld.so.cache"))?;
        fs::write(
            ld.join("armhf.conf"),
            "/usr/lib/arm-linux-gnueabihf\n/lib/arm-linux-gnueabihf\n",
        )?;
        let profile_script =
            tmd750_panel::profile::guard_head_launch("/usr/bin/ex5240-Head_main -diSTM0 &\n")?;
        fs::write(profile.join("ex5240-head.sh"), profile_script)?;
        fs::set_permissions(
            profile.join("ex5240-head.sh"),
            Permissions::from_mode(0o755),
        )?;
        fs::set_permissions(&home, Permissions::from_mode(0o700))?;
        fs::set_permissions(&ssh, Permissions::from_mode(0o700))?;
        fs::set_permissions(ssh.join("authorized_keys"), Permissions::from_mode(0o600))?;
        fs::set_permissions(
            dropbear.join("authorized_keys"),
            Permissions::from_mode(0o600),
        )?;
        let bundle = std::env::var_os("TMD750_DROPBEAR_BUNDLE").map(PathBuf::from);
        let source = bundle.as_deref();
        let copy = |name: &str, target: &Path| -> Result<()> {
            if let Some(source) = source {
                let _bytes = fs::copy(source.join(name), target)?;
            } else {
                fs::write(target, name.as_bytes())?;
            }
            Ok(())
        };
        copy("dropbear", &dropbear.join("dropbear"))?;
        fs::set_permissions(dropbear.join("dropbear"), Permissions::from_mode(0o755))?;
        if let Some(source) = source {
            let host_key = source.join("dropbear_ed25519_host_key");
            if host_key.is_file() {
                let _bytes = fs::copy(&host_key, dropbear.join("dropbear_ed25519_host_key"))?;
                fs::set_permissions(
                    dropbear.join("dropbear_ed25519_host_key"),
                    Permissions::from_mode(0o600),
                )?;
            }
        }
        let libraries = [
            ("libcrypt.so.1", "libcrypt.so.1"),
            ("libtomcrypt.so.1", "libtomcrypt.so.1.0.1"),
            ("libtommath.so.1", "libtommath.so.1.2.0"),
            ("libgmp.so.10", "libgmp.so.10.4.1"),
            ("libz.so.1", "libz.so.1.3.2"),
            ("libc.so.6", "libc.so.6"),
            ("ld-linux-armhf.so.3", "ld-linux-armhf.so.3"),
        ];
        for (source_name, target_name) in libraries {
            let target = lib.join(target_name);
            if let Some(source) = source {
                let _bytes = fs::copy(source.join("lib").join(source_name), &target)?;
            } else {
                fs::write(&target, source_name.as_bytes())?;
            }
            if source_name != target_name {
                symlink(target_name, lib.join(source_name))?;
            }
        }
        Ok(())
    }

    /// Images of a panel that uses side 0 and has firmware 1.02 on both sides.
    /// Its boot records and the file system of the changed configuration have
    /// content. The others have only a mark at the end.
    fn flash_memory(directory: &Path, rootfs: &Path, public_key: &str) -> Result<EmmcHarness> {
        let sources = directory.join("sources");
        fs::create_dir(&sources)?;
        let versions = ["V1.02.000", "V1.02.000", "V1.02.000", "", "", ""];
        let mut images = BTreeMap::new();
        for partition in PARTITIONS {
            let content = match partition.id() {
                PARTITION_WORK | PARTITION_RESERVE => continue,
                PARTITION_METADATA1 | PARTITION_METADATA2 => boot_metadata(0, 1),
                BOOT_INFO_PARTITION => boot_info(0, [versions, versions]),
                _ => Vec::new(),
            };
            let path = sources.join(partition.name());
            let file = File::create_new(&path)?;
            file.set_len(partition.size_bytes())?;
            file.write_all_at(b"end", partition.size_bytes() - 3)?;
            file.write_all_at(&content, 0)?;
            if partition.id() == PARTITION_OVERLAY {
                if let Some(image) = std::env::var_os("TMD750_P19_IMAGE") {
                    let _bytes = fs::copy(Path::new(&image), &path)?;
                } else {
                    let configuration = directory.join("configuration");
                    fs::create_dir_all(configuration.join("upper"))?;
                    fs::write(configuration.join("upper/hostname"), "example\n")?;
                    write_overlay(&configuration, rootfs, public_key)?;
                    run(Command::new("mke2fs")
                        .args(["-q", "-F", "-t", "ext4", "-d"])
                        .args([&configuration, &path]))?;
                }
            }
            let _none = images.insert(partition.device_number(), path);
        }
        Ok(EmmcHarness::new(images, directory.join("flash")))
    }

    /// Generate an SSH key pair for the test. The private key is returned with
    /// the public key that goes into `authorized_keys`.
    fn generate_key(directory: &Path) -> Result<(PathBuf, String)> {
        let private = directory.join("testkey");
        run(Command::new(find("ssh-keygen")?)
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&private))?;
        let public = fs::read_to_string(private.with_extension("pub"))?;
        Ok((private, public))
    }

    /// Extract the `/upper` tree of a p19 image.
    fn extract_p19_upper(image: &Path, target: &Path) -> Result<PathBuf> {
        let file = FirmwareFile::open(image)?;
        let _inventory = Inventory::extract(&file, Path::new("debugfs"), target)?;
        let upper = target.join("upper");
        if !upper.is_dir() {
            return Err(format!("no /upper in {}", image.display()).into());
        }
        Ok(upper)
    }

    /// Install the deck image into a fresh main-unit flash and check its boot
    /// record.
    #[cfg(feature = "unicorn")]
    fn check_main_unit_boot_record(deck: &[u8]) -> Result<()> {
        let storage = Storage::new();
        let radio = EmulatedRadio::power_on_with(deck, storage)?;
        let storage = radio.power_off()?;
        let bytes = storage.to_bytes();
        let boot_record = bytes
            .get(0xA8_0000..0xA8_0004)
            .ok_or("main unit boot record")?;
        assert_eq!(boot_record, &[0, 0, 0, 0][..], "main unit boot record");
        Ok(())
    }

    /// Use the live p19 key when `TMD750_SSH_KEY` is set, otherwise generate one.
    fn test_key(directory: &Path, p19_image: Option<&Path>) -> Result<(PathBuf, String)> {
        if let Some(key) = std::env::var_os("TMD750_SSH_KEY") {
            let private = PathBuf::from(key);
            let image = p19_image.ok_or("set TMD750_P19_IMAGE with TMD750_SSH_KEY")?;
            let tree = extract_p19_upper(image, &directory.join("p19-key-tree"))?;
            let public = fs::read_to_string(tree.join("dropbear/home/.ssh/authorized_keys"))?;
            Ok((private, public))
        } else if p19_image.is_some() {
            Err("set TMD750_SSH_KEY with TMD750_P19_IMAGE".into())
        } else {
            generate_key(directory)
        }
    }

    /// Patch the v1.03 systemd 253.1 for qemu-arm. The first branch makes the
    /// generator sandbox fall back on EINVAL, as systemd 254 does. The second
    /// uses fork in `safe_fork_full`, because qemu-arm's clone child segfaults.
    fn patch_systemd(root: &Path) -> Result<()> {
        let core = File::options()
            .read(true)
            .write(true)
            .open(root.join("lib/systemd/libsystemd-core-253.so"))?;
        let mut branch = [0; 2];
        core.read_exact_at(&mut branch, 0x0008_cd28)?;
        assert_eq!(branch, [0x43, 0xd1], "systemd core branch");
        core.write_all_at(&[0xff, 0xe7], 0x0008_cd28)?;
        let shared = File::options()
            .read(true)
            .write(true)
            .open(root.join("lib/systemd/libsystemd-shared-253.so"))?;
        let mut branch = [0; 2];
        shared.read_exact_at(&mut branch, 0x0010_a74e)?;
        assert_eq!(branch, [0x7a, 0xd1], "systemd shared branch");
        shared.write_all_at(&[0x00, 0xbf], 0x0010_a74e)?;
        Ok(())
    }

    /// A running systemd, killed when the test leaves the scope.
    struct Systemd(Child);

    impl Drop for Systemd {
        fn drop(&mut self) {
            let _result = self.0.kill();
            let _result = self.0.wait();
        }
    }

    /// Start the v1.03 systemd in `root` with the p19 upper tree bound at
    /// `/p19`. It shares the network namespace so that Dropbear can bind port
    /// 22 and the test can reach it.
    fn boot_systemd(
        root: &Path,
        directory: &Path,
        commands: &Path,
        p19_upper: &Path,
        stub_supplicant: bool,
    ) -> Result<Systemd> {
        let mut program = Command::new("bwrap");
        let _options = program
            .args(["--unshare-ipc", "--unshare-pid", "--unshare-uts"])
            .args(["--unshare-cgroup", "--share-net", "--clearenv"])
            .args(["--new-session", "--die-with-parent", "--as-pid-1"])
            .args(["--uid", "0", "--gid", "0"])
            .args(["--cap-add", "CAP_SYS_ADMIN", "--cap-add", "CAP_NET_ADMIN"])
            .args(["--cap-add", "CAP_NET_BIND_SERVICE", "--overlay-src"])
            .arg(root)
            .args(["--tmp-overlay", "/", "--proc", "/proc", "--dev", "/dev"])
            .args(["--mqueue", "/dev/mqueue", "--bind", "/sys", "/sys"])
            .arg("--ro-bind")
            .arg(find("qemu-arm-static")?)
            .arg("/emu/qemu-arm")
            .arg("--ro-bind")
            .arg(p19_upper)
            .arg("/p19")
            .arg("--bind")
            .arg(directory.join("tmp"))
            .arg("/tmp");
        if stub_supplicant {
            let _options = program
                .arg("--ro-bind")
                .arg(commands.join("wpa_supplicant"))
                .arg("/usr/sbin/wpa_supplicant");
        }
        let _options = program
            .args([
                "--setenv",
                "PATH",
                "/usr/local/bin:/usr/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin",
            ])
            .args(["--setenv", "HOME", "/home/root", "--chdir", "/home/root"])
            .args(["/emu/qemu-arm", "-L", "/", "/bin/busybox.nosuid"])
            .args(["sh", "-c", SETUP_SYSTEMD])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Ok(Systemd(program.spawn()?))
    }

    /// The PID of the program inside a bwrap process.
    fn child_pid(parent: &Child) -> Result<u32> {
        let parent = parent.id().to_string();
        let output = Command::new(find("pgrep")?)
            .args(["-P", parent.as_str()])
            .output()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let pid = text
            .lines()
            .next()
            .ok_or("no child of bwrap")?
            .trim()
            .parse::<u32>()?;
        Ok(pid)
    }

    /// Run `systemctl` inside the systemd namespace of `child`.
    fn systemctl(child: u32, arguments: &[&str]) -> Result<Output> {
        let child = child.to_string();
        let output = Command::new(find("nsenter")?)
            .args(["-t", child.as_str(), "-p", "-m", "-u", "-i", "-n", "--"])
            .arg("/bin/systemctl")
            .args(arguments)
            .output()?;
        Ok(output)
    }

    /// Wait until systemd has reached a running state.
    fn wait_systemd(child: u32) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let output = systemctl(child, &["is-system-running"])?;
            let state = String::from_utf8_lossy(&output.stdout);
            let state = state.trim();
            if state == "running" || state == "degraded" {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(format!("systemd did not start: {state}").into());
            }
            thread::sleep(Duration::from_millis(200));
        }
    }

    /// Copy the p19 upper tree into `/etc` after systemd has started.
    fn copy_p19(child: u32) -> Result<()> {
        let child = child.to_string();
        let mount = Command::new(find("nsenter")?)
            .args(["-t", child.as_str(), "-p", "-m", "-u", "-i", "-n", "--"])
            .args(["/bin/mount", "-o", "remount,rw", "/"])
            .output()?;
        if !mount.status.success() {
            return Err(format!("remount root: {}", String::from_utf8_lossy(&mount.stderr)).into());
        }
        let output = Command::new(find("nsenter")?)
            .args(["-t", child.as_str(), "-p", "-m", "-u", "-i", "-n", "--"])
            .args(["/bin/cp", "-a", "/p19/.", "/etc/"])
            .output()?;
        if !output.status.success() {
            return Err(format!("copy p19: {}", String::from_utf8_lossy(&output.stderr)).into());
        }
        Ok(())
    }

    /// Run a command through SSH as root with the test key.
    fn ssh(private_key: &Path, command: &str) -> Result<Output> {
        let output = Command::new(find("ssh")?)
            .args(["-F", "/dev/null", "-i"])
            .arg(private_key)
            .args(["-p", "22", "-o", "StrictHostKeyChecking=no"])
            .args([
                "-o",
                "UserKnownHostsFile=/dev/null",
                "-o",
                "GlobalKnownHostsFile=/dev/null",
            ])
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=1"])
            .args(["-o", "LogLevel=ERROR", "-o", "IdentitiesOnly=yes"])
            .args(["-o", "IdentityAgent=none", "root@127.0.0.1"])
            .arg(command)
            .output()?;
        Ok(output)
    }

    /// Check the p19 overlay entries and that v1.03 does not carry Dropbear.
    fn check_p19_and_v103(
        overlay: &Inventory,
        v103: &Inventory,
        p19_upper: &Path,
        public_key: &str,
    ) -> Result<()> {
        let entries = overlay.entries();
        for path in [
            "/upper/dropbear/dropbear",
            "/upper/dropbear/lib/libcrypt.so.1",
            "/upper/dropbear/lib/libtomcrypt.so.1",
            "/upper/dropbear/lib/libtommath.so.1",
            "/upper/dropbear/lib/libgmp.so.10",
            "/upper/dropbear/lib/libz.so.1",
            "/upper/dropbear/lib/libc.so.6",
            "/upper/dropbear/lib/ld-linux-armhf.so.3",
            "/upper/dropbear/home/.ssh/authorized_keys",
            "/upper/dropbear/authorized_keys",
            "/upper/dropbear/dropbear_ed25519_host_key",
            "/upper/systemd/system/dropbear.service",
            "/upper/systemd/system/multi-user.target.wants/dropbear.service",
            "/upper/systemd/system/wpa_supplicant@wlan0.service.d/10-dropbear.conf",
            "/upper/passwd",
            "/upper/shadow",
            "/upper/ld.so.conf.d/armhf.conf",
            "/upper/ld.so.cache",
            "/upper/profile.d/ex5240-head.sh",
        ] {
            assert!(entries.contains_key(path), "{path} is on p19");
        }
        let authorized = entries
            .get("/upper/dropbear/home/.ssh/authorized_keys")
            .ok_or("no root key")?;
        assert_eq!(authorized.mode() & 0o777, 0o600, "key permissions");
        let Content::Regular(digest) = authorized.content() else {
            return Err("key is not a file".into());
        };
        assert_eq!(
            digest,
            &ArtifactDigest::of_bytes(public_key.as_bytes()).sha256,
            "key content"
        );
        let binary = entries
            .get("/upper/dropbear/dropbear")
            .ok_or("no dropbear")?;
        assert_eq!(binary.mode() & 0o777, 0o755, "dropbear permissions");
        let link = entries
            .get("/upper/systemd/system/multi-user.target.wants/dropbear.service")
            .ok_or("no unit link")?;
        assert!(
            matches!(link.content(), Content::Link(target) if target.as_slice() == b"/etc/systemd/system/dropbear.service"),
            "unit link"
        );
        let service = fs::read_to_string(p19_upper.join("systemd/system/dropbear.service"))?;
        assert!(
            service.contains("Environment=LD_LIBRARY_PATH=/etc/dropbear/lib"),
            "dropbear library path"
        );
        assert!(
            service.contains("ExecStart=/etc/dropbear/dropbear -F -R -p 22"),
            "dropbear command"
        );
        let dropin = fs::read_to_string(
            p19_upper.join("systemd/system/wpa_supplicant@wlan0.service.d/10-dropbear.conf"),
        )?;
        assert!(
            dropin.contains("ExecStartPost=/bin/systemctl start dropbear.service"),
            "drop-in start hook"
        );
        assert!(
            dropin.contains("ExecStopPost=/bin/systemctl start dropbear.service"),
            "drop-in stop hook"
        );
        let passwd = fs::read_to_string(p19_upper.join("passwd"))?;
        assert!(
            passwd.contains("root:x:0:0:root:/etc/dropbear/home:"),
            "root home on p19"
        );
        let key = fs::read_to_string(p19_upper.join("dropbear/home/.ssh/authorized_keys"))?;
        assert_eq!(key, public_key, "authorized key content");
        let _shadow = fs::metadata(p19_upper.join("shadow"))?;
        let _cache = fs::metadata(p19_upper.join("ld.so.cache"))?;
        let ld = fs::read_to_string(p19_upper.join("ld.so.conf.d/armhf.conf"))?;
        assert!(
            ld.contains("/usr/lib/arm-linux-gnueabihf"),
            "armhf library path on p19"
        );
        let profile = fs::read_to_string(p19_upper.join("profile.d/ex5240-head.sh"))?;
        assert!(
            profile.contains("[e]x5240-Head_main"),
            "panel profile guard on p19"
        );
        for path in [
            "/usr/sbin/dropbear",
            "/usr/lib/arm-linux-gnueabihf/libtomcrypt.so.1",
            "/usr/lib/arm-linux-gnueabihf/libtommath.so.1",
            "/usr/lib/arm-linux-gnueabihf/libcrypt.so.1",
        ] {
            assert!(!v103.entries().contains_key(path), "{path} is not in v1.03");
        }
        Ok(())
    }

    /// Boot the v1.03 root filesystem with a pristine `/etc`, apply the p19
    /// upper tree after systemd has started, and check that the panel's WLAN
    /// restart starts Dropbear and accepts the test key.
    fn verify_dropbear(
        v103: &FirmwareFile,
        directory: &Path,
        p19_upper: &Path,
        private_key: &Path,
    ) -> Result<()> {
        let root_v103 = directory.join("root-v103");
        let _inventory = Inventory::extract(v103, Path::new("debugfs"), &root_v103)?;
        fs::write(
            root_v103.join("etc/systemd/system/sys-subsystem-net-devices-wlan0.device"),
            "[Unit]\nDescription=wlan0\n",
        )?;
        patch_systemd(&root_v103)?;
        let commands = directory.join("commands");
        let mut systemd = boot_systemd(&root_v103, directory, &commands, p19_upper, false)?;
        let child = child_pid(&systemd.0)?;
        wait_systemd(child)?;
        copy_p19(child)?;
        let enabled = systemctl(child, &["is-enabled", "dropbear.service"])?;
        assert_eq!(
            String::from_utf8_lossy(&enabled.stdout).trim(),
            "enabled",
            "dropbear unit enabled"
        );
        let _restart = systemctl(child, &["restart", "wpa_supplicant@wlan0.service"])?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let output = ssh(
                private_key,
                "echo ssh-ok; id; pwd; systemctl is-active dropbear.service",
            )?;
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                assert!(text.contains("ssh-ok"), "ssh output: {text}");
                assert!(text.contains("uid=0(root)"), "ssh output: {text}");
                assert!(text.contains("/etc/dropbear/home"), "ssh output: {text}");
                assert!(text.contains("active"), "ssh output: {text}");
                break;
            }
            if Instant::now() >= deadline {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!("ssh did not answer: {stderr}").into());
            }
            thread::sleep(Duration::from_millis(200));
        }
        let wpa = systemctl(child, &["is-active", "wpa_supplicant@wlan0.service"])?;
        assert_eq!(
            String::from_utf8_lossy(&wpa.stdout).trim(),
            "failed",
            "wpa_supplicant failed without config"
        );
        let stop = systemctl(child, &["stop", "dropbear.service"])?;
        assert!(
            stop.status.success(),
            "stop dropbear: {}",
            String::from_utf8_lossy(&stop.stderr)
        );
        let reset = systemctl(child, &["reset-failed", "dropbear.service"])?;
        assert!(
            reset.status.success(),
            "reset dropbear: {}",
            String::from_utf8_lossy(&reset.stderr)
        );
        let _restart = systemctl(child, &["restart", "wpa_supplicant@wlan0.service"])?;
        let active = systemctl(child, &["is-active", "dropbear.service"])?;
        assert_eq!(
            String::from_utf8_lossy(&active.stdout).trim(),
            "active",
            "dropbear started by the drop-in"
        );
        let output = ssh(private_key, "echo ssh-ok")?;
        assert!(
            output.status.success(),
            "ssh after the drop-in: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let _result = systemd.0.kill();
        let _result = systemd.0.wait();

        // A succeeding supplicant exercises ExecStartPost.
        let mut systemd = boot_systemd(&root_v103, directory, &commands, p19_upper, true)?;
        let child = child_pid(&systemd.0)?;
        wait_systemd(child)?;
        copy_p19(child)?;
        let _restart = systemctl(child, &["restart", "wpa_supplicant@wlan0.service"])?;
        let active = systemctl(child, &["is-active", "dropbear.service"])?;
        assert_eq!(
            String::from_utf8_lossy(&active.stdout).trim(),
            "active",
            "dropbear started by ExecStartPost"
        );
        let output = ssh(private_key, "echo ssh-ok")?;
        assert!(
            output.status.success(),
            "ssh after ExecStartPost: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let _result = systemd.0.kill();
        let _result = systemd.0.wait();
        Ok(())
    }

    /// Length of an image after its encryption, which adds 1 to 16 bytes.
    const fn encrypted(length: u64) -> u64 {
        (length / 16 + 1) * 16
    }

    /// Copy a file from an offset on.
    fn copy_from(file: &Path, offset: u64, copy: &Path) -> Result<()> {
        let mut file = File::open(file)?;
        let _offset = file.seek(SeekFrom::Start(offset))?;
        let _length = io::copy(&mut file, &mut File::create_new(copy)?)?;
        Ok(())
    }

    /// A partition has this part of the panel image at its start, and behind it
    /// the bytes that it had before.
    fn check_partition(
        harness: &EmmcHarness,
        partition: Partition,
        panel_image: &Path,
        offset: u64,
        length: u64,
    ) -> Result<()> {
        let source = harness
            .images()
            .get(&partition.device_number())
            .ok_or("no image")?;
        let mut update = File::open(panel_image)?;
        let _offset = update.seek(SeekFrom::Start(offset))?;
        let mut before = File::open(source)?;
        let _offset = before.seek(SeekFrom::Start(length))?;
        let expected = ArtifactDigest::of_reader(update.take(length).chain(before))?;
        let found = ArtifactDigest::of_file(&harness.image_path(partition))?;
        let name = partition.name();
        assert_eq!(found, expected, "{name}: the update, and nothing else");
        Ok(())
    }

    /// Every partition that is written holds its image from the archive.
    fn check_partitions(harness: &EmmcHarness, panel_image: &Path) -> Result<()> {
        let file = FirmwareFile::open(panel_image)?;
        assert_eq!(file.version(), Some(FirmwareVersion::V103), "panel image");
        let header = file.panel().ok_or("no panel header")?;
        let [_, data2, data3] = &header.records;
        let mut offset = FIRST_IMAGE_OFFSET;
        for (length, target) in [
            (header.boot_size_a, None),
            (header.boot_size_b, Some(PARTITION_FIP_B)),
            (header.rootfs_size, Some(PARTITION_ROOTFS2)),
            (header.kernel_size_a, None),
            (header.kernel_size_b, Some(PARTITION_KERNEL2)),
            (data2.size, Some(PARTITION_DATA2)),
            (data3.size, Some(PARTITION_DATA3)),
            (header.quick_boot_size_a, None),
            (header.quick_boot_size_b, Some(PARTITION_QBBANK2)),
        ] {
            let length = u64::from(length);
            if let Some(id) = target {
                check_partition(harness, partition(id), panel_image, offset, length)?;
            }
            offset += length;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires Linux with bwrap, TMD750_V102_RELEASE, TMD750_V103_ZIP and TMD750_DROPBEAR_BUNDLE"]
    fn firmware_102_installs_firmware_103() -> Result<()> {
        let release = FirmwareFile::open(input("TMD750_V102_RELEASE")?)?;
        let archive = input("TMD750_V103_ZIP")?;
        if std::env::var_os("TMD750_DROPBEAR_BUNDLE").is_none() {
            return Err("set TMD750_DROPBEAR_BUNDLE to the Dropbear bundle".into());
        }
        let temporary = tempfile::tempdir()?;
        let directory = temporary.path();
        let root = directory.join("root");
        let _inventory = Inventory::extract(&release, Path::new("debugfs"), &root)?;
        let p19_image = std::env::var_os("TMD750_P19_IMAGE").map(PathBuf::from);
        let (private_key, public_key) = test_key(directory, p19_image.as_deref())?;
        let harness = flash_memory(directory, &root, &public_key)?;
        let [partitions @ .., _reserve] = PARTITIONS;
        let options = MaterializeOptions {
            absent_work: AbsentWorkPolicy::Synthetic,
            ..MaterializeOptions::default()
        };
        let prepared = harness.materialize_partitions(&partitions, options)?;
        let overlay = prepared
            .image(partition(PARTITION_OVERLAY))
            .ok_or("no overlay image")?;
        let overlay_path = overlay.path().to_path_buf();
        let overlay_digest = overlay.digest();

        let mut unit = MainUnit::new(Panel::start(directory, &root, &archive, &prepared)?);
        let archives = unit.archives()?;
        let [archive] = archives.as_slice() else {
            return Err(format!("another number of archives: {archives:?}").into());
        };
        assert_eq!(archive.version(), "V1.03.000", "version of the archive");
        let outcome = unit.install(archive)?;
        // The program ends here, as it does when a radio is switched off.
        drop(unit);
        let Outcome::Installed { main_unit_firmware } = outcome else {
            return Err(format!("not installed: {outcome:?}").into());
        };

        let changed: Vec<_> = prepared
            .changed()?
            .iter()
            .map(|partition| partition.name())
            .collect();
        assert_eq!(
            changed,
            [
                "metadata1",
                "fip-b",
                "rootfs2",
                "kernel2",
                "data1",
                "data2",
                "data3",
                "qbbank2",
                "work"
            ],
            "side 1, the boot records and the workspace"
        );
        assert!(!changed.contains(&"work2"), "p19 is not written");
        assert_eq!(
            ArtifactDigest::of_file(&overlay_path)?,
            overlay_digest,
            "p19 unchanged"
        );
        let metadata = harness.read_boot_metadata()?;
        assert_eq!(
            (metadata.active_index(), metadata.previous_active_index()),
            (1, 0),
            "side in use and side before"
        );
        let boot = harness.read_boot_info()?;
        assert_eq!(boot.boot_side(), 1, "side of the boot information");
        let [_, [version, ..]] = boot.versions();
        assert_eq!(version, "V1.03.000", "version of side 1");

        let workspace = directory.join("tmp/release/EX-5240_Release.bin");
        let images = directory.join("deck image and panel image");
        copy_from(&workspace, DECRYPTED_OFFSET, &images)?;
        let deck = FirmwareFile::open(&images)?.range(Part::Deck);
        let deck_length = deck.ok_or("no deck image")?.end;
        let panel_image = directory.join("panel image");
        copy_from(&images, deck_length, &panel_image)?;
        check_partitions(&harness, &panel_image)?;

        let overlay_file = FirmwareFile::open(&overlay_path)?;
        let overlay_inventory = Inventory::read(&overlay_file, Path::new("debugfs"))?;
        let p19_upper = extract_p19_upper(&overlay_path, &directory.join("p19-tree"))?;
        let v103 = FirmwareFile::open(&panel_image)?;
        let v103_inventory = Inventory::read(&v103, Path::new("debugfs"))?;
        check_p19_and_v103(&overlay_inventory, &v103_inventory, &p19_upper, &public_key)?;

        // The workspace starts with the release as it is in the archive: the
        // panel image, then the deck image.
        let start = encrypted(fs::metadata(&panel_image)?.len());
        let length = usize::try_from(encrypted(deck_length))?;
        assert!(
            main_unit_firmware == read_range(&workspace, start, length)?,
            "the main unit gets the deck image as it is in the archive"
        );

        #[cfg(feature = "unicorn")]
        check_main_unit_boot_record(&main_unit_firmware)?;

        verify_dropbear(&v103, directory, &p19_upper, &private_key)?;
        Ok(())
    }

    #[cfg(feature = "unicorn")]
    #[test]
    #[ignore = "requires TMD750_V102_RELEASE"]
    fn main_unit_boot_record() -> Result<()> {
        let release = FirmwareFile::open(input("TMD750_V102_RELEASE")?)?;
        let deck = release.read_part(Part::Deck)?;
        check_main_unit_boot_record(&deck)
    }

    #[cfg(feature = "unicorn")]
    #[test]
    #[ignore = "requires Linux with bwrap, TMD750_V102_RELEASE and TMD750_V103_ZIP"]
    fn firmware_102_runs_with_panel() -> Result<()> {
        let release = FirmwareFile::open(input("TMD750_V102_RELEASE")?)?;
        let archive = input("TMD750_V103_ZIP")?;
        let temporary = tempfile::tempdir()?;
        let directory = temporary.path();
        let root = directory.join("root");
        let _inventory = Inventory::extract(&release, Path::new("debugfs"), &root)?;
        let (_, public_key) = generate_key(directory)?;
        let harness = flash_memory(directory, &root, &public_key)?;
        let [partitions @ .., _reserve] = PARTITIONS;
        let options = MaterializeOptions {
            absent_work: AbsentWorkPolicy::Synthetic,
            ..MaterializeOptions::default()
        };
        let prepared = harness.materialize_partitions(&partitions, options)?;
        let panel = Panel::start(directory, &root, &archive, &prepared)?;
        let held_keys = std::env::var("TMD750_HELD_KEYS")
            .ok()
            .and_then(|text| u16::from_str_radix(&text, 16).ok());
        let gpio_keys: Vec<u8> = std::env::var("TMD750_GPIO_KEYS")
            .ok()
            .map(|text| {
                text.split(',')
                    .filter_map(|part| u8::from_str_radix(part.trim(), 16).ok())
                    .collect()
            })
            .unwrap_or_default();
        let log = Arc::new(Mutex::new(Vec::new()));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let inject = Arc::new(Mutex::new(VecDeque::new()));
        let line = PanelLog {
            panel,
            log: Arc::clone(&log),
            sent: Arc::clone(&sent),
            inject: Arc::clone(&inject),
            gpio_keys,
            held_keys,
            flags: 0,
            startup_held: 0,
            buffer: Vec::new(),
            sent_buffer: Vec::new(),
        };
        let deck = release.read_part(Part::Deck)?;
        let radio = EmulatedRadio::power_on_with_panel_line(&deck, Box::new(line))?;
        let fpm_reads = radio.watch_reads(0xC000_E854, 0xC000_E854)?;
        let steps = std::env::var("TMD750_STEPS")
            .ok()
            .and_then(|text| text.parse::<usize>().ok())
            .unwrap_or(600);
        let mut last_mode = None;
        for step in 0..steps {
            thread::sleep(Duration::from_millis(100));
            if let Err(error) = radio.starts() {
                println!("step {step}: starts error: {error}");
                break;
            }
            let mode = radio.read_memory(0xC221_49C4, 1)?;
            let mode_byte = mode.first().copied();
            if mode_byte != last_mode {
                let state8 = radio.read_memory(0xC221_49C8, 1)?;
                println!("step {step}: mode {mode:02x?}, state8 {state8:02x?}");
                last_mode = mode_byte;
            }
        }
        let mode = radio.read_memory(0xC221_49C4, 1).unwrap_or_default();
        let fpm_reads = fpm_reads.lock().map_err(|_| "fpm lock")?;
        println!(
            "mode: {mode:02x?}, fpm reads: {:?}",
            fpm_reads
                .iter()
                .map(|pc| format!("{pc:#x}"))
                .collect::<Vec<_>>()
        );
        drop(fpm_reads);
        let _storage = radio.power_off();
        print_panel_log(&log, &sent)?;
        Ok(())
    }

    #[cfg(feature = "unicorn")]
    fn print_panel_log(log: &Arc<Mutex<Vec<u32>>>, sent: &Arc<Mutex<Vec<u32>>>) -> Result<()> {
        let log = log.lock().map_err(|_| "log lock")?;
        let sent = sent.lock().map_err(|_| "sent lock")?;
        let interesting = |kind: &u32| {
            (*kind & 0xFFFF_0000) == 0x30E0_0000
                || (*kind & 0xFFFF_0000) == 0x20E2_0000
                || (*kind & 0xFFFF_0000) == 0x0110_0000
                || (*kind & 0xFFFF_0000) == 0x0A30_0000
        };
        println!(
            "panel interesting: {:?}",
            log.iter()
                .filter(|kind| interesting(kind))
                .map(|kind| format!("{kind:08x}"))
                .collect::<Vec<_>>()
        );
        println!(
            "main interesting: {:?}",
            sent.iter()
                .filter(|kind| interesting(kind))
                .map(|kind| format!("{kind:08x}"))
                .collect::<Vec<_>>()
        );
        println!("panel count {}, main count {}", log.len(), sent.len());
        println!(
            "panel kinds: {:?}",
            log.iter()
                .map(|kind| format!("{kind:08x}"))
                .collect::<Vec<_>>()
        );
        println!(
            "main tail: {:?}",
            sent.iter()
                .rev()
                .take(20)
                .map(|kind| format!("{kind:08x}"))
                .collect::<Vec<_>>()
        );
        assert!(
            log.contains(&0x0010_0403),
            "the panel answered the held keys"
        );
        drop(log);
        drop(sent);
        Ok(())
    }
}
