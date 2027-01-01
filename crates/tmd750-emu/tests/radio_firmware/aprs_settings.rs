//! What the radio does with packets by itself, as the descriptions of its
//! settings say: beacons, objects, answers and relaying, and what it leaves
//! out.

use std::iter;
use std::time::Duration;

use kenwood_tmd750::error::ProtocolError;
use kenwood_tmd750::memory::aprs_messages::{AprsMessage, AprsMessages};
use kenwood_tmd750::memory::aprs_stations::{AprsStation, AprsStations};
use kenwood_tmd750::settings::{Difference, InvalidValue, RestoreReport, Value};
use kenwood_tmd750::types::{
    Frequency, Region, SelectableMode, SelectableTncMode, StepCount, StepDirection, StepSize,
    TuningMode,
};
use kenwood_tmd750::{Band, Change, Error, Setting, TmD750};
use nmea_codec::RawSentence;
use tmd750_emu::radio::{EmulatedRadio, Port};
use tokio::time::{Instant, sleep};

use super::aprs_lists::{hear, listen, read, read_lists, transmitted, write};
use super::modes::check_ports;
use super::support::{
    Failure, Findings, TestResult, change_settings, connect, find_radio, paired, switch_off_and_on,
    switch_on,
};

/// Switch on a radio with the callsign `N0CALL-7` and these settings, and let
/// it listen.
async fn radio_with(changes: impl IntoIterator<Item = Change>) -> Result<EmulatedRadio, Failure> {
    let emulated = switch_on()?;
    let callsign = Setting::AprsMyCallsign.to("N0CALL-7")?;
    change_settings(&emulated, iter::once(callsign).chain(changes)).await?;
    listen(&emulated).await?;
    Ok(emulated)
}

/// Turn a setting on with which the radio transmits by itself.
fn on(setting: Setting) -> Result<Change, InvalidValue> {
    Ok(setting.to("On")?.allow_transmit())
}

/// What the radio has stored for this setting now.
async fn stored(emulated: &EmulatedRadio, setting: Setting) -> Result<Value, Failure> {
    Ok(find_radio(emulated).await?.read_setting(setting).await?)
}

/// The groups of Menus 594 and 595, as their descriptions say. Six codes are
/// too many for the firmware: it loses the first four characters of the list,
/// or the last code when the list fills its place.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_message_is_received_when_a_code_names_its_group() -> TestResult {
    let messages = |codes| Setting::AprsMessageGroups.to(codes);
    let bulletins = |codes| Setting::AprsBulletinGroups.to(codes);
    for (codes, received, ignored) in [
        (
            messages("ONE,T*O,THR*,F-4,FIVE")?,
            &["ONE", "TWO", "THR", "THREE", "F-4", "FIVE"][..],
            &["ONES", "TO", "TWOS", "TH", "F4", "SIX"][..],
        ),
        (messages("*")?, &["ONE", "ANYTHING"], &[]),
        (messages("")?, &["N0CALL-7"], &["ALL"]),
        (
            messages("ONE,TWO,THREE,FOUR,FIVE,SIX")?,
            &["TWO", "THREE", "FOUR", "FIVE", "SIX"],
            &["ONE"],
        ),
        (messages("A,B,C,D,E,F")?, &["C", "D", "E", "F"], &["A", "B"]),
        (bulletins("")?, &["BLN1", "BLN2WX"], &[]),
        (
            bulletins("WX,KWD")?,
            &["BLN2WX", "BLN3KWD"],
            &["BLN1", "BLN4ARRL"],
        ),
        (
            bulletins("AAA,BBB,CCC,DDD,EEE,FFF")?,
            &["BLN2BBB", "BLN3CCC", "BLN4DDD", "BLN5EEE", "BLN6FFF"],
            &["BLN1AAA"],
        ),
    ] {
        let name = codes.to_string();
        let emulated = radio_with([codes]).await?;
        for group in received.iter().chain(ignored) {
            let packet = format!("CLUB>APRS::{group:<9}:{group}");
            hear(&emulated, [packet.as_str()]).await?;
        }
        let messages = AprsMessages::read(&read_lists(&emulated).await?)?;
        let found: Vec<String> = messages.iter().rev().map(AprsMessage::text).collect();
        assert_eq!(found, received, "{name}");
    }
    Ok(())
}

/// Menus 561 to 564, as their descriptions say. `CLUB` asks for no
/// acknowledgment.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_message_gets_the_automatic_answer() -> TestResult {
    for (answer_to, answer, answered) in [
        ("*", "AWAY", &["W1AW", "K1ZZ-9"][..]),
        ("W1*", "AWAY", &["W1AW"]),
        ("K1ZZ-9", "AWAY", &["K1ZZ-9"]),
        ("K1ZZ", "AWAY", &[]),
        ("", "AWAY", &[]),
        ("*", "", &[]),
    ] {
        let emulated = radio_with([
            on(Setting::AprsAutoReply)?,
            Setting::AprsAutoReplyTo.to(answer_to)?,
            Setting::AprsAutoReplyMessage.to(answer)?,
        ])
        .await?;
        let messages = [
            "CLUB>APRS::N0CALL-7 :hello",
            "W1AW>APRS::N0CALL-7 :hello{1",
            "K1ZZ-9>APRS::N0CALL-7 :hello{2",
        ];
        hear(&emulated, messages).await?;
        // The ten seconds of Menu 563, and the time to transmit.
        sleep(Duration::from_secs(20)).await;
        let sent = transmitted(&emulated)?;
        let to: Vec<&str> = sent
            .iter()
            .filter_map(|packet| packet.split_once("::")?.1.split_once(":AA:AWAY"))
            .map(|(to, _end)| to.trim_end())
            .collect();
        assert_eq!(to, answered, "{answer_to:?} {answer:?}: {sent:?}");
    }
    Ok(())
}

/// Menus 580 to 588, as their descriptions say. The radio hears each packet
/// twice within the 28 seconds of Menu 581.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_digipeater_relays_what_its_menus_name() -> TestResult {
    let digipeat = |aliases| {
        vec![
            (Setting::AprsUiDigipeat, "On"),
            (Setting::AprsUiDigipeatAliases, aliases),
        ]
    };
    let flood = |substitution| {
        vec![
            (Setting::AprsUiFlood, "On"),
            (Setting::AprsUiFloodAlias, "CA"),
            (Setting::AprsUiFloodSubstitution, substitution),
        ]
    };
    let trace = |check| {
        vec![
            (Setting::AprsUiTrace, "On"),
            (Setting::AprsUiTraceAlias, "CA"),
            (Setting::AprsUiCheck, check),
        ]
    };
    let my_call = vec![(Setting::AprsDigipeat, "On")];
    for (settings, path, relayed) in [
        (my_call, "N0CALL-7,CA2-1", &["N0CALL-7*,CA2-1"; 2][..]),
        (digipeat(""), "N0CALL-7", &[]),
        (digipeat("AB,CD-1"), "CD-1", &["N0CALL-7*"]),
        (flood("First"), "CA3-3", &["N0CALL-7*,CA3-2"]),
        (flood("First"), "W1AW*,CA3-2", &["W1AW*,CA3-1"]),
        (flood("ID"), "W1AW*,CA3-2", &["N0CALL-7*,CA3-1"]),
        (flood("NOID"), "CA3-3", &["CA3-2"]),
        (trace("28"), "W1AW*,CA3-2", &["W1AW*,N0CALL-7*,CA3-1"]),
        (trace("0"), "CA3-3", &["N0CALL-7*,CA3-2"; 2]),
    ] {
        let mut changes = Vec::new();
        for (setting, value) in &settings {
            changes.push(setting.to(*value)?.allow_transmit());
        }
        let emulated = radio_with(changes).await?;
        let packet = |path: &str| format!("CLUB>APRS,{path}:hello");
        hear(&emulated, [packet(path).as_str(); 2]).await?;
        let expected: Vec<String> = relayed.iter().map(|path| packet(path)).collect();
        assert_eq!(transmitted(&emulated)?, expected, "{settings:?}");
    }
    Ok(())
}

/// The library takes only letters and digits as the alias of Menu 588, as the
/// radio does. A hyphen in the memory ends the alias, and one with a comma is
/// in no path, so neither of them makes two aliases.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_uitrace_alias_is_one_callsign() -> TestResult {
    let alias = Region::new(0x5_09A1, 0x5_09A6)?;
    for (stored, path, relayed) in [
        (b"CA\0\0\0", "CA3-3", Some("N0CALL-7*,CA3-2")),
        (b"CA-NY", "CA3-3", Some("N0CALL-7*,CA3-2")),
        (b"CA-NY", "NY3-3", None),
        (b"CA-1\0", "CA-1", None),
        (b"CA,NY", "CA3-3", None),
        (b"CA,NY", "NY3-3", None),
    ] {
        let emulated = radio_with([on(Setting::AprsUiTrace)?]).await?;
        let before = read(&emulated, &[alias]).await?;
        let mut after = before.clone();
        after.bytes_mut(alias)?.copy_from_slice(stored);
        write(&emulated, &before, &after).await?;
        let packet = |path: &str| format!("CLUB>APRS,{path}:hello");
        hear(&emulated, [packet(path).as_str()]).await?;
        let expected: Vec<String> = relayed.map(packet).into_iter().collect();
        let stored = String::from_utf8_lossy(stored);
        assert_eq!(transmitted(&emulated)?, expected, "{stored:?}, {path}");
    }
    Ok(())
}

/// Menu 591, as its descriptions say. Here each station has the name of the
/// address to which it sends.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_network_decides_which_stations_are_listed() -> TestResult {
    let mut findings = Findings::default();
    for (network, address, listed) in [
        (
            "APRS (APK103)",
            "CLUB",
            &["APRS", "APK103", "TEST", "SPCL"][..],
        ),
        ("Altnet", "CLUB", &["CLUB"]),
        ("Altnet", "CLUB-1", &["CLUB-1"]),
        ("Altnet", "TEST", &["TEST"]),
    ] {
        let emulated = radio_with([
            Setting::AprsNetwork.to(network)?,
            Setting::AprsAltnetAddress.to(address)?,
        ])
        .await?;
        for name in ["APRS", "APK103", "CLUB", "CLUB-1", "CLUBS", "TEST", "SPCL"] {
            let beacon = format!("{name}>{name}:!4903.50N/07201.75W-");
            hear(&emulated, [beacon.as_str()]).await?;
        }
        let from_every_network = [
            "MICE>T7SYWP:`(_fn\"Oj/",
            "OTHER>OTHER::N0CALL-7 :hello",
            "OTHER>OTHER::BLN1     :to all",
        ];
        hear(&emulated, from_every_network).await?;

        let lists = read_lists(&emulated).await?;
        let stations = AprsStations::read(&lists)?;
        let found: Vec<String> = stations.iter().rev().map(AprsStation::name).collect();
        let expected: Vec<&str> = listed.iter().copied().chain(["MICE"]).collect();
        findings.holds(
            found == expected,
            format!("{network}, {address}: {found:?}"),
        );
        let messages = AprsMessages::read(&lists)?;
        let found: Vec<String> = messages.iter().rev().map(AprsMessage::text).collect();
        findings.holds(
            found == ["hello", "to all"],
            format!("{network}, {address}: {found:?}"),
        );
    }
    findings.conclude()
}

/// Menu 551. A packet of two types is received while one of them is on.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_packet_filter_leaves_out_its_type() -> TestResult {
    let packets = [
        "WX>APRS:!4903.50N/07201.75W_220/004g005t077",
        "DIGI>APRS:!4903.50N/07201.75W#",
        "CAR>APRS:=4903.50N/07201.75W>090/010",
        "W1AW>APRS:;EYE      *092345z4903.50N/07201.75WE",
        "W1AW>APRS:;RACE CAR *092345z4903.50N/07201.75W>",
        "TRACK>T7SYWP:`(_fn\"Oj/of no known type",
        "HOUSE>APRS:!4903.50N/07201.75W-",
    ];
    for (off, left_out) in [
        (&[Setting::AprsFilterWeather][..], &["WX"][..]),
        (&[Setting::AprsFilterDigipeater], &["DIGI"]),
        (&[Setting::AprsFilterMobile], &["CAR"]),
        (&[Setting::AprsFilterObject], &["EYE"]),
        (
            &[Setting::AprsFilterObject, Setting::AprsFilterMobile],
            &["CAR", "EYE", "RACE CAR"],
        ),
        (&[Setting::AprsFilterOneWay], &["TRACK"]),
        (&[Setting::AprsFilterOthers], &["HOUSE"]),
    ] {
        let changes: Result<Vec<Change>, _> = off.iter().map(|filter| filter.to("Off")).collect();
        let emulated = radio_with(changes?).await?;
        hear(&emulated, packets).await?;
        let stations = AprsStations::read(&read_lists(&emulated).await?)?;
        let found: Vec<String> = stations.iter().rev().map(AprsStation::name).collect();
        let all = ["WX", "DIGI", "CAR", "EYE", "RACE CAR", "TRACK", "HOUSE"];
        let expected: Vec<&str> = all
            .into_iter()
            .filter(|name| !left_out.contains(name))
            .collect();
        assert_eq!(found, expected, "without {off:?}");
    }
    Ok(())
}

/// The memory, and so a file, holds what the keys APRS, BCON and OBJ have
/// turned on. A radio with these settings sends its beacon and the object
/// without anybody touching it. A restore leaves them as they are in the radio.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_restored_file_turns_nothing_on_or_off_that_transmits() -> TestResult {
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let kept = |report: &RestoreReport| -> Vec<Setting> {
        report.kept().iter().map(Difference::setting).collect()
    };
    let keys = [
        Setting::TncMode,
        Setting::AprsBeaconTx,
        Setting::AprsObjectTx,
    ];
    let half_a_minute = Duration::from_secs(30);
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let place = [
        Setting::AprsMyCallsign.to("N0CALL-7")?,
        Setting::AprsObject1Name.to("RACE")?,
        // Without a GPS receiver the radio knows only a stored position.
        Setting::MyPosition.to("My Position 1")?,
    ];
    let _report = radio.change_settings(file("new"), place).await?;
    let pressed = [
        Setting::TncMode.to("APRS")?.allow_transmit(),
        on(Setting::AprsBeaconTx)?,
        on(Setting::AprsObjectTx)?,
    ];
    let turned_on = radio.change_settings(file("off"), pressed).await?;
    let _saved = radio.back_up(file("on")).await?;
    let report = radio.restore(file("still on"), file("off")).await?;
    assert_eq!(kept(&report), keys, "{report}");
    assert_eq!(report.backup_file(), None, "nothing had to be written");
    sleep(half_a_minute).await;
    let sent = transmitted(&emulated)?;
    let (objects, beacons): (Vec<&String>, Vec<&String>) =
        sent.iter().partition(|packet| packet.contains(":;RACE "));
    assert!(!objects.is_empty() && !beacons.is_empty(), "{sent:?}");

    let _undone = radio
        .change_settings(file("on too"), turned_on.undo())
        .await?;
    sleep(half_a_minute).await;
    let _before = transmitted(&emulated)?;
    let report = radio.restore(file("off again"), file("on")).await?;
    assert_eq!(kept(&report), keys, "{report}");
    sleep(half_a_minute).await;
    assert_eq!(transmitted(&emulated)?, [""; 0], "nothing is sent");
    let settings = radio.read_settings().await?;
    for key in keys {
        assert!(settings.get(key).is_off(), "{key}");
    }
    Ok(())
}

/// The command `BE` does what the BCON key does: with the method Manual it
/// sends a beacon, and with the other ones it turns the beacons on and off.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_beacon_key_sends_one_or_turns_them_on_and_off() -> TestResult {
    let mut findings = Findings::default();
    // How many beacons are sent in half a minute, in which PTT is pressed once,
    // and what is stored then: after the key was pressed once and twice.
    for (method, expected) in [
        ("Manual", [(1, "Off"), (1, "Off")]),
        ("PTT", [(1, "On"), (0, "Off")]),
        ("Auto", [(3, "On"), (0, "Off")]),
    ] {
        let emulated = radio_with([
            Setting::AprsBeaconMethod.to(method)?.allow_transmit(),
            Setting::AprsBeaconInterval.to("0.2 min")?,
            Setting::AprsBeaconDecay.to("Off")?,
            Setting::MyPosition.to("My Position 1")?,
        ])
        .await?;
        for (sent, state) in expected {
            let _before = transmitted(&emulated)?;
            let mut radio = connect(&emulated, Port::PanelUsb).await?;
            // The call for the other methods leaves the radio as it is.
            let not_done = if method == "Manual" {
                radio.send_aprs_beacon().await?;
                radio.toggle_aprs_beacons().await
            } else {
                radio.toggle_aprs_beacons().await?;
                radio.send_aprs_beacon().await
            };
            let is_refused = matches!(
                not_done,
                Err(Error::BeaconsManual | Error::BeaconsNotManual { .. })
            );
            findings.holds(is_refused, format!("{method}: {not_done:?}"));
            sleep(Duration::from_secs(5)).await;
            radio
                .transmit_for(Band::A, Duration::from_millis(300))
                .await?;
            drop(radio);
            sleep(Duration::from_secs(25)).await;
            let beacons = transmitted(&emulated)?.len();
            findings.holds(beacons == sent, format!("{method}: {beacons} not {sent}"));
            let found = stored(&emulated, Setting::AprsBeaconTx).await?;
            findings.holds(found == state, format!("{method}: {found} not {state}"));
        }
    }
    findings.conclude()
}

/// The method Temp. of an object, as its description says. The radio then turns
/// [`Setting::AprsObjectTx`] off by itself.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_temporary_object_is_sent_eight_times() -> TestResult {
    let emulated = radio_with([
        Setting::AprsObject1Name.to("RACE")?,
        on(Setting::AprsObjectTx)?,
    ])
    .await?;
    let start = Instant::now();
    let mut sent = Vec::new();
    while start.elapsed() < Duration::from_mins(33) {
        sleep(Duration::from_secs(1)).await;
        let packets = transmitted(&emulated)?;
        sent.extend(packets.iter().map(|_object| start.elapsed().as_secs()));
    }
    let pauses: Vec<u64> = sent
        .iter()
        .zip(sent.iter().skip(1))
        .map(|(sent, next)| next - sent)
        .collect();
    let expected = [15, 30, 60, 120, 240, 480, 960];
    let is_near = |(pause, expected): (&u64, &u64)| pause.abs_diff(*expected) <= 2;
    assert!(
        pauses.len() == expected.len() && pauses.iter().zip(&expected).all(is_near),
        "{sent:?}"
    );
    let state = stored(&emulated, Setting::AprsObjectTx).await?;
    assert_eq!(state, "Off", "after the last one");
    Ok(())
}

/// The radio keeps KISS mode while it is switched off, and takes no commands at
/// the port of Menu 984, until a program that connects there ends it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_stored_kiss_mode_takes_the_port_of_menu_984() -> TestResult {
    let emulated = switch_on()?;
    let changes = [
        Setting::KissInterface.to("Bluetooth")?,
        Setting::TncMode.to("KISS")?.allow_transmit(),
    ];
    change_settings(&emulated, changes).await?;
    check_ports(&emulated, "KISS mode").await?;
    let emulated = switch_off_and_on(emulated)?;
    check_ports(&emulated, "KISS mode, switched off and on").await?;

    drop(emulated.connect(Port::Bluetooth).await?);
    let mut radio = TmD750::with_host(emulated.host(), paired()?);
    let _status = radio.read_status().await?;
    drop(radio);
    assert_eq!(stored(&emulated, Setting::TncMode).await?, "Off");
    check_ports(&emulated, "after KISS mode").await
}

/// Menu 50A. While APRS is on, a lock holds for the commands of a program, too,
/// as its description says.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_lock_of_aprs_mode_holds_for_commands() -> TestResult {
    let locks = [
        (None, &[][..]),
        (
            Some(Setting::AprsLockFrequency),
            &["mode", "step size", "step", "channels"],
        ),
        (Some(Setting::AprsLockPtt), &["transmit"]),
        (Some(Setting::AprsLockAprsKey), &["TNC"]),
    ];
    for (lock, refused) in locks {
        let changes: Result<Vec<Change>, _> = lock.iter().map(|lock| lock.to("On")).collect();
        let emulated = radio_with(changes?).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let transmitted = radio
            .transmit_for(Band::A, Duration::from_millis(300))
            .await;
        sleep(Duration::from_secs(1)).await;
        let frequency = Frequency::new(146_520_000)?;
        let up = radio.step(Band::A, StepDirection::Up, StepCount::ONE).await;
        let answers = [
            ("transmit", transmitted),
            ("step", up.map(|_stepped| ())),
            ("frequency", radio.set_frequency(Band::A, frequency).await),
            (
                "step size",
                radio.set_step_size(Band::A, StepSize::Hz10000).await,
            ),
            (
                "mode",
                radio.set_operating_mode(Band::A, SelectableMode::Nfm).await,
            ),
            (
                "channels",
                radio.set_tuning_mode(Band::A, TuningMode::Memory).await,
            ),
            (
                "TNC",
                radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await,
            ),
        ];
        for (command, answer) in answers {
            let is_refused = match answer {
                Ok(()) => false,
                Err(Error::Protocol(ProtocolError::NotAvailable { .. })) => true,
                Err(error) => return Err(error.into()),
            };
            assert_eq!(
                is_refused,
                refused.contains(&command),
                "{command} with {lock:?}"
            );
        }
    }
    Ok(())
}

/// A vehicle whose GPS receiver tells the radio where it is, once a second.
pub(crate) struct Vehicle {
    emulated: EmulatedRadio,
    /// The time since noon, which is also the way that it has gone.
    seconds: u32,
    /// Where it goes, in degrees.
    course: u32,
}

impl Vehicle {
    /// A vehicle with this radio.
    pub(crate) const fn of(emulated: EmulatedRadio) -> Self {
        Self {
            emulated,
            seconds: 0,
            course: 10,
        }
    }

    /// A vehicle with these settings, and with its beacons on.
    async fn with(changes: impl IntoIterator<Item = Change>) -> Result<Self, Failure> {
        let beacons = [on(Setting::AprsBeaconTx)?];
        Ok(Self::of(
            radio_with(beacons.into_iter().chain(changes)).await?,
        ))
    }

    /// Drive with this speed, in tenths of a knot, for some seconds, and return
    /// those in which the radio has sent a beacon.
    pub(crate) async fn drive(&mut self, speed: u32, seconds: u32) -> Result<Vec<u32>, Failure> {
        let knots = format!("{:03}.{}", speed / 10, speed % 10);
        let kilometers = (speed * 1852 + 500) / 1000;
        let kilometers = format!("{:03}.{}", kilometers / 10, kilometers % 10);
        let course = format!("{:03}.0", self.course);
        let mut sent = Vec::new();
        for second in 1..=seconds {
            self.seconds += 1;
            let time = format!("12{:02}{:02}.000", self.seconds / 60, self.seconds % 60);
            let place = format!("4807.{:04},N,01131.0000,E", self.seconds * 5);
            for body in [
                format!("GNGGA,{time},{place},1,08,0.9,545.4,M,46.9,M,,"),
                format!("GNGLL,{place},{time},A,A"),
                "GNGSA,A,3,02,05,07,09,13,15,20,30,,,,,1.5,0.9,1.2".to_owned(),
                "GPGSV,1,1,04,02,60,120,40,05,45,200,38,07,30,090,35,09,20,300,33".to_owned(),
                format!("GNRMC,{time},A,{place},{knots},{course},010126,,,A"),
                format!("GNVTG,{course},T,,M,{knots},N,{kilometers},K,A"),
            ] {
                let sentence = RawSentence::new(&body)?;
                self.emulated.receive_gps_sentence(sentence.as_str())?;
            }
            sleep(Duration::from_secs(1)).await;
            let packets = self.emulated.take_sent_packets()?;
            sent.extend(packets.iter().map(|_beacon| second));
        }
        Ok(sent)
    }
}

/// The two speeds that no menu shows count in whole knots. A station that
/// stands makes the pause between its beacons longer each time.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_station_stands_until_it_reaches_the_moving_speed() -> TestResult {
    let mut findings = Findings::default();
    for (before, speed, stands) in [
        (200, 110, false),
        (200, 109, true),
        (50, 199, true),
        (50, 200, false),
    ] {
        let mut vehicle = Vehicle::with([
            Setting::AprsStoppedSpeed.to("10 knots")?,
            Setting::AprsMovingSpeed.to("20 knots")?,
        ])
        .await?;
        let first = vehicle.drive(before, 20).await?;
        findings.holds(!first.is_empty(), format!("{before}: {first:?}"));
        // A station that stands waits for one minute, then for two.
        let sent = vehicle.drive(speed, 300).await?;
        let is_longer = |(sent, next): (&u32, &u32)| next - sent > 90;
        let found = sent.iter().zip(sent.iter().skip(1)).any(is_longer);
        findings.holds(found == stands, format!("{before}, {speed}: {sent:?}"));
    }
    findings.conclude()
}

/// The speeds of Menu 530 are in the unit of Menu 970. The radio counts its own
/// speed in whole knots first, so 5.9 knots are less than 10 km/h. Between the
/// two speeds the beacons come less often as the speed falls.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn smart_beacons_come_as_often_as_the_speed_says() -> TestResult {
    let mut findings = Findings::default();
    for (units, speed, expected) in [
        ("knots, nm", 99, 60),
        ("knots, nm", 100, 50),
        ("knots, nm", 250, 20),
        ("knots, nm", 600, 10),
        ("km/h, km", 59, 60),
        ("km/h, km", 60, 45),
        ("mi/h, mile", 89, 60),
        ("mi/h, mile", 90, 50),
    ] {
        let mut vehicle = Vehicle::with([
            Setting::SpeedDistanceUnits.to(units)?,
            Setting::AprsBeaconMethod
                .to("SmartBeaconing")?
                .allow_transmit(),
            Setting::AprsSmartBeaconingLowSpeed.to("10")?,
            Setting::AprsSmartBeaconingHighSpeed.to("50")?,
            Setting::AprsSmartBeaconingSlowRate.to("1 min")?,
            Setting::AprsSmartBeaconingFastRate.to("10 sec")?,
        ])
        .await?;
        let sent = vehicle.drive(speed, 80).await?;
        let pause = match sent.as_slice() {
            [first, second, ..] => second - first,
            _ => 0,
        };
        // The first beacon goes out up to two seconds late.
        findings.holds(
            pause.abs_diff(expected) <= 2,
            format!("{units}, {speed}: {sent:?}, not every {expected} s"),
        );
    }
    findings.conclude()
}

/// Menus 533 to 535, as their descriptions say. At 20 knots a turn slope of 24
/// asks for 12 degrees more than the turn angle of 30.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_turn_sends_a_smart_beacon() -> TestResult {
    let mut findings = Findings::default();
    for (turn, is_sent) in [(41, false), (43, true)] {
        let mut vehicle = Vehicle::with([
            Setting::SpeedDistanceUnits.to("knots, nm")?,
            Setting::AprsBeaconMethod
                .to("SmartBeaconing")?
                .allow_transmit(),
            Setting::AprsSmartBeaconingHighSpeed.to("20")?,
            Setting::AprsSmartBeaconingFastRate.to("180 sec")?,
            Setting::AprsSmartBeaconingTurnAngle.to("30 deg")?,
            Setting::AprsSmartBeaconingTurnSlope.to("24")?,
            Setting::AprsSmartBeaconingTurnTime.to("5 sec")?,
        ])
        .await?;
        let first = vehicle.drive(200, 20).await?;
        findings.holds(first.len() == 1, format!("at first: {first:?}"));
        // The radio compares a course with the one of the last turn that it sent.
        vehicle.course = 100;
        let long = vehicle.drive(200, 10).await?;
        findings.holds(long.len() == 1, format!("a sharp turn: {long:?}"));
        vehicle.course += turn;
        let sent = vehicle.drive(200, 10).await?;
        findings.holds(
            sent.len() == usize::from(is_sent),
            format!("{turn} degrees: {sent:?}"),
        );
    }
    findings.conclude()
}
