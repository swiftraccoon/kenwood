//! The main program of the operation panel in QEMU's user mode.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use durable_file::Access;
use tmd750_fw::firmware::PARTITIONS;

use crate::error::{EmuError, Result};
use crate::runner::{DrainStatus, RunLimits, resolve_executable, run_command};
use crate::util::shell_quote;

/// What a [`DeviceNode`] is in the radio. In a [`FakeRoot`] each one is an
/// empty file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    /// A character device.
    Character,
    /// A block device.
    Block,
    /// A file.
    File,
}

/// A device that the program opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceNode {
    /// Path in the radio, such as `/dev/ttySTM0`.
    pub path: String,
    /// What it is there.
    pub kind: DeviceKind,
    /// What it is for.
    pub description: &'static str,
}

/// A file in `/sys` that the program reads or writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SysfsFile {
    /// Path in the radio.
    pub path: String,
    /// What is in the file at the start.
    pub contents: String,
    /// What it is for.
    pub description: &'static str,
}

/// What the script of a command does after it has written the call to the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StubBehavior {
    /// It writes these texts and ends.
    RecordOutput {
        /// For the standard output.
        stdout: &'static str,
        /// For the standard error.
        stderr: &'static str,
        /// The exit code.
        exit_code: u8,
    },
    /// It copies the standard input to the standard output.
    PassthroughStdin,
    /// It runs its arguments as a command, as `sudo` does.
    ExecArgs,
}

/// A command that a script stands in for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StubSpec {
    /// Name of the command. The script is in [`FakeRoot::stub_bin`].
    pub name: &'static str,
    /// The name again, or an absolute path at which the script stands as well.
    pub path: &'static str,
    /// What the script does.
    pub behavior: StubBehavior,
}

const fn record(name: &'static str, path: &'static str, stdout: &'static str) -> StubSpec {
    StubSpec {
        name,
        path,
        behavior: StubBehavior::RecordOutput {
            stdout,
            stderr: "",
            exit_code: 0,
        },
    }
}

/// The commands that the program calls.
pub const DEFAULT_STUBS: &[StubSpec] = &[
    StubSpec {
        name: "sudo",
        path: "sudo",
        behavior: StubBehavior::ExecArgs,
    },
    record("wpa_cli", "wpa_cli", ""),
    record("wpa_supplicant", "wpa_supplicant", ""),
    record(
        "bluetoothctl",
        "bluetoothctl",
        "Device 11:22:33:44:55:66 TM-D750\n",
    ),
    record("hciconfig", "hciconfig", "hci0: Type: Primary Bus: UART\n"),
    record("systemctl", "systemctl", ""),
    record("ip", "ip", "1: lo: <LOOPBACK,UP,LOWER_UP>\n"),
    record(
        "curl",
        "curl",
        "HTTP/1.1 200 OK\r\nLast-Modified: Mon, 01 Jan 2024 00:00:00 GMT\r\nContent-Length: 0\r\n\r\n",
    ),
    StubSpec {
        name: "iconv",
        path: "iconv",
        behavior: StubBehavior::PassthroughStdin,
    },
    record("aplay", "aplay", ""),
    record("arecord", "arecord", ""),
    record("modprobe", "modprobe", ""),
    record("sgdisk", "sgdisk", ""),
    record("mkfs.ext4", "mkfs.ext4", ""),
    record("mkfs.vfat", "mkfs.vfat", ""),
    record("mount", "mount", ""),
    record("umount", "umount", ""),
    record("unzip", "unzip", "Archive:  test.zip\n"),
    record("dd", "dd", ""),
    record("reboot", "reboot", ""),
    record("dmesg", "dmesg", ""),
    record("lsblk", "lsblk", "mmcblk0p1 8:1 0 29.7G 0 part /sdHd/1\n"),
    record("date", "date", "2024-01-01 00:00:00\n"),
    record("sdptool", "sdptool", ""),
    record("bluealsa-rfcomm.py", "bluealsa-rfcomm.py", ""),
    record("wl", "/usr/sbin/wl", ""),
    record("bluealsa", "bluealsa", ""),
    record("avahi-daemon", "avahi-daemon", ""),
    record("ircddbgatewayd", "/usr/bin/ircddbgatewayd", ""),
    record("timeserverd", "/usr/bin/timeserverd", ""),
];

/// The devices that the program opens.
#[must_use]
pub fn device_nodes() -> Vec<DeviceNode> {
    let mut nodes = vec![
        DeviceNode {
            path: "/dev/ttySTM0".to_owned(),
            kind: DeviceKind::Character,
            description: "CAT and console UART",
        },
        DeviceNode {
            path: "/dev/ttyGS0".to_owned(),
            kind: DeviceKind::Character,
            description: "USB gadget serial port",
        },
        DeviceNode {
            path: "/dev/ttySTM4".to_owned(),
            kind: DeviceKind::Character,
            description: "MCU and panel link UART",
        },
        DeviceNode {
            path: "/dev/ttySTM5".to_owned(),
            kind: DeviceKind::Character,
            description: "GNSS UART",
        },
        DeviceNode {
            path: "/dev/spidev4.0".to_owned(),
            kind: DeviceKind::Character,
            description: "audio codec SPI",
        },
        DeviceNode {
            path: "/dev/spidev4.1".to_owned(),
            kind: DeviceKind::Character,
            description: "SPI bus 4 chip select 1",
        },
        DeviceNode {
            path: "/dev/i2c-0".to_owned(),
            kind: DeviceKind::Character,
            description: "I2C bus 0",
        },
        DeviceNode {
            path: "/dev/gpiochip".to_owned(),
            kind: DeviceKind::Character,
            description: "GPIO character device",
        },
        DeviceNode {
            path: "/dev/fb0".to_owned(),
            kind: DeviceKind::Character,
            description: "framebuffer",
        },
        DeviceNode {
            path: "/dev/rtc0".to_owned(),
            kind: DeviceKind::Character,
            description: "real-time clock",
        },
        DeviceNode {
            path: "/dev/mem".to_owned(),
            kind: DeviceKind::Character,
            description: "physical memory",
        },
        DeviceNode {
            path: "/dev/kmsg".to_owned(),
            kind: DeviceKind::Character,
            description: "kernel log",
        },
        DeviceNode {
            path: "/dev/mmcblk0".to_owned(),
            kind: DeviceKind::Block,
            description: "microSD card",
        },
        DeviceNode {
            path: "/dev/mmcblk0p1".to_owned(),
            kind: DeviceKind::Block,
            description: "microSD card partition",
        },
        DeviceNode {
            path: "/dev/mmcblk1".to_owned(),
            kind: DeviceKind::Block,
            description: "eMMC device",
        },
    ];
    for partition in PARTITIONS {
        nodes.push(DeviceNode {
            path: partition.device_path(),
            kind: DeviceKind::Block,
            description: "eMMC partition",
        });
    }
    nodes
}

/// The files in `/sys` that the program reads or writes.
#[must_use]
pub fn sysfs_files() -> Vec<SysfsFile> {
    let mut files = vec![
        SysfsFile {
            path: "/sys/bus/nvmem/devices/stm32-romem0/nvmem".to_owned(),
            contents: String::new(),
            description: "STM32 ROMEM nvmem device",
        },
        SysfsFile {
            path: "/sys/bus/iio/devices/iio:device1/name".to_owned(),
            contents: "adc@0\n".to_owned(),
            description: "ADC device name",
        },
        SysfsFile {
            path: "/sys/class/graphics/fb0/bits_per_pixel".to_owned(),
            contents: "32\n".to_owned(),
            description: "framebuffer bits per pixel",
        },
        SysfsFile {
            path: "/sys/class/backlight/panel-backlight/brightness".to_owned(),
            contents: "0\n".to_owned(),
            description: "panel backlight brightness",
        },
        SysfsFile {
            path: "/sys/class/leds/pwm::key_backlight/brightness".to_owned(),
            contents: "0\n".to_owned(),
            description: "key backlight brightness",
        },
        SysfsFile {
            path: "/sys/class/gpio/export".to_owned(),
            contents: String::new(),
            description: "GPIO export control",
        },
        SysfsFile {
            path: "/sys/class/gpio/unexport".to_owned(),
            contents: String::new(),
            description: "GPIO unexport control",
        },
    ];
    for index in 1..=4 {
        files.push(SysfsFile {
            path: format!("/sys/bus/iio/devices/iio:device1/in_voltage{index}_raw"),
            contents: "0\n".to_owned(),
            description: "ADC raw voltage input",
        });
    }
    files
}

/// Encode a guest path for the Windows copy of `/sys`. Escape a literal
/// percent sign first so distinct names stay distinct.
fn windows_sysfs_path(path: &str) -> String {
    path.replace('%', "%25").replace(':', "%3A")
}

/// A directory that stands in for the root directory of the operation panel: an
/// empty file for each device, files for the values in `/sys`, and a script for
/// each command, which writes every call to a log.
///
/// ```no_run
/// use tmd750_emu::FakeRoot;
///
/// let root = FakeRoot::new("work/root");
/// root.create()?;
/// root.write_devices()?;
/// root.write_sysfs()?;
/// root.write_stubs()?;
/// # Ok::<(), tmd750_emu::EmuError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeRoot {
    root: PathBuf,
    log_dir: PathBuf,
    stub_bin: PathBuf,
}

impl FakeRoot {
    /// Name the directory. Nothing is created yet.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let log_dir = root.join("var/log/tmd750-emu");
        let stub_bin = root.join("usr/local/bin");
        Self {
            root,
            log_dir,
            stub_bin,
        }
    }

    /// The directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The directory for the log, `var/log/tmd750-emu` in this one.
    #[must_use]
    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    /// The directory for the scripts, `usr/local/bin` in this one. It has to be the
    /// first one in the `PATH` of the program.
    #[must_use]
    pub fn stub_bin(&self) -> &Path {
        &self.stub_bin
    }

    /// The log of the calls.
    #[must_use]
    pub fn log_path(&self) -> PathBuf {
        self.log_dir.join("commands.log")
    }

    /// Create the directory, with empty directories such as `dev`, `sys` and `tmp`
    /// in it. Missing parents are created too.
    ///
    /// # Errors
    /// Returns [`EmuError::Io`] when something has this name already, even an empty
    /// directory, or when a directory cannot be created.
    pub fn create(&self) -> Result<()> {
        self.create_with(|| Ok(()))
    }

    fn create_with(&self, populate: impl FnOnce() -> Result<()>) -> Result<()> {
        if let Some(parent) = self.root.parent() {
            std::fs::create_dir_all(parent).map_err(|error| EmuError::io(parent, error))?;
        }
        std::fs::create_dir(&self.root).map_err(|error| EmuError::io(&self.root, error))?;
        if let Err(error) = self.create_directories().and_then(|()| populate()) {
            std::fs::remove_dir_all(&self.root)
                .map_err(|cleanup| EmuError::io(&self.root, cleanup))?;
            return Err(error);
        }
        Ok(())
    }

    fn create_directories(&self) -> Result<()> {
        for relative in [
            "dev",
            "sys",
            "etc",
            "tmp",
            "sdHd/1",
            "mnt",
            "proc",
            "run",
            "usr/local/bin",
            "usr/sbin",
            "usr/bin",
            "usr/lib",
            "bin",
            "sbin",
            "lib",
            "lib64",
            "var/log/tmd750-emu",
        ] {
            ensure_relative_dir(&self.root, Path::new(relative))?;
        }
        Ok(())
    }

    /// Create an empty file for each of the [`device_nodes`]. What is there
    /// already stays, such as the image of a partition.
    ///
    /// # Errors
    /// Returns [`EmuError::Io`] when a file cannot be created, and
    /// [`EmuError::InvalidPlan`] when a directory on the way is a symbolic link.
    pub fn write_devices(&self) -> Result<()> {
        for node in device_nodes() {
            let _path = ensure_entry_under(&self.root, &node.path)?;
        }
        Ok(())
    }

    /// Write the [`sysfs_files`]. A file that is there already is replaced; if it
    /// is a link, the file that it leads to stays as it is.
    ///
    /// On Windows the copy for inspection uses `%3A` for a colon and `%25` for
    /// a percent sign. [`SysfsFile::path`] always names the file in the radio.
    ///
    /// # Errors
    /// Returns [`EmuError::Save`] when a file cannot be written, [`EmuError::Io`]
    /// when a directory cannot be created, and [`EmuError::InvalidPlan`] when a
    /// directory on the way is a symbolic link.
    pub fn write_sysfs(&self) -> Result<()> {
        for file in sysfs_files() {
            let path = if cfg!(windows) {
                windows_sysfs_path(&file.path)
            } else {
                file.path
            };
            let _path = replace_file_under(&self.root, &path, &file.contents)?;
        }
        Ok(())
    }

    /// Write the scripts of the [`DEFAULT_STUBS`], for a program that sees the
    /// files of the host. They log to the absolute path of [`Self::log_path`].
    /// Returns the paths of the scripts.
    ///
    /// # Errors
    /// Returns the errors of [`Self::write_stubs_to`], and
    /// [`EmuError::InvalidPlan`] when the path of the log is no UTF-8 text.
    pub fn write_stubs(&self) -> Result<Vec<PathBuf>> {
        let log_path = std::path::absolute(self.log_path())
            .map_err(|error| EmuError::io(self.log_path(), error))?;
        let log_text = path_text(&log_path, "stub log")?;
        self.write_stubs_to(log_text)
    }

    /// Write the scripts of the [`DEFAULT_STUBS`] with `log_path` as the path of
    /// the log. The program must see this path, and its directory must exist when a
    /// script runs. Returns the paths of the scripts.
    ///
    /// Each call adds a record to the log: the name of the command, the number of
    /// arguments, and each argument with its length in bytes and a colon before
    /// it. Tabs separate these parts, and a line end ends the record. An argument
    /// can have tabs and line ends itself, so read it by its length.
    ///
    /// A script that is there already is replaced, as [`Self::write_sysfs`] does
    /// it.
    ///
    /// # Errors
    /// Returns [`EmuError::Save`] when a script cannot be written, [`EmuError::Io`]
    /// when a directory cannot be created or a script not be made executable, and
    /// [`EmuError::InvalidPlan`] when a directory on the way is a symbolic link.
    pub fn write_stubs_to(&self, log_path: &str) -> Result<Vec<PathBuf>> {
        self.write_stub_specs_to(DEFAULT_STUBS, log_path)
    }

    fn write_stub_specs_to(&self, specs: &[StubSpec], log_path: &str) -> Result<Vec<PathBuf>> {
        let mut written = Vec::new();
        for spec in specs {
            let script = stub_script(spec, log_path);
            let in_path = format!("usr/local/bin/{}", spec.name);
            let absolute = spec.path.starts_with('/').then_some(spec.path);
            for path in std::iter::once(in_path.as_str()).chain(absolute) {
                let stub = replace_file_under(&self.root, path, &script)?;
                #[cfg(unix)]
                make_executable(&stub)?;
                written.push(stub);
            }
        }
        Ok(written)
    }
}

/// How `qemu-arm` is started. [Isolation](HeadRunPlan#isolation) tells what it
/// takes to run each one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunnerKind {
    /// `qemu-arm -L SYSROOT`. The program sees the files of the host.
    QemuArm,
    /// `proot -q QEMU -R ROOT`, with the fake root as the root directory. After
    /// [`HeadRunPlan::prepare`], the files of the root filesystem have to be put
    /// there.
    Proot,
    /// `chroot ROOT QEMU`, with the fake root as the root directory. After
    /// [`HeadRunPlan::prepare`], the files of the root filesystem and a `qemu-arm`
    /// have to be put there.
    Chroot,
    /// `bwrap`, the sandbox Bubblewrap of Linux. The program gets a copy of the
    /// root filesystem that it cannot change, with the devices, the files in `/sys`
    /// and the scripts of the fake root in it, and no network. What it writes to
    /// its devices, `/sys`, `/sdHd`, `/tmp` and `/run` goes into the fake root.
    Bwrap,
}

/// The values of a [`HeadRunPlan`].
///
/// [`HeadRunPlan::plan`] makes relative paths of the host absolute. The name of
/// a program without a directory stays, and is looked up in the `PATH` of the
/// host when the command is run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadOptions {
    /// How `qemu-arm` is started.
    pub runner: RunnerKind,
    /// The program `qemu-arm`. For [`RunnerKind::Bwrap`] it has to be a static one
    /// with an absolute path. For [`RunnerKind::Chroot`] it is a path in the fake
    /// root, or a name in the `PATH` there.
    pub qemu: PathBuf,
    /// The program `proot`.
    pub proot: PathBuf,
    /// The program `chroot`.
    pub chroot: PathBuf,
    /// The program `bwrap`.
    pub bwrap: PathBuf,
    /// A directory with the files of the root filesystem.
    /// [`RunnerKind::QemuArm`] takes the libraries from it, and
    /// [`RunnerKind::Bwrap`] copies it into the fake root.
    pub sysroot: PathBuf,
    /// The directory for the [`FakeRoot`].
    pub root: PathBuf,
    /// The program to run. For [`RunnerKind::QemuArm`] this is its path on the
    /// host, such as `rootfs/usr/bin/ex5240-Head_main`, and for the others its path
    /// in the radio, which is the default.
    pub program: String,
    /// The arguments of the program. The default is `-diSTM0`.
    pub args: Vec<String>,
    /// Whether the caller has made sure that the program can do no harm to the
    /// host.
    pub externally_isolated: bool,
}

impl Default for HeadOptions {
    fn default() -> Self {
        Self {
            runner: RunnerKind::QemuArm,
            qemu: PathBuf::from("qemu-arm"),
            proot: PathBuf::from("proot"),
            chroot: PathBuf::from("chroot"),
            bwrap: PathBuf::from("bwrap"),
            sysroot: PathBuf::from("rootfs"),
            root: PathBuf::from("root"),
            program: "/usr/bin/ex5240-Head_main".to_owned(),
            args: vec!["-diSTM0".to_owned()],
            externally_isolated: false,
        }
    }
}

/// A [`RunnerKind`] with its paths, which [`HeadOptions`] explains.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserModeRunner {
    /// [`RunnerKind::QemuArm`].
    QemuArm {
        /// The program `qemu-arm`.
        qemu: PathBuf,
        /// The files of the root filesystem.
        sysroot: PathBuf,
    },
    /// [`RunnerKind::Proot`].
    Proot {
        /// The program `proot`.
        proot: PathBuf,
        /// The program `qemu-arm`.
        qemu: PathBuf,
        /// The fake root.
        root: PathBuf,
    },
    /// [`RunnerKind::Chroot`].
    Chroot {
        /// The program `chroot`.
        chroot: PathBuf,
        /// The program `qemu-arm` in the fake root.
        qemu: PathBuf,
        /// The fake root.
        root: PathBuf,
    },
    /// [`RunnerKind::Bwrap`].
    Bwrap {
        /// The program `bwrap`.
        bwrap: PathBuf,
        /// A static `qemu-arm`. The sandbox has it as `/qemu-arm`.
        qemu: PathBuf,
        /// The files of the root filesystem.
        sysroot: PathBuf,
        /// The fake root.
        root: PathBuf,
        /// A copy of `sysroot` with a place for everything that the fake root adds.
        /// It is the root directory of the sandbox, which cannot write to it.
        prepared_root: PathBuf,
    },
}

/// The command that starts a program of the radio with `qemu-arm`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QemuUserPlan {
    runner: UserModeRunner,
    program: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    working_directory: Option<PathBuf>,
    notes: Vec<String>,
    externally_isolated: bool,
}

impl QemuUserPlan {
    /// Take all parts of the command. [`HeadRunPlan::plan`] makes them from
    /// [`HeadOptions`]. No file is read, and the isolation is not checked.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when a path or the program is empty or has
    /// a control character, when a path is no UTF-8 text, when a program begins
    /// with `-`, when an argument or a value has a NUL, and when the name of a
    /// variable is empty, begins with `-` or has `=` or a NUL.
    pub fn new(
        runner: UserModeRunner,
        program: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        working_directory: Option<PathBuf>,
        notes: Vec<String>,
        externally_isolated: bool,
    ) -> Result<Self> {
        let plan = Self {
            runner,
            program,
            args,
            env,
            working_directory,
            notes,
            externally_isolated,
        };
        plan.validate_syntax()?;
        Ok(plan)
    }

    /// How `qemu-arm` is started.
    #[must_use]
    pub const fn runner(&self) -> &UserModeRunner {
        &self.runner
    }

    /// The program to run.
    #[must_use]
    pub fn program(&self) -> &str {
        &self.program
    }

    /// The arguments of the program.
    #[must_use]
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// The environment variables of the program. It gets no others.
    #[must_use]
    pub const fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    /// The working directory on the host, or `None` for that of the caller.
    #[must_use]
    pub fn working_directory(&self) -> Option<&Path> {
        self.working_directory.as_deref()
    }

    /// Remarks for a reader. They have no effect.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// Whether the caller has made sure that the program can do no harm to the
    /// host.
    #[must_use]
    pub const fn externally_isolated(&self) -> bool {
        self.externally_isolated
    }

    /// Check whether the command can be run here: its isolation, its directories
    /// and, for [`RunnerKind::Bwrap`], its programs.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when the program is not isolated, when a
    /// directory is missing, and when [`RunnerKind::Bwrap`] has a `qemu-arm`
    /// without an absolute path or one that cannot be executed. Returns
    /// [`EmuError::Unsupported`] for [`RunnerKind::Bwrap`] on another system than
    /// Linux or without the program `bwrap`.
    pub fn validate(&self) -> Result<()> {
        self.validate_syntax()?;
        if !matches!(self.runner, UserModeRunner::Bwrap { .. }) && !self.externally_isolated {
            return Err(EmuError::InvalidPlan {
                reason: "execution requires an isolated environment or the Linux bwrap runner"
                    .to_owned(),
            });
        }
        match &self.runner {
            UserModeRunner::QemuArm { .. } => {}
            UserModeRunner::Proot { root, .. } | UserModeRunner::Chroot { root, .. } => {
                validate_directory(root, "fake root")?;
            }
            UserModeRunner::Bwrap {
                bwrap,
                qemu,
                sysroot,
                root,
                prepared_root,
            } => {
                validate_bwrap_available(bwrap)?;
                validate_static_runner_path(qemu)?;
                validate_directory(root, "fake root")?;
                validate_directory(sysroot, "sysroot")?;
                validate_directory(prepared_root, "prepared root")?;
            }
        }
        if let Some(directory) = &self.working_directory {
            validate_directory(directory, "working directory")?;
        }
        Ok(())
    }

    fn validate_syntax(&self) -> Result<()> {
        validate_program_name(&self.program)?;
        for (name, value) in &self.env {
            if name.is_empty() || name.starts_with('-') || name.contains(['=', '\0']) {
                return Err(EmuError::InvalidPlan {
                    reason: "invalid environment variable name".to_owned(),
                });
            }
            if value.contains('\0') {
                return Err(EmuError::InvalidPlan {
                    reason: "environment variable value contains a NUL byte".to_owned(),
                });
            }
        }
        for argument in &self.args {
            if argument.contains('\0') {
                return Err(EmuError::InvalidPlan {
                    reason: "head program argument contains a NUL byte".to_owned(),
                });
            }
        }
        match &self.runner {
            UserModeRunner::QemuArm { qemu, sysroot } => {
                validate_program_path(qemu, "QEMU user-mode binary")?;
                validate_path_text(sysroot, "sysroot")?;
            }
            UserModeRunner::Proot { proot, qemu, root } => {
                validate_program_path(proot, "proot binary")?;
                validate_program_path(qemu, "QEMU user-mode binary")?;
                validate_path_text(root, "fake root")?;
            }
            UserModeRunner::Chroot { chroot, qemu, root } => {
                validate_program_path(chroot, "chroot binary")?;
                validate_program_path(qemu, "QEMU user-mode binary")?;
                validate_path_text(root, "fake root")?;
            }
            UserModeRunner::Bwrap {
                bwrap,
                qemu,
                sysroot,
                root,
                prepared_root,
            } => {
                validate_program_path(bwrap, "bwrap binary")?;
                validate_program_path(qemu, "QEMU user-mode binary")?;
                validate_path_text(sysroot, "sysroot")?;
                validate_path_text(root, "fake root")?;
                validate_path_text(prepared_root, "prepared root")?;
            }
        }
        if let Some(directory) = &self.working_directory {
            validate_path_text(directory, "working directory")?;
        }
        Ok(())
    }

    /// The command: the first program and its arguments. The environment variables
    /// and the working directory are not in it, except for [`RunnerKind::Bwrap`],
    /// which gets the variables as options.
    #[must_use]
    pub fn argv(&self) -> Vec<String> {
        let mut argv = Vec::new();
        match &self.runner {
            UserModeRunner::QemuArm { qemu, sysroot } => {
                argv.push(qemu.to_string_lossy().into_owned());
                argv.push("-L".to_owned());
                argv.push(sysroot.to_string_lossy().into_owned());
            }
            UserModeRunner::Proot { proot, qemu, root } => {
                argv.push(proot.to_string_lossy().into_owned());
                argv.push("-q".to_owned());
                argv.push(qemu.to_string_lossy().into_owned());
                argv.push("-R".to_owned());
                argv.push(root.to_string_lossy().into_owned());
            }
            UserModeRunner::Chroot { chroot, qemu, root } => {
                argv.push(chroot.to_string_lossy().into_owned());
                argv.push(root.to_string_lossy().into_owned());
                argv.push(qemu.to_string_lossy().into_owned());
            }
            UserModeRunner::Bwrap {
                bwrap,
                qemu,
                sysroot: _,
                root,
                prepared_root,
            } => {
                argv.push(bwrap.to_string_lossy().into_owned());
                for flag in [
                    "--die-with-parent",
                    "--new-session",
                    "--unshare-all",
                    "--clearenv",
                ] {
                    argv.push(flag.to_owned());
                }
                push_bind(&mut argv, "--ro-bind", prepared_root, Path::new("/"));
                push_bind(&mut argv, "--ro-bind", qemu, Path::new("/qemu-arm"));
                argv.push("--proc".to_owned());
                argv.push("/proc".to_owned());
                argv.push("--dev".to_owned());
                argv.push("/dev".to_owned());
                for node in device_nodes() {
                    let source = root.join(node.path.trim_start_matches('/'));
                    push_bind(&mut argv, "--bind", &source, Path::new(&node.path));
                }
                push_bind(&mut argv, "--bind", &root.join("sys"), Path::new("/sys"));
                push_bind(&mut argv, "--bind", &root.join("sdHd"), Path::new("/sdHd"));
                push_bind(&mut argv, "--bind", &root.join("tmp"), Path::new("/tmp"));
                push_bind(&mut argv, "--bind", &root.join("run"), Path::new("/run"));
                push_bind(
                    &mut argv,
                    "--bind",
                    &root.join("var/log/tmd750-emu"),
                    Path::new("/var/log/tmd750-emu"),
                );
                for spec in DEFAULT_STUBS {
                    let path_stub = root.join("usr/local/bin").join(spec.name);
                    let path_destination = format!("/usr/local/bin/{}", spec.name);
                    push_bind(
                        &mut argv,
                        "--ro-bind",
                        &path_stub,
                        Path::new(&path_destination),
                    );
                    if spec.path.starts_with('/') {
                        let absolute_stub = root.join(spec.path.trim_start_matches('/'));
                        push_bind(&mut argv, "--ro-bind", &absolute_stub, Path::new(spec.path));
                    }
                }
                argv.push("--chdir".to_owned());
                argv.push("/".to_owned());
                for (key, value) in &self.env {
                    argv.push("--setenv".to_owned());
                    argv.push(key.clone());
                    argv.push(value.clone());
                }
                argv.push("/qemu-arm".to_owned());
                argv.push("-L".to_owned());
                argv.push("/".to_owned());
                argv.push(self.program.clone());
                argv.extend(self.args.iter().cloned());
                return argv;
            }
        }
        argv.push(self.program.clone());
        argv.extend(self.args.iter().cloned());
        argv
    }

    /// The command as a line for a POSIX shell, with the working directory and the
    /// environment variables. If the first program is a name in the `PATH` of the
    /// host, the line has its path.
    #[must_use]
    pub fn render(&self) -> String {
        let mut argv = self.argv();
        if let Some(first) = argv.first_mut()
            && is_bare_name(Path::new(first))
            && let Some(host) = resolve_executable(Path::new(first))
            && let Some(text) = host.to_str()
        {
            text.clone_into(first);
        }
        let command = argv
            .iter()
            .map(|argument| shell_quote(argument))
            .collect::<Vec<_>>()
            .join(" ");
        let mut parts = Vec::new();
        if let Some(directory) = &self.working_directory {
            parts.push(format!(
                "cd {} &&",
                shell_quote(directory.to_string_lossy().as_ref())
            ));
        }
        parts.push("env -i".to_owned());
        for (key, value) in &self.env {
            parts.push(shell_quote(&format!("{key}={value}")));
        }
        parts.push(command);
        parts.join(" ")
    }
}

/// How a run ended, with the fields of [`RunOutput`](crate::runner::RunOutput).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadRunResult {
    /// The command that was run.
    pub argv: Vec<String>,
    /// Exit code.
    pub exit_code: Option<i32>,
    /// Whether the program ended by itself without an error.
    pub success: bool,
    /// The standard output as text.
    pub stdout: String,
    /// The standard error as text.
    pub stderr: String,
    /// The bytes of the standard output.
    pub stdout_bytes: Vec<u8>,
    /// The bytes of the standard error.
    pub stderr_bytes: Vec<u8>,
    /// Whether the program was stopped because its time was over.
    pub timed_out: bool,
    /// Whether the program was stopped because it wrote too much.
    pub truncated: bool,
    /// Whether the output was read to its end.
    pub drain_status: DrainStatus,
}

/// A run of `ex5240-Head_main`, the main program of the operation panel, with a
/// [`FakeRoot`] in `qemu-arm`, the user mode of QEMU.
///
/// The devices are empty files, so nothing answers the program. The run shows
/// what it does without them, and the log shows the commands that it calls.
///
/// [`Self::plan`] makes the command and nothing else, [`Self::prepare`] also
/// creates the fake root, and [`Self::execute`] runs the command.
///
/// ```
/// use tmd750_emu::{HeadOptions, HeadRunPlan};
///
/// let plan = HeadRunPlan::plan(&HeadOptions {
///     program: "rootfs/usr/bin/ex5240-Head_main".into(),
///     ..HeadOptions::default()
/// })?;
/// println!("{}", plan.render());
/// # Ok::<(), tmd750_emu::EmuError>(())
/// ```
///
/// # Isolation
///
/// `qemu-arm` hands the system calls of the program to the host, so the program
/// can do there what the user can. The option `-L` only names the directory
/// with the libraries. [`RunnerKind::Bwrap`] puts the program into a sandbox,
/// on Linux only. With every other [`RunnerKind`], [`Self::execute`] refuses to
/// run until the caller sets [`HeadOptions::externally_isolated`], for example
/// in a virtual machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadRunPlan {
    root: PathBuf,
    stub_bin: PathBuf,
    log_dir: PathBuf,
    devices: Vec<DeviceNode>,
    sysfs: Vec<SysfsFile>,
    stubs: Vec<StubSpec>,
    runner: QemuUserPlan,
}

impl HeadRunPlan {
    /// The directory of the fake root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// [`FakeRoot::stub_bin`].
    #[must_use]
    pub fn stub_bin(&self) -> &Path {
        &self.stub_bin
    }

    /// [`FakeRoot::log_dir`].
    #[must_use]
    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    /// The [`device_nodes`].
    #[must_use]
    pub fn devices(&self) -> &[DeviceNode] {
        &self.devices
    }

    /// The [`sysfs_files`].
    #[must_use]
    pub fn sysfs(&self) -> &[SysfsFile] {
        &self.sysfs
    }

    /// The [`DEFAULT_STUBS`].
    #[must_use]
    pub fn stubs(&self) -> &[StubSpec] {
        &self.stubs
    }

    /// The command.
    #[must_use]
    pub const fn runner(&self) -> &QemuUserPlan {
        &self.runner
    }

    /// Make the command. Nothing is created, and no file is read.
    ///
    /// # Errors
    /// Returns the error of [`QemuUserPlan::new`]. Returns
    /// [`EmuError::InvalidPlan`] as well when [`RunnerKind::QemuArm`] has a fake
    /// root with a colon in its path, which cannot stand in `PATH`, and
    /// [`EmuError::Io`] when a relative path cannot be made absolute.
    pub fn plan(options: &HeadOptions) -> Result<Self> {
        let anchored = anchor_head_options(options)?;
        let fake = FakeRoot::new(anchored.root.clone());
        let guest_log = match anchored.runner {
            RunnerKind::QemuArm => {
                let log_path = fake.log_path();
                path_text(&log_path, "stub log")?.to_owned()
            }
            RunnerKind::Proot | RunnerKind::Chroot | RunnerKind::Bwrap => {
                "/var/log/tmd750-emu/commands.log".to_owned()
            }
        };
        let runner = match anchored.runner {
            RunnerKind::QemuArm => UserModeRunner::QemuArm {
                qemu: anchored.qemu,
                sysroot: anchored.sysroot,
            },
            RunnerKind::Proot => UserModeRunner::Proot {
                proot: anchored.proot,
                qemu: anchored.qemu,
                root: anchored.root.clone(),
            },
            RunnerKind::Chroot => UserModeRunner::Chroot {
                chroot: anchored.chroot,
                qemu: anchored.qemu,
                root: anchored.root.clone(),
            },
            RunnerKind::Bwrap => UserModeRunner::Bwrap {
                bwrap: anchored.bwrap,
                qemu: anchored.qemu,
                sysroot: anchored.sysroot,
                root: anchored.root.clone(),
                prepared_root: anchored.root.join("prepared-root"),
            },
        };
        let mut env = BTreeMap::new();
        let (path_value, log_value) = match anchored.runner {
            RunnerKind::QemuArm => (
                format!(
                    "{}:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
                    path_text(fake.stub_bin(), "stub bin")?
                ),
                guest_log,
            ),
            RunnerKind::Proot | RunnerKind::Chroot | RunnerKind::Bwrap => (
                "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".to_owned(),
                guest_log,
            ),
        };
        let _previous = env.insert("PATH".to_owned(), path_value);
        let _previous = env.insert("TMD750_EMU_LOG".to_owned(), log_value);
        let _previous = env.insert("LD_LIBRARY_PATH".to_owned(), "/etc/dstar/wx/lib".to_owned());
        let working_directory = match anchored.runner {
            RunnerKind::QemuArm | RunnerKind::Proot | RunnerKind::Chroot => {
                Some(anchored.root.clone())
            }
            RunnerKind::Bwrap => None,
        };
        let notes = vec![
            "Host paths are anchored to the process working directory when the plan is built, and guest paths are passed unchanged.".to_owned(),
            "QemuArm, Proot and Chroot require external isolation. Bwrap provides its own sandbox on Linux.".to_owned(),
            "Bwrap binds a disposable prepared copy of the sysroot read-only at /, overlays individual device placeholders and stubs, keeps standard /dev nodes, and unshares the network namespace.".to_owned(),
        ];
        let runner = QemuUserPlan::new(
            runner,
            anchored.program,
            anchored.args,
            env,
            working_directory,
            notes,
            anchored.externally_isolated,
        )?;
        Ok(Self {
            root: anchored.root,
            stub_bin: fake.stub_bin().to_path_buf(),
            log_dir: fake.log_dir().to_path_buf(),
            devices: device_nodes(),
            sysfs: sysfs_files(),
            stubs: DEFAULT_STUBS.to_vec(),
            runner,
        })
    }

    /// Make the command and create the fake root.
    ///
    /// # Errors
    /// Returns the errors of [`Self::plan`] and of [`Self::prepare_filesystem`].
    pub fn prepare(options: &HeadOptions) -> Result<Self> {
        let plan = Self::plan(options)?;
        plan.prepare_filesystem()?;
        Ok(plan)
    }

    /// Create the fake root with its files. For [`RunnerKind::Bwrap`], the root
    /// filesystem is copied into it too. On Windows, [`FakeRoot::write_sysfs`]
    /// escapes the device names for inspection.
    ///
    /// Nobody else should be able to change the parent directory or the root
    /// filesystem meanwhile. After a failure the fake root is removed; if that
    /// fails too, its error is returned.
    ///
    /// # Errors
    /// Returns [`EmuError::Io`] when something has the name of the fake root
    /// already or a file operation fails, and [`EmuError::Save`] when a file cannot
    /// be written. For [`RunnerKind::Bwrap`] it returns the errors of
    /// [`QemuUserPlan::validate`], and [`EmuError::InvalidPlan`] when the fake root
    /// is in the root filesystem, when that has a device or a socket, and when a
    /// link in it leads outside where the sandbox needs a directory.
    pub fn prepare_filesystem(&self) -> Result<()> {
        if let UserModeRunner::Bwrap {
            bwrap,
            qemu,
            sysroot,
            prepared_root,
            root,
        } = self.runner.runner()
        {
            if root != &self.root || *prepared_root != self.root.join("prepared-root") {
                return Err(EmuError::InvalidPlan {
                    reason: "sandbox work paths differ from the planned root".to_owned(),
                });
            }
            validate_bwrap_available(bwrap)?;
            validate_static_runner_path(qemu)?;
            validate_directory(sysroot, "sysroot")?;
        }
        let fake = FakeRoot::new(self.root.clone());
        fake.create_with(|| self.populate(&fake))
    }

    fn populate(&self, fake: &FakeRoot) -> Result<()> {
        fake.write_devices()?;
        fake.write_sysfs()?;
        let guest_log = match self.runner.runner() {
            UserModeRunner::QemuArm { .. } => {
                let log_path = fake.log_path();
                path_text(&log_path, "stub log")?.to_owned()
            }
            UserModeRunner::Proot { .. }
            | UserModeRunner::Chroot { .. }
            | UserModeRunner::Bwrap { .. } => "/var/log/tmd750-emu/commands.log".to_owned(),
        };
        let _scripts = fake.write_stub_specs_to(&self.stubs, &guest_log)?;
        if let UserModeRunner::Bwrap {
            sysroot,
            prepared_root,
            ..
        } = self.runner.runner()
        {
            prepare_bwrap_tree(sysroot, prepared_root, &self.stubs)?;
        }
        Ok(())
    }

    /// Run the command with [`RunLimits::default`] and wait for its end. The fake
    /// root must have been created.
    ///
    /// # Errors
    /// Returns the errors of [`QemuUserPlan::validate`] and of [`run_command`].
    pub fn execute(&self) -> Result<HeadRunResult> {
        self.execute_with_limits(&RunLimits::default())
    }

    /// Run the command with other limits.
    ///
    /// # Errors
    /// Returns the errors of [`Self::execute`].
    pub fn execute_with_limits(&self, limits: &RunLimits) -> Result<HeadRunResult> {
        self.runner.validate()?;
        let mut argv = self.runner.argv();
        let program = argv.first().cloned().ok_or_else(|| EmuError::InvalidPlan {
            reason: "head runner command is empty".to_owned(),
        })?;
        let program_path = Path::new(&program);
        if !program_path.is_absolute()
            && program_path.components().count() == 1
            && let Some(resolved) = resolve_executable(program_path)
            && let Some(first) = argv.first_mut()
        {
            path_text(&resolved, "resolved runner")?.clone_into(first);
        }
        let executable = argv.first().ok_or_else(|| EmuError::InvalidPlan {
            reason: "head runner command is empty".to_owned(),
        })?;
        let output = run_command(
            Path::new(executable),
            argv.get(1..).unwrap_or_default(),
            self.runner.env(),
            self.runner.working_directory(),
            limits,
        )?;
        Ok(HeadRunResult {
            argv,
            exit_code: output.exit_code,
            success: output.success,
            stdout: output.stdout,
            stderr: output.stderr,
            stdout_bytes: output.stdout_bytes,
            stderr_bytes: output.stderr_bytes,
            timed_out: output.timed_out,
            truncated: output.truncated,
            drain_status: output.drain_status,
        })
    }

    /// [`QemuUserPlan::argv`].
    #[must_use]
    pub fn argv(&self) -> Vec<String> {
        self.runner.argv()
    }

    /// [`QemuUserPlan::render`].
    #[must_use]
    pub fn render(&self) -> String {
        self.runner.render()
    }
}

fn anchor_head_options(options: &HeadOptions) -> Result<HeadOptions> {
    validate_program_name(&options.program)?;
    let mut anchored = options.clone();
    anchored.root = anchor_path(&options.root, "fake root")?;
    match options.runner {
        RunnerKind::QemuArm => {
            #[cfg(unix)]
            if path_text(&anchored.root, "fake root")?.contains(':') {
                return Err(EmuError::InvalidPlan {
                    reason: "choose a fake root without ':' so the stub directory occupies one PATH entry".to_owned(),
                });
            }
            anchored.qemu = anchor_command_path(&options.qemu, "QEMU user-mode binary")?;
            anchored.sysroot = anchor_path(&options.sysroot, "sysroot")?;
            let program_path = anchor_path(Path::new(&options.program), "head program")?;
            path_text(&program_path, "head program")?.clone_into(&mut anchored.program);
        }
        RunnerKind::Proot => {
            anchored.proot = anchor_command_path(&options.proot, "proot binary")?;
            anchored.qemu = anchor_command_path(&options.qemu, "QEMU user-mode binary")?;
        }
        RunnerKind::Chroot => {
            anchored.chroot = anchor_command_path(&options.chroot, "chroot binary")?;
            validate_program_path(&options.qemu, "QEMU user-mode binary")?;
        }
        RunnerKind::Bwrap => {
            anchored.bwrap = anchor_command_path(&options.bwrap, "bwrap binary")?;
            anchored.qemu = anchor_command_path(&options.qemu, "QEMU user-mode binary")?;
            anchored.sysroot = anchor_path(&options.sysroot, "sysroot")?;
        }
    }
    validate_head_options(&anchored)?;
    Ok(anchored)
}

fn anchor_path(path: &Path, what: &str) -> Result<PathBuf> {
    validate_path_text(path, what)?;
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::path::absolute(path).map_err(|error| EmuError::io(path, error))
    }
}

fn anchor_command_path(path: &Path, what: &str) -> Result<PathBuf> {
    validate_program_path(path, what)?;
    if path.is_absolute() || is_bare_name(path) {
        Ok(path.to_path_buf())
    } else {
        std::path::absolute(path).map_err(|error| EmuError::io(path, error))
    }
}

fn is_bare_name(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

fn path_text<'a>(path: &'a Path, what: &str) -> Result<&'a str> {
    path.to_str().ok_or_else(|| EmuError::InvalidPlan {
        reason: format!("{what} path {} is not UTF-8", path.display()),
    })
}

fn validate_head_options(options: &HeadOptions) -> Result<()> {
    validate_program_name(&options.program)?;
    for argument in &options.args {
        if argument.contains('\0') {
            return Err(EmuError::InvalidPlan {
                reason: "head program argument contains a NUL byte".to_owned(),
            });
        }
    }
    match options.runner {
        RunnerKind::QemuArm => {
            validate_program_path(&options.qemu, "QEMU user-mode binary")?;
            validate_path_text(&options.sysroot, "sysroot")?;
            validate_path_text(&options.root, "fake root")?;
        }
        RunnerKind::Proot => {
            validate_program_path(&options.proot, "proot binary")?;
            validate_program_path(&options.qemu, "QEMU user-mode binary")?;
            validate_path_text(&options.root, "fake root")?;
        }
        RunnerKind::Chroot => {
            validate_program_path(&options.chroot, "chroot binary")?;
            validate_program_path(&options.qemu, "QEMU user-mode binary")?;
            validate_path_text(&options.root, "fake root")?;
        }
        RunnerKind::Bwrap => {
            validate_program_path(&options.bwrap, "bwrap binary")?;
            validate_program_path(&options.qemu, "QEMU user-mode binary")?;
            validate_path_text(&options.sysroot, "sysroot")?;
            validate_path_text(&options.root, "fake root")?;
        }
    }
    Ok(())
}

fn validate_program_path(path: &Path, what: &str) -> Result<()> {
    let text = path_text(path, what)?;
    if text.is_empty() {
        return Err(EmuError::InvalidPlan {
            reason: format!("{what} path is empty"),
        });
    }
    if text.chars().any(char::is_control) {
        return Err(EmuError::InvalidPlan {
            reason: format!("{what} path contains a control character"),
        });
    }
    if text.starts_with('-') {
        return Err(EmuError::InvalidPlan {
            reason: format!("{what} path starts with '-'"),
        });
    }
    Ok(())
}

fn validate_path_text(path: &Path, what: &str) -> Result<()> {
    let text = path_text(path, what)?;
    if text.is_empty() {
        return Err(EmuError::InvalidPlan {
            reason: format!("{what} path is empty"),
        });
    }
    if text.chars().any(char::is_control) {
        return Err(EmuError::InvalidPlan {
            reason: format!("{what} path contains a control character"),
        });
    }
    Ok(())
}

fn validate_program_name(program: &str) -> Result<()> {
    if program.is_empty() {
        return Err(EmuError::InvalidPlan {
            reason: "head program is empty".to_owned(),
        });
    }
    if program.chars().any(char::is_control) {
        return Err(EmuError::InvalidPlan {
            reason: "head program contains a control character".to_owned(),
        });
    }
    if program.starts_with('-') {
        return Err(EmuError::InvalidPlan {
            reason: "head program starts with '-'".to_owned(),
        });
    }
    Ok(())
}

fn validate_directory(path: &Path, what: &str) -> Result<()> {
    if !path.is_dir() {
        return Err(EmuError::InvalidPlan {
            reason: format!("{what} {} is not a directory", path.display()),
        });
    }
    Ok(())
}

fn validate_static_runner_path(qemu: &Path) -> Result<()> {
    if !qemu.is_absolute() || resolve_executable(qemu).is_none() {
        return Err(EmuError::InvalidPlan {
            reason: "provide an absolute path to a static QEMU executable".to_owned(),
        });
    }
    Ok(())
}

fn validate_bwrap_available(bwrap: &Path) -> Result<()> {
    if !cfg!(target_os = "linux") {
        return Err(EmuError::Unsupported {
            feature: "bwrap sandbox requires Linux",
        });
    }
    if resolve_executable(bwrap).is_none() {
        return Err(EmuError::Unsupported {
            feature: "bwrap sandbox binary is not available",
        });
    }
    Ok(())
}

fn push_bind(argv: &mut Vec<String>, flag: &str, source: &Path, destination: &Path) {
    argv.push(flag.to_owned());
    argv.push(source.to_string_lossy().into_owned());
    argv.push(destination.to_string_lossy().into_owned());
}

fn ensure_relative_dir(root: &Path, relative: &Path) -> Result<()> {
    let mut current = root.to_path_buf();
    for component in relative.components() {
        match component {
            Component::Normal(part) => {
                current.push(part);
                match std::fs::symlink_metadata(&current) {
                    Ok(metadata) => {
                        if metadata.file_type().is_symlink() {
                            return Err(EmuError::InvalidPlan {
                                reason: format!("directory {} is a symlink", current.display()),
                            });
                        }
                        if !metadata.is_dir() {
                            return Err(EmuError::InvalidPlan {
                                reason: format!("path {} is not a directory", current.display()),
                            });
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        std::fs::create_dir(&current)
                            .map_err(|error| EmuError::io(&current, error))?;
                    }
                    Err(error) => return Err(EmuError::io(&current, error)),
                }
            }
            Component::CurDir => {}
            _ => {
                return Err(EmuError::InvalidPlan {
                    reason: format!("path {} is not relative", relative.display()),
                });
            }
        }
    }
    Ok(())
}

/// The host path of a guest path below `root`, with its parent directories
/// created.
fn path_under(root: &Path, guest_path: &str) -> Result<PathBuf> {
    let relative = Path::new(guest_path.trim_start_matches('/'));
    ensure_relative_dir(root, relative.parent().unwrap_or_else(|| Path::new("")))?;
    Ok(root.join(relative))
}

/// Create an empty file at a guest path unless something is there, and return
/// its host path.
fn ensure_entry_under(root: &Path, guest_path: &str) -> Result<PathBuf> {
    let target = path_under(root, guest_path)?;
    match std::fs::File::create_new(&target) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
            Err(EmuError::io(target, error))
        }
        _ => Ok(target),
    }
}

/// Write a file at a guest path in place of the one that is there, and return
/// its host path.
fn replace_file_under(root: &Path, guest_path: &str, contents: &str) -> Result<PathBuf> {
    let target = path_under(root, guest_path)?;
    durable_file::replace(&target, contents, Access::Standard)?;
    Ok(target)
}

fn prepare_bwrap_tree(sysroot: &Path, prepared_root: &Path, stubs: &[StubSpec]) -> Result<()> {
    let source = sysroot
        .canonicalize()
        .map_err(|error| EmuError::io(sysroot, error))?;
    let parent = prepared_root
        .parent()
        .ok_or_else(|| EmuError::InvalidPlan {
            reason: "sandbox tree requires a parent directory".to_owned(),
        })?;
    let destination = parent
        .canonicalize()
        .map_err(|error| EmuError::io(parent, error))?;
    if destination.starts_with(&source) {
        return Err(EmuError::InvalidPlan {
            reason: "place the sandbox work directory outside the sysroot".to_owned(),
        });
    }
    std::fs::create_dir(prepared_root).map_err(|error| EmuError::io(prepared_root, error))?;
    for guest_dir in [
        "/dev",
        "/proc",
        "/sys",
        "/sdHd",
        "/tmp",
        "/run",
        "/var/log/tmd750-emu",
        "/usr/local/bin",
    ] {
        ensure_relative_dir(prepared_root, Path::new(guest_dir.trim_start_matches('/')))?;
    }
    ensure_prepared_file(prepared_root, "/qemu-arm")?;
    for spec in stubs {
        let path_stub = format!("/usr/local/bin/{}", spec.name);
        ensure_prepared_file(prepared_root, &path_stub)?;
        if spec.path.starts_with('/') {
            ensure_prepared_file(prepared_root, spec.path)?;
        }
    }
    mirror_tree(&source, prepared_root, &source)?;
    Ok(())
}

fn ensure_prepared_file(prepared_root: &Path, guest_path: &str) -> Result<()> {
    let target = ensure_entry_under(prepared_root, guest_path)?;
    let metadata =
        std::fs::symlink_metadata(&target).map_err(|error| EmuError::io(&target, error))?;
    if metadata.is_file() {
        return Ok(());
    }
    Err(EmuError::InvalidPlan {
        reason: format!(
            "prepared root path {} is not a regular file",
            target.display()
        ),
    })
}

fn mirror_tree(source: &Path, destination: &Path, sysroot_root: &Path) -> Result<()> {
    let entries = std::fs::read_dir(source).map_err(|error| EmuError::io(source, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| EmuError::io(source, error))?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        mirror_entry(&source_path, &destination_path, sysroot_root)?;
    }
    Ok(())
}

fn mirror_entry(source: &Path, destination: &Path, sysroot_root: &Path) -> Result<()> {
    let metadata =
        std::fs::symlink_metadata(source).map_err(|error| EmuError::io(source, error))?;
    let file_type = metadata.file_type();
    if file_type.is_dir() {
        match std::fs::symlink_metadata(destination) {
            Ok(existing) if existing.is_dir() => {}
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(destination)
                    .map_err(|error| EmuError::io(destination, error))?;
            }
            Err(error) => return Err(EmuError::io(destination, error)),
        }
        return mirror_tree(source, destination, sysroot_root);
    }
    if file_type.is_symlink() {
        return mirror_symlink(source, destination, sysroot_root);
    }
    match std::fs::symlink_metadata(destination) {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(EmuError::io(destination, error)),
    }
    if !file_type.is_file() {
        return Err(EmuError::InvalidPlan {
            reason: format!("unsupported sysroot file type at {}", source.display()),
        });
    }
    let _copied =
        std::fs::copy(source, destination).map_err(|error| EmuError::io(destination, error))?;
    Ok(())
}

fn mirror_symlink(source: &Path, destination: &Path, sysroot_root: &Path) -> Result<()> {
    if let Ok(existing) = std::fs::symlink_metadata(destination) {
        if existing.is_dir()
            && let Some(target) = resolve_dir_in_root(source, sysroot_root)?
        {
            return mirror_tree(&target, destination, sysroot_root);
        }
        return Ok(());
    }
    #[cfg(unix)]
    {
        let target = std::fs::read_link(source).map_err(|error| EmuError::io(source, error))?;
        std::os::unix::fs::symlink(&target, destination)
            .map_err(|error| EmuError::io(destination, error))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _copied =
            std::fs::copy(source, destination).map_err(|error| EmuError::io(destination, error))?;
        Ok(())
    }
}

fn resolve_dir_in_root(source: &Path, sysroot_root: &Path) -> Result<Option<PathBuf>> {
    let mut current = source.to_path_buf();
    for _ in 0..16 {
        let metadata = match std::fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(EmuError::io(&current, error)),
        };
        if metadata.file_type().is_symlink() {
            let target =
                std::fs::read_link(&current).map_err(|error| EmuError::io(&current, error))?;
            current = if target.is_absolute() {
                sysroot_root.join(target.strip_prefix("/").unwrap_or(&target))
            } else {
                current.parent().unwrap_or(sysroot_root).join(target)
            };
        } else if metadata.is_dir() {
            let resolved = current
                .canonicalize()
                .map_err(|error| EmuError::io(&current, error))?;
            if !resolved.starts_with(sysroot_root) || source.starts_with(&resolved) {
                return Err(EmuError::InvalidPlan {
                    reason: format!(
                        "directory link at {} escapes the sysroot or points to an ancestor",
                        source.display()
                    ),
                });
            }
            return Ok(Some(resolved));
        } else {
            return Ok(None);
        }
    }
    Ok(None)
}

fn stub_script(spec: &StubSpec, log_path: &str) -> String {
    let log = shell_quote(log_path);
    let mut script = String::new();
    script.push_str("#!/bin/sh\n");
    script.push_str("# Generated by tmd750-emu.\n");
    script.push_str("export LC_ALL=C\n");
    let _ = writeln!(
        script,
        "{{ printf '%s\\t%s' {} \"$#\"; for arg in \"$@\"; do printf '\\t%s:%s' \"${{#arg}}\" \"$arg\"; done; printf '\\n'; }} >> {log}",
        shell_quote(spec.name)
    );
    match spec.behavior {
        StubBehavior::ExecArgs => script.push_str("exec \"$@\"\n"),
        StubBehavior::PassthroughStdin => {
            script.push_str("cat\n");
            script.push_str("exit 0\n");
        }
        StubBehavior::RecordOutput {
            stdout,
            stderr,
            exit_code,
        } => {
            if !stdout.is_empty() {
                let _ = writeln!(script, "printf '%s' {}", shell_quote(stdout));
            }
            if !stderr.is_empty() {
                let _ = writeln!(script, "printf '%s' {} >&2", shell_quote(stderr));
            }
            let _ = writeln!(script, "exit {exit_code}");
        }
    }
    script
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(path)
        .map_err(|error| EmuError::io(path, error))?
        .permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions).map_err(|error| EmuError::io(path, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn has_bind(argv: &[String], flag: &str, source: &str, destination: &str) -> bool {
        argv.windows(3).any(|args| {
            matches!(args, [option, host, guest]
                if option == flag && Path::new(host) == Path::new(source) && guest == destination)
        })
    }

    #[test]
    fn windows_sysfs_names_keep_literal_escapes_distinct() {
        assert_eq!(
            windows_sysfs_path("/sys/bus/iio/devices/iio:device1/name"),
            "/sys/bus/iio/devices/iio%3Adevice1/name"
        );
        assert_eq!(
            windows_sysfs_path("/sys/class/leds/pwm::key_backlight/brightness"),
            "/sys/class/leds/pwm%3A%3Akey_backlight/brightness"
        );
        assert_eq!(windows_sysfs_path("/sys/a%3Ab"), "/sys/a%253Ab");
    }

    #[test]
    fn failed_population_preserves_previous_roots_and_allows_retry() -> TestResult {
        let parent = tempfile::tempdir()?;
        let root = FakeRoot::new(parent.path().join("trial"));
        let result = root.create_with(|| {
            root.write_devices()?;
            Err(EmuError::InvalidPlan {
                reason: "incomplete trial".to_owned(),
            })
        });
        assert!(
            matches!(result, Err(EmuError::InvalidPlan { .. })),
            "propagate preparation error"
        );
        assert!(!root.root().try_exists()?, "partial root removed");
        root.create()?;
        let marker = root.root().join("keep");
        std::fs::write(&marker, b"previous run")?;
        assert!(
            matches!(root.create(), Err(EmuError::Io { .. })),
            "refuse an existing root"
        );
        assert_eq!(
            std::fs::read(marker)?,
            b"previous run",
            "existing root preserved"
        );
        Ok(())
    }

    #[test]
    fn sandbox_tree_cannot_be_inside_its_source() -> TestResult {
        let source = tempfile::tempdir()?;
        let destination = source.path().join("tree");
        let result = prepare_bwrap_tree(source.path(), &destination, DEFAULT_STUBS);
        assert!(
            matches!(result, Err(EmuError::InvalidPlan { .. })),
            "nested tree rejected: {result:?}"
        );
        assert!(!destination.try_exists()?, "recursive copy never started");
        Ok(())
    }

    #[test]
    fn head_plan_requires_isolation_for_qemu_arm() -> TestResult {
        let temp = tempfile::tempdir()?;
        let mut options = HeadOptions {
            runner: RunnerKind::QemuArm,
            root: temp.path().join("root"),
            sysroot: temp.path().join("rootfs"),
            qemu: PathBuf::from("/bin/echo"),
            program: "hello".to_owned(),
            args: vec!["world".to_owned()],
            ..HeadOptions::default()
        };
        let plan = HeadRunPlan::prepare(&options)?;
        assert!(plan.execute().is_err(), "unisolated execution refused");
        assert!(
            HeadRunPlan::prepare(&options).is_err(),
            "refuse to reuse an existing root"
        );
        options.root = temp.path().join("isolated");
        options.externally_isolated = true;
        let plan = HeadRunPlan::prepare(&options)?;
        assert!(
            plan.runner().env().contains_key("PATH"),
            "stub path is configured"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn head_plan_executes_runner() -> TestResult {
        let temp = tempfile::tempdir()?;
        let options = HeadOptions {
            runner: RunnerKind::QemuArm,
            qemu: PathBuf::from("/bin/echo"),
            sysroot: temp.path().join("rootfs"),
            root: temp.path().join("root"),
            program: "hello".to_owned(),
            args: vec!["world".to_owned()],
            externally_isolated: true,
            ..HeadOptions::default()
        };
        let plan = HeadRunPlan::prepare(&options)?;
        let result = plan.execute()?;
        assert!(result.success, "echo succeeds: {result:?}");
        assert!(
            result.stdout.contains("hello world"),
            "echo output: {}",
            result.stdout
        );
        Ok(())
    }

    fn bwrap_plan() -> Result<QemuUserPlan> {
        QemuUserPlan::new(
            UserModeRunner::Bwrap {
                bwrap: PathBuf::from("bwrap"),
                qemu: PathBuf::from("/usr/bin/qemu-arm"),
                sysroot: PathBuf::from("/sysroot"),
                root: PathBuf::from("/root"),
                prepared_root: PathBuf::from("/root/prepared-root"),
            },
            "/usr/bin/ex5240-Head_main".to_owned(),
            vec!["-diSTM0".to_owned()],
            BTreeMap::new(),
            None,
            Vec::new(),
            false,
        )
    }

    #[test]
    fn bwrap_argv_contains_sandbox_flags() -> TestResult {
        let plan = bwrap_plan()?;
        let argv = plan.argv();
        for flag in [
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
        ] {
            assert!(
                argv.contains(&flag.to_owned()),
                "bwrap argv contains {flag}"
            );
        }
        assert!(
            has_bind(&argv, "--ro-bind", "/root/prepared-root", "/"),
            "prepared tree is bound read-only at /"
        );
        assert!(
            has_bind(&argv, "--ro-bind", "/usr/bin/qemu-arm", "/qemu-arm"),
            "static qemu is bound"
        );
        assert!(
            argv.windows(2).any(|args| args == ["--proc", "/proc"]),
            "proc is mounted"
        );
        assert!(
            has_bind(&argv, "--bind", "/root/run", "/run"),
            "writable guest run directory"
        );
        assert!(
            argv.windows(2).any(|args| args == ["--dev", "/dev"]),
            "standard dev is created"
        );
        let _runner = argv
            .iter()
            .find(|arg| *arg == "/qemu-arm")
            .ok_or("unbound runner")?;
        assert!(
            !argv.iter().any(|arg| arg.starts_with("/host")),
            "host root must stay private"
        );
        assert!(
            argv.contains(&"/usr/bin/ex5240-Head_main".to_owned()),
            "program has a guest path"
        );
        assert!(argv.contains(&"-L".to_owned()), "qemu -L is present");
        Ok(())
    }

    #[test]
    fn bwrap_argv_overlays_individual_radio_and_stub_paths() -> TestResult {
        let plan = bwrap_plan()?;
        let argv = plan.argv();
        let _runner = argv
            .iter()
            .find(|arg| *arg == "/qemu-arm")
            .ok_or("unbound runner")?;
        assert!(
            has_bind(&argv, "--bind", "/root/dev/ttySTM0", "/dev/ttySTM0"),
            "radio device is overlaid individually"
        );
        assert!(
            !has_bind(&argv, "--bind", "/root/dev", "/dev"),
            "whole dev directory is not bound"
        );
        assert!(
            has_bind(
                &argv,
                "--ro-bind",
                "/root/usr/bin/ircddbgatewayd",
                "/usr/bin/ircddbgatewayd"
            ),
            "absolute ircddbgatewayd stub is bound"
        );
        assert!(
            has_bind(
                &argv,
                "--ro-bind",
                "/root/usr/bin/timeserverd",
                "/usr/bin/timeserverd"
            ),
            "absolute timeserverd stub is bound"
        );
        assert!(
            has_bind(&argv, "--ro-bind", "/root/usr/sbin/wl", "/usr/sbin/wl"),
            "absolute wl stub is bound"
        );
        assert!(
            has_bind(
                &argv,
                "--ro-bind",
                "/root/usr/local/bin/wpa_cli",
                "/usr/local/bin/wpa_cli"
            ),
            "PATH stub is bound"
        );
        assert!(
            !has_bind(&argv, "--bind", "/root/usr/sbin", "/usr/sbin"),
            "whole usr/sbin is not masked"
        );
        assert!(
            !has_bind(&argv, "--bind", "/root/usr/bin", "/usr/bin"),
            "whole usr/bin is not masked"
        );
        assert!(
            !has_bind(&argv, "--bind", "/root/usr/local/bin", "/usr/local/bin"),
            "whole usr/local/bin is not masked"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn fake_root_replaces_symlink_without_touching_target() -> TestResult {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("root");
        let fake = FakeRoot::new(&root);
        fake.create()?;
        let outside = temp.path().join("outside");
        std::fs::write(&outside, b"outside")?;
        let target = root.join("sys/class/graphics/fb0/bits_per_pixel");
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        symlink(&outside, &target)?;
        fake.write_sysfs()?;
        assert_eq!(
            std::fs::read(&outside)?,
            b"outside",
            "symlink target is unchanged"
        );
        assert_eq!(
            std::fs::read_to_string(&target)?,
            "32\n",
            "sysfs file is replaced"
        );
        let metadata = std::fs::symlink_metadata(&target)?;
        assert!(
            !metadata.file_type().is_symlink(),
            "target is a regular file"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn fake_root_rejects_symlink_directory() -> TestResult {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("root");
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(&outside)?;
        std::fs::create_dir_all(&root)?;
        symlink(&outside, root.join("dev"))?;
        let fake = FakeRoot::new(&root);
        assert!(
            fake.write_devices().is_err(),
            "symlink directory is rejected"
        );
        assert!(
            std::fs::read_dir(&outside)?.next().is_none(),
            "outside directory is untouched"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn head_plan_times_out() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir()?;
        let qemu = temp.path().join("slow-qemu.sh");
        std::fs::write(&qemu, "#!/bin/sh\n/bin/sleep 5\n")?;
        let mut permissions = std::fs::metadata(&qemu)?.permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&qemu, permissions)?;
        let options = HeadOptions {
            runner: RunnerKind::QemuArm,
            qemu,
            sysroot: temp.path().join("rootfs"),
            root: temp.path().join("root"),
            program: "hello".to_owned(),
            args: Vec::new(),
            externally_isolated: true,
            ..HeadOptions::default()
        };
        let plan = HeadRunPlan::prepare(&options)?;
        let result =
            plan.execute_with_limits(&RunLimits::new(std::time::Duration::from_millis(100), 1024))?;
        assert!(result.timed_out, "slow runner times out");
        assert!(!result.success, "timeout is a failure");
        Ok(())
    }

    #[test]
    fn head_plan_is_pure_until_prepared() -> TestResult {
        let temp = tempfile::tempdir()?;
        let options = HeadOptions {
            runner: RunnerKind::QemuArm,
            qemu: PathBuf::from("/bin/echo"),
            sysroot: temp.path().join("rootfs"),
            root: temp.path().join("root"),
            program: "hello".to_owned(),
            args: Vec::new(),
            externally_isolated: true,
            ..HeadOptions::default()
        };
        let plan = HeadRunPlan::plan(&options)?;
        assert!(
            !plan.root().exists(),
            "planning does not create the fake root"
        );
        assert!(
            plan.sysfs()
                .iter()
                .any(|file| file.path == "/sys/bus/iio/devices/iio:device1/name"),
            "the plan keeps the Linux device name"
        );
        plan.prepare_filesystem()?;
        assert!(plan.root().is_dir(), "preparation creates the fake root");
        assert!(
            HeadRunPlan::prepare(&options).is_err(),
            "fresh-root check remains after explicit preparation"
        );
        Ok(())
    }

    #[test]
    fn head_plan_anchors_relative_host_paths() -> TestResult {
        let cwd = std::env::current_dir()?;
        let options = HeadOptions {
            runner: RunnerKind::QemuArm,
            qemu: PathBuf::from("tools").join("qemu-arm"),
            sysroot: PathBuf::from("rootfs"),
            root: PathBuf::from("root"),
            program: PathBuf::from("bin")
                .join("head")
                .to_str()
                .ok_or("program path is not UTF-8")?
                .to_owned(),
            args: Vec::new(),
            externally_isolated: true,
            ..HeadOptions::default()
        };
        let plan = HeadRunPlan::plan(&options)?;
        assert_eq!(
            plan.root(),
            cwd.join("root").as_path(),
            "fake root is anchored"
        );
        assert_eq!(
            plan.runner().working_directory(),
            Some(plan.root()),
            "working directory is anchored"
        );
        let expected_program = cwd.join("bin").join("head");
        assert_eq!(
            plan.runner().program(),
            expected_program
                .to_str()
                .ok_or("program path is not UTF-8")?,
            "host program is anchored"
        );
        let expected_qemu = cwd.join("tools").join("qemu-arm");
        let argv = plan.argv();
        assert_eq!(
            argv.first().map(String::as_str),
            Some(expected_qemu.to_str().ok_or("qemu path is not UTF-8")?),
            "qemu is anchored"
        );
        let expected_sysroot = cwd.join("rootfs");
        assert!(
            argv.contains(
                &expected_sysroot
                    .to_str()
                    .ok_or("sysroot path is not UTF-8")?
                    .to_owned()
            ),
            "sysroot is anchored"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn head_plan_executes_with_relative_work_directory() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let cwd = std::env::current_dir()?;
        let temp = tempfile::Builder::new()
            .prefix(".tmd750-emu-relative-")
            .tempdir_in(&cwd)?;
        let relative = temp
            .path()
            .file_name()
            .ok_or("temp path has no file name")?;
        let qemu = temp.path().join("fake-qemu.sh");
        std::fs::write(
            &qemu,
            "#!/bin/sh\nprintf 'pwd=%s\\n' \"$(pwd)\"\nprintf 'arg=%s\\n' \"$@\"\n",
        )?;
        let mut permissions = std::fs::metadata(&qemu)?.permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&qemu, permissions)?;
        let options = HeadOptions {
            runner: RunnerKind::QemuArm,
            qemu,
            sysroot: PathBuf::from(relative).join("rootfs"),
            root: PathBuf::from(relative).join("root"),
            program: "head".to_owned(),
            args: vec!["-diSTM0".to_owned()],
            externally_isolated: true,
            ..HeadOptions::default()
        };
        let plan = HeadRunPlan::prepare(&options)?;
        assert_eq!(
            plan.root(),
            cwd.join(relative).join("root").as_path(),
            "root is anchored"
        );
        let result = plan.execute()?;
        assert!(result.success, "runner succeeds: {result:?}");
        assert!(
            result
                .stdout
                .contains(&format!("pwd={}", plan.root().display())),
            "child observes anchored working directory: {}",
            result.stdout
        );
        assert!(
            result
                .stdout
                .contains(&format!("arg={}", cwd.join("head").display())),
            "child observes anchored program: {}",
            result.stdout
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn stub_log_records_argument_boundaries() -> TestResult {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("root");
        let fake = FakeRoot::new(&root);
        fake.create()?;
        let log = temp.path().join("commands.log");
        let log_text = log.to_str().ok_or("log path is not UTF-8")?;
        let _scripts = fake.write_stubs_to(log_text)?;
        let stub = root.join("usr/local/bin/wpa_cli");
        let first = run_command(
            &stub,
            &["a b".to_owned(), "c".to_owned()],
            &BTreeMap::new(),
            None,
            &RunLimits::default(),
        )?;
        assert!(first.success, "first stub run succeeds: {first:?}");
        let second = run_command(
            &stub,
            &["a".to_owned(), "b c".to_owned()],
            &BTreeMap::new(),
            None,
            &RunLimits::default(),
        )?;
        assert!(second.success, "second stub run succeeds: {second:?}");
        let contents = std::fs::read_to_string(&log)?;
        let lines: Vec<&str> = contents.lines().collect();
        assert_eq!(lines.len(), 2, "one record per invocation");
        assert_ne!(lines.first(), lines.get(1), "argument boundaries differ");
        assert!(
            lines
                .first()
                .is_some_and(|line| line.contains("\t2\t3:a b\t1:c")),
            "first record encodes argument lengths: {contents}"
        );
        assert!(
            lines
                .get(1)
                .is_some_and(|line| line.contains("\t2\t1:a\t3:b c")),
            "second record encodes argument lengths: {contents}"
        );
        Ok(())
    }

    #[test]
    fn prepared_bwrap_tree_contains_mount_targets_and_sysroot() -> TestResult {
        let temp = tempfile::tempdir()?;
        let sysroot = temp.path().join("rootfs");
        std::fs::create_dir_all(sysroot.join("usr/bin"))?;
        std::fs::create_dir_all(sysroot.join("etc"))?;
        std::fs::write(sysroot.join("usr/bin/ex5240-Head_main"), b"head")?;
        std::fs::write(sysroot.join("etc/fixture"), b"fixture")?;
        let prepared = temp.path().join("prepared");
        prepare_bwrap_tree(&sysroot, &prepared, DEFAULT_STUBS)?;
        assert!(
            prepared.join("usr/bin/ex5240-Head_main").is_file(),
            "sysroot file is mirrored"
        );
        assert_eq!(
            std::fs::read(prepared.join("etc/fixture"))?,
            b"fixture",
            "sysroot content is preserved"
        );
        assert_eq!(
            std::fs::read(sysroot.join("etc/fixture"))?,
            b"fixture",
            "source sysroot is unchanged"
        );
        for dir in [
            "dev",
            "proc",
            "sys",
            "sdHd",
            "tmp",
            "var/log/tmd750-emu",
            "usr/local/bin",
            "usr/bin",
            "usr/sbin",
        ] {
            assert!(
                prepared.join(dir).is_dir(),
                "mount target directory {dir} exists"
            );
        }
        assert!(
            prepared.join("qemu-arm").is_file(),
            "qemu mount target file exists"
        );
        for spec in DEFAULT_STUBS {
            assert!(
                prepared.join("usr/local/bin").join(spec.name).is_file(),
                "PATH stub target {} exists",
                spec.name
            );
            if spec.path.starts_with('/') {
                assert!(
                    prepared.join(spec.path.trim_start_matches('/')).is_file(),
                    "absolute stub target {} exists",
                    spec.path
                );
            }
        }
        assert!(
            !sysroot.join("qemu-arm").exists(),
            "source sysroot gains no mount targets"
        );
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn copy_ldd_libraries(sysroot: &Path, ldd_stdout: &[u8]) -> TestResult {
        let ldd_text = String::from_utf8_lossy(ldd_stdout);
        for line in ldd_text.lines() {
            for token in line.split_whitespace() {
                if token.starts_with('/') && Path::new(token).is_file() {
                    let destination = sysroot.join(token.trim_start_matches('/'));
                    if let Some(parent) = destination.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    if !destination.exists() {
                        let _copied = std::fs::copy(token, &destination)?;
                    }
                }
            }
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn write_bwrap_fixture_script(path: &Path) -> TestResult {
        use std::fmt::Write as _;
        use std::os::unix::fs::PermissionsExt;
        let mut script = String::from("#!/bin/sh\nset -eu\n");
        script.push_str("printf 'pwd=%s\\n' \"$(pwd)\"\n");
        script.push_str("printf 'arg=%s\\n' \"$@\"\n");
        script.push_str("test -c /dev/null\n");
        script.push_str("test -c /dev/zero\n");
        script.push_str("test -c /dev/random\n");
        script.push_str("test -e /dev/ttySTM0\n");
        script.push_str("test -d /var/log/tmd750-emu\n");
        script.push_str("test -w /var/log/tmd750-emu\n");
        script.push_str("test -x /usr/bin/ex5240-Head_main\n");
        script.push_str("test -r /etc/fixture\n");
        script.push_str("if printf x >> /etc/fixture 2>/dev/null; then exit 1; fi\n");
        script.push_str("printf ok > /tmp/scratch\n");
        script.push_str("printf ok > /run/scratch\n");
        script.push_str("printf ok > /sdHd/scratch\n");
        for spec in DEFAULT_STUBS {
            writeln!(script, "command -v {} >/dev/null", shell_quote(spec.name))?;
            if spec.path.starts_with('/') {
                writeln!(script, "test -x {}", shell_quote(spec.path))?;
            }
        }
        script.push_str("wpa_cli boundary\n");
        std::fs::write(path, script)?;
        let mut permissions = std::fs::metadata(path)?.permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions)?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn bwrap_fixture_checks_guest_environment() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let Some(bwrap) = resolve_executable(Path::new("bwrap")) else {
            return Ok(());
        };
        let Ok(ldd) = std::process::Command::new("ldd").arg("/bin/sh").output() else {
            return Ok(());
        };
        if !ldd.status.success() {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let sysroot = temp.path().join("rootfs");
        std::fs::create_dir_all(sysroot.join("bin"))?;
        std::fs::create_dir_all(sysroot.join("etc"))?;
        std::fs::create_dir_all(sysroot.join("usr/bin"))?;
        let _copied = std::fs::copy("/bin/sh", sysroot.join("bin/sh"))?;
        copy_ldd_libraries(&sysroot, &ldd.stdout)?;
        if Path::new("/etc/ld.so.cache").is_file() {
            let _copied = std::fs::copy("/etc/ld.so.cache", sysroot.join("etc/ld.so.cache"))?;
        }
        let head = sysroot.join("usr/bin/ex5240-Head_main");
        std::fs::write(&head, b"#!/bin/sh\nexit 0\n")?;
        let mut permissions = std::fs::metadata(&head)?.permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&head, permissions)?;
        std::fs::write(sysroot.join("etc/fixture"), b"fixture")?;
        let qemu = temp.path().join("qemu.sh");
        write_bwrap_fixture_script(&qemu)?;
        let options = HeadOptions {
            runner: RunnerKind::Bwrap,
            bwrap,
            qemu,
            sysroot,
            root: temp.path().join("root"),
            program: "/usr/bin/ex5240-Head_main".to_owned(),
            args: vec!["-diSTM0".to_owned()],
            ..HeadOptions::default()
        };
        let plan = HeadRunPlan::prepare(&options)?;
        let result =
            plan.execute_with_limits(&RunLimits::new(std::time::Duration::from_secs(10), 65_536))?;
        assert!(result.success, "bwrap fixture succeeds: {result:?}");
        assert!(
            result.stdout.contains("pwd=/\n"),
            "guest working directory is /: {}",
            result.stdout
        );
        assert!(
            result.stdout.contains("arg=/usr/bin/ex5240-Head_main\n"),
            "guest program is passed: {}",
            result.stdout
        );
        let log = std::fs::read_to_string(plan.log_dir().join("commands.log"))?;
        assert!(
            log.contains("wpa_cli\t1\t8:boundary"),
            "stub log records argument boundary: {log}"
        );
        assert!(
            plan.root().join("tmp/scratch").is_file(),
            "tmp scratch is writable"
        );
        assert!(
            plan.root().join("run/scratch").is_file(),
            "run scratch is writable"
        );
        assert!(
            plan.root().join("sdHd/scratch").is_file(),
            "sdHd scratch is writable"
        );
        Ok(())
    }

    #[test]
    fn plan_renders_every_runner() -> TestResult {
        let temp = tempfile::tempdir()?;
        for (runner, needle) in [
            (RunnerKind::QemuArm, "qemu-arm -L"),
            (RunnerKind::Proot, "proot -q qemu-arm -R"),
            (RunnerKind::Chroot, "chroot"),
            (RunnerKind::Bwrap, "bwrap"),
        ] {
            let options = HeadOptions {
                runner,
                root: temp.path().join(format!("{runner:?}")),
                sysroot: temp.path().join("rootfs"),
                ..HeadOptions::default()
            };
            let plan = HeadRunPlan::plan(&options)?;
            assert!(
                plan.render().contains(needle),
                "runner {runner:?} renders {needle}"
            );
            assert!(
                plan.runner()
                    .env()
                    .get("PATH")
                    .is_some_and(|path| path.contains("usr/local/bin")),
                "runner {runner:?} configures the stub bin on PATH"
            );
            assert!(
                plan.runner().env().contains_key("TMD750_EMU_LOG"),
                "runner {runner:?} configures the stub log"
            );
            assert_eq!(
                plan.devices().len(),
                device_nodes().len(),
                "runner {runner:?} records device nodes"
            );
            assert_eq!(
                plan.sysfs().len(),
                sysfs_files().len(),
                "runner {runner:?} records sysfs files"
            );
            assert_eq!(
                plan.stubs().len(),
                DEFAULT_STUBS.len(),
                "runner {runner:?} records command stubs"
            );
        }
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn host_runner_and_guest_search_paths_are_separate() -> TestResult {
        let dir = tempfile::tempdir()?;
        let options = HeadOptions {
            qemu: PathBuf::from("echo"),
            root: dir.path().join("a:b"),
            ..HeadOptions::default()
        };
        assert!(
            matches!(
                HeadRunPlan::plan(&options),
                Err(EmuError::InvalidPlan { .. })
            ),
            "colon in the stub path would split the PATH entry"
        );
        let options = HeadOptions {
            root: dir.path().join("fake"),
            ..options
        };
        let plan = HeadRunPlan::plan(&options)?;
        let host = resolve_executable(Path::new("echo")).ok_or("missing echo")?;
        assert!(
            plan.render().contains(path_text(&host, "echo")?),
            "render preserves the host executable"
        );
        Ok(())
    }

    #[test]
    fn plan_rejects_invalid_options_without_creating_root() -> TestResult {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("root");
        let options = HeadOptions {
            runner: RunnerKind::QemuArm,
            root: root.clone(),
            sysroot: temp.path().join("rootfs"),
            qemu: PathBuf::from("/bin/echo"),
            program: "hello".to_owned(),
            args: vec!["bad\0arg".to_owned()],
            externally_isolated: true,
            ..HeadOptions::default()
        };
        assert!(
            matches!(
                HeadRunPlan::plan(&options),
                Err(EmuError::InvalidPlan { .. })
            ),
            "NUL argument is rejected at construction"
        );
        assert!(!root.exists(), "invalid plan creates no root");
        let options = HeadOptions {
            program: String::new(),
            args: Vec::new(),
            ..options
        };
        assert!(
            matches!(
                HeadRunPlan::plan(&options),
                Err(EmuError::InvalidPlan { .. })
            ),
            "empty program is rejected at construction"
        );
        assert!(!root.exists(), "invalid plan creates no root");
        Ok(())
    }

    #[test]
    fn runner_environment_is_checked_before_rendering() -> TestResult {
        let plan = |name: &str, value: &str| {
            QemuUserPlan::new(
                UserModeRunner::QemuArm {
                    qemu: PathBuf::from("qemu-arm"),
                    sysroot: PathBuf::from("/sysroot"),
                },
                "program".to_owned(),
                Vec::new(),
                BTreeMap::from([(name.to_owned(), value.to_owned())]),
                None,
                Vec::new(),
                false,
            )
        };
        for (name, value) in [
            ("", "x"),
            ("-i", "x"),
            ("A=B", "x"),
            ("A\0B", ""),
            ("A", "x\0y"),
        ] {
            assert!(
                matches!(plan(name, value), Err(EmuError::InvalidPlan { .. })),
                "invalid environment entry {name:?} must fail before rendering"
            );
        }
        let valid = plan("EMPTY", "")?;
        assert_eq!(
            valid.env().get("EMPTY").map(String::as_str),
            Some(""),
            "empty value preserved"
        );
        Ok(())
    }

    #[test]
    fn qemu_user_plan_construction_rejects_invalid_syntax() -> TestResult {
        let result = QemuUserPlan::new(
            UserModeRunner::QemuArm {
                qemu: PathBuf::from("-qemu"),
                sysroot: PathBuf::from("/sysroot"),
            },
            "program".to_owned(),
            Vec::new(),
            BTreeMap::new(),
            None,
            Vec::new(),
            true,
        );
        assert!(
            matches!(result, Err(EmuError::InvalidPlan { .. })),
            "option-like QEMU path is rejected at construction"
        );
        let result = QemuUserPlan::new(
            UserModeRunner::QemuArm {
                qemu: PathBuf::from("qemu-arm"),
                sysroot: PathBuf::from("/sysroot"),
            },
            "program".to_owned(),
            vec!["bad\0arg".to_owned()],
            BTreeMap::new(),
            None,
            Vec::new(),
            true,
        );
        assert!(
            matches!(result, Err(EmuError::InvalidPlan { .. })),
            "NUL argument is rejected at construction"
        );
        let plan = QemuUserPlan::new(
            UserModeRunner::QemuArm {
                qemu: PathBuf::from("qemu-arm"),
                sysroot: PathBuf::from("/sysroot"),
            },
            "program".to_owned(),
            Vec::new(),
            BTreeMap::new(),
            Some(PathBuf::from("/work")),
            vec!["note".to_owned()],
            true,
        )?;
        assert_eq!(plan.program(), "program", "program getter");
        assert_eq!(
            plan.working_directory(),
            Some(Path::new("/work")),
            "working directory getter"
        );
        assert!(plan.externally_isolated(), "isolation getter");
        assert!(
            plan.notes().iter().any(|note| note == "note"),
            "notes getter"
        );
        Ok(())
    }

    #[test]
    fn non_sandbox_runners_require_isolation_at_validation() -> TestResult {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("root");
        std::fs::create_dir(&root)?;
        for runner in [RunnerKind::Proot, RunnerKind::Chroot] {
            let options = HeadOptions {
                runner,
                root: root.clone(),
                sysroot: temp.path().join("rootfs"),
                qemu: PathBuf::from("qemu-arm"),
                externally_isolated: false,
                ..HeadOptions::default()
            };
            let plan = HeadRunPlan::plan(&options)?;
            assert!(
                matches!(plan.runner().validate(), Err(EmuError::InvalidPlan { .. })),
                "runner {runner:?} requires isolation"
            );
            let options = HeadOptions {
                externally_isolated: true,
                ..options
            };
            let plan = HeadRunPlan::plan(&options)?;
            plan.runner().validate()?;
        }
        Ok(())
    }
}
