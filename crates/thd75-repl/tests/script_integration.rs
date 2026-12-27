//! Runs of the program with a scripted radio (`--mock-radio`, which needs the
//! feature `testing`) and a script of commands, whose output is checked.

#![cfg(feature = "testing")]

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use cli_console::accessibility::check_output;
use cli_console::testing::closed_pipe;

use {
    aprs as _, aprs_is as _, aprs_station as _, ax25_codec as _, clap as _,
    dstar_gateway_core as _, durable_file as _, kenwood_schema as _, kenwood_transport as _,
    kiss_link as _, kiss_tnc as _, mmdvm as _, nmea_codec as _, proptest as _, rustyline as _,
    time as _, tokio as _, tracing as _,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("scripts")
}

fn run_with_script(
    fixture: &str,
    scenario: &str,
) -> Result<(bool, String, String), Box<dyn std::error::Error>> {
    run_with_script_args(fixture, scenario, &[])
}

/// [`run_with_script`] with more options.
fn run_with_script_args(
    fixture: &str,
    scenario: &str,
    extra: &[&str],
) -> Result<(bool, String, String), Box<dyn std::error::Error>> {
    let script = fixtures_dir().join(fixture);
    let mut args = vec![
        "--script".to_string(),
        script.to_str().ok_or("fixture path is utf8")?.to_string(),
        "--mock-radio".to_string(),
        scenario.to_string(),
    ];
    args.extend(extra.iter().map(|s| (*s).to_string()));
    let output = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .args(&args)
        .output()?;
    let stdout = String::from_utf8_lossy_owned(output.stdout);
    let stderr = String::from_utf8_lossy_owned(output.stderr);
    Ok((output.status.success(), stdout, stderr))
}

#[test]
fn cat_monitor_restores_streaming_and_reports_health() -> TestResult {
    let (ok, report, errors) = run_with_script("monitor.txt", "monitor")?;
    assert!(ok, "{report}\n{errors}");
    assert!(check_output(&report).is_ok(), "{report}");
    for expected in [
        "Usage: monitor [positive whole seconds]",
        "Band B: busy",
        "Band B S-meter: S5",
        "CAT monitor stopped.",
        "CAT link: up",
        "Failed exchanges: 0, including 0 timeouts",
        "Missed CAT notifications: 0",
        "Band A frequency: 145.0 megahertz",
        "Goodbye.",
    ] {
        assert!(report.contains(expected), "missing {expected} in {report}");
    }
    Ok(())
}

#[test]
fn watch_battery_finishes_a_bounded_run_and_stops_on_read_error() -> TestResult {
    let (ok, report, errors) = run_with_script("battery.txt", "battery")?;
    assert!(ok, "{report}\n{errors}");
    assert!(check_output(&report).is_ok(), "{report}");
    assert_eq!(report.matches("Usage: health").count(), 4, "{report}");
    let (bounded, unbounded) = report
        .split_once("d75> quiet")
        .ok_or("missing quiet command")?;
    assert!(!bounded.contains("Battery read failed:"), "{bounded}");
    assert_eq!(
        unbounded.matches("Battery read failed:").count(),
        1,
        "{unbounded}"
    );
    for expected in [
        "Battery sample 1: Full",
        "Battery sample 2: Charging",
        "Completed samples: 2.",
        "Last battery level: Charging",
        "Last CAT latency:",
        "Longest CAT latency:",
        "Battery read failed:",
        "Completed samples: 0.",
        "Reconnect attempts: 0, restored: 0",
        "Failed exchanges: 1, including 0 timeouts",
        "Missed CAT notifications: 0",
        "Band A frequency: 145.0 megahertz",
        "Goodbye.",
    ] {
        assert!(report.contains(expected), "missing {expected} in {report}");
    }
    Ok(())
}

#[test]
fn quiet_cat_monitor_still_announces_restoration() -> TestResult {
    let (ok, report, errors) = run_with_script("monitor_quiet.txt", "monitor")?;
    assert!(ok, "{report}\n{errors}");
    assert!(check_output(&report).is_ok(), "{report}");
    assert!(
        !report.contains("Band B: busy") && !report.contains("S-meter:"),
        "{report}"
    );
    assert!(
        report.contains("CAT monitor stopped.") && report.contains("145.0 megahertz"),
        "{report}"
    );
    Ok(())
}

struct BackupDirectory(PathBuf);

impl Drop for BackupDirectory {
    fn drop(&mut self) {
        let _cleaned = std::fs::remove_dir_all(&self.0);
    }
}

impl BackupDirectory {
    fn run(&self, args: &[&str]) -> std::io::Result<std::process::Output> {
        Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
            .current_dir(&self.0)
            .args(["--mock-radio", "no-discovery", "backup"])
            .args(args)
            .output()
    }
}

fn backup_images() -> Result<(kenwood_thd75::MemoryImage, Vec<u8>), Box<dyn std::error::Error>> {
    use kenwood_thd75::file::{ConfigFileModel, ConfigHeader};
    use kenwood_thd75::memory::ChannelEntry;
    use kenwood_thd75::protocol::programming::TOTAL_SIZE;
    use kenwood_thd75::types::{
        ChannelDisplayName, ChannelMode, Frequency, MemoryChannelBand, MemoryGroup, StoredChannel,
    };
    use kenwood_thd75::{MemoryImage, RadioConfig, RegularChannel};

    let mut current = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    let mut writer = current.channels_mut();
    for number in RegularChannel::all() {
        writer.set(&ChannelEntry::empty(number))?;
    }
    let mut backup = current.clone();
    backup.write_region(0x1071, &[1, 3])?;
    let mut record = StoredChannel::from_bytes(&[0; StoredChannel::BYTE_SIZE])?;
    record.receive_frequency = Frequency::new(145_000_000);
    record.mode = ChannelMode::Fm;
    backup.channels_mut().set(&ChannelEntry::new_programmed(
        RegularChannel::new(9)?,
        ChannelDisplayName::new("Park")?,
        record,
        MemoryChannelBand::Vhf,
        MemoryGroup::new(2)?,
        false,
    )?)?;
    let header = ConfigHeader::new(ConfigFileModel::ThD75A);
    Ok((current, RadioConfig::new(header, backup).to_bytes()))
}

#[test]
fn offline_profiles_compare_selected_fields_without_discovery_or_overwrite() -> TestResult {
    let (current, bytes) = backup_images()?;
    let path = std::env::temp_dir().join(format!("thd75-profile-test-{}", std::process::id()));
    std::fs::create_dir(&path)?;
    let scratch = BackupDirectory(path);
    std::fs::write(scratch.0.join("current.bin"), current.as_raw())?;
    std::fs::write(scratch.0.join("saved.d75"), &bytes)?;
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
            .current_dir(&scratch.0)
            .env("XDG_STATE_HOME", &scratch.0)
            .env("LOCALAPPDATA", &scratch.0)
            .args(["--mock-radio", "no-discovery", "profile"])
            .args(args)
            .output()
    };
    for (args, expected) in [
        (&["list"][..], "Saved profiles: 0."),
        (&["fields"], "beep-volume: Beep volume"),
        (
            &["import", "Travel", "saved.d75", "beep"],
            "Saved settings: 1.",
        ),
        (
            &["import", "home", "current.bin", "beep", "beep-volume"],
            "Saved settings: 2.",
        ),
        (&["list"], "Saved profiles: 2."),
        (&["inspect", "travel"], "Beep (beep): On."),
        (&["compare", "home", "travel"], "Differences: 2."),
        (&["diff", "travel", "current.bin"], "Beep: Off to On."),
        (&["diff", "travel", "saved.d75"], "Changed settings: 0."),
        (&["journal"], "No pending profile change."),
    ] {
        let result = run(args)?;
        let report = String::from_utf8(result.stdout)?;
        assert!(
            result.status.success(),
            "{args:?}: {report} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(check_output(&report).is_ok(), "{report}");
        assert!(report.contains(expected), "missing {expected} in {report}");
    }
    for args in [
        &["import", "travel", "current.bin", "beep"][..],
        &["import", "emergency", "current.bin", "unknown"],
        &["preview", "home"],
        &["apply", "home"],
        &["rollback"],
        &["accept"],
    ] {
        assert!(
            !run(args)?.status.success(),
            "offline action passed: {args:?}"
        );
    }
    assert!(
        String::from_utf8(run(&["inspect", "travel"])?.stdout)?.contains("Beep (beep): On."),
        "profile replaced"
    );
    assert_eq!(std::fs::read(scratch.0.join("saved.d75"))?, bytes);
    assert_eq!(
        std::fs::read(scratch.0.join("current.bin"))?,
        current.as_raw()
    );
    Ok(())
}

#[test]
fn profile_dispatch_keeps_live_changes_disarmed_after_offline_commands() -> TestResult {
    let path = std::env::temp_dir().join(format!("thd75-profile-script-{}", std::process::id()));
    std::fs::create_dir(&path)?;
    let scratch = BackupDirectory(path);
    std::fs::write(
        scratch.0.join("profile.txt"),
        concat!(
            "help profile\n",
            "profile fields\n",
            "profile list\n",
            "profile save mobile beep beep\n",
            "profile apply mobile\n",
            "profile rollback\n",
            "quit\n"
        ),
    )?;
    let result = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .current_dir(&scratch.0)
        .args(["--mock-radio", "startup", "--script", "profile.txt"])
        .output()?;
    let report = String::from_utf8(result.stdout)?;
    assert!(
        result.status.success(),
        "{report} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(check_output(&report).is_ok(), "{report}");
    for expected in [
        "profile preview home",
        "Supported settings: 16.",
        "Saved profiles: 0.",
        "Duplicate setting beep.",
        "Use profile preview mobile first.",
        "Review the pending change with profile journal first.",
        "Goodbye.",
    ] {
        assert!(report.contains(expected), "missing {expected} in {report}");
    }
    Ok(())
}

#[test]
fn malformed_menu_field_keeps_the_raw_backup_diff_and_returns_failure() -> TestResult {
    let (current, _) = backup_images()?;
    let mut malformed = current.clone();
    malformed.write_region(0x639, &[0x40])?;
    malformed.write_region(0x1071, &[2])?;
    let path = std::env::temp_dir().join(format!("thd75-invalid-backup-{}", std::process::id()));
    std::fs::create_dir(&path)?;
    let scratch = BackupDirectory(path);
    std::fs::write(scratch.0.join("current.bin"), current.as_raw())?;
    std::fs::write(scratch.0.join("malformed.bin"), malformed.as_raw())?;
    let result = scratch.run(&["diff", "current.bin", "malformed.bin"])?;
    let report = String::from_utf8(result.stdout)?;
    let errors = String::from_utf8(result.stderr)?;
    assert!(!result.status.success(), "malformed setting accepted");
    assert!(
        errors.contains("radio.Beep") && errors.contains("boolean byte 2"),
        "{errors}"
    );
    assert!(check_output(&report).is_ok(), "{report}");
    assert_eq!(
        report.lines().collect::<Vec<_>>(),
        [
            "Memory page 0006. First difference at 0x639. Changed bytes: 1.",
            "Memory page 0010. First difference at 0x1071. Changed bytes: 1.",
            "Changed pages: 2.",
        ]
    );
    Ok(())
}

#[test]
fn offline_backup_queries_compare_and_preview_without_writes() -> TestResult {
    let (current, bytes) = backup_images()?;
    let path = std::env::temp_dir().join(format!("thd75-backup-test-{}", std::process::id()));
    std::fs::create_dir(&path)?;
    let scratch = BackupDirectory(path);
    let original = scratch.0.join("current.bin");
    let saved = scratch.0.join("saved.d75");
    std::fs::write(&original, current.as_raw())?;
    std::fs::write(&saved, &bytes)?;
    let mut vfo = current.clone();
    vfo.write_region(0x639, &[0x40])?;
    std::fs::write(scratch.0.join("vfo.bin"), vfo.as_raw())?;
    for (args, expected) in [
        (
            &["diff", "current.bin", "vfo.bin"][..],
            &[
                "Memory page 0006. First difference at 0x639. Changed bytes: 1.",
                "Changed pages: 1.",
                "Changed settings: 0. Group names: 0. Channels: 0.",
            ][..],
        ),
        (
            &["diff", "current.bin", "saved.d75"][..],
            &["Changed settings: 2. Group names: 0. Channels: 1.", "Park"][..],
        ),
        (
            &["preview", "current.bin", "saved.d75", "radio.Beep"],
            &[
                "radio.Beep: off to on",
                "Selected changes: 1. Pages affected: 1.",
            ],
        ),
        (
            &[
                "channels",
                "saved.d75",
                "--name",
                "park",
                "--group",
                "2",
                "--mode",
                "fm",
                "--sort",
                "frequency",
            ],
            &["Park", "Matching channels: 1"],
        ),
        (
            &["channels", "saved.d75", "--duplicates"],
            &["Matching channels: 0"],
        ),
        (
            &["channels", "saved.d75", "--hz", "144000000"],
            &["Matching channels: 0"],
        ),
    ] {
        let result = scratch.run(args)?;
        let report = String::from_utf8(result.stdout)?;
        assert!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(check_output(&report).is_ok(), "{report}");
        for expected in expected {
            assert!(report.contains(expected), "missing {expected} in {report}");
        }
    }
    for args in [
        ["channels", "saved.d75", "--group", "30"],
        ["preview", "current.bin", "saved.d75", "unknown.Field"],
    ] {
        let invalid = scratch.run(&args)?;
        assert!(
            !invalid.status.success(),
            "invalid command passed: {args:?}"
        );
    }
    let truncated = scratch.0.join("truncated.d75");
    std::fs::write(&truncated, current.as_raw())?;
    let invalid = scratch.run(&["channels", "truncated.d75"])?;
    assert!(
        !invalid.status.success(),
        "missing configuration header accepted"
    );
    assert_eq!(std::fs::read(original)?, current.as_raw());
    assert_eq!(std::fs::read(saved)?, bytes);
    Ok(())
}

#[test]
fn channel_plans_preview_offline_and_an_invalid_edit_disarms_apply() -> TestResult {
    let (current, saved) = backup_images()?;
    let path = std::env::temp_dir().join(format!("thd75-plan-test-{}", std::process::id()));
    std::fs::create_dir(&path)?;
    let scratch = BackupDirectory(path);
    let raw = scratch.0.join("current.bin");
    let config = scratch.0.join("saved.d75");
    let csv = scratch.0.join("local.csv");
    let export = concat!(
        "Output Freq,Input Freq,Offset,Uplink Tone,Downlink Tone,Call,",
        "Location,County,State,Modes,Digital Access\n",
        "145,144.4,-,100.0,,Park,Example,,,FM,\n",
        "443,448,+,88.5,CSQ,W2AW,Example,,,FM,\n"
    );
    std::fs::write(&raw, current.as_raw())?;
    std::fs::write(&config, &saved)?;
    std::fs::write(&csv, export)?;
    for (args, expected) in [
        (
            &["plan", "current.bin", "rows", "local.csv"][..],
            "RepeaterBook rows: 2",
        ),
        (
            &["plan", "saved.d75", "compare", "local.csv"],
            "input and signaling differ",
        ),
        (
            &["plan", "current.bin", "import", "local.csv", "2=5", "3=9"],
            "Changed channels: 2.",
        ),
        (
            &["plan", "saved.d75", "correct", "local.csv", "9=input"],
            "Shift Minus",
        ),
        (
            &["plan", "saved.d75", "edit", "9", "name=City%20Park"],
            "City Park",
        ),
        (
            &["plan", "current.bin", "restore", "saved.d75", "8-9"],
            "Park",
        ),
        (&["plan", "saved.d75", "delete", "9"], "after: empty"),
    ] {
        let result = scratch.run(args)?;
        let report = String::from_utf8(result.stdout)?;
        assert!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(check_output(&report).is_ok(), "{report}");
        assert!(report.contains(expected), "missing {expected} in {report}");
    }
    let script = scratch.0.join("edit.txt");
    std::fs::write(
        &script,
        concat!(
            "channel load current.bin\n",
            "channel create 5 band=vhf hz=145100000 name=LOCAL\n",
            "channel preview\n",
            "channel edit 5 unknown=1\n",
            "channel apply\n",
            "channel rollback\n",
            "quit\n"
        ),
    )?;
    let result = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .current_dir(&scratch.0)
        .args(["--mock-radio", "startup", "--script", "edit.txt"])
        .output()?;
    let report = String::from_utf8(result.stdout)?;
    assert!(
        result.status.success(),
        "{report}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(check_output(&report).is_ok(), "{report}");
    assert_eq!(
        report.matches("Changed channels: 1.").count(),
        2,
        "{report}"
    );
    assert!(
        report.contains("There is no channel change to write."),
        "{report}"
    );
    assert!(
        report.contains("No channel rollback is available."),
        "{report}"
    );
    assert_eq!(std::fs::read(raw)?, current.as_raw());
    assert_eq!(std::fs::read(config)?, saved);
    assert_eq!(std::fs::read_to_string(csv)?, export);
    Ok(())
}

#[test]
fn diagnosis_closes_without_recovery_or_serial_disclosure() -> TestResult {
    let result = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .args(["--mock-radio", "diagnose", "--diagnose"])
        .output()?;
    let report = String::from_utf8(result.stdout)?;
    assert!(result.status.success(), "{:?}", result.stderr);
    assert!(
        report.contains("Firmware: 1.03.AZM (Azimuth)") && report.contains("Port closed"),
        "{report}"
    );
    assert!(!report.contains("SYN00001"), "serial leaked");
    assert!(check_output(&report).is_ok(), "{report}");
    let failed = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .args(["--mock-radio", "empty", "--diagnose"])
        .output()?;
    let error = String::from_utf8(failed.stderr)?;
    assert!(
        !failed.status.success() && error.contains("ID model check failed"),
        "{error}"
    );
    Ok(())
}

/// The two sessions of the README, with a scripted radio for each.
#[test]
fn the_readme_shows_what_the_program_prints() -> TestResult {
    let readme = include_str!("../README.md").replace("\r\n", "\n");
    let sessions = readme.split("\n```text\n").skip(1);
    let sessions: Vec<_> = sessions
        .filter_map(|rest| rest.split("```").next())
        .collect();
    let [status, session, ..] = sessions[..] else {
        return Err("the README has no sessions".into());
    };

    let output = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .args(["--mock-radio", "status", "status"])
        .stdin(Stdio::null())
        .output()?;
    let printed = String::from_utf8(output.stdout)?.replace("mock:status", "/dev/cu.usbmodem101");
    let mut rest = printed.as_str();
    for part in status.split("...\n") {
        let (between, after) = rest
            .split_once(part)
            .ok_or_else(|| format!("not printed:\n{part}\n--- but:\n{rest}"))?;
        assert_eq!(
            between.is_empty(),
            rest.len() == printed.len(),
            "lines are left out only where the README says so:\n{between}"
        );
        rest = after;
    }
    assert_eq!(rest, "Goodbye.\n", "the README ends before the end");

    // The test listens for one second only.
    let session = session.replace("monitor 30", "monitor 1");
    let commands = session
        .lines()
        .filter_map(|line| line.strip_prefix("d75> "));
    let script = commands.collect::<Vec<_>>().join("\n");
    let path = std::env::temp_dir().join(format!("thd75-readme-{}.txt", std::process::id()));
    std::fs::write(&path, script)?;
    let output = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .args(["--mock-radio", "session", "--script"])
        .arg(&path)
        .output();
    std::fs::remove_file(&path)?;
    let printed = String::from_utf8(output?.stdout)?;
    let (_start, printed) = printed
        .split_once('\n')
        .ok_or("the session prints no first line")?;
    assert_eq!(printed, session, "the README shows another session");
    Ok(())
}

#[test]
fn cat_basics_script_lints_clean() -> TestResult {
    let (ok, stdout, stderr) = run_with_script("cat_basics.txt", "simple")?;
    assert!(
        ok,
        "expected clean exit; stdout={stdout:?} stderr={stderr:?}"
    );
    let lint_result = check_output(&stdout);
    assert!(
        lint_result.is_ok(),
        "stdout violates accessibility rules: {lint_result:#?}\nstdout:\n{stdout}"
    );

    assert!(
        stdout.starts_with("Connected to TH-D75 firmware 1.03 on mock:simple.\nd75> band\n"),
        "a script starts after one line:\n{stdout}"
    );
    assert!(
        stdout.contains("Radio model: TH-D75"),
        "missing radio model line in stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("Operation band: A"),
        "missing band read line in stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("USB audio output: Audio"),
        "missing USB output read line in stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("Goodbye."),
        "missing goodbye line:\n{stdout}"
    );
    Ok(())
}

#[test]
fn own_callsigns_can_be_changed_and_a_destination_only_shown() -> TestResult {
    let (ok, report, errors) = run_with_script("callsigns.txt", "callsigns")?;
    assert!(ok, "{report}\n{errors}");
    assert!(check_output(&report).is_ok(), "{report}");
    let usage = "Error: callsign takes a slot 1 through 6, then optionally CALL [MEMO] or none";
    assert_eq!(report.matches(usage).count(), 4, "{report}");
    let width = "Error: a callsign has up to 8 and a memo up to 4 ASCII characters, no comma";
    assert_eq!(report.matches(width).count(), 3, "{report}");
    for expected in [
        "Callsign MY1: N0CALL (D75A)",
        "Callsign MY3: unset",
        "Callsign MY1 set to W1AW (ID75)",
        "Callsign MY2 set to W1AW\n",
        "Callsign MY6 cleared",
        "Selected callsign slot: MY1",
        "Selected callsign slot set to MY2",
        "Error: slot takes no argument or one slot 1 through 6",
        "Error: urcall only shows the destination. See help urcall.",
        "Error: Band A: FO command not available in current radio mode",
        "Band B destination: REF030CL",
        "Goodbye.",
    ] {
        assert!(report.contains(expected), "missing {expected:?}:\n{report}");
    }
    Ok(())
}

/// `tnc kiss` keeps the band and is for a program on the other interface.
#[test]
fn the_tnc_is_changed_for_the_radio_and_for_another_program() -> TestResult {
    let (ok, report, errors) = run_with_script("tnc.txt", "tnc")?;
    assert!(ok, "{report}\n{errors}");
    assert!(check_output(&report).is_ok(), "{report}");
    let answers: Vec<_> = report
        .lines()
        .skip(1)
        .filter(|line| !line.starts_with("d75> "))
        .collect();
    let expected = [
        "TNC mode: off on Band A",
        "TNC mode set to APRS on Band B",
        "TNC mode set to KISS on Band B",
        "The program on the interface of Menu 983 has the packets now.",
        "TNC mode set to off on Band A",
        "Error: KISS mode uses the interface that Menu 983 names, and that is the one of",
        "Continued: this connection; set the menu to the one of the program that sends",
        "Continued: and receives the packets",
        "Error: unknown TNC mode: mmdvm",
        "Valid modes: off, aprs, kiss. For APRS by this program use aprs start.",
        "Goodbye.",
    ];
    assert_eq!(answers, expected, "{report}");
    Ok(())
}

#[test]
fn a_session_without_a_reader_ends_before_its_next_command() -> TestResult {
    let output = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .args(["--mock-radio", "simple", "--script"])
        .arg(fixtures_dir().join("cat_basics.txt"))
        .env("RUST_LOG", "kenwood_thd75::radio=debug")
        .stdout(closed_pipe()?)
        .output()?;
    let messages = String::from_utf8(output.stderr)?;
    assert_eq!(output.status.code(), Some(1), "{messages}");
    assert!(
        messages.contains("cmd=AE") && !messages.contains("cmd=BC"),
        "only the startup may reach the radio: {messages}"
    );
    assert_eq!(
        messages.matches("Error: ").count(),
        1,
        "the failure is reported once: {messages}"
    );
    assert!(
        messages.contains("\nError: stdout output failed: "),
        "{messages}"
    );
    Ok(())
}

#[test]
fn a_requested_log_is_announced_and_holds_the_session() -> TestResult {
    let root = std::env::temp_dir().join(format!("thd75-log-test-{}", std::process::id()));
    std::fs::create_dir(&root)?;
    let scratch = BackupDirectory(root);
    let output = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .args(["--log-level", "debug", "--mock-radio", "simple", "--script"])
        .arg(fixtures_dir().join("cat_basics.txt"))
        .env_remove("RUST_LOG")
        .env("HOME", &scratch.0)
        .env("XDG_STATE_HOME", &scratch.0)
        .env("LOCALAPPDATA", &scratch.0)
        .output()?;
    let report = String::from_utf8(output.stdout)?;
    assert!(output.status.success(), "{report}");
    assert!(output.stderr.is_empty(), "events must stay in the file");
    let (announcement, _session) = report
        .split_once("\nConnected to TH-D75")
        .ok_or("the session did not start")?;
    let announcement = announcement.replace("\nContinued: ", "");
    let path = announcement
        .strip_prefix("Log file:")
        .ok_or("the log was not announced")?
        .trim_start();
    assert!(path.contains("thd75-repl.log."), "{path}");
    let log = std::fs::read_to_string(path)?;
    assert!(log.contains("cmd=BC"), "{log}");
    Ok(())
}

#[test]
fn piped_transmit_refusal_preserves_the_next_command() -> TestResult {
    let commands: [&[&str]; 3] = [
        &["beaconmode", "auto"],
        &["aprs", "start", "N0CALL", "a", "7"],
        &["aprs", "start", "N0CALL", "a", "7", "digi"],
    ];
    for command in commands {
        let mut child = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
            .args(["--mock-radio", "simple"])
            .args(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().ok_or("piped input was not attached")?;
        input.write_all(b"band\nifout\nid\nquit\n")?;
        drop(input);
        let result = child.wait_with_output()?;
        let stdout = String::from_utf8(result.stdout)?;
        let stderr = String::from_utf8(result.stderr)?;
        assert!(
            result.status.success(),
            "stdout={stdout:?}, stderr={stderr:?}"
        );
        assert!(
            stdout.contains("transmit commands require --yes in script mode"),
            "{stdout}"
        );
        assert!(
            stdout.contains("Operation band: A"),
            "confirmation consumed the next command: {stdout}"
        );
        assert!(
            stdout.contains("USB audio output: Audio"),
            "radio command order changed: {stdout}"
        );
        assert!(
            stdout.contains("Goodbye."),
            "the piped command stream did not finish: {stdout}"
        );
    }
    Ok(())
}

#[test]
fn terminal_mode_guard_intercepts_cat_commands() -> TestResult {
    // A command would only wait for an answer that never comes.
    let (_ok, stdout, stderr) = run_with_script("terminal_mode.txt", "mmdvm")?;

    assert!(
        stdout.starts_with("Connected on mock:mmdvm. The radio is in DV Gateway mode"),
        "{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("Error: mode does not work in DV Gateway mode.\nSet Menu 650 to Off"),
        "the command is not answered with what to do:\n{stdout}"
    );
    assert!(
        !stdout.contains("timed out"),
        "CAT command timed out instead of being intercepted by the guard:\n{stdout}"
    );
    let lint_result = check_output(&stdout);
    assert!(
        lint_result.is_ok(),
        "terminal-mode stdout violates rules: {lint_result:#?}\nstdout:\n{stdout}"
    );
    Ok(())
}

#[test]
fn terminal_mode_takeover_after_cat_proof_is_detected() -> TestResult {
    // The radio still names its model, but no longer its firmware.
    let (_ok, stdout, stderr) = run_with_script("terminal_mode.txt", "mmdvm_takeover")?;

    assert!(
        stdout.contains("The radio is in DV Gateway mode"),
        "{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("Set Menu 650 to Off"),
        "the command is not answered with what to do:\n{stdout}"
    );
    assert!(
        !stdout.contains("timed out"),
        "post-CAT takeover timed out instead of reaching the MMDVM guard:\n{stdout}"
    );
    let lint_result = check_output(&stdout);
    assert!(
        lint_result.is_ok(),
        "takeover stdout violates rules: {lint_result:#?}\nstdout:\n{stdout}"
    );
    Ok(())
}

#[test]
fn dstar_checks_the_terminal_modem_then_preserves_the_cat_guard() -> TestResult {
    let (ok, stdout, stderr) = run_with_script("terminal_mode_dstar_start.txt", "dstar")?;
    assert!(ok, "{stdout}\n{stderr}");
    assert!(
        stdout.contains("Mode: D-STAR. Transmitting: no. Free slots: 127."),
        "{stdout}"
    );
    assert!(
        stdout.contains("The radio stays in DV Gateway mode."),
        "{stdout}"
    );
    assert!(
        stdout.contains("Error: mode does not work in DV Gateway mode."),
        "{stdout}"
    );
    assert!(!stdout.contains("timed out"), "{stdout}");
    assert!(check_output(&stdout).is_ok(), "{stdout}");
    Ok(())
}

#[test]
fn dstar_refuses_cat_foreign_modems_and_unconfirmed_mode_changes() -> TestResult {
    for (scenario, expected) in [
        (
            "startup",
            "needs a radio that is in DV Gateway mode on this connection",
        ),
        (
            "dstar_foreign",
            "The answer of another modem does not count.",
        ),
        (
            "dstar_other_version",
            "the D-STAR configuration is for another modem",
        ),
        ("dstar_idle", "the modem is in mode idle"),
    ] {
        let (ok, stdout, stderr) = run_with_script("terminal_mode_dstar_start.txt", scenario)?;
        assert!(!ok, "{scenario} yielded a false successful check: {stdout}");
        assert!(stderr.contains(expected), "{scenario}: {stderr}");
        assert!(!stdout.contains("The D-STAR modem works"), "{stdout}");
    }
    Ok(())
}

#[test]
fn dstar_reflector_request_stops_before_mock_construction_or_radio_writes() -> TestResult {
    let (ok, stdout, stderr) = run_with_script_args(
        "terminal_mode_dstar_start.txt",
        "unknown-scenario",
        &["dstar", "start", "N0CALL", "REF030C"],
    )?;
    assert!(!ok, "reflector startup must fail");
    assert!(
        stderr.contains("dstar start cannot link a reflector"),
        "{stderr}"
    );
    assert!(
        !stderr.contains("Unknown mock scenario"),
        "mock construction preceded preflight: {stderr}"
    );
    assert!(stdout.is_empty(), "radio startup must not run: {stdout}");
    Ok(())
}

#[test]
fn invalid_dstar_identity_stops_before_transport_discovery() -> TestResult {
    let output = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .args([
            "--port",
            "/nonexistent-kenwood-preflight-port",
            "dstar",
            "start",
            "N0,CALL",
        ])
        .output()?;
    let stderr = String::from_utf8(output.stderr)?;
    assert!(!output.status.success(), "invalid identity must fail");
    assert!(stderr.contains("invalid callsign"), "{stderr}");
    assert!(
        output.stdout.is_empty(),
        "discovery and startup output must not run"
    );
    Ok(())
}

#[test]
fn cli_help_and_rejected_arguments_use_bounded_ascii_output() -> TestResult {
    let help = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .env("CLICOLOR_FORCE", "1")
        .arg("--help")
        .output()?;
    assert!(help.status.success(), "help must succeed");
    let help = String::from_utf8(help.stdout)?;
    assert!(help.contains("Usage:"), "{help}");
    for line in help.lines() {
        assert!(
            line.len() <= 80 && line.bytes().all(|byte| (32..=126).contains(&byte)),
            "{line:?}"
        );
    }
    let error = Command::new(env!("CARGO_BIN_EXE_thd75-repl"))
        .arg(format!("--unknown-{}{}", char::from(27), "x".repeat(100)))
        .output()?;
    assert!(!error.status.success(), "unknown CLI argument must fail");
    let error = String::from_utf8(error.stderr)?;
    assert!(error.starts_with("Error:"), "{error}");
    for line in error.lines() {
        assert!(
            line.len() <= 80 && line.bytes().all(|byte| (32..=126).contains(&byte)),
            "{line:?}"
        );
    }
    Ok(())
}

#[test]
fn every_command_of_aprs_mode_is_run() -> TestResult {
    // Without --yes a script cannot transmit. The bytes that a command sends
    // are tested in the library; this test is about its arguments.
    let (ok, stdout, stderr) = run_with_script_args("aprs_tx.txt", "aprs", &["--yes"])?;
    assert!(
        ok,
        "expected clean exit; stdout={stdout:?} stderr={stderr:?}"
    );

    for expected in [
        "Entering APRS mode as N0CALL-7",
        "Usage: monitor",
        "Position beacon sent: 40.5000, -60.2500 (Portable).",
        "Compressed position beacon sent: 40.5000, -60.2500.",
        "Mic-E beacon sent: 40.5000, -60.2500, 25 knots, course 90.",
        "Object TESTOBJ sent at 40.5100, -60.2400.",
        "Status sent: QRV testing",
        // No beacon is due, because the commands before have just sent one.
        "Motion updated.",
        "Error: usage: position <latitude> <longitude> [comment].",
        "Status beacon sent.",
        "Message 1 for W1AW waits: Hello there",
        "No stations heard yet.",
        "Usage: igate <filter> <hops> <heard> <sender> <internet>",
        "Error: heard is no number: invalid digit found in string",
        "APRS mode stopped. The other commands work again.",
    ] {
        assert!(
            stdout.contains(expected),
            "missing {expected:?} in stdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }

    assert_eq!(
        stdout.matches("Error: unknown command ").count(),
        1,
        "only nosuch is unknown:\n{stdout}"
    );

    let lint_result = check_output(&stdout);
    assert!(
        lint_result.is_ok(),
        "APRS transmit stdout violates accessibility rules: {lint_result:#?}\nstdout:\n{stdout}"
    );
    Ok(())
}

#[test]
fn help_all_script_runs_without_crash() -> TestResult {
    let (ok, stdout, stderr) = run_with_script("help_all.txt", "startup")?;
    assert!(
        ok,
        "help dispatch failed: stdout={stdout:?}, stderr={stderr:?}"
    );
    assert!(
        stdout.contains("d75> help all"),
        "script did not reach help dispatch: {stdout}"
    );
    assert!(
        stdout.contains("Syntax: gps <on or off> <on or off>"),
        "help all omitted an unrelated command's detailed help: {stdout}"
    );
    assert!(
        stdout.contains("Syntax: confirm [on or off]"),
        "help all omitted confirmation help: {stdout}"
    );
    assert!(
        stdout.contains("Goodbye."),
        "help script did not finish: {stdout}"
    );
    let lint_result = check_output(&stdout);
    assert!(
        lint_result.is_ok(),
        "help output violates rules: {lint_result:#?}\n{stdout}"
    );
    Ok(())
}

#[test]
fn offline_history_tracks_one_channel_across_raw_sd_and_subdirectory_backups() -> TestResult {
    use std::time::{Duration, SystemTime};
    let (current, saved) = backup_images()?;
    let root = std::env::temp_dir().join(format!("thd75-history-test-{}", std::process::id()));
    std::fs::create_dir(&root)?;
    let scratch = BackupDirectory(root);
    let nested = scratch.0.join("version");
    std::fs::create_dir(&nested)?;
    for (name, bytes, seconds) in [
        ("first.bin", current.as_raw(), 0),
        ("damaged.d75", current.as_raw(), 10),
        ("second.D75", saved.as_slice(), 20),
        ("version/memory.bin", current.as_raw(), 30),
    ] {
        let path = scratch.0.join(name);
        std::fs::write(&path, bytes)?;
        let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000 + seconds);
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)?
            .set_modified(modified)?;
    }
    std::fs::write(scratch.0.join("ignore.csv"), b"ignored")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(scratch.0.join("first.bin"), scratch.0.join("ignored.bin"))?;
    let output = scratch.run(&["history", ".", "--channel", "9"])?;
    let report = String::from_utf8(output.stdout)?;
    assert!(output.status.success(), "{report}");
    assert!(check_output(&report).is_ok(), "{report}");
    for expected in [
        "Reviewed 3 backups. Skipped 1.",
        "1 added, 0 edited, 0 removed.",
        "0 added, 0 edited, 1 removed.",
        "Skipped unreadable backup.",
        "Park",
    ] {
        assert!(report.contains(expected), "{expected} missing in {report}");
    }
    assert_eq!(report.matches("Channel 9 empty").count(), 2, "{report}");
    let invalid = scratch.run(&["history", ".", "--channel", "1000"])?;
    assert!(!invalid.status.success(), "out-of-range slot accepted");
    let groups = scratch.run(&["plan", "first.bin", "group", "2=Local", "29=South"])?;
    let text = String::from_utf8(groups.stdout)?;
    assert!(groups.status.success(), "{text}");
    assert!(text.contains("2 group names changed."), "{text}");
    assert_eq!(
        std::fs::read(scratch.0.join("first.bin"))?,
        current.as_raw()
    );
    assert_eq!(std::fs::read(scratch.0.join("second.D75"))?, saved);
    Ok(())
}
