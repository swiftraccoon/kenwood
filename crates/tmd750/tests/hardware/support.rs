//! The connected radio, and how a test leaves it as it was.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use kenwood_tmd750::memory::dr::DrSelection;
use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind};
use kenwood_tmd750::memory::vfo::{VfoBand, VfoMemory};
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::transport::{RadioPort, SerialCandidate, discover_serial};
use kenwood_tmd750::types::{
    BandControl, BandDisplay, CatMemoryChannelRecord, MemoryChannelAddress, SelectableTncMode,
    VolumeLevel,
};
use kenwood_tmd750::{
    Band, Change, Channels, Configuration, MemoryPart, Profile, Radio, Setting, TmD750, UsbRole,
};
use kenwood_transport::Transport;
use tokio::sync::{Mutex, MutexGuard};

use crate::checks::commands::BANDS;
use crate::checks::one_call::{changed_in, regions_with};
use crate::checks::records::plain;
use crate::checks::steps::{PRIORITY, REPEATERS};
use crate::checks::tuning::fm;
use crate::checks::{Failure, Findings, TestResult, lists};
use crate::reading::{Reading, readings};

/// Wait until no other test uses the radio.
pub(crate) async fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::const_new(());
    TURN.lock().await
}

/// The value of an environment variable, which is `what`.
fn variable(name: &str, what: &str) -> Result<String, Failure> {
    std::env::var(name).map_err(|_| format!("set {name} to {what}").into())
}

/// The radio at the port that `TMD750_PORT` names.
pub(crate) fn connected() -> Result<TmD750, Failure> {
    let port = variable("TMD750_PORT", "a USB port of the radio")?;
    Ok(TmD750::at(&port)?)
}

/// Which USB port of the radio this is.
pub(crate) fn role(tm_d750: &TmD750) -> Result<UsbRole, Failure> {
    let ports = discover_serial()?;
    let port = ports.iter().find(|port| port.path == tm_d750.port());
    let role = port.and_then(SerialCandidate::usb_role);
    Ok(role.ok_or("the port is gone")?)
}

/// What the menus call this port.
pub(crate) fn interface(tm_d750: &TmD750) -> Result<&'static str, Failure> {
    Ok(match role(tm_d750)? {
        UsbRole::OperationPanel => "USB (Panel)",
        _ => "USB (Main Unit)",
    })
}

/// A radio that has the settings and channels of a new one for the time of a test.
pub(crate) struct LikeNew {
    /// The radio.
    pub(crate) tm_d750: TmD750,
    /// The folder for the files of the test.
    pub(crate) folder: PathBuf,
}

impl LikeNew {
    /// Connect, and turn the volume down. The radio takes it from the knobs of its
    /// panel at every start.
    pub(crate) async fn connect(&mut self) -> Result<Radio<RadioPort>, Failure> {
        let mut radio = self.tm_d750.connect().await?;
        for band in BANDS {
            radio.set_volume(band, VolumeLevel::new(0)?).await?;
        }
        Ok(radio)
    }

    /// Put back what the radio held before, and check that it holds it.
    async fn put_back(
        &mut self,
        parts: &[MemoryPart],
        before: &Configuration,
        read_before: &[Reading],
    ) -> TestResult {
        let file = |name: &str| self.folder.join(name);
        let report = self
            .tm_d750
            .restore_with(file("after.d750"), file("before.d750"), parts)
            .await?;
        let kept: Vec<Change> = report
            .kept()
            .iter()
            .filter_map(Difference::to_change)
            .map(|change| change.allow_transmit().allow_disconnect())
            .collect();
        let _report = self
            .tm_d750
            .change_settings(file("kept.d750"), kept)
            .await?;

        let regions = regions_with(parts);
        let now = self.tm_d750.read_memory(&regions).await?;
        let changed = changed_in(before, &now, &regions)?;
        if !changed.is_empty() {
            return Err(format!("the memory differs at {changed:?}").into());
        }
        let read_now = readings(&mut self.tm_d750.connect().await?).await?;
        let mut pairs = read_before.iter().zip(&read_now);
        match pairs.find(|(before, now)| before != now) {
            Some((reading, _)) => Err(format!("{} reports another value", reading.command).into()),
            None => Ok(()),
        }
    }
}

/// Run `checks` on the connected radio with the settings and channels of a new one,
/// and put back what it held. `parts` is what else the checks change.
///
/// The radio keeps its profile, the function of its USB port, its networks, paired
/// devices and lists. TX Inhibit (Menu 110) is on in every profile.
pub(crate) async fn on_a_radio_like_new(
    name: &str,
    parts: &[MemoryPart],
    checks: impl AsyncFnOnce(&mut LikeNew, &mut Findings) -> TestResult,
) -> TestResult {
    let _turn = turn().await;
    let backups = variable("TMD750_BACKUPS", "a folder for backups of the radio")?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let mut radio = LikeNew {
        tm_d750: connected()?,
        folder: PathBuf::from(backups).join(format!("{name}-{now}")),
    };
    std::fs::create_dir_all(&radio.folder)?;
    let saved = radio.folder.join("before.d750");
    println!("{name}: the radio is saved in {}", saved.display());

    let read_before = readings(&mut radio.tm_d750.connect().await?).await?;
    let before = radio
        .tm_d750
        .change_memory_with(&saved, parts, like_new)
        .await?
        .into_value();
    let mut findings = Findings::default();
    let outcome = checks(&mut radio, &mut findings).await;
    let _done = findings.value(name, outcome);
    let outcome = radio.put_back(parts, &before, &read_before).await;
    let what = format!("NOT PUT BACK, restore {}", saved.display());
    let _done = findings.value(what, outcome);
    findings.conclude()
}

/// Give the radio the settings of a new one, and as channels only the priority
/// channel on [`PRIORITY`]. DR mode gets the [`REPEATERS`], with the first of them
/// selected. This returns what the radio held.
fn like_new(memory: &mut Configuration) -> Result<Configuration, Failure> {
    let before = memory.clone();
    memory.change_settings(factory_defaults()?)?;
    lists::clear_channels(memory)?;
    let mut channels = Channels::read(memory)?;
    let record = CatMemoryChannelRecord::from_channel(plain(PRIORITY)?, false);
    channels.set(MemoryChannelAddress::Priority, &record)?;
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
    Ok(before)
}

/// The factory defaults of the settings, and TX Inhibit on. A value with which the
/// radio transmits by itself is left out.
fn factory_defaults() -> Result<Vec<Change>, Failure> {
    let mut changes = Vec::new();
    for setting in Setting::ALL.iter().copied() {
        for profile in Profile::ALL {
            let value = match setting {
                Setting::ActiveProfile | Setting::UsbFunction => None,
                Setting::TxInhibit => Some("On"),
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

/// Show both bands, on 146.52 MHz in VFO mode, and receive no packets.
pub(crate) async fn prepare<T: Transport>(radio: &mut Radio<T>) -> TestResult {
    radio.set_band_display(BandDisplay::Dual).await?;
    let on_band_a = BandControl {
        control: Band::A,
        ptt: Band::A,
    };
    radio.set_band_control(on_band_a).await?;
    for band in BANDS {
        let _record = radio.tune(band, &fm(146_520_000)?).await?;
    }
    radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    Ok(())
}

/// Runs checks that use one connection, each after [`prepare`]. When one cannot go
/// on, the next one starts, as long as the radio answers.
macro_rules! check_commands {
    ($radio:ident, $findings:ident, [$($check:path),+ $(,)?]) => { $(
        println!("  {}", stringify!($check));
        $crate::support::prepare(&mut $radio).await?;
        let outcome = $check(&mut $radio, $findings).await;
        let _done = $findings.value(stringify!($check), outcome);
    )+ };
}

/// Runs checks of the calls that do a whole task. When one cannot go on, the next one
/// starts, as long as the radio answers.
macro_rules! check_tasks {
    ($radio:ident, $findings:ident, [$($check:path),+ $(,)?]) => { $(
        println!("  {}", stringify!($check));
        let _status = $radio.tm_d750.read_status().await?;
        let outcome = $check(&mut $radio.tm_d750, &$radio.folder, $findings).await;
        let _done = $findings.value(stringify!($check), outcome);
    )+ };
}

pub(crate) use {check_commands, check_tasks};
