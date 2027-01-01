//! The programs in `examples`, run as their documentation says.
//!
//! `terminal`, `reflector` and `over_bluetooth` are left out, because they need
//! a second connection. What an example prints can be private, so a check only
//! names what is missing.

use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kenwood_tmd750::{MemoryPart, Setting};

use crate::checks::tasks::{interface, prepare};
use crate::checks::{Failure, Findings, TestResult};
use crate::support::{ClockBefore, LikeNew, connected, on_a_radio_like_new};

/// A command of Cargo for this package.
fn cargo(subcommand: &str) -> Command {
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let mut command = Command::new(env!("CARGO"));
    let _command = command.args([subcommand, "--quiet", "--manifest-path", manifest]);
    command
}

/// Runs examples in the folder of the test.
struct Examples<'a> {
    folder: &'a Path,
    findings: &'a mut Findings,
}

impl Examples<'_> {
    /// The command for an example.
    fn command(&self, name: &str) -> Command {
        println!("  {name}");
        let mut command = cargo("run");
        let _command = command
            .current_dir(self.folder)
            .args(["--example", name, "--"]);
        command
    }

    /// Check that an example ends without an error and prints each of
    /// `expected`.
    fn prints(&mut self, name: &str, arguments: &[&str], expected: &[&str]) {
        let output = self.command(name).args(arguments).output();
        if let Some(output) = self.findings.value(name, output) {
            let error = String::from_utf8_lossy(&output.stderr);
            let is_done = output.status.success();
            self.findings.holds(is_done, format!("{name}: {error}"));
            self.has(name, &output.stdout, expected);
        }
    }

    /// Start an example, send it Ctrl-C after some seconds, and check that it
    /// has printed each of `expected`. This returns how it ended, or `None` when
    /// it had to be killed.
    fn interrupted(
        &mut self,
        name: &str,
        expected: &[&str],
    ) -> Result<Option<ExitStatus>, Failure> {
        let mut program = self.command(name).stdout(Stdio::piped()).spawn()?;
        sleep(Duration::from_secs(5));
        let runs = program.try_wait()?.is_none();
        self.findings.holds(runs, format!("{name} ended by itself"));
        if runs {
            // Cargo has become the example, so this is its number.
            let number = program.id().to_string();
            let _sent = Command::new("kill").args(["-INT", &number]).status()?;
        }
        let ended = (0..100).find_map(|_| {
            sleep(Duration::from_millis(100));
            program.try_wait().ok().flatten()
        });
        program.kill()?;
        let output = program.wait_with_output()?;
        self.has(name, &output.stdout, expected);
        Ok(ended)
    }

    /// Check that an example has printed each of `expected`.
    fn has(&mut self, name: &str, printed: &[u8], expected: &[&str]) {
        let printed = String::from_utf8_lossy(printed);
        for text in expected {
            let what = format!("{name} does not print {text:?}");
            self.findings.holds(printed.contains(text), what);
        }
    }
}

#[tokio::test]
#[ignore = "changes a connected TM-D750, and puts it back"]
async fn every_example_works() -> TestResult {
    if connected()?.endpoint().uses_bluetooth() {
        println!("nothing was tried: this needs a USB port, where the examples look first");
        return Ok(());
    }
    // None of them is built while the radio waits.
    if !cargo("build").arg("--examples").status()?.success() {
        return Err("the examples do not build".into());
    }
    let parts = [MemoryPart::ReceivedLists];
    on_a_radio_like_new("examples", &parts, async |like_new, findings| {
        the_data_comes_to_this_port(like_new).await?;
        examples_end_by_themselves(&like_new.folder, findings);
        the_clock_is_that_of_the_computer(like_new, findings).await?;
        // Another program can only be sent Ctrl-C here.
        if cfg!(unix) {
            examples_end_with_ctrl_c(like_new, findings).await?;
        }
        Ok(())
    })
    .await
}

/// `position` and `packets` need a menu that names a connected port, and a new
/// radio names the one of the main unit.
async fn the_data_comes_to_this_port(like_new: &mut LikeNew) -> TestResult {
    let port = interface(&like_new.tm_d750)?.menu_value();
    let changes = [
        Setting::BuiltInGps.to("On")?,
        Setting::GpsOutputInterface.to(port)?,
        Setting::KissInterface.to(port)?,
    ];
    let file = like_new.folder.join("ports.d750");
    let _report = like_new.tm_d750.change_settings(file, changes).await?;
    Ok(())
}

/// Those that read, and those that change something and put it back.
fn examples_end_by_themselves(folder: &Path, findings: &mut Findings) {
    let mut examples = Examples { folder, findings };
    examples.prints("identify", &[], &["TM-D750", "Serial number: ", "Clock: "]);
    examples.prints("status", &[], &["Band A", "Band B", "TNC: "]);
    examples.prints("position", &[], &[]);
    examples.prints("settings", &["beep", "volume"], &["Beep Volume: Level 5"]);
    examples.prints(
        "backup",
        &["new.d750"],
        &["The radio is saved in new.d750."],
    );

    let quieter = ["beep.d750", "Beep Volume=Level 3", "920=Off"];
    let done = ["Beep Volume: Level 5 -> Level 3", "Beep: On -> Off"];
    examples.prints("change_settings", &quieter, &done);
    let channel = ["channel.d750", "987", "Test"];
    examples.prints("channel", &channel, &["were changed", "channel.d750"]);
    examples.prints("erase_received", &["received.d750"], &[]);
    let empty = ["0 APRS stations", "0 APRS messages", "0 D-STAR calls"];
    examples.prints("received", &[], &empty);

    examples.prints("backup", &["changed.d750"], &["changed.d750"]);
    examples.prints("d750_channels", &["changed.d750"], &["987: ", "\"Test\""]);
    let louder = ["Beep Volume: Level 3 -> Level 5", "Beep: Off -> On"];
    examples.prints("restore", &["restored.d750", "new.d750"], &louder);
}

/// `clock` sets the clock, and then it gets its own time again.
async fn the_clock_is_that_of_the_computer(
    like_new: &mut LikeNew,
    findings: &mut Findings,
) -> TestResult {
    let mut radio = like_new.tm_d750.connect().await?;
    let clock = ClockBefore::read(&mut radio).await?;
    radio.close().await?;
    let folder = &like_new.folder;
    Examples { folder, findings }.prints("clock", &[], &[]);

    let mut radio = like_new.tm_d750.connect().await?;
    let shown = radio.get_real_time_clock().await?.to_unix_time();
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let seconds = i64::try_from(now)?.abs_diff(shown);
    findings.holds(seconds < 60, format!("the clock differs by {seconds} s"));
    clock.put_back(&mut radio).await?;
    radio.close().await?;
    Ok(())
}

/// Those that go on until Ctrl-C. `packets` needs band A on the display and in
/// FM.
async fn examples_end_with_ctrl_c(like_new: &mut LikeNew, findings: &mut Findings) -> TestResult {
    let mut radio = like_new.tm_d750.connect().await?;
    prepare(&mut radio).await?;
    radio.close().await?;
    let folder = &like_new.folder;
    let mut examples = Examples { folder, findings };
    let ended = examples.interrupted("watch", &["Band A", "Band B"])?;
    examples.findings.holds(ended.is_some(), "watch goes on");
    // An error here would leave the radio in KISS mode.
    let ended = examples.interrupted("packets", &[])?;
    let in_order = ended.is_some_and(|status| status.success());
    examples
        .findings
        .holds(in_order, "packets ends with an error");
    examples.prints("status", &[], &["TNC: off"]);
    Ok(())
}
