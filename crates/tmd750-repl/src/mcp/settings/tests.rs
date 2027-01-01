//! Lookups, listings and previews from backup fixtures, and what `apply` checks
//! before a radio is selected. Nothing here enumerates or opens an endpoint.

use std::collections::BTreeMap;

use clap::error::ErrorKind;
use kenwood_tmd750::memory::MenuFieldId;
use kenwood_tmd750::transport::{DEFAULT_BAUD, KENWOOD_VID, TMD750_MAIN_PID};

use super::*;
use crate::mcp::snapshot::tests::patched_backup;
use crate::mcp::{McpCommand, parse};

mod native_write;
mod ports;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// The byte that a field stores, in a profile unless the field is global.
type Stored = (MenuFieldId, Option<Profile>, u8);

/// A backup with PM Off in use, DV Data Mode off and both bands on the display.
/// Every other byte is `0x42` except the stored `values`.
fn backup(directory: &Path, values: &[Stored]) -> Result<PathBuf, TestError> {
    patched_backup(directory, &patches(values)?)
}

/// The bytes that such a backup does not fill with `0x42`, by their address.
fn patches(values: &[Stored]) -> Result<BTreeMap<u32, u8>, TestError> {
    let mut bytes = BTreeMap::from([(10, 0), (0x1A22, 0), (0x4_F009, 0)]);
    let one_band_shown = Profile::ALL.map(|profile| 0x5_0196 + profile.offset());
    bytes.extend(one_band_shown.map(|address| (address, 0)));
    for (field, profile, byte) in values {
        let address = field.field().descriptor.address(*profile)?;
        let _filler = bytes.insert(address.as_u32(), *byte);
    }
    Ok(bytes)
}

/// Beep Volume Level 5 in PM Off and Level 1 in PM1, with VOX off in both.
fn beeps(directory: &Path) -> Result<PathBuf, TestError> {
    let [off, first] = [Some(Profile::PmOff), Some(Profile::Pm1)];
    backup(
        directory,
        &[
            (MenuFieldId::RADIO_BEEP_VOLUME, off, 4),
            (MenuFieldId::RADIO_BEEP_VOLUME, first, 0),
            (MenuFieldId::RADIO_VOX, off, 0),
            (MenuFieldId::RADIO_VOX, first, 0),
        ],
    )
}

fn request(arguments: &[&str]) -> Result<SettingsRequest, TestError> {
    let arguments: Vec<String> = ["mcp", "settings"]
        .iter()
        .chain(arguments)
        .map(|argument| (*argument).to_owned())
        .collect();
    match parse(&arguments)? {
        McpCommand::Settings(request) => Ok(request),
        other => Err(format!("{other:?}").into()),
    }
}

/// What the offline command `mcp settings` with `arguments` prints.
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

#[test]
fn apply_needs_its_flag_real_changes_and_a_port() -> TestResult {
    let check = |change, port| {
        let request = request(&["apply", "--backup", "report.json", "--apply", change])?;
        assert!(request.lines().is_none(), "it needs a radio");
        let checked = request.validate_endpoint_selection(port);
        Ok::<_, TestError>(checked.map_err(|error| error.to_string()))
    };
    assert_eq!(check("921=3", true)?, Ok(()));
    assert_eq!(
        check("921=3", false)?,
        Err("mcp settings apply requires an explicit --port before mcp".to_owned())
    );
    for port in [true, false] {
        assert_eq!(
            check("921=9", port)?,
            Err("Menu 921 Beep Volume accepts Level 1 to Level 7".to_owned())
        );
    }
    let arguments = ["mcp", "settings", "apply", "--backup", "r.json", "921=3"];
    let unconfirmed = parse(&arguments.map(str::to_owned)).map_err(|error| error.kind());
    assert!(
        matches!(unconfirmed, Err(ErrorKind::MissingRequiredArgument)),
        "{unconfirmed:?}"
    );
    Ok(())
}

#[test]
fn offline_commands_need_no_port() -> TestResult {
    for arguments in [
        &["list"][..],
        &["describe", "921"],
        &["show", "--backup", "report.json"],
        &["compare", "--before", "one.json", "--after", "two.json"],
        &["compare", "--after", "two.json"],
        &["preview", "--backup", "report.json", "921=3"],
    ] {
        let request = request(arguments)?;
        request.validate_endpoint_selection(false)?;
        assert!(request.lines().is_some(), "{arguments:?}");
    }
    Ok(())
}

#[test]
fn list_finds_settings_by_words_and_menu_number() -> TestResult {
    let beep_volume = "BeepVolume: Menu 921 Beep Volume; accepts Level 1 to Level 7.";
    for arguments in [
        &["list", "beep", "volume"][..],
        &["list", "Volume Beep"],
        &["list", "921"],
        &["list", "Menu", "921"],
    ] {
        assert_eq!(printed(arguments)?, [beep_volume], "{arguments:?}");
    }
    let beeps = printed(&["list", "beep"])?;
    assert!(beeps.len() > 1, "an exact name hides no other: {beeps:?}");
    assert_eq!(printed(&["list"])?.len(), Setting::ALL.len());
    assert_eq!(
        refused(&["list", "warp", "speed"])?,
        "\"warp speed\": no setting has this name"
    );
    Ok(())
}

#[test]
fn describe_tells_what_a_setting_is() -> TestResult {
    let lines = printed(&["describe", "Beep", "Volume"])?;
    assert_eq!(
        lines,
        [
            "Menu 921 Beep Volume.",
            "At the radio under Configuration, Accessibility.",
            Setting::BeepVolume.description(),
            "Accepts Level 1 to Level 7.",
            "A new radio holds Level 5.",
            "Each profile holds a value of its own.",
            "Name for commands: BeepVolume.",
        ]
    );
    assert!(
        printed(&["describe", "vox"])?.contains(
            &"With On (AF) or On (Data) the radio may transmit by itself or call for help; \
          --allow-transmit accepts that."
                .to_owned()
        )
    );
    for (menu, value) in [("980", "Mass Storage"), ("650", "Terminal Mode")] {
        let line = format!(
            "With {value} the port in use can stop taking commands; --allow-disconnect accepts \
             that."
        );
        assert!(printed(&["describe", menu])?.contains(&line), "{line}");
    }
    let commands = "With other signs than letters, digits and -._~:/?=%+@, the operation panel \
                    can run a part of the text as a command; --allow-shell-commands accepts that.";
    for (name, may_run) in [("ReflectorHostsUrl", true), ("NtpServer", false)] {
        assert_eq!(
            printed(&["describe", name])?.contains(&commands.to_owned()),
            may_run,
            "{name}: a time server with such a sign is refused"
        );
    }
    let whole_radio = printed(&["describe", "ActiveProfile"])?;
    assert!(
        whole_radio
            .contains(&"One value for the whole radio, whichever profile is in use.".to_owned())
    );
    for (name, holds) in [
        ("145", "Empty in a new radio."),
        (
            "902",
            "A new radio holds HELLO !!, PM 1 in PM1, PM 2 in PM2, PM 3 in PM3, PM 4 in PM4, \
             PM 5 in PM5.",
        ),
    ] {
        assert!(
            printed(&["describe", name])?.contains(&holds.to_owned()),
            "{name}"
        );
    }
    let units = printed(&["describe", "972"])?;
    assert!(
        !units.iter().any(|line| line.starts_with("A new radio")),
        "it depends on the market: {units:?}"
    );
    let sentences = printed(&["describe", "405"])?;
    let titles = sentences.iter().filter(|line| line.starts_with("Menu 405"));
    assert_eq!(titles.count(), 6, "{sentences:?}");
    Ok(())
}

/// Every number of the radio's menu leads to its settings, to a command that
/// exists or to the radio.
#[test]
fn every_menu_number_leads_somewhere() -> TestResult {
    for menu in Menu::ALL {
        let number = menu.number();
        let command = command_of(*menu);
        if menu.settings().next().is_some() {
            assert_eq!(command, None, "{menu}");
            let listed = printed(&["list", number])?;
            let names: Vec<&str> = listed
                .iter()
                .filter_map(|line| Some(line.split_once(':')?.0))
                .collect();
            assert_eq!(
                names,
                menu.settings().map(Setting::name).collect::<Vec<_>>()
            );
            assert_eq!(named(number)?.len(), names.len(), "{menu}");
            continue;
        }
        let answer = refused(&["describe", number])?;
        assert!(answer.starts_with(&menu.to_string()), "{answer}");
        let Some(command) = command else {
            let dead_end = ["only be used at the radio", "has no command for it"];
            assert!(dead_end.iter().any(|end| answer.contains(end)), "{answer}");
            continue;
        };
        assert!(answer.ends_with(&format!("; use {command}")), "{answer}");
        if command.starts_with("mcp ") {
            let mut arguments: Vec<String> = command.split(' ').map(str::to_owned).collect();
            arguments.push("--help".to_owned());
            let help = parse(&arguments).map_err(|error| error.kind());
            assert!(matches!(help, Err(ErrorKind::DisplayHelp)), "{help:?}");
        } else {
            let parsed = crate::parse_command(command);
            assert!(matches!(parsed, Ok(Some(_))), "{command}: {parsed:?}");
        }
    }
    Ok(())
}

#[test]
fn show_prints_the_values_of_a_profile() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = beeps(directory.path())?.display().to_string();
    let source = "TM-D750 / 1.02 / K,2,1; profile in use: PM Off.";
    assert_eq!(
        printed(&["show", "--backup", &report, "921", "Vox"])?,
        [
            source,
            "Menu 921 Beep Volume: Level 5.",
            "Menu 150 VOX: Off.",
        ]
    );
    assert_eq!(
        printed(&["show", "--backup", &report, "--profile", "pm1", "921"])?,
        [source, "Values of PM1:", "Menu 921 Beep Volume: Level 1."]
    );
    assert_eq!(
        printed(&["show", "--backup", &report, "Profile1Name"])?,
        [source, "PM1 Name: \"BBBBBBBBBBBBBBBB\"."],
        "free text stands in quotation marks"
    );
    let everything = printed(&["show", "--backup", &report])?;
    assert_eq!(everything.len(), 1 + Setting::ALL.len());
    Ok(())
}

#[test]
fn a_d750_file_shows_what_its_backup_shows() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = beeps(directory.path())?.display().to_string();
    let file = directory.path().join("RADIO.D750").display().to_string();
    let export = [
        "mcp", "export", "d750", "--layout", "radio", "--backup", &report, "--out", &file,
    ];
    let export = parse(&export.map(str::to_owned))?;
    crate::mcp::run_offline(&export).ok_or("an offline command")??;
    assert_eq!(
        printed(&["show", "--backup", &file])?,
        printed(&["show", "--backup", &report])?
    );
    assert_eq!(
        printed(&["compare", "--before", &report, "--after", &file])?,
        ["Every setting holds the same value in both."]
    );
    Ok(())
}

#[test]
fn compare_lists_each_value_that_differs() -> TestResult {
    let [earlier, later] = [tempfile::tempdir()?, tempfile::tempdir()?];
    let [off, first] = [Some(Profile::PmOff), Some(Profile::Pm1)];
    let before = beeps(earlier.path())?.display().to_string();
    let after = backup(
        later.path(),
        &[
            (MenuFieldId::RADIO_BEEP_VOLUME, off, 2),
            (MenuFieldId::RADIO_BEEP_VOLUME, first, 6),
            (MenuFieldId::RADIO_VOX, off, 0),
            (MenuFieldId::RADIO_VOX, first, 0),
        ],
    )?
    .display()
    .to_string();
    assert_eq!(
        printed(&["compare", "--before", &before, "--after", &after])?,
        [
            "Menu 921 Beep Volume: from Level 5 to Level 3.",
            "Menu 921 Beep Volume in PM1: from Level 1 to Level 7.",
            "2 values differ.",
        ]
    );
    Ok(())
}

#[test]
fn compare_without_an_earlier_file_takes_a_new_radio() -> TestResult {
    let directory = tempfile::tempdir()?;
    let after = beeps(directory.path())?.display().to_string();
    let lines = printed(&["compare", "--after", &after])?;
    let of_the_first_two = |line: &&String| {
        line.starts_with("Menu 921 Beep Volume: ")
            || line.starts_with("Menu 921 Beep Volume in PM1: ")
    };
    assert_eq!(
        lines.iter().filter(of_the_first_two).collect::<Vec<_>>(),
        ["Menu 921 Beep Volume in PM1: from Level 5 to Level 1."],
        "PM Off holds the default, Level 5"
    );
    Ok(())
}

#[test]
fn a_kiss_route_from_a_backup_is_only_a_plan() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = backup(
        directory.path(),
        &[(
            MenuFieldId::RADIO_KISS_MODE_INTERFACE,
            Some(Profile::PmOff),
            0,
        )],
    )?;
    let lines = printed(&[
        "preview",
        "--backup",
        report.to_str().ok_or("report path")?,
        "984=USB (Panel)",
    ])?;
    assert_eq!(
        lines.get(1).map(String::as_str),
        Some("Planned change to Menu 984 KISS Interface: from USB (Main Unit) to USB (Panel)."),
        "preview and apply share the lines printed before opening the radio"
    );
    Ok(())
}

#[test]
fn preview_shows_what_changes_and_what_stays() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = beeps(directory.path())?.display().to_string();
    let source = "TM-D750 / 1.02 / K,2,1; profile in use: PM Off.";
    assert_eq!(
        printed(&[
            "preview",
            "--backup",
            &report,
            "--allow-transmit",
            "Beep Volume=level 3",
            "150=On (AF)",
        ])?,
        [
            source,
            "Planned change to Menu 921 Beep Volume: from Level 5 to Level 3.",
            "Planned change to Menu 150 VOX: from Off to On (AF).",
            "With Menu 150 VOX at On (AF) the radio may transmit by itself or call for help.",
            "Preview only; mcp settings apply --apply writes pages 0x50500.",
        ]
    );
    assert_eq!(
        printed(&[
            "preview",
            "--backup",
            &report,
            "--profile",
            "PM1",
            "921=1",
            "150=off",
            "PM1 Name=Home",
        ])?,
        [
            source,
            "Planned change to PM1 Name: from \"BBBBBBBBBBBBBBBB\" to \"Home\".",
            "The backup already holds Menu 921 Beep Volume in PM1 at Level 1.",
            "The backup already holds Menu 150 VOX in PM1 at Off.",
            "Preview only; mcp settings apply --apply writes pages 0x4F000.",
        ],
        "--profile leaves out what holds for the whole radio"
    );
    assert_eq!(
        printed(&["preview", "--backup", &report, "921=5"])?,
        [
            source,
            "The backup already holds Menu 921 Beep Volume at Level 5.",
            "The backup already holds these values; apply would write nothing.",
        ]
    );
    let with_command = printed(&[
        "preview",
        "--backup",
        &report,
        "--allow-shell-commands",
        "Reflector Hosts URL=http://example.com/a;b",
    ])?;
    assert_eq!(
        with_command.get(2).map(String::as_str),
        Some(
            "With Reflector Hosts URL at \"http://example.com/a;b\" the operation panel can run a \
             part of the text as a command."
        ),
        "{with_command:?}"
    );
    Ok(())
}

#[test]
fn refusals_name_what_helps_here() -> TestResult {
    let directory = tempfile::tempdir()?;
    let first = Some(Profile::Pm1);
    let report = backup(directory.path(), &[(MenuFieldId::RADIO_VOX, first, 1)])?
        .display()
        .to_string();
    for (arguments, reason) in [
        (
            &["150=On (AF)"][..],
            "Menu 150 VOX: with On (AF) the radio may transmit by itself or call for help; \
             --allow-transmit accepts that",
        ),
        (
            &["ActiveProfile=PM1"],
            "PM1 sets Menu 150 VOX to On (AF): then the radio may transmit by itself or call \
             for help; --allow-transmit accepts that",
        ),
        (
            &["--allow-transmit", "980=Mass Storage"],
            "Menu 980 USB Function: with Mass Storage the port in use can stop taking \
             commands; --allow-disconnect accepts that",
        ),
        (
            &["650=Terminal Mode"],
            "Menu 650 DV Gateway Mode: with Terminal Mode the port in use can stop taking \
             commands; --allow-disconnect accepts that",
        ),
        (
            &[
                "--allow-transmit",
                "--allow-disconnect",
                "Reflector Hosts URL=http://example.com/a;b",
            ],
            "Reflector Hosts URL: with \"http://example.com/a;b\" the operation panel can run a \
             part of the text as a command; --allow-shell-commands accepts that",
        ),
        (
            &["921=3", "beep volume=4"],
            "Menu 921 Beep Volume is listed twice",
        ),
        (
            &["--profile", "PM2", "PM1 Name=Home"],
            "--profile applies to settings that each profile holds; these hold one value for \
             the whole radio",
        ),
        (
            &["921"],
            "\"921\" is not SETTING=VALUE; quote a name or value with spaces",
        ),
        (
            &["405=On"],
            "\"405\": Menu 405 Sentence holds several settings: GpsSentenceGga, \
             GpsSentenceGll, GpsSentenceGsa, GpsSentenceGsv, GpsSentenceRmc, GpsSentenceVtg",
        ),
        (
            &["200=1"],
            "Menu 200 View List is not a setting; use mcp channels",
        ),
    ] {
        let arguments = [&["preview", "--backup", &report], arguments].concat();
        assert_eq!(refused(&arguments)?, reason);
    }
    Ok(())
}

#[tokio::test]
async fn apply_opens_nothing_when_nothing_changes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = beeps(directory.path())?.display().to_string();
    let output = directory.path().join("settings-01");
    let captures = output.display().to_string();
    let request = request(&[
        "apply", "--apply", "--backup", &report, "--output", &captures, "921=5",
    ])?;
    let endpoint = SerialCandidate {
        path: "/dev/cu.no-such-radio".to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(TMD750_MAIN_PID),
    };
    let outcome = run_selected(&endpoint, DEFAULT_BAUD, &request).await;
    let expected = if cfg!(unix) {
        "the backup already holds these values; nothing was opened"
    } else {
        "settings updates require Unix private files and directory synchronization"
    };
    assert_eq!(
        outcome.map_err(|error| error.to_string()),
        Err(expected.to_owned())
    );
    assert!(!output.exists(), "a run that writes nothing leaves nothing");
    Ok(())
}

#[test]
fn apply_hands_over_the_pages_it_relies_on() -> TestResult {
    let directory = tempfile::tempdir()?;
    let snapshot = Snapshot::load_for_usb_write(&beeps(directory.path())?)?;
    let changes = [
        Setting::BeepVolume.to("Level 3")?,
        Setting::BeepVolume.to("Level 2")?.in_profile(Profile::Pm1),
        Setting::Profile2Name.to("Car")?,
    ];
    let write = Write::new(snapshot, &changes, Some(Interface::MainUnitUsb), false)?;
    let pages = write.pages();
    assert_eq!(pages.kind.journal(), "settings-journal.jsonl");
    let written: Vec<(u32, bool)> = pages
        .replacements
        .iter()
        .map(|page| {
            let changes = page.expected() != page.replacement();
            (page.page().address().as_u32(), changes)
        })
        .collect();
    assert_eq!(
        written,
        [
            (8, false),
            (0x4_F000, true),
            (0x5_0500, true),
            (0x5_2500, true)
        ],
        "the first page names the layout of the memory"
    );
    assert_eq!(
        Value::Object(description(&write.settings, &write.plan)),
        json!({"settings": [
            {"setting": "BeepVolume", "slot": 0, "before": "Level 5", "after": "Level 3"},
            {"setting": "BeepVolume", "slot": 1, "before": "Level 1", "after": "Level 2"},
            {"setting": "Profile2Name", "slot": null, "before": "BBBBBBBBBBBBBBBB", "after": "Car"},
        ]})
    );
    Ok(())
}
