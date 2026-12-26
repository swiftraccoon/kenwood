use std::collections::BTreeSet;

use kenwood_transport::{MockTransport, TransportError};

use super::*;
use crate::settings::fixture::factory;
use crate::types::Profile;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A radio that answers `script`, preceded by the identity that the first
/// setter asks for when `writes` is set.
fn radio(writes: bool, script: &[(&str, &str)]) -> Radio<MockTransport> {
    let mut mock = MockTransport::new();
    let identity = [("ID", "ID TM-D750"), ("FV", "FV 1.02"), ("TY", "TY K,2,1")];
    let (reads, changes) = script.split_at(
        script
            .iter()
            .position(|(command, _)| *command == "--")
            .unwrap_or(script.len()),
    );
    let identity = identity.iter().filter(|_| writes);
    for (command, reply) in reads.iter().chain(identity).chain(changes.iter().skip(1)) {
        mock.expect(
            format!("{command}\r").as_bytes(),
            format!("{reply}\r").as_bytes(),
        );
    }
    Radio::new(mock)
}

/// A command, its reply and what the settings then show.
type Reading = (
    &'static str,
    &'static str,
    &'static [(Setting, &'static str)],
);

/// Each command with its reply on a new radio.
const FACTORY: [Reading; 15] = [
    ("SH 0", "SH 0,2", &[(Setting::AmHighCut, "6.0 kHz")]),
    ("VX", "VX 0", &[(Setting::Vox, "Off")]),
    ("VG", "VG 4", &[(Setting::VoxGain, "4")]),
    ("VD", "VD 1", &[(Setting::VoxDelay, "500 ms")]),
    (
        "GP",
        "GP 1,0",
        &[(Setting::BuiltInGps, "On"), (Setting::GpsPcOutput, "Off")],
    ),
    ("MS", "MS 0", &[(Setting::MyPosition, "GPS")]),
    (
        "GS",
        "GS 1,0,0,0,1,0",
        &[
            (Setting::GpsSentenceGga, "On"),
            (Setting::GpsSentenceGll, "Off"),
            (Setting::GpsSentenceGsa, "Off"),
            (Setting::GpsSentenceGsv, "Off"),
            (Setting::GpsSentenceRmc, "On"),
            (Setting::GpsSentenceVtg, "Off"),
        ],
    ),
    ("CS", "CS NOCALL", &[(Setting::AprsMyCallsign, "NOCALL")]),
    ("AS", "AS 0", &[(Setting::AprsDataSpeed, "1200 bps")]),
    ("PT", "PT 2", &[(Setting::AprsBeaconMethod, "Auto")]),
    ("BT", "BT 0", &[(Setting::Bluetooth, "Off")]),
    ("EB", "EB 1", &[(Setting::ExternalDataBand, "B Band")]),
    ("ES", "ES 0", &[(Setting::ExternalDataSpeed, "1200 bps")]),
    ("DS", "DS 1", &[(Setting::DvMyCallsign, "Callsign 1")]),
    (
        "DC 1",
        "DC 1,,",
        &[
            (Setting::DvMyCallsign1, ""),
            (Setting::DvMyCallsign1Memo, ""),
        ],
    ),
];

#[tokio::test]
async fn a_command_shows_what_the_memory_shows() -> TestResult {
    let settings = factory()?;
    let mut seen = BTreeSet::new();
    for (command, reply, shows) in FACTORY {
        for (setting, expected) in shows {
            let mut radio = radio(false, &[(command, reply)]);
            let value = radio.get_setting(*setting).await?;
            assert_eq!(value, *expected, "{setting}");
            assert_eq!(value, settings.get(*setting), "{setting}");
            radio.into_transport().assert_complete();
            let _new = seen.insert(*setting);
        }
    }
    let commanded: BTreeSet<Setting> = Setting::ALL
        .iter()
        .copied()
        .filter(|setting| setting.has_command())
        .collect();
    let other_callsigns = Command::ALL
        .iter()
        .filter(|command| matches!(command, Command::Callsign(2..)))
        .flat_map(|command| command.settings())
        .copied();
    seen.extend(other_callsigns);
    assert_eq!(seen, commanded, "each setting with a command is read here");
    Ok(())
}

#[tokio::test]
async fn every_value_goes_out_and_comes_back() -> TestResult {
    // The value to set, the reply before, and the line that sets it.
    let cases = [
        (Setting::AmHighCut, "3.0 kHz", "SH 0", "SH 0,2", "SH 0,0"),
        (Setting::AmHighCut, "7.5 kHz", "SH 0", "SH 0,2", "SH 0,3"),
        (Setting::VoxGain, "9", "VG", "VG 4", "VG 9"),
        (Setting::VoxDelay, "3000 ms", "VD", "VD 1", "VD 6"),
        (Setting::BuiltInGps, "Off", "GP", "GP 1,1", "GP 0,1"),
        (Setting::GpsPcOutput, "On", "GP", "GP 0,0", "GP 0,1"),
        (Setting::MyPosition, "My Position 1", "MS", "MS 0", "MS 1"),
        (Setting::MyPosition, "My Position 5", "MS", "MS 0", "MS 5"),
        (Setting::MyPosition, "GPS", "MS", "MS 3", "MS 0"),
        (
            Setting::GpsSentenceVtg,
            "On",
            "GS",
            "GS 1,0,0,0,1,0",
            "GS 1,0,0,0,1,1",
        ),
        (
            Setting::AprsMyCallsign,
            "N0CALL-7",
            "CS",
            "CS NOCALL",
            "CS N0CALL-7",
        ),
        (Setting::AprsDataSpeed, "9600 bps", "AS", "AS 0", "AS 1"),
        (Setting::AprsBeaconMethod, "Manual", "PT", "PT 2", "PT 0"),
        (Setting::AprsBeaconMethod, "PTT", "PT", "PT 2", "PT 1"),
        (Setting::Bluetooth, "On", "BT", "BT 0", "BT 1"),
        (Setting::ExternalDataBand, "A Band", "EB", "EB 1", "EB 0"),
        (Setting::ExternalDataSpeed, "9600 bps", "ES", "ES 0", "ES 1"),
        (Setting::DvMyCallsign, "Callsign 6", "DS", "DS 1", "DS 6"),
        (
            Setting::DvMyCallsign3,
            "N0CALL",
            "DC 3",
            "DC 3,,HOME",
            "DC 3,N0CALL,HOME",
        ),
        (
            Setting::DvMyCallsign6Memo,
            "",
            "DC 6",
            "DC 6,N0CALL,HOME",
            "DC 6,N0CALL,",
        ),
    ];
    for (setting, value, read, before, after) in cases {
        let mut radio = radio(
            true,
            &[(read, before), ("--", ""), (after, after), (read, after)],
        );
        let report = radio.set_settings([setting.to(value)?]).await?;
        radio.into_transport().assert_complete();
        let [difference] = report.changed() else {
            return Err(format!("{setting} changed: {report}").into());
        };
        assert_eq!(difference.setting(), setting);
        assert_eq!(*difference.after(), value, "{setting}");
        let undo = report.undo();
        let [back] = undo.as_slice() else {
            return Err(format!("{setting} has one undo").into());
        };
        assert_eq!(back.value(), difference.before(), "{setting}");
        assert_eq!(report.backup_file(), None);
    }
    Ok(())
}

#[tokio::test]
async fn settings_of_one_command_go_out_together() -> TestResult {
    let mut radio = radio(
        true,
        &[
            ("GP", "GP 1,0"),
            ("DC 2", "DC 2,,"),
            ("VG", "VG 4"),
            ("--", ""),
            ("GP 0,1", "GP 0,1"),
            ("GP", "GP 0,1"),
            ("DC 2,N0CALL,CAR", "DC 2,N0CALL,CAR"),
            ("DC 2", "DC 2,N0CALL,CAR"),
        ],
    );
    let report = radio
        .set_settings([
            Setting::BuiltInGps.to("Off")?,
            Setting::DvMyCallsign2.to("n0call")?,
            Setting::GpsPcOutput.to("On")?,
            Setting::VoxGain.to(4)?,
            Setting::DvMyCallsign2Memo.to("CAR")?,
        ])
        .await?;
    radio.into_transport().assert_complete();
    assert_eq!(
        report.to_string(),
        "Menu 400 Built-in GPS: On -> Off\n\
         Menu 610 DV My Callsign 2: \"\" -> \"N0CALL\"\n\
         Menu 403 GPS PC Output: Off -> On\n\
         Menu 610 DV My Callsign 2 Memo: \"\" -> \"CAR\"",
        "the VOX gain was 4 already"
    );
    Ok(())
}

#[tokio::test]
async fn what_the_radio_cannot_do_sends_nothing() -> TestResult {
    let cases = [
        (
            vec![Setting::VoxGain.to(1)?, Setting::BeepVolume.to(1)?],
            "Menu 921 Beep Volume has no command; UsbRadio reads and changes it in programming \
             mode",
        ),
        (
            vec![Setting::VoxGain.to(1)?.in_profile(Profile::Pm1)],
            "a command reaches the profile in use; UsbRadio changes Menu 151 VOX Gain in another",
        ),
        (
            vec![Setting::Vox.to("On (Data)")?],
            "Menu 150 VOX: with On (Data) the radio may transmit by itself or call for help; \
             Change::allow_transmit accepts that",
        ),
    ];
    for (changes, reason) in cases {
        let mut radio = radio(false, &[]);
        let refused = radio.set_settings(changes).await;
        assert_eq!(
            refused.map_err(|error| error.to_string()).err(),
            Some(reason.to_owned())
        );
        radio.into_transport().assert_complete();
    }
    let mut empty = radio(false, &[]);
    let report = empty.set_settings([]).await?;
    assert_eq!(report.changed(), []);
    Ok(())
}

/// The same connection, given to the library as one over Bluetooth.
fn over_bluetooth(radio: Radio<MockTransport>) -> [Radio<MockTransport>; 2] {
    let since_exit = std::time::Duration::ZERO;
    [
        Radio::new_bluetooth(radio.into_transport()),
        Radio::new_bluetooth_after_exit(MockTransport::new(), since_exit),
    ]
}

/// A connection that says by itself that it uses Bluetooth.
#[derive(Debug)]
struct Rfcomm(MockTransport);

impl Transport for Rfcomm {
    fn uses_bluetooth(&self) -> bool {
        true
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.0.write(data).await
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        self.0.read(buffer).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.close().await
    }
}

#[tokio::test]
async fn bluetooth_stays_on_while_it_carries_the_connection() -> TestResult {
    let off = || Setting::Bluetooth.to("Off");
    for mut radio in over_bluetooth(radio(false, &[])) {
        let refused = radio
            .set_settings([Setting::VoxGain.to(5)?, off()?.allow_transmit()])
            .await;
        assert_eq!(
            refused.map_err(|error| error.to_string()).err().as_deref(),
            Some(
                "Menu 930 Bluetooth: with Off the computer can lose the radio until this is \
                 changed back at the radio; Change::allow_disconnect accepts that"
            )
        );
        radio.into_transport().assert_complete();
    }
    let mut native = Radio::new(Rfcomm(MockTransport::new()));
    let refused = native.set_settings([off()?]).await;
    assert!(
        matches!(
            refused,
            Err(CommandError::Plan(PlanError::NotAllowed {
                effect: Effect::Disconnects,
                ..
            }))
        ),
        "{refused:?}"
    );
    native.into_transport().0.assert_complete();

    // With the permission it goes out, after what else is to be changed.
    let script = [
        ("BT", "BT 1"),
        ("VG", "VG 4"),
        ("--", ""),
        ("VG 5", "VG 5"),
        ("VG", "VG 5"),
        ("BT 0", "BT 0"),
        ("BT", "BT 0"),
    ];
    let [mut allowed, _] = over_bluetooth(radio(true, &script));
    let report = allowed
        .set_settings([off()?.allow_disconnect(), Setting::VoxGain.to(5)?])
        .await?;
    assert_eq!(report.changed().len(), 2, "{report}");
    allowed.into_transport().assert_complete();

    // Over USB it needs none.
    let script = [("BT", "BT 1"), ("--", ""), ("BT 0", "BT 0"), ("BT", "BT 0")];
    let mut usb = radio(true, &script);
    let _report = usb.set_settings([off()?]).await?;
    usb.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn the_last_sentence_stays_on() -> TestResult {
    let mut radio = radio(false, &[("GS", "GS 0,0,0,0,1,0")]);
    let refused = radio
        .set_settings([Setting::GpsSentenceRmc.to("Off")?])
        .await;
    assert!(
        matches!(
            refused,
            Err(CommandError::Plan(PlanError::Rule {
                condition: NO_GPS_SENTENCE,
                ..
            }))
        ),
        "{refused:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_failed_change_says_how_to_go_back() -> TestResult {
    let mut radio = radio(
        true,
        &[
            ("VG", "VG 4"),
            ("VD", "VD 1"),
            ("--", ""),
            ("VG 5", "VG 5"),
            ("VG", "VG 5"),
            ("VD 2", "N"),
            ("VD 2", "N"),
        ],
    );
    let changes = || {
        let delay = Setting::VoxDelay.to("750 ms")?;
        Ok::<_, crate::settings::InvalidValue>([Setting::VoxGain.to(5)?, delay])
    };
    let failed = radio.set_settings(changes()?).await;
    let Err(CommandError::Interrupted {
        undo, uncertain, ..
    }) = failed
    else {
        return Err(format!("{failed:?}").into());
    };
    let back = [Setting::VoxGain.to(4)?, Setting::VoxDelay.to("500 ms")?];
    assert_eq!(undo, back);
    assert_eq!(uncertain, [], "the radio refused the second change");
    radio.into_transport().assert_complete();

    let mut breaks = self::radio(
        true,
        &[
            ("VG", "VG 4"),
            ("VD", "VD 1"),
            ("--", ""),
            ("VG 5", "VG 5"),
            ("VG", "VG 5"),
            ("VD 2", "VD 7"),
        ],
    );
    let failed = breaks.set_settings(changes()?).await;
    let Err(CommandError::Interrupted {
        undo, uncertain, ..
    }) = failed
    else {
        return Err(format!("{failed:?}").into());
    };
    assert_eq!(undo, back);
    let [delay] = uncertain.as_slice() else {
        return Err(format!("one setting is in doubt: {uncertain:?}").into());
    };
    assert_eq!(
        delay.to_string(),
        "Menu 152 VOX Delay: 500 ms -> 750 ms",
        "the first change was confirmed"
    );
    breaks.into_transport().assert_complete();

    let mut other = MockTransport::new();
    for (command, reply) in [
        ("VG", "VG 4"),
        ("ID", "ID TM-D750"),
        ("FV", "FV 1.00"),
        ("TY", "TY K,2,1"),
    ] {
        other.expect(
            format!("{command}\r").as_bytes(),
            format!("{reply}\r").as_bytes(),
        );
    }
    let mut radio = Radio::new(other);
    let refused = radio.set_settings([Setting::VoxGain.to(5)?]).await;
    assert!(
        matches!(
            refused,
            Err(CommandError::Radio(Error::UnsupportedWriteTarget { .. }))
        ),
        "nothing was sent to it: {refused:?}"
    );
    radio.into_transport().assert_complete();

    let mut silent = MockTransport::new();
    silent.expect(b"VG\r", b"?\r");
    let mut radio = Radio::new(silent);
    let unread = radio.set_settings([Setting::VoxGain.to(5)?]).await;
    assert!(matches!(unread, Err(CommandError::Radio(_))), "{unread:?}");
    Ok(())
}
