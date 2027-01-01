// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The end of the survey, with a proxy on the loopback interface instead of the
//! website.

use std::io;
use std::net::TcpListener;
use std::path::Path;

use cli_console::testing::{Program, wait_for};

use crate::TestResult;
use crate::program::{SIGNALS, if_ready, stargazer};

fn proxy() -> io::Result<TcpListener> {
    let proxy = TcpListener::bind("127.0.0.1:0")?;
    proxy.set_nonblocking(true)?;
    Ok(proxy)
}

/// A survey that asks the proxy.
fn survey(directory: &Path, proxy: &TcpListener, options: &[&str]) -> TestResult<Program> {
    let mut command = stargazer(directory, &["survey", "--operator", "N0CALL"]);
    let _command = command
        .args(options)
        .env("HTTPS_PROXY", format!("http://{}", proxy.local_addr()?))
        .env_remove("NO_PROXY")
        .env_remove("no_proxy");
    Ok(Program::start(&mut command, directory.join("survey.log"))?)
}

#[test]
fn a_signal_ends_a_survey_during_a_poll() -> TestResult {
    let proxy = proxy()?;
    for signal in SIGNALS {
        for (options, code) in [(&[][..], 0), (&["--once"], 1)] {
            let directory = tempfile::tempdir()?;
            let mut survey = survey(directory.path(), &proxy, options)?;
            // The proxy does not answer the poll.
            let _poll = wait_for("a poll", || if_ready(proxy.accept()))?;
            survey.send(signal)?;

            let ended = survey.wait_for_end()?;
            let log = survey.log()?;
            assert_eq!(
                ended.code(),
                Some(code),
                "{signal}, {options:?}: {ended}, {log}"
            );
            let error = format!("Error: ended before the poll was complete: {signal}\n");
            assert_eq!(
                log.contains(&error),
                code == 1,
                "{signal}, {options:?}: {log}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_signal_ends_a_survey_between_two_polls() -> TestResult {
    let proxy = proxy()?;
    for signal in SIGNALS {
        let directory = tempfile::tempdir()?;
        let mut survey = survey(directory.path(), &proxy, &[])?;
        // The proxy hangs up, so the poll fails.
        drop(wait_for("a poll", || if_ready(proxy.accept()))?);
        let _line = survey.wait_for_line("poll failed")?;
        survey.send(signal)?;

        let ended = survey.wait_for_end()?;
        assert_eq!(ended.code(), Some(0), "{signal}: {ended}");
        let polls = std::fs::read_to_string(directory.path().join("survey/dplusmon/polls.jsonl"))?;
        let poll = polls.strip_suffix('\n').ok_or("the line has no end")?;
        let _record: serde_json::Value = serde_json::from_str(poll)?;
    }
    Ok(())
}
