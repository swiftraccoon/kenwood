//! The calls that do a whole task. Each check puts its files into a folder of
//! its own.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::radio::Progress;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::tm_d750::{Failure as CallFailure, SessionStep, Written};
use kenwood_tmd750::types::{DvGatewayMode, Region};
use kenwood_tmd750::{Change, Configuration, D750File, MemoryPart, Profile, Setting, TmD750};
use tokio::sync::Notify;

use super::{Failure, Findings, TestResult, lists};

/// Where the radio stores the squelch levels of both bands, which it takes from
/// the knobs of its panel. These are the addresses for PM Off.
pub(crate) const SQUELCH_LEVELS: [u32; 2] = [0x5_015B, 0x5_016B];

/// A number that the radio changes by itself, for PM Off. Its meaning is not
/// known.
const OWN_NUMBER: [u32; 2] = [0x5_018C, 0x5_018D];

/// The regions of a standard backup and of `parts`.
pub(crate) fn regions_with(parts: &[MemoryPart]) -> Vec<Region> {
    let mut all = regions::menu_regions();
    all.extend(parts.iter().flat_map(|part| part.regions()));
    all
}

/// The first addresses at which two memories differ, among `regions`. The
/// [`SQUELCH_LEVELS`] and the [`OWN_NUMBER`] of every profile are left out.
pub(crate) fn changed_in(
    before: &Configuration,
    after: &Configuration,
    regions: &[Region],
) -> Result<Vec<String>, Failure> {
    let is_left_out = |address: u32| {
        Profile::ALL.into_iter().any(|profile| {
            let address = address.saturating_sub(profile.offset());
            SQUELCH_LEVELS.contains(&address) || OWN_NUMBER.contains(&address)
        })
    };
    let mut changed = Vec::new();
    for region in regions {
        let bytes = before.bytes(*region)?.iter().zip(after.bytes(*region)?);
        let differ = (region.start()..).zip(bytes);
        let differ =
            differ.filter(|(address, (before, after))| before != after && !is_left_out(*address));
        changed.extend(differ.map(|(address, _)| format!("{address:x}")).take(8));
    }
    Ok(changed)
}

/// Every list is filled, saved, emptied and restored, and with them the
/// start-up picture of PM 2.
pub(crate) async fn every_part_is_put_back<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let file = |name: &str| folder.join(name);
    let parts = [
        MemoryPart::AccessPoints,
        MemoryPart::PairedDevices,
        MemoryPart::PositionMemory,
        MemoryPart::ReceivedLists,
        MemoryPart::StartupPicture(Profile::Pm2),
    ];
    let picture = MemoryPart::StartupPicture(Profile::Pm2).regions();
    let first = *picture.first().ok_or("a picture")?;
    let filled = radio
        .change_memory_with(file("new.d750"), &parts, move |memory| {
            lists::fill(memory)?;
            memory.bytes_mut(first)?.fill(0x5A);
            Ok(memory.clone())
        })
        .await?
        .into_value();
    let held = radio.back_up_with(file("held.d750"), &parts).await?;
    findings.holds(held.parts() == parts, "the parts of the backup");
    lists::compare(&filled, &held, "filled", findings)?;

    let emptied = radio
        .change_memory_with(file("filled.d750"), &parts, move |memory| {
            lists::empty(memory)?;
            memory.bytes_mut(first)?.fill(0);
            Ok(memory.clone())
        })
        .await?
        .into_value();
    let _report = radio
        .restore_with(file("emptied.d750"), file("held.d750"), &parts)
        .await?;
    // The restore saved the emptied lists first.
    let found = D750File::from_bytes(&std::fs::read(file("emptied.d750"))?)?;
    let found = Configuration::from_d750(&found)?;
    lists::compare(&emptied, &found, "emptied", findings)?;
    let restored = radio.read_memory(&regions_with(&parts)).await?;
    let changed = changed_in(&held, &restored, &regions_with(&parts))?;
    findings.holds(changed.is_empty(), format!("restored, but at {changed:?}"));
    Ok(())
}

/// Direct Mode takes no port. Settings are changed in it like in any other
/// mode, and it is turned off again.
pub(crate) async fn settings_are_changed_in_direct_mode<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let file = |name: &str| folder.join(name);
    let mode = Setting::DvGatewayMode.to("Direct Mode")?;
    let on = radio.change_settings(file("on.d750"), [mode]).await?;
    let gateway = radio.read_status().await?.gateway();
    findings.holds(gateway == DvGatewayMode::Direct, format!("on: {gateway:?}"));

    let beep = radio.read_setting(Setting::Beep).await?;
    let other = if beep.is_on() { "Off" } else { "On" };
    let other = Setting::Beep.to(other)?;
    let wanted = other.value().clone();
    let changed = radio.change_settings(file("beep.d750"), [other]).await?;
    findings.equal("the beep", radio.read_setting(Setting::Beep).await, &wanted);
    let gateway = radio.read_status().await?.gateway();
    findings.holds(
        gateway == DvGatewayMode::Direct,
        format!("still on: {gateway:?}"),
    );
    let _undone = radio
        .change_settings(file("no beep.d750"), changed.undo())
        .await?;
    findings.equal("as before", radio.read_setting(Setting::Beep).await, &beep);
    let _undone = radio.change_settings(file("off.d750"), on.undo()).await?;
    let gateway = radio.read_status().await?.gateway();
    findings.holds(gateway == DvGatewayMode::Off, format!("off: {gateway:?}"));
    Ok(())
}

/// Wake what this returns when a call of `radio` comes to `step`.
fn at_step<H: ControlHost>(radio: &mut TmD750<H>, step: SessionStep) -> Arc<Notify> {
    let reached = Arc::new(Notify::new());
    let tell = Arc::clone(&reached);
    radio.on_progress(move |now| {
        if now == step {
            tell.notify_one();
        }
    });
    reached
}

/// Reading is under way.
const READING: SessionStep = SessionStep::Reading(Progress {
    done: 40,
    total: 1138,
});

/// Two settings on different pages, with other values than those of a new
/// radio.
fn two_settings() -> Result<[Change; 2], Failure> {
    Ok([
        Setting::KissInterface.to("USB (Panel)")?,
        Setting::AprsStatusText1.to("Hello")?,
    ])
}

/// A program may take longer to show how far a call is than the radio waits for
/// a request. The [`two_settings`] have the values of a new radio before.
pub(crate) async fn a_slow_display_does_not_end_a_call<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let before = radio.read_settings().await?;
    radio.on_progress(|step| {
        if matches!(
            step,
            READING | SessionStep::SavingBackup | SessionStep::Writing(_)
        ) {
            std::thread::sleep(Duration::from_millis(1_500));
        }
    });
    let slow = folder.join("slow.d750");
    let report = radio.change_settings(slow, two_settings()?).await?;
    findings.holds(report.changed().len() == 2, &report);
    let undone = folder.join("undone.d750");
    let _undone = radio.change_settings(undone, report.undo()).await?;
    radio.on_progress(|_step| {});
    let after = radio.read_settings().await?;
    let differences = before.differences(&after);
    findings.holds(differences.is_empty(), format!("changed: {differences:?}"));
    Ok(())
}

/// The program does not wait for the end of a call, such as with a time limit.
/// The radio leaves programming mode all the same, and nothing is half done.
/// The [`two_settings`] have the values of a new radio before.
pub(crate) async fn a_call_is_dropped_anywhere<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let new = [
        Setting::KissInterface.to("USB (Main Unit)")?,
        Setting::AprsStatusText1.to("")?,
    ];
    let _report = radio.change_settings(folder.join("new.d750"), new).await?;
    let before = radio.read_settings().await?;
    for (step, changed) in [
        (READING, 0),
        (SessionStep::SavingBackup, 0),
        (SessionStep::Writing(Progress { done: 1, total: 2 }), 2),
        (SessionStep::Restarting, 2),
    ] {
        let reached = at_step(radio, step);
        let file = folder.join(format!("{step}.d750"));
        tokio::select! {
            biased;
            () = reached.notified() => {}
            ended = radio.change_settings(file, two_settings()?) => {
                return Err(format!("it ended before {step}: {ended:?}").into());
            }
        }
        let after = radio.read_settings().await;
        let after = after.map_err(|error| format!("the call after {step}: {error}"))?;
        let differences = before.differences(&after);
        let what = format!("{step}: {differences:?}");
        findings.holds(differences.len() == changed, &what);
        for change in two_settings()? {
            let is_new = after.get(change.setting()) == *change.value();
            findings.holds(is_new == (changed > 0), &what);
        }
        let undo = after.differences(&before);
        let undo: Vec<Change> = undo.iter().filter_map(Difference::to_change).collect();
        if !undo.is_empty() {
            let file = folder.join(format!("{step}, undone.d750"));
            let _report = radio.change_settings(file, undo).await?;
        }
    }
    Ok(())
}

/// A signal such as Ctrl-C ends a call between two pages. The radio answers the
/// next one.
pub(crate) async fn a_signal_stops_a_call<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let before = radio.read_settings().await?;
    let signal = at_step(radio, READING);
    radio.stop_when(async move { signal.notified().await });
    let file = folder.join("stopped.d750");
    let stopped = radio.change_settings(&file, two_settings()?).await;
    let error = stopped.err().ok_or("it was not stopped")?;
    findings.holds(matches!(error.failure(), CallFailure::Stopped), &error);
    findings.holds(error.written() == Written::Nothing, &error);
    findings.holds(!error.needs_power_cycle(), &error);
    findings.holds(!file.exists(), "a backup was saved");
    let after = radio.read_settings().await?;
    let differences = before.differences(&after);
    findings.holds(differences.is_empty(), format!("changed: {differences:?}"));
    Ok(())
}

/// A program can make the radio start again without a call of `TmD750`, here by
/// ending programming mode, and then wait for it with one call.
pub(crate) async fn a_radio_that_starts_is_waited_for<H: ControlHost>(
    radio: &mut TmD750<H>,
    _folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let minute = Duration::from_secs(60);
    let before = radio.wait_until_ready(minute).await?;
    let mut control = radio.connect().await?;
    control.enter_mcp().await?.exit().await?;
    drop(control);
    let after = radio.wait_until_ready(minute).await?;
    findings.holds(after == before, format!("{after} answers, not {before}"));
    let _settings = radio.read_settings().await?;
    Ok(())
}

/// A profile that is reset has the default of every setting, and the rest of
/// the radio keeps what it holds.
pub(crate) async fn a_profile_is_reset<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let profile = Profile::Pm4;
    let before = folder.join("profile.d750");
    let _report = radio
        .change_memory(&before, move |memory| {
            memory.change_settings([
                Setting::BeepVolume.to("Level 1")?.in_profile(profile),
                Setting::PowerOnMessage.to("HI")?.in_profile(profile),
                Setting::TxInhibit
                    .to("Off")?
                    .in_profile(profile)
                    .allow_transmit(),
            ])?;
            Ok(())
        })
        .await?;
    let changed = radio.read_settings().await?;
    let _report = radio
        .change_memory(folder.join("changed.d750"), move |memory| {
            memory.reset_profile(profile)?;
            Ok(())
        })
        .await?;
    let reset = radio.read_settings().await?;
    let is_its_own = |difference: &Difference| difference.profile() == Some(profile);
    let left = reset.differences_from_defaults().into_iter();
    for difference in left.filter(is_its_own) {
        findings.holds(false, format!("not reset: {difference}"));
    }
    let differences = changed.differences(&reset);
    findings.holds(
        differences.len() >= 2 && differences.iter().all(is_its_own),
        format!("changed: {differences:?}"),
    );

    let _report = radio.restore(folder.join("reset.d750"), before).await?;
    Ok(())
}
