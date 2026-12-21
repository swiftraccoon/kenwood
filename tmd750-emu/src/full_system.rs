//! A Linux kernel with a root filesystem in QEMU.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::error::{EmuError, Result};
use crate::runner::{DrainStatus, RunLimits, RunOutput, resolve_executable, run_command};
use crate::util::shell_quote;

/// The machine that QEMU emulates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Machine {
    /// `virt`.
    Virt,
    /// Another one by its name. In a [`FullSystemPlan`], the name `virt` becomes
    /// [`Self::Virt`].
    Custom(String),
}

impl Machine {
    /// The name of the machine, for the option `-M`.
    #[must_use]
    pub fn qemu_name(&self) -> String {
        match self {
            Self::Virt => "virt".to_owned(),
            Self::Custom(name) => name.clone(),
        }
    }

    #[must_use]
    fn canonical(&self) -> Self {
        match self {
            Self::Custom(name) if name == "virt" => Self::Virt,
            other => other.clone(),
        }
    }
}

/// The format of a disk image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriveFormat {
    /// Raw image.
    Raw,
    /// QCOW2 image.
    Qcow2,
}

impl DriveFormat {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Qcow2 => "qcow2",
        }
    }
}

/// How the guest reaches a disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriveInterface {
    /// As a virtio block device.
    Virtio,
    /// As an SD card.
    Sd,
}

impl DriveInterface {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Virtio => "virtio",
            Self::Sd => "sd",
        }
    }
}

/// A disk of the guest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    /// Path of the image.
    pub path: PathBuf,
    /// Format of the image.
    pub format: DriveFormat,
    /// How the guest reaches it.
    pub interface: DriveInterface,
    /// Whether the guest can only read it.
    pub read_only: bool,
}

/// Where the serial port of the guest goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SerialMode {
    /// To the standard output of QEMU.
    Stdio,
    /// Nowhere.
    Null,
}

/// Whether QEMU shows a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplayMode {
    /// It shows none.
    None,
    /// It does what it does without an option.
    Default,
}

/// Whether the guest has a network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NetworkMode {
    /// It has no network device.
    None,
    /// It has a virtio device with QEMU's user networking, which reaches the
    /// network of the host.
    User,
}

/// How a run of QEMU ended. [`RunOutput`] explains the fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullSystemRunResult {
    /// The command that was run, with the paths of the copies.
    pub argv: Vec<String>,
    /// Exit code.
    pub exit_code: Option<i32>,
    /// Whether QEMU ended by itself without an error.
    pub success: bool,
    /// The standard output.
    pub stdout: String,
    /// The standard error.
    pub stderr: String,
    /// Whether QEMU was stopped because its time was over.
    pub timed_out: bool,
    /// Whether QEMU was stopped because it wrote too much.
    pub truncated: bool,
    /// Whether the output was read to its end.
    pub drain_status: DrainStatus,
}

/// The values of a [`FullSystemPlan`]. Take those of [`Self::virt`] and change
/// what has to be different.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullSystemOptions {
    /// The program `qemu-system-arm`. A name without a directory is looked up in
    /// `PATH`.
    pub qemu: PathBuf,
    /// The machine. For another one than [`Machine::Virt`], change [`Self::cpu`],
    /// [`Self::drives`] and [`Self::append`] to what that machine takes.
    pub machine: Machine,
    /// The processor, or `None` for the one that QEMU gives the machine. QEMU ends
    /// with an error if the machine does not take this processor.
    pub cpu: Option<String>,
    /// Memory of the guest in MiB.
    pub memory_mib: u32,
    /// The kernel image.
    pub kernel: PathBuf,
    /// The device tree, if QEMU gets one.
    pub dtb: Option<PathBuf>,
    /// The disks.
    pub drives: Vec<Drive>,
    /// The command line of the kernel.
    pub append: String,
    /// The serial port.
    pub serial: SerialMode,
    /// The display.
    pub display: DisplayMode,
    /// The network.
    pub network: NetworkMode,
    /// Remarks for a reader of the plan. They have no effect.
    pub notes: Vec<String>,
}

impl FullSystemOptions {
    /// The machine `virt` with a `cortex-a7`, 256 MiB, a raw image of a root
    /// filesystem as a virtio disk, the serial port on the standard output, no
    /// display and no network.
    #[must_use]
    pub fn virt(rootfs: PathBuf, kernel: PathBuf) -> Self {
        Self {
            qemu: PathBuf::from("qemu-system-arm"),
            machine: Machine::Virt,
            cpu: Some("cortex-a7".to_owned()),
            memory_mib: 256,
            kernel,
            dtb: None,
            drives: vec![Drive {
                path: rootfs,
                format: DriveFormat::Raw,
                interface: DriveInterface::Virtio,
                read_only: false,
            }],
            append: "root=/dev/vda rw console=ttyAMA0 earlycon".to_owned(),
            serial: SerialMode::Stdio,
            display: DisplayMode::None,
            network: NetworkMode::None,
            notes: vec![
                "Use a kernel built for the selected machine and its virtual block device.".to_owned(),
                "The virt machine rejects a DTB whose compatible strings or model name an STM32MP board.".to_owned(),
                "The plan passes -snapshot and executes with disposable drive copies so the source images are not modified.".to_owned(),
            ],
        }
    }
}

/// A run of a Linux kernel with a root filesystem in `qemu-system-arm`.
///
/// The machine is one that QEMU has, not the board of the radio, so the kernel
/// has to be built for that machine and its disks.
///
/// [`Self::new`] only makes the command: the files need not exist until
/// [`Self::execute`] runs it. QEMU always gets the option `-snapshot`, so it
/// does not write to the disk images.
///
/// ```
/// use tmd750_emu::{FullSystemOptions, FullSystemPlan};
///
/// let mut options = FullSystemOptions::virt("rootfs.img".into(), "zImage".into());
/// options.memory_mib = 512;
/// println!("{}", FullSystemPlan::new(options)?.render());
/// # Ok::<(), tmd750_emu::EmuError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullSystemPlan {
    qemu: PathBuf,
    machine: Machine,
    cpu: Option<String>,
    memory_mib: u32,
    kernel: PathBuf,
    dtb: Option<PathBuf>,
    drives: Vec<Drive>,
    append: String,
    serial: SerialMode,
    display: DisplayMode,
    network: NetworkMode,
    notes: Vec<String>,
}

impl FullSystemPlan {
    /// Make a plan. No file is read.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when the memory is zero, when a path is
    /// empty, no UTF-8 text, begins with `-` or has a control character, when the
    /// name of a machine or a processor has a comma or a space as well, and when
    /// the command line of the kernel has a line end or a NUL.
    pub fn new(options: FullSystemOptions) -> Result<Self> {
        let plan = Self {
            qemu: options.qemu,
            machine: options.machine.canonical(),
            cpu: options.cpu,
            memory_mib: options.memory_mib,
            kernel: options.kernel,
            dtb: options.dtb,
            drives: options.drives,
            append: options.append,
            serial: options.serial,
            display: options.display,
            network: options.network,
            notes: options.notes,
        };
        plan.validate_syntax()?;
        Ok(plan)
    }

    /// Make a plan with [`FullSystemOptions::virt`].
    ///
    /// # Errors
    /// Returns the error of [`Self::new`].
    pub fn virt(rootfs: PathBuf, kernel: PathBuf) -> Result<Self> {
        Self::new(FullSystemOptions::virt(rootfs, kernel))
    }

    /// The program `qemu-system-arm`.
    #[must_use]
    pub fn qemu(&self) -> &Path {
        &self.qemu
    }

    /// The machine.
    #[must_use]
    pub const fn machine(&self) -> &Machine {
        &self.machine
    }

    /// The processor, or `None` for the one that the machine has.
    #[must_use]
    pub fn cpu(&self) -> Option<&str> {
        self.cpu.as_deref()
    }

    /// Memory of the guest in MiB.
    #[must_use]
    pub const fn memory_mib(&self) -> u32 {
        self.memory_mib
    }

    /// The kernel image.
    #[must_use]
    pub fn kernel(&self) -> &Path {
        &self.kernel
    }

    /// The device tree, if QEMU gets one.
    #[must_use]
    pub fn dtb(&self) -> Option<&Path> {
        self.dtb.as_deref()
    }

    /// The disks.
    #[must_use]
    pub fn drives(&self) -> &[Drive] {
        &self.drives
    }

    /// The command line of the kernel.
    #[must_use]
    pub fn append(&self) -> &str {
        &self.append
    }

    /// The serial port.
    #[must_use]
    pub const fn serial(&self) -> SerialMode {
        self.serial
    }

    /// The display.
    #[must_use]
    pub const fn display(&self) -> DisplayMode {
        self.display
    }

    /// The network.
    #[must_use]
    pub const fn network(&self) -> NetworkMode {
        self.network
    }

    /// Remarks for a reader.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// Check the files that the plan names, as [`Self::execute`] does.
    ///
    /// # Errors
    /// Returns [`EmuError::Io`] when a file is missing or cannot be read,
    /// [`EmuError::Image`] when the device tree is malformed or has more than
    /// 16 MiB, and [`EmuError::InvalidPlan`] when something else than a file has
    /// one of the names. The device tree of the radio returns
    /// [`EmuError::InvalidPlan`] with [`Machine::Virt`], because it describes an
    /// STM32MP board.
    pub fn validate(&self) -> Result<()> {
        self.validate_syntax()?;
        let _kernel_len = validate_input_file(&self.kernel, "kernel")?;
        if let Some(dtb) = &self.dtb {
            let dtb_len = validate_input_file(dtb, "device tree")?;
            let limit =
                u64::try_from(tmd750_fw::dtb::MAX_DTB_SIZE).map_err(|_| EmuError::InvalidPlan {
                    reason: "device tree size limit does not fit in u64".to_owned(),
                })?;
            if dtb_len > limit {
                return Err(EmuError::Image(tmd750_fw::Error::InvalidDtb {
                    reason: format!(
                        "device tree {} is {dtb_len} bytes, exceeding the {limit}-byte limit",
                        dtb.display()
                    ),
                }));
            }
            let file = std::fs::File::open(dtb).map_err(|error| EmuError::io(dtb, error))?;
            let mut bytes = Vec::new();
            let _read = file
                .take(limit + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| EmuError::io(dtb, error))?;
            let info = tmd750_fw::dtb::parse_dtb_info(&bytes)?;
            if self.machine == Machine::Virt {
                let names_stm = info
                    .compatible()
                    .iter()
                    .any(|entry| entry.to_ascii_lowercase().contains("stm32mp"))
                    || info
                        .model()
                        .is_some_and(|model| model.to_ascii_lowercase().contains("stm32mp"));
                if names_stm {
                    return Err(EmuError::InvalidPlan {
                        reason: format!(
                            "device tree {} describes an STM32MP board and cannot be used with the virt machine",
                            dtb.display()
                        ),
                    });
                }
            }
        }
        for drive in &self.drives {
            validate_program_path(&drive.path, "drive image")?;
            let _drive_len = validate_input_file(&drive.path, "drive image")?;
        }
        Ok(())
    }

    fn validate_syntax(&self) -> Result<()> {
        validate_program_path(&self.qemu, "QEMU system binary")?;
        match &self.machine {
            Machine::Custom(name) => validate_option_value(name, "machine name")?,
            Machine::Virt => {}
        }
        if let Some(cpu) = &self.cpu {
            validate_option_value(cpu, "CPU model")?;
        }
        if self.memory_mib == 0 {
            return Err(EmuError::InvalidPlan {
                reason: "guest memory must be nonzero".to_owned(),
            });
        }
        validate_program_path(&self.kernel, "kernel")?;
        if let Some(dtb) = &self.dtb {
            validate_program_path(dtb, "device tree")?;
        }
        for drive in &self.drives {
            validate_program_path(&drive.path, "drive image")?;
        }
        validate_append(&self.append)?;
        Ok(())
    }

    /// The command: the program and its arguments.
    #[must_use]
    pub fn argv(&self) -> Vec<String> {
        let drive_paths: Vec<PathBuf> =
            self.drives.iter().map(|drive| drive.path.clone()).collect();
        self.argv_with_drives(&drive_paths)
    }

    /// The command as a line for a POSIX shell.
    #[must_use]
    pub fn render(&self) -> String {
        self.argv()
            .iter()
            .map(|argument| shell_quote(argument))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Run QEMU with [`RunLimits::default`] and wait for its end.
    ///
    /// The guest gets copies of the disk images. They need as much room in the
    /// temporary directory as the images have, and are removed at the end.
    ///
    /// # Errors
    /// Returns the errors of [`Self::validate`] and [`run_command`],
    /// [`EmuError::InvalidPlan`] when QEMU is not found or cannot be executed, and
    /// [`EmuError::Io`] when a disk image cannot be copied.
    pub fn execute(&self) -> Result<FullSystemRunResult> {
        self.execute_with_limits(&RunLimits::default())
    }

    /// Run QEMU with other limits.
    ///
    /// # Errors
    /// Returns the errors of [`Self::execute`].
    pub fn execute_with_limits(&self, limits: &RunLimits) -> Result<FullSystemRunResult> {
        self.execute_with(|program, args| {
            run_command(program, args, &BTreeMap::new(), None, limits)
        })
    }

    fn execute_with(
        &self,
        launch: impl FnOnce(&Path, &[String]) -> Result<RunOutput>,
    ) -> Result<FullSystemRunResult> {
        self.validate()?;
        let program = resolve_executable(&self.qemu).ok_or_else(|| EmuError::InvalidPlan {
            reason: format!("QEMU binary {} is not executable", self.qemu.display()),
        })?;
        let temp =
            tempfile::tempdir().map_err(|error| EmuError::io(std::env::temp_dir(), error))?;
        let mut drive_paths = Vec::with_capacity(self.drives.len());
        for (index, drive) in self.drives.iter().enumerate() {
            let file_name = drive
                .path
                .file_name()
                .ok_or_else(|| EmuError::InvalidPlan {
                    reason: format!("drive {} has no file name", drive.path.display()),
                })?;
            let destination = temp
                .path()
                .join(format!("drive-{index}-{}", file_name.to_string_lossy()));
            validate_program_path(&destination, "temporary drive image")?;
            let _copied = std::fs::copy(&drive.path, &destination)
                .map_err(|error| EmuError::io(&drive.path, error))?;
            drive_paths.push(destination);
        }
        let mut argv = self.argv_with_drives(&drive_paths);
        if let Some(first) = argv.first_mut() {
            *first = program.to_string_lossy().into_owned();
        }
        let output = launch(&program, argv.get(1..).unwrap_or_default())?;
        Ok(FullSystemRunResult {
            argv,
            exit_code: output.exit_code,
            success: output.success,
            stdout: output.stdout,
            stderr: output.stderr,
            timed_out: output.timed_out,
            truncated: output.truncated,
            drain_status: output.drain_status,
        })
    }

    fn argv_with_drives(&self, drive_paths: &[PathBuf]) -> Vec<String> {
        let mut argv = vec![
            self.qemu.to_string_lossy().into_owned(),
            "-M".to_owned(),
            self.machine.qemu_name(),
        ];
        if let Some(cpu) = &self.cpu {
            argv.push("-cpu".to_owned());
            argv.push(cpu.clone());
        }
        argv.push("-m".to_owned());
        argv.push(format!("{}M", self.memory_mib));
        argv.push("-kernel".to_owned());
        argv.push(self.kernel.to_string_lossy().into_owned());
        if let Some(dtb) = &self.dtb {
            argv.push("-dtb".to_owned());
            argv.push(dtb.to_string_lossy().into_owned());
        }
        for (index, drive) in self.drives.iter().enumerate() {
            let path = drive_paths
                .get(index)
                .map_or(drive.path.as_path(), PathBuf::as_path);
            // QEMU's -drive parser treats a doubled comma as a literal
            // comma in the file value, including in the host temp directory.
            let mut spec = format!(
                "file={},format={},if={}",
                path.to_string_lossy().replace(',', ",,"),
                drive.format.as_str(),
                drive.interface.as_str()
            );
            if drive.read_only {
                spec.push_str(",readonly=on");
            }
            argv.push("-drive".to_owned());
            argv.push(spec);
        }
        argv.push("-snapshot".to_owned());
        argv.push("-append".to_owned());
        argv.push(self.append.clone());
        argv.push("-serial".to_owned());
        argv.push(
            match self.serial {
                SerialMode::Stdio => "stdio",
                SerialMode::Null => "null",
            }
            .to_owned(),
        );
        if self.display == DisplayMode::None {
            argv.push("-display".to_owned());
            argv.push("none".to_owned());
        }
        match self.network {
            NetworkMode::None => {
                argv.push("-nic".to_owned());
                argv.push("none".to_owned());
            }
            NetworkMode::User => {
                argv.push("-netdev".to_owned());
                argv.push("user,id=net0".to_owned());
                argv.push("-device".to_owned());
                argv.push("virtio-net-device,netdev=net0".to_owned());
            }
        }
        argv
    }
}

fn validate_program_path(path: &Path, what: &str) -> Result<()> {
    let text = path.to_str().ok_or_else(|| EmuError::InvalidPlan {
        reason: format!("{what} path is not UTF-8"),
    })?;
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

fn validate_input_file(path: &Path, what: &str) -> Result<u64> {
    validate_program_path(path, what)?;
    let metadata = std::fs::metadata(path).map_err(|error| EmuError::io(path, error))?;
    if !metadata.is_file() {
        return Err(EmuError::InvalidPlan {
            reason: format!("{what} {} is not a regular file", path.display()),
        });
    }
    Ok(metadata.len())
}

fn validate_option_value(value: &str, what: &str) -> Result<()> {
    if value.is_empty() {
        return Err(EmuError::InvalidPlan {
            reason: format!("{what} is empty"),
        });
    }
    if value
        .chars()
        .any(|character| character.is_control() || character.is_whitespace() || character == ',')
    {
        return Err(EmuError::InvalidPlan {
            reason: format!("{what} {value:?} contains an option separator"),
        });
    }
    if value.starts_with('-') {
        return Err(EmuError::InvalidPlan {
            reason: format!("{what} {value:?} starts with '-'"),
        });
    }
    Ok(())
}

fn validate_append(append: &str) -> Result<()> {
    if append
        .chars()
        .any(|character| matches!(character, '\0' | '\n' | '\r'))
    {
        return Err(EmuError::InvalidPlan {
            reason: "kernel command line contains a control character".to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tmd750_fw::testing::device_tree;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn write_kernel_and_drive(temp: &Path) -> TestResult {
        std::fs::write(temp.join("kernel.img"), b"kernel")?;
        std::fs::write(temp.join("rootfs.img"), b"rootfs")?;
        Ok(())
    }

    fn build_stm_dtb() -> Vec<u8> {
        device_tree(&["st,stm32mp151"])
    }

    /// A device tree with a valid header and nothing in it.
    fn build_empty_dtb() -> Vec<u8> {
        [0xD00D_FEED_u32, 56, 56, 56, 40, 17, 16, 0, 0, 0, 0, 0, 0, 0]
            .map(u32::to_be_bytes)
            .concat()
    }

    fn virt_options(temp: &Path) -> FullSystemOptions {
        FullSystemOptions::virt(temp.join("rootfs.img"), temp.join("kernel.img"))
    }

    #[test]
    fn virt_argv_has_nic_none_and_snapshot() -> TestResult {
        let plan = FullSystemPlan::virt(
            PathBuf::from("/tmp/rootfs.img"),
            PathBuf::from("/tmp/kernel.img"),
        )?;
        let argv = plan.argv();
        let _snapshot = argv
            .iter()
            .find(|arg| *arg == "-snapshot")
            .ok_or("missing snapshot flag")?;
        assert!(
            argv.windows(2).any(|pair| {
                pair.first().map(String::as_str) == Some("-nic")
                    && pair.get(1).map(String::as_str) == Some("none")
            }),
            "explicit -nic none"
        );
        Ok(())
    }

    #[test]
    fn construction_checks_syntax_and_nonzero_memory() -> TestResult {
        let temp = tempfile::tempdir()?;
        let missing_kernel = temp.path().join("missing-kernel.img");
        let missing_drive = temp.path().join("missing-rootfs.img");
        let plan = FullSystemPlan::virt(missing_drive, missing_kernel)?;
        assert_eq!(plan.memory_mib(), 256, "default memory");
        assert_eq!(plan.machine(), &Machine::Virt, "default machine");
        assert_eq!(plan.cpu(), Some("cortex-a7"), "default CPU");
        assert_eq!(plan.serial(), SerialMode::Stdio, "default serial");
        assert_eq!(plan.display(), DisplayMode::None, "default display");
        assert_eq!(plan.network(), NetworkMode::None, "default network");
        assert!(
            plan.render().starts_with("qemu-system-arm -M virt"),
            "rendering does not require existing files"
        );
        assert!(
            matches!(plan.validate(), Err(EmuError::Io { .. })),
            "filesystem state is checked by validate"
        );

        let mut options = virt_options(temp.path());
        options.memory_mib = 0;
        assert!(
            matches!(
                FullSystemPlan::new(options),
                Err(EmuError::InvalidPlan { .. })
            ),
            "zero guest memory is rejected at construction"
        );

        let mut options = virt_options(temp.path());
        options.machine = Machine::Custom("-M".to_owned());
        assert!(
            matches!(
                FullSystemPlan::new(options),
                Err(EmuError::InvalidPlan { .. })
            ),
            "option as machine name is rejected at construction"
        );

        let mut options = virt_options(temp.path());
        options.append = "root=/dev/vda\nconsole=ttyAMA0".to_owned();
        assert!(
            matches!(
                FullSystemPlan::new(options),
                Err(EmuError::InvalidPlan { .. })
            ),
            "control character in append is rejected at construction"
        );
        Ok(())
    }

    #[test]
    fn validate_rejects_option_injection() -> TestResult {
        let temp = tempfile::tempdir()?;
        write_kernel_and_drive(temp.path())?;
        let kernel = temp.path().join("kernel.img");
        let drive = temp.path().join("root,readonly=off,fs.img");
        std::fs::write(&drive, b"rootfs")?;
        let plan = FullSystemPlan::virt(drive, kernel.clone())?;
        assert!(
            plan.argv()
                .iter()
                .any(|arg| arg.contains("root,,readonly=off,,fs.img,format=")),
            "commas in drive filenames stay inside the file value"
        );
        let mut options = FullSystemOptions::virt(temp.path().join("rootfs.img"), kernel);
        options.cpu = Some("-nic".to_owned());
        assert!(
            matches!(
                FullSystemPlan::new(options),
                Err(EmuError::InvalidPlan { .. })
            ),
            "option as CPU value is rejected at construction"
        );
        Ok(())
    }

    #[test]
    fn validate_rejects_stm_dtb_on_virt() -> TestResult {
        let temp = tempfile::tempdir()?;
        write_kernel_and_drive(temp.path())?;
        let dtb = temp.path().join("board.dtb");
        std::fs::write(&dtb, build_stm_dtb())?;
        let mut options = virt_options(temp.path());
        options.dtb = Some(dtb.clone());
        let plan = FullSystemPlan::new(options)?;
        assert!(
            matches!(plan.validate(), Err(EmuError::InvalidPlan { .. })),
            "STM board DTB is rejected on virt"
        );
        let mut options = virt_options(temp.path());
        options.dtb = Some(dtb);
        options.machine = Machine::Custom("another".to_owned());
        let plan = FullSystemPlan::new(options)?;
        plan.validate()?;
        Ok(())
    }

    #[test]
    fn virt_alias_rejects_same_board_tree() -> TestResult {
        let temp = tempfile::tempdir()?;
        write_kernel_and_drive(temp.path())?;
        let dtb = temp.path().join("board.dtb");
        std::fs::write(&dtb, build_stm_dtb())?;
        let mut options = virt_options(temp.path());
        options.dtb = Some(dtb);
        let plan = FullSystemPlan::new(options.clone())?;
        let args = plan.argv();
        assert!(
            matches!(plan.validate(), Err(EmuError::InvalidPlan { .. })),
            "built-in virt rejects the STM board"
        );
        let mut custom = options;
        custom.machine = Machine::Custom("virt".to_owned());
        let custom_plan = FullSystemPlan::new(custom)?;
        assert_eq!(custom_plan.machine(), &Machine::Virt, "alias canonicalized");
        assert_eq!(custom_plan.argv(), args, "identical QEMU argv");
        assert!(
            matches!(custom_plan.validate(), Err(EmuError::InvalidPlan { .. })),
            "custom virt alias rejects the same board"
        );
        Ok(())
    }

    #[test]
    fn validate_accepts_valid_dtb_on_virt() -> TestResult {
        let temp = tempfile::tempdir()?;
        write_kernel_and_drive(temp.path())?;
        let dtb = temp.path().join("virt.dtb");
        std::fs::write(&dtb, device_tree(&["linux,dummy-virt"]))?;
        let mut options = virt_options(temp.path());
        options.dtb = Some(dtb);
        let plan = FullSystemPlan::new(options)?;
        plan.validate()?;
        Ok(())
    }

    #[test]
    fn validate_rejects_malformed_dtb_on_any_machine() -> TestResult {
        let temp = tempfile::tempdir()?;
        write_kernel_and_drive(temp.path())?;
        let dtb = temp.path().join("empty.dtb");
        std::fs::write(&dtb, build_empty_dtb())?;
        for machine in [Machine::Virt, Machine::Custom("another".to_owned())] {
            let mut options = virt_options(temp.path());
            options.dtb = Some(dtb.clone());
            options.machine = machine;
            let plan = FullSystemPlan::new(options)?;
            assert!(
                matches!(plan.validate(), Err(EmuError::Image(_))),
                "malformed DTB is rejected on {:?}",
                plan.machine()
            );
        }
        Ok(())
    }

    #[test]
    fn validate_caps_dtb_file_size_before_read() -> TestResult {
        let temp = tempfile::tempdir()?;
        write_kernel_and_drive(temp.path())?;
        let dtb = temp.path().join("huge.dtb");
        let file = std::fs::File::create(&dtb)?;
        let limit = u64::try_from(tmd750_fw::dtb::MAX_DTB_SIZE)?;
        let oversized = limit.checked_add(1).ok_or("size overflow")?;
        file.set_len(oversized)?;
        let mut options = virt_options(temp.path());
        options.dtb = Some(dtb);
        let plan = FullSystemPlan::new(options)?;
        assert!(
            matches!(
                plan.validate(),
                Err(EmuError::Image(tmd750_fw::Error::InvalidDtb { .. }))
            ),
            "oversized DTB is rejected before reading"
        );
        Ok(())
    }

    #[test]
    fn validate_revalidates_filesystem_state() -> TestResult {
        let temp = tempfile::tempdir()?;
        write_kernel_and_drive(temp.path())?;
        let drive = temp.path().join("rootfs.img");
        let kernel = temp.path().join("kernel.img");
        let plan = FullSystemPlan::virt(drive.clone(), kernel.clone())?;
        plan.validate()?;
        std::fs::remove_file(&drive)?;
        assert!(
            matches!(plan.validate(), Err(EmuError::Io { .. })),
            "removed drive is detected by validate"
        );
        assert!(
            matches!(plan.execute(), Err(EmuError::Io { .. })),
            "removed drive is detected by execute"
        );
        std::fs::write(&drive, b"rootfs")?;
        std::fs::remove_file(&kernel)?;
        assert!(
            matches!(plan.validate(), Err(EmuError::Io { .. })),
            "removed kernel is detected by validate"
        );
        Ok(())
    }

    #[cfg(unix)]
    fn run_shell(
        plan: &FullSystemPlan,
        body: &str,
        deadline: std::time::Duration,
    ) -> Result<FullSystemRunResult> {
        plan.execute_with(|program, args| {
            let mut shell_args = vec!["-c".to_owned(), body.to_owned(), "fake-qemu".to_owned()];
            shell_args.extend_from_slice(args);
            run_command(
                program,
                &shell_args,
                &BTreeMap::new(),
                None,
                &RunLimits::new(deadline, 65_536),
            )
        })
    }

    #[cfg(unix)]
    #[test]
    fn execute_uses_disposable_drive_and_cleans_up() -> TestResult {
        let temp = tempfile::tempdir()?;
        write_kernel_and_drive(temp.path())?;
        let drive = temp.path().join("rootfs.img");
        let mut options = FullSystemOptions::virt(drive.clone(), temp.path().join("kernel.img"));
        options.qemu = PathBuf::from("/bin/sh");
        let plan = FullSystemPlan::new(options)?;
        let result = run_shell(
            &plan,
            r#"
            set -eu
            for arg do
                case "$arg" in
                    file=*)
                        path=${arg#file=}
                        path=${path%%,*}
                        test -f "$path"
                        printf mutated >> "$path"
                        printf '%s' "$path"
                        exit 0
                        ;;
                esac
            done
            exit 1
        "#,
            std::time::Duration::from_secs(5),
        )?;
        assert!(result.success, "fake QEMU succeeds: {result:?}");
        assert_eq!(
            std::fs::read(&drive)?,
            b"rootfs",
            "source drive is not modified"
        );
        let copy = Path::new(&result.stdout);
        assert!(copy.is_absolute(), "child reports its writable drive");
        assert_ne!(copy, drive, "child uses a separate image");
        assert!(!copy.try_exists()?, "temporary drive is removed after exit");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn execute_classifies_failure_and_timeout() -> TestResult {
        let temp = tempfile::tempdir()?;
        write_kernel_and_drive(temp.path())?;
        let mut options = virt_options(temp.path());
        options.qemu = PathBuf::from("/bin/sh");
        let plan = FullSystemPlan::new(options)?;
        let failed = run_shell(&plan, "exit 3", std::time::Duration::from_secs(5))?;
        assert_eq!(failed.exit_code, Some(3), "exit code is classified");
        assert!(!failed.success, "non-zero exit is a failure");
        let timed_out = run_shell(
            &plan,
            "exec /bin/sleep 5",
            std::time::Duration::from_millis(100),
        )?;
        assert!(timed_out.timed_out, "slow QEMU times out");
        assert!(!timed_out.success, "timeout is a failure");
        Ok(())
    }
}
