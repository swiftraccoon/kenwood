//! A run of `dstar start` or `dstar probe`, from the first change on the radio
//! to the last one.
//!
//! 1. Link to the reflector, if there is one. When that fails, the radio was
//!    not touched.
//! 2. Make the radio a modem with [`TmD750::start_terminal`].
//! 3. Carry the calls until `stop` is true, or ask the modem what it is.
//! 4. End the calls, close the modem, and end the link.
//! 5. Put the settings of the radio back. This follows every failure after the
//!    settings were changed, and `stop` does not end it.

use std::convert::Infallible;
use std::error::Error;
use std::fmt;
use std::fs;
use std::future;
use std::path::Path;
use std::pin::pin;
use std::time::Duration;

use dstar_gateway::tokio_shell::{AsyncSession, Connector, LinkError, LinkTarget, ShellError};
use dstar_gateway_core::{DisconnectReason, Event, RoutingCallsign, StreamId};
use kenwood_tmd750::radio::readiness::{CLOSE_BUDGET, ControlHost, close_within};
use kenwood_tmd750::settings::{Change, ChangeReport};
use kenwood_tmd750::{Setting, Settings, TmD750, TmD750Error};
use kenwood_transport::{StreamAdapter, Transport};
use mmdvm::dstar::{DstarError, DstarModem, DstarModemConfig};
use mmdvm::probe::{ProbeError, probe_diagnostics};
use mmdvm::{AsyncModem, DstarConfiguration};
use tokio::sync::watch;
use tokio::time::timeout;

use super::calls::{Action, Calls, Part, Route};

/// How long the modem may take to say what it is.
const ANSWER_BUDGET: Duration = Duration::from_secs(2);

/// The values of Menu 651, each with the setting that holds the callsign.
const OWN_CALLSIGNS: [(&str, Setting); 6] = [
    ("Callsign 1", Setting::DvGatewayMyCallsign1),
    ("Callsign 2", Setting::DvGatewayMyCallsign2),
    ("Callsign 3", Setting::DvGatewayMyCallsign3),
    ("Callsign 4", Setting::DvGatewayMyCallsign4),
    ("Callsign 5", Setting::DvGatewayMyCallsign5),
    ("Callsign 6", Setting::DvGatewayMyCallsign6),
];

/// Takes one line at a time for the person at the computer.
pub(super) type Tell<'a> = &'a (dyn Fn(&dyn fmt::Display) + Sync);

/// Becomes true when the person at the computer wants to end the run.
pub(super) type Stop = watch::Receiver<bool>;

/// The station at this computer.
#[derive(Debug)]
pub(super) struct Station {
    /// Its callsign, and whether the modem has an echo.
    pub(super) modem: DstarModemConfig,
    /// The reflector that it links to.
    pub(super) reflector: Option<Reflector>,
}

/// A reflector to link to.
#[derive(Debug)]
pub(super) struct Reflector {
    pub(super) name: RoutingCallsign,
    pub(super) target: LinkTarget,
}

/// Why a run did not do what it was asked for.
#[derive(Debug, thiserror::Error)]
pub(super) enum SessionError {
    /// The radio was not touched.
    #[error("stopped before {0} was linked; nothing was changed")]
    Stopped(RoutingCallsign),
    /// The radio was not touched.
    #[error("{reflector} was not linked, and nothing was changed: {error}")]
    NotLinked {
        reflector: RoutingCallsign,
        #[source]
        error: LinkError,
    },
    /// The radio did not become a modem. The text tells what was changed.
    #[error(transparent)]
    Radio(TmD750Error),
    /// The same, but the settings were put back.
    #[error("the radio did not become a modem: {}", .0.failure())]
    NoModem(TmD750Error),
    #[error("the modem failed: {0}")]
    Modem(#[from] DstarError),
    #[error("the modem did not tell what it is: {0}")]
    Unknown(#[from] ProbeError),
    #[error("the connection to the modem failed: {0}")]
    Connection(#[source] Box<dyn Error + Send + Sync>),
    #[error("the link has ended: {0}")]
    LinkEnded(DisconnectReason),
    #[error("the link has failed: {0}")]
    LinkFailed(#[from] ShellError),
    /// The settings were not put back.
    #[error(
        "the radio was not set back: {error}. It may still be a modem. Set these at the radio: \
         {settings}"
    )]
    NotSetBack {
        error: TmD750Error,
        /// The settings with their old values.
        settings: String,
    },
}

/// A link to a reflector.
pub(super) struct Link {
    session: AsyncSession,
    route: Route,
}

/// Make the radio a modem and carry its calls until `stop` is true, then put
/// its settings back.
///
/// The settings before each of the two changes go into new files in
/// `directory`.
pub(super) async fn start<H>(
    radio: &mut TmD750<H>,
    station: &Station,
    directory: &Path,
    stop: &Stop,
    tell: Tell<'_>,
) -> Result<(), SessionError>
where
    H: ControlHost,
    H::Connection: Unpin,
{
    let mut link = match &station.reflector {
        Some(reflector) => Some(connect(reflector, stop, tell).await?),
        None => None,
    };
    let started = tokio::select! {
        started = turn_on(radio, directory, stop, tell) => started,
        never = drain(&mut link) => match never {},
    };
    let (undo, result) = match started {
        Ok((modem, report)) => {
            let result = talk(modem, station, link.as_mut(), stop, tell).await;
            (report.undo(), result)
        }
        Err(error) => (error.undo(), Err(SessionError::Radio(error))),
    };
    if let Some(link) = &mut link {
        // A link that has ended by itself is an error here, too.
        let _ended = link.session.disconnect().await;
    }
    turn_off(radio, directory, undo, result, tell).await
}

/// Make the radio a modem, tell what it says it is, and put the settings back.
///
/// The settings before each of the two changes go into new files in
/// `directory`.
pub(super) async fn probe<H: ControlHost>(
    radio: &mut TmD750<H>,
    directory: &Path,
    stop: &Stop,
    tell: Tell<'_>,
) -> Result<(), SessionError> {
    let (undo, result) = match turn_on(radio, directory, stop, tell).await {
        Ok((modem, report)) => (report.undo(), ask(modem, tell).await),
        Err(error) => (error.undo(), Err(SessionError::Radio(error))),
    };
    turn_off(radio, directory, undo, result, tell).await
}

/// Wait until the person at the computer wants to end the run.
async fn requested(stop: &Stop) {
    let mut stop = stop.clone();
    if stop.wait_for(|stop| *stop).await.is_err() {
        // Nobody is left who could want it.
        future::pending::<()>().await;
    }
}

/// Link to the reflector.
async fn connect(reflector: &Reflector, stop: &Stop, tell: Tell<'_>) -> Result<Link, SessionError> {
    let Reflector { name, target } = reflector;
    let module = target.reflector_module;
    tell(&format_args!(
        "Linking to {name} module {module} at {}.",
        target.endpoint
    ));
    let linked = tokio::select! {
        biased;
        () = requested(stop) => return Err(SessionError::Stopped(*name)),
        linked = async { Connector::new().connect(target).await } => linked,
    };
    let link = linked.map_err(|error| SessionError::NotLinked {
        reflector: *name,
        error,
    })?;
    if let Some(Err(error)) = &link.login {
        tell(&format_args!(
            "The login for REF reflectors failed: {error}. The reflector may not take your calls."
        ));
    }
    Ok(Link {
        session: link.session,
        route: Route {
            protocol: target.protocol.kind(),
            ends: target.routing(*name),
        },
    })
}

/// Take what the reflector sends and drop it, because the radio is no modem
/// yet. This never returns.
async fn drain(link: &mut Option<Link>) -> Infallible {
    while let Some(link) = link
        && link.session.next_event().await.is_some()
    {}
    // The first event after this tells why the link has ended.
    future::pending().await
}

/// Make the radio a modem. A stop ends this where the radio can be left in
/// order.
async fn turn_on<H: ControlHost>(
    radio: &mut TmD750<H>,
    directory: &Path,
    stop: &Stop,
    tell: Tell<'_>,
) -> Result<(H::Connection, ChangeReport), TmD750Error> {
    tell(&"Making the radio a D-STAR modem. It starts again for this.");
    let handle = radio.stop_handle();
    let mut turning_on = pin!(radio.start_terminal(directory.join("before.d750")));
    let started = tokio::select! {
        biased;
        started = &mut turning_on => started,
        () = requested(stop) => {
            handle.stop();
            turning_on.await
        }
    };
    if let Ok((_modem, report)) = &started {
        if report.changed().is_empty() {
            tell(
                &"Terminal Mode was on already, and it stays on when this ends. To turn it off, \
                  set DV Gateway Mode (Menu 650) to Off at the radio.",
            );
        }
        if settings_before(report).is_some_and(|settings| has_no_callsign(&settings)) {
            tell(
                &"The radio has no callsign for this mode, and does not transmit without one. \
                  Enter yours at the radio in Menu 651.",
            );
        }
    }
    started
}

/// The settings from the backup that was made when the mode was turned on.
fn settings_before(report: &ChangeReport) -> Option<Settings> {
    let file = fs::read(report.backup_file()?).ok()?;
    Settings::from_d750(&file).ok()
}

/// Whether Menu 651 selects an empty callsign, without which the radio does not
/// transmit in Terminal Mode.
pub(super) fn has_no_callsign(settings: &Settings) -> bool {
    let selected = settings.get(Setting::DvGatewayMyCallsign);
    OWN_CALLSIGNS
        .iter()
        .any(|(value, own)| selected == *value && settings.get(*own).as_str().is_empty())
}

/// Put the settings of the radio back, and return how the run went.
async fn turn_off<H: ControlHost>(
    radio: &mut TmD750<H>,
    directory: &Path,
    undo: Vec<Change>,
    result: Result<(), SessionError>,
    tell: Tell<'_>,
) -> Result<(), SessionError> {
    if undo.is_empty() {
        return result;
    }
    if let Err(error) = &result {
        tell(&format_args!("This failed: {error}."));
    }
    tell(
        &"Setting the radio back. It starts again, which takes about half a minute. Ctrl-C does \
          not end this.",
    );
    // A stop that came when the radio had just become a modem is not for this
    // call.
    let _unused = timeout(Duration::ZERO, radio.stop_handle().stopped()).await;
    let settings = undo.iter().map(Change::to_string).collect::<Vec<_>>();
    match radio
        .change_settings(directory.join("between.d750"), undo)
        .await
    {
        Ok(_report) => {
            tell(&"The radio is set as before.");
            result.map_err(|error| match error {
                SessionError::Radio(error) => SessionError::NoModem(error),
                error => error,
            })
        }
        Err(error) => Err(SessionError::NotSetBack {
            error,
            settings: settings.join(", "),
        }),
    }
}

/// Tell the version and the status of the modem, and close the connection.
async fn ask<C: Transport>(mut modem: C, tell: Tell<'_>) -> Result<(), SessionError> {
    let answer = probe_diagnostics(&mut modem, ANSWER_BUDGET).await;
    let closed = close_within(modem, CLOSE_BUDGET).await;
    let answer = answer?;
    tell(&format_args!(
        "The modem is {}, with version {} of the MMDVM protocol.",
        answer.version.description(),
        answer.version.protocol().get()
    ));
    let status = answer.status?;
    tell(&format_args!(
        "It is in the mode {} and has room for {} D-STAR frames.",
        status.mode, status.dstar_space
    ));
    closed.map_err(|error| SessionError::Connection(error.into()))
}

/// Run the modem, carry the calls until `stop` is true, and close the
/// connection.
pub(super) async fn talk<C: Transport + Unpin + 'static>(
    modem: C,
    station: &Station,
    link: Option<&mut Link>,
    stop: &Stop,
    tell: Tell<'_>,
) -> Result<(), SessionError> {
    let modem = AsyncModem::spawn(StreamAdapter::new(modem));
    let configuration = DstarConfiguration::tm_d750_terminal();
    let (modem, result) =
        match DstarModem::initialize(modem, station.modem.clone(), configuration).await {
            Ok(mut modem) => {
                match &station.reflector {
                    Some(Reflector { name, target }) => tell(&format_args!(
                        "The radio is a D-STAR modem, linked to {name} module {}.",
                        target.reflector_module
                    )),
                    None => tell(&"The radio is a D-STAR modem without a reflector."),
                }
                tell(&"Type stop, or press Ctrl-C, to end this.");
                let result = relay(&mut modem, link, stop, tell).await;
                (modem.into_modem(), result)
            }
            Err((modem, error)) => (modem, Err(error.into())),
        };
    let closed = close(modem).await;
    result.and(closed)
}

/// End the modem task and close its connection.
async fn close<C: Transport + Unpin + 'static>(
    modem: AsyncModem<StreamAdapter<C>>,
) -> Result<(), SessionError> {
    let ended = modem.shutdown().await;
    let ended = ended.map_err(|error| SessionError::Connection(error.into()))?;
    let (connection, failure) = match ended.into_transport().shutdown_and_recover().await {
        Ok(connection) => (Some(connection), None),
        Err(error) => {
            let (connection, error) = error.into_parts();
            (connection, Some(error))
        }
    };
    if let Some(connection) = connection {
        let closed = close_within(connection, CLOSE_BUDGET).await;
        closed.map_err(|error| SessionError::Connection(error.into()))?;
    }
    failure.map_or(Ok(()), |error| Err(SessionError::Connection(error.into())))
}

/// Carry calls both ways until `stop` is true, or the modem or the link fails.
///
/// A call that is still running then gets its end.
async fn relay<S: mmdvm::Transport + 'static>(
    modem: &mut DstarModem<S>,
    mut link: Option<&mut Link>,
    stop: &Stop,
    tell: Tell<'_>,
) -> Result<(), SessionError> {
    let mut calls = Calls::new(link.as_ref().map(|link| link.route));
    let result = loop {
        let actions = tokio::select! {
            biased;
            () = requested(stop) => break Ok(()),
            event = next_event(link.as_deref_mut()) => match event {
                Ok(event) => calls.on_reflector(&event),
                Err(error) => break Err(error),
            },
            event = modem.next_event() => match event {
                Ok(Some(event)) => calls.on_radio(&event),
                Ok(None) => continue,
                Err(error) => break Err(error.into()),
            },
        };
        if let Err(error) = carry_out(actions, modem, link.as_deref_mut(), tell).await {
            break Err(error);
        }
    };
    let ended = carry_out(calls.end(), modem, link, tell).await;
    result.and(ended)
}

/// Wait for the next event of the link, or forever without a link.
async fn next_event(link: Option<&mut Link>) -> Result<Event, SessionError> {
    let Some(Link { session, .. }) = link else {
        return future::pending().await;
    };
    match session.next_event().await {
        Some(Event::Disconnected { reason }) => Err(SessionError::LinkEnded(reason)),
        Some(event) => Ok(event),
        None => {
            session.join().await?;
            let reason = session.disconnect_reason();
            Err(reason.map_or(ShellError::SessionClosed.into(), SessionError::LinkEnded))
        }
    }
}

/// Send and tell what `actions` say.
pub(super) async fn carry_out<S: mmdvm::Transport + 'static>(
    actions: Vec<Action>,
    modem: &mut DstarModem<S>,
    mut link: Option<&mut Link>,
    tell: Tell<'_>,
) -> Result<(), SessionError> {
    for action in actions {
        match action {
            Action::Radio(part) => send_to_radio(modem, part).await?,
            Action::Reflector(stream, part) => {
                if let Some(link) = link.as_deref_mut() {
                    send_to_reflector(&mut link.session, stream, part).await?;
                }
            }
            Action::Tell(news) => tell(&news),
        }
    }
    Ok(())
}

/// Send a part of a call to the radio. It is lost when the modem has not taken
/// the last 64 parts yet, which are more than a second of voice.
async fn send_to_radio<S: mmdvm::Transport + 'static>(
    modem: &mut DstarModem<S>,
    part: Part,
) -> Result<(), DstarError> {
    let sent = match part {
        Part::Header(header) => modem.send_header(&header).await,
        Part::Voice(_number, frame) => modem.send_voice(&frame).await,
        Part::End(_number) => modem.send_eot().await,
    };
    match sent {
        Err(DstarError::Shell(mmdvm::ShellError::BufferFull { .. })) => Ok(()),
        sent => sent,
    }
}

/// Send a part of a call to the reflector. It is lost when the link has ended,
/// for which the next event of the link has the reason.
async fn send_to_reflector(
    session: &mut AsyncSession,
    stream: StreamId,
    part: Part,
) -> Result<(), ShellError> {
    let sent = match part {
        Part::Header(header) => session.send_header(header, stream).await,
        Part::Voice(number, frame) => session.send_voice(stream, number, frame).await,
        Part::End(number) => session.send_eot(stream, number).await,
    };
    match sent {
        Err(ShellError::SessionClosed | ShellError::State(_)) => Ok(()),
        sent => sent,
    }
}
