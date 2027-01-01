//! The calls that do a whole task. Each check puts its files into a folder of
//! its own.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use kenwood_tmd750::file::{D750Header, D750Layout, UnreadFill};
use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::radio::Progress;
use kenwood_tmd750::radio::programming::CLOCK_SETUP_TIME;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::tm_d750::{Failure as CallFailure, SessionStep, Written};
use kenwood_tmd750::types::{BandControl, BandDisplay, DvGatewayMode, Region};
use kenwood_tmd750::{
    Band, Change, Configuration, D750File, MemoryPart, Profile, Setting, Settings, TmD750,
};
use mmdvm::probe::probe_version;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::{Failure, Findings, TestResult, lists};

/// Where the radio stores the squelch levels of both bands, which it takes from
/// the knobs of its panel. These are the addresses for PM Off.
pub(crate) const SQUELCH_LEVELS: [u32; 2] = [0x5_015B, 0x5_016B];

/// Where the radio stores which item of the menu was selected last, for PM Off:
/// its place in the menu, counted from 0 for Menu 100.
pub(crate) const LAST_MENU_ITEM: Region = Region::const_new(0x5_018C, 0x5_018E);

/// The regions of a standard backup and of `parts`.
pub(crate) fn regions_with(parts: &[MemoryPart]) -> Vec<Region> {
    let mut all = regions::menu_regions();
    all.extend(parts.iter().flat_map(|part| part.regions()));
    all
}

/// The first addresses at which two memories differ, among `regions`. The
/// [`SQUELCH_LEVELS`] and the [`LAST_MENU_ITEM`] of every profile are left out.
pub(crate) fn changed_in(
    before: &Configuration,
    after: &Configuration,
    regions: &[Region],
) -> Result<Vec<String>, Failure> {
    let last_item = LAST_MENU_ITEM.start()..LAST_MENU_ITEM.end();
    let is_left_out = |address: u32| {
        Profile::ALL.into_iter().any(|profile| {
            let address = address.saturating_sub(profile.offset());
            SQUELCH_LEVELS.contains(&address) || last_item.contains(&address)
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

/// The display, and the band that is both control band and PTT band, before
/// Terminal Mode begins. The last pair is the state of a new radio.
const BEFORE_A_MODEM: [(BandDisplay, Band); 3] = [
    (BandDisplay::Single, Band::B),
    (BandDisplay::Dual, Band::B),
    (BandDisplay::Dual, Band::A),
];

/// Terminal Mode begins whatever the display shows, with the control band and
/// PTT on band A. Afterwards both are where they were.
///
/// The radio has to be connected by both of its USB ports. The port in use goes
/// on taking commands.
pub(crate) async fn the_radio_becomes_a_modem<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    for (display, band) in BEFORE_A_MODEM {
        let what = format!("{display:?}, band {band}");
        let roles = |band| BandControl {
            control: band,
            ptt: band,
        };
        let mut control = radio.connect().await?;
        control.set_band_display(BandDisplay::Dual).await?;
        control.set_band_control(roles(band)).await?;
        control.set_band_display(display).await?;
        drop(control);

        let backup = folder.join(format!("{what}.d750"));
        let run = radio.run_terminal(backup, async |mut terminal| {
            let version = probe_version(&mut terminal.modem, Duration::from_secs(2)).await?;
            findings.holds(
                version.description() == "TM-D750 RTM1.00",
                format!("{what}: {version:?}"),
            );
            let mut control = terminal.radio.connect().await?;
            let gateway = control.get_dv_gateway_mode().await;
            findings.equal(&what, gateway, &DvGatewayMode::Terminal);
            let bands = control.get_band_control().await;
            findings.equal(&what, bands, &roles(Band::A));
            Ok(())
        });
        run.await?;

        let mut control = radio.connect().await?;
        let gateway = control.get_dv_gateway_mode().await;
        findings.equal(&what, gateway, &DvGatewayMode::Off);
        findings.equal(&what, control.get_band_control().await, &roles(band));
        findings.equal(&what, control.get_band_display().await, &display);
    }
    Ok(())
}

/// How long a session that only turns WLAN off or on may take, from the first
/// page to the end of programming mode. With WLAN on, the panel can crash about
/// three seconds after programming mode was asked for, and the radio needs 0.9
/// seconds of them to begin it.
const SHORT: Duration = Duration::from_millis(1_500);

/// WLAN goes off in every profile and on again in those that had it on, each
/// time in a short session that changes nothing else. Only a profile that is
/// not in use has it on meanwhile.
pub(crate) async fn wlan_is_turned_off_and_on<H: ControlHost>(
    radio: &mut TmD750<H>,
    _folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let was_on = radio.turn_wlan_off().await?;
    let before = radio.read_memory(&regions::menu_regions()).await?;
    let [profile, _other] = unused_profiles(&before)?;
    let (send, times) = mpsc::channel();
    let mut began = None;
    radio.on_progress(move |step| match step {
        SessionStep::Reading(_) => {
            let _first = began.get_or_insert_with(Instant::now);
        }
        SessionStep::Restarting => {
            let _sent = began.take().map(|began| send.send(began.elapsed()));
        }
        _ => {}
    });
    let on = radio.turn_wlan_on(&[profile]).await?;
    findings.holds(on == [profile], format!("turned on in {on:?}"));
    let off = radio.turn_wlan_off().await?;
    findings.holds(off == [profile], format!("turned off in {off:?}"));
    radio.on_progress(|_step| {});
    let times: Vec<Duration> = times.try_iter().collect();
    findings.holds(
        times.len() == 2 && times.iter().all(|time| *time < SHORT),
        format!("in programming mode for {times:?}"),
    );
    let after = radio.read_memory(&regions::menu_regions()).await?;
    let changed = changed_in(&before, &after, &regions::menu_regions())?;
    findings.holds(changed.is_empty(), format!("changed at {changed:?}"));
    let _changed = radio.turn_wlan_on(&was_on).await?;
    Ok(())
}

/// With WLAN on, a call that takes long turns it off in a session of its own.
/// The next session turns it on again and does the work, so nothing else
/// changes.
pub(crate) async fn a_long_call_turns_wlan_off<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let was_on = radio.turn_wlan_off().await?;
    let before = radio.read_memory(&regions::menu_regions()).await?;
    let in_use = before.active_profile()?;
    let _on = radio.turn_wlan_on(&[in_use]).await?;

    let (send, steps) = mpsc::channel();
    radio.on_progress(move |step| {
        if matches!(step, SessionStep::TurningWlanOff | SessionStep::Restarting) {
            let _sent = send.send(step);
        }
    });
    let two_sessions = [
        SessionStep::TurningWlanOff,
        SessionStep::Restarting,
        SessionStep::Restarting,
    ];
    let beep = Settings::new(before.clone())?.get(Setting::BeepVolume);
    let level = if beep == "Level 1" {
        "Level 2"
    } else {
        "Level 1"
    };
    let mut next = vec![Setting::BeepVolume.to(level)?];
    for file in ["changed.d750", "put back.d750"] {
        let file = folder.join(file);
        let report = radio.change_settings(&file, next).await?;
        findings.holds(report.changed().len() == 1, format!("{report}"));
        let seen: Vec<SessionStep> = steps.try_iter().collect();
        findings.holds(seen == two_sessions, format!("the steps: {seen:?}"));
        let saved = Settings::from_d750(&std::fs::read(&file)?)?;
        findings.holds(saved.get(Setting::Wlan).is_on(), "the file has WLAN on");
        next = report.undo();
    }
    radio.on_progress(|_step| {});

    let off = radio.turn_wlan_off().await?;
    findings.holds(off == [in_use], format!("WLAN was on in {off:?}"));
    let after = radio.read_memory(&regions::menu_regions()).await?;
    let changed = changed_in(&before, &after, &regions::menu_regions())?;
    findings.holds(changed.is_empty(), format!("changed at {changed:?}"));
    let _changed = radio.turn_wlan_on(&was_on).await?;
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

/// Some seconds after a start with NTP Auto Correction on, the panel can store
/// that setting and the time zone once more, as they were then. Each change
/// here comes right after such a start, is not made before that, and keeps its
/// values. The last one puts both back.
pub(crate) async fn the_panel_takes_no_clock_setting_back<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    const CLOCK: [Setting; 2] = [Setting::NtpAutoCorrection, Setting::TimeZone];
    let before = radio.read_settings().await?;
    let own = CLOCK.map(|setting| before.get(setting).to_string());
    let own = own.each_ref().map(String::as_str);
    let has_waited = Arc::new(AtomicBool::new(false));
    let waits = Arc::clone(&has_waited);
    let (send, times) = mpsc::channel();
    let mut began = None;
    radio.on_progress(move |step| match step {
        SessionStep::Reading(_) => {
            let _first = began.get_or_insert_with(Instant::now);
        }
        SessionStep::AwaitingClock => waits.store(true, Ordering::Relaxed),
        SessionStep::SavingBackup => {
            let _sent = began.map(|began| send.send(began.elapsed()));
        }
        SessionStep::Restarting => began = None,
        _ => {}
    });
    let mut held = own;
    let rows = [
        ["On", "UTC+09:15"],
        ["On", "UTC-10:00"],
        ["Off", "UTC+01:00"],
        ["On", "UTC+05:45"],
        own,
    ];
    for (number, values) in (1..).zip(rows) {
        let [correction, zone] = values;
        let changes = [
            Setting::NtpAutoCorrection.to(correction)?,
            Setting::TimeZone.to(zone)?,
        ];
        let file = folder.join(format!("clock-{number}.d750"));
        let report = radio.change_settings(file, changes).await?;
        let [was, _] = std::mem::replace(&mut held, values);
        let has_waited = has_waited.swap(false, Ordering::Relaxed);
        let time = times.try_iter().last();
        // Over Bluetooth, reading the backup alone can take that long.
        let is_right = if was == "On" && !report.changed().is_empty() {
            time >= Some(CLOCK_SETUP_TIME.saturating_sub(Duration::from_secs(1)))
        } else {
            !has_waited
        };
        findings.holds(
            is_right,
            format!(
                "{number}: saved after {time:?}, waited: {has_waited}, \
                 NTP Auto Correction was {was}, {report}"
            ),
        );
        let now = radio.read_settings().await?;
        for (setting, value) in CLOCK.into_iter().zip(values) {
            let found = now.get(setting);
            findings.holds(
                found == value,
                format!("{number}: {setting} is {found}, not {value}"),
            );
        }
    }
    Ok(())
}

/// The file for the memory card has all that an import at the radio takes, with
/// the bytes that the radio holds.
pub(crate) async fn a_file_for_the_card_is_complete<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let path = folder.join("for the card.d750");
    let saved = radio.back_up_for_card(&path).await?;
    let missing = saved.missing_for_import();
    findings.holds(missing.is_empty(), format!("not read: {missing:?}"));

    let taken = regions::card_import();
    let held = radio.read_memory(&taken).await?;
    let changed = changed_in(&saved, &held, &taken)?;
    findings.holds(changed.is_empty(), format!("read again: {changed:?}"));
    let file = D750File::from_bytes(&std::fs::read(path)?)?;
    for region in taken {
        let stored = usize::try_from(region.start())?..usize::try_from(region.end())?;
        let is_there = file.image_bytes().get(stored) == Some(saved.bytes(region)?);
        findings.holds(is_there, format!("{region:?} in the file"));
    }
    Ok(())
}

/// Where PM Off has five numbers that the radio's commands read, each with a
/// byte that is none of their values: the VOX delay, the built-in GPS, the
/// control band, the PTT band, and whether one band is shown or both. Then the
/// two bytes of the [`LAST_MENU_ITEM`], with the number for which the radio
/// resets its settings when it starts.
const DAMAGE: [(u32, u8); 7] = [
    (0x5_0517, 7),
    (0x5_0600, 6),
    (0x5_0195, 2),
    (0x5_140A, 2),
    (0x5_0196, 2),
    (0x5_018C, 0xFF),
    (0x5_018D, 0xFF),
];

/// A file has no checksum. One with damaged bytes is restored without them, and
/// the commands go on reading everything.
pub(crate) async fn a_damaged_file_is_restored<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let (sound, damaged) = (folder.join("sound.d750"), folder.join("damaged.d750"));
    let held = radio.back_up(&sound).await?;
    let before = Settings::new(held.clone())?;
    let beep = before.get(Setting::BeepVolume);
    let other = if beep == "Level 1" {
        "Level 2"
    } else {
        "Level 1"
    };
    let mut changed = held.clone();
    changed.change_settings([Setting::BeepVolume.to(other)?])?;
    let file = D750File::from_configuration(&changed, D750Layout::Radio, UnreadFill::Erased)?;
    let mut bytes = file.to_bytes();
    for (address, value) in DAMAGE {
        let place = usize::try_from(address + before.active_profile().offset())?;
        let byte = bytes.get_mut(D750Header::SIZE + place);
        *byte.ok_or("the file ends before it")? = value;
    }
    std::fs::write(&damaged, bytes)?;

    let undamaged = folder.join("undamaged.d750");
    let report = radio.restore(undamaged, damaged).await?;
    let kept: Vec<Setting> = report.kept().iter().map(Difference::setting).collect();
    for setting in [Setting::VoxDelay, Setting::ControlBand, Setting::PttBand] {
        findings.holds(kept.contains(&setting), format!("{setting}: {report}"));
    }
    // Every number but 0 shows as On, so only the Off of the radio is another
    // value.
    let is_off = before.get(Setting::BuiltInGps) == "Off";
    let is_named = kept.contains(&Setting::BuiltInGps);
    findings.holds(is_named == is_off, format!("Built-in GPS: {report}"));
    let mut control = radio.connect().await?;
    let _bands = findings.value("BC", control.get_band_control().await);
    let _display = findings.value("DL", control.get_band_display().await);
    let _delay = findings.value("VD", control.get_vox_delay().await);
    let _gps = findings.value("GP", control.get_gps_settings().await);
    drop(control);
    let _status = findings.value("the status", radio.read_status().await);
    let regions = regions::menu_regions();
    let after = radio.read_memory(&regions).await?;
    let changed = changed_in(&held, &after, &regions)?;
    let beep = Settings::new(after)?.get(Setting::BeepVolume);
    findings.holds(
        changed.len() == 1 && beep == other,
        format!("changed: {changed:?}, Beep Volume: {beep}"),
    );

    let _report = radio.restore(folder.join("other.d750"), sound).await?;
    Ok(())
}

/// Two profiles that are not in use. TX Inhibit (Menu 110) goes back to Off in
/// them, like in a new radio.
fn unused_profiles(memory: &Configuration) -> Result<[Profile; 2], Failure> {
    Ok(match memory.active_profile()? {
        Profile::Pm4 | Profile::Pm5 => [Profile::Pm2, Profile::Pm3],
        _ => [Profile::Pm4, Profile::Pm5],
    })
}

/// A profile that is reset has the default of every setting, and the rest of
/// the radio keeps what it holds.
pub(crate) async fn a_profile_is_reset<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let before = folder.join("profile.d750");
    let report = radio
        .change_memory(&before, |memory| {
            let [profile, _other] = unused_profiles(memory)?;
            memory.change_settings([
                Setting::BeepVolume.to("Level 1")?.in_profile(profile),
                Setting::PowerOnMessage.to("HI")?.in_profile(profile),
                // The defaults of these can make the radio transmit.
                Setting::AprsBeaconMethod.to("Manual")?.in_profile(profile),
                Setting::AprsObject1Method.to("Off")?.in_profile(profile),
                Setting::RemoteAnswerBack.to("Off")?.in_profile(profile),
                Setting::TxInhibit
                    .to("Off")?
                    .in_profile(profile)
                    .allow_transmit(),
            ])?;
            Ok(profile)
        })
        .await?;
    let profile = report.into_value();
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
        differences.len() >= 5 && differences.iter().all(is_its_own),
        format!("changed: {differences:?}"),
    );

    let _report = radio.restore(folder.join("reset.d750"), before).await?;
    Ok(())
}

/// A copied profile keeps its Power-on Message. All its other bytes are those
/// of the first one.
pub(crate) async fn a_profile_is_copied<H: ControlHost>(
    radio: &mut TmD750<H>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let before = folder.join("profiles.d750");
    let report = radio
        .change_memory(&before, |memory| {
            let [from, to] = unused_profiles(memory)?;
            for profile in [from, to] {
                let off = Setting::TxInhibit.to("Off")?.in_profile(profile);
                memory.change_settings([off.allow_transmit()])?;
                memory.reset_profile(profile)?;
            }
            memory.change_settings([
                Setting::BeepVolume.to("Level 1")?.in_profile(from),
                Setting::CustomStartupScreen.to("On")?.in_profile(from),
                Setting::PowerOnMessage.to("HI")?.in_profile(from),
            ])?;
            memory.copy_profile(from, to)?;
            Ok([from, to])
        })
        .await?;
    let [from, to] = report.into_value();
    let settings = Settings::new(radio.read_memory(&regions::menu_regions()).await?)?;
    let own_message = Setting::PowerOnMessage.factory_default_in(to);
    for (setting, value) in [
        (Setting::BeepVolume, "Level 1"),
        (Setting::CustomStartupScreen, "On"),
        (
            Setting::PowerOnMessage,
            own_message.ok_or("it has no default")?,
        ),
    ] {
        let copied = settings.get_in(setting, to);
        findings.holds(copied == value, format!("{setting}: {copied}"));
    }
    let mut memory = settings.configuration().clone();
    memory.change_settings([Setting::PowerOnMessage.to("HI")?.in_profile(to)])?;
    let copies = regions::profile_menu(to);
    for (source, copy) in regions::profile_menu(from).into_iter().zip(copies) {
        let bytes = memory.bytes(source)?.iter().zip(memory.bytes(copy)?);
        for (address, (held, copied)) in (copy.start()..).zip(bytes) {
            let what = format!("{address:x}: {copied:02x} instead of {held:02x}");
            findings.holds(copied == held, what);
        }
    }

    let _report = radio.restore(folder.join("copied.d750"), before).await?;
    Ok(())
}
