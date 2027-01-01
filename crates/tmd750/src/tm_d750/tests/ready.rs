//! Waiting for a radio that was just turned on.

use super::terminal::version;
use super::*;
use crate::radio::readiness::{PANEL_START, SETTLE_POLL_INTERVAL, SETTLE_QUIET};
use crate::tm_d750::simulator::{
    KISS, MAIN_UNIT_IS_BACK, PANEL_ECHOES, PANEL_IS_AWAY, PANEL_IS_BACK,
};

const MINUTE: Duration = Duration::from_secs(60);

/// A radio that is connected by the port of its panel only.
fn at_the_panel() -> Result<TmD750<Computer>, Box<dyn std::error::Error>> {
    let mut computer = Computer::with(&factory()?);
    computer.ports = vec![port(PANEL, true)];
    Ok(found(computer)?)
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_starts_is_waited_for() -> TestResult {
    let mut radio = fresh()?;
    radio.host().machine().restart();
    let _error = failed(radio.read_setting(Setting::VoxGain).await)?;
    assert_eq!(radio.host().now(), Duration::ZERO, "it asks once");

    let identity = radio.wait_until_ready(MINUTE).await?;
    assert_eq!(identity.to_string(), "TM-D750 / 1.02 / K,2,1");
    assert_eq!(radio.host().now(), MAIN_UNIT_IS_BACK);
    assert_eq!(radio.wait_until_ready(MINUTE).await?, identity);
    assert_eq!(radio.host().now(), MAIN_UNIT_IS_BACK, "at once");
    let (opens, closes) = opens_and_closes(&radio);
    assert_eq!(opens, closes, "nothing stays open");
    Ok(())
}

/// The port of the panel is back before the radio answers, and goes away once
/// more after that.
#[tokio::test(start_paused = true)]
async fn the_panel_is_ready_when_its_port_stays() -> TestResult {
    let mut radio = at_the_panel()?;
    let steps_seen = watch(&mut radio);
    radio.host().machine().restart();
    let _identity = radio.wait_until_ready(MINUTE).await?;
    assert_eq!(radio.host().now(), PANEL_IS_AWAY.end + SETTLE_QUIET);
    assert_eq!(taken(&steps_seen), [SessionStep::Settling]);

    let _settings = radio.read_settings().await?;
    let steps = taken(&steps_seen);
    assert!(!steps.contains(&SessionStep::Settling), "once is enough");
    assert!(steps.contains(&SessionStep::Restarting), "{steps:?}");

    // Some time later the radio can have been turned off and on.
    let _identity = radio.wait_until_ready(MINUTE).await?;
    assert_eq!(taken(&steps_seen), [SessionStep::Settling]);
    radio.host().machine().pass(Duration::from_secs(5));
    let _settings = radio.read_settings().await?;
    assert_eq!(taken(&steps_seen).first(), Some(&SessionStep::Settling));
    Ok(())
}

/// While the panel starts, its port is there and nobody reads it.
#[tokio::test(start_paused = true)]
async fn the_panel_is_left_alone_while_it_starts() -> TestResult {
    let mut radio = at_the_panel()?;
    radio.host().machine().restart();
    let _identity = radio.wait_until_ready(MINUTE).await?;
    let (opens, _closes) = opens_and_closes(&radio);
    assert_eq!(opens, 2, "once it answers, and when its port has stayed");

    let begun = radio.host().now();
    radio.host().machine().restart();
    let timeout = PANEL_IS_BACK + PANEL_START / 2;
    let _error = failed(radio.wait_until_ready(timeout).await)?;
    assert_eq!(radio.host().now(), begun + timeout, "no longer than that");
    Ok(())
}

/// Before the radio answers, the port of its panel sends back what it gets.
#[tokio::test(start_paused = true)]
async fn an_echo_comes_from_a_radio_that_starts() -> TestResult {
    let mut radio = at_the_panel()?;
    radio.host().machine().restart();
    radio.host().machine().pass(PANEL_ECHOES.start);
    let first_call = radio.read_status().await.map(drop);
    let one_try = radio.wait_until_ready(Duration::ZERO).await.map(drop);
    for asked in [first_call, one_try] {
        let error = failed(asked)?;
        assert!(
            matches!(error.failure(), Failure::Radio(Error::Starting)),
            "{error}"
        );
    }
    assert_eq!(radio.host().now(), PANEL_ECHOES.start, "each asks once");
    let _identity = radio.wait_until_ready(MINUTE).await?;
    let steady = PANEL_IS_AWAY.end + SETTLE_QUIET;
    assert_eq!(radio.host().now(), steady, "it soon asks again");

    // On a connection of its own, the program can have made the radio start.
    drop(radio.connect().await?);
    let before = radio.host().now();
    radio.host().machine().restart();
    radio.host().machine().pass(PANEL_ECHOES.start);
    let _status = radio.read_status().await?;
    assert!(
        radio.host().now() >= before + PANEL_IS_AWAY.end,
        "it waited"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_wait_ends_with_the_reason_of_the_last_try() -> TestResult {
    let timeout = Duration::from_secs(30);
    for (fault, reason) in [
        (Fault::PortStaysAway, "is not there"),
        (Fault::PortBusy(Interface::MainUnitUsb), "is in use by"),
        (Fault::PortForbidden, "was not opened: permission denied"),
    ] {
        let mut radio = fresh()?;
        set_fault(&radio, fault);
        radio.host().machine().restart();
        for wait in [timeout, Duration::ZERO] {
            let error = failed(radio.wait_until_ready(wait).await)?.to_string();
            assert!(
                error.starts_with(&format!("{MAIN_UNIT} {reason}")),
                "{error}"
            );
            assert_eq!(radio.host().now(), timeout, "{wait:?}: {error}");
        }
        radio.host().machine().fault = None;
        let _identity = radio.wait_until_ready(timeout).await?;
        assert_eq!(radio.host().now(), timeout, "{fault:?}: it is over");
    }
    Ok(())
}

/// Waiting would not change that the port is a modem.
#[tokio::test(start_paused = true)]
async fn a_radio_that_starts_as_a_modem_is_told_at_once() -> TestResult {
    let mut radio = at_the_panel()?;
    radio.host().machine().set_gateway(2);
    radio.host().machine().restart();
    let error = failed(radio.wait_until_ready(MINUTE).await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::ModemOnThisPort)),
        "{error}"
    );
    assert!(radio.host().now() < PANEL_IS_AWAY.end, "{error}");
    Ok(())
}

/// KISS mode outlasts a start.
#[tokio::test(start_paused = true)]
async fn a_radio_that_starts_in_kiss_mode_is_taken_out_of_it() -> TestResult {
    let mut radio = fresh()?;
    radio.host().machine().tnc = (KISS, 0);
    radio.host().machine().restart();
    let _identity = radio.wait_until_ready(MINUTE).await?;
    assert_eq!(radio.host().machine().tnc, (0, 0));
    assert_eq!(radio.host().now(), MAIN_UNIT_IS_BACK);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_port_with_another_name_after_the_start_is_found() -> TestResult {
    let mut radio = fresh()?;
    radio.host().machine().new_name = Some("/dev/ttyACM1");
    radio.host().machine().restart();
    let _identity = radio.wait_until_ready(MINUTE).await?;
    assert_eq!(radio.endpoint().name(), "/dev/ttyACM1");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_left_in_programming_mode_is_waited_for() -> TestResult {
    let mut radio = fresh()?;
    let address = Settings::pages().last().ok_or("pages")?.address().as_u32();
    set_fault(&radio, Fault::BreakOnRead(address, 1));
    let _error = failed(radio.read_settings().await)?;
    radio.host().machine().fault = None;
    let error = failed(radio.wait_until_ready(MINUTE).await)?;
    assert!(
        matches!(error.failure(), Failure::InProgrammingMode),
        "{error}"
    );
    assert!(error.needs_power_cycle(), "{error}");

    radio.host().machine().restart();
    let _identity = radio.wait_until_ready(MINUTE).await?;
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_stop_ends_the_wait() -> TestResult {
    let mut radio = at_the_panel()?;
    radio.host().machine().restart();
    let computer = radio.host().clone();
    radio.stop_when(async move {
        while computer.now() < PANEL_IS_BACK {
            tokio::task::yield_now().await;
        }
    });
    let error = failed(radio.wait_until_ready(MINUTE).await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "{error}");
    let (opens, _closes) = opens_and_closes(&radio);
    assert_eq!(opens, 0, "the panel was still starting");
    let _identity = radio.wait_until_ready(MINUTE).await?;
    Ok(())
}

/// The call that is stopped has not seen the port go away and come back, so the
/// next one still has to.
#[tokio::test(start_paused = true)]
async fn a_stop_after_the_first_answer_leaves_the_rest_of_the_wait() -> TestResult {
    let mut radio = at_the_panel()?;
    radio.host().machine().restart();
    let stop = radio.stop_handle();
    radio.on_progress(move |step| {
        if step == SessionStep::Settling {
            stop.stop();
        }
    });
    let error = failed(radio.wait_until_ready(MINUTE).await)?;
    assert!(matches!(error.failure(), Failure::Stopped), "{error}");
    assert!(radio.host().now() < PANEL_IS_AWAY.start, "it is there yet");
    radio.on_progress(|_step| {});
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    assert!(radio.host().now() >= PANEL_IS_AWAY.end + SETTLE_QUIET);
    Ok(())
}

/// The radio answers at the port of its main unit before the port of the panel
/// goes away once more. A call that needs both waits until that is over.
#[tokio::test(start_paused = true)]
async fn a_radio_that_was_just_turned_on_becomes_a_modem() -> TestResult {
    let folder = Folder::new()?;
    let times = 0..PANEL_IS_AWAY.end.as_secs() + 4;
    for (late, gateway) in times.flat_map(|late| [(late, 0), (late, 2)]) {
        let mut radio = found(both()?)?;
        radio.host().machine().set_gateway(gateway);
        radio.host().machine().restart();
        radio.host().machine().pass(Duration::from_secs(late));
        let _identity = radio.wait_until_ready(MINUTE).await?;
        assert!(
            radio.host().now() <= PANEL_IS_AWAY.end + Duration::from_secs(3),
            "{late}: the port in use needs no such wait"
        );
        let file = folder.file(&format!("{late}-{gateway}.d750"));
        let (mut modem, _report) = radio.start_terminal(file).await?;
        assert_eq!(version(&mut modem).await?, "TM-D750 RTM1.00", "{late}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_position_is_read_while_the_port_with_it_is_away() -> TestResult {
    let mut radio = found(both()?)?;
    radio.host().machine().gps_port = Interface::PanelUsb;
    radio.host().machine().restart();
    radio.host().machine().pass(PANEL_IS_AWAY.start);
    let _identity = radio.wait_until_ready(MINUTE).await?;
    let fix = radio.read_position().await?.ok_or("a fix")?;
    assert_eq!(fix.position().to_string(), "48.117300, 11.516667");
    assert_eq!(radio.host().now(), PANEL_IS_AWAY.end + SETTLE_QUIET);
    Ok(())
}

/// A port that is not connected does not come back.
#[tokio::test(start_paused = true)]
async fn a_port_that_is_not_there_is_waited_for_once() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    radio.host().machine().restart();
    let _identity = radio.wait_until_ready(MINUTE).await?;
    for file in ["first.d750", "second.d750"] {
        let error = failed(radio.start_terminal(folder.file(file)).await)?;
        assert!(
            matches!(error.failure(), Failure::OtherPortMissing),
            "{error}"
        );
        assert_eq!(radio.host().now(), MAIN_UNIT_IS_BACK + SETTLE_QUIET);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_stop_ends_the_wait_for_the_other_port() -> TestResult {
    let folder = Folder::new()?;
    for gateway in [0, 2] {
        let mut radio = fresh()?;
        radio.host().machine().set_gateway(gateway);
        radio.host().machine().restart();
        let _identity = radio.wait_until_ready(MINUTE).await?;
        let (computer, stop) = (radio.host().clone(), radio.stop_handle());
        let stopper = tokio::spawn(async move {
            while computer.now() < MAIN_UNIT_IS_BACK + 2 * SETTLE_POLL_INTERVAL {
                tokio::task::yield_now().await;
            }
            stop.stop();
        });
        let error = failed(radio.start_terminal(folder.file("before.d750")).await)?;
        assert!(matches!(error.failure(), Failure::Stopped), "{error}");
        assert!(radio.host().now() < MAIN_UNIT_IS_BACK + SETTLE_QUIET);
        stopper.await?;
        let (opens, closes) = opens_and_closes(&radio);
        assert_eq!(opens, closes, "nothing stays open");
        let _status = radio.read_status().await?;
    }
    Ok(())
}
