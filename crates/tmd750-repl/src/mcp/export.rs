//! `mcp export`: files made from a backup.
//!
//! The library's `file::D750File` makes the `.d750` files. `D750Layout::unread`
//! says which bytes the backup did not read, and
//! `Configuration::missing_for_import` which of them an import at the radio
//! would take.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand, ValueEnum};
use cli_console::aprintln;
use durable_file::Access;
use kenwood_tmd750::Profile;
use kenwood_tmd750::file::{D750File, D750Layout, UnreadFill};
use kenwood_tmd750::memory::callsign_list::CallsignList;
use kenwood_tmd750::memory::position::PositionMemory;
use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind, RepeaterNames};
use kenwood_tmd750::memory::{AccessPointList, Configuration, PairedDeviceList};
use kenwood_tmd750::protocol::mcp::regions::STARTUP_BITMAP;
use kenwood_tmd750::types::Region;

use super::profile;
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// Regions without data that are printed by address; the others are only
/// counted.
const LISTED_REGIONS: usize = 8;

/// Make files from a backup.
///
/// Needs no radio and never writes over a file.
#[derive(Debug, Parser)]
pub(crate) struct ExportRequest {
    #[command(subcommand)]
    command: ExportCommand,
}

#[derive(Debug, Subcommand)]
enum ExportCommand {
    /// Write a `.d750` file.
    ///
    /// The official program and the radio (Menu 800) make files of this kind. None
    /// from this command has been opened with the program yet. Do not import one at
    /// the radio (Menu 810): a backup lacks lists that the import replaces, among
    /// them the paired Bluetooth devices. `mcp card-backup` makes a file for that.
    D750(D750Request),
    /// Write the D-STAR repeater list as a card file (Menu 802).
    RepeaterList(ListRequest),
    /// Write the D-STAR callsign list as a card file (Menu 803).
    CallsignList(ListRequest),
    /// Write the D-STAR hotspot list as a card file (Menu 804).
    HotspotList(ListRequest),
    /// Write the start-up picture of a profile as a BMP file.
    StartupPicture(PictureRequest),
}

/// What the bytes get that the backup did not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Fill {
    /// 0xFF, as in a new file of the official program.
    Erased,
    /// 0x00, as in a radio without start-up pictures.
    Zero,
}

impl From<Fill> for UnreadFill {
    fn from(fill: Fill) -> Self {
        match fill {
            Fill::Erased => Self::Erased,
            Fill::Zero => Self::Zero,
        }
    }
}

/// The two forms of a `.d750` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Layout {
    /// As the official program saves it, 1,929,728 bytes.
    Program,
    /// As Menu 800 writes it, 393,472 bytes, without the pictures.
    Radio,
}

impl From<Layout> for D750Layout {
    fn from(layout: Layout) -> Self {
        match layout {
            Layout::Program => Self::Program,
            Layout::Radio => Self::Radio,
        }
    }
}

/// Arguments of `mcp export d750`.
#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct D750Request {
    /// The `report.json` of a backup. Its position memory and start-up pictures go
    /// into the file if it has them.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// The new `.d750` file.
    #[arg(long, value_name = "NEW_FILE")]
    out: PathBuf,
    /// The form of the file.
    #[arg(long, value_enum, default_value_t = Layout::Program)]
    layout: Layout,
    /// A file with the 1,536,000 bytes at addresses 393216 to 1929215 of the
    /// memory, to take in place of the start-up pictures of the backup; only with
    /// `--layout program`.
    #[arg(long, value_name = "FILE")]
    startup_screen: Option<PathBuf>,
    /// What the bytes get that the backup did not read.
    #[arg(long, value_enum, default_value_t = Fill::Erased)]
    fill: Fill,
}

/// Arguments of `mcp export repeater-list`, `callsign-list` and `hotspot-list`.
#[derive(Debug, Args)]
struct ListRequest {
    /// The `report.json` of a backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// The new `.tsv` file.
    #[arg(long, value_name = "NEW_FILE")]
    out: PathBuf,
}

/// Arguments of `mcp export startup-picture`.
#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct PictureRequest {
    /// The `report.json` of `mcp backup --startup-pictures`.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Profile with the picture, pm-off or pm1 to pm5 [default: the one in use].
    #[arg(long, value_name = "PROFILE")]
    profile: Option<Profile>,
    /// The new `.bmp` file.
    #[arg(long, value_name = "NEW_FILE")]
    out: PathBuf,
}

pub(super) fn run(request: &ExportRequest) -> AppResult<()> {
    match &request.command {
        ExportCommand::D750(request) => export_d750(request),
        ExportCommand::RepeaterList(request) => export_repeater_list(request),
        ExportCommand::CallsignList(request) => export_callsign_list(request),
        ExportCommand::HotspotList(request) => export_hotspot_list(request),
        ExportCommand::StartupPicture(request) => export_startup_picture(request),
    }
}

/// Save the file of a list, and say how many entries it has and which menu of
/// the radio writes the same file.
fn save_list(out: &Path, bytes: &[u8], length: usize, list: &str, menu: u16) -> AppResult<()> {
    durable_file::create_new(out, bytes, Access::Standard)?;
    aprintln!(
        "Wrote {} ({} bytes): {length} {list} list entries, in the form the radio's Menu {menu} writes.",
        out.display(),
        bytes.len()
    );
    Ok(())
}

fn export_callsign_list(request: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    let list = CallsignList::read(snapshot.configuration())?;
    let bytes = list.to_card()?.to_bytes()?;
    save_list(&request.out, &bytes, list.len(), "callsign", 803)
}

fn export_repeater_list(request: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    let memory = snapshot.configuration();
    let list = RepeaterList::read(memory, RepeaterListKind::Repeater)?;
    let names = RepeaterNames::read(memory)?;
    let bytes = list.to_repeater_list(&names)?.to_bytes()?;
    save_list(&request.out, &bytes, list.len(), "repeater", 802)
}

fn export_hotspot_list(request: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    let list = RepeaterList::read(snapshot.configuration(), RepeaterListKind::Hotspot)?;
    let bytes = list.to_hotspot_list()?.to_bytes()?;
    save_list(&request.out, &bytes, list.len(), "hotspot", 804)
}

fn export_startup_picture(request: &PictureRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    let profile = profile::or_in_use(request.profile, &snapshot)?;
    let bytes = super::startup_picture::captured(&snapshot, profile)?.to_bmp();
    durable_file::create_new(&request.out, &bytes, Access::Standard)?;
    aprintln!(
        "Wrote {} ({} bytes): the start-up picture of {profile}.",
        request.out.display(),
        bytes.len()
    );
    Ok(())
}

/// What `report` holds, with the bytes of the file `screen` in place of its
/// start-up pictures.
fn configuration(report: &Path, screen: Option<&Path>) -> AppResult<Configuration> {
    let snapshot = Snapshot::load(report)?;
    let captured = snapshot.configuration();
    let Some(screen) = screen else {
        return Ok(captured.clone());
    };
    let screen = read_startup_screen(screen)?;
    let others = captured
        .pages()
        .filter(|(page, _)| !STARTUP_BITMAP.overlaps(page.region()));
    // Every page of the area has 256 bytes.
    let screen = STARTUP_BITMAP.pages().into_iter().zip(screen.chunks(256));
    Ok(Configuration::from_pages(
        captured.identity().clone(),
        others
            .chain(screen)
            .map(|(page, bytes)| (page, bytes.to_vec())),
    )?)
}

/// Read a file that has exactly the size of the start-up pictures.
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
    let layout = D750Layout::from(request.layout);
    if request.layout == Layout::Radio && request.startup_screen.is_some() {
        return Err(CommandError(format!(
            "the radio layout ends at image address {}, before the startup-screen area; give --startup-screen with --layout program",
            layout.image_size()
        ))
        .into());
    }
    let configuration = configuration(&request.backup, request.startup_screen.as_deref())?;
    let file = D750File::from_configuration(&configuration, layout, request.fill.into())?;
    let bytes = file.to_bytes();
    durable_file::create_new(&request.out, &bytes, Access::Standard)?;
    let name = match request.layout {
        Layout::Program => "program",
        Layout::Radio => "radio",
    };
    let image = file.image_bytes();
    let captured = configuration.pages();
    let captured = captured.filter(|(page, _)| page.address().as_usize() < image.len());
    let radio_type = configuration.identity().radio_type.as_str();
    aprintln!(
        "Wrote {} ({} bytes): {name} layout, header type {}, image byte 0 {:#04X}, {} captured pages.",
        request.out.display(),
        bytes.len(),
        radio_type.replace(',', ""),
        image.first().copied().unwrap_or(0),
        captured.count()
    );
    print_uncaptured(&layout.unread(&configuration), request.fill);
    if let Some(warning) = import_warning(&configuration) {
        aprintln!("{warning}");
    }
    Ok(())
}

/// What an import of a file with these bytes would cost the radio, if anything.
fn import_warning(configuration: &Configuration) -> Option<String> {
    if configuration.missing_for_import().is_empty() {
        return None;
    }
    let lists = [
        ("the position memory", PositionMemory::regions()),
        ("the paired Bluetooth devices", PairedDeviceList::regions()),
        ("the Wi-Fi networks", AccessPointList::regions()),
    ];
    let missing = lists.iter().filter(|(_, regions)| {
        let mut regions = regions.iter();
        regions.any(|region| !configuration.covers(*region))
    });
    let mut missing: Vec<&str> = missing.map(|(list, _)| *list).collect();
    missing.push("other bytes that the radio takes");
    Some(format!(
        "Do not import this file at the radio (Menu 810). It lacks: {}. The fill would replace what the radio holds there. mcp card-backup saves a file for that menu.",
        missing.join(", ")
    ))
}

fn print_uncaptured(regions: &[Region], fill: Fill) {
    let total: u32 = regions.iter().map(|region| region.len()).sum();
    let listed: Vec<String> = regions
        .iter()
        .take(LISTED_REGIONS)
        .map(|region| format!("{:#07X}..{:#07X}", region.start(), region.end()))
        .collect();
    let more = regions.len().saturating_sub(LISTED_REGIONS);
    aprintln!(
        "{total} bytes in {} uncaptured regions hold the {} fill{}{}.",
        regions.len(),
        match fill {
            Fill::Erased => "erased (0xFF)",
            Fill::Zero => "zero (0x00)",
        },
        if listed.is_empty() { "" } else { ": " },
        listed.join(", ")
    );
    if more > 0 {
        aprintln!("  and {more} more regions.");
    }
}
