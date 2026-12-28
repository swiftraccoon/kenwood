//! Listings, previews and the pages of `apply` from backup fixtures, and what
//! is checked before a radio is selected. Nothing here enumerates or opens an
//! endpoint.

use std::collections::BTreeMap;

use clap::error::ErrorKind;
use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::transport::{DEFAULT_BAUD, KENWOOD_VID, TMD750_MAIN_PID};
use kenwood_tmd750::types::Region;

use super::*;
use crate::mcp::snapshot::tests::{changed_backup, fixture_with, patched_backup, write_new};
use crate::mcp::{McpCommand, parse};

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// A picture of one color.
fn plain(color: [u8; 3]) -> Result<StartupPicture, TestError> {
    let pixels = StartupPicture::WIDTH * StartupPicture::HEIGHT;
    Ok(StartupPicture::from_rgb(
        &color.repeat(usize::try_from(pixels)?),
    )?)
}

/// A backup taken with `--startup-pictures` while `in_use` was. The profiles of
/// `shown` show their own picture. The two bytes of each stored pixel are those
/// of `stored`, else zero.
pub(in crate::mcp) fn backup(
    directory: &Path,
    in_use: Profile,
    shown: &[Profile],
    stored: &[(Profile, [u8; 2])],
) -> Result<PathBuf, TestError> {
    let pictures = Profile::ALL.map(regions::startup_picture);
    let document = fixture_with("startup_pictures", &pictures)?;
    changed_backup(directory, document, |memory| {
        let mut put = |address, value| -> TestResult {
            memory
                .bytes_mut(Region::new(address, address + 1)?)?
                .fill(value);
            Ok(())
        };
        put(10, 0)?;
        put(0x4_F009, in_use.index())?;
        for profile in Profile::ALL {
            let is_shown = u8::from(shown.contains(&profile));
            put(0x5_0002 + profile.offset(), is_shown)?;
        }
        for (profile, region) in Profile::ALL.into_iter().zip(pictures) {
            let pixel = stored
                .iter()
                .find_map(|(held, pixel)| (*held == profile).then_some(*pixel))
                .unwrap_or_default();
            memory.bytes_mut(region)?.as_chunks_mut().0.fill(pixel);
        }
        Ok(())
    })
}

fn request(arguments: &[&str]) -> Result<StartupPictureRequest, TestError> {
    let arguments: Vec<String> = ["mcp", "startup-picture"]
        .iter()
        .chain(arguments)
        .map(|argument| (*argument).to_owned())
        .collect();
    match parse(&arguments)? {
        McpCommand::StartupPicture(request) => Ok(request),
        other => Err(format!("{other:?}").into()),
    }
}

/// What the offline command `mcp startup-picture` with `arguments` prints.
fn printed(arguments: &[&str]) -> Result<Vec<String>, TestError> {
    request(arguments)?.lines().ok_or("an offline command")?
}

/// Why it refuses `arguments`.
fn refused(arguments: &[&str]) -> Result<String, TestError> {
    match printed(arguments) {
        Ok(lines) => Err(format!("{arguments:?} printed {lines:?}").into()),
        Err(error) => Ok(error.to_string()),
    }
}

/// Pure red and pure blue as the radio stores them.
const RED: [u8; 2] = 0xF800_u16.to_le_bytes();
const BLUE: [u8; 2] = 0x001F_u16.to_le_bytes();

/// The first line of every listing and preview of these backups.
const SOURCE: &str = "TM-D750 / 1.02 / K,2,1; profile in use: PM Off.";

#[test]
fn list_tells_what_each_profile_shows_and_holds() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(
        directory.path(),
        Profile::PmOff,
        &[Profile::PmOff, Profile::Pm2],
        &[(Profile::PmOff, RED), (Profile::Pm5, BLUE)],
    )?;
    let report = report.display().to_string();
    assert_eq!(
        printed(&["list", "--backup", &report])?,
        [
            SOURCE,
            "PM Off shows the stored picture; stored are pixels of one color, #FF0000.",
            "PM1 shows the built-in picture; stored are pixels of one color, #000000.",
            "PM2 shows the stored picture; stored are pixels of one color, #000000.",
            "PM3 shows the built-in picture; stored are pixels of one color, #000000.",
            "PM4 shows the built-in picture; stored are pixels of one color, #000000.",
            "PM5 shows the built-in picture; stored are pixels of one color, #0000FF.",
        ]
    );
    let mut pixels = plain([0xFF, 0, 0])?.to_rgb();
    let first = pixels.first_mut().ok_or("a pixel")?;
    *first = 0;
    assert_eq!(
        colors(&StartupPicture::from_rgb(&pixels)?),
        "pixels of 2 colors"
    );
    Ok(())
}

/// Write `picture` as the BMP file `name` in `directory`.
fn file(directory: &Path, name: &str, picture: &StartupPicture) -> Result<String, TestError> {
    let path = directory.join(name);
    std::fs::write(&path, picture.to_bmp())?;
    Ok(path.display().to_string())
}

#[test]
fn preview_tells_what_apply_would_write() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(
        directory.path(),
        Profile::PmOff,
        &[Profile::PmOff],
        &[(Profile::PmOff, RED), (Profile::Pm5, RED)],
    )?;
    let report = report.display().to_string();
    let red = file(directory.path(), "red.bmp", &plain([0xFF, 0, 0])?)?;
    let blue = file(directory.path(), "blue.bmp", &plain([0, 0, 0xFF])?)?;
    let preview =
        |arguments: &[&str]| printed(&[&["preview", "--backup", &report], arguments].concat());
    assert_eq!(
        preview(&[&blue])?,
        [
            SOURCE,
            "The picture of PM Off changes in 600 pages.",
            "Preview only; mcp startup-picture apply --apply writes 600 pages.",
        ],
        "the picture of the profile in use is shown already"
    );
    assert_eq!(
        preview(&["--profile", "PM1", &blue])?,
        [
            SOURCE,
            "The picture of PM1 changes in 600 pages.",
            "Custom Start-up Screen in PM1: from Off to On.",
            "Preview only; mcp startup-picture apply --apply writes 601 pages.",
        ]
    );
    assert_eq!(
        preview(&["--profile", "PM5", &red])?,
        [
            SOURCE,
            "PM5 holds this picture already.",
            "Custom Start-up Screen in PM5: from Off to On.",
            "Preview only; mcp startup-picture apply --apply writes 1 page.",
        ]
    );
    assert_eq!(
        preview(&[&red])?,
        [
            SOURCE,
            "PM Off holds this picture already.",
            "The backup already holds this picture, and it is shown; apply would write nothing.",
        ]
    );
    Ok(())
}

#[test]
fn without_a_profile_the_one_in_use_is_meant() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path(), Profile::Pm2, &[], &[])?;
    let red = file(directory.path(), "red.bmp", &plain([0xFF, 0, 0])?)?;
    let lines = printed(&["preview", "--backup", &report.display().to_string(), &red])?;
    assert_eq!(
        lines.get(1..3),
        Some(
            [
                "The picture of PM2 changes in 600 pages.".to_owned(),
                "Custom Start-up Screen: from Off to On.".to_owned(),
            ]
            .as_slice()
        )
    );
    Ok(())
}

#[test]
fn refusals_name_the_file_or_the_backup_to_take() -> TestResult {
    let directory = tempfile::tempdir()?;
    let without = directory.path().join("without");
    std::fs::create_dir(&without)?;
    let layout = BTreeMap::from([(10, 0), (0x4_F009, 0)]);
    let without = patched_backup(&without, &layout)?.display().to_string();
    let report = backup(directory.path(), Profile::PmOff, &[], &[])?
        .display()
        .to_string();
    let red = plain([0xFF, 0, 0])?;
    let good = file(directory.path(), "red.bmp", &red)?;

    let take_one =
        "the backup holds no start-up pictures; take one with mcp backup --startup-pictures";
    assert_eq!(refused(&["list", "--backup", &without])?, take_one);
    assert_eq!(
        refused(&["preview", "--backup", &without, &good])?,
        take_one
    );

    let save = |name: &str, bytes: &[u8]| -> Result<String, TestError> {
        let path = directory.path().join(name);
        std::fs::write(&path, bytes)?;
        Ok(path.display().to_string())
    };
    let bmp = red.to_bmp();
    // The header of a picture that is far larger than the bytes that are read of
    // it.
    let mut large = bmp.clone();
    large
        .get_mut(18..26)
        .ok_or("the size in the header")?
        .copy_from_slice(&[0x40, 0x1F, 0, 0, 0x70, 0x17, 0, 0]);
    large.resize(usize::try_from(LARGEST_FILE)? + 1, 0);
    for (name, bytes, reason) in [
        (
            "text.bmp",
            b"no picture".as_slice(),
            "this is no BMP file; save the picture as BMP, with 24 bits per pixel",
        ),
        (
            "large.bmp",
            &large,
            "the picture has 8000 by 6000 pixels; the radio shows 320 by 240",
        ),
        (
            "cut.bmp",
            bmp.get(..bmp.len() - 1).ok_or("a shorter file")?,
            "the BMP file ends before the last pixel",
        ),
    ] {
        let path = save(name, bytes)?;
        assert_eq!(
            refused(&["preview", "--backup", &report, &path])?,
            format!("{path}: {reason}")
        );
    }
    let missing = directory.path().join("missing.bmp").display().to_string();
    let reason = refused(&["preview", "--backup", &report, &missing])?;
    assert!(
        reason.starts_with(&format!("{missing} could not be read: ")),
        "{reason}"
    );
    Ok(())
}

#[test]
fn only_apply_needs_a_port_and_its_flag() -> TestResult {
    let words = ["apply", "--backup", "report.json", "red.bmp"];
    let unconfirmed = [["mcp", "startup-picture"].as_slice(), &words].concat();
    let unconfirmed: Vec<String> = unconfirmed.into_iter().map(str::to_owned).collect();
    let unconfirmed = parse(&unconfirmed).map_err(|error| error.kind());
    assert!(
        matches!(unconfirmed, Err(ErrorKind::MissingRequiredArgument)),
        "{unconfirmed:?}"
    );
    let apply = request(&[words.as_slice(), &["--apply"]].concat())?;
    assert!(run_offline(&apply).is_none(), "it needs a radio");
    let without_port = apply.validate_endpoint_selection(false);
    assert_eq!(
        without_port.map_err(|error| error.to_string()),
        Err("mcp startup-picture apply requires an explicit --port before mcp".to_owned())
    );
    apply.validate_endpoint_selection(true)?;
    for arguments in [
        &["list", "--backup", "report.json"][..],
        &["preview", "--backup", "report.json", "red.bmp"],
    ] {
        let request = request(arguments)?;
        request.validate_endpoint_selection(false)?;
        assert!(request.lines().is_some(), "{arguments:?}");
    }
    Ok(())
}

#[tokio::test]
async fn apply_opens_nothing_when_nothing_changes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(
        directory.path(),
        Profile::PmOff,
        &[Profile::PmOff],
        &[(Profile::PmOff, RED)],
    )?;
    let report = report.display().to_string();
    let red = file(directory.path(), "red.bmp", &plain([0xFF, 0, 0])?)?;
    let output = directory.path().join("picture-01");
    let captures = output.display().to_string();
    let request = request(&[
        "apply", "--apply", "--backup", &report, "--output", &captures, &red,
    ])?;
    let endpoint = SerialCandidate {
        path: "/dev/cu.no-such-radio".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_MAIN_PID),
    };
    let outcome = run_selected(&endpoint, DEFAULT_BAUD, &request).await;
    let expected = if cfg!(unix) {
        "the backup already holds this picture, and it is shown; nothing was opened"
    } else {
        "start-up picture updates require Unix private files and directory synchronization"
    };
    assert_eq!(
        outcome.map_err(|error| error.to_string()),
        Err(expected.to_owned())
    );
    assert!(!output.exists(), "a run that writes nothing leaves nothing");
    Ok(())
}

#[test]
fn apply_writes_the_picture_before_the_setting_that_shows_it() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path(), Profile::PmOff, &[], &[])?;
    // One pixel in the first page and one in the last differ from what is stored.
    let mut pixels = vec![0; plain([0; 3])?.to_rgb().len()];
    for pixel in [0, pixels.len() - 3] {
        *pixels.get_mut(pixel).ok_or("a pixel")? = 0xFF;
    }
    let picture = StartupPicture::from_rgb(&pixels)?;
    let selection = Selection {
        backup: report.clone(),
        profile: Some(Profile::Pm5),
        picture: file(directory.path(), "dots.bmp", &picture)?.into(),
    };
    let snapshot = Snapshot::load_for_usb_write(&report)?;
    let prepared = selection.prepare(&snapshot)?;
    assert_eq!((prepared.picture_pages, prepared.changed_pages()), (2, 3));
    let pages: Vec<(u32, bool)> = prepared
        .replacements
        .iter()
        .map(|page| {
            let changes = page.expected() != page.replacement();
            (page.page().address().as_u32(), changes)
        })
        .collect();
    assert_eq!(
        pages,
        [
            (1_673_216, true),
            (1_826_560, true),
            // The layout of the memory and the profile in use, compared only.
            (8, false),
            (0x4_F000, false),
            (0x5_A000, true),
        ]
    );
    let first = prepared.replacements.first().ok_or("a page")?;
    assert_eq!(
        first.replacement().get(..4),
        Some([0, 0xF8, 0, 0].as_slice())
    );
    assert_eq!(
        Value::Object(prepared.description()),
        json!({"startup_picture": {
            "slot": 5,
            "picture_pages": 2,
            "custom_startup_screen": {"before": "Off", "after": "On"},
        }})
    );
    let kind = PlanKind::StartupPicture;
    assert_eq!(kind.journal(), "startup-picture-journal.jsonl");
    Ok(())
}

#[test]
fn a_report_missing_a_picture_page_is_refused() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(directory.path(), Profile::PmOff, &[], &[])?;
    let mut document: Value = serde_json::from_slice(&std::fs::read(&report)?)?;
    let _last = document
        .pointer_mut("/backup/startup_pictures")
        .and_then(Value::as_array_mut)
        .ok_or("picture segments")?
        .pop();
    let truncated = directory.path().join("truncated.json");
    write_new(&truncated, &document)?;
    let refused = Snapshot::load(&truncated);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("start-up picture pages")),
        "{:?}",
        refused.err().map(|error| error.to_string())
    );
    Ok(())
}
