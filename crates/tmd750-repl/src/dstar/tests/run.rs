//! Tests of the check of the ports, and of what a run prints and takes.

use std::sync::mpsc;

use kenwood_tmd750::tm_d750::{FindError, SessionStep};
use kenwood_tmd750::transport::{
    Interface, KENWOOD_VID, SerialCandidate, TMD750_MAIN_PID, TMD750_MSC_PID, TMD750_PANEL_PID,
};

#[cfg(unix)]
use super::TestResult;
use crate::dstar::{Printer, asks_to_stop, check_ports, describe};

fn port(product: u16) -> SerialCandidate {
    SerialCandidate {
        path: format!("port-{product:04x}"),
        vid: Some(KENWOOD_VID),
        pid: Some(product),
    }
}

/// The port in use never becomes the modem, so another one has to be there.
#[test]
fn a_missing_usb_port_is_named() {
    let others = [port(0x9023), port(TMD750_MSC_PID)];
    for (commands, there, missing, product) in [
        (
            Interface::PanelUsb,
            "operation panel",
            "main unit",
            TMD750_PANEL_PID,
        ),
        (
            Interface::MainUnitUsb,
            "main unit",
            "operation panel",
            TMD750_MAIN_PID,
        ),
    ] {
        let ports = [&others[..], &[port(product)]].concat();
        let refused = check_ports(Some(commands), &ports).map_err(|error| error.to_string());
        assert!(
            refused.as_ref().is_err_and(|text| {
                text.starts_with(&format!("only the USB port of the {there} is connected"))
                    && text.contains(&format!("Connect the USB port of the {missing}"))
                    && text.contains("--bluetooth")
            }),
            "{refused:?}"
        );
        let both = [port(TMD750_MAIN_PID), port(TMD750_PANEL_PID)];
        assert_eq!(check_ports(Some(commands), &both), Ok(()));
    }
}

#[test]
fn one_usb_port_is_enough_over_bluetooth() {
    let bluetooth = Some(Interface::Bluetooth);
    for product in [TMD750_PANEL_PID, TMD750_MAIN_PID] {
        assert_eq!(check_ports(bluetooth, &[port(product)]), Ok(()));
    }
    // A port that is not on USB can be the one that Windows gives a paired radio.
    let paired = SerialCandidate {
        path: "COM5".to_owned(),
        vid: None,
        pid: None,
    };
    let refused = check_ports(bluetooth, &[port(TMD750_MSC_PID), paired]);
    assert!(
        refused.as_ref().is_err_and(|error| {
            let text = error.to_string();
            text.starts_with("no USB port of the radio is connected")
        }),
        "{refused:?}"
    );
}

#[test]
fn a_radio_that_was_not_found_is_told_with_the_options_of_this_program() {
    let radios = || vec!["\"TM-D750\" (00:11:22:33:44:55)".to_owned()];
    for (error, option) in [
        (
            FindError::Several {
                ports: vec!["COM5".to_owned(), "COM7".to_owned()],
            },
            "with --port",
        ),
        (
            FindError::NotPaired { paired: radios() },
            "to --bluetooth-address",
        ),
        (
            FindError::SeveralPaired { radios: radios() },
            "to --bluetooth-address",
        ),
        (FindError::NoPairedList, "to --bluetooth-address"),
        (FindError::NoBluetooth, "to --port"),
    ] {
        let text = describe(&error);
        assert!(text.contains(option), "{text}");
        assert!(!text.contains("TmD750"), "{text}");
    }
}

#[test]
fn three_words_end_a_run() {
    for word in ["stop", " STOP ", "quit", "Exit\r"] {
        assert!(asks_to_stop(word), "{word:?}");
    }
    for word in ["", "stop it", "status"] {
        assert!(!asks_to_stop(word), "{word:?}");
    }
}

/// The settings of the radio go back after a signal, so it may not end the
/// program. A copy of this test program gets the signals, because other tests
/// wait for Ctrl-C, too.
#[cfg(unix)]
#[tokio::test]
async fn a_signal_ends_the_run_and_not_the_program() -> TestResult {
    use std::env;
    use std::process::Command;
    use std::time::Duration;

    use nix::sys::signal::{Signal, raise};

    use crate::dstar::end_signal;

    const COPY: &str = "TMD750_REPL_SIGNAL_TEST";
    const NAME: &str = "dstar::tests::run::a_signal_ends_the_run_and_not_the_program";

    if env::var_os(COPY).is_none() {
        let copy = Command::new(env::current_exe()?)
            .args(["--exact", NAME])
            .env(COPY, "1")
            .output()?;
        assert!(copy.status.success(), "{copy:?}");
        let text = String::from_utf8(copy.stdout)?;
        assert!(text.contains("1 passed"), "{text}");
        return Ok(());
    }
    for signal in [Signal::SIGINT, Signal::SIGHUP, Signal::SIGTERM] {
        let ended = end_signal()?;
        raise(signal)?;
        tokio::time::timeout(Duration::from_secs(5), ended).await?;
    }
    Ok(())
}

#[test]
fn each_step_is_printed_once() {
    let (lines, printed) = mpsc::channel();
    let mut step = Printer(lines).steps();
    for reported in [
        SessionStep::Settling,
        SessionStep::Restarting,
        SessionStep::Restarting,
        SessionStep::Settling,
    ] {
        step(reported);
    }
    drop(step);
    let settling = "Waiting until the USB port of the panel stays.";
    let restarting = "Waiting for the radio to start again.";
    assert_eq!(
        printed.iter().flatten().collect::<Vec<_>>(),
        [settling, restarting, settling]
    );
}
