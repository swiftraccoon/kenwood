//! Offline exports of a captured backup: a `.d750` file in the layout the
//! official program saves or the one the radio's Menu 800 exports, and the
//! radio's callsign and hotspot list files.
//!
//! The `.d750` file holds every captured page its layout spans at its
//! address, the layout's normalization of the first image bytes (eight in the
//! program's file, six in the radio's), and an explicit fill for the bytes the
//! backup did not read. The program layout's startup-screen area can be
//! supplied from a raw capture of exactly its length; the radio layout ends
//! before the area. The list files hold the backup's callsign list and hotspot
//! list in the form the radio's Menu 803 and 804 write. No output file is
//! overwritten, and nothing is enumerated or opened.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand, ValueEnum};
use kenwood_tmd750::file::{
    D750Export, ExportLayout, STARTUP_SCREEN_START, hotspot_rows, write_callsign_list,
    write_hotspot_list,
};
use kenwood_tmd750::memory::repeater_list::{
    GroupIndex, REPEATER_COUNTRY_VOICE_ADDRESS, REPEATER_GROUP_NAMES_ADDRESS,
    REPEATER_GROUP_VOICE_ADDRESS, REPEATER_TEXT_SIZE, RepeaterList, RepeaterListKind,
    RepeaterNames, VOICE_CODE_SIZE,
};
use kenwood_tmd750::memory::{Configuration, ConfigurationError};
use kenwood_tmd750::protocol::mcp::regions::STARTUP_BITMAP;
use kenwood_tmd750::{Page, Region, UncapturedFill};

use super::snapshot::Snapshot;
use crate::{AppResult, CommandError, output};

#[cfg(test)]
mod tests;

/// Uncaptured regions the report lists by address before summarizing the rest.
const LISTED_REGIONS: usize = 8;

/// Export subcommand: file writing from a backup report, offline.
#[derive(Debug, Parser)]
pub(crate) struct ExportRequest {
    #[command(subcommand)]
    command: ExportCommand,
}

#[derive(Debug, Subcommand)]
enum ExportCommand {
    /// Write a backup as a `.d750` file in the official program's or the
    /// radio's layout; never opens the radio.
    D750(D750Request),
    /// Write a backup's D-STAR callsign list as the radio's callsign list
    /// file; never opens the radio.
    CallsignList(ListRequest),
    /// Write a backup's D-STAR hotspot list as the radio's hotspot list file;
    /// never opens the radio.
    HotspotList(ListRequest),
}

/// Value of the image bytes a backup did not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Fill {
    /// `0xFF`, the official program's fresh-container fill.
    Erased,
    /// `0x00`, the value the startup-screen area held on firmware 1.02.
    Zero,
}

impl From<Fill> for UncapturedFill {
    fn from(fill: Fill) -> Self {
        match fill {
            Fill::Erased => Self::Erased,
            Fill::Zero => Self::Zero,
        }
    }
}

/// The `.d750` layout an export writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Layout {
    /// The full 1929728-byte file the official program saves.
    Program,
    /// The 393472-byte file the radio's Menu 800 exports to its microSD
    /// card, ending before the startup-screen area.
    Radio,
}

impl From<Layout> for ExportLayout {
    fn from(layout: Layout) -> Self {
        match layout {
            Layout::Program => Self::Program,
            Layout::Radio => Self::Radio,
        }
    }
}

/// Arguments of `mcp export d750`.
#[derive(Debug, Args)]
struct D750Request {
    /// Successful standard configuration-backup report.json; its
    /// position-memory pages are included when it has them.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// New `.d750` file; an existing file is never overwritten.
    #[arg(long, value_name = "NEW_FILE")]
    out: PathBuf,
    /// Layout of the file.
    #[arg(long, value_enum, default_value_t = Layout::Program)]
    layout: Layout,
    /// Raw bytes of the startup-screen area, image addresses 393216..1929216:
    /// exactly 1536000 bytes; the program layout only.
    #[arg(long, value_name = "FILE")]
    startup_screen: Option<PathBuf>,
    /// Value of every image byte the backup did not read.
    #[arg(long, value_enum, default_value_t = Fill::Erased)]
    fill: Fill,
}

/// Arguments of `mcp export callsign-list` and `mcp export hotspot-list`.
#[derive(Debug, Args)]
struct ListRequest {
    /// Successful standard configuration-backup report.json.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// New `.tsv` file; an existing file is never overwritten.
    #[arg(long, value_name = "NEW_FILE")]
    out: PathBuf,
}

pub(super) fn run(request: &ExportRequest) -> AppResult<()> {
    match &request.command {
        ExportCommand::D750(request) => export_d750(request),
        ExportCommand::CallsignList(request) => export_callsign_list(request),
        ExportCommand::HotspotList(request) => export_hotspot_list(request),
    }
}

/// Create `path`, which must not exist, holding `bytes`, and synchronize it.
fn write_new(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let mut file = File::create_new(path).map_err(|error| {
        CommandError(format!("{} could not be created: {error}", path.display()))
    })?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn export_callsign_list(request: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    let (list, _image) = super::callsign_list::captured(&snapshot)?;
    let bytes = write_callsign_list(&list)?;
    write_new(&request.out, &bytes)?;
    output::line(format_args!(
        "Wrote {} ({} bytes): {} callsign list entries, in the form the radio's Menu 803 writes.",
        request.out.display(),
        bytes.len(),
        list.len()
    ));
    Ok(())
}

/// The backup's hotspot list with the name and voice code tables its rows
/// read, after checking the backup captured all of them.
fn hotspot_list(snapshot: &Snapshot) -> AppResult<(RepeaterList, RepeaterNames)> {
    let voices_end = REPEATER_GROUP_VOICE_ADDRESS
        + u32::from(GroupIndex::COUNT) * u32::try_from(VOICE_CODE_SIZE)?;
    let _voices =
        snapshot.image_covering(Region::new(REPEATER_COUNTRY_VOICE_ADDRESS, voices_end)?)?;
    let names_end = REPEATER_GROUP_NAMES_ADDRESS
        + u32::from(GroupIndex::COUNT) * u32::try_from(REPEATER_TEXT_SIZE)?;
    let kind = RepeaterListKind::Hotspot;
    let image = snapshot.image_covering(Region::new(kind.records_address(), names_end)?)?;
    Ok((
        RepeaterList::read(image, kind)?,
        RepeaterNames::read(image)?,
    ))
}

fn export_hotspot_list(request: &ListRequest) -> AppResult<()> {
    let (list, names) = hotspot_list(&Snapshot::load(&request.backup)?)?;
    let rows = hotspot_rows(&list, &names)?;
    let bytes = write_hotspot_list(&rows)?;
    write_new(&request.out, &bytes)?;
    output::line(format_args!(
        "Wrote {} ({} bytes): {} hotspot list records, in the form the radio's Menu 804 writes.",
        request.out.display(),
        bytes.len(),
        rows.len()
    ));
    if !rows.is_empty() {
        output::line(format_args!(
            "The radio has exported no populated hotspot list; the rows use the spellings of its repeater list export."
        ));
    }
    Ok(())
}

/// The configuration of `report`, with the pages of `screen` added when given.
fn configuration(report: &Path, screen: Option<&Path>) -> AppResult<Configuration> {
    let snapshot = Snapshot::load(report)?;
    let captured = snapshot.configuration();
    let Some(screen) = screen else {
        return Ok(captured.clone());
    };
    let bytes = read_startup_screen(screen)?;
    let mut pages: Vec<(Page, Vec<u8>)> = captured
        .pages()
        .iter()
        .map(|page| Ok((*page, captured.bytes(page.region())?.to_vec())))
        .collect::<Result<_, ConfigurationError>>()?;
    let base = usize::try_from(STARTUP_BITMAP.start())?;
    for page in STARTUP_BITMAP.pages() {
        let start = page
            .address()
            .as_usize()
            .checked_sub(base)
            .ok_or("a startup-screen page precedes the area")?;
        let data = bytes
            .get(start..start + page.len())
            .ok_or("the startup-screen bytes end before the area does")?;
        pages.push((page, data.to_vec()));
    }
    Ok(Configuration::from_pages(
        captured.identity().clone(),
        pages,
    )?)
}

/// Read exactly the startup-screen area's bytes from `path`.
fn read_startup_screen(path: &Path) -> AppResult<Vec<u8>> {
    let expected = usize::try_from(STARTUP_BITMAP.len())?;
    let unreadable = |error: std::io::Error| {
        CommandError(format!("{} could not be read: {error}", path.display()))
    };
    let mut bytes = Vec::with_capacity(expected);
    let _read = File::open(path)
        .map_err(unreadable)?
        .take(u64::try_from(expected)? + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() != expected {
        return Err(CommandError(format!(
            "{} holds {} bytes; the startup-screen area is exactly {expected} bytes, image addresses {}..{}",
            path.display(),
            bytes.len(),
            STARTUP_BITMAP.start(),
            STARTUP_BITMAP.end()
        ))
        .into());
    }
    Ok(bytes)
}

fn export_d750(request: &D750Request) -> AppResult<()> {
    if request.layout == Layout::Radio && request.startup_screen.is_some() {
        return Err(CommandError(format!(
            "the radio layout ends at image address {STARTUP_SCREEN_START}, before the startup-screen area; give --startup-screen with --layout program"
        ))
        .into());
    }
    let configuration = configuration(&request.backup, request.startup_screen.as_deref())?;
    let export = D750Export::new(&configuration, request.layout.into(), request.fill.into())?;
    let bytes = export.config().to_bytes();
    write_new(&request.out, &bytes)?;
    let (layout, unread) = match request.layout {
        Layout::Program => (
            "program",
            "The official program seeds unread bytes from its current model instead; no exported file has been opened by it.",
        ),
        Layout::Radio => (
            "radio",
            "The radio's own export holds its stored values in unread bytes instead; loading an exported file on the radio is unverified.",
        ),
    };
    output::line(format_args!(
        "Wrote {} ({} bytes): {layout} layout, header type {}, image byte 0 {:#04X}, {} captured pages.",
        request.out.display(),
        bytes.len(),
        String::from_utf8_lossy(&export.config().header().radio_type_bytes()),
        export.config().image_bytes().first().copied().unwrap_or(0),
        configuration.pages().len()
    ));
    print_uncaptured(&export);
    output::line(format_args!("{unread}"));
    Ok(())
}

fn print_uncaptured(export: &D750Export) {
    let regions = export.uncaptured();
    let total: u32 = regions.iter().map(|region| region.len()).sum();
    let listed: Vec<String> = regions
        .iter()
        .take(LISTED_REGIONS)
        .map(|region| format!("{:#07X}..{:#07X}", region.start(), region.end()))
        .collect();
    let more = regions.len().saturating_sub(LISTED_REGIONS);
    output::line(format_args!(
        "{total} bytes in {} uncaptured regions hold the {} fill{}{}.",
        regions.len(),
        match export.fill() {
            UncapturedFill::Erased => "erased (0xFF)",
            UncapturedFill::Zero => "zero (0x00)",
        },
        if listed.is_empty() { "" } else { ": " },
        listed.join(", ")
    ));
    if more > 0 {
        output::line(format_args!("  and {more} more regions."));
    }
}
