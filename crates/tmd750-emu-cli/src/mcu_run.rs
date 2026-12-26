//! The `mcu-run` subcommand: a piece of the main unit's program on a processor
//! with memory and nothing else.

use std::error::Error;

use clap::{Args, ValueEnum};
use cli_console::aprintln;
use cli_console::variables::EnvFile;
use tmd750_emu::mcu_emulator::{
    DEFAULT_PROBE_INSTRUCTIONS, DeckEmulator, DeckEmulatorOptions, DeckLimits, DeckMemoryMap,
    DeckRegister, DeckRun, DeckStop, EmulationPolicy,
};
use tmd750_fw::mcu::{DeckFirmware, GuestAddress};
use tmd750_fw::release::{FirmwareFile, Part};

use crate::firmware::FirmwareArgs;

/// Number of accesses and of writes that are printed.
const DISPLAY_LIMIT: usize = 16;

/// Arguments of `mcu-run`.
#[derive(Debug, Args)]
pub(crate) struct McuRunArgs {
    #[command(flatten)]
    firmware: FirmwareArgs,
    /// Number of instructions to run, at least 1.
    #[arg(
        long,
        value_name = "NUMBER",
        default_value_t = DEFAULT_PROBE_INSTRUCTIONS,
        value_parser = parse_positive_usize
    )]
    instructions: usize,
    /// Address to start at, in hexadecimal digits with or without 0x. It is a
    /// multiple of four, or with --thumb of two, and not zero. Without it, the
    /// run starts at the address in the reset vector.
    #[arg(long, value_name = "ADDRESS", value_parser = parse_u32_hex)]
    entry: Option<u32>,
    /// The code at --entry is Thumb.
    #[arg(long, requires = "entry")]
    thumb: bool,
    /// What happens at an address without memory.
    #[arg(long, value_enum, default_value_t = PolicyArg::Strict)]
    policy: PolicyArg,
    /// Put the image at address zero, in 32 MiB of memory with a Cortex-A7.
    /// Without this option there are 64 MiB and the processor of the radio. The
    /// image of a release needs --entry with this option.
    #[arg(long)]
    probe: bool,
    /// The stack pointer at the start, in hexadecimal digits with or without 0x.
    /// It is a multiple of four, and there is memory below it.
    #[arg(long, value_name = "ADDRESS", value_parser = parse_u32_hex)]
    sp: Option<u32>,
}

/// What `mcu-run` does at an address without memory.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum PolicyArg {
    /// The run stops.
    Strict,
    /// The run stops, but there is a register window: 1 MiB at 0x40000000 that
    /// records what is written to it.
    Modeled,
    /// There is a register window, and elsewhere a page of 4 KiB full of zeros is
    /// added, up to 256 of them. The run stops if the program goes there.
    Exploratory,
}

fn parse_u32_hex(text: &str) -> Result<u32, String> {
    let trimmed = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u32::from_str_radix(trimmed, 16).map_err(|error| error.to_string())
}

fn parse_positive_usize(text: &str) -> Result<usize, String> {
    let value = text.parse::<usize>().map_err(|error| error.to_string())?;
    if value == 0 {
        return Err("instruction budget must be nonzero".to_owned());
    }
    Ok(value)
}

/// Run the piece and print what it did. A run that stops early or that does not
/// record everything is an error.
pub(crate) fn run(args: &McuRunArgs, env: &EnvFile) -> Result<(), Box<dyn Error + Send + Sync>> {
    let file = args.firmware.open(env)?;
    let image = file.read_part(Part::Deck)?;
    let deck = DeckFirmware::parse(&image)?;
    let map = if args.probe {
        DeckMemoryMap::probe()
    } else {
        DeckMemoryMap::deck_ram()
    };
    let policy = match args.policy {
        PolicyArg::Strict => EmulationPolicy::Strict,
        PolicyArg::Modeled => EmulationPolicy::Modeled,
        PolicyArg::Exploratory => EmulationPolicy::Exploratory,
    };
    let mut options = DeckEmulatorOptions::new(map)
        .with_policy(policy)
        .with_limits(DeckLimits::new(args.instructions)?)
        .with_thumb(args.thumb)?;
    if let Some(entry) = args.entry {
        options = options.with_entry(GuestAddress::new(u64::from(entry)))?;
    }
    let mut emulator = DeckEmulator::with_options(&image, options)?;
    if let Some(sp) = args.sp {
        emulator.set_register(DeckRegister::Sp, sp)?;
    }
    print_start(&map, policy, &file, &deck);
    let run = emulator.run(args.instructions)?;
    print_run(&run);
    let incomplete = run.stop != DeckStop::InstructionLimit
        || run.events_truncated
        || run.access_log_truncated
        || run.page_limit_reached;
    if incomplete {
        return Err(format!(
            "the run is incomplete: it stopped at {:#010x} ({}), events_truncated={}, \
             access_log_truncated={}, page_limit_reached={}",
            run.registers.pc,
            run.stop,
            run.events_truncated,
            run.access_log_truncated,
            run.page_limit_reached
        )
        .into());
    }
    Ok(())
}

/// Print the memory and what is in it at the start.
fn print_start(
    map: &DeckMemoryMap,
    policy: EmulationPolicy,
    file: &FirmwareFile,
    deck: &DeckFirmware,
) {
    let base = map.load_address().get();
    aprintln!(
        "memory map: load {base:#010x}, memory {:#x}, low {:#x}, stack {:#010x}, mmio base {:#010x}, mmio size {:#x}",
        map.memory_size(),
        map.low_memory_size(),
        map.stack_top().get(),
        map.mmio_base().get(),
        map.mmio_size()
    );
    aprintln!("policy: {policy}");
    let payload = deck.payload_range();
    let length = payload.end.get() - payload.start.get();
    let image = file.range(Part::Deck).map_or(0, |range| range.start);
    aprintln!(
        "loaded payload: {} offset {:#x}, length {length:#x}, guest base {base:#010x}",
        file.kind(),
        image + payload.start.get()
    );
    let size = |bytes| u64::try_from(bytes).unwrap_or(u64::MAX);
    for zeros in [
        0..size(map.low_memory_size()),
        base + length..base + size(map.memory_size()),
    ] {
        if !zeros.is_empty() {
            aprintln!(
                "zero-filled range: {:#010x}..{:#010x}",
                zeros.start,
                zeros.end
            );
        }
    }
}

fn print_run(run: &DeckRun) {
    aprintln!("stop: {}", run.stop);
    aprintln!("instructions: {}", run.instructions);
    aprintln!("pc: {:#010x}", run.registers.pc);
    aprintln!("sp: {:#010x}", run.registers.sp);
    aprintln!("lr: {:#010x}", run.registers.lr);
    aprintln!("r0: {:#010x}", run.registers.r0);
    aprintln!("r1: {:#010x}", run.registers.r1);
    aprintln!("r2: {:#010x}", run.registers.r2);
    aprintln!("r3: {:#010x}", run.registers.r3);
    match run.fault {
        Some(access) => aprintln!(
            "fault: {:#010x} size {} {}",
            access.address.get(),
            access.size,
            access.kind
        ),
        None => aprintln!("fault: none"),
    }
    let displayed_unmapped = run.unmapped.len().min(DISPLAY_LIMIT);
    aprintln!(
        "unmapped accesses: {} retained, {displayed_unmapped} displayed",
        run.unmapped.len()
    );
    for access in run.unmapped.iter().take(DISPLAY_LIMIT) {
        aprintln!(
            "  {:#010x} size {} {}",
            access.address.get(),
            access.size,
            access.kind
        );
    }
    aprintln!("access log truncated: {}", run.access_log_truncated);
    let displayed_writes = run.mmio_writes.len().min(DISPLAY_LIMIT);
    aprintln!(
        "mmio writes: {} retained, {displayed_writes} displayed",
        run.mmio_writes.len()
    );
    for write in run.mmio_writes.iter().take(DISPLAY_LIMIT) {
        aprintln!(
            "  {:#010x} size {} value {:#x}",
            write.address.get(),
            write.size,
            write.value
        );
    }
    aprintln!("events truncated: {}", run.events_truncated);
    aprintln!("mapped pages this run: {}", run.mapped_pages.len());
    aprintln!("mapped pages total: {}", run.total_mapped_pages);
    aprintln!("page limit reached: {}", run.page_limit_reached);
}
