use std::collections::BTreeSet;

use kenwood_transport::MockTransport;

use super::*;
use crate::settings::fixture::factory;
use crate::status::fixture::Bench;
use crate::transport::fixture::Rfcomm;
use crate::types::Profile;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Commands with what the radio answers.
type Script<'a> = &'a [(&'a str, &'a str)];

/// A radio that answers `script`, preceded by the identity that the first
/// setter asks for when `writes` is set.
fn radio(writes: bool, script: Script<'_>) -> Radio<MockTransport> {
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
const FACTORY: [Reading; 16] = [
    (
        "BC",
        "BC 0,0",
        &[
            (Setting::ControlBand, "A Band"),
            (Setting::PttBand, "A Band"),
        ],
    ),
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
        // `Radio::set_beacon_method` looks at the method from before as well.
        let looks_again = (setting, value) == (Setting::AprsBeaconMethod, "Manual");
        let script = [
            &[(read, before), ("--", "")][..],
            if looks_again { &[(read, before)] } else { &[] },
            &[(after, after), (read, after)],
        ];
        let mut radio = radio(true, &script.concat());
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

/// The radio can name another PTT band than it has. So that one goes out also
/// when the radio names it already, and the control band does not.
#[tokio::test]
async fn the_ptt_band_goes_out_whatever_the_radio_names() -> TestResult {
    let read = ("BC", "BC 0,0");
    let both = ("DL", "DL 0");
    let cases: [(Setting, &str, Script<'_>, Script<'_>, usize); 4] = [
        (
            Setting::ControlBand,
            "B Band",
            &[read, both],
            &[both, read, ("BC 1,0", "BC 1,0"), ("BC", "BC 1,0")],
            1,
        ),
        (
            Setting::PttBand,
            "B Band",
            &[read, both],
            &[both, read, ("BC 0,1", "BC 0,1"), ("BC", "BC 0,1")],
            1,
        ),
        (Setting::ControlBand, "A Band", &[read], &[], 0),
        (
            Setting::PttBand,
            "A Band",
            &[read],
            &[both, read, ("BC 1,1", "BC 1,1"), ("BC 0,0", "BC 0,0"), read],
            0,
        ),
    ];
    for (setting, value, asked, sent, changed) in cases {
        let script = [asked, &[("--", "")], sent].concat();
        let mut radio = radio(!sent.is_empty(), &script);
        let report = radio.set_settings([setting.to(value)?]).await?;
        radio.into_transport().assert_complete();
        assert_eq!(
            (report.changed().len(), report.undo().len()),
            (changed, changed),
            "{setting} {value}: {report}"
        );
    }
    Ok(())
}

/// The TNC of the band that is shown is off, and the radio does not transmit.
const NO_PACKET: [(&str, &str); 3] = [("TN", "TN 0,0"), ("VD", "VD 4"), ("VD 4", "VD 4")];

/// With one band shown, the radio would stop answering when it transmits on the
/// other one. So both roles move together, and nothing is sent for one of them.
#[tokio::test]
async fn the_only_band_that_is_shown_keeps_both_roles() -> TestResult {
    let read = ("BC", "BC 0,0");
    let one = ("DL", "DL 1");
    let to_band_b = |setting: Setting| setting.to("B Band");
    for setting in BAND_ROLES {
        let mut radio = radio(false, &[read, one]);
        let refused = radio.set_settings([to_band_b(setting)?]).await;
        radio.into_transport().assert_complete();
        assert!(
            matches!(
                refused,
                Err(CommandError::Plan(PlanError::Rule {
                    setting: named,
                    profile: None,
                    condition: HIDDEN_PTT_BAND,
                })) if named == setting
            ),
            "{setting}: {refused:?}"
        );
    }
    let moved = [("BC 1,1", "BC 1,1"), ("BC", "BC 1,1")];
    let script = [&[read, ("--", ""), one, read][..], &NO_PACKET, &moved].concat();
    let mut radio = radio(true, &script);
    let changes: Result<Vec<_>, _> = BAND_ROLES.into_iter().map(to_band_b).collect();
    let report = radio.set_settings(changes?).await?;
    radio.into_transport().assert_complete();
    assert_eq!(report.changed().len(), 2, "{report}");
    Ok(())
}

/// Somebody has switched to one band since. The PTT band then follows the
/// control band back, and does not go where the display hides it.
#[tokio::test]
async fn an_old_ptt_band_is_not_put_back_when_it_is_hidden() -> TestResult {
    let before = ("BC", "BC 0,1");
    let after = ("BC", "BC 1,1");
    let one = ("DL", "DL 1");
    let there = [
        before,
        ("--", ""),
        ("DL", "DL 0"),
        before,
        ("BC 1,1", "BC 1,1"),
        after,
    ];
    let back = [one, after, after, one, after];
    let moved = [("BC 0,0", "BC 0,0"), ("BC", "BC 0,0")];
    let script = [&there[..], &back, &NO_PACKET, &moved].concat();
    let mut radio = radio(true, &script);
    let to_band_b = Setting::ControlBand.to("B Band")?;
    let report = radio.set_settings([to_band_b]).await?;
    assert_eq!(report.undo().len(), 1, "{report}");
    let back = radio.set_settings(report.undo()).await?;
    radio.into_transport().assert_complete();
    assert_eq!(
        back.to_string(),
        "Control Band: B Band -> A Band\nPTT Band: B Band -> A Band"
    );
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
            "the radio has no command for Menu 921 Beep Volume; \
             use TmD750::change_settings or TmD750::read_settings, which use programming mode",
        ),
        (
            vec![Setting::VoxGain.to(1)?.in_profile(Profile::Pm1)],
            "a command changes Menu 151 VOX Gain only in the profile in use; \
             use TmD750::change_settings for another one",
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

/// The same connection as one over Bluetooth.
fn over_bluetooth(radio: Radio<MockTransport>) -> Radio<Rfcomm> {
    Radio::new(Rfcomm(radio.into_transport()))
}

#[tokio::test]
async fn bluetooth_stays_on_while_it_carries_the_connection() -> TestResult {
    let off = || Setting::Bluetooth.to("Off");
    let mut refusing = over_bluetooth(radio(false, &[]));
    let refused = refusing
        .set_settings([Setting::VoxGain.to(5)?, off()?.allow_transmit()])
        .await;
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
    assert_eq!(
        refused.map_err(|error| error.to_string()).err().as_deref(),
        Some(
            "Menu 930 Bluetooth: with Off the computer can lose the radio until this is \
             changed back at the radio; Change::allow_disconnect accepts that"
        )
    );
    refusing.into_transport().0.assert_complete();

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
    let mut allowed = over_bluetooth(radio(true, &script));
    let report = allowed
        .set_settings([off()?.allow_disconnect(), Setting::VoxGain.to(5)?])
        .await?;
    assert_eq!(report.changed().len(), 2, "{report}");
    allowed.into_transport().0.assert_complete();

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
            ("ID", "ID TM-D750"),
            ("VD 2", "N"),
            ("ID", "ID TM-D750"),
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
    let lines = |undo: Vec<Change>| -> Vec<String> {
        let lines = undo.iter().map(ToString::to_string);
        lines.collect()
    };
    let back = ["Menu 151 VOX Gain: 4", "Menu 152 VOX Delay: 500 ms"];
    assert_eq!(lines(undo), back);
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
    assert_eq!(lines(undo), back);
    let [delay] = uncertain.as_slice() else {
        return Err(format!("one setting is in doubt: {uncertain:?}").into());
    };
    assert_eq!(
        delay.to_string(),
        "Menu 152 VOX Delay: 500 ms -> 750 ms",
        "the first change was confirmed"
    );
    breaks.into_transport().assert_complete();
    Ok(())
}

/// A new PTT band can take three changes: the radio goes on naming the other
/// one after the first, and gives both roles away before it gets them. It has
/// begun when one of the later ones is refused, and nothing is changed when the
/// first one is.
#[tokio::test(start_paused = true)]
async fn a_refusal_between_two_changes_leaves_something_to_undo() -> TestResult {
    for (answers, has_begun) in [(["BC 0,0", "N"], true), (["N", "N"], false)] {
        let bench = Bench::new();
        let control = if has_begun { "BC 1,0" } else { "BC 0,0" };
        bench.show("BC", ["BC 0,0", "BC 0,0", control]);
        bench.show("BC 0,1", answers);
        bench.show("BC 1,0", ["BC 1,0"]);
        let to_band_b = Setting::PttBand.to("B Band")?;
        match bench.connect().set_settings([to_band_b]).await {
            Err(CommandError::Interrupted {
                undo, uncertain, ..
            }) if has_begun => {
                let uncertain = uncertain.iter().map(ToString::to_string);
                let shown: Vec<String> = uncertain
                    .chain(undo.iter().map(ToString::to_string))
                    .collect();
                assert_eq!(shown, ["PTT Band: A Band -> B Band", "PTT Band: A Band"]);
            }
            Err(CommandError::Radio(Error::Protocol(ProtocolError::NotAvailable { .. })))
                if !has_begun => {}
            other => return Err(format!("has begun: {has_begun}: {other:?}").into()),
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_failure_before_the_first_change_leaves_nothing_to_undo() -> TestResult {
    // A radio that transmits refuses every change.
    let mut busy = radio(
        true,
        &[
            ("VG", "VG 4"),
            ("VD", "VD 1"),
            ("--", ""),
            ("VG 5", "N"),
            ("ID", "ID TM-D750"),
            ("VG 5", "N"),
            ("ID", "ID TM-D750"),
        ],
    );
    let changes = [Setting::VoxGain.to(5)?, Setting::VoxDelay.to("750 ms")?];
    let refused = busy.set_settings(changes).await;
    assert!(
        matches!(
            refused,
            Err(CommandError::Radio(Error::Protocol(
                ProtocolError::NotAvailable { .. }
            )))
        ),
        "nothing was changed: {refused:?}"
    );
    busy.into_transport().assert_complete();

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
