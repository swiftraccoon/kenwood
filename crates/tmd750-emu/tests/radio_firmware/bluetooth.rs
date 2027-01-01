//! The calls of [`TmD750`] over Bluetooth, most of them without a USB cable,
//! and what they refuse there.
//!
//! The emulated radio is connected over Bluetooth at once, and answers at once.
//! A real one lets a program wait, which [`Paired`] adds.

use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::tm_d750::{Failure as CallFailure, Written};
use kenwood_tmd750::transport::{Endpoint, SerialCandidate};
use kenwood_tmd750::types::{DvGatewayMode, ResetKind, TncMode};
use kenwood_tmd750::{Band, Change, Error, MemoryPart, Setting, TmD750};
use kenwood_transport::{Transport, TransportError};
use tmd750_emu::radio::{EmulatedHost, EmulatedRadio, Port};
use tokio::time::{Instant, sleep, sleep_until};

use super::one_call::use_terminal_mode;
use super::support::{
    Failure, Findings, Numbered, PORTS_VANISH, TestResult, change_settings, connect, find_radio,
    gps_receiver, paired, switch_on,
};
use crate::checks::one_call::{self, changed_in, regions_with};
use crate::checks::steps::REPEATERS;
use crate::checks::{lists, tasks};

/// How long after programming mode a slow radio can be connected again.
const RETURNS: Duration = Duration::from_secs(23);
/// How long after programming mode it answers.
const ANSWERS: Duration = Duration::from_secs(24);
/// How long after the end of a connection it answers on the next one.
const PAUSE: Duration = Duration::from_millis(5_500);
/// How long after a restart of the radio a computer can hold on to its
/// connection. This is the worst case: macOS gives it up after 5 seconds.
const NOTICED: Duration = Duration::from_secs(20);

/// What the next connection over Bluetooth has to wait for.
#[derive(Debug, Default)]
struct Past {
    /// When the last connection ended.
    closed: Option<Instant>,
    /// When the radio was told to leave programming mode, or to reset itself.
    restarted: Option<Instant>,
}

/// A connection. Over Bluetooth, its first answer comes late.
#[derive(Debug)]
pub(crate) struct HeldBack {
    port: Numbered,
    /// When the first answer comes. `None` when it was read.
    first_answer: Option<Instant>,
    past: Arc<Mutex<Past>>,
}

impl HeldBack {
    fn past(&self) -> MutexGuard<'_, Past> {
        self.past.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Transport for HeldBack {
    fn uses_bluetooth(&self) -> bool {
        self.port.uses_bluetooth()
    }

    fn uses_usb_serial(&self) -> bool {
        self.port.uses_usb_serial()
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.port.write(data).await?;
        if data == b"E" || data.starts_with(b"SR ") {
            self.past().restarted = Some(Instant::now());
        }
        Ok(())
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        if let Some(first_answer) = self.first_answer {
            sleep_until(first_answer).await;
            self.first_answer = None;
        }
        let read = self.port.read(buf).await;
        let restarted = self.past().restarted;
        if let Some(restarted) = restarted
            && self.uses_bluetooth()
            && !matches!(read, Ok(1..))
        {
            sleep_until(restarted + NOTICED).await;
        }
        read
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.port.close().await
    }
}

impl Drop for HeldBack {
    fn drop(&mut self) {
        if self.uses_bluetooth() {
            self.past().closed = Some(Instant::now());
        }
    }
}

/// What connects the computer with the radio besides Bluetooth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cable {
    None,
    /// A USB cable at the operation panel.
    Panel,
}

/// A computer that is paired with a radio.
#[derive(Debug, Clone)]
pub(crate) struct Paired {
    computer: EmulatedHost,
    cable: Cable,
    past: Arc<Mutex<Past>>,
}

impl Paired {
    /// The one-call API over Bluetooth, once the radio has started. Its Menu 930 is
    /// on then, as on every radio that is connected in this way.
    pub(crate) async fn with(
        emulated: &EmulatedRadio,
        cable: Cable,
    ) -> Result<TmD750<Self>, Failure> {
        change_settings(emulated, [Setting::Bluetooth.to("On")?]).await?;
        let computer = Self {
            computer: emulated.host(),
            cable,
            past: Arc::default(),
        };
        Ok(TmD750::with_host(computer, paired()?))
    }

    fn past(&self) -> MutexGuard<'_, Past> {
        self.past.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ControlHost for Paired {
    type Connection = HeldBack;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        match self.cable {
            Cable::None => Ok(Vec::new()),
            Cable::Panel => self.computer.enumerate(),
        }
    }

    async fn open(
        &mut self,
        endpoint: &Endpoint,
        baud: NonZeroU32,
    ) -> Result<HeldBack, TransportError> {
        let restarted = self.past().restarted;
        let first_answer = if endpoint.uses_bluetooth() {
            if let Some(restarted) = restarted {
                sleep_until(restarted + RETURNS).await;
            }
            let closed = self.past().closed;
            closed
                .map(|closed| closed + PAUSE)
                .max(restarted.map(|restarted| restarted + ANSWERS))
        } else {
            None
        };
        Ok(HeldBack {
            port: Numbered::new(self.computer.open(endpoint, baud).await?),
            first_answer,
            past: Arc::clone(&self.past),
        })
    }

    fn now(&self) -> Duration {
        self.computer.now()
    }
}

/// Makes a test of each check, on a radio without a USB cable.
macro_rules! without_a_cable {
    ($module:ident::{ $($check:ident),+ $(,)? }) => { $(
        #[tokio::test(start_paused = true)]
        #[ignore = "requires a TM-D750 deck image"]
        async fn $check() -> TestResult {
            let files = tempfile::tempdir()?;
            let mut radio = Paired::with(&switch_on()?, Cable::None).await?;
            let mut findings = Findings::default();
            $module::$check(&mut radio, files.path(), &mut findings).await?;
            findings.conclude()
        }
    )+ };
}

without_a_cable!(one_call::{
    a_call_is_dropped_anywhere,
    a_damaged_file_is_restored,
    a_long_call_turns_wlan_off,
    a_profile_is_copied,
    a_profile_is_reset,
    a_radio_that_starts_is_waited_for,
    a_signal_stops_a_call,
    every_part_is_put_back,
    settings_are_changed_in_direct_mode,
    wlan_is_turned_off_and_on,
});

without_a_cable!(tasks::{
    a_change_is_an_event,
    a_locked_radio_takes_commands,
    a_repeater_is_stored_in_an_empty_channel,
    a_startup_picture_is_changed,
    a_vfo_reset_keeps_the_rest,
    d_star_channels_are_recalled_with_their_repeaters,
    dr_mode_begins_with_a_hotspot,
    kiss_mode_begins_and_ends,
});

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn dr_mode_begins_with_a_repeater() -> TestResult {
    let files = tempfile::tempdir()?;
    let mut radio = Paired::with(&switch_on()?, Cable::None).await?;
    let _report = radio
        .change_memory(files.path().join("no list.d750"), |memory| {
            lists::set_repeaters(memory, &REPEATERS)
        })
        .await?;
    let mut findings = Findings::default();
    tasks::dr_mode_begins_with_a_repeater(&mut radio, files.path(), &mut findings).await?;
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_position_is_read() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = Paired::with(&emulated, Cable::None).await?;
    let mut findings = Findings::default();
    tokio::select! {
        ended = gps_receiver(&emulated) => return Err(format!("{ended:?}").into()),
        read = tasks::the_position_is_read(&mut radio, files.path(), &mut findings) => read?,
    }
    findings.conclude()
}

/// The lists that a standard backup leaves out.
const LISTS: [MemoryPart; 4] = [
    MemoryPart::AccessPoints,
    MemoryPart::PairedDevices,
    MemoryPart::PositionMemory,
    MemoryPart::ReceivedLists,
];

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_backup_is_the_same_as_over_usb() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let emulated = switch_on()?;
    let mut radio = Paired::with(&emulated, Cable::None).await?;
    let mut at_usb = find_radio(&emulated).await?;
    let _report = at_usb
        .change_memory_with(file("new.d750"), &LISTS, lists::fill)
        .await?;
    let over_usb = at_usb.back_up_with(file("usb.d750"), &LISTS).await?;
    let over_bluetooth = radio.back_up_with(file("bluetooth.d750"), &LISTS).await?;
    let changed = changed_in(&over_usb, &over_bluetooth, &regions_with(&LISTS))?;
    assert_eq!(changed, Vec::<String>::new(), "they differ");
    Ok(())
}

/// This ends the connection, and with it the way to turn it on again.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn turning_bluetooth_off_has_to_be_allowed() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let emulated = switch_on()?;
    let mut radio = Paired::with(&emulated, Cable::None).await?;
    assert!(radio.read_status().await?.bluetooth(), "it is on");
    let off = Setting::Bluetooth.to("Off")?;
    let refused = radio.change_settings(file("on.d750"), [off.clone()]).await;
    let error = refused.err().ok_or("it was not allowed")?;
    assert!(
        error.to_string().contains("Menu 930") && error.written() == Written::Nothing,
        "{error}"
    );
    assert!(radio.read_status().await?.bluetooth(), "it is still on");

    // A radio could not confirm the command for it, so programming mode does it.
    let (backup, off) = (file("on.d750"), off.allow_disconnect());
    let report = radio.change_settings(&backup, [off]).await?;
    let changed: Vec<Setting> = report.changed().iter().map(Difference::setting).collect();
    assert_eq!(changed, [Setting::Bluetooth], "{report}");
    assert_eq!(report.backup_file(), Some(backup.as_path()), "{report}");
    drop(radio);
    // The call has not waited for the radio, which starts again.
    sleep(PORTS_VANISH).await;
    let mut radio = find_radio(&emulated).await?;
    let bluetooth = radio.read_setting(Setting::Bluetooth).await?;
    assert!(bluetooth.is_off(), "it is {bluetooth}");
    Ok(())
}

/// A partial and a full reset erase the paired devices, and with them this
/// connection.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_reset_that_unpairs_the_computer_is_refused() -> TestResult {
    let files = tempfile::tempdir()?;
    let mut radio = Paired::with(&switch_on()?, Cable::None).await?;
    let before = radio.read_memory(&regions_with(&LISTS)).await?;
    for kind in [ResetKind::Partial, ResetKind::Full] {
        let file = files.path().join(format!("{kind}.d750"));
        let refused = radio.reset(&file, kind).await;
        let error = refused.err().ok_or("the radio was reset")?;
        assert!(
            matches!(error.failure(), CallFailure::Unpairs { kind: refused } if *refused == kind),
            "{error}"
        );
        assert_eq!(error.written(), Written::Nothing, "{error}");
        assert!(!file.exists(), "{kind}: there is nothing to save");
    }
    let after = radio.read_memory(&regions_with(&LISTS)).await?;
    let changed = changed_in(&before, &after, &regions_with(&LISTS))?;
    assert_eq!(changed, Vec::<String>::new(), "nothing was sent");
    Ok(())
}

/// The packets come where Menu 984 says, and Bluetooth goes on taking commands.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn packets_come_at_the_port_of_the_menu() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = Paired::with(&emulated, Cable::Panel).await?;
    let failed = radio.enter_kiss(Band::A).await;
    let error = failed
        .err()
        .ok_or("a new radio has them at the main unit")?;
    assert!(
        matches!(error.failure(), CallFailure::Radio(Error::KissOnOtherPort)),
        "{error}"
    );
    let tnc = radio.read_status().await?.tnc();
    assert_eq!(tnc.mode, TncMode::Off, "as before");

    let to_panel = Setting::KissInterface.to("USB (Panel)")?;
    let _report = radio
        .change_settings(files.path().join("before.d750"), [to_panel])
        .await?;
    let kiss = radio.enter_kiss(Band::A).await?;
    let tnc = radio.read_status().await?.tnc();
    assert_eq!(tnc.mode, TncMode::Kiss, "commands go over Bluetooth");
    let control = kiss.exit().await?.into_transport();
    assert!(control.uses_usb_serial(), "the port of the panel");
    drop(control);
    let tnc = radio.read_status().await?.tnc();
    assert_eq!(tnc.mode, TncMode::Off, "ended");
    Ok(())
}

/// The panel's port becomes the modem, and the commands go over Bluetooth.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_becomes_a_modem_and_a_radio_again() -> TestResult {
    let mut radio = Paired::with(&switch_on()?, Cable::Panel).await?;
    let before = radio.read_memory(&regions::menu_regions()).await?;
    use_terminal_mode(&mut radio).await?;
    let after = radio.read_memory(&regions::menu_regions()).await?;
    let changed = changed_in(&before, &after, &regions::menu_regions())?;
    assert_eq!(changed, Vec::<String>::new(), "as before");
    Ok(())
}

/// Without a cable the modem could only be at Bluetooth, which then takes no
/// commands.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn terminal_mode_does_not_take_the_connection() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let emulated = switch_on()?;
    let mut radio = Paired::with(&emulated, Cable::None).await?;
    let failed = radio.start_terminal(file("terminal.d750")).await;
    let error = failed.err().ok_or("there is no port for the modem")?;
    assert!(
        matches!(error.failure(), CallFailure::OtherPortMissing),
        "{error}"
    );
    assert_eq!(error.written(), Written::Nothing, "{error}");

    let changes = [
        Setting::DvGatewayInterface.to("Bluetooth")?,
        Setting::DvGatewayMode.to("Terminal Mode")?,
    ];
    let refused = radio
        .change_settings(file("refused.d750"), changes.clone())
        .await;
    let error = refused.err().ok_or("it was not allowed")?;
    assert_eq!(error.written(), Written::Nothing, "{error}");
    let gateway = radio.read_status().await?.gateway();
    assert_eq!(gateway, DvGatewayMode::Off, "nothing was changed");

    // When it is allowed, the radio is a modem there, and the call does not wait.
    let changes = changes.map(Change::allow_disconnect);
    let report = radio.change_settings(file("before.d750"), changes).await?;
    let failed = radio.read_status().await;
    let error = failed.err().ok_or("the modem takes commands")?;
    assert!(
        matches!(error.failure(), CallFailure::Radio(Error::ModemOnThisPort)),
        "{error}"
    );
    drop(radio);
    let mut radio = find_radio(&emulated).await?;
    let _undone = radio
        .change_settings(file("modem.d750"), report.undo())
        .await?;
    let mut radio = connect(&emulated, Port::Bluetooth).await?;
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    Ok(())
}
