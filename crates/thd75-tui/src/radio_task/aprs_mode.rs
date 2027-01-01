//! APRS: this program is a station, and the radio is its modem.
//!
//! What the radio sends never ends APRS, also when it cannot be read. Only a
//! key, the end of the program and a failed connection do.

use aprs::{AprsFrameHeader, StationEntry};
use aprs_station::{AprsStation, StationConfig, StationEvent};
use ax25_codec::{Ax25Address, DigipeaterPath};
use kenwood_thd75::radio::live_gps::LiveGpsFix;
use kenwood_thd75::types::{TncDataBand, TncMode};
use kenwood_thd75::{Error, KissSession, Radio};
use kenwood_transport::Transport;
use kiss_link::{DataRate, KissLinkError, KissSettings};
use tokio::sync::{mpsc, watch};

use super::stopped;
use crate::app::Message;
use crate::editor::Action;
use crate::event::{CommandRejection, RadioCommand};
use crate::journal::ActionFailure;

/// The program that the packets name: the registered name of the TH-D75, which
/// sends them.
const TOCALL: &str = "APK005";

/// The station with the address `source`.
///
/// It transmits only what a key asks for: it acknowledges, answers and relays
/// nothing by itself. Its packets ask for no digipeater.
pub(super) fn station_of(source: Ax25Address) -> StationConfig {
    let tocall = TOCALL
        .parse()
        .unwrap_or_else(|_| unreachable!("this name has six letters and digits"));
    StationConfig {
        header: Some(AprsFrameHeader::new(
            source,
            tocall,
            DigipeaterPath::empty(),
        )),
        acknowledge: false,
        ..StationConfig::default()
    }
}

/// Run APRS on `band` as the station `source`, until something ends it.
///
/// Returns the radio and what went wrong. The radio takes commands unless
/// [`Radio::cat_recovery_required`] says no.
pub(super) async fn run<T: Transport + 'static>(
    radio: Radio<T>,
    band: TncDataBand,
    source: Ax25Address,
    tx: &mpsc::UnboundedSender<Message>,
    commands: &mut mpsc::Receiver<RadioCommand>,
    stop: &mut watch::Receiver<bool>,
) -> (Radio<T>, Vec<Error>) {
    // The radio sends no position while it is a modem.
    let fix = radio.live_gps_fix();
    let mut kiss = match radio.enter_kiss(band).await {
        Ok(kiss) => kiss,
        Err(failed) => {
            let (mut radio, error) = failed.into_parts();
            // This does nothing if the radio has only refused.
            let Err(second) = radio.recover_cat().await else {
                let _send = tx.send(Message::Status(format!("APRS did not start: {error}")));
                return (radio, Vec::new());
            };
            let _send = tx.send(Message::AprsRecoveryFailed(error.to_string()));
            return (radio, vec![error, second]);
        }
    };
    let speed = KissSettings {
        data_rate: Some(DataRate::Bps1200),
        ..KissSettings::default()
    };
    let before = kiss.tnc_before();
    let _send = tx.send(Message::GpsFix(fix));
    let _send = tx.send(Message::AprsStarted {
        band,
        local: source.clone(),
        own_aprs: (before.mode == TncMode::Aprs).then_some(before.data_band),
    });
    let configured = kiss.configure(&speed).await;
    let mut station = AprsStation::new(kiss, station_of(source));
    let result = match configured {
        Ok(()) => serve(&mut station, band, fix, tx, commands, stop).await,
        Err(error) => Err(error),
    };
    let mut errors: Vec<Error> = result.err().into_iter().map(Error::from).collect();

    let (radio, takes_commands) = match station.into_port().exit().await {
        Ok(radio) => (radio, true),
        Err(failed) => {
            let (mut radio, error) = failed.into_parts();
            // After any other error the radio did not answer on a new connection.
            let can_recover = matches!(error, Error::Kiss(_));
            errors.push(error);
            let recovered = can_recover && radio.recover_cat().await.is_ok();
            (radio, recovered)
        }
    };
    let _send = tx.send(if takes_commands {
        Message::AprsStopped
    } else {
        Message::AprsRecoveryFailed("it did not leave KISS mode".to_owned())
    });
    (radio, errors)
}

/// Do what the keys ask for, and report what the station receives.
async fn serve<T: Transport + 'static>(
    station: &mut AprsStation<KissSession<T>>,
    band: TncDataBand,
    fix: Option<LiveGpsFix>,
    tx: &mpsc::UnboundedSender<Message>,
    commands: &mut mpsc::Receiver<RadioCommand>,
    stop: &mut watch::Receiver<bool>,
) -> Result<(), KissLinkError> {
    loop {
        if *stop.borrow() || tx.is_closed() {
            return Ok(());
        }
        let message = tokio::select! {
            biased;
            () = stopped(stop) => return Ok(()),
            command = commands.recv() => match command {
                None | Some(RadioCommand::ExitAprs) => return Ok(()),
                Some(RadioCommand::Reviewed(action)) => {
                    let result = match &*action {
                        Action::Beacon(beacon) => beacon
                            .send(station, band, fix)
                            .await
                            .map_err(ActionFailure::memory_untouched),
                        _ => Err(ActionFailure::memory_untouched(
                            CommandRejection::AprsActive,
                        )),
                    };
                    Message::Completed { action, result }
                }
                Some(RadioCommand::SendAprsMessage { addressee, text }) => {
                    match station.queue_message(&addressee, &text) {
                        Ok(message_id) => Message::AprsMessageQueued {
                            addressee,
                            text,
                            message_id,
                        },
                        Err(error) => {
                            Message::Status(format!("Message to {addressee}: not sent ({error})"))
                        }
                    }
                }
                Some(command) => Message::CommandRejected {
                    command,
                    reason: CommandRejection::AprsActive,
                },
            },
            event = station.next_event() => {
                let event = event?;
                let sender = sender(station, &event).map(Box::new);
                Message::AprsEvent {
                    event: Box::new(event),
                    sender,
                }
            }
        };
        let _send = tx.send(message);
    }
}

/// What is known about the station that sent this packet, if the packet can be
/// read.
fn sender<T: Transport + 'static>(
    station: &AprsStation<KissSession<T>>,
    event: &StationEvent,
) -> Option<StationEntry> {
    let StationEvent::PacketReceived {
        packet,
        data: Ok(_),
    } = event
    else {
        return None;
    };
    station.stations().get(&packet.header.source).cloned()
}
