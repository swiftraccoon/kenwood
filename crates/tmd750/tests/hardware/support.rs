//! The connected radio, and how a test leaves it as it was.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kenwood_tmd750::memory::dr::DrSelection;
use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind};
use kenwood_tmd750::memory::restore::{OperatingModes, RestorePlan};
use kenwood_tmd750::memory::vfo::{VfoBand, VfoMemory};
use kenwood_tmd750::settings::{Difference, Settings};
use kenwood_tmd750::transport::{SerialCandidate, discover_serial, other_ports};
use kenwood_tmd750::types::{MemoryChannelAddress, RealTimeClock};
use kenwood_tmd750::{
    Change, Channels, Configuration, D750File, MemoryPart, Profile, Radio, Setting, TmD750,
};
use kenwood_transport::Transport;
use tokio::sync::{Mutex, MutexGuard};
use tokio::time::Instant;

use crate::checks::commands::BANDS;
use crate::checks::one_call::{changed_in, regions_with};
use crate::checks::records::plain;
use crate::checks::steps::{PRIORITY, REPEATERS};
use crate::checks::{Failure, Findings, TestResult, lists};
use crate::reading::{Reading, readings};

/// The name of the file with what the radio held before a test, until the radio
/// holds that again.
const NOT_PUT_BACK: &str = "not put back.d750";

/// Its name afterwards.
const PUT_BACK: &str = "before.d750";

/// Wait until no other test uses the radio.
pub(crate) async fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::const_new(());
    TURN.lock().await
}

/// The value of an environment variable, which is `what`.
fn variable(name: &str, what: &str) -> Result<String, Failure> {
    std::env::var(name).map_err(|_| format!("set {name} to {what}").into())
}

/// The radio that `TMD750_PORT` names.
pub(crate) fn connected() -> Result<TmD750, Failure> {
    let port = variable("TMD750_PORT", "a port of the radio")?;
    #[cfg(feature = "bluetooth")]
    if let Ok(address) = port.parse() {
        return Ok(TmD750::bluetooth_at(address)?);
    }
    Ok(TmD750::at(&port)?)
}

/// The first of the [`other_ports`] of the radio.
pub(crate) fn other_usb_port(tm_d750: &TmD750) -> Result<Option<SerialCandidate>, Failure> {
    let ports = discover_serial()?;
    let others = other_ports(tm_d750.endpoint(), &ports);
    Ok(others.into_iter().next().cloned())
}

/// The clock of the radio at one moment. No file holds it.
pub(crate) struct ClockBefore {
    at: Instant,
    shown: RealTimeClock,
}

impl ClockBefore {
    /// Wait until the clock shows another second.
    pub(crate) async fn read<T: Transport>(radio: &mut Radio<T>) -> Result<Self, Failure> {
        let first = radio.get_real_time_clock().await?;
        loop {
            let shown = radio.get_real_time_clock().await?;
            if shown != first {
                let at = Instant::now();
                return Ok(Self { at, shown });
            }
        }
    }

    /// Set the clock to the time that it would show if nobody had set it.
    pub(crate) async fn put_back<T: Transport>(self, radio: &mut Radio<T>) -> TestResult {
        let passed = self.at.elapsed().as_secs() + 1;
        let seconds = self.shown.to_unix_time() + i64::try_from(passed)?;
        let clock = RealTimeClock::from_unix_time(seconds)?;
        tokio::time::sleep_until(self.at + Duration::from_secs(passed)).await;
        radio.set_real_time_clock(clock).await?;
        Ok(())
    }
}

/// A radio that has the settings and channels of a new one for the time of a
/// test.
pub(crate) struct LikeNew {
    /// The radio.
    pub(crate) tm_d750: TmD750,
    /// The folder for the files of the test.
    pub(crate) folder: PathBuf,
}

/// Run `checks` on the connected radio with the settings and channels of a new
/// one, and put back what it held. `parts` is what else the checks change.
///
/// The radio keeps its profile, the function of its USB port, Bluetooth on or
/// off, its networks, paired devices and lists. TX Inhibit (Menu 110) is on in
/// every profile.
pub(crate) async fn on_a_radio_like_new(
    name: &str,
    parts: &[MemoryPart],
    checks: impl AsyncFnOnce(&mut LikeNew, &mut Findings) -> TestResult,
) -> TestResult {
    let _turn = turn().await;
    let backups = variable("TMD750_BACKUPS", "a folder for backups of the radio")?;
    let backups = PathBuf::from(backups);
    std::fs::create_dir_all(&backups)?;
    require_put_back(&backups)?;
    let mut radio = LikeNew {
        tm_d750: connected()?,
        folder: backups.join(format!("{name}-{}", seconds()?)),
    };
    std::fs::create_dir(&radio.folder)?;
    let saved = radio.folder.join(NOT_PUT_BACK);
    println!("{name}: the radio is saved in {}", radio.folder.display());

    let read_before = readings(&mut radio.tm_d750.connect().await?).await?;
    let _report = radio
        .tm_d750
        .change_memory_with(&saved, parts, |memory| {
            let before = memory.clone();
            like_new(memory)?;
            require_restorable(before, memory.clone())
        })
        .await?;
    let mut findings = Findings::default();
    let outcome = checks(&mut radio, &mut findings).await;
    let _done = findings.value(name, outcome);
    let outcome = put_back(&mut radio.tm_d750, &saved, &read_before).await;
    let _done = findings.value(format!("NOT PUT BACK: {}", saved.display()), outcome);
    findings.conclude()
}

/// Refuse to change the radio while it may hold what an earlier test needed:
/// the next backup would take that for its owner's settings.
fn require_put_back(backups: &Path) -> TestResult {
    for folder in std::fs::read_dir(backups)? {
        let saved = folder?.path().join(NOT_PUT_BACK);
        if saved.exists() {
            return Err(format!(
                "a test was interrupted, and what the radio held before is still in {0}. \
                 Set TMD750_PUT_BACK to this file and run an_interrupted_test_is_undone, \
                 or rename the file when the radio is in order",
                saved.display()
            )
            .into());
        }
    }
    Ok(())
}

/// Refuse to change a radio with a profile that shows one band and has the
/// other one as PTT band. No restore puts that back, because the radio stops
/// answering when it is to transmit there.
fn require_restorable(before: Configuration, changed: Configuration) -> TestResult {
    let [before, changed] = [Settings::new(before)?, Settings::new(changed)?];
    let plan = RestorePlan::new(&changed, &before, &[], OperatingModes::Restore)?;
    let is_kept = |setting| plan.kept().iter().any(|kept| kept.setting() == setting);
    if is_kept(Setting::ControlBand)
        || is_kept(Setting::PttBand)
        || !plan.kept_displays().is_empty()
    {
        return Err(
            "a profile hides its PTT band. Show both bands in every profile, or select the \
             band that is shown"
                .into(),
        );
    }
    Ok(())
}

/// Put back what the radio held before a test, which is in the file `saved`,
/// and check that it holds it: its memory, and what the commands read. A file
/// called [`NOT_PUT_BACK`] is then called [`PUT_BACK`].
///
/// This first ends a transmission that the test can have left. When that fails,
/// the memory is put back all the same, as far as the radio lets it.
pub(crate) async fn put_back(
    tm_d750: &mut TmD750,
    saved: &Path,
    read_before: &[Reading],
) -> TestResult {
    let ended = end_transmission(tm_d750).await;
    let back = put_memory_back(tm_d750, saved, read_before).await;
    match (ended, back) {
        (Err(ended), Err(back)) => {
            Err(format!("{back}; before that, the radio took no RX: {ended}").into())
        }
        (ended, back) => ended.and(back),
    }
}

async fn end_transmission(tm_d750: &mut TmD750) -> TestResult {
    let mut radio = tm_d750.connect().await?;
    let ended = radio.receive().await;
    let closed = radio.close().await;
    ended?;
    closed?;
    Ok(())
}

async fn put_memory_back(
    tm_d750: &mut TmD750,
    saved: &Path,
    read_before: &[Reading],
) -> TestResult {
    let before = Configuration::from_d750(&D750File::from_bytes(&std::fs::read(saved)?)?)?;
    let parts = before.parts();
    let now = seconds()?;
    let file = |name: &str| saved.with_file_name(format!("{name}-{now}.d750"));
    let report = tm_d750.restore_with(file("after"), saved, &parts).await?;
    let kept: Vec<Change> = report
        .kept()
        .iter()
        .filter_map(Difference::to_change)
        .map(Change::allow_transmit)
        .map(Change::allow_disconnect)
        .map(Change::allow_shell_commands)
        .collect();
    let _report = tm_d750.change_settings(file("kept"), kept).await?;

    let regions = regions_with(&parts);
    let memory = tm_d750.read_memory(&regions).await?;
    let changed = changed_in(&before, &memory, &regions)?;
    if !changed.is_empty() {
        return Err(format!("the memory differs at {changed:?}").into());
    }
    let read_now = readings(&mut tm_d750.connect().await?).await?;
    let mut pairs = read_before.iter().zip(&read_now);
    if let Some((reading, _)) = pairs.find(|(before, now)| before != now) {
        return Err(format!("{} reports another value", reading.command).into());
    }
    if saved.ends_with(NOT_PUT_BACK) {
        std::fs::rename(saved, saved.with_file_name(PUT_BACK))?;
    }
    Ok(())
}

/// The time in seconds, for names that no earlier file has.
fn seconds() -> Result<u64, Failure> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

/// Give the radio the settings of a new one, and as channels only the priority
/// channel on [`PRIORITY`]. DR mode gets the [`REPEATERS`], with the first of
/// them selected.
fn like_new(memory: &mut Configuration) -> TestResult {
    memory.change_settings(factory_defaults()?)?;
    lists::clear_channels(memory)?;
    let mut channels = Channels::read(memory)?;
    channels.set(MemoryChannelAddress::Priority, plain(PRIORITY)?)?;
    channels.store(memory)?;

    lists::set_repeaters(memory, &REPEATERS)?;
    let repeaters = RepeaterList::read(memory, RepeaterListKind::Repeater)?;
    let (first, _record) = repeaters.iter().next().ok_or("no repeater is stored")?;
    for profile in Profile::ALL {
        for band in BANDS {
            DrSelection::new(first).store(memory, profile, band)?;
        }
        let mut vfo = VfoMemory::read(memory, profile)?;
        for band in VfoBand::ALL {
            let (lower, end) = band.range_mhz();
            vfo.set_limits(band, lower, end - 1)?;
        }
        vfo.store(memory)?;
    }
    Ok(())
}

/// The factory defaults of the settings, with TX Inhibit on and beacons only by
/// command. A value with which the radio transmits by itself is left out.
fn factory_defaults() -> Result<Vec<Change>, Failure> {
    let mut changes = Vec::new();
    for setting in Setting::ALL.iter().copied() {
        for profile in Profile::ALL {
            let value = match setting {
                Setting::ActiveProfile | Setting::Bluetooth | Setting::UsbFunction => None,
                Setting::TxInhibit => Some("On"),
                Setting::AprsBeaconMethod => Some("Manual"),
                _ => setting.factory_default_in(profile),
            };
            let Some(change) = value.map(|value| setting.to(value)).transpose()? else {
                continue;
            };
            if change.effect().is_some() {
                continue;
            }
            if setting.is_per_profile() {
                changes.push(change.in_profile(profile));
            } else if profile == Profile::PmOff {
                changes.push(change);
            }
        }
    }
    Ok(changes)
}

/// Those of the checks `names` that have what `TMD750_ONLY` says in their
/// names, or all of them.
pub(crate) fn wanted(names: &[&'static str]) -> Vec<&'static str> {
    let part = std::env::var("TMD750_ONLY").unwrap_or_default();
    let mut wanted = names.to_vec();
    wanted.retain(|name| name.contains(&part));
    if wanted.is_empty() {
        println!("nothing was tried: no check of this test has {part} in its name");
    } else if wanted.len() < names.len() {
        let (wanted, all) = (wanted.len(), names.len());
        println!("TMD750_ONLY={part}: {wanted} of {all} checks");
    }
    wanted
}

/// Runs the [`wanted`] checks on a radio like new, over one connection and each
/// after [`prepare`](crate::checks::tasks::prepare). When one cannot go on, the
/// next one starts, as long as the radio answers.
macro_rules! check_commands {
    ($name:literal, [$($check:path),+ $(,)?]) => {{
        let wanted = $crate::support::wanted(&[$(stringify!($check)),+]);
        if wanted.is_empty() {
            return Ok(());
        }
        $crate::support::on_a_radio_like_new($name, &[], async |like_new, findings| {
            let mut radio = like_new.tm_d750.connect().await?;
            $(if wanted.contains(&stringify!($check)) {
                println!("  {}", stringify!($check));
                $crate::checks::tasks::prepare(&mut radio).await?;
                let outcome = $check(&mut radio, findings).await;
                let _done = findings.value(stringify!($check), outcome);
            })+
            radio.close().await?;
            Ok(())
        })
        .await
    }};
}

/// A new folder in `parent` for the files of one check. Two checks can use the
/// same name for a file.
pub(crate) fn folder_of(check: &str, parent: &Path) -> Result<PathBuf, Failure> {
    let name = check.rsplit("::").next().unwrap_or(check);
    let folder = parent.join(name);
    std::fs::create_dir(&folder)?;
    Ok(folder)
}

/// Runs the [`wanted`] checks of calls that do a whole task on a radio like
/// new, each after [`prepare`](crate::checks::tasks::prepare) and with a folder
/// of its own. `$parts` is what else they change. When one cannot go on, the
/// next one starts, as long as the radio answers.
macro_rules! check_tasks {
    ($name:literal, $parts:expr, [$($check:path),+ $(,)?]) => {{
        let wanted = $crate::support::wanted(&[$(stringify!($check)),+]);
        if wanted.is_empty() {
            return Ok(());
        }
        $crate::support::on_a_radio_like_new($name, $parts, async |like_new, findings| {
            $(if wanted.contains(&stringify!($check)) {
                println!("  {}", stringify!($check));
                let mut radio = like_new.tm_d750.connect().await?;
                $crate::checks::tasks::prepare(&mut radio).await?;
                radio.close().await?;
                let folder = $crate::support::folder_of(stringify!($check), &like_new.folder)?;
                let outcome = $check(&mut like_new.tm_d750, &folder, findings).await;
                let _done = findings.value(stringify!($check), outcome);
            })+
            Ok(())
        })
        .await
    }};
}

pub(crate) use {check_commands, check_tasks};
