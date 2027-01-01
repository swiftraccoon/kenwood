//! Terminal Mode for as long as a program runs.

use std::future::pending;
use std::panic::resume_unwind;

use kenwood_transport::TransportError;
use tokio::task::JoinHandle;

use super::*;

type BoxedError = Box<dyn std::error::Error + Send + Sync>;

/// How a program ends.
#[derive(Debug, Clone, Copy)]
enum End {
    Returns,
    Fails,
    /// It waits for something of its own when someone asks for a stop.
    IsStopped,
    /// It calls the radio when someone asks for a stop.
    IsStoppedInACall,
    /// The same, and it puts the error of the call into one of its own.
    IsStoppedWithItsOwnError,
    Panics,
    /// It is stopped, and something that it holds panics.
    PanicsWhenItIsStopped,
}

/// An error of a program, which names the one of the radio as its source.
#[derive(Debug)]
struct OwnError(TmD750Error);

impl fmt::Display for OwnError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the program failed")
    }
}

impl std::error::Error for OwnError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// Panics when it is dropped.
struct Bomb;

impl Drop for Bomb {
    fn drop(&mut self) {
        resume_unwind(Box::new("a bug"));
    }
}

/// Come to this end.
async fn come_to(end: End, radio: &mut TmD750<Computer>) -> Result<(), BoxedError> {
    match end {
        End::Returns => Ok(()),
        End::Fails => Err("the link has ended".into()),
        End::IsStopped => {
            radio.stop_handle().stop();
            pending().await
        }
        End::IsStoppedInACall | End::IsStoppedWithItsOwnError => {
            radio.stop_handle().stop();
            let error = radio.read_status().await.err();
            let error = error.ok_or("it was not stopped")?;
            Err(match end {
                End::IsStoppedInACall => error.into(),
                _ => OwnError(error).into(),
            })
        }
        End::Panics => resume_unwind(Box::new("a bug")),
        End::PanicsWhenItIsStopped => {
            let _bomb = Bomb;
            radio.stop_handle().stop();
            pending().await
        }
    }
}

/// Read from the modem in a task that goes on until that fails.
fn keep_reading(mut modem: impl Transport + 'static) -> JoinHandle<TransportError> {
    tokio::spawn(async move {
        let mut buffer = [0; 64];
        loop {
            if let Err(error) = modem.read(&mut buffer).await {
                return error;
            }
        }
    })
}

#[tokio::test(start_paused = true)]
async fn a_program_has_the_modem_and_a_radio_that_takes_commands() -> TestResult {
    let folder = Folder::new()?;
    for (number, commands) in [(0, MAIN_UNIT), (1, PANEL)] {
        let file = |name: &str| folder.file(&format!("{number}{name}.d750"));
        let mut radio = TmD750::at_with(both()?, commands)?;
        let original = memory(&radio);
        let mut seen = None;
        let run = radio.run_terminal(file("before"), async |mut terminal| {
            let version = version(&mut terminal.modem).await?;
            let status = terminal.radio.read_status().await?;
            seen = Some((version, status.gateway(), terminal.lacks_callsign));
            assert_eq!(
                terminal.report.backup_file(),
                Some(file("before").as_path())
            );
            Ok(())
        });
        run.await?;
        let version = "TM-D750 RTM1.00".to_owned();
        assert_eq!(seen, Some((version, DvGatewayMode::Terminal, true)));
        assert!(memory(&radio) == original, "{commands}: every byte is back");
        // The program has dropped the modem, not closed it.
        let (opens, closes) = opens_and_closes(&radio);
        assert_eq!(opens, closes, "{commands}: all closed");
        assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Off);
        // Each of the two sessions has saved what it found.
        let saved = ["before", "before-end"].map(|name| std::fs::read(file(name)));
        let [before, at_end] = saved;
        let mode = |file: io::Result<Vec<u8>>| {
            let settings = Settings::from_d750(&file?)?;
            Ok::<_, Box<dyn std::error::Error>>(settings.dv_gateway_mode())
        };
        assert_eq!(mode(before)?, DvGatewayMode::Off);
        assert_eq!(mode(at_end)?, DvGatewayMode::Terminal);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_settings_are_back_whatever_ends_the_program() -> TestResult {
    let folder = Folder::new()?;
    for (number, end, expected) in [
        (0, End::Returns, "fine"),
        (
            1,
            End::Fails,
            "the link has ended; the old settings of the radio are back",
        ),
        (2, End::IsStopped, "fine"),
        (3, End::IsStoppedInACall, "fine"),
        (4, End::IsStoppedWithItsOwnError, "fine"),
        (5, End::Panics, "a bug"),
        (6, End::PanicsWhenItIsStopped, "a bug"),
    ] {
        let backup = folder.file(&format!("{number}.d750"));
        let mut radio = found(both()?)?;
        let original = memory(&radio);
        let computer = radio.host().clone();
        let run = tokio::spawn(async move {
            let run = radio.run_terminal(backup, async |terminal| {
                // This task has the modem for longer than the program.
                drop(keep_reading(terminal.modem));
                come_to(end, terminal.radio).await
            });
            run.await
        });
        let ended = match run.await {
            Ok(Ok(())) => "fine".to_owned(),
            Ok(Err(error)) => error.to_string(),
            Err(error) => {
                let panic = error.try_into_panic()?;
                let text = panic.downcast_ref::<&str>().ok_or("no text")?;
                (*text).to_owned()
            }
        };
        assert_eq!(ended, expected, "{end:?}");
        let machine = computer.machine();
        assert!(machine.memory == original, "{end:?}: every byte is back");
        assert_eq!(machine.opens, machine.closes, "{end:?}: all closed");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_program_can_take_the_stop_itself() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    radio.stop_when(tokio::time::sleep(Duration::from_secs(3600)));
    let run = radio.run_terminal(folder.file("before.d750"), async |mut terminal| {
        terminal.radio.stop_handle().stopped().await;
        // Nothing else ends it.
        let version = version(&mut terminal.modem).await?;
        let status = terminal.radio.read_status().await?;
        Err(format!("{version} in {}", status.gateway()).into())
    });
    let error = error_of(run.await)?;
    assert!(matches!(error, RunError::Program(_)), "{error}");
    assert_eq!(
        error.to_string(),
        "TM-D750 RTM1.00 in Terminal; the old settings of the radio are back"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_modem_ends_with_the_program() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    let mut kept = None;
    let mut idle = None;
    let run = radio.run_terminal(folder.file("before.d750"), async |terminal| {
        idle = Some(terminal.modem);
        Ok(())
    });
    run.await?;
    let run = radio.run_terminal(folder.file("again.d750"), async |terminal| {
        kept = Some(keep_reading(terminal.modem));
        // It waits for the modem now.
        tokio::task::yield_now().await;
        Ok(())
    });
    run.await?;
    let error = kept.ok_or("no task")?.await?;
    assert!(
        matches!(&error, TransportError::Disconnected(source)
            if source.kind() == io::ErrorKind::NotConnected),
        "{error:?}"
    );
    let mut idle = idle.ok_or("no modem")?;
    for result in [
        idle.write(&[0xE0]).await,
        idle.read(&mut [0]).await.map(drop),
    ] {
        assert!(
            matches!(result, Err(TransportError::Disconnected(_))),
            "{result:?}"
        );
    }
    idle.close().await?;
    Ok(())
}

/// A program that has closed the modem can open it again.
#[tokio::test(start_paused = true)]
async fn a_modem_that_the_program_closes_is_free() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    let original = memory(&radio);
    let file = |name: &str| folder.file(name);
    let run = radio.run_terminal(file("before.d750"), async |mut terminal| {
        let in_use = terminal.radio.start_terminal(file("unused.d750")).await;
        assert!(in_use.is_err(), "the port is in use");
        terminal.modem.close().await?;
        let (mut modem, report) = terminal.radio.start_terminal(file("unused.d750")).await?;
        assert_eq!(report.changed(), []);
        assert_eq!(version(&mut modem).await?, "TM-D750 RTM1.00");
        Ok(())
    });
    run.await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_was_turned_off_and_on_gets_its_settings_back() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    let original = memory(&radio);
    let run = radio.run_terminal(folder.file("before.d750"), async |terminal| {
        terminal.radio.host().machine().restart();
        Err("the modem is gone".into())
    });
    let error = error_of(run.await)?;
    assert!(matches!(error, RunError::Program(_)), "{error}");
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_old_values_are_told_when_they_are_not_put_back() -> TestResult {
    let folder = Folder::new()?;
    let not_put_back = format!(
        "the old settings of the radio were not put back: {MAIN_UNIT} is not there; nothing was \
         changed; check the cable, and that the radio is on; set these at the radio: Menu 650 DV \
         Gateway Mode in PM Off: Off"
    );
    for (number, end, before) in [
        (0, End::Returns, ""),
        (1, End::Fails, "the link has ended; "),
        (2, End::Panics, "the program panicked: a bug; "),
    ] {
        let file = |name: &str| folder.file(&format!("{number}{name}.d750"));
        let mut radio = found(both()?)?;
        let original = memory(&radio);
        let run = radio.run_terminal(file("before"), async |terminal| {
            set_fault(terminal.radio, Fault::PortStaysAway);
            come_to(end, terminal.radio).await
        });
        let error = error_of(run.await)?;
        assert_eq!(error.to_string(), format!("{before}{not_put_back}"));
        let RunError::NotPutBack { error, undo, .. } = error else {
            return Err(error.into());
        };
        assert_eq!(error.written(), Written::Nothing);

        // The port is back, and the program tries again.
        radio.host().machine().fault = None;
        let _report = radio.change_settings(file("again"), undo).await?;
        assert!(memory(&radio) == original, "every byte is back");
    }
    Ok(())
}

/// A program was stopped while the radio transmitted on band B, or someone
/// holds PTT there. A call on band A goes to the modem, which needs no `RX`.
#[tokio::test(start_paused = true)]
async fn a_transmission_at_the_end_is_ended() -> TestResult {
    let folder = Folder::new()?;
    let ends = |radio: &TmD750<Computer>| {
        let heard = heard(radio);
        heard.iter().filter(|line| *line == "RX").count()
    };
    for (number, fault, bands, ended) in [
        (0, Fault::Transmits, "BC 0,1", 1),
        (1, Fault::TransmitsWithPtt, "BC 0,1", 1),
        (2, Fault::TransmitsWithPtt, "BC 0,0", 0),
    ] {
        let mut radio = found(both()?)?;
        let original = memory(&radio);
        let backup = folder.file(&format!("{number}.d750"));
        let run = radio.run_terminal(&backup, async |terminal| {
            set_fault(terminal.radio, fault);
            let host = terminal.radio.host();
            let _before = host.machine().readings.insert("BC", bands);
            Ok(())
        });
        let result = run.await;
        assert_eq!(ends(&radio), ended, "{fault:?}, {bands}: {result:?}");
        if number != 1 {
            result?;
            assert!(memory(&radio) == original, "{bands}: every byte is back");
            continue;
        }
        let error = error_of(result)?;
        assert_eq!(
            error.to_string(),
            "the old settings of the radio were not put back: the radio goes on transmitting, so \
             programming mode was not begun; nothing was changed; end the transmission and try \
             again; set these at the radio: Menu 650 DV Gateway Mode in PM Off: Off"
        );
    }
    Ok(())
}

/// The radio does not answer until it is turned off and on, so there is no
/// second session.
#[tokio::test(start_paused = true)]
async fn a_radio_that_is_stuck_is_left_alone() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    set_fault(&radio, Fault::ExitUnanswered);
    let run = radio.run_terminal(folder.file("before.d750"), async |_terminal| {
        Err("it is no modem".into())
    });
    let error = error_of(run.await)?;
    assert_eq!(
        error.to_string(),
        "the old settings of the radio were not put back: the radio stopped answering after the \
         last change; turn the radio off and on; set these at the radio: Menu 650 DV Gateway Mode \
         in PM Off: Off"
    );
    assert_eq!(sessions(&radio), 1);
    Ok(())
}

/// The connection breaks while the old settings are written.
#[tokio::test(start_paused = true)]
async fn a_break_at_the_end_leaves_a_doubt() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    let run = radio.run_terminal(folder.file("before.d750"), async |terminal| {
        let writes = terminal.radio.host().machine().writes();
        set_fault(terminal.radio, Fault::BreakAfterWrites(writes));
        Err("the link has ended".into())
    });
    let error = error_of(run.await)?;
    // It does not name the second backup, which is of a modem.
    assert_eq!(
        error.to_string(),
        "the link has ended; the old settings of the radio were not put back: the connection to \
         the radio broke before it confirmed the last change; Menu 650 DV Gateway Mode holds its \
         old or its new value; set these at the radio: Menu 650 DV Gateway Mode in PM Off: Off"
    );
    Ok(())
}

/// A program that must not run.
async fn no_program(_terminal: Terminal<'_, Computer>) -> Result<(), BoxedError> {
    Err("the program has run".into())
}

/// The radio leaves programming mode at the port that was to be the modem, so a
/// second session puts back what the first one has written.
#[tokio::test(start_paused = true)]
async fn a_break_at_the_beginning_is_put_right() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    // It names the main unit, so that two settings are written.
    let other_port = [Setting::DvGatewayInterface.to("USB (Main Unit)")?];
    let _report = radio
        .change_settings(folder.file("first.d750"), other_port)
        .await?;
    let original = memory(&radio);
    let writes = radio.host().machine().writes();
    set_fault(&radio, Fault::BreakAfterWrites(writes + 1));
    let run = radio.run_terminal(folder.file("before.d750"), no_program);
    let error = error_of(run.await)?;
    assert_eq!(
        error.to_string(),
        "the connection to the radio broke before it confirmed the last change; \
         the old settings of the radio are back"
    );
    assert!(memory(&radio) == original, "every byte is back");
    assert_eq!(sessions(&radio), 3);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_becomes_no_modem_is_set_as_before() -> TestResult {
    let folder = Folder::new()?;
    // Nothing was changed, so there is nothing to put back.
    let mut alone = fresh()?;
    let run = alone.run_terminal(folder.file("alone.d750"), no_program);
    let error = error_of(run.await)?;
    assert_eq!(
        error.to_string(),
        "no other USB port of the radio was found: this needs two ports, one for commands and one \
         for the modem or the data; nothing was changed; connect another USB port of the radio, \
         and try again"
    );
    assert!(!was_programmed(&alone), "it is refused before that");

    for (number, is_stopped, reason) in [
        (
            0,
            false,
            format!("the radio has not answered as a modem at {PANEL}"),
        ),
        (1, true, "stopped".to_owned()),
    ] {
        let mut radio = found(both()?)?;
        let original = memory(&radio);
        set_fault(&radio, Fault::SilentModem);
        // A stop ends the wait for the modem, but not what follows it.
        let stop = radio.stop_handle();
        radio.on_progress(move |step| {
            if is_stopped && step == SessionStep::Settling {
                stop.stop();
            }
        });
        let run = radio.run_terminal(folder.file(&format!("{number}.d750")), no_program);
        let error = error_of(run.await)?;
        assert!(matches!(error, RunError::NotStarted(_)), "{error}");
        assert_eq!(
            error.to_string(),
            format!("{reason}; the old settings of the radio are back")
        );
        assert!(memory(&radio) == original, "{reason}: every byte is back");
    }
    Ok(())
}

/// The settings are back, but something fails after that.
#[tokio::test(start_paused = true)]
async fn what_fails_at_the_end_is_told() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    let original = memory(&radio);
    let computer = radio.host().clone();
    let run = radio.run_terminal(folder.file("before.d750"), async |terminal| {
        terminal.radio.on_progress(move |step| {
            if step == SessionStep::Restarting {
                computer.machine().fault = Some(Fault::PortStaysAway);
            }
        });
        Ok(())
    });
    let error = error_of(run.await)?;
    assert!(matches!(error, RunError::AtTheEnd(_)), "{error}");
    assert_eq!(
        error.to_string(),
        "the old settings of the radio are back; the port of the radio has not come back after its \
         restart; check the cable, or turn the radio off and on"
    );
    assert!(memory(&radio) == original, "every byte is back");

    // The mode was on, so only the modem was closed.
    let mut radio = found(both()?)?;
    radio.host().machine().set_gateway(2);
    let run = radio.run_terminal(folder.file("again.d750"), async |terminal| {
        set_fault(terminal.radio, Fault::HostFails);
        Ok(())
    });
    let error = error_of(run.await)?;
    assert_eq!(
        error.to_string(),
        "the old settings of the radio are back; the connection is closed, but the host did not \
         finish its work on it: the record was not written"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_stop_at_the_end_is_for_the_next_call() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    let original = memory(&radio);
    let stop = radio.stop_handle();
    let run = radio.run_terminal(folder.file("before.d750"), async |terminal| {
        terminal.radio.on_progress(move |_step| stop.stop());
        Ok(())
    });
    run.await?;
    assert!(memory(&radio) == original, "every byte is back");
    let error = failed(radio.read_status().await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "{error}");
    let _status = radio.read_status().await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_mode_that_was_on_stays_on() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = found(both()?)?;
    radio.host().machine().set_gateway(2);
    let original = memory(&radio);
    let run = radio.run_terminal(folder.file("before.d750"), async |mut terminal| {
        assert_eq!(terminal.report.changed(), []);
        assert!(terminal.lacks_callsign, "it is seen without a backup, too");
        assert_eq!(version(&mut terminal.modem).await?, "TM-D750 RTM1.00");
        Ok(())
    });
    run.await?;
    assert!(memory(&radio) == original, "nothing was written");
    assert_eq!(sessions(&radio), 1, "one to see that it is on");
    assert_eq!(folder.files()?, 0, "nothing to save");
    let (opens, closes) = opens_and_closes(&radio);
    assert_eq!(opens, closes, "all closed");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn both_names_have_to_be_free() -> TestResult {
    let folder = Folder::new()?;
    for (taken, named) in [
        ("a.d750", "a.d750"),
        ("b-end.d750", "b.d750"),
        ("c-end", "c"),
    ] {
        std::fs::write(folder.file(taken), "")?;
        let mut radio = found(both()?)?;
        let run = radio.run_terminal(folder.file(named), async |_terminal| Ok(()));
        let error = error_of(run.await)?;
        let RunError::NotStarted(error) = &error else {
            return Err(error.into());
        };
        assert!(
            matches!(error.failure(), Failure::Backup(error)
                if error.path() == folder.file(taken)),
            "{error}"
        );
        assert!(
            !was_programmed(&radio),
            "{named}: it is refused before that"
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_callsign_in_menu_651_is_seen() -> TestResult {
    let folder = Folder::new()?;
    let callsign = [Setting::DvGatewayMyCallsign1.to("N0CALL")?];
    let settings = Settings::new(stored(factory()?.configuration(), &callsign)?)?;
    let mut computer = Computer::with(&settings);
    computer.ports.push(port(PANEL, true));
    let mut radio = found(computer)?;
    let mut lacks = None;
    let run = radio.run_terminal(folder.file("before.d750"), async |terminal| {
        lacks = Some(terminal.lacks_callsign);
        Ok(())
    });
    run.await?;
    assert_eq!(lacks, Some(false));
    Ok(())
}
