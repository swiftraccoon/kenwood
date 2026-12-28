//! `mcp startup-picture`: the pictures that the radio shows when it is turned
//! on.
//!
//! Each profile has a picture and the setting Custom Start-up Screen, which
//! selects it. The page of the setting is written last: when a run breaks off
//! before it, the radio goes on to show the picture of the maker if it did so
//! before.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::Profile;
use kenwood_tmd750::memory::{StartupPicture, StartupPictureError};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::settings::{Plan, Setting, Settings};
use kenwood_tmd750::transport::SerialCandidate;
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::settings::{changed, source};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
pub(super) mod tests;

/// Bytes read of a picture file. Every BMP file that is accepted is shorter.
const LARGEST_FILE: u64 = 1 << 20;

/// List the start-up pictures and store one from a BMP file.
///
/// Each profile has a picture of its own. The file must be an uncompressed BMP
/// with 320 by 240 pixels. `mcp backup` reads the pictures only with
/// `--startup-pictures`. `mcp export startup-picture` saves one as a file.
#[derive(Debug, Parser)]
pub(crate) struct StartupPictureRequest {
    #[command(subcommand)]
    command: StartupPictureCommand,
}

#[derive(Debug, Subcommand)]
enum StartupPictureCommand {
    /// Print what each profile shows and whether it holds a picture.
    List(ListRequest),
    /// Show what would change, without a radio.
    Preview(Selection),
    /// Store a picture and turn Custom Start-up Screen on in the profile.
    ///
    /// Writes up to 600 pages, and prints how many are done.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
struct ListRequest {
    /// The `report.json` of `mcp backup --startup-pictures`.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct Selection {
    /// The `report.json` of `mcp backup --startup-pictures`; `apply` needs a new
    /// one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Profile to change, pm-off or pm1 to pm5 [default: the one in use].
    #[arg(long, value_name = "PROFILE")]
    profile: Option<Profile>,
    /// The BMP file.
    #[arg(value_name = "PICTURE")]
    picture: PathBuf,
}

/// Arguments of `mcp startup-picture apply`.
#[derive(Debug, Args)]
pub(super) struct ApplyRequest {
    #[command(flatten)]
    selection: Selection,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

/// A change, worked out from a backup.
struct Prepared {
    profile: Profile,
    settings: Settings,
    /// How many pages of the picture change.
    picture_pages: usize,
    /// Turns the setting on.
    switch: Plan,
    /// The pages that change, then those that are only compared.
    replacements: Vec<PageReplacement>,
}

/// The picture of `profile` in a backup. Fails for a backup without pictures.
pub(super) fn captured(snapshot: &Snapshot, profile: Profile) -> AppResult<StartupPicture> {
    StartupPicture::read(snapshot.configuration(), profile).map_err(|error| match error {
        StartupPictureError::NotRead(_) => CommandError(
            "the backup holds no start-up pictures; take one with mcp backup --startup-pictures"
                .to_owned(),
        )
        .into(),
        other => other.into(),
    })
}

/// The picture in the BMP file `path`.
fn open(path: &Path) -> AppResult<StartupPicture> {
    let mut bytes = Vec::new();
    let _length = File::open(path)
        .and_then(|file| file.take(LARGEST_FILE).read_to_end(&mut bytes))
        .map_err(|error| CommandError(format!("{} could not be read: {error}", path.display())))?;
    StartupPicture::from_bmp(&bytes)
        .map_err(|error| CommandError(format!("{}: {error}", path.display())).into())
}

impl Selection {
    /// Work out the change.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let picture = open(&self.picture)?;
        let settings = Settings::new(snapshot.configuration().clone())?;
        let profile = self.profile.unwrap_or_else(|| settings.active_profile());
        let _held = captured(snapshot, profile)?;
        let mut replacements = snapshot.replacements(|memory| picture.store(memory, profile))?;
        let picture_pages = replacements.len();
        let show = Setting::CustomStartupScreen.to("On")?;
        let switch = settings.plan([show.in_profile(profile)])?;
        replacements.extend_from_slice(switch.guarded_replacements());
        Ok(Prepared {
            profile,
            settings,
            picture_pages,
            switch,
            replacements,
        })
    }
}

impl Prepared {
    /// How many pages are written.
    fn changed_pages(&self) -> usize {
        self.picture_pages + self.switch.replacements().len()
    }

    /// The change in words.
    fn lines(&self) -> Vec<String> {
        let mut lines = vec![source(&self.settings)];
        lines.push(if self.picture_pages == 0 {
            format!("{} holds this picture already.", self.profile)
        } else {
            format!(
                "The picture of {} changes in {} pages.",
                self.profile, self.picture_pages
            )
        });
        lines.extend(self.switch.changed().iter().map(changed));
        lines
    }

    /// The change in the journal: the profile, the number of pages, and the setting
    /// before and after.
    fn description(&self) -> Map<String, Value> {
        let setting = |settings: &Settings| {
            let value = settings.get_in(Setting::CustomStartupScreen, self.profile);
            value.to_string()
        };
        Map::from_iter([(
            "startup_picture".to_owned(),
            json!({
                "slot": self.profile.index(),
                "picture_pages": self.picture_pages,
                "custom_startup_screen": {
                    "before": setting(&self.settings),
                    "after": setting(self.switch.after()),
                },
            }),
        )])
    }
}

impl StartupPictureRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, StartupPictureCommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp startup-picture apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }

    /// What a command prints that needs no radio; `None` for `apply`.
    fn lines(&self) -> Option<AppResult<Vec<String>>> {
        match &self.command {
            StartupPictureCommand::List(request) => Some(list(&request.backup)),
            StartupPictureCommand::Preview(selection) => Some(preview(selection)),
            StartupPictureCommand::Apply(_) => None,
        }
    }
}

pub(super) fn run_offline(request: &StartupPictureRequest) -> Option<AppResult<()>> {
    request.lines().map(|lines| {
        print(&lines?);
        Ok(())
    })
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &StartupPictureRequest,
) -> AppResult<()> {
    match &request.command {
        StartupPictureCommand::Apply(request) => run_apply(endpoint, baud, request).await,
        _ => run_offline(request).unwrap_or(Ok(())),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::StartupPicture)?;
    let snapshot = Snapshot::load_for_usb_write(&request.selection.backup)?;
    let prepared = request.selection.prepare(&snapshot)?;
    print(&prepared.lines());
    if prepared.changed_pages() == 0 {
        return Err(CommandError(
            "the backup already holds this picture, and it is shown; nothing was opened".to_owned(),
        )
        .into());
    }
    let plan = PagePlan::pages(
        PlanKind::StartupPicture,
        snapshot.identity(),
        &prepared.replacements,
        prepared.description(),
    );
    page_apply::run_usb(
        endpoint,
        baud,
        &plan,
        request.output.as_deref(),
        &request.selection.backup,
    )
    .await
}

fn print(lines: &[String]) {
    for line in lines {
        aprintln!("{line}");
    }
}

/// The radio of the backup, then a line for each profile.
fn list(backup: &Path) -> AppResult<Vec<String>> {
    let snapshot = Snapshot::load(backup)?;
    let settings = Settings::new(snapshot.configuration().clone())?;
    let mut lines = vec![source(&settings)];
    for profile in Profile::ALL {
        let shown = settings.get_in(Setting::CustomStartupScreen, profile);
        let shown = if shown.is_on() {
            "the stored picture"
        } else {
            "the built-in picture"
        };
        let held = colors(&captured(&snapshot, profile)?);
        lines.push(format!("{profile} shows {shown}; stored are {held}."));
    }
    Ok(lines)
}

/// How many colors `picture` has, because an empty one has a single color.
fn colors(picture: &StartupPicture) -> String {
    let pixels = picture.to_rgb();
    let colors: BTreeSet<&[u8; 3]> = pixels.as_chunks().0.iter().collect();
    match colors.first() {
        Some([red, green, blue]) if colors.len() == 1 => {
            format!("pixels of one color, #{red:02X}{green:02X}{blue:02X}")
        }
        _ => format!("pixels of {} colors", colors.len()),
    }
}

fn preview(selection: &Selection) -> AppResult<Vec<String>> {
    let prepared = selection.prepare(&Snapshot::load(&selection.backup)?)?;
    let mut lines = prepared.lines();
    lines.push(match prepared.changed_pages() {
        0 => "The backup already holds this picture, and it is shown; apply would write nothing."
            .to_owned(),
        1 => "Preview only; mcp startup-picture apply --apply writes 1 page.".to_owned(),
        pages => format!("Preview only; mcp startup-picture apply --apply writes {pages} pages."),
    });
    Ok(lines)
}
