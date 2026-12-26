//! Runs a part of the code in a deck image, with Unicorn.
//!
//! A [`DeckEmulator`] is a processor with memory and nothing else: no timers,
//! no interrupts, no serial ports and no flash. The program of the main unit
//! does not get through its start with that. Use this module to see what a
//! function or the first instructions do; [`radio`](crate::radio) runs the
//! whole program.

use std::collections::BTreeSet;
use std::fmt;
use std::num::NonZeroUsize;
use std::ops::Range;

use tmd750_fw::mcu::{DeckFirmware, GuestAddress, LOAD_ADDRESS};
use unicorn_engine::unicorn_const::{Arch, HookType, MemType, Mode, Permission, uc_error};
use unicorn_engine::{ArmCpuModel, RegisterARM, Unicorn};

use crate::error::{EmuError, Result};

pub use guest_pc::GuestPc;

mod guest_pc;

/// Size in bytes of the image region of [`DeckMemoryMap::probe`]: 32 MiB.
pub const DECK_MEMORY_SIZE: usize = 0x0200_0000;
/// First stack pointer of [`DeckMemoryMap::probe`].
pub const DECK_STACK_TOP: GuestAddress = GuestAddress::new(0x01FF_0000);
/// First address of the register window of [`DeckMemoryMap::probe`] and
/// [`DeckMemoryMap::deck_ram`].
pub const DECK_MMIO_BASE: GuestAddress = GuestAddress::new(0x4000_0000);
/// Size in bytes of this window: 1 MiB.
pub const DECK_MMIO_SIZE: usize = 0x0010_0000;
/// Size in bytes of the image region of [`DeckMemoryMap::deck_ram`]: 64 MiB.
pub const DECK_RAM_SIZE: usize = 0x0400_0000;
/// Size in bytes of the low memory of [`DeckMemoryMap::deck_ram`], which has
/// the stack: 16 MiB.
pub const DECK_LOW_MEMORY_SIZE: usize = 0x0100_0000;
/// First stack pointer of [`DeckMemoryMap::deck_ram`].
pub const DECK_RAM_STACK_TOP: GuestAddress = GuestAddress::new(0x00FF_FFF0);
/// Number of instructions of a run with [`DeckLimits::default`].
pub const DEFAULT_PROBE_INSTRUCTIONS: usize = 100_000;
/// Number of register writes that a run records with [`DeckLimits::default`].
pub const DEFAULT_MAX_EVENTS: usize = 1_024;
/// Number of accesses without memory that a run records with
/// [`DeckLimits::default`].
pub const DEFAULT_MAX_ACCESS_LOG: usize = MAX_ON_DEMAND_PAGES;
/// Number of pages of 4 KiB that a [`DeckEmulator`] can add. Each one is a
/// mapping of its own, and Unicorn has room for a limited number of them.
pub const MAX_ON_DEMAND_PAGES: usize = 256;

const PAGE_SIZE: u64 = 0x1000;
const PAGE_SIZE_USIZE: usize = 0x1000;
const PAGE_MASK: u64 = !(PAGE_SIZE - 1);
const ADDRESS_SPACE_SIZE: u64 = 0x1_0000_0000;
const STACK_ALIGNMENT: u32 = 4;

/// The processor that Unicorn emulates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeckCpu {
    /// Cortex-A7, an `ARMv7-A` with Thumb-2.
    CortexA7,
    /// Cortex-R5, an `ARMv7-R` with Thumb-2.
    CortexR5,
    /// `ARM926EJ-S`, an `ARMv5TEJ`: the processor of the main unit.
    Arm926,
}

impl DeckCpu {
    const fn as_unicorn(self) -> ArmCpuModel {
        match self {
            Self::CortexA7 => ArmCpuModel::UC_CPU_ARM_CORTEX_A7,
            Self::CortexR5 => ArmCpuModel::UC_CPU_ARM_CORTEX_R5,
            Self::Arm926 => ArmCpuModel::UC_CPU_ARM_926,
        }
    }
}

/// The values of a [`DeckMemoryMap`]. Take those of a preset with
/// [`DeckMemoryMap::layout`], change them and give them to
/// [`DeckMemoryMap::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeckMemoryLayout {
    /// The processor.
    pub cpu: DeckCpu,
    /// First address of the image region, where the payload is put.
    pub load_address: GuestAddress,
    /// Size of the image region in bytes.
    pub memory_size: usize,
    /// Size in bytes of the low memory, which begins at address zero. Zero for
    /// none.
    pub low_memory_size: usize,
    /// The first stack pointer. The stack grows down from it.
    pub stack_top: GuestAddress,
    /// First address of the register window.
    pub mmio_base: GuestAddress,
    /// Size of the register window in bytes.
    pub mmio_size: usize,
}

/// The processor and the memory of a [`DeckEmulator`].
///
/// The register window stands in for the registers of a peripheral. It is
/// memory that records what is written to it; [`EmulationPolicy::Strict`]
/// leaves it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeckMemoryMap(DeckMemoryLayout);

impl DeckMemoryMap {
    /// 32 MiB with the payload at address zero, and a Cortex-A7.
    ///
    /// The reset vector of a deck image points outside of it, so give an
    /// [entry](DeckEmulatorOptions::with_entry).
    #[must_use]
    pub const fn probe() -> Self {
        Self(DeckMemoryLayout {
            cpu: DeckCpu::CortexA7,
            load_address: GuestAddress::new(0),
            memory_size: DECK_MEMORY_SIZE,
            low_memory_size: 0,
            stack_top: DECK_STACK_TOP,
            mmio_base: DECK_MMIO_BASE,
            mmio_size: DECK_MMIO_SIZE,
        })
    }

    /// 64 MiB with the payload at [`LOAD_ADDRESS`], its place in the main unit,
    /// 16 MiB at address zero, and an `ARM926EJ-S`.
    #[must_use]
    pub const fn deck_ram() -> Self {
        Self(DeckMemoryLayout {
            cpu: DeckCpu::Arm926,
            load_address: LOAD_ADDRESS,
            memory_size: DECK_RAM_SIZE,
            low_memory_size: DECK_LOW_MEMORY_SIZE,
            stack_top: DECK_RAM_STACK_TOP,
            mmio_base: DECK_MMIO_BASE,
            mmio_size: DECK_MMIO_SIZE,
        })
    }

    /// Take other values.
    ///
    /// The addresses and sizes of the regions are multiples of 4 KiB, and the
    /// regions do not overlap. The stack pointer is a multiple of four in the
    /// image region or the low memory; it may be the first address after the
    /// region, but not the first one in it.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when a value breaks one of these rules,
    /// when the image region or the window is empty, and when a region goes past
    /// the 32-bit address space.
    ///
    /// # Examples
    /// ```
    /// use tmd750_emu::mcu_emulator::{DeckMemoryLayout, DeckMemoryMap};
    /// use tmd750_fw::mcu::GuestAddress;
    ///
    /// let map = DeckMemoryMap::new(DeckMemoryLayout {
    ///     load_address: GuestAddress::new(0xFFFF_E000),
    ///     memory_size: 0x1000,
    ///     stack_top: GuestAddress::new(0xFFFF_F000),
    ///     ..DeckMemoryMap::probe().layout()
    /// })?;
    /// assert_eq!(map.memory_size(), 0x1000);
    /// # Ok::<(), tmd750_emu::EmuError>(())
    /// ```
    pub fn new(layout: DeckMemoryLayout) -> Result<Self> {
        let map = Self(layout);
        validate_memory_map(map)?;
        Ok(map)
    }

    /// The values.
    #[must_use]
    pub const fn layout(&self) -> DeckMemoryLayout {
        self.0
    }

    /// The processor.
    #[must_use]
    pub const fn cpu(&self) -> DeckCpu {
        self.0.cpu
    }

    /// First address of the image region.
    #[must_use]
    pub const fn load_address(&self) -> GuestAddress {
        self.0.load_address
    }

    /// Size of the image region in bytes.
    #[must_use]
    pub const fn memory_size(&self) -> usize {
        self.0.memory_size
    }

    /// Size of the low memory in bytes.
    #[must_use]
    pub const fn low_memory_size(&self) -> usize {
        self.0.low_memory_size
    }

    /// The first stack pointer.
    #[must_use]
    pub const fn stack_top(&self) -> GuestAddress {
        self.0.stack_top
    }

    /// First address of the register window.
    #[must_use]
    pub const fn mmio_base(&self) -> GuestAddress {
        self.0.mmio_base
    }

    /// Size of the register window in bytes.
    #[must_use]
    pub const fn mmio_size(&self) -> usize {
        self.0.mmio_size
    }

    /// The same map with the image region at another address.
    ///
    /// # Errors
    /// Returns the error of [`Self::new`], also when the stack pointer is in no
    /// region any more.
    pub fn with_load_address(self, load_address: GuestAddress) -> Result<Self> {
        Self::new(DeckMemoryLayout {
            load_address,
            ..self.0
        })
    }

    /// The same map with another first stack pointer.
    ///
    /// # Errors
    /// Returns the error of [`Self::new`].
    pub fn with_stack_top(self, stack_top: GuestAddress) -> Result<Self> {
        Self::new(DeckMemoryLayout {
            stack_top,
            ..self.0
        })
    }

    /// The same map with the register window at another address.
    ///
    /// # Errors
    /// Returns the error of [`Self::new`].
    pub fn with_mmio_base(self, mmio_base: GuestAddress) -> Result<Self> {
        Self::new(DeckMemoryLayout {
            mmio_base,
            ..self.0
        })
    }
}

/// A register of the processor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeckRegister {
    /// `r0`.
    R0,
    /// `r1`.
    R1,
    /// `r2`.
    R2,
    /// `r3`.
    R3,
    /// `r4`.
    R4,
    /// `r5`.
    R5,
    /// `r6`.
    R6,
    /// `r7`.
    R7,
    /// `r8`.
    R8,
    /// `r9`.
    R9,
    /// `r10`.
    R10,
    /// `r11`.
    R11,
    /// `r12`.
    R12,
    /// Stack pointer.
    Sp,
    /// Link register.
    Lr,
    /// Program counter.
    Pc,
    /// Current program status register.
    Cpsr,
}

impl DeckRegister {
    const fn as_unicorn(self) -> RegisterARM {
        match self {
            Self::R0 => RegisterARM::R0,
            Self::R1 => RegisterARM::R1,
            Self::R2 => RegisterARM::R2,
            Self::R3 => RegisterARM::R3,
            Self::R4 => RegisterARM::R4,
            Self::R5 => RegisterARM::R5,
            Self::R6 => RegisterARM::R6,
            Self::R7 => RegisterARM::R7,
            Self::R8 => RegisterARM::R8,
            Self::R9 => RegisterARM::R9,
            Self::R10 => RegisterARM::R10,
            Self::R11 => RegisterARM::R11,
            Self::R12 => RegisterARM::R12,
            Self::Sp => RegisterARM::SP,
            Self::Lr => RegisterARM::LR,
            Self::Pc => RegisterARM::PC,
            Self::Cpsr => RegisterARM::CPSR,
        }
    }
}

/// The values of all registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeckRegisters {
    /// `r0`.
    pub r0: u32,
    /// `r1`.
    pub r1: u32,
    /// `r2`.
    pub r2: u32,
    /// `r3`.
    pub r3: u32,
    /// `r4`.
    pub r4: u32,
    /// `r5`.
    pub r5: u32,
    /// `r6`.
    pub r6: u32,
    /// `r7`.
    pub r7: u32,
    /// `r8`.
    pub r8: u32,
    /// `r9`.
    pub r9: u32,
    /// `r10`.
    pub r10: u32,
    /// `r11`.
    pub r11: u32,
    /// `r12`.
    pub r12: u32,
    /// Stack pointer.
    pub sp: u32,
    /// Link register.
    pub lr: u32,
    /// Program counter.
    pub pc: u32,
    /// Current program status register.
    pub cpsr: u32,
}

/// What the program did at an address without memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessKind {
    /// It read.
    Read,
    /// It wrote.
    Write,
    /// It went there, or to memory that is for data only.
    Fetch,
}

impl fmt::Display for AccessKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Fetch => "fetch",
        })
    }
}

/// An access to an address without memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnmappedAccess {
    /// The address.
    pub address: GuestAddress,
    /// Number of bytes.
    pub size: usize,
    /// What the program did.
    pub kind: AccessKind,
}

/// A write to the register window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmioWrite {
    /// The address.
    pub address: GuestAddress,
    /// Number of bytes.
    pub size: usize,
    /// The value.
    pub value: u64,
}

/// What happens when the program uses an address without memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EmulationPolicy {
    /// The run stops with [`DeckStop::UnmappedAccess`]. There is no register
    /// window.
    #[default]
    Strict,
    /// The run stops too, but there is a register window.
    Modeled,
    /// There is a register window, and a page full of zeros is added where the
    /// program reads or writes, up to [`DeckLimits::max_on_demand_pages`]. The
    /// run stops when the program goes to such an address.
    Exploratory,
}

impl fmt::Display for EmulationPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Strict => "strict",
            Self::Modeled => "modeled",
            Self::Exploratory => "exploratory",
        })
    }
}

/// How far a run can go, and how much it records.
///
/// ```
/// use tmd750_emu::mcu_emulator::DeckLimits;
///
/// let limits = DeckLimits::new(1_000)?
///     .with_max_events(64)
///     .with_max_access_log(64)
///     .with_max_on_demand_pages(16)?;
/// assert_eq!(limits.max_instructions(), 1_000);
/// # Ok::<(), tmd750_emu::EmuError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeckLimits {
    instructions: NonZeroUsize,
    max_events: usize,
    max_access_log: usize,
    max_on_demand_pages: usize,
}

impl DeckLimits {
    /// The default limits with another number of instructions.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when `max_instructions` is zero.
    pub fn new(max_instructions: usize) -> Result<Self> {
        let instructions =
            NonZeroUsize::new(max_instructions).ok_or_else(|| EmuError::InvalidPlan {
                reason: "max_instructions must be nonzero".to_owned(),
            })?;
        Ok(Self {
            instructions,
            ..Self::default()
        })
    }

    /// Record up to this many register writes in a run. The first ones are kept.
    #[must_use]
    pub const fn with_max_events(mut self, max_events: usize) -> Self {
        self.max_events = max_events;
        self
    }

    /// Record up to this many accesses without memory in a run. The first ones are
    /// kept.
    #[must_use]
    pub const fn with_max_access_log(mut self, max_access_log: usize) -> Self {
        self.max_access_log = max_access_log;
        self
    }

    /// Let [`EmulationPolicy::Exploratory`] add up to this many pages, all runs of
    /// an emulator together.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] above [`MAX_ON_DEMAND_PAGES`].
    pub fn with_max_on_demand_pages(mut self, max_on_demand_pages: usize) -> Result<Self> {
        if max_on_demand_pages > MAX_ON_DEMAND_PAGES {
            return Err(EmuError::InvalidPlan {
                reason: format!("exploratory mapping limit exceeds {MAX_ON_DEMAND_PAGES} pages"),
            });
        }
        self.max_on_demand_pages = max_on_demand_pages;
        Ok(self)
    }

    /// Number of instructions that a run can have.
    #[must_use]
    pub const fn max_instructions(&self) -> usize {
        self.instructions.get()
    }

    /// Number of register writes that a run records.
    #[must_use]
    pub const fn max_events(&self) -> usize {
        self.max_events
    }

    /// Number of accesses without memory that a run records.
    #[must_use]
    pub const fn max_access_log(&self) -> usize {
        self.max_access_log
    }

    /// Number of pages that all runs together can add.
    #[must_use]
    pub const fn max_on_demand_pages(&self) -> usize {
        self.max_on_demand_pages
    }

    const fn default_limits() -> Self {
        Self {
            instructions: const {
                match NonZeroUsize::new(DEFAULT_PROBE_INSTRUCTIONS) {
                    Some(value) => value,
                    None => unreachable!(),
                }
            },
            max_events: DEFAULT_MAX_EVENTS,
            max_access_log: DEFAULT_MAX_ACCESS_LOG,
            max_on_demand_pages: MAX_ON_DEMAND_PAGES,
        }
    }
}

impl Default for DeckLimits {
    fn default() -> Self {
        Self::default_limits()
    }
}

/// Options of [`DeckEmulator::with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeckEmulatorOptions {
    memory_map: DeckMemoryMap,
    policy: EmulationPolicy,
    limits: DeckLimits,
    entry: Option<GuestAddress>,
    thumb: bool,
}

impl DeckEmulatorOptions {
    /// This map with [`EmulationPolicy::Strict`], [`DeckLimits::default`] and the
    /// entry in the reset vector.
    #[must_use]
    pub const fn new(memory_map: DeckMemoryMap) -> Self {
        Self {
            memory_map,
            policy: EmulationPolicy::Strict,
            limits: DeckLimits::default_limits(),
            entry: None,
            thumb: false,
        }
    }

    /// The memory map.
    #[must_use]
    pub const fn memory_map(&self) -> DeckMemoryMap {
        self.memory_map
    }

    /// What happens at an address without memory.
    #[must_use]
    pub const fn policy(&self) -> EmulationPolicy {
        self.policy
    }

    /// The limits.
    #[must_use]
    pub const fn limits(&self) -> DeckLimits {
        self.limits
    }

    /// The entry, or `None` for the one in the reset vector.
    #[must_use]
    pub const fn entry(&self) -> Option<GuestAddress> {
        self.entry
    }

    /// Whether the code at the entry is Thumb.
    #[must_use]
    pub const fn thumb(&self) -> bool {
        self.thumb
    }

    /// Choose what happens at an address without memory.
    #[must_use]
    pub const fn with_policy(mut self, policy: EmulationPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Choose the limits.
    #[must_use]
    pub const fn with_limits(mut self, limits: DeckLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Start at `entry` instead of the address in the reset vector.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when `entry` is zero or is refused by
    /// [`GuestPc::new`]. Call [`Self::with_thumb`] first for a Thumb address that
    /// is no multiple of four.
    ///
    /// ```
    /// use tmd750_emu::mcu_emulator::{DeckEmulatorOptions, DeckMemoryMap};
    /// use tmd750_fw::mcu::GuestAddress;
    ///
    /// let options = DeckEmulatorOptions::new(DeckMemoryMap::probe())
    ///     .with_entry(GuestAddress::new(0x0010_0000))?;
    /// assert_eq!(options.entry(), Some(GuestAddress::new(0x0010_0000)));
    /// # Ok::<(), tmd750_emu::EmuError>(())
    /// ```
    pub fn with_entry(self, entry: GuestAddress) -> Result<Self> {
        let entry = checked_entry(entry, self.thumb)?;
        Ok(Self {
            entry: Some(entry.address()),
            ..self
        })
    }

    /// Say that the code at the entry is Thumb. It needs an entry: the address in
    /// the reset vector says by itself what its code is.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when the entry is refused by
    /// [`GuestPc::new`].
    pub fn with_thumb(self, thumb: bool) -> Result<Self> {
        if let Some(entry) = self.entry {
            let _ = checked_entry(entry, thumb)?;
        }
        Ok(Self { thumb, ..self })
    }
}

impl Default for DeckEmulatorOptions {
    fn default() -> Self {
        Self::new(DeckMemoryMap::deck_ram())
    }
}

/// Why a run stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeckStop {
    /// It had as many instructions as it can. The program could go on.
    InstructionLimit,
    /// The program went to address zero. The link register is zero at the start,
    /// so a function that is run from its entry ends here when it returns.
    ReachedZero,
    /// The program used an address without memory: [`DeckRun::fault`].
    UnmappedAccess,
    /// The processor does not know the instruction.
    InvalidInstruction,
    /// The processor raised an exception.
    Exception,
    /// Unicorn stopped for another reason.
    Other,
}

impl fmt::Display for DeckStop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::InstructionLimit => "instruction limit",
            Self::ReachedZero => "address zero",
            Self::UnmappedAccess => "address without memory",
            Self::InvalidInstruction => "unknown instruction",
            Self::Exception => "exception",
            Self::Other => "another reason",
        })
    }
}

impl DeckStop {
    const fn from_error(error: uc_error) -> Self {
        match error {
            uc_error::INSN_INVALID => Self::InvalidInstruction,
            uc_error::EXCEPTION => Self::Exception,
            _ => Self::Other,
        }
    }
}

/// What a run of a [`DeckEmulator`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeckRun {
    /// Why it stopped.
    pub stop: DeckStop,
    /// Number of instructions that it ran.
    pub instructions: u64,
    /// Number of instructions that it could have.
    pub instruction_budget: usize,
    /// The registers at its end.
    pub registers: DeckRegisters,
    /// The accesses to addresses without memory, in their order. With
    /// [`EmulationPolicy::Exploratory`] these are the first ones to each page.
    pub unmapped: Vec<UnmappedAccess>,
    /// The access that stopped it.
    pub fault: Option<UnmappedAccess>,
    /// The writes to the register window, in their order.
    pub mmio_writes: Vec<MmioWrite>,
    /// The addresses of the pages that it added, in their order.
    pub mapped_pages: Vec<GuestAddress>,
    /// Number of pages that this run and those before it have added.
    pub total_mapped_pages: usize,
    /// Whether there were more register writes than it records.
    pub events_truncated: bool,
    /// Whether there were more accesses without memory than it records.
    pub access_log_truncated: bool,
    /// Whether it stopped because no more pages could be added.
    pub page_limit_reached: bool,
}

#[derive(Debug, Default)]
struct TruncationFlags {
    events: bool,
    access_log: bool,
}

#[derive(Debug)]
struct DeckEmulatorState {
    instructions: u64,
    unmapped: Vec<UnmappedAccess>,
    mmio_writes: Vec<MmioWrite>,
    mapped_pages: BTreeSet<GuestAddress>,
    mapped_page_log: Vec<GuestAddress>,
    policy: EmulationPolicy,
    limits: DeckLimits,
    fault: Option<UnmappedAccess>,
    page_limit_reached: bool,
    truncated: TruncationFlags,
}

impl DeckEmulatorState {
    fn record_write(&mut self, address: u64, size: usize, value: i64) {
        if self.mmio_writes.len() < self.limits.max_events() {
            self.mmio_writes.push(MmioWrite {
                address: GuestAddress::new(address),
                size,
                value: value.cast_unsigned(),
            });
        } else {
            self.truncated.events = true;
        }
    }

    fn new(policy: EmulationPolicy, limits: DeckLimits) -> Self {
        Self {
            instructions: 0,
            unmapped: Vec::new(),
            mmio_writes: Vec::new(),
            mapped_pages: BTreeSet::new(),
            mapped_page_log: Vec::new(),
            policy,
            limits,
            fault: None,
            page_limit_reached: false,
            truncated: TruncationFlags::default(),
        }
    }
}

/// A processor with a deck image in its memory.
///
/// The payload of the image, without the header and the signature, stands at
/// [`DeckMemoryMap::load_address`]: section 0, and sections 1 and 2 right after it.
/// In the radio these two are in the flash.
///
/// ```no_run
/// use tmd750_emu::mcu_emulator::{DeckEmulator, DeckLimits, DeckStop};
///
/// let mut emulator = DeckEmulator::new(&std::fs::read("deck.bin")?)?;
/// let run = emulator.run_with_limits(DeckLimits::new(1_000)?)?;
/// if run.stop != DeckStop::InstructionLimit {
///     println!("Stopped after {} instructions at {:#x}", run.instructions, run.registers.pc);
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct DeckEmulator {
    unicorn: Unicorn<'static, DeckEmulatorState>,
    memory_map: DeckMemoryMap,
    policy: EmulationPolicy,
    limits: DeckLimits,
}

impl DeckEmulator {
    /// Load a whole decrypted deck image with its header, with
    /// [`DeckEmulatorOptions::default`]: [`DeckMemoryMap::deck_ram`] and
    /// [`EmulationPolicy::Strict`].
    ///
    /// # Errors
    /// Returns the errors of [`Self::with_options`].
    pub fn new(image: &[u8]) -> Result<Self> {
        Self::with_options(image, DeckEmulatorOptions::default())
    }

    /// Load a whole decrypted deck image with its header.
    ///
    /// # Errors
    /// Returns [`EmuError::Image`] when `image` is no deck image or ends before its
    /// payload does, and [`EmuError::InvalidDeck`] when the payload does not fit
    /// into the image region. Returns [`EmuError::InvalidPlan`] when no entry is
    /// given and the reset vector loads no address or one outside the image region,
    /// or Thumb is chosen. Returns [`EmuError::Unicorn`] when Unicorn refuses the
    /// setup.
    pub fn with_options(image: &[u8], options: DeckEmulatorOptions) -> Result<Self> {
        let memory_map = options.memory_map;
        let firmware = DeckFirmware::parse(image)?;
        let payload = payload(&firmware, image, memory_map)?;
        let entry = match options.entry {
            Some(entry) => checked_entry(entry, options.thumb)?,
            None if options.thumb => {
                return Err(EmuError::InvalidPlan {
                    reason: "Thumb state needs an explicit entry".to_owned(),
                });
            }
            None => reset_entry(&firmware, memory_map)?,
        };
        let mut unicorn: Unicorn<'static, DeckEmulatorState> = Unicorn::new_with_data(
            Arch::ARM,
            Mode::THUMB,
            DeckEmulatorState::new(options.policy, options.limits),
        )?;
        unicorn.ctl_set_cpu_model(memory_map.cpu().as_unicorn().into())?;
        if memory_map.low_memory_size() > 0 {
            unicorn.mem_map(0, memory_map.low_memory_size(), Permission::ALL)?;
        }
        unicorn.mem_map(
            memory_map.load_address().get(),
            memory_map.memory_size(),
            Permission::ALL,
        )?;
        unicorn.mem_write(memory_map.load_address().get(), payload)?;
        if options.policy != EmulationPolicy::Strict {
            unicorn.mem_map(
                memory_map.mmio_base().get(),
                memory_map.mmio_size(),
                Permission::READ | Permission::WRITE,
            )?;
        }
        Self::install_hooks(&mut unicorn, memory_map)?;
        unicorn.reg_write(RegisterARM::PC, u64::from(entry.raw()))?;
        unicorn.reg_write(RegisterARM::LR, 0)?;
        unicorn.reg_write(RegisterARM::CPSR, cpsr_for(entry.is_thumb()))?;
        unicorn.reg_write(RegisterARM::SP, memory_map.stack_top().get())?;
        Ok(Self {
            unicorn,
            memory_map,
            policy: options.policy,
            limits: options.limits,
        })
    }

    fn install_hooks(
        unicorn: &mut Unicorn<'static, DeckEmulatorState>,
        memory_map: DeckMemoryMap,
    ) -> Result<()> {
        let mmio = mmio_range(memory_map)?;
        let hook_end = mmio
            .end
            .checked_sub(1)
            .ok_or_else(|| EmuError::InvalidPlan {
                reason: "MMIO window is empty".to_owned(),
            })?;
        let mmio_start = mmio.start;
        let mmio_end = mmio.end;
        let _mmio_hook = unicorn.add_mem_hook(
            HookType::MEM_WRITE,
            mmio_start,
            hook_end,
            move |uc, _mem_type, address, size, value| {
                if address < mmio_start || address >= mmio_end {
                    return true;
                }
                uc.get_data_mut().record_write(address, size, value);
                true
            },
        )?;
        let _unmapped_hook = unicorn.add_mem_hook(
            HookType::MEM_UNMAPPED | HookType::MEM_FETCH_PROT,
            0,
            0xFFFF_FFFF,
            |uc, mem_type, address, size, _value| {
                let kind = access_kind(mem_type);
                let access = UnmappedAccess {
                    address: GuestAddress::new(address),
                    size,
                    kind,
                };
                let already_mapped = {
                    let state = uc.get_data_mut();
                    if state.fault.is_some() {
                        return false;
                    }
                    if state.unmapped.len() < state.limits.max_access_log() {
                        state.unmapped.push(access);
                    } else {
                        state.truncated.access_log = true;
                    }
                    if state.policy != EmulationPolicy::Exploratory || kind == AccessKind::Fetch {
                        state.fault = Some(access);
                        return false;
                    }
                    let page = GuestAddress::new(address & PAGE_MASK);
                    if state.mapped_pages.contains(&page) {
                        true
                    } else if state.mapped_pages.len() >= state.limits.max_on_demand_pages() {
                        state.page_limit_reached = true;
                        state.fault = Some(access);
                        return false;
                    } else {
                        false
                    }
                };
                if already_mapped {
                    return true;
                }
                let page = GuestAddress::new(address & PAGE_MASK);
                if uc
                    .mem_map(
                        page.get(),
                        PAGE_SIZE_USIZE,
                        Permission::READ | Permission::WRITE,
                    )
                    .is_err()
                {
                    let state = uc.get_data_mut();
                    state.fault = Some(access);
                    return false;
                }
                let state = uc.get_data_mut();
                let _inserted = state.mapped_pages.insert(page);
                state.mapped_page_log.push(page);
                true
            },
        )?;
        let _code_hook = unicorn.add_code_hook(0, u64::MAX, |uc, _address, _size| {
            let state = uc.get_data_mut();
            state.instructions = state.instructions.saturating_add(1);
        })?;
        Ok(())
    }

    /// The memory map.
    #[must_use]
    pub const fn memory_map(&self) -> DeckMemoryMap {
        self.memory_map
    }

    /// Size of the image region in bytes.
    #[must_use]
    pub const fn memory_size(&self) -> usize {
        self.memory_map.memory_size()
    }

    /// What happens at an address without memory.
    #[must_use]
    pub const fn policy(&self) -> EmulationPolicy {
        self.policy
    }

    /// The limits.
    #[must_use]
    pub const fn limits(&self) -> DeckLimits {
        self.limits
    }

    /// Change the limits. Pages that were added stay, even if they are more than
    /// the new limit.
    pub fn set_limits(&mut self, limits: DeckLimits) {
        self.limits = limits;
        self.unicorn.get_data_mut().limits = limits;
    }

    /// Let the next run start at `entry`, with the present instruction set.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when `entry` is zero or is refused by
    /// [`GuestPc::new`], and [`EmuError::Unicorn`] when Unicorn refuses the
    /// access.
    pub fn set_entry(&mut self, entry: GuestAddress) -> Result<()> {
        let thumb = self.thumb()?;
        let entry = checked_entry(entry, thumb)?;
        self.unicorn
            .reg_write(RegisterARM::PC, u64::from(entry.raw()))?;
        Ok(())
    }

    /// Let the next run take the code at the present address as Thumb or as ARM.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when the address is refused by
    /// [`GuestPc::new`], and [`EmuError::Unicorn`] when Unicorn refuses the
    /// access.
    pub fn set_thumb(&mut self, thumb: bool) -> Result<()> {
        let pc = self.current_pc()?.with_thumb(thumb)?;
        let cpsr = self.unicorn.reg_read(RegisterARM::CPSR)?;
        let cpsr = cpsr_with_thumb(cpsr, thumb);
        self.unicorn
            .reg_write(RegisterARM::PC, u64::from(pc.raw()))?;
        self.unicorn.reg_write(RegisterARM::CPSR, cpsr)?;
        Ok(())
    }

    /// Where the next run starts.
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when the program counter has a value that
    /// [`GuestPc::new`] refuses, and [`EmuError::Unicorn`] when Unicorn refuses
    /// the access.
    pub fn current_pc(&self) -> Result<GuestPc> {
        let pc = self.unicorn.reg_read(RegisterARM::PC)?;
        let cpsr = self.unicorn.reg_read(RegisterARM::CPSR)?;
        let thumb = pc & 1 != 0 || cpsr & 0x20 != 0;
        let address = pc & !1;
        let address = u32::try_from(address).map_err(|_| EmuError::InvalidPlan {
            reason: format!("program counter {address:#x} does not fit in 32 bits"),
        })?;
        GuestPc::new(GuestAddress::new(u64::from(address)), thumb)
    }

    /// Whether the next run starts with Thumb code.
    ///
    /// # Errors
    /// Returns the errors of [`Self::current_pc`].
    pub fn thumb(&self) -> Result<bool> {
        Ok(self.current_pc()?.is_thumb())
    }

    fn write_thumb_state(&mut self, thumb: bool) -> Result<()> {
        let cpsr = self.unicorn.reg_read(RegisterARM::CPSR)?;
        let cpsr = cpsr_with_thumb(cpsr, thumb);
        self.unicorn.reg_write(RegisterARM::CPSR, cpsr)?;
        Ok(())
    }

    /// Run up to `max_instructions` from [`Self::current_pc`] on, but no more than
    /// [`DeckLimits::max_instructions`]. Zero means as many as that.
    ///
    /// Registers and memory stay as they are at the end, so another run goes on
    /// from there. Whatever stops the program is no error: it stands in
    /// [`DeckRun::stop`].
    ///
    /// # Errors
    /// Returns the errors of [`Self::current_pc`].
    pub fn run(&mut self, max_instructions: usize) -> Result<DeckRun> {
        self.run_internal(max_instructions)
    }

    /// Change the limits, and run as many instructions as they let.
    ///
    /// # Errors
    /// Returns the errors of [`Self::run`].
    pub fn run_with_limits(&mut self, limits: DeckLimits) -> Result<DeckRun> {
        self.set_limits(limits);
        self.run_internal(0)
    }

    fn run_internal(&mut self, max_instructions: usize) -> Result<DeckRun> {
        let ceiling = self.limits.max_instructions();
        let budget = if max_instructions == 0 {
            ceiling
        } else {
            max_instructions.min(ceiling)
        };
        {
            let state = self.unicorn.get_data_mut();
            state.instructions = 0;
            state.unmapped.clear();
            state.mmio_writes.clear();
            state.mapped_page_log.clear();
            state.fault = None;
            state.page_limit_reached = false;
            state.truncated = TruncationFlags::default();
        }
        let current = self.current_pc()?;
        let start = u64::from(current.raw());
        self.write_thumb_state(current.is_thumb())?;
        let result = if current.is_zero() {
            Ok(())
        } else {
            self.unicorn.emu_start(start, 0, 0, budget)
        };
        let registers = self.registers()?;
        let state = self.unicorn.get_data();
        let stop = if state.fault.is_some() {
            DeckStop::UnmappedAccess
        } else {
            match result {
                Ok(()) => {
                    if registers.pc & !1 == 0 {
                        DeckStop::ReachedZero
                    } else {
                        DeckStop::InstructionLimit
                    }
                }
                Err(error) => DeckStop::from_error(error),
            }
        };
        Ok(DeckRun {
            stop,
            instructions: state.instructions,
            instruction_budget: budget,
            registers,
            unmapped: state.unmapped.clone(),
            fault: state.fault,
            mmio_writes: state.mmio_writes.clone(),
            mapped_pages: state.mapped_page_log.clone(),
            total_mapped_pages: state.mapped_pages.len(),
            events_truncated: state.truncated.events,
            access_log_truncated: state.truncated.access_log,
            page_limit_reached: state.page_limit_reached,
        })
    }

    /// Read a register.
    ///
    /// # Errors
    /// Returns [`EmuError::Unicorn`] when Unicorn refuses the access.
    pub fn register(&self, register: DeckRegister) -> Result<u32> {
        let value = self.unicorn.reg_read(register.as_unicorn())?;
        u32::try_from(value).map_err(|_| EmuError::InvalidPlan {
            reason: format!("register {register:?} value {value:#x} does not fit in 32 bits"),
        })
    }

    /// Write a register.
    ///
    /// Bit zero of [`DeckRegister::Pc`] chooses the instruction set, as in
    /// [`GuestPc::from_raw`], and so does bit 5 of [`DeckRegister::Cpsr`].
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidPlan`] when the program counter would have a
    /// value that [`GuestPc::new`] refuses, or the stack pointer one that
    /// [`DeckMemoryMap::new`] refuses. Returns [`EmuError::Unicorn`] when Unicorn
    /// refuses the access.
    pub fn set_register(&mut self, register: DeckRegister, value: u32) -> Result<()> {
        if matches!(register, DeckRegister::Pc) {
            let pc = GuestPc::from_raw(value)?;
            let cpsr = self.unicorn.reg_read(RegisterARM::CPSR)?;
            let cpsr = cpsr_with_thumb(cpsr, pc.is_thumb());
            self.unicorn
                .reg_write(RegisterARM::PC, u64::from(pc.raw()))?;
            self.unicorn.reg_write(RegisterARM::CPSR, cpsr)?;
            return Ok(());
        }
        if matches!(register, DeckRegister::Sp) {
            let _checked = self
                .memory_map
                .with_stack_top(GuestAddress::new(u64::from(value)))?;
        }
        if matches!(register, DeckRegister::Cpsr) {
            let thumb = value & 0x20 != 0;
            let pc = self.current_pc()?.with_thumb(thumb)?;
            self.unicorn
                .reg_write(RegisterARM::PC, u64::from(pc.raw()))?;
        }
        self.unicorn
            .reg_write(register.as_unicorn(), u64::from(value))?;
        Ok(())
    }

    /// Read all registers.
    ///
    /// # Errors
    /// Returns the error of [`Self::register`].
    pub fn registers(&self) -> Result<DeckRegisters> {
        Ok(DeckRegisters {
            r0: self.register(DeckRegister::R0)?,
            r1: self.register(DeckRegister::R1)?,
            r2: self.register(DeckRegister::R2)?,
            r3: self.register(DeckRegister::R3)?,
            r4: self.register(DeckRegister::R4)?,
            r5: self.register(DeckRegister::R5)?,
            r6: self.register(DeckRegister::R6)?,
            r7: self.register(DeckRegister::R7)?,
            r8: self.register(DeckRegister::R8)?,
            r9: self.register(DeckRegister::R9)?,
            r10: self.register(DeckRegister::R10)?,
            r11: self.register(DeckRegister::R11)?,
            r12: self.register(DeckRegister::R12)?,
            sp: self.register(DeckRegister::Sp)?,
            lr: self.register(DeckRegister::Lr)?,
            pc: self.register(DeckRegister::Pc)?,
            cpsr: self.register(DeckRegister::Cpsr)?,
        })
    }

    /// Read `length` bytes of the memory.
    ///
    /// # Errors
    /// Returns [`EmuError::Unicorn`] when there is no memory at one of the
    /// addresses.
    pub fn read_memory(&self, address: GuestAddress, length: usize) -> Result<Vec<u8>> {
        Ok(self.unicorn.mem_read_as_vec(address.get(), length)?)
    }

    /// Write to the memory. Code can be changed too.
    ///
    /// # Errors
    /// Returns [`EmuError::Unicorn`] when there is no memory at one of the
    /// addresses.
    pub fn write_memory(&mut self, address: GuestAddress, bytes: &[u8]) -> Result<()> {
        self.unicorn.mem_write(address.get(), bytes)?;
        self.unicorn.ctl_flush_tb()?;
        Ok(())
    }
}

fn checked_entry(address: GuestAddress, thumb: bool) -> Result<GuestPc> {
    let entry = GuestPc::new(address, thumb)?;
    if entry.is_zero() {
        return Err(EmuError::InvalidPlan {
            reason: "entry address zero is reserved for the stop sentinel".to_owned(),
        });
    }
    Ok(entry)
}

/// The entry point in the reset vector, which must lie in the load region.
fn reset_entry(firmware: &DeckFirmware, memory_map: DeckMemoryMap) -> Result<GuestPc> {
    let target = firmware
        .vector_table()
        .reset_target()
        .ok_or_else(|| EmuError::InvalidPlan {
            reason: "the reset vector loads no address. Set an explicit entry.".to_owned(),
        })?;
    let entry = GuestPc::from_raw(target)?;
    let memory = memory_range(memory_map)?;
    if !memory.contains(&entry.address().get()) {
        return Err(EmuError::InvalidPlan {
            reason: format!(
                "reset address {:#x} is outside the load region {:#x}..{:#x}. Set an explicit entry.",
                entry.address().get(),
                memory.start,
                memory.end
            ),
        });
    }
    checked_entry(entry.address(), entry.is_thumb())
}

/// The payload of `image`, which `firmware` was parsed from. It must fit into
/// the load region.
fn payload<'image>(
    firmware: &DeckFirmware,
    image: &'image [u8],
    memory_map: DeckMemoryMap,
) -> Result<&'image [u8]> {
    let range = firmware.payload_range();
    let payload = range
        .start
        .to_usize()
        .zip(range.end.to_usize())
        .and_then(|(start, end)| image.get(start..end))
        .ok_or_else(|| EmuError::InvalidDeck {
            reason: "its payload is outside the image".to_owned(),
        })?;
    if payload.len() > memory_map.memory_size() {
        return Err(EmuError::InvalidDeck {
            reason: format!(
                "its payload has {} bytes, and the load region {}",
                payload.len(),
                memory_map.memory_size()
            ),
        });
    }
    Ok(payload)
}

fn validate_memory_map(memory_map: DeckMemoryMap) -> Result<()> {
    let memory_size = memory_map.memory_size();
    let mmio_size = memory_map.mmio_size();
    let low_memory_size = memory_map.low_memory_size();
    let load_address = memory_map.load_address().get();
    let mmio_base = memory_map.mmio_base().get();
    if memory_size == 0 || !memory_size.is_multiple_of(PAGE_SIZE_USIZE) {
        return Err(EmuError::InvalidPlan {
            reason: format!(
                "memory size {memory_size} is not a nonzero multiple of {PAGE_SIZE_USIZE}"
            ),
        });
    }
    if mmio_size == 0 || !mmio_size.is_multiple_of(PAGE_SIZE_USIZE) {
        return Err(EmuError::InvalidPlan {
            reason: format!("MMIO size {mmio_size} is not a nonzero multiple of {PAGE_SIZE_USIZE}"),
        });
    }
    if !low_memory_size.is_multiple_of(PAGE_SIZE_USIZE) {
        return Err(EmuError::InvalidPlan {
            reason: format!(
                "low memory size {low_memory_size} is not a multiple of {PAGE_SIZE_USIZE}"
            ),
        });
    }
    if !load_address.is_multiple_of(PAGE_SIZE) {
        return Err(EmuError::InvalidPlan {
            reason: format!("load address {load_address:#x} is not page aligned"),
        });
    }
    if !mmio_base.is_multiple_of(PAGE_SIZE) {
        return Err(EmuError::InvalidPlan {
            reason: format!("MMIO base {mmio_base:#x} is not page aligned"),
        });
    }
    let memory = memory_range(memory_map)?;
    let mmio = mmio_range(memory_map)?;
    let low_end = u64::try_from(low_memory_size).map_err(|_| EmuError::InvalidPlan {
        reason: "low memory size does not fit in u64".to_owned(),
    })?;
    if memory.end > ADDRESS_SPACE_SIZE {
        return Err(EmuError::InvalidPlan {
            reason: format!(
                "memory region {:#x}..{:#x} exceeds the 32-bit address space",
                memory.start, memory.end
            ),
        });
    }
    if mmio.end > ADDRESS_SPACE_SIZE {
        return Err(EmuError::InvalidPlan {
            reason: format!(
                "MMIO region {:#x}..{:#x} exceeds the 32-bit address space",
                mmio.start, mmio.end
            ),
        });
    }
    if low_end > ADDRESS_SPACE_SIZE {
        return Err(EmuError::InvalidPlan {
            reason: format!("low memory 0..{low_end:#x} exceeds the 32-bit address space"),
        });
    }
    if low_memory_size > 0 && memory.start < low_end {
        return Err(EmuError::InvalidPlan {
            reason: format!(
                "load region {:#x} overlaps low memory 0..{low_end:#x}",
                memory.start
            ),
        });
    }
    if low_memory_size > 0 && ranges_overlap(0, low_end, mmio.start, mmio.end) {
        return Err(EmuError::InvalidPlan {
            reason: format!(
                "MMIO region {:#x}..{:#x} overlaps low memory",
                mmio.start, mmio.end
            ),
        });
    }
    if ranges_overlap(memory.start, memory.end, mmio.start, mmio.end) {
        return Err(EmuError::InvalidPlan {
            reason: format!(
                "MMIO region {:#x}..{:#x} overlaps the load region",
                mmio.start, mmio.end
            ),
        });
    }
    validate_stack(memory_map, &memory, low_end)
}

fn validate_stack(memory_map: DeckMemoryMap, memory: &Range<u64>, low_end: u64) -> Result<()> {
    let stack_top = memory_map.stack_top().get();
    let stack_alignment = u64::from(STACK_ALIGNMENT);
    if stack_top == 0 || !stack_top.is_multiple_of(stack_alignment) {
        return Err(EmuError::InvalidPlan {
            reason: format!(
                "stack top {stack_top:#x} is not a nonzero {stack_alignment}-byte aligned address"
            ),
        });
    }
    if stack_top >= ADDRESS_SPACE_SIZE {
        return Err(EmuError::InvalidPlan {
            reason: format!("stack top {stack_top:#x} exceeds the 32-bit address space"),
        });
    }
    let in_load = stack_top > memory.start && stack_top <= memory.end;
    let in_low = memory_map.low_memory_size() > 0 && stack_top <= low_end;
    if !in_load && !in_low {
        return Err(EmuError::InvalidPlan {
            reason: format!(
                "stack top {stack_top:#x} is outside the mapped regions or has no room below it"
            ),
        });
    }
    Ok(())
}

fn memory_range(memory_map: DeckMemoryMap) -> Result<Range<u64>> {
    let size = u64::try_from(memory_map.memory_size()).map_err(|_| EmuError::InvalidPlan {
        reason: "memory size does not fit in u64".to_owned(),
    })?;
    let start = memory_map.load_address().get();
    let end = start
        .checked_add(size)
        .ok_or_else(|| EmuError::InvalidPlan {
            reason: "memory region overflow".to_owned(),
        })?;
    Ok(start..end)
}

fn mmio_range(memory_map: DeckMemoryMap) -> Result<Range<u64>> {
    let size = u64::try_from(memory_map.mmio_size()).map_err(|_| EmuError::InvalidPlan {
        reason: "MMIO size does not fit in u64".to_owned(),
    })?;
    let start = memory_map.mmio_base().get();
    let end = start
        .checked_add(size)
        .ok_or_else(|| EmuError::InvalidPlan {
            reason: "MMIO region overflow".to_owned(),
        })?;
    Ok(start..end)
}

const fn ranges_overlap(start_a: u64, end_a: u64, start_b: u64, end_b: u64) -> bool {
    start_a < end_b && start_b < end_a
}

const fn cpsr_for(thumb: bool) -> u64 {
    if thumb { 0xF3 } else { 0xD3 }
}

const fn cpsr_with_thumb(cpsr: u64, thumb: bool) -> u64 {
    (cpsr & !0x20) | if thumb { 0x20 } else { 0 }
}

const fn access_kind(mem_type: MemType) -> AccessKind {
    match mem_type {
        MemType::WRITE_UNMAPPED => AccessKind::Write,
        MemType::FETCH_UNMAPPED | MemType::FETCH_PROT => AccessKind::Fetch,
        _ => AccessKind::Read,
    }
}

#[cfg(test)]
mod tests {
    use tmd750_fw::release::FirmwareVersion;
    use tmd750_fw::testing::Release;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Bytes of the payload, a multiple of the page size.
    const PAYLOAD_LEN: usize = 0x0011_0000;
    /// Where the test code begins in the payload.
    const CODE: u32 = 0x0010_0000;

    /// An image with `code` at [`CODE`], whose reset vector loads `entry`.
    fn image_with_entry(entry: u32, code: impl IntoIterator<Item = u8>) -> Vec<u8> {
        let mut section = vec![0; 0x0010_0000];
        section.extend(code);
        section.resize(PAYLOAD_LEN, 0);
        let release = Release {
            sections: [section, Vec::new(), Vec::new()],
            entry,
            ..Release::new(FirmwareVersion::V102)
        };
        release.deck_image()
    }

    /// An image linked at `base` with its reset vector pointing at `code`.
    fn build_image_at(base: u32, code: &[u32]) -> Vec<u8> {
        image_with_entry(base + CODE, code.iter().flat_map(|word| word.to_le_bytes()))
    }

    /// An image linked at zero for the probe map.
    fn build_image(code: &[u32]) -> Vec<u8> {
        build_image_at(0, code)
    }

    fn build_thumb_image(code: &[u16]) -> Vec<u8> {
        image_with_entry(CODE, code.iter().flat_map(|half| half.to_le_bytes()))
    }

    fn probe_emulator(image: &[u8]) -> Result<DeckEmulator> {
        DeckEmulator::with_options(image, DeckEmulatorOptions::new(DeckMemoryMap::probe()))
    }

    #[test]
    fn payload_loads_without_the_header_or_signature() -> TestResult {
        // mov r0, #42; b .
        let mut image = build_image_at(0xC000_0000, &[0xE3A0_002A, 0xEAFF_FFFE]);
        image.extend_from_slice(&[0xA5; 0x100]);
        let mut emulator = DeckEmulator::new(&image)?;
        assert_eq!(
            emulator.memory_map(),
            DeckMemoryMap::deck_ram(),
            "default map"
        );
        assert_eq!(
            emulator.read_memory(LOAD_ADDRESS, 4)?,
            0xE59F_F01C_u32.to_le_bytes(),
            "the vector table is at the load address"
        );
        assert_eq!(
            emulator.read_memory(GuestAddress::new(0xC000_0080), 16)?,
            b"EX-5240 Firmware",
            "marker"
        );
        assert_eq!(
            emulator.read_memory(GuestAddress::new(0xC011_0000), 0x100)?,
            [0; 0x100],
            "the signature is not loaded"
        );
        assert_eq!(emulator.current_pc()?.raw(), 0xC010_0000, "reset target");
        assert_eq!(emulator.run(1)?.registers.r0, 42, "first instruction");
        emulator.set_entry(LOAD_ADDRESS)?;
        assert_eq!(
            emulator.run(1)?.registers.pc,
            0xC010_0000,
            "the CPU loads the same address through the reset vector"
        );
        Ok(())
    }

    #[test]
    fn reset_vector_selects_the_default_entry() -> TestResult {
        let start = |reset_target: u32, options: DeckEmulatorOptions| {
            let image = image_with_entry(reset_target, []);
            DeckEmulator::with_options(&image, options)?.current_pc()
        };
        let probe = DeckEmulatorOptions::new(DeckMemoryMap::probe());
        let thumb = start(0x0010_0003, probe)?;
        assert!(thumb.is_thumb(), "bit zero selects Thumb state");
        assert_eq!(thumb.raw(), 0x0010_0003, "Thumb reset target");
        assert_eq!(
            start(0x01FF_FFFC, probe)?.raw(),
            0x01FF_FFFC,
            "last word of the load region"
        );
        for rejected in [0, 1, 0x0010_0002, 0x0200_0000, 0xC010_0000] {
            let result = start(rejected, probe);
            assert!(
                matches!(result, Err(EmuError::InvalidPlan { .. })),
                "reset target {rejected:#x}: {result:?}"
            );
        }
        let explicit = probe.with_entry(GuestAddress::new(0x0010_0000))?;
        assert_eq!(
            start(0xC010_0000, explicit)?.raw(),
            0x0010_0000,
            "an explicit entry replaces the reset target"
        );
        let result = start(0x0010_0000, probe.with_thumb(true)?);
        assert!(
            matches!(result, Err(EmuError::InvalidPlan { .. })),
            "Thumb state without an explicit entry: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn strict_policy_stops_at_first_unmapped_read() -> TestResult {
        let image = build_image(&[0xE593_2000, 0xEAFF_FFFE]);
        let mut emulator = probe_emulator(&image)?;
        assert_eq!(emulator.policy(), EmulationPolicy::Strict, "default policy");
        emulator.set_register(DeckRegister::R3, 0x3000_0000)?;
        let run = emulator.run(2)?;
        assert_eq!(run.stop, DeckStop::UnmappedAccess, "stop");
        assert_eq!(run.unmapped.len(), 1, "one access");
        let access = run.unmapped.first().ok_or("missing unmapped access")?;
        assert_eq!(
            access.address,
            GuestAddress::new(0x3000_0000),
            "access address"
        );
        assert_eq!(access.kind, AccessKind::Read, "access kind");
        assert!(run.mapped_pages.is_empty(), "no on-demand page");
        assert!(
            emulator
                .read_memory(GuestAddress::new(0x3000_0000), 4)
                .is_err(),
            "page remains unmapped"
        );
        Ok(())
    }

    #[test]
    fn strict_policy_stops_at_unmapped_fetch() -> TestResult {
        let image = build_image(&[0xEAFF_FFFE]);
        let mut emulator = probe_emulator(&image)?;
        emulator.set_register(DeckRegister::Pc, 0x3000_0000)?;
        let run = emulator.run(1)?;
        assert_eq!(run.stop, DeckStop::UnmappedAccess, "stop");
        let access = run.unmapped.first().ok_or("missing unmapped access")?;
        assert_eq!(access.kind, AccessKind::Fetch, "fetch kind");
        assert!(run.mapped_pages.is_empty(), "fetch not mapped");
        Ok(())
    }

    #[test]
    fn exploratory_policy_maps_only_data() -> TestResult {
        let image = build_image(&[0xE593_2000, 0xEAFF_FFFE]);
        let options = DeckEmulatorOptions::new(DeckMemoryMap::probe())
            .with_policy(EmulationPolicy::Exploratory);
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        emulator.set_register(DeckRegister::R3, 0x3000_0000)?;
        let run = emulator.run(2)?;
        assert_eq!(
            run.stop,
            DeckStop::InstructionLimit,
            "continues after data mapping"
        );
        assert_eq!(run.unmapped.len(), 1, "recorded access");
        assert_eq!(
            run.mapped_pages,
            vec![GuestAddress::new(0x3000_0000)],
            "mapped page"
        );
        assert_eq!(
            emulator.read_memory(GuestAddress::new(0x3000_0000), 4)?,
            vec![0_u8; 4],
            "zero page"
        );
        emulator.set_register(DeckRegister::Pc, 0x3000_0000)?;
        let run = emulator.run(1)?;
        assert_eq!(run.stop, DeckStop::UnmappedAccess, "fetch fault");
        let access = run.unmapped.first().ok_or("missing unmapped access")?;
        assert_eq!(access.kind, AccessKind::Fetch, "fetch kind");
        assert!(run.mapped_pages.is_empty(), "fetch not mapped");
        Ok(())
    }

    #[test]
    fn exploratory_policy_stops_on_unknown_fetch() -> TestResult {
        let image = build_image(&[0xEAFF_FFFE]);
        let options = DeckEmulatorOptions::new(DeckMemoryMap::probe())
            .with_policy(EmulationPolicy::Exploratory);
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        emulator.set_register(DeckRegister::Pc, 0x3000_0000)?;
        let run = emulator.run(1)?;
        assert_eq!(run.stop, DeckStop::UnmappedAccess, "rejects unknown fetch");
        assert_eq!(run.unmapped.len(), 1, "fetch recorded");
        let access = run.unmapped.first().ok_or("missing unmapped access")?;
        assert_eq!(access.kind, AccessKind::Fetch, "fetch kind");
        assert!(run.mapped_pages.is_empty(), "no invented instructions");
        Ok(())
    }

    #[test]
    fn page_limit_stops_at_first_fault() -> TestResult {
        let image = build_image(&[0xE593_2000, 0xEAFF_FFFE]);
        let limits = DeckLimits::new(2)?.with_max_on_demand_pages(0)?;
        let options = DeckEmulatorOptions::new(DeckMemoryMap::probe())
            .with_policy(EmulationPolicy::Exploratory)
            .with_limits(limits);
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        emulator.set_register(DeckRegister::R3, 0x3000_0000)?;
        let run = emulator.run(2)?;
        assert_eq!(run.stop, DeckStop::UnmappedAccess, "page limit fault");
        assert!(run.page_limit_reached, "page limit flag");
        assert!(run.mapped_pages.is_empty(), "no page mapped");
        Ok(())
    }

    #[test]
    fn mmio_event_log_is_bounded() -> TestResult {
        let image = build_image(&[0xE3A0_0001, 0xE581_0000, 0xE581_0000, 0xEAFF_FFFE]);
        let limits = DeckLimits::new(4)?.with_max_events(1);
        let options = DeckEmulatorOptions::new(DeckMemoryMap::probe())
            .with_policy(EmulationPolicy::Modeled)
            .with_limits(limits);
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        emulator.set_register(DeckRegister::R1, u32::try_from(DECK_MMIO_BASE.get())?)?;
        let run = emulator.run(3)?;
        assert_eq!(run.stop, DeckStop::InstructionLimit, "stop");
        assert_eq!(run.mmio_writes.len(), 1, "bounded event log");
        assert!(run.events_truncated, "events truncated");
        Ok(())
    }

    #[test]
    fn unmapped_access_log_is_bounded() -> TestResult {
        let image = build_image(&[0xE593_2000, 0xE594_2000, 0xEAFF_FFFE]);
        let limits = DeckLimits::new(3)?.with_max_access_log(1);
        let options = DeckEmulatorOptions::new(DeckMemoryMap::probe())
            .with_policy(EmulationPolicy::Exploratory)
            .with_limits(limits);
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        emulator.set_register(DeckRegister::R3, 0x3000_0000)?;
        emulator.set_register(DeckRegister::R4, 0x3000_1000)?;
        let run = emulator.run(3)?;
        assert_eq!(run.stop, DeckStop::InstructionLimit, "stop");
        assert_eq!(run.unmapped.len(), 1, "bounded access log");
        assert!(run.access_log_truncated, "access log truncated");
        assert_eq!(run.mapped_pages.len(), 2, "both pages mapped");
        Ok(())
    }

    #[test]
    fn entry_and_thumb_are_independent() -> TestResult {
        let image = build_thumb_image(&[0x202A, 0xE7FE]);
        let options = DeckEmulatorOptions::new(DeckMemoryMap::probe())
            .with_entry(GuestAddress::new(0x0010_0000))?
            .with_thumb(true)?;
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        assert_eq!(
            emulator.current_pc()?.address(),
            GuestAddress::new(0x0010_0000),
            "entry"
        );
        assert!(emulator.thumb()?, "thumb");
        emulator.set_thumb(false)?;
        assert_eq!(
            emulator.current_pc()?.address(),
            GuestAddress::new(0x0010_0000),
            "entry after thumb change"
        );
        assert!(!emulator.thumb()?, "arm mode");
        emulator.set_thumb(true)?;
        emulator.set_entry(GuestAddress::new(0x0010_0002))?;
        assert_eq!(
            emulator.current_pc()?.address(),
            GuestAddress::new(0x0010_0002),
            "entry after move"
        );
        assert!(emulator.thumb()?, "thumb preserved");
        emulator.set_entry(GuestAddress::new(0x0010_0000))?;
        let run = emulator.run(1)?;
        assert_eq!(run.stop, DeckStop::InstructionLimit, "thumb run");
        assert_eq!(run.registers.r0, 42, "thumb r0");
        Ok(())
    }

    #[test]
    fn custom_guest_base_loads_image_and_entry() -> TestResult {
        let image = build_image_at(0x8000_0000, &[0xE3A0_002A, 0xEAFF_FFFE]);
        let base = GuestAddress::new(0x8000_0000);
        let memory_map = DeckMemoryMap::deck_ram().with_load_address(base)?;
        let options = DeckEmulatorOptions::new(memory_map);
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        assert_eq!(
            emulator.current_pc()?.address(),
            GuestAddress::new(0x8010_0000),
            "entry from guest base"
        );
        let run = emulator.run(2)?;
        assert_eq!(run.stop, DeckStop::InstructionLimit, "stop");
        assert_eq!(run.registers.r0, 42, "r0");
        Ok(())
    }

    #[test]
    fn mmio_write_preserves_the_high_bit() -> TestResult {
        let mut state = DeckEmulatorState::new(EmulationPolicy::Modeled, DeckLimits::new(1)?);
        state.record_write(DECK_MMIO_BASE.get(), 8, i64::MIN);
        let write = state.mmio_writes.first().ok_or("missing MMIO write")?;
        assert_eq!(write.value, 1_u64 << 63, "signed callback carries raw bits");
        Ok(())
    }

    #[test]
    fn reached_zero_is_distinct_from_fault() -> TestResult {
        let image = build_image(&[0xE12F_FF1E]);
        let mut emulator = probe_emulator(&image)?;
        emulator.set_register(DeckRegister::Lr, 0)?;
        let run = emulator.run(2)?;
        assert_eq!(run.stop, DeckStop::ReachedZero, "reached zero");
        assert_eq!(run.instructions, 1, "stops before exhausting budget");
        assert_eq!(run.registers.pc, 0, "pc zero");
        for raw in [0, 1] {
            emulator.set_register(DeckRegister::Pc, raw)?;
            let stopped = emulator.run(2)?;
            assert_eq!(stopped.instructions, 0, "zero address is a sentinel");
            assert_eq!(stopped.stop, DeckStop::ReachedZero, "ARM and Thumb stop");
        }
        Ok(())
    }

    #[test]
    fn misaligned_guest_base_is_rejected() -> TestResult {
        let image = build_image_at(0x8000_0000, &[0xEAFF_FFFE]);
        let memory_map = DeckMemoryMap::probe().with_load_address(GuestAddress::new(1));
        assert!(
            matches!(memory_map, Err(EmuError::InvalidPlan { .. })),
            "misaligned load rejected"
        );
        let memory_map =
            DeckMemoryMap::deck_ram().with_load_address(GuestAddress::new(0x8000_0000))?;
        let emulator = DeckEmulator::with_options(&image, DeckEmulatorOptions::new(memory_map))?;
        assert_eq!(
            emulator.memory_map().load_address(),
            GuestAddress::new(0x8000_0000),
            "valid custom map accepted"
        );
        Ok(())
    }

    #[test]
    fn entry_zero_is_rejected() -> TestResult {
        let image = build_image(&[0xEAFF_FFFE]);
        let options =
            DeckEmulatorOptions::new(DeckMemoryMap::probe()).with_entry(GuestAddress::new(0));
        assert!(
            matches!(options, Err(EmuError::InvalidPlan { .. })),
            "zero entry rejected: {options:?}"
        );
        let mut emulator = probe_emulator(&image)?;
        assert!(
            emulator.set_entry(GuestAddress::new(0)).is_err(),
            "zero set_entry rejected"
        );
        emulator.set_register(DeckRegister::Pc, 0)?;
        assert_eq!(
            emulator.current_pc()?.address(),
            GuestAddress::new(0),
            "zero current PC"
        );
        Ok(())
    }

    #[test]
    fn explicit_out_of_map_entry_faults() -> TestResult {
        let image = build_image(&[0xEAFF_FFFE]);
        let options = DeckEmulatorOptions::new(DeckMemoryMap::probe())
            .with_entry(GuestAddress::new(0x3000_0000))?;
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        let run = emulator.run(1)?;
        assert_eq!(
            run.stop,
            DeckStop::UnmappedAccess,
            "out-of-map entry faults"
        );
        let fault = run.fault.ok_or("missing fault")?;
        assert_eq!(
            fault.address,
            GuestAddress::new(0x3000_0000),
            "fault address"
        );
        assert_eq!(fault.kind, AccessKind::Fetch, "fault kind");
        Ok(())
    }

    #[test]
    fn register_pc_and_sp_validation() -> TestResult {
        let image = build_image(&[0xEAFF_FFFE]);
        let mut emulator = probe_emulator(&image)?;
        assert!(
            emulator
                .set_register(DeckRegister::Pc, 0x0010_0002)
                .is_err(),
            "unaligned ARM PC rejected"
        );
        emulator.set_register(DeckRegister::Pc, 0x0010_0001)?;
        assert!(emulator.thumb()?, "thumb bit selected");
        assert_eq!(
            emulator.current_pc()?.raw(),
            0x0010_0001,
            "raw PC with thumb bit"
        );
        assert!(
            emulator.set_register(DeckRegister::Sp, 3).is_err(),
            "unaligned SP rejected"
        );
        assert!(
            emulator.set_register(DeckRegister::Sp, 0).is_err(),
            "zero SP rejected"
        );
        assert!(
            emulator
                .set_register(DeckRegister::Sp, 0x3000_0000)
                .is_err(),
            "unmapped stack rejected"
        );
        let cpsr = emulator.register(DeckRegister::Cpsr)?;
        emulator.set_register(DeckRegister::Cpsr, cpsr & !0x20)?;
        assert!(!emulator.thumb()?, "CPSR selects ARM");
        emulator.set_register(DeckRegister::Pc, 0x0010_0003)?;
        assert!(
            emulator
                .set_register(DeckRegister::Cpsr, cpsr & !0x20)
                .is_err(),
            "halfword PC cannot switch to ARM"
        );
        assert!(emulator.thumb()?, "invalid CPSR leaves Thumb active");
        emulator.set_register(DeckRegister::Sp, 0x1000)?;
        assert_eq!(emulator.register(DeckRegister::Sp)?, 0x1000, "SP value");
        Ok(())
    }

    fn run_single_store(
        instruction: u32,
        address: u64,
    ) -> Result<DeckRun, Box<dyn std::error::Error>> {
        let image = build_image(&[instruction, 0xEAFF_FFFE]);
        let options = DeckEmulatorOptions::new(DeckMemoryMap::probe())
            .with_policy(EmulationPolicy::Exploratory);
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        emulator.set_register(DeckRegister::R1, u32::try_from(address)?)?;
        Ok(emulator.run(1)?)
    }

    #[test]
    fn mmio_window_endpoint_classification() -> TestResult {
        let base = DECK_MMIO_BASE.get();
        let end = base + u64::try_from(DECK_MMIO_SIZE)?;
        let before = run_single_store(0xE5C1_0000, base - 1)?;
        assert!(before.mmio_writes.is_empty(), "base minus one not MMIO");
        let before_access = before.unmapped.first().ok_or("missing before access")?;
        assert_eq!(
            before_access.address,
            GuestAddress::new(base - 1),
            "base minus one access"
        );
        let at_base = run_single_store(0xE581_0000, base)?;
        assert_eq!(at_base.mmio_writes.len(), 1, "base logged");
        let base_write = at_base.mmio_writes.first().ok_or("missing base write")?;
        assert_eq!(base_write.address, GuestAddress::new(base), "base address");
        assert_eq!(base_write.size, 4, "base size");
        let last = run_single_store(0xE581_0000, end - 4)?;
        assert_eq!(last.mmio_writes.len(), 1, "last aligned store logged");
        let last_write = last.mmio_writes.first().ok_or("missing last write")?;
        assert_eq!(
            last_write.address,
            GuestAddress::new(end - 4),
            "last aligned address"
        );
        let at_end = run_single_store(0xE5C1_0000, end)?;
        assert!(at_end.mmio_writes.is_empty(), "end not MMIO");
        let end_access = at_end.unmapped.first().ok_or("missing end access")?;
        assert_eq!(
            end_access.address,
            GuestAddress::new(end),
            "end access address"
        );
        // STRD r0, r1, [r1] writes two words across the boundary.
        let spanning = run_single_store(0xE1C1_00F0, end - 4)?;
        assert!(
            spanning
                .mmio_writes
                .iter()
                .all(|write| write.address.get() < end),
            "no MMIO write starts at or past end"
        );
        assert!(
            spanning
                .mmio_writes
                .iter()
                .any(|write| write.address.get() == end - 4),
            "spanning write starts inside the window"
        );
        Ok(())
    }

    #[test]
    fn limits_ceiling_and_budget() -> TestResult {
        let excessive = DeckLimits::new(1)?.with_max_on_demand_pages(MAX_ON_DEMAND_PAGES + 1);
        assert!(
            matches!(excessive, Err(EmuError::InvalidPlan { .. })),
            "reject too many regions before invoking the backend"
        );
        let image = build_image(&[0xEAFF_FFFE]);
        let limits = DeckLimits::new(1)?
            .with_max_events(16)
            .with_max_access_log(16)
            .with_max_on_demand_pages(16)?;
        assert_eq!(limits.max_instructions(), 1, "instruction ceiling accessor");
        assert_eq!(limits.max_events(), 16, "event limit accessor");
        assert_eq!(limits.max_access_log(), 16, "access log limit accessor");
        assert_eq!(limits.max_on_demand_pages(), 16, "page limit accessor");
        let options = DeckEmulatorOptions::new(DeckMemoryMap::probe()).with_limits(limits);
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        let run = emulator.run(4)?;
        assert_eq!(run.instructions, 1, "ceiling caps explicit request");
        assert_eq!(run.instruction_budget, 1, "effective budget");
        assert_eq!(run.stop, DeckStop::InstructionLimit, "stop at ceiling");
        let run = emulator.run(0)?;
        assert_eq!(run.instructions, 1, "zero uses ceiling");
        assert_eq!(run.instruction_budget, 1, "zero request budget");
        let run = emulator.run(usize::MAX)?;
        assert_eq!(run.instructions, 1, "large request capped");
        assert_eq!(run.instruction_budget, 1, "large request budget");
        let run = emulator.run_with_limits(DeckLimits::new(2)?)?;
        assert_eq!(run.instructions, 2, "new ceiling");
        assert_eq!(run.instruction_budget, 2, "new budget");
        emulator.set_limits(DeckLimits::new(3)?);
        assert_eq!(
            emulator.limits().max_instructions(),
            3,
            "setter updates limits"
        );
        let run = emulator.run(0)?;
        assert_eq!(run.instruction_budget, 3, "setter updates run ceiling");
        assert!(
            DeckLimits::new(0).is_err(),
            "zero ceiling rejected by constructor"
        );
        assert!(
            limits
                .with_max_on_demand_pages(MAX_ON_DEMAND_PAGES + 1)
                .is_err(),
            "excessive mapping limit rejected"
        );
        Ok(())
    }

    #[test]
    fn limits_exact_boundaries() -> TestResult {
        let default = DeckLimits::default();
        assert_eq!(
            default.max_instructions(),
            DEFAULT_PROBE_INSTRUCTIONS,
            "default ceiling"
        );
        assert_eq!(default.max_events(), DEFAULT_MAX_EVENTS, "default events");
        assert_eq!(
            default.max_access_log(),
            DEFAULT_MAX_ACCESS_LOG,
            "default access log"
        );
        assert_eq!(
            default.max_on_demand_pages(),
            MAX_ON_DEMAND_PAGES,
            "default pages"
        );
        let smallest = DeckLimits::new(1)?
            .with_max_events(0)
            .with_max_access_log(0)
            .with_max_on_demand_pages(0)?;
        assert_eq!(smallest.max_instructions(), 1, "minimum ceiling");
        assert_eq!(smallest.max_events(), 0, "zero event limit allowed");
        assert_eq!(smallest.max_access_log(), 0, "zero access log allowed");
        assert_eq!(smallest.max_on_demand_pages(), 0, "zero page limit allowed");
        let largest = DeckLimits::new(usize::MAX)?
            .with_max_events(usize::MAX)
            .with_max_access_log(usize::MAX)
            .with_max_on_demand_pages(MAX_ON_DEMAND_PAGES)?;
        assert_eq!(largest.max_instructions(), usize::MAX, "maximum ceiling");
        assert_eq!(largest.max_events(), usize::MAX, "maximum events");
        assert_eq!(largest.max_access_log(), usize::MAX, "maximum access log");
        assert_eq!(
            largest.max_on_demand_pages(),
            MAX_ON_DEMAND_PAGES,
            "maximum pages"
        );
        assert!(DeckLimits::new(0).is_err(), "zero ceiling rejected");
        assert!(
            smallest
                .with_max_on_demand_pages(MAX_ON_DEMAND_PAGES + 1)
                .is_err(),
            "page limit one past maximum rejected"
        );
        Ok(())
    }

    #[test]
    fn the_payload_must_be_whole_and_fit_into_the_load_region() -> TestResult {
        let mut image = build_image(&[0xEAFF_FFFE]);
        image.extend_from_slice(&[0xA5; 0x100]);
        let load = |memory_size| {
            DeckMemoryMap::new(DeckMemoryLayout {
                memory_size,
                stack_top: GuestAddress::new(CODE.into()),
                ..DeckMemoryMap::probe().layout()
            })
            .map(DeckEmulatorOptions::new)
            .and_then(|options| DeckEmulator::with_options(&image, options))
        };
        assert!(
            load(PAYLOAD_LEN).is_ok(),
            "the header and signature need no room in the load region"
        );
        let result = load(PAYLOAD_LEN - PAGE_SIZE_USIZE);
        assert!(
            matches!(&result, Err(EmuError::InvalidDeck { reason })
                if reason == "its payload has 1114112 bytes, and the load region 1110016"),
            "a payload larger than the load region: {result:?}"
        );
        let short = image.get(..PAYLOAD_LEN).ok_or("short image")?;
        let result = probe_emulator(short);
        assert!(
            matches!(
                result,
                Err(EmuError::Image(tmd750_fw::Error::InvalidDeck { .. }))
            ),
            "an image without the end of its payload: {result:?}"
        );
        Ok(())
    }

    fn custom_map(
        load_address: u64,
        memory_size: usize,
        low_memory_size: usize,
        stack_top: u64,
        mmio_base: u64,
        mmio_size: usize,
    ) -> Result<DeckMemoryMap, EmuError> {
        DeckMemoryMap::new(DeckMemoryLayout {
            cpu: DeckCpu::CortexA7,
            load_address: GuestAddress::new(load_address),
            memory_size,
            low_memory_size,
            stack_top: GuestAddress::new(stack_top),
            mmio_base: GuestAddress::new(mmio_base),
            mmio_size,
        })
    }

    #[test]
    fn memory_map_bounds_and_stack() -> TestResult {
        let valid = custom_map(0xFFFF_E000, 0x1000, 0, 0xFFFF_F000, 0x4000_0000, 0x1000)?;
        assert_eq!(
            valid.load_address(),
            GuestAddress::new(0xFFFF_E000),
            "load address"
        );
        assert_eq!(valid.memory_size(), 0x1000, "memory size");
        assert_eq!(valid.low_memory_size(), 0, "low memory size");
        assert_eq!(
            valid.stack_top(),
            GuestAddress::new(0xFFFF_F000),
            "stack top"
        );
        assert_eq!(
            valid.mmio_base(),
            GuestAddress::new(0x4000_0000),
            "MMIO base"
        );
        assert_eq!(valid.mmio_size(), 0x1000, "MMIO size");
        assert!(
            custom_map(0xFFFF_E000, 0x1000, 0, 0, 0x4000_0000, 0x1000).is_err(),
            "zero stack top"
        );
        assert!(
            custom_map(0xFFFF_E000, 0x1000, 0, 0xFFFF_E002, 0x4000_0000, 0x1000).is_err(),
            "unaligned stack top"
        );
        assert!(
            custom_map(0xFFFF_E000, 0x1000, 0, 0xFFFF_E000, 0x4000_0000, 0x1000).is_err(),
            "stack top at region start has no room below"
        );
        assert!(
            custom_map(0xFFFF_F000, 0x2000, 0, 0xFFFF_F000, 0x4000_0000, 0x1000).is_err(),
            "memory region exceeds 32 bits"
        );
        assert!(
            custom_map(0xFFFF_E000, 0x1000, 0, 0xFFFF_F000, 0xFFFF_F000, 0x2000).is_err(),
            "MMIO region exceeds 32 bits"
        );
        assert!(
            custom_map(0xFFFF_E000, 0x1000, 0, 0x1_0000_0000, 0x4000_0000, 0x1000).is_err(),
            "stack top exceeds 32 bits"
        );
        Ok(())
    }

    #[test]
    fn memory_map_exact_boundaries() -> TestResult {
        let memory_top = custom_map(0xFFFF_E000, 0x2000, 0, 0xFFFF_F000, 0x4000_0000, 0x1000)?;
        assert_eq!(
            memory_top.memory_size(),
            0x2000,
            "memory ends at 32-bit boundary"
        );
        assert!(
            custom_map(0xFFFF_E000, 0x3000, 0, 0xFFFF_F000, 0x4000_0000, 0x1000).is_err(),
            "memory one page past 32-bit boundary rejected"
        );
        let window_top = custom_map(0xFFFF_E000, 0x1000, 0, 0xFFFF_F000, 0xFFFF_F000, 0x1000)?;
        assert_eq!(
            window_top.mmio_base(),
            GuestAddress::new(0xFFFF_F000),
            "MMIO base at boundary"
        );
        assert!(
            custom_map(0xFFFF_E000, 0x1000, 0, 0xFFFF_F000, 0xFFFF_F000, 0x2000).is_err(),
            "MMIO one page past 32-bit boundary rejected"
        );
        let adjacent = custom_map(0x1000, 0x1000, 0x1000, 0x2000, 0x2000, 0x1000)?;
        assert_eq!(
            adjacent.low_memory_size(),
            0x1000,
            "low memory adjacent to load"
        );
        assert_eq!(
            adjacent.mmio_base(),
            GuestAddress::new(0x2000),
            "MMIO adjacent to load"
        );
        let low_stack = custom_map(0x2000, 0x1000, 0x1000, 0x1000, 0x3000, 0x1000)?;
        assert_eq!(
            low_stack.stack_top(),
            GuestAddress::new(0x1000),
            "stack top at low memory end"
        );
        assert!(
            custom_map(0x2000, 0x1000, 0x1000, 0x1004, 0x3000, 0x1000).is_err(),
            "stack top between low memory and load rejected"
        );
        assert!(
            custom_map(0x1000, 0x1000, 0x2000, 0x2000, 0x4000, 0x1000).is_err(),
            "load region overlapping low memory rejected"
        );
        assert!(
            custom_map(0x1000, 0x1000, 0, 0x2000, 0x1000, 0x1000).is_err(),
            "MMIO overlapping load rejected"
        );
        assert!(
            custom_map(0x3000, 0x1000, 0x2000, 0x4000, 0x1000, 0x1000).is_err(),
            "MMIO overlapping low memory rejected"
        );
        Ok(())
    }

    #[test]
    fn memory_map_rejects_alignment_sizes_and_overflow() -> TestResult {
        let valid = custom_map(0x1000, 0x1000, 0, 0x2000, 0x4000, 0x1000)?;
        assert_eq!(valid.memory_size(), 0x1000, "one mapped page");
        assert!(
            custom_map(0x1001, 0x1000, 0, 0x2000, 0x4000, 0x1000).is_err(),
            "misaligned load address rejected"
        );
        assert!(
            custom_map(0x1000, 0x1000, 0, 0x2000, 0x4001, 0x1000).is_err(),
            "misaligned MMIO base rejected"
        );
        assert!(
            custom_map(0x1000, 0x1001, 0, 0x2000, 0x4000, 0x1000).is_err(),
            "non-page memory size rejected"
        );
        assert!(
            custom_map(0x1000, 0x1000, 0, 0x2000, 0x4000, 0x1001).is_err(),
            "non-page MMIO size rejected"
        );
        assert!(
            custom_map(0x1000, 0x1000, 0x1, 0x2000, 0x4000, 0x1000).is_err(),
            "non-page low memory size rejected"
        );
        assert!(
            custom_map(0x1000, 0, 0, 0x2000, 0x4000, 0x1000).is_err(),
            "zero memory size rejected"
        );
        assert!(
            custom_map(0x1000, 0x1000, 0, 0x2000, 0x4000, 0).is_err(),
            "zero MMIO size rejected"
        );
        assert!(
            custom_map(
                0xFFFF_FFFF_FFFF_F000,
                0x2000,
                0,
                0xFFFF_FFFF_FFFF_F004,
                0x4000_0000,
                0x1000,
            )
            .is_err(),
            "memory region overflow rejected"
        );
        assert!(
            custom_map(0x1000, 0x1000, 0, 0x2000, 0xFFFF_FFFF_FFFF_F000, 0x2000,).is_err(),
            "MMIO region overflow rejected"
        );
        assert!(
            custom_map(
                0x1000,
                0x1000,
                usize::MAX & !(PAGE_SIZE_USIZE - 1),
                0x2000,
                0x4000_0000,
                0x1000,
            )
            .is_err(),
            "low memory exceeding 32 bits rejected"
        );
        Ok(())
    }

    #[test]
    fn memory_map_presets_and_checked_setters() -> TestResult {
        let probe = DeckMemoryMap::probe();
        assert_eq!(probe.cpu(), DeckCpu::CortexA7, "probe CPU");
        assert_eq!(
            probe.load_address(),
            GuestAddress::new(0),
            "probe load address"
        );
        assert_eq!(probe.memory_size(), DECK_MEMORY_SIZE, "probe memory size");
        assert_eq!(probe.low_memory_size(), 0, "probe low memory size");
        assert_eq!(probe.stack_top(), DECK_STACK_TOP, "probe stack top");
        assert_eq!(probe.mmio_base(), DECK_MMIO_BASE, "probe MMIO base");
        assert_eq!(probe.mmio_size(), DECK_MMIO_SIZE, "probe MMIO size");
        validate_memory_map(probe)?;
        let deck_ram = DeckMemoryMap::deck_ram();
        assert_eq!(deck_ram.cpu(), DeckCpu::Arm926, "deck RAM CPU");
        assert_eq!(
            deck_ram.load_address(),
            LOAD_ADDRESS,
            "deck RAM load address"
        );
        assert_eq!(
            deck_ram.memory_size(),
            DECK_RAM_SIZE,
            "deck RAM memory size"
        );
        assert_eq!(
            deck_ram.low_memory_size(),
            DECK_LOW_MEMORY_SIZE,
            "deck RAM low memory size"
        );
        assert_eq!(
            deck_ram.stack_top(),
            DECK_RAM_STACK_TOP,
            "deck RAM stack top"
        );
        assert_eq!(deck_ram.mmio_base(), DECK_MMIO_BASE, "deck RAM MMIO base");
        assert_eq!(deck_ram.mmio_size(), DECK_MMIO_SIZE, "deck RAM MMIO size");
        validate_memory_map(deck_ram)?;
        let relocated = deck_ram.with_load_address(GuestAddress::new(0x8000_0000))?;
        assert_eq!(
            relocated.load_address(),
            GuestAddress::new(0x8000_0000),
            "moved load address"
        );
        assert!(
            deck_ram.with_load_address(GuestAddress::new(1)).is_err(),
            "misaligned load address rejected by setter"
        );
        assert!(
            probe
                .with_load_address(GuestAddress::new(0x8000_0000))
                .is_err(),
            "load address move leaving stack outside rejected by setter"
        );
        let stack_map = probe.with_stack_top(GuestAddress::new(0x0010_0000))?;
        assert_eq!(
            stack_map.stack_top(),
            GuestAddress::new(0x0010_0000),
            "moved stack top"
        );
        assert!(
            probe.with_stack_top(GuestAddress::new(0)).is_err(),
            "zero stack top rejected by setter"
        );
        assert!(
            probe
                .with_stack_top(GuestAddress::new(0x0300_0000))
                .is_err(),
            "stack top outside mapped regions rejected by setter"
        );
        let mmio_map = probe.with_mmio_base(GuestAddress::new(0x5000_0000))?;
        assert_eq!(
            mmio_map.mmio_base(),
            GuestAddress::new(0x5000_0000),
            "moved MMIO base"
        );
        assert!(
            probe.with_mmio_base(GuestAddress::new(1)).is_err(),
            "misaligned MMIO base rejected by setter"
        );
        assert!(
            probe
                .with_mmio_base(GuestAddress::new(0x0010_0000))
                .is_err(),
            "MMIO base overlapping load rejected by setter"
        );
        Ok(())
    }

    #[test]
    fn options_reject_invalid_entry_and_thumb() -> TestResult {
        let base = DeckEmulatorOptions::new(DeckMemoryMap::probe());
        assert_eq!(
            DeckEmulatorOptions::default(),
            DeckEmulatorOptions::new(DeckMemoryMap::deck_ram()),
            "default options use the deck RAM map"
        );
        assert_eq!(
            base.memory_map(),
            DeckMemoryMap::probe(),
            "options memory map"
        );
        assert_eq!(base.policy(), EmulationPolicy::Strict, "default policy");
        assert_eq!(base.limits(), DeckLimits::default(), "default limits");
        assert_eq!(base.entry(), None, "default entry");
        assert!(!base.thumb(), "default thumb");
        assert!(
            base.with_entry(GuestAddress::new(0)).is_err(),
            "zero entry rejected"
        );
        assert!(
            base.with_entry(GuestAddress::new(0x0010_0002)).is_err(),
            "unaligned ARM entry rejected"
        );
        assert!(
            base.with_entry(GuestAddress::new(0x1_0010_0000)).is_err(),
            "entry beyond 32 bits rejected"
        );
        let selected = base.with_thumb(true)?;
        assert!(selected.thumb(), "thumb selected");
        let thumb_entry = selected.with_entry(GuestAddress::new(0x0010_0002))?;
        assert_eq!(
            thumb_entry.entry(),
            Some(GuestAddress::new(0x0010_0002)),
            "thumb entry"
        );
        assert!(
            thumb_entry.with_thumb(false).is_err(),
            "Thumb-only entry cannot switch to ARM"
        );
        let arm_entry = base.with_entry(GuestAddress::new(0x0010_0000))?;
        assert!(
            arm_entry.with_thumb(true).is_ok(),
            "ARM-aligned entry is also valid for Thumb"
        );
        let limited = base.with_limits(
            DeckLimits::new(5)?
                .with_max_events(6)
                .with_max_access_log(7)
                .with_max_on_demand_pages(8)?,
        );
        assert_eq!(limited.limits().max_instructions(), 5, "limits setter");
        let exploratory = base.with_policy(EmulationPolicy::Exploratory);
        assert_eq!(
            exploratory.policy(),
            EmulationPolicy::Exploratory,
            "policy setter"
        );
        Ok(())
    }

    #[test]
    fn failed_register_updates_preserve_state() -> TestResult {
        let image = build_thumb_image(&[0x202A, 0xE7FE]);
        let options = DeckEmulatorOptions::new(DeckMemoryMap::probe())
            .with_thumb(true)?
            .with_entry(GuestAddress::new(0x0010_0002))?;
        let mut emulator = DeckEmulator::with_options(&image, options)?;
        let before = emulator.current_pc()?;
        assert!(
            emulator.set_thumb(false).is_err(),
            "misaligned ARM switch rejected"
        );
        assert_eq!(
            emulator.current_pc()?,
            before,
            "PC unchanged after failed thumb switch"
        );
        assert!(emulator.thumb()?, "thumb state unchanged");
        assert!(
            emulator.set_entry(GuestAddress::new(0)).is_err(),
            "zero entry rejected"
        );
        assert_eq!(
            emulator.current_pc()?,
            before,
            "PC unchanged after failed entry"
        );
        assert!(
            emulator
                .set_register(DeckRegister::Pc, 0x0010_0002)
                .is_err(),
            "unaligned ARM PC rejected"
        );
        assert_eq!(
            emulator.current_pc()?,
            before,
            "PC unchanged after failed PC write"
        );
        Ok(())
    }
}
