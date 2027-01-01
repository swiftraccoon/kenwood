//! D-STAR data mode for as long as a program runs.

use std::future::pending;
use std::panic::resume_unwind;

use super::bluetooth::{BOTH, paired};
use super::memory::{store_channel, store_settings};
use super::ports::{two_radios, two_radios_with_one_cable_each};
use super::*;
use crate::radio::readiness::READINESS_BUDGET;
use crate::tm_d750::simulator::{Blocking, REFUSALS};
use crate::types::{DvGatewayMode, MemoryChannelAddress, OperatingMode};

pub(super) const NO_OTHER_PORT: &str = "no other USB port of the radio was found: this needs two \
                                        ports, one for commands and one for the modem or the data";

/// How a program ends.
#[derive(Debug, Clone, Copy)]
enum End {
    Returns,
    Fails,
    /// It waits for data when someone asks for a stop.
    IsStopped,
    Panics,
}

/// Put band A of this radio into DV. It is the PTT band.
pub(super) fn set_to_dv(radio: &TmD750<Computer>) {
    let readings = &mut radio.host().machine().readings;
    let _before = readings.insert("MD 0", "MD 0,1");
}

/// The radio at the port `name` of a computer that has both, with band A in DV.
fn in_dv_at(name: &str) -> Result<TmD750<Computer>, Box<dyn std::error::Error>> {
    let radio = TmD750::at_with(both()?, name)?;
    set_to_dv(&radio);
    Ok(radio)
}

/// What the radio heard so far besides connections.
pub(super) fn commands(radio: &Computer) -> Vec<String> {
    let mut lines = radio.machine().heard.clone();
    lines.retain(|line| !line.starts_with(['+', '-']));
    lines
}

/// Where these differ.
fn differences(before: &[u8], after: &[u8]) -> Vec<usize> {
    let pairs = before.iter().zip(after).enumerate();
    let differing = pairs.filter(|(_, (before, after))| before != after);
    differing.map(|(address, _)| address).collect()
}

#[tokio::test(start_paused = true)]
async fn a_program_exchanges_data_and_everything_is_put_back() -> TestResult {
    let folder = Folder::new()?;
    for (number, radio, data_port) in [
        (0, TmD750::at_with(both()?, MAIN_UNIT)?, "USB (Panel)"),
        (1, TmD750::at_with(both()?, PANEL)?, "USB (Main Unit)"),
        (2, paired(BOTH)?, "USB (Panel)"),
        (3, paired(&[Interface::MainUnitUsb])?, "USB (Main Unit)"),
    ] {
        let mut radio = radio;
        set_to_dv(&radio);
        let file = |name: &str| folder.file(&format!("{number}{name}.d750"));
        let original = memory(&radio);
        let computer = radio.host().clone();
        let mut seen = None;
        let run = radio.run_dstar_data(file("before"), async |data| {
            data.send(Band::A, b"Hello").await?;
            computer.machine().data_received.extend(b"Good morning");
            let received = data.receive().await?;
            let mode = data.radio().get_operating_mode(Band::A).await?;
            seen = Some((received, mode));
            Ok(())
        });
        run.await?;
        assert_eq!(seen, Some((b"Good morning".to_vec(), OperatingMode::Dv)));
        assert_eq!(computer.machine().data_sent, b"Hello", "and nothing else");
        assert!(memory(&radio) == original, "{number}: every byte is back");
        let (opens, closes) = opens_and_closes(&radio);
        assert_eq!(opens, closes, "{number}: all closed");
        assert_eq!(sessions(&radio), 2);
        // Each of the two sessions has saved what it found.
        for (name, mode) in [("before", "Off"), ("before-end", "On")] {
            let saved = Settings::from_d750(&std::fs::read(file(name))?)?;
            assert_eq!(saved.get(Setting::DvDataMode), mode, "{name}");
            if mode == "On" {
                assert_eq!(saved.get(Setting::DvInterface), data_port);
            }
        }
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
            "nobody answers; the old settings of the radio are back",
        ),
        (2, End::IsStopped, "fine"),
        (3, End::Panics, "a bug"),
    ] {
        let backup = folder.file(&format!("{number}.d750"));
        let mut radio = in_dv_at(MAIN_UNIT)?;
        let original = memory(&radio);
        let computer = radio.host().clone();
        let stop = radio.stop_handle();
        let run = tokio::spawn(async move {
            let run = radio.run_dstar_data(backup, async |data| match end {
                End::Returns => Ok(()),
                End::Fails => Err("nobody answers".into()),
                End::IsStopped => {
                    stop.stop();
                    let _received = data.receive().await?;
                    pending().await
                }
                End::Panics => resume_unwind(Box::new("a bug")),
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
        assert_eq!(machine.data_sent, b"", "{end:?}");
    }
    Ok(())
}

/// The radio has the data already, and transmits it to the end. This is awaited
/// on the connection of the program, and the settings are put back after that.
#[tokio::test(start_paused = true)]
async fn a_call_goes_on_after_a_stop() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = in_dv_at(MAIN_UNIT)?;
    let original = memory(&radio);
    let computer = radio.host().clone();
    let stop = radio.stop_handle();
    let run = radio.run_dstar_data(folder.file("before.d750"), async |data| {
        let stop_it = async {
            while computer.machine().data_sent.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            stop.stop();
        };
        let (sent, ()) = tokio::join!(data.send(Band::A, b"Hello"), stop_it);
        Err(format!("it was not stopped: {sent:?}").into())
    });
    run.await?;
    let heard = heard(&radio);
    let checked = heard.iter().rposition(|line| line == "DC 1");
    let since = heard.get(checked.ok_or("the radio was not checked")?..);
    let on_it = since.unwrap_or_default().iter();
    let on_it: Vec<&String> = on_it.take_while(|line| !line.starts_with('-')).collect();
    let changes = on_it.iter().filter(|line| line.starts_with("PC 1,"));
    let changes = changes.count();
    // It took the last one.
    assert_eq!(changes, REFUSALS + 1, "{on_it:?}");
    assert_eq!(on_it.last(), Some(&&"RX".to_owned()));
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

/// The data came as band A began to receive a call. Only a start of the radio
/// ends that, and an `RX` would silence it.
#[tokio::test(start_paused = true)]
async fn a_blocked_radio_starts_again_and_gets_its_settings_back() -> TestResult {
    let folder = Folder::new()?;
    for (name, returns_it) in [("told", true), ("ignored", false)] {
        let mut radio = in_dv_at(MAIN_UNIT)?;
        let original = memory(&radio);
        let computer = radio.host().clone();
        let backup = folder.file(&format!("{name}.d750"));
        let run = radio.run_dstar_data(backup, async |data| {
            computer.machine().blocking = Some(Blocking::Next);
            let blocked = data.send(Band::A, b"Hello").await;
            let is_blocked = matches!(blocked, Err(Error::DataBlocked { .. }));
            assert!(is_blocked, "{blocked:?}");
            if returns_it {
                blocked?;
            }
            Ok(())
        });
        let ended = run.await;
        let is_told = matches!(ended, Err(RunError::Program(_)));
        assert_eq!(is_told, returns_it, "{ended:?}");
        assert!(is_told || ended.is_ok(), "{ended:?}");
        let heard = heard(&radio);
        assert!(!heard.contains(&"RX".to_owned()), "{name}: {heard:?}");
        let restarts = heard.windows(2).filter(|two| **two == ["0M PROGRAM", "E"]);
        assert_eq!(restarts.count(), 1, "{name}: {heard:?}");
        assert!(memory(&radio) == original, "{name}: every byte is back");
    }
    Ok(())
}

/// Nothing says what became of the data when the connection breaks. The next
/// one finds out that the radio is blocked, or the one after that.
#[tokio::test(start_paused = true)]
async fn a_blocked_radio_is_found_after_a_break() -> TestResult {
    let folder = Folder::new()?;
    for breaks in [1, 2] {
        let mut radio = in_dv_at(MAIN_UNIT)?;
        let original = memory(&radio);
        let computer = radio.host().clone();
        let breaking = radio.host().clone();
        // The first look at the radio after the data, and the one after that.
        let _breaking = tokio::spawn(async move {
            let pause = Duration::from_millis(1);
            for _ in 0..breaks {
                while breaking.machine().blocking != Some(Blocking::Begun)
                    || breaking.machine().fault.is_some()
                {
                    tokio::time::sleep(pause).await;
                }
                breaking.machine().fault = Some(Fault::BreakOnCommand("PC 1"));
            }
        });
        let backup = folder.file(&format!("{breaks}.d750"));
        let run = radio.run_dstar_data(backup, async |data| {
            computer.machine().blocking = Some(Blocking::Next);
            data.send(Band::A, b"Hello").await?;
            Ok(())
        });
        let error = error_of(run.await)?;
        assert!(matches!(error, RunError::Program(_)), "{error}");
        let heard = heard(&radio);
        assert!(!heard.contains(&"RX".to_owned()), "{breaks}: {heard:?}");
        assert!(memory(&radio) == original, "{breaks}: every byte is back");
    }
    Ok(())
}

/// A program was killed and has left the mode on. Every line to that port would
/// go on the air.
#[tokio::test(start_paused = true)]
async fn the_mode_is_off_at_the_end_also_when_it_was_on() -> TestResult {
    let folder = Folder::new()?;
    for data_port in ["USB (Panel)", "Bluetooth"] {
        let file = |name: &str| folder.file(&format!("{data_port} {name}.d750"));
        let mut radio = in_dv_at(MAIN_UNIT)?;
        let left_on = [
            Setting::DvInterface.to(data_port)?.allow_transmit(),
            Setting::DvDataMode.to("On")?.allow_transmit(),
        ];
        let _report = radio.change_settings(file("first"), left_on).await?;
        let original = memory(&radio);
        let run = radio.run_dstar_data(file("before"), async |data| {
            data.send(Band::A, b"Hello").await?;
            Ok(())
        });
        run.await?;
        assert_eq!(
            radio.host().machine().data_sent,
            b"Hello",
            "{data_port}: no command has come there"
        );
        assert_eq!(
            differences(&original, &memory(&radio)),
            [0x1A22],
            "{data_port}: it is the mode"
        );
        let mode = radio.read_setting(Setting::DvDataMode).await?;
        assert_eq!(mode, "Off", "{data_port}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_gateway_is_off_meanwhile() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = in_dv_at(MAIN_UNIT)?;
    radio.host().machine().set_gateway(2);
    let original = memory(&radio);
    let mut seen = None;
    let run = radio.run_dstar_data(folder.file("before.d750"), async |data| {
        data.send(Band::A, b"Hello").await?;
        seen = Some(data.radio().get_dv_gateway_mode().await?);
        Ok(())
    });
    run.await?;
    assert_eq!(seen, Some(DvGatewayMode::Off));
    assert_eq!(radio.host().machine().data_sent, b"Hello");
    assert!(memory(&radio) == original, "every byte is back");
    assert_eq!(
        radio.read_status().await?.gateway(),
        DvGatewayMode::Terminal
    );
    Ok(())
}

/// These two tune band B again and again. With one of them on, the radio can
/// stop sending data. They cannot both be on.
#[tokio::test(start_paused = true)]
async fn what_tunes_band_b_by_itself_is_off_meanwhile() -> TestResult {
    let folder = Folder::new()?;
    for setting in [Setting::WxAlert, Setting::PriorityScan] {
        let file = |name: &str| folder.file(&format!("{setting} {name}.d750"));
        let mut radio = in_dv_at(MAIN_UNIT)?;
        let on = setting.to("On")?;
        let turn_on = move |memory: &mut Configuration| {
            store_settings(memory, &[on])?;
            store_channel(memory, MemoryChannelAddress::Priority)
        };
        let _report = radio.change_memory(file("first"), turn_on).await?;
        let original = memory(&radio);
        let run = radio.run_dstar_data(file("before"), async |_data| Ok(()));
        run.await?;
        // The second backup is made while the program's settings are in the radio.
        for (name, expected) in [("before", "On"), ("before-end", "Off")] {
            let saved = Settings::from_d750(&std::fs::read(file(name))?)?;
            assert_eq!(saved.get(setting), expected, "{setting} {name}");
        }
        assert!(memory(&radio) == original, "{setting}: every byte is back");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn data_needs_the_other_port() -> TestResult {
    let folder = Folder::new()?;
    let mut alone = fresh()?;
    let run = alone.run_dstar_data(folder.file("before.d750"), async |_data| {
        Err("the program has run".into())
    });
    let error = error_of(run.await)?;
    assert!(matches!(error, RunError::NotStarted(_)), "{error}");
    assert_eq!(
        error.to_string(),
        format!(
            "{NO_OTHER_PORT}; nothing was changed; connect another USB port of the radio, and try \
             again"
        )
    );
    assert!(!was_programmed(&alone), "it is refused before that");
    assert_eq!(folder.files()?, 0, "nothing to save");
    Ok(())
}

/// Two radios with one cable each look like one radio with two. The other one
/// would take the data for commands.
#[tokio::test(start_paused = true)]
async fn no_data_goes_to_another_radio() -> TestResult {
    let folder = Folder::new()?;
    for (number, (name, own)) in [
        (MAIN_UNIT, Interface::MainUnitUsb),
        (PANEL, Interface::PanelUsb),
    ]
    .into_iter()
    .enumerate()
    {
        let (computer, other) = two_radios_with_one_cable_each(own)?;
        let mut radio = TmD750::at_with(computer, name)?;
        set_to_dv(&radio);
        let original = memory(&radio);
        let backup = folder.file(&format!("{number}.d750"));
        let run = radio.run_dstar_data(backup, async |_data| Err("the program has run".into()));
        let error = error_of(run.await)?;
        assert!(matches!(error, RunError::NotStarted(_)), "{name}: {error}");
        assert_eq!(
            error.to_string(),
            format!(
                "{NO_OTHER_PORT}; the old settings of the radio are back; connect another USB port \
                 of the radio, and try again"
            )
        );
        assert!(memory(&radio) == original, "{name}: every byte is back");
        assert_eq!(commands(&other), Vec::<String>::new(), "{name}");
    }
    Ok(())
}

/// Two radios with two cables each. Once this one has started again, it is
/// known which ones are its own.
#[tokio::test(start_paused = true)]
async fn a_radio_beside_another_one_gets_its_data() -> TestResult {
    let folder = Folder::new()?;
    for (number, name) in [MAIN_UNIT, PANEL].into_iter().enumerate() {
        let file = |name: &str| folder.file(&format!("{number}{name}.d750"));
        let (computer, other) = two_radios()?;
        let mut radio = TmD750::at_with(computer, name)?;
        set_to_dv(&radio);
        let run = radio.run_dstar_data(file("early"), async |_data| Ok(()));
        let error = error_of(run.await)?;
        assert!(
            matches!(&error, RunError::NotStarted(error)
                if matches!(error.failure(), Failure::OtherPortMissing)),
            "{name}: {error}"
        );
        assert!(!was_programmed(&radio), "{name}: it is refused before that");

        let _settings = radio.read_settings().await?;
        let run = radio.run_dstar_data(file("before"), async |data| {
            data.send(Band::A, b"Hello").await?;
            Ok(())
        });
        run.await?;
        assert_eq!(radio.host().machine().data_sent, b"Hello", "{name}");
        assert_eq!(commands(&other), Vec::<String>::new(), "{name}");
    }
    Ok(())
}

/// The computer was busy, and has not seen which ports went away with this
/// radio. What it had seen before a restart says nothing about the ports now.
#[tokio::test(start_paused = true)]
async fn a_look_that_came_too_late_ends_in_a_refusal() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = in_dv_at(MAIN_UNIT)?;
    let _settings = radio.read_settings().await?;
    let original = memory(&radio);
    let computer = radio.host().clone();
    radio.on_progress(move |step| {
        if step == SessionStep::Restarting {
            computer.machine().pass(Duration::from_millis(3_500));
        }
    });
    let run = radio.run_dstar_data(folder.file("before.d750"), async |_data| {
        Err("the program has run".into())
    });
    let error = error_of(run.await)?;
    assert!(
        matches!(&error, RunError::NotStarted(error)
            if matches!(error.failure(), Failure::OtherPortMissing)),
        "{error}"
    );
    assert!(memory(&radio) == original, "every byte is back");

    radio.on_progress(|_step| {});
    let run = radio.run_dstar_data(folder.file("again.d750"), async |data| {
        data.send(Band::A, b"Hello").await?;
        Ok(())
    });
    run.await?;
    assert_eq!(radio.host().machine().data_sent, b"Hello");
    Ok(())
}

/// The radio takes commands again before that port is back.
#[tokio::test(start_paused = true)]
async fn the_port_of_the_data_can_come_back_late() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = in_dv_at(PANEL)?;
    set_fault(&radio, Fault::MainUnitComesLate);
    let original = memory(&radio);
    let run = radio.run_dstar_data(folder.file("before.d750"), async |data| {
        data.send(Band::A, b"Hello").await?;
        Ok(())
    });
    run.await?;
    assert_eq!(radio.host().machine().data_sent, b"Hello");
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

/// Another program has opened that port as soon as it was back, and keeps it.
#[tokio::test(start_paused = true)]
async fn a_port_in_use_ends_the_wait_after_a_minute() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = in_dv_at(PANEL)?;
    let original = memory(&radio);
    let computer = radio.host().clone();
    radio.on_progress(move |step| {
        if step == SessionStep::Restarting {
            computer.machine().fault = Some(Fault::PortBusy(Interface::MainUnitUsb));
        }
    });
    let run = radio.run_dstar_data(folder.file("before.d750"), async |_data| {
        Err("the program has run".into())
    });
    // A session needs that port, too, so the settings are not put back.
    let RunError::NotPutBack {
        error,
        undo,
        before,
    } = error_of(run.await)?
    else {
        return Err("the settings cannot be back".into());
    };
    let before = before.ok_or("it says why the program did not run")?;
    for text in [before.to_string(), error.to_string()] {
        assert!(text.contains(MAIN_UNIT), "{text}");
        assert!(text.contains("is in use by another program"), "{text}");
    }
    assert!(radio.host().now() >= READINESS_BUDGET);

    radio.host().machine().fault = None;
    radio.on_progress(|_step| {});
    let _report = radio
        .change_settings(folder.file("again.d750"), undo)
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_stop_ends_the_wait_for_the_port() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = in_dv_at(MAIN_UNIT)?;
    let original = memory(&radio);
    let stop = radio.stop_handle();
    radio.on_progress(move |step| {
        if step == SessionStep::Settling {
            stop.stop();
        }
    });
    let run = radio.run_dstar_data(folder.file("before.d750"), async |_data| {
        Err("the program has run".into())
    });
    let error = error_of(run.await)?;
    assert!(matches!(error, RunError::NotStarted(_)), "{error}");
    assert_eq!(
        error.to_string(),
        "stopped; the old settings of the radio are back"
    );
    assert!(memory(&radio) == original, "every byte is back");
    let (opens, closes) = opens_and_closes(&radio);
    assert_eq!(opens, closes, "all closed");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_was_turned_off_and_on_gets_its_settings_back() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = in_dv_at(MAIN_UNIT)?;
    let original = memory(&radio);
    let computer = radio.host().clone();
    let run = radio.run_dstar_data(folder.file("before.d750"), async |data| {
        data.send(Band::A, b"Hello").await?;
        computer.machine().restart();
        data.send(Band::A, b"Are you there?").await?;
        Ok(())
    });
    let error = error_of(run.await)?;
    assert!(matches!(error, RunError::Program(_)), "{error}");
    assert_eq!(radio.host().machine().data_sent, b"Hello");
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

/// Before the data goes out, both roles go to the other band for a moment. The
/// connection for commands breaks then.
#[tokio::test(start_paused = true)]
async fn the_control_band_is_put_back_after_a_break() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = in_dv_at(MAIN_UNIT)?;
    let original = memory(&radio);
    let computer = radio.host().clone();
    let break_on = |command| computer.machine().fault = Some(Fault::BreakOnCommand(command));

    let run = radio.run_dstar_data(folder.file("before.d750"), async |data| {
        break_on("BC 1,1");
        data.send(Band::A, b"Hello").await?;
        Ok(())
    });
    let error = error_of(run.await)?;
    assert!(matches!(error, RunError::Program(_)), "{error}");
    assert!(memory(&radio) == original, "every byte is back");

    // Nobody would know of it otherwise when that fails, too.
    let run = radio.run_dstar_data(folder.file("again.d750"), async |data| {
        break_on("BC 1,1");
        let sent = data.send(Band::A, b"Hello").await;
        assert!(sent.is_err(), "{sent:?}");
        break_on("BC 0,0");
        Ok(())
    });
    let error = error_of(run.await)?;
    assert!(matches!(error, RunError::AtTheEnd(_)), "{error}");
    assert_eq!(
        error.to_string(),
        "the old settings of the radio are back; transport read failed: broken pipe"
    );
    assert_eq!(radio.host().machine().data_sent, b"");
    Ok(())
}

/// The mode has no menu number, and the user has to know that it is still on.
#[tokio::test(start_paused = true)]
async fn a_mode_that_stays_on_is_told() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = in_dv_at(MAIN_UNIT)?;
    let original = memory(&radio);
    let computer = radio.host().clone();
    let run = radio.run_dstar_data(folder.file("before.d750"), async |_data| {
        computer.machine().fault = Some(Fault::PortStaysAway);
        Err("the cable is gone".into())
    });
    let error = error_of(run.await)?;
    assert_eq!(
        error.to_string(),
        "the cable is gone; the old settings of the radio were not put back: \
         /dev/cu.usbmodem101 is not there; nothing was changed; check the cable, and that the \
         radio is on; set these at the radio: Menu 985 DV/DR Interface in PM Off: \
         USB (Main Unit), DV Data Mode: Off (F, then FROM, in DV or DR mode)"
    );
    let RunError::NotPutBack { undo, .. } = error else {
        return Err(error.into());
    };

    // The port is back, and the program tries again.
    radio.host().machine().fault = None;
    let _report = radio
        .change_settings(folder.file("again.d750"), undo)
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}
