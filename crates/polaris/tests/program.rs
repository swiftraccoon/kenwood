// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The command line of the reflector, and what it does until a signal ends it.

use std::error::Error;
use std::net::UdpSocket;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use cli_console::Exit;
#[cfg(unix)]
use cli_console::Signal;
use cli_console::testing::{Program, closed_pipe, final_error};

use clap as _;
use dstar_gateway_core as _;
use dstar_gateway_server as _;
use tokio as _;
use tracing as _;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

/// The program with these arguments.
fn polaris(arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_polaris"));
    let _command = command.env_remove("RUST_LOG").args(arguments);
    command
}

/// The reflector on a port that the system chooses, and its address from the
/// log. `test` names the file of the log.
fn running(test: &str, arguments: &[&str]) -> TestResult<(Program, String)> {
    let log = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{test}.log"));
    let mut command = polaris(&["--bind", "127.0.0.1:0"]);
    let program = Program::start(command.args(arguments), log)?;
    let line = program.wait_for_line("takes links")?;
    let mut words = line.split_whitespace();
    let address = words.find_map(|word| word.strip_prefix("address="));
    let address = address.ok_or(line.as_str())?.to_owned();
    Ok((program, address))
}

/// A socket, and its address, where no reflector can start.
fn taken() -> TestResult<(UdpSocket, String)> {
    let socket = UdpSocket::bind("127.0.0.1:0")?;
    let address = socket.local_addr()?.to_string();
    Ok((socket, address))
}

#[test]
fn a_wrong_command_line_ends_it_before_it_opens_anything() -> TestResult {
    let (_socket, address) = taken()?;
    for (wrong, named) in [
        (&["--bnid", "0.0.0.0:30001"][..], "'--bnid'"),
        (&["0.0.0.0:30001"], "'0.0.0.0:30001'"),
        (&["--callsign", "TOOLONGCALL"], "'TOOLONGCALL'"),
        (&["--modules", "A,1"], "'1' is no module"),
        (&["--modules", ""], "'--modules <LETTER,...>'"),
    ] {
        let output = polaris(&["--bind", &address]).args(wrong).output()?;
        let error = final_error(&output, Exit::Usage)?;
        assert!(error.contains(named), "{wrong:?}: {error}");
    }
    let output = polaris(&["--bind", "nowhere"]).output()?;
    let error = final_error(&output, Exit::Usage)?;
    assert!(error.contains("'nowhere'"), "{error}");
    Ok(())
}

#[test]
fn help_and_version_start_no_reflector() -> TestResult {
    let (_socket, address) = taken()?;
    let version = concat!("polaris ", env!("CARGO_PKG_VERSION"), "\n");
    for (argument, text) in [
        ("-h", "0.0.0.0:30001"),
        ("--help", "0.0.0.0:30001"),
        ("--version", version),
    ] {
        let output = polaris(&["--bind", &address, argument]).output()?;
        assert_eq!(output.status.code(), Some(0), "{argument}: {output:?}");
        assert!(output.stderr.is_empty(), "{argument}: {output:?}");
        let printed = String::from_utf8(output.stdout)?;
        assert!(printed.contains(text), "{argument}: {printed}");
    }
    let output = polaris(&["--help"]).stdout(closed_pipe()?).output()?;
    let error = final_error(&output, Exit::Failure)?;
    assert!(error.starts_with("stdout output failed: "), "{error}");
    Ok(())
}

#[test]
fn an_address_in_use_is_one_error_that_names_it() -> TestResult {
    let (_socket, address) = taken()?;
    let output = polaris(&["--bind", &address]).output()?;
    let error = final_error(&output, Exit::Failure)?;
    let start = format!("cannot bind UDP address {address}: ");
    assert!(error.starts_with(&start), "{error}");
    assert_eq!(error.lines().count(), 1, "{error}");
    Ok(())
}

#[test]
fn a_station_links_at_the_address_in_the_log() -> TestResult {
    let (polaris, address) = running("links", &["--modules", "C"])?;
    let station = UdpSocket::bind("127.0.0.1:0")?;
    station.set_read_timeout(Some(Duration::from_secs(20)))?;
    // Station W1AW links its module B, first to a module that is not offered.
    for (request, answer) in [
        (b"W1AW    BA\0", b"W1AW    BANAK\0"),
        (b"W1AW    BC\0", b"W1AW    BCACK\0"),
    ] {
        let _length = station.send_to(request, &address)?;
        let mut received = [0; 32];
        let length = station.recv(&mut received)?;
        assert_eq!(received.get(..length), Some(answer.as_slice()), "answer");
    }
    let line = polaris.wait_for_line(" linked ")?;
    assert!(line.contains("callsign=W1AW module=C"), "{line}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn ctrl_c_and_sigterm_are_no_failure() -> TestResult {
    for signal in [Signal::Interrupt, Signal::Terminate] {
        let (mut polaris, _address) = running("signals", &[])?;
        polaris.send(signal)?;
        let ended = polaris.wait_for_end()?;
        assert_eq!(ended.code(), Some(0), "{signal}: {ended}");
        let _line = polaris.wait_for_line(&format!("signal={signal}"))?;
    }
    Ok(())
}
