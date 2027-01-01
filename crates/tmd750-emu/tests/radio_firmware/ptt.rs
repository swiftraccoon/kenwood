//! On which band the radio transmits, and what it says about that.
//!
//! As PTT band the radio names the band of its last transmission. The first
//! test shows with lines what follows from that. The others put the radio into
//! every state that others can leave, and then call the library.

use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_tmd750::protocol::cat::Response;
use kenwood_tmd750::protocol::line::CatLine;
use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::settings::PlanError;
use kenwood_tmd750::tm_d750::Failure as CallFailure;
use kenwood_tmd750::types::{
    Address, Band, BandControl, BandDisplay, BeaconMethod, DstarCallsignEntry, DstarCallsignText,
    Frequency, SelectableMode, SelectableTncMode, StepCount, StepDirection, TncMode, UrCallsign,
};
use kenwood_tmd750::{Change, Error, Radio, Setting};
use kenwood_transport::Transport;
use kiss_link::KissLink;
use tmd750_emu::radio::{Connection, EmulatedRadio, Port, Transmission};
use tmd750_fw::release::FirmwareVersion;
use tokio::time::{Instant, sleep, timeout};

use super::engine::{SHORT, band_scans, is_refused, start_scan, transmits};
use super::silence::answer;
use super::support::{
    Failure, Findings, PORTS_VANISH, TestResult, change_settings, connect, differences, find_radio,
    packet, read_memory, received, switch_on, write,
};
use crate::checks::commands::BANDS;

/// Long enough for everything that follows a transmission.
pub(crate) const AFTERWARDS: Duration = Duration::from_secs(3);

/// A call that ends a transmission takes less, also when a packet follows.
const A_PACKET_LATER: Duration = Duration::from_secs(4);

const fn other(band: Band) -> Band {
    match band {
        Band::A => Band::B,
        Band::B => Band::A,
    }
}

/// Every pair of roles.
pub(crate) fn all_roles() -> impl Iterator<Item = BandControl> {
    BANDS
        .into_iter()
        .flat_map(|control| BANDS.map(|ptt| BandControl { control, ptt }))
}

/// Where the tests tune a band.
fn frequency_of(band: Band) -> Result<Frequency, Failure> {
    Ok(Frequency::new(match band {
        Band::A => 144_390_000,
        Band::B => 440_500_000,
    })?)
}

/// What the radio does when it transmits on a band.
fn on(band: Band) -> Result<Transmission, Failure> {
    let frequency = frequency_of(band)?;
    Ok(Transmission { band, frequency })
}

/// Send a line, and check that the radio takes it.
async fn say<T: Transport>(radio: &mut Radio<T>, line: &str) -> TestResult {
    let answer = radio.send_cat_line(&CatLine::new(line)?).await?;
    if matches!(answer, Response::Rejected | Response::NotAvailable) {
        return Err(format!("{line}: {answer:?}").into());
    }
    Ok(())
}

/// Transmit for a moment with the lines of another program. The radio uses its
/// PTT band for them, as for the PTT key.
async fn press_ptt(other_program: &mut Connection) -> TestResult {
    for line in ["TX", "RX"] {
        let answer = answer(other_program, line).await?;
        if !answer.starts_with(line) {
            return Err(format!("{line}: {answer}").into());
        }
    }
    Ok(())
}

/// Give the radio both roles for certain. A `BC` with those that it names
/// changes nothing.
pub(crate) async fn assign<T: Transport>(radio: &mut Radio<T>, roles: BandControl) -> TestResult {
    let BandControl { control, ptt } = roles;
    for control in [other(control), control] {
        let [control, ptt] = [control, ptt].map(u8::from);
        say(radio, &format!("BC {control},{ptt}")).await?;
    }
    Ok(())
}

/// The control band that another program finds. A reading of the library's own
/// [`Radio`] could first put the band back.
async fn control_band(emulated: &EmulatedRadio) -> Result<Band, Failure> {
    let mut other = Radio::new(emulated.connect(Port::Bluetooth).await?);
    Ok(other.get_band_control().await?.control)
}

/// Switch on a radio with these settings. It can send beacons, and both bands
/// are tuned.
pub(crate) async fn radio_with(
    changes: impl IntoIterator<Item = Change>,
) -> Result<(EmulatedRadio, Radio<Connection>), Failure> {
    let emulated = switch_on()?;
    let beacons = [
        Setting::AprsMyCallsign.to("N0CALL-7")?,
        Setting::MyPosition.to("My Position 1")?,
        Setting::AprsBeaconMethod.to("Manual")?,
    ];
    change_settings(&emulated, beacons.into_iter().chain(changes)).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    for band in BANDS {
        radio.set_frequency(band, frequency_of(band)?).await?;
    }
    Ok((emulated, radio))
}

/// What a program can find.
#[derive(Debug, Clone, Copy)]
pub(crate) struct State {
    pub(crate) roles: BandControl,
    /// Where the radio has sent a beacon since it got them.
    beacon: Option<Band>,
    pub(crate) display: BandDisplay,
}

impl State {
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        all_roles().flat_map(|roles| {
            [None, Some(Band::A), Some(Band::B)]
                .into_iter()
                .flat_map(move |beacon| {
                    [BandDisplay::Dual, BandDisplay::Single].map(|display| Self {
                        roles,
                        beacon,
                        display,
                    })
                })
        })
    }

    /// Whether the display shows a band.
    pub(crate) fn shows(self, band: Band) -> bool {
        self.display == BandDisplay::Dual || self.roles.control == band
    }

    /// Put the radio into this state as another program does, with lines that the
    /// library does not follow. It refuses the one that turns the TNC on, so that
    /// goes through its method. Both bands have to be in FM.
    pub(crate) async fn set<T: Transport>(
        self,
        emulated: &EmulatedRadio,
        radio: &mut Radio<T>,
    ) -> TestResult {
        let _before = emulated.take_transmissions()?;
        say(radio, "DL 0").await?;
        assign(radio, self.roles).await?;
        if let Some(band) = self.beacon {
            radio.set_tnc_mode(SelectableTncMode::Aprs, band).await?;
            radio.send_aprs_beacon().await?;
            sleep(AFTERWARDS).await;
            say(radio, &format!("TN 0,{}", u8::from(band))).await?;
        }
        if self.display == BandDisplay::Single {
            say(radio, "DL 1").await?;
        }
        let sent = emulated.take_transmissions()?;
        assert_eq!(sent.len(), usize::from(self.beacon.is_some()), "{self:?}");
        Ok(())
    }
}

/// After a packet on the other band the radio names the wrong PTT band, until
/// it has transmitted on the right one. A `BC` with the bands that it names
/// changes nothing, although it is acknowledged.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_names_the_band_of_its_last_transmission() -> TestResult {
    let (emulated, mut radio) = radio_with([]).await?;
    let mut other_program = emulated.connect(Port::Bluetooth).await?;
    for ptt in BANDS {
        let roles = BandControl {
            control: Band::A,
            ptt,
        };
        let state = State {
            roles,
            beacon: Some(other(ptt)),
            display: BandDisplay::Dual,
        };
        state.set(&emulated, &mut radio).await?;
        let wrong = BandControl {
            ptt: other(ptt),
            ..roles
        };
        assert_eq!(radio.get_band_control().await?, wrong, "after a beacon");
        say(&mut radio, &format!("BC 0,{}", u8::from(wrong.ptt))).await?;
        press_ptt(&mut other_program).await?;
        assert_eq!(emulated.take_transmissions()?, [on(ptt)?], "PTT {ptt}");
        assert_eq!(radio.get_band_control().await?, roles, "after `TX`");
    }
    Ok(())
}

/// A transmission goes out on the band that the program names, or not at all.
/// Then the radio is as before, but for the PTT band.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_transmission_goes_out_on_the_band_that_is_named() -> TestResult {
    let (emulated, mut radio) = radio_with([]).await?;
    let mut findings = Findings::default();
    for state in State::all() {
        for band in BANDS {
            let what = format!("band {band} from {state:?}");
            state.set(&emulated, &mut radio).await?;
            let transmitted = radio.transmit_for(band, SHORT).await;
            let sent = emulated.take_transmissions();
            if state.shows(band) {
                let _done = findings.value(&what, transmitted);
                findings.equal(&what, sent, &vec![on(band)?]);
                let roles = BandControl {
                    ptt: band,
                    ..state.roles
                };
                findings.equal(&what, radio.get_band_control().await, &roles);
            } else {
                findings.holds(
                    matches!(transmitted, Err(Error::BandHidden { band: named }) if named == band),
                    format!("{what}: {transmitted:?}"),
                );
                findings.equal(&what, sent, &Vec::new());
                let control = radio.get_band_control().await.map(|roles| roles.control);
                findings.equal(&what, control, &state.roles.control);
            }
            findings.equal(&what, radio.get_band_display().await, &state.display);
            findings.equal(&what, transmits(&mut radio).await, &false);
        }
    }
    findings.conclude()
}

/// After `set_band_control` and `set_band_display` the PTT key uses the band
/// that it has to, whatever the radio has named before.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_ptt_band_is_the_one_that_was_set() -> TestResult {
    let (emulated, mut radio) = radio_with([]).await?;
    let mut other_program = emulated.connect(Port::Bluetooth).await?;
    let mut findings = Findings::default();
    for state in State::all() {
        for roles in all_roles() {
            let what = format!("{roles} from {state:?}");
            state.set(&emulated, &mut radio).await?;
            let set = radio.set_band_control(roles).await;
            findings.equal(&what, radio.get_band_display().await, &state.display);
            if state.display == BandDisplay::Single && roles.ptt != roles.control {
                // `TX` could end all answers now.
                findings.holds(
                    matches!(set, Err(Error::BandHidden { band }) if band == roles.ptt),
                    format!("{what}: {set:?}"),
                );
                let control = radio.get_band_control().await.map(|roles| roles.control);
                findings.equal(&what, control, &state.roles.control);
                continue;
            }
            let _done = findings.value(&what, set);
            findings.equal(&what, radio.get_band_control().await, &roles);
            let _done = findings.value(&what, press_ptt(&mut other_program).await);
            findings.equal(&what, emulated.take_transmissions(), &vec![on(roles.ptt)?]);
            findings.equal(&what, radio.get_band_control().await, &roles);
        }
        let dual = State {
            display: BandDisplay::Dual,
            ..state
        };
        let what = format!("one band from {dual:?}");
        dual.set(&emulated, &mut radio).await?;
        let shown = radio.set_band_display(BandDisplay::Single).await;
        let _done = findings.value(&what, shown);
        let _done = findings.value(&what, press_ptt(&mut other_program).await);
        let sent = emulated.take_transmissions();
        findings.equal(&what, sent, &vec![on(state.roles.control)?]);
    }
    findings.conclude()
}

/// Let the radio start with one band on the display, whatever its PTT band is.
/// No change of the library does that, so the page is made here.
async fn start_with_one_band(emulated: &EmulatedRadio) -> TestResult {
    /// Where PM Off has whether the display shows the control band alone.
    const ONE_BAND_SHOWN: u32 = 0x5_0196;
    let page = regions::writable_page_for(Address::new(ONE_BAND_SHOWN)?).ok_or("no such page")?;
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let held = session.read_page(page).await?;
    let mut alone = held.clone();
    let place = usize::try_from(ONE_BAND_SHOWN - page.region().start())?;
    *alone.get_mut(place).ok_or("not on its page")? = 1;
    let change = PageReplacement::new(page, &held, &alone)?;
    let _report = write(&mut session, &[change]).await?;
    session.exit().await?;
    drop(radio);
    sleep(PORTS_VANISH).await;
    Ok(())
}

/// A radio with its PTT band on the band that the display hides ends all
/// answers at the next `TX` of another program, and transmits nothing. After a
/// start it is still so. The library does not transmit on the hidden band, and
/// once it has transmitted on the other one, every program can.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_hidden_ptt_band_ends_all_answers() -> TestResult {
    let mut findings = Findings::default();
    for control in BANDS {
        let ptt = other(control);
        let hidden = BandControl { control, ptt };
        let (emulated, mut radio) = radio_with([]).await?;
        for is_library_first in [true, false] {
            let what = format!("{hidden}, the library first: {is_library_first}");
            say(&mut radio, "DL 0").await?;
            assign(&mut radio, hidden).await?;
            drop(radio);
            start_with_one_band(&emulated).await?;
            radio = connect(&emulated, Port::PanelUsb).await?;
            findings.equal(&what, radio.get_band_control().await, &hidden);
            let shown = radio.get_band_display().await;
            findings.equal(&what, shown, &BandDisplay::Single);
            if is_library_first {
                let refused = radio.transmit_for(ptt, SHORT).await;
                findings.holds(
                    matches!(refused, Err(Error::BandHidden { band }) if band == ptt),
                    format!("{what}: {refused:?}"),
                );
                findings.equal(&what, emulated.take_transmissions(), &Vec::new());
                let _done = findings.value(&what, radio.transmit_for(control, SHORT).await);
                findings.equal(&what, emulated.take_transmissions(), &vec![on(control)?]);
            }
            let mut other_program = emulated.connect(Port::Bluetooth).await?;
            let pressed = press_ptt(&mut other_program).await;
            let sent = emulated.take_transmissions();
            let answered = timeout(AFTERWARDS, radio.get_band_control()).await;
            let answers = matches!(answered, Ok(Ok(_)));
            if is_library_first {
                let _done = findings.value(&what, pressed);
                findings.equal(&what, sent, &vec![on(control)?]);
                findings.holds(answers, format!("{what}: {answered:?}"));
            } else {
                findings.refused(&what, pressed);
                findings.equal(&what, sent, &Vec::new());
                findings.holds(!answers, format!("{what}: {answered:?}"));
            }
        }
    }
    findings.conclude()
}

/// The changes that give a band both roles.
fn both_roles(band: Band) -> Result<[Change; 2], Failure> {
    let name = format!("{band} Band");
    let to_band = |setting: Setting| setting.to(name.as_str());
    Ok([to_band(Setting::ControlBand)?, to_band(Setting::PttBand)?])
}

/// The library makes no change with which the radio would have a hidden PTT
/// band, neither by command nor in programming mode.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn no_change_hides_the_ptt_band() -> TestResult {
    let files = tempfile::tempdir()?;
    let (emulated, mut radio) = radio_with([]).await?;
    let mut findings = Findings::default();
    for shown in BANDS {
        radio.set_band_display(BandDisplay::Dual).await?;
        radio
            .set_band_control(BandControl {
                control: shown,
                ptt: shown,
            })
            .await?;
        radio.set_band_display(BandDisplay::Single).await?;
        drop(radio);
        let before = read_memory(&emulated).await?;
        for change in both_roles(other(shown))? {
            for is_programmed in [false, true] {
                let what = format!("{change}, in programming mode: {is_programmed}");
                let mut changes = vec![change.clone()];
                if is_programmed {
                    // It has no command.
                    changes.push(Setting::Beep.to("Off")?);
                }
                let file = files.path().join(format!("{what}.d750"));
                let mut tm_d750 = find_radio(&emulated).await?;
                let refused = tm_d750.change_settings(file, changes).await;
                let is_refused = refused.as_ref().is_err_and(|error| {
                    matches!(
                        error.failure(),
                        CallFailure::Refused(PlanError::Rule { setting, .. })
                            if *setting == change.setting()
                    )
                });
                findings.holds(is_refused, format!("{what}: {refused:?}"));
            }
        }
        let after = read_memory(&emulated).await?;
        findings.equal("the memory", differences(&before, &after), &Vec::new());

        radio = connect(&emulated, Port::PanelUsb).await?;
        let mut other_program = emulated.connect(Port::Bluetooth).await?;
        let _done = findings.value(shown, press_ptt(&mut other_program).await);
        findings.equal(shown, emulated.take_transmissions(), &vec![on(shown)?]);
    }
    findings.conclude()
}

/// Somebody has switched to one band since a change. The undo gives the old
/// control band both roles then, and the PTT key transmits there.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn an_undo_does_not_hide_the_ptt_band() -> TestResult {
    let files = tempfile::tempdir()?;
    let (emulated, mut radio) = radio_with([]).await?;
    let mut findings = Findings::default();
    for control in BANDS {
        for meanwhile in BANDS {
            for is_programmed in [false, true] {
                let what = format!(
                    "back to {control}, from {meanwhile}, in programming mode: {is_programmed}"
                );
                let file = |name: &str| files.path().join(format!("{what} {name}.d750"));
                let old = BandControl {
                    control,
                    ptt: other(control),
                };
                say(&mut radio, "DL 0").await?;
                assign(&mut radio, old).await?;
                drop(radio);
                let mut changes = both_roles(meanwhile)?.to_vec();
                if is_programmed {
                    // It has no command, and the undo turns it on again.
                    changes.push(Setting::Beep.to("Off")?);
                }
                let mut tm_d750 = find_radio(&emulated).await?;
                let report = tm_d750.change_settings(file("before"), changes).await?;

                radio = connect(&emulated, Port::PanelUsb).await?;
                radio.set_band_display(BandDisplay::Single).await?;
                drop(radio);
                let undone = tm_d750.change_settings(file("between"), report.undo());
                let _done = findings.value(&what, undone.await);

                radio = connect(&emulated, Port::PanelUsb).await?;
                let sound = BandControl {
                    control,
                    ptt: control,
                };
                findings.equal(&what, radio.get_band_control().await, &sound);
                let shown = radio.get_band_display().await;
                findings.equal(&what, shown, &BandDisplay::Single);
                let mut other_program = emulated.connect(Port::Bluetooth).await?;
                let _done = findings.value(&what, press_ptt(&mut other_program).await);
                findings.equal(&what, emulated.take_transmissions(), &vec![on(control)?]);
            }
        }
    }
    findings.conclude()
}

/// While either band scans, no transmission goes out on a frequency that the
/// scan has reached. The refusal ends the scan, and the next call transmits.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_scan_ends_before_a_transmission() -> TestResult {
    let (emulated, mut radio) = radio_with([]).await?;
    let mut findings = Findings::default();
    for scanning in BANDS {
        for roles in all_roles() {
            for band in BANDS {
                let what = format!("band {band} while {scanning} scans, {roles}");
                assign(
                    &mut radio,
                    BandControl {
                        control: scanning,
                        ptt: roles.ptt,
                    },
                )
                .await?;
                start_scan(&emulated).await?;
                if roles.control != scanning {
                    let [control, ptt] = [roles.control, roles.ptt].map(u8::from);
                    say(&mut radio, &format!("BC {control},{ptt}")).await?;
                }
                findings.equal(&what, band_scans(&mut radio, scanning).await, &true);
                let _before = emulated.take_transmissions()?;

                let refused = radio.transmit(band).await;
                findings.holds(is_refused(&refused), format!("{what}: {refused:?}"));
                findings.equal(&what, emulated.take_transmissions(), &Vec::new());
                findings.equal(&what, band_scans(&mut radio, scanning).await, &false);
                let control = radio.get_band_control().await.map(|roles| roles.control);
                findings.equal(&what, control, &roles.control);

                let tuned = radio.set_frequency(scanning, frequency_of(scanning)?).await;
                let _done = findings.value(&what, tuned);
                let _done = findings.value(&what, radio.transmit_for(band, SHORT).await);
                findings.equal(&what, emulated.take_transmissions(), &vec![on(band)?]);
            }
        }
    }
    findings.conclude()
}

/// Someone goes on turning the dial for longer than a call waits. It sends no
/// `TX`, which could end all answers.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_band_that_is_tuned_for_long_does_not_transmit() -> TestResult {
    let (emulated, mut radio) = radio_with([]).await?;
    let mut findings = Findings::default();
    for roles in all_roles() {
        for band in BANDS {
            let what = format!("band {band}, {roles}");
            assign(&mut radio, roles).await?;
            let turned = async {
                for _ in 0..60 {
                    emulated.turn_dial(StepDirection::Up, StepCount::ONE)?;
                    sleep(Duration::from_millis(50)).await;
                }
                Ok::<_, Failure>(())
            };
            let (turned, sent) = tokio::join!(turned, radio.transmit_for(band, SHORT));
            turned?;
            findings.holds(
                matches!(sent, Err(Error::BeingTuned)),
                format!("{what}: {sent:?}"),
            );
            findings.equal(&what, emulated.take_transmissions(), &Vec::new());
            let after = radio.get_band_control().await;
            findings.equal(&what, after.map(|roles| roles.control), &roles.control);
            for tuned in BANDS {
                radio.set_frequency(tuned, frequency_of(tuned)?).await?;
            }
            let _done = findings.value(&what, radio.transmit_for(band, SHORT).await);
            findings.equal(&what, emulated.take_transmissions(), &vec![on(band)?]);
        }
    }
    findings.conclude()
}

/// With the beacon method PTT the radio takes a transmission and the beacon
/// after it for one, when the control band is the data band and it transmits on
/// the other one. It does not answer `RX`, and transmits until its time-out
/// timer ends that.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_beacon_by_ptt_can_keep_the_transmitter_on() -> TestResult {
    let changes = [
        Setting::AprsBeaconTx.to("On")?.allow_transmit(),
        Setting::TimeOutTimer.to("0.5 min")?,
    ];
    for data_band in BANDS {
        let (emulated, mut radio) = radio_with(changes.clone()).await?;
        radio.set_beacon_method(BeaconMethod::Ptt).await?;
        let roles = BandControl {
            control: data_band,
            ptt: other(data_band),
        };
        assign(&mut radio, roles).await?;
        radio
            .set_tnc_mode(SelectableTncMode::Aprs, data_band)
            .await?;
        drop(radio);

        let mut port = emulated.connect(Port::PanelUsb).await?;
        let mut buffer = [0; 64];
        port.write(b"TX\r").await?;
        let _answer = port.read(&mut buffer).await?;
        sleep(Duration::from_millis(500)).await;
        port.write(b"RX\r").await?;
        let answer = timeout(Duration::from_secs(20), port.read(&mut buffer)).await;
        assert!(answer.is_err(), "beacons on {data_band}: an answer to RX");
        assert!(emulated.is_transmitting()?, "beacons on {data_band}");
        sleep(Duration::from_secs(12)).await;
        assert!(!emulated.is_transmitting()?, "beacons on {data_band}");
    }
    Ok(())
}

/// A beacon by PTT stays due when the method is Manual again and the TNC off,
/// and a program that comes later cannot see that. A start of the radio drops
/// the beacon, also the one after programming mode.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_start_drops_a_beacon_by_ptt_that_is_due() -> TestResult {
    let changes = [Setting::AprsBeaconTx.to("On")?.allow_transmit()];
    for starts_again in [false, true] {
        let (emulated, mut radio) = radio_with(changes.clone()).await?;
        radio.set_beacon_method(BeaconMethod::Ptt).await?;
        for mode in [SelectableTncMode::Aprs, SelectableTncMode::Off] {
            radio.set_tnc_mode(mode, Band::A).await?;
        }
        radio.set_beacon_method(BeaconMethod::Manual).await?;
        if starts_again {
            radio.enter_mcp().await?.exit().await?;
            sleep(PORTS_VANISH).await;
        }
        drop(radio);
        let mut later = connect(&emulated, Port::Bluetooth).await?;
        let sent = later.transmit_for(Band::A, SHORT).await;
        let what = format!("starts again {starts_again}: {sent:?}");
        assert_eq!(sent.is_ok(), starts_again, "{what}");
        assert_eq!(emulated.is_transmitting()?, !starts_again, "{what}");
    }
    Ok(())
}

/// The library ends every transmission, with beacons by PTT on either band. The
/// beacon follows on its own band. If that is the other band, the band of the
/// transmission stays the control band. Otherwise that is as before.
///
/// When the control band, the data band and the band of the transmission are
/// the same, the beacon is a part of that transmission.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_transmission_ends_with_beacons_by_ptt() -> TestResult {
    let changes = [
        Setting::AprsBeaconTx.to("On")?.allow_transmit(),
        Setting::AprsBeaconInterval.to("0.2 min")?,
        Setting::AprsBeaconDecay.to("Off")?,
    ];
    let mut findings = Findings::default();
    for data_band in BANDS {
        let (emulated, mut radio) = radio_with(changes.clone()).await?;
        radio.set_beacon_method(BeaconMethod::Ptt).await?;
        radio
            .set_tnc_mode(SelectableTncMode::Aprs, data_band)
            .await?;
        for roles in all_roles() {
            for band in BANDS {
                let what = format!("band {band}, beacons on {data_band}, {roles}");
                assign(&mut radio, roles).await?;
                // The interval has to be over before the next beacon.
                sleep(Duration::from_secs(20)).await;
                let _before = emulated.take_transmissions()?;
                let started = Instant::now();
                let _done = findings.value(&what, radio.transmit_for(band, SHORT).await);
                let time = started.elapsed();
                findings.holds(time < A_PACKET_LATER, format!("{what}: {time:?}"));
                sleep(AFTERWARDS).await;
                let mut expected = vec![on(band)?];
                if [band, data_band] != [Band::A; 2] {
                    expected.push(on(data_band)?);
                }
                findings.equal(&what, emulated.take_transmissions(), &expected);
                findings.equal(&what, emulated.is_transmitting(), &false);
                let after = control_band(&emulated).await;
                let stays = if band == data_band {
                    roles.control
                } else {
                    band
                };
                findings.equal(&what, after, &stays);
            }
        }
    }
    findings.conclude()
}

/// The TNC is off while its band is hidden, and on again when the radio answers
/// the command that shows both bands. The library asks right after that: with
/// the beacon method PTT the control band has to fit the beacon that follows,
/// or the radio goes on transmitting. So a transmission ends on the only band
/// that is shown, too.
///
/// The beacon after it can be lost when its band is hidden again. The next one
/// goes out as soon as both bands are shown.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_transmission_ends_with_beacons_by_ptt_on_a_hidden_band() -> TestResult {
    let changes = [
        Setting::AprsBeaconTx.to("On")?.allow_transmit(),
        Setting::AprsBeaconInterval.to("0.2 min")?,
        Setting::AprsBeaconDecay.to("Off")?,
    ];
    let mut findings = Findings::default();
    for shown in BANDS {
        let hidden = other(shown);
        let what = format!("band {shown}, beacons on the hidden band {hidden}");
        let (emulated, mut radio) = radio_with(changes.clone()).await?;
        radio.set_beacon_method(BeaconMethod::Ptt).await?;
        radio.set_tnc_mode(SelectableTncMode::Aprs, hidden).await?;
        let roles = BandControl {
            control: shown,
            ptt: shown,
        };
        assign(&mut radio, roles).await?;

        let mut lines = emulated.connect(Port::Bluetooth).await?;
        for _ in 0..5 {
            radio.set_band_display(BandDisplay::Single).await?;
            let tnc = radio.get_tnc_mode().await.map(|tnc| tnc.mode);
            findings.equal(&what, tnc, &TncMode::Off);
            // Both lines are there at once.
            lines.write(b"DL 0\rTN\r").await?;
            let answers = received(&mut lines).await?;
            let is_on = answers == format!("DL 0\rTN 1,{}\r", u8::from(hidden)).as_bytes();
            let answers = answers.escape_ascii();
            findings.holds(is_on, format!("{what}: {answers}"));
        }
        drop(lines);

        radio.set_band_display(BandDisplay::Single).await?;
        for round in 1..=3 {
            let what = format!("{what}, round {round}");
            // The interval has to be over before the next beacon.
            sleep(Duration::from_secs(20)).await;
            let _before = emulated.take_transmissions()?;
            let started = Instant::now();
            let _done = findings.value(&what, radio.transmit_for(shown, SHORT).await);
            let time = started.elapsed();
            findings.holds(time < A_PACKET_LATER, format!("{what}: {time:?}"));
            sleep(AFTERWARDS).await;
            let sent = emulated.take_transmissions()?;
            let is_ours = sent == [on(shown)?] || sent == [on(shown)?, on(hidden)?];
            findings.holds(is_ours, format!("{what}: {sent:?}"));
            findings.equal(&what, emulated.is_transmitting(), &false);
            let display = radio.get_band_display().await;
            findings.equal(&what, display, &BandDisplay::Single);
            findings.equal(&what, control_band(&emulated).await, &shown);
        }

        let what = format!("{what}, now shown");
        let _done = findings.value(&what, radio.set_band_display(BandDisplay::Dual).await);
        sleep(Duration::from_secs(20)).await;
        let _before = emulated.take_transmissions()?;
        let _done = findings.value(&what, radio.transmit_for(shown, SHORT).await);
        sleep(AFTERWARDS).await;
        let both = vec![on(shown)?, on(hidden)?];
        findings.equal(&what, emulated.take_transmissions(), &both);
    }
    findings.conclude()
}

/// What the radio sends by itself as soon as a transmission is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    Beacon,
    Acknowledgment,
    Relayed,
}

impl Due {
    /// The settings with which the radio does so.
    fn changes(self) -> Result<Vec<Change>, Failure> {
        Ok(match self {
            Self::Beacon => vec![
                Setting::AprsBeaconTx.to("On")?.allow_transmit(),
                Setting::AprsBeaconInterval.to("0.2 min")?,
                Setting::AprsBeaconDecay.to("Off")?,
            ],
            Self::Acknowledgment => Vec::new(),
            Self::Relayed => vec![Setting::AprsDigipeat.to("On")?.allow_transmit()],
        })
    }

    /// The packet that leads to it.
    fn packet(self) -> Result<Option<Vec<u8>>, Failure> {
        let text: &[u8] = match self {
            Self::Beacon => return Ok(None),
            Self::Acknowledgment => b"W1AW-7>APK005::N0CALL-7 :Hello{12",
            Self::Relayed => b"W1AW-7>APK005,N0CALL-7:>Hello",
        };
        Ok(Some(Ax25Packet::from_text(text)?.to_bytes()))
    }
}

/// A packet that the radio wants to send by itself while it transmits waits for
/// the end, and does not prevent it. The control band is as before when the
/// call returns, although the radio refuses that during the packet.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_packet_that_is_due_waits_for_the_end() -> TestResult {
    let mut findings = Findings::default();
    for due in [Due::Beacon, Due::Acknowledgment, Due::Relayed] {
        for data_band in BANDS {
            let (emulated, mut radio) = radio_with(due.changes()?).await?;
            if due == Due::Beacon {
                radio.set_beacon_method(BeaconMethod::Auto).await?;
            }
            radio
                .set_tnc_mode(SelectableTncMode::Aprs, data_band)
                .await?;
            // The first beacon goes out at once.
            sleep(Duration::from_secs(5)).await;
            for roles in all_roles() {
                for band in BANDS {
                    if due != Due::Beacon && band == data_band {
                        // It hears no packet where it transmits.
                        continue;
                    }
                    let what = format!("{due:?} on {data_band}, band {band}, {roles}");
                    assign(&mut radio, roles).await?;
                    let _before = emulated.take_transmissions()?;
                    let begun = radio.transmit(band).await;
                    let begun_at = emulated.take_transmissions()?;
                    let _done = findings.value(&what, begun);
                    let is_right = begun_at.last() == Some(&on(band)?);
                    findings.holds(is_right, format!("{what}: {begun_at:?}"));
                    sleep(Duration::from_millis(500)).await;
                    if let Some(packet) = due.packet()? {
                        emulated.receive_packet(&packet)?;
                    }
                    sleep(Duration::from_secs(13)).await;
                    let asked = Instant::now();
                    let _done = findings.value(&what, radio.receive().await);
                    let time = asked.elapsed();
                    findings.holds(time < A_PACKET_LATER, format!("{what}: {time:?}"));
                    let after = control_band(&emulated).await;
                    findings.equal(&what, after, &roles.control);
                    sleep(AFTERWARDS).await;
                    findings.equal(&what, emulated.is_transmitting(), &false);
                    let next = emulated.take_transmissions();
                    findings.equal(format!("{what}, then"), next, &vec![on(data_band)?]);
                }
            }
        }
    }
    findings.conclude()
}

/// A program at another port has the packets of KISS mode, and the radio
/// transmits for a command. Firmware 1.03 transmits the packets that come
/// meanwhile after that. Firmware 1.02 loses them, and transmits no other one
/// before the next KISS mode.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn packets_that_come_during_a_transmission_can_be_lost() -> TestResult {
    let (emulated, mut radio) = radio_with([Setting::KissInterface.to("Bluetooth")?]).await?;
    let mut kiss = KissLink::new(emulated.connect(Port::Bluetooth).await?);
    let packet = Ax25Packet::from_bytes(&packet(">Hello")?)?;
    let sent = || {
        let sent = emulated.take_sent_packets();
        sent.map(|packets| packets.len())
    };
    let mut findings = Findings::default();
    for data_band in BANDS {
        for band in BANDS {
            for count in [0, 3] {
                let what = |when| format!("{count} packets on {data_band}, band {band}, {when}");
                radio.start_kiss_on_other_port(data_band).await?;
                kiss.send_packet(&packet).await?;
                sleep(AFTERWARDS).await;
                findings.equal(what("before"), sent(), &1);

                let _done = findings.value(what("the beginning"), radio.transmit(band).await);
                for _packet in 0..count {
                    sleep(Duration::from_millis(400)).await;
                    kiss.send_packet(&packet).await?;
                }
                sleep(AFTERWARDS).await;
                findings.equal(what("meanwhile"), sent(), &0);
                let _done = findings.value(what("the end"), radio.receive().await);
                sleep(AFTERWARDS).await;
                let waits = crate::VERSION == FirmwareVersion::V103;
                findings.equal(what("then"), sent(), &if waits { count } else { 0 });

                kiss.send_packet(&packet).await?;
                sleep(AFTERWARDS).await;
                let goes_on = waits || count == 0;
                findings.equal(what("one more"), sent(), &usize::from(goes_on));
                radio
                    .set_tnc_mode(SelectableTncMode::Off, data_band)
                    .await?;
                sleep(AFTERWARDS).await;
                findings.equal(what("after KISS mode"), sent(), &0);
            }
        }
    }
    findings.conclude()
}

/// In DV a call has the destination of the band that the program names, and the
/// bands are as before when the radio has confirmed its end.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_has_the_destination_of_its_band() -> TestResult {
    let (emulated, mut radio) = radio_with([]).await?;
    let slot = radio.get_dstar_slot().await?;
    let callsign = DstarCallsignText {
        callsign: "N0CALL".into(),
        memo: "D750".into(),
    };
    let entry = DstarCallsignEntry::new(slot, callsign)?;
    radio.set_dstar_callsign(&entry).await?;
    let destinations = [(Band::A, "W0AW"), (Band::B, "W2AW")];
    for (band, destination) in destinations {
        radio.set_operating_mode(band, SelectableMode::Dv).await?;
        let mut record = radio.get_channel_record(band).await?;
        record.ur_call = UrCallsign::new(destination)?;
        let _record = radio.set_channel_record(band, &record).await?;
    }
    let mut findings = Findings::default();
    for roles in all_roles() {
        for (band, destination) in destinations {
            let what = format!("band {band}, {roles}");
            assign(&mut radio, roles).await?;
            let _before = emulated.take_transmissions()?;
            let _done = findings.value(&what, radio.transmit_for(band, SHORT).await);
            findings.equal(&what, emulated.take_transmissions(), &vec![on(band)?]);
            let calls = emulated.take_sent_calls()?;
            let called: Vec<_> = calls
                .iter()
                .map(|call| call.header.ur_call.to_string().trim_end().to_owned())
                .collect();
            findings.holds(called == [destination], format!("{what}: {called:?}"));
            let expected = BandControl { ptt: band, ..roles };
            findings.equal(&what, radio.get_band_control().await, &expected);
        }
    }
    findings.conclude()
}
