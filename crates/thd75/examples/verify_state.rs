//! Reads the working memory (DDR) or the lower flash memory (low NOR) of a
//! radio with a modified firmware, and finds the addresses that change with a
//! setting.
//!
//! It needs a modified V1.03 firmware in which the `GM` command reads memory
//! and which reports its version as `1.03`. The program checks this first and
//! stops with an error on any other radio. It needs the radio on USB and writes
//! nothing.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example verify_state -- probe    ddr|low-nor PORT
//! cargo run -p kenwood-thd75 --example verify_state -- dump     ddr|low-nor PORT OFFSET LENGTH
//! cargo run -p kenwood-thd75 --example verify_state -- discover ddr PORT OFFSET LENGTH
//! cargo run -p kenwood-thd75 --example verify_state -- scan     ddr PORT OFFSET LENGTH
//! cargo run -p kenwood-thd75 --example verify_state -- hunt     ddr PORT OFFSET LENGTH
//! ```
//!
//! OFFSET is hexadecimal without `0x`, LENGTH is decimal.
//!
//! | Mode | What it does |
//! | --- | --- |
//! | `probe`, `qualify` | the check alone |
//! | `dump` | prints the bytes |
//! | `discover` | reads, waits while you change one setting, reads again and prints each changed byte |
//! | `scan` | the same, but joins changed bytes that follow each other; for a large area such as the screen memory |
//! | `hunt` | the same with only 16 bytes every 4 KiB, to find a large area in a wide range before you `scan` it |

// `unused_crate_dependencies` wants a use of every dependency.
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
use cli_console as _;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_card as _;
use kenwood_schema as _;
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use nmea_codec as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use std::io::{BufRead, Write};
use std::path::Path;

use kenwood_thd75::Radio;
use kenwood_thd75::radio::memory_read::MemoryReader;
use kenwood_thd75::transport::SerialTransport;
use kenwood_thd75::types::{MemoryReadOffset, MemoryReadTarget, ReadLen};
use kenwood_thd75::verify::{ByteChange, OffsetMapping, RuntimeOffsetMap};

type Failure = Box<dyn std::error::Error>;

/// Bytes shown per hexdump line.
const DUMP_WIDTH: usize = 16;

#[derive(Debug, Clone, Copy)]
enum Operation {
    Qualify,
    Dump {
        offset: MemoryReadOffset,
        raw_offset: u32,
        len: u32,
    },
    Discover {
        offset: MemoryReadOffset,
        len: u32,
        coalesced: bool,
    },
    Hunt {
        offset: MemoryReadOffset,
        len: u32,
    },
}

#[derive(Debug)]
struct Invocation {
    target: MemoryReadTarget,
    port: String,
    operation: Operation,
}

fn usage() -> String {
    concat!(
        "usage:\n",
        "  verify_state probe    <ddr|low-nor> <port>\n",
        "  verify_state qualify  <ddr|low-nor> <port>\n",
        "  verify_state dump     <ddr|low-nor> <port> <offset-hex> <len-dec>\n",
        "  verify_state discover ddr           <port> <offset-hex> <len-dec>\n",
        "  verify_state scan     ddr           <port> <offset-hex> <len-dec>\n",
        "  verify_state hunt     ddr           <port> <offset-hex> <len-dec>\n",
    )
    .to_owned()
}

/// Prints offset, hexadecimal and ASCII, 16 bytes per line.
fn hexdump(base: u32, data: &[u8]) {
    for (row, chunk) in data.chunks(DUMP_WIDTH).enumerate() {
        let addr = base as usize + row * DUMP_WIDTH;
        let hex: String = chunk
            .iter()
            .map(|b| format!("{b:02X} "))
            .collect::<Vec<_>>()
            .concat();
        let ascii: String = chunk
            .iter()
            .map(|&b| {
                if (0x20..0x7F).contains(&b) {
                    char::from(b)
                } else {
                    '.'
                }
            })
            .collect();
        println!("  {addr:06X}  {hex:<48} |{ascii}|");
    }
}

/// Waits until you press Enter.
fn wait_for_operator(prompt: &str) -> std::io::Result<()> {
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line)?;
    if read == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "stdin closed before the operator confirmed",
        ));
    }
    Ok(())
}

/// Number of samples that `hunt` takes.
const fn total_points(len: u32, stride: u32) -> u32 {
    len.div_ceil(stride)
}

/// Joins changed samples that follow each other. Returns the start and the
/// number of samples of each run.
fn coalesce_samples(changes: &[ByteChange], stride: u32) -> Vec<(u32, u32)> {
    let mut points: Vec<u32> = changes
        .iter()
        .map(|c| (c.offset.as_raw() / stride) * stride)
        .collect();
    points.sort_unstable();
    points.dedup();

    let mut runs: Vec<(u32, u32)> = Vec::new();
    for point in points {
        match runs.last_mut() {
            Some(last) if point == last.0 + last.1 * stride => last.1 += 1,
            _ => runs.push((point, 1)),
        }
    }
    runs
}

/// Joins changed bytes that follow each other. Returns the start and the length
/// of each run.
fn coalesce(changes: &[ByteChange]) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for change in changes {
        let addr = change.offset.as_raw();
        match runs.last_mut() {
            Some(last) if addr == last.0 + last.1 => last.1 += 1,
            _ => runs.push((addr, 1)),
        }
    }
    runs
}

fn parse_invocation(args: &[String]) -> Result<Invocation, Failure> {
    let mode = args.first().ok_or_else(usage)?.as_str();
    let target = match args.get(1).ok_or_else(usage)?.as_str() {
        "ddr" => MemoryReadTarget::DdrV103,
        "low-nor" => MemoryReadTarget::LowNorV103,
        other => return Err(format!("unknown target {other:?}\n\n{}", usage()).into()),
    };
    let port = args.get(2).ok_or_else(usage)?.clone();
    if target == MemoryReadTarget::LowNorV103 && matches!(mode, "discover" | "scan" | "hunt") {
        return Err("discover, scan, and hunt describe mutable DDR; use target ddr".into());
    }

    let operation = match mode {
        "probe" | "qualify" if args.len() == 3 => Operation::Qualify,
        "dump" | "discover" | "scan" | "hunt" if args.len() == 5 => {
            let raw_offset = u32::from_str_radix(args.get(3).ok_or_else(usage)?, 16)?;
            let offset = MemoryReadOffset::new(raw_offset)?;
            let len: u32 = args.get(4).ok_or_else(usage)?.parse()?;
            let _chunks =
                kenwood_thd75::protocol::memread::plan_read_for_target(target, offset, len)?;
            match mode {
                "dump" => Operation::Dump {
                    offset,
                    raw_offset,
                    len,
                },
                "discover" => Operation::Discover {
                    offset,
                    len,
                    coalesced: false,
                },
                "scan" => Operation::Discover {
                    offset,
                    len,
                    coalesced: true,
                },
                "hunt" => Operation::Hunt { offset, len },
                _ => return Err(usage().into()),
            }
        }
        "probe" | "qualify" | "dump" | "discover" | "scan" | "hunt" => {
            return Err(usage().into());
        }
        other => return Err(format!("unknown mode {other:?}\n\n{}", usage()).into()),
    };

    Ok(Invocation {
        target,
        port,
        operation,
    })
}

fn validate_usb_port(port: &str) -> Result<(), Failure> {
    if !Path::new(port).is_absolute() || SerialTransport::is_bluetooth_port(port) {
        return Err("PORT must be the absolute path of a USB port, not Bluetooth".into());
    }
    let matches = SerialTransport::discover_usb()?
        .into_iter()
        .filter(|candidate| candidate.port_name == port)
        .count();
    if matches == 1 {
        Ok(())
    } else {
        Err(
            format!("the exact port must enumerate once as TH-D75 USB VID:PID 2166:9023: {port}")
                .into(),
        )
    }
}

async fn run() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let invocation = parse_invocation(&args)?;
    validate_usb_port(&invocation.port)?;

    let transport = SerialTransport::open(&invocation.port)?;
    let mut radio = Radio::new(transport);

    println!(
        "Checking that the firmware can read {} ...",
        invocation.target.as_str()
    );
    let mut reader = radio.open_memory_reader(invocation.target).await?;
    println!("  PASS\n");

    match invocation.operation {
        Operation::Qualify => Ok(()),
        Operation::Dump {
            offset,
            raw_offset,
            len,
        } => mode_dump(&mut reader, offset, raw_offset, len).await,
        Operation::Discover {
            offset,
            len,
            coalesced,
        } => mode_discover(&mut reader, offset, len, coalesced).await,
        Operation::Hunt { offset, len } => mode_hunt(&mut reader, offset, len).await,
    }
}

/// Reads a region and prints it.
async fn mode_dump(
    reader: &mut MemoryReader<'_, SerialTransport>,
    offset: MemoryReadOffset,
    raw_offset: u32,
    len: u32,
) -> Result<(), Failure> {
    let bytes = reader.read_bytes_range(offset, len).await?;
    println!("{len} bytes at {offset}:");
    hexdump(raw_offset, &bytes);
    Ok(())
}

/// Reads a region before and after you change a setting, and prints the
/// difference.
async fn mode_discover(
    reader: &mut MemoryReader<'_, SerialTransport>,
    offset: MemoryReadOffset,
    len: u32,
    coalesced: bool,
) -> Result<(), Failure> {
    let windows = [(offset, len)];
    println!("Capturing {len} bytes at {offset} ...");
    let before = reader.capture_snapshot(&windows).await?;
    wait_for_operator("Change ONE setting on the radio, then press Enter: ")?;
    let after = reader.capture_snapshot(&windows).await?;
    let changes = before.diff(&after)?;

    if changes.is_empty() {
        println!(
            "\nNo bytes changed. Read a larger region, or check on the screen \
             that the setting has changed."
        );
        return Ok(());
    }

    if coalesced {
        let runs = coalesce(&changes);
        println!("\n{} changed bytes in {} runs:", changes.len(), runs.len());
        for (start, length) in &runs {
            println!("  {start:06X}  {length} bytes");
        }
        println!(
            "\nA picture of the screen with 240 by 180 pixels has 129,600 bytes \
             with 24 bits per pixel."
        );
    } else {
        println!("\n{} changed bytes:", changes.len());
        for change in &changes {
            println!(
                "  {}  {:02X} -> {:02X}",
                change.offset, change.before, change.after
            );
        }
        let mut map = RuntimeOffsetMap::default();
        let offsets: Vec<MemoryReadOffset> = changes.iter().map(|c| c.offset).collect();
        map.record(OffsetMapping::new("discovered", offsets)?);
        println!("\nLine for a `RuntimeOffsetMap`:\n{}", map.to_text());
    }
    Ok(())
}

/// Like [`mode_discover`], but reads only 16 bytes every 4 KiB. It can miss a
/// change in a smaller area.
async fn mode_hunt(
    reader: &mut MemoryReader<'_, SerialTransport>,
    offset: MemoryReadOffset,
    len: u32,
) -> Result<(), Failure> {
    const STRIDE: u32 = 4096;

    let sample = ReadLen::new(16)?;
    let points = total_points(len, STRIDE);
    println!(
        "Reading {points} samples of 16 bytes, one every {STRIDE} bytes, across \
         {len} bytes from {offset}."
    );

    let before = reader.sample_range(offset, len, STRIDE, sample).await?;
    wait_for_operator(
        "Change most of the screen (open a menu, change the band), then press Enter: ",
    )?;
    let after = reader.sample_range(offset, len, STRIDE, sample).await?;

    let changes = before.diff(&after)?;
    if changes.is_empty() {
        println!(
            "\nNo sample changed. Check that the screen has changed, or use \
             scan, which reads every byte."
        );
        return Ok(());
    }

    let runs = coalesce_samples(&changes, STRIDE);
    println!(
        "\n{} bytes moved across {} runs of samples:",
        changes.len(),
        runs.len()
    );
    for (start, count) in &runs {
        println!("  {start:06X}  spans about {} bytes", count * STRIDE);
    }
    println!(
        "\nA picture of the screen with 240 by 180 pixels has 129,600 bytes with \
         24 bits per pixel. Read a run completely with:\n  \
         verify_state scan ddr PORT START LENGTH"
    );
    Ok(())
}

#[tokio::main]
async fn main() {
    // An error that `main` returns would be printed in its `Debug` form.
    if let Err(e) = run().await {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::{MemoryReadTarget, Operation, parse_invocation};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn arguments(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn complete_invocation_is_parsed_before_hardware_access() -> TestResult {
        let qualify = parse_invocation(&arguments(&["qualify", "low-nor", "/dev/cu.usbmodem101"]))?;
        assert_eq!(qualify.target, MemoryReadTarget::LowNorV103);
        assert!(matches!(qualify.operation, Operation::Qualify));

        let dump = parse_invocation(&arguments(&[
            "dump",
            "low-nor",
            "/dev/cu.usbmodem101",
            "1FFFFF",
            "1",
        ]))?;
        assert!(matches!(
            dump.operation,
            Operation::Dump {
                raw_offset: 0x1F_FFFF,
                len: 1,
                ..
            }
        ));
        Ok(())
    }

    #[test]
    fn invalid_operation_fails_during_parse() {
        for invalid in [
            arguments(&["unknown", "low-nor", "/dev/cu.usbmodem101"]),
            arguments(&["dump", "low-nor", "/dev/cu.usbmodem101"]),
            arguments(&["discover", "low-nor", "/dev/cu.usbmodem101", "0", "16"]),
            arguments(&["dump", "low-nor", "/dev/cu.usbmodem101", "200000", "1"]),
        ] {
            assert!(
                parse_invocation(&invalid).is_err(),
                "invalid invocation reached the hardware phase: {invalid:?}"
            );
        }
    }
}
