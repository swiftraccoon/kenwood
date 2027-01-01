use std::error::Error as _;
use std::io;
use std::time::Duration;

use kenwood_transport::TransportError;

use super::*;
use crate::error::{Error, McpError, McpWriteOperation, TimeoutOperation};
use crate::memory::configuration::fixture::identity;
use crate::radio::programming::{McpJournal, SessionExit};
use crate::radio::readiness::ReadinessError;
use crate::settings::fixture::{factory, stored};
use crate::settings::{Setting, Settings};
use crate::tm_d750::wlan::difference;
use crate::types::{Address, DvGatewayMode, Page, Profile, ResetKind};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A session that ended with `exit`, after it had begun to write two pages and
/// read `verified` of them back.
fn session(
    exit: SessionExit,
    verified: usize,
) -> Result<SessionReport, Box<dyn std::error::Error>> {
    let pages = [0x5_0500, 0x5_0600]
        .map(|address| Page::new(Address::new(address)?, 256))
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SessionReport {
        identity: identity()?,
        gateway: Some(DvGatewayMode::Off),
        exit,
        journal: McpJournal {
            verified: pages.iter().take(verified).copied().collect(),
            possibly_written: pages,
        },
        compare_exchange: None,
        error: None,
        exit_error: None,
    })
}

/// The change that turns WLAN on in `profile`.
fn on(profile: Profile) -> Result<Change, crate::settings::InvalidValue> {
    Ok(Setting::Wlan.to("On")?.in_profile(profile))
}

/// The first `count` of six settings that hold another value.
fn uncertain(count: usize) -> Result<Vec<Difference>, Box<dyn std::error::Error>> {
    let before = factory()?;
    let changes = [
        Setting::BeepVolume.to("Level 3")?,
        Setting::BeepVolume.to("Level 1")?.in_profile(Profile::Pm1),
        Setting::VoxGain.to(7)?,
        Setting::VoxDelay.to("1000 ms")?,
        Setting::AprsStatusText1.to("Hello")?,
    ];
    let changes = changes.get(..count).ok_or("so many settings")?;
    let after = Settings::new(stored(before.configuration(), changes)?)?;
    let mut differences = Vec::new();
    for change in changes {
        let of_this = |found: &Difference| {
            found.setting() == change.setting() && found.profile() == change.profile()
        };
        let found = before.differences(&after).into_iter().find(of_this);
        differences.push(found.ok_or("the setting has changed")?);
    }
    Ok(differences)
}

/// The text of a call that failed while or after it wrote.
fn text(
    failure: Failure,
    written: Written,
    uncertain: Vec<Difference>,
    session: SessionReport,
) -> String {
    let error = TmD750Error::from(Details {
        uncertain,
        backup: Some(PathBuf::from("before.d750")),
        session: Some(session),
        ..Details::new(failure, written)
    });
    assert!(error.source().is_none(), "the text has the causes");
    error.to_string()
}

#[test]
fn a_text_says_what_was_changed_and_what_to_do() -> TestResult {
    let cut_off = SessionExit::RecoveryRequired;
    let partly = |uncertain, verified| -> Result<String, Box<dyn std::error::Error>> {
        let session = session(cut_off, verified)?;
        Ok(text(Failure::CutOff, Written::Partly, uncertain, session))
    };
    let way_back = "the backup is before.d750; \
                    turn the radio off and on, then read the settings or restore the backup";
    for (count, verified, middle) in [
        (0, 0, "some of the changes may be made"),
        (1, 0, "Menu 921 Beep Volume holds its old or its new value"),
        (
            2,
            1,
            "some of the changes were made; \
             Menu 921 Beep Volume, Menu 921 Beep Volume in PM1 hold their old or their new values",
        ),
        (
            3,
            0,
            "Menu 921 Beep Volume, Menu 921 Beep Volume in PM1, Menu 151 VOX Gain \
             hold their old or their new values",
        ),
        (
            5,
            0,
            "Menu 921 Beep Volume, Menu 921 Beep Volume in PM1, Menu 151 VOX Gain and 2 more \
             settings hold their old or their new values",
        ),
    ] {
        assert_eq!(
            partly(uncertain(count)?, verified)?,
            format!(
                "the radio stopped answering before it confirmed the last change; \
                 {middle}; {way_back}"
            )
        );
    }
    assert_eq!(
        partly(Vec::new(), 2)?,
        format!(
            "the radio stopped answering while its memory was written; \
             some of the changes were made; {way_back}"
        ),
        "it has confirmed what was written so far"
    );
    assert_eq!(
        text(
            Failure::CutOff,
            Written::Everything,
            Vec::new(),
            session(SessionExit::NotAcknowledged, 2)?
        ),
        "the radio stopped answering after the last change; the changes were made; \
         the backup is before.d750; turn the radio off and on"
    );
    let in_order = session(SessionExit::Acknowledged, 0)?;
    assert_eq!(
        text(
            Failure::NotKept { page: 0x5_0500 },
            Written::Partly,
            uncertain(1)?,
            in_order
        ),
        "the radio does not hold what was written to it; \
         Menu 921 Beep Volume holds its old or its new value; the backup is before.d750; \
         read the settings to see what the radio holds, or restore the backup"
    );
    Ok(())
}

/// The cable was pulled, the computer slept, or only the radio fell silent.
#[test]
fn a_text_says_what_cut_the_session_off() -> TestResult {
    let broken = || TransportError::Read(io::ErrorKind::BrokenPipe.into());
    let silence = Duration::from_millis(3210);
    for (error, reason) in [
        (
            Error::Transport(broken()),
            "the connection to the radio broke while its memory was read",
        ),
        (
            McpError::SessionExpired { silence }.into(),
            "the computer sent nothing for 3.2s, so the radio stopped answering while its memory \
             was read",
        ),
        (
            Error::Timeout {
                operation: TimeoutOperation::McpPage,
                timeout: Duration::from_secs(10),
            },
            "the radio stopped answering while its memory was read",
        ),
    ] {
        let nothing = McpJournal::default();
        let ended = SessionReport {
            error: Some(error),
            journal: nothing,
            ..session(SessionExit::RecoveryRequired, 0)?
        };
        assert_eq!(
            text(Failure::CutOff, Written::Nothing, Vec::new(), ended),
            format!(
                "{reason}; nothing was changed; the backup is before.d750; \
                 turn the radio off and on, and try again"
            )
        );
    }
    let interrupted = McpError::Interrupted {
        operation: McpWriteOperation::CompareExchange,
        possibly_written: 2,
        verified: 1,
        source: Box::new(broken().into()),
    };
    let ended = SessionReport {
        error: Some(interrupted.into()),
        ..session(SessionExit::RecoveryRequired, 1)?
    };
    assert_eq!(
        text(Failure::CutOff, Written::Partly, Vec::new(), ended),
        "the connection to the radio broke before it confirmed the last change; \
         some of the changes were made; the backup is before.d750; \
         turn the radio off and on, then read the settings or restore the backup"
    );
    let ended = SessionReport {
        exit_error: Some(broken().into()),
        ..session(SessionExit::NotAcknowledged, 2)?
    };
    assert_eq!(
        text(Failure::CutOff, Written::Everything, Vec::new(), ended),
        "the connection to the radio broke after the last change; the changes were made; \
         the backup is before.d750; turn the radio off and on"
    );
    Ok(())
}

/// Programming mode was ended at another port of the radio.
#[test]
fn a_text_says_what_to_do_when_only_the_connection_broke() -> TestResult {
    for (written, backup, advice) in [
        (
            Written::Nothing,
            None,
            "; nothing was changed; check the connection, and try again",
        ),
        (
            Written::Partly,
            Some("before.d750"),
            "; the backup is before.d750; \
             check the connection, then read the settings or restore the backup",
        ),
        (
            Written::Partly,
            None,
            "; check the connection, then read the settings",
        ),
    ] {
        let broken = TransportError::Read(io::ErrorKind::BrokenPipe.into());
        let error = TmD750Error::from(Details {
            backup: backup.map(PathBuf::from),
            session: Some(SessionReport {
                error: Some(broken.into()),
                ..session(SessionExit::Acknowledged, 0)?
            }),
            ..Details::new(Failure::CutOff, written)
        });
        assert!(!error.needs_power_cycle(), "{error}");
        assert!(error.to_string().ends_with(advice), "{error}");
    }
    Ok(())
}

/// The call has turned WLAN off for its session, which did not begin.
#[test]
fn a_text_says_where_wlan_was_left_off() -> TestResult {
    let missing = || Failure::PortMissing {
        port: "COM5".to_owned(),
    };
    let reason = missing().to_string();
    let advice = "; check the cable, and that the radio is on";
    for (written, profiles, middle) in [
        (Written::Nothing, vec![], "; nothing was changed"),
        (
            Written::Nothing,
            vec![Profile::PmOff],
            "; nothing was changed, but WLAN is off in PM Off now (Menu 710 turns it on)",
        ),
        (
            Written::Partly,
            vec![Profile::PmOff, Profile::Pm2],
            "; some of the changes may be made; \
             WLAN is off in PM Off, PM2 now (Menu 710 turns it on)",
        ),
    ] {
        let on_again: Result<Vec<Change>, _> = profiles.iter().copied().map(on).collect();
        let is_changed = written != Written::Nothing || !profiles.is_empty();
        let error = TmD750Error::new(missing(), written).with_wlan_off(profiles);
        assert_eq!(error.to_string(), format!("{reason}{middle}{advice}"));
        assert_eq!(error.undo(), on_again?);
        assert_eq!(error.written() != Written::Nothing, is_changed, "{error}");
        assert_eq!(error.uncertain(), []);
    }
    Ok(())
}

/// The radio did not confirm that WLAN is off, so the text does not say that.
#[test]
fn a_wlan_in_doubt_is_named_once() -> TestResult {
    let error = TmD750Error::from(Details {
        uncertain: vec![difference(Profile::PmOff, false)],
        session: Some(session(SessionExit::RecoveryRequired, 0)?),
        ..Details::new(Failure::CutOff, Written::Partly)
    });
    assert_eq!(
        error.with_wlan_off(vec![Profile::PmOff]).to_string(),
        "the radio stopped answering before it confirmed the last change; \
         Menu 710 WLAN in PM Off holds its old or its new value; \
         turn the radio off and on, then read the settings"
    );
    Ok(())
}

/// A session that only reads can change the memory as well, when one of its
/// requests is damaged.
#[test]
fn a_damaged_request_is_told_with_what_to_do() -> TestResult {
    let damaged = || {
        Failure::from(Error::from(McpError::DamagedRequest {
            address: 0x2000,
            len: 256,
        }))
    };
    let reason = "a request was damaged on its way inside the radio, which may have changed its \
                  memory in the wrong place (address 8192, len 256)";
    let read = TmD750Error::from(Details {
        session: Some(SessionReport {
            journal: McpJournal::default(),
            ..session(SessionExit::Acknowledged, 0)?
        }),
        ..Details::new(damaged(), Written::Partly)
    });
    assert_eq!(
        read.to_string(),
        format!("{reason}; restore a backup to put it right")
    );
    assert_eq!(
        text(
            damaged(),
            Written::Partly,
            Vec::new(),
            session(SessionExit::Acknowledged, 1)?
        ),
        format!(
            "{reason}; some of the changes were made; the backup is before.d750; \
             restore a backup to put it right"
        )
    );
    Ok(())
}

#[test]
fn a_radio_that_is_not_back_is_described_in_plain_words() -> TestResult {
    let mut other = identity()?;
    other.radio_type = "E,2,1".parse()?;
    let refused = || TransportError::Open {
        path: "COM5".to_owned(),
        source: io::ErrorKind::PermissionDenied.into(),
    };
    for (error, reason, advice) in [
        (
            ReadinessError::EndpointAbsent {
                budget: Duration::from_secs(60),
            },
            "the port of the radio has not come back after its restart",
            "; check the cable, or turn the radio off and on",
        ),
        (
            ReadinessError::Ambiguous {
                paths: vec!["COM5".to_owned(), "COM6".to_owned()],
            },
            "the port of the radio has another name after its restart, \
             and it can be any of COM5, COM6",
            "; name the port of the radio with TmD750::at",
        ),
        (
            ReadinessError::Enumeration(refused()),
            "the ports of the computer were not listed: failed to open serial port at COM5: \
             permission denied",
            "",
        ),
        (
            ReadinessError::IdentityMismatch {
                expected: identity()?,
                actual: other,
            },
            "another radio answers after the restart: TM-D750 / 1.02 / E,2,1, \
             not TM-D750 / 1.02 / K,2,1",
            "",
        ),
        (
            ReadinessError::GatewayMismatch {
                required: DvGatewayMode::Off,
                actual: DvGatewayMode::Direct,
            },
            "the radio reports DV Gateway Mode Direct after its restart, not Off",
            "",
        ),
        (
            ReadinessError::BudgetExhausted,
            "the radio has not answered after its restart",
            "; turn the radio off and on",
        ),
    ] {
        let error = TmD750Error::from(Failure::NoAnswer(error));
        assert_eq!(
            error.to_string(),
            format!("{reason}; nothing was changed{advice}")
        );
    }
    Ok(())
}

#[test]
fn a_port_that_does_not_open_is_named() {
    let busy = Failure::PortInUse {
        port: "COM5".to_owned(),
    };
    let other = Failure::Port {
        port: "COM5".to_owned(),
        source: io::Error::other("a cable is loose"),
    };
    let unsteady = Failure::PortUnsteady(ReadinessError::Unsettled {
        quiet: Duration::from_secs(10),
        budget: Duration::from_secs(60),
    });
    for (failure, text) in [
        (
            busy,
            "COM5 is in use by another program, or by a connection that is still open here; \
             nothing was changed; close it and try again",
        ),
        (
            other,
            "COM5 was not opened: a cable is loose; nothing was changed",
        ),
        (
            unsteady,
            "the USB port of the radio does not stay: the port did not stay for 10s within 60s; \
             nothing was changed; check the cable, and that the radio is on",
        ),
    ] {
        assert_eq!(TmD750Error::from(failure).to_string(), text);
    }
}

/// What to do depends on whether the program can connect over Bluetooth at all.
#[test]
fn a_radio_that_is_not_reached_over_bluetooth_is_named() {
    let address = "00-11-22-33-44-55";
    for (source, text) in [
        (
            TransportError::RfcommConnect(io::Error::other("the host is down")),
            "the radio at 00-11-22-33-44-55 was not reached over Bluetooth: RFCOMM connection \
             failed: the host is down; nothing was changed; check that the radio is on and near, \
             that Bluetooth is on in its Menu 930, and that it is still paired",
        ),
        (
            TransportError::BluetoothUnsupported,
            "the radio at 00-11-22-33-44-55 was not reached over Bluetooth: this program has no \
             Bluetooth connections; nothing was changed; the feature bluetooth of kenwood-tmd750 \
             adds them on macOS and Linux, and on Windows the radio has a COM port for TmD750::at",
        ),
    ] {
        let failure = Failure::Bluetooth {
            radio: address.to_owned(),
            source,
        };
        assert_eq!(TmD750Error::from(failure).to_string(), text);
    }
}

#[test]
fn a_reset_that_would_unpair_the_computer_says_where_to_do_it() {
    for (kind, name) in [
        (ResetKind::Partial, "partial reset"),
        (ResetKind::Full, "full reset"),
    ] {
        assert_eq!(
            TmD750Error::from(Failure::Unpairs { kind }).to_string(),
            format!(
                "a {name} also erases the paired devices of the radio, so this computer could not \
                 reach it over Bluetooth any more; nothing was changed; do it at a USB port of the \
                 radio"
            )
        );
    }
}

/// A reset has no changes. The text says whether it took place.
#[test]
fn a_text_says_whether_the_radio_was_reset() {
    for (written, text) in [
        (Written::Nothing, "nothing was changed"),
        (Written::Partly, "the radio may have been reset"),
        (Written::Everything, "the radio was reset"),
    ] {
        let silent = Failure::NoAnswer(ReadinessError::BudgetExhausted);
        let error = TmD750Error::new(silent, written).of_reset(PathBuf::from("before.d750"));
        assert_eq!(
            error.to_string(),
            format!(
                "the radio has not answered after its restart; {text}; the backup is before.d750; \
                 turn the radio off and on"
            )
        );
    }
}

/// The error of an exchange is kept for the report when the failure says it in
/// other words.
#[test]
fn an_error_of_a_session_becomes_a_failure() -> TestResult {
    let interrupted = |source: McpError| {
        Error::from(McpError::Interrupted {
            operation: McpWriteOperation::CompareExchange,
            possibly_written: 1,
            verified: 0,
            source: Box::new(source.into()),
        })
    };
    let (address, offset) = (0x5_0500, 0);
    let ended = SessionExit::Acknowledged;
    let (failure, kept) = Failure::of_session(
        interrupted(McpError::CompareMismatch { address, offset }),
        ended,
    );
    assert!(
        matches!(failure, Failure::MemoryChanged { page } if page == address),
        "{failure:?}"
    );
    assert!(kept.is_some(), "the report has it");
    let (failure, kept) = Failure::of_session(
        interrupted(McpError::VerifyMismatch { address, offset }),
        ended,
    );
    assert!(
        matches!(failure, Failure::NotKept { page } if page == address),
        "{failure:?}"
    );
    assert!(kept.is_some(), "the report has it");

    let radio = identity()?;
    let refused = || Error::UnsupportedWriteTarget {
        actual: radio.clone(),
    };
    let (failure, kept) = Failure::of_session(refused(), SessionExit::NotEntered);
    assert!(
        matches!(
            failure,
            Failure::Radio(Error::UnsupportedWriteTarget { .. })
        ),
        "{failure:?}"
    );
    assert!(kept.is_none(), "the failure has it");
    for exit in [SessionExit::NotAcknowledged, SessionExit::RecoveryRequired] {
        let (failure, kept) = Failure::of_session(refused(), exit);
        assert!(matches!(failure, Failure::CutOff), "{failure:?}");
        assert!(kept.is_some(), "the report has it");
    }

    // The radio answers until the end of such a session. So the reason is the
    // error, without the numbers of the pages.
    let not_writable = McpError::PageNotWritable { address, len: 256 };
    let reason = not_writable.to_string();
    let (failure, kept) = Failure::of_session(interrupted(not_writable), ended);
    assert!(kept.is_none(), "the failure has it");
    assert_eq!(failure.to_string(), reason);
    assert_eq!(
        text(failure, Written::Partly, Vec::new(), session(ended, 1)?),
        format!(
            "{reason}; some of the changes were made; the backup is before.d750; \
             read the settings to see what the radio holds, or restore the backup"
        )
    );
    Ok(())
}

#[test]
fn a_radio_in_programming_mode_needs_a_power_cycle() -> TestResult {
    assert!(TmD750Error::from(Failure::InProgrammingMode).needs_power_cycle());
    assert!(!TmD750Error::from(Failure::Stopped).needs_power_cycle());
    for (exit, needed) in [
        (SessionExit::NotEntered, false),
        (SessionExit::Acknowledged, false),
        (SessionExit::NotAcknowledged, true),
        (SessionExit::RecoveryRequired, true),
    ] {
        let error = TmD750Error::from(Details {
            session: Some(session(exit, 0)?),
            ..Details::new(Failure::Stopped, Written::Nothing)
        });
        assert_eq!(error.needs_power_cycle(), needed, "{exit:?}");
    }
    Ok(())
}
