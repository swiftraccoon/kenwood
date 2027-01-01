//! A run of `dstar start` or `dstar probe`.
//!
//! [`TmD750::run_terminal`] makes the radio a modem and puts its settings back,
//! and [`DstarStation`] has the link and carries the calls. This module tells
//! what they do, and passes on what the person at the computer wants.

use std::convert::Infallible;
use std::error::Error;
use std::fmt;
use std::future;
use std::path::Path;
use std::time::Duration;

use dstar_station::{DstarStation, LinkState, NotLinked, Reflector, StationConfig, StationEvent};
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::settings::Difference;
use kenwood_tmd750::tm_d750::{RunError, Terminal};
use kenwood_tmd750::{Setting, TmD750};
use mmdvm::probe::{ProbeError, probe_diagnostics};
use tokio::sync::{mpsc, oneshot};

use super::typed::LinkChange;

/// How long the modem may take to say what it is.
const ANSWER_BUDGET: Duration = Duration::from_secs(2);

/// Takes one line at a time for the person at the computer.
pub(super) type Tell<'a> = &'a (dyn Fn(&dyn fmt::Display) + Sync);

type AnyError = Box<dyn Error + Send + Sync>;

/// Why a run did not do what it was asked for.
#[derive(Debug, thiserror::Error)]
pub(super) enum SessionError {
    #[error("stopped before {0} was linked; nothing was changed")]
    Stopped(Reflector),
    #[error("{0}; nothing was changed")]
    NotLinked(#[from] NotLinked),
    /// The text says how the radio is set since.
    #[error(transparent)]
    Radio(#[from] RunError),
}

/// Link to `reflector`, and make the radio a modem that carries calls until
/// someone asks for a stop. Then put its settings back.
///
/// The settings before each of the two changes go into new files in
/// `directory`.
pub(super) async fn start<H: ControlHost>(
    radio: &mut TmD750<H>,
    config: StationConfig,
    reflector: Option<&Reflector>,
    directory: &Path,
    typed: mpsc::UnboundedReceiver<LinkChange>,
    tell: Tell<'_>,
) -> Result<(), SessionError> {
    let station = DstarStation::new(config);
    let result = carry_calls(radio, &station, reflector, directory, typed, tell).await;
    // The reflector hears of the end of the link.
    station.stop().await;
    result
}

async fn carry_calls<H: ControlHost>(
    radio: &mut TmD750<H>,
    station: &DstarStation,
    reflector: Option<&Reflector>,
    directory: &Path,
    typed: mpsc::UnboundedReceiver<LinkChange>,
    tell: Tell<'_>,
) -> Result<(), SessionError> {
    let stop = radio.stop_handle();
    if let Some(reflector) = reflector {
        tell(&linking(reflector));
        tokio::select! {
            biased;
            () = stop.stopped() => return Err(SessionError::Stopped(reflector.clone())),
            linked = station.link(reflector) => linked?,
        }
    }
    let (failed, failure) = oneshot::channel();
    // This tells what happens while the radio starts again, too.
    let attending = async {
        let _heard = failed.send(attend(station, typed, tell).await);
        future::pending::<Infallible>().await
    };
    let running = with_modem(radio, directory, tell, async |terminal| {
        station.attach(terminal.modem).await?;
        match station.link_state() {
            LinkState::Linked(reflector) => tell(&format_args!(
                "The radio is a D-STAR modem, linked to {reflector}."
            )),
            LinkState::NotLinked => tell(&"The radio is a D-STAR modem without a reflector."),
        }
        tell(&"Type stop, or press Ctrl-C, to end this.");
        let result = tokio::select! {
            biased;
            () = stop.stopped() => Ok(()),
            failure = failure => Err(failure?),
        };
        // This ends a call that is running.
        let detached = station.detach().await;
        result.and_then(|()| detached.map_err(AnyError::from))
    });
    tokio::select! {
        ended = running => Ok(ended?),
        never = attending => match never {},
    }
}

/// Make the radio a modem, tell what it says it is, and put the settings back.
///
/// The settings before each of the two changes go into new files in
/// `directory`.
pub(super) async fn probe<H: ControlHost>(
    radio: &mut TmD750<H>,
    directory: &Path,
    tell: Tell<'_>,
) -> Result<(), SessionError> {
    let run = with_modem(radio, directory, tell, async |mut terminal| {
        let unknown = |error: ProbeError| format!("the modem did not tell what it is: {error}");
        let answer = probe_diagnostics(&mut terminal.modem, ANSWER_BUDGET).await;
        let answer = answer.map_err(unknown)?;
        tell(&format_args!(
            "The modem is {}, with version {} of the MMDVM protocol.",
            answer.version.description(),
            answer.version.protocol().get()
        ));
        let status = answer.status.map_err(unknown)?;
        tell(&format_args!(
            "It is in the mode {} and has room for {} D-STAR frames.",
            status.mode, status.dstar_space
        ));
        Ok(())
    });
    Ok(run.await?)
}

/// Run `program` with the radio as its modem, and tell the steps before it and
/// after it. A stop ends `program`, unless it waits for that itself.
async fn with_modem<H: ControlHost>(
    radio: &mut TmD750<H>,
    directory: &Path,
    tell: Tell<'_>,
    program: impl AsyncFnOnce(Terminal<'_, H>) -> Result<(), AnyError>,
) -> Result<(), RunError> {
    tell(&"Making the radio a D-STAR modem. It starts again for this.");
    let stop = radio.stop_handle();
    let mut goes_back = true;
    let backup = directory.join("before.d750");
    let run = radio.run_terminal(backup, async |terminal| {
        let changed = terminal.report.changed();
        goes_back = !changed.is_empty();
        let is_mode = |change: &Difference| change.setting() == Setting::DvGatewayMode;
        if !changed.iter().any(is_mode) {
            tell(
                &"Terminal Mode was on already, and it stays on when this ends. To turn it off, \
                  set DV Gateway Mode (Menu 650) to Off at the radio.",
            );
        }
        if terminal.lacks_callsign {
            tell(
                &"The radio has no callsign for this mode, and does not transmit without one. \
                  Enter yours at the radio in Menu 651.",
            );
        }
        let result = tokio::select! {
            biased;
            result = program(terminal) => result,
            () = stop.stopped() => Ok(()),
        };
        if let Err(error) = &result {
            tell(&format_args!("This failed: {error}."));
        }
        if goes_back {
            tell(
                &"Setting the radio back. It starts again, which takes about half a minute. \
                  Ctrl-C does not end this.",
            );
        }
        result
    });
    run.await?;
    if goes_back {
        tell(&"The radio is set as before.");
    }
    Ok(())
}

/// Tell what happens, and change the link as the radio and the person at the
/// computer want it, until the link is lost or the modem fails. Return why.
pub(super) async fn attend(
    station: &DstarStation,
    mut typed: mpsc::UnboundedReceiver<LinkChange>,
    tell: Tell<'_>,
) -> AnyError {
    loop {
        tokio::select! {
            event = station.next_event() => match event {
                Ok(StationEvent::LinkLost { reflector, reason }) => {
                    return format!("the link to {reflector} has ended: {reason}").into();
                }
                Ok(StationEvent::Dialed(command)) => {
                    tell(&command);
                    let followed = station.follow(&command).await;
                    tell(&outcome(followed));
                }
                Ok(event) => tell(&event),
                Err(error) => return error.into(),
            },
            Some(change) = typed.recv() => {
                let changed = match change {
                    LinkChange::To(reflector) => {
                        tell(&linking(&reflector));
                        station.link(&reflector).await
                    }
                    LinkChange::End => {
                        station.unlink().await;
                        Ok(())
                    }
                };
                tell(&outcome(changed.map(|()| station.link_state())));
            }
        }
    }
}

/// The line before a link.
fn linking(reflector: &Reflector) -> String {
    reflector.endpoint().map_or_else(
        || format!("Linking to {reflector}."),
        |endpoint| format!("Linking to {reflector} at {endpoint}."),
    )
}

/// The line after a change of the link.
pub(super) fn outcome(changed: Result<LinkState, NotLinked>) -> String {
    match changed {
        Ok(state) => state.to_string(),
        Err(NotLinked::NoAddress(reflector)) => format!(
            "The address of {reflector} is not known. To link to it, type its address, too, such \
             as link {reflector} 192.0.2.7."
        ),
        Err(NotLinked::NoneNamed) => {
            "No reflector was linked from this computer yet. To link to one, type its name, such \
             as link REF030C."
                .to_owned()
        }
        Err(error) => format!("{error}."),
    }
}
