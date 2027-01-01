//! Ends of a session, with a scripted radio and a terminal in memory.

use std::convert::Infallible;
use std::future::pending;

use ax25_codec::Ax25Address;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kenwood_thd75::memory::MemoryImage;
use kenwood_thd75::protocol::programming::TOTAL_SIZE;
use kenwood_thd75::types::TncDataBand;
use kenwood_transport::MockTransport;
use ratatui::backend::TestBackend;
use ratatui::buffer::Cell;
use tokio::sync::mpsc;
use tokio::time::error::Elapsed;
use tokio::time::{sleep, timeout};

use super::*;
use crate::app::McpState;
use crate::event::RadioCommand;
use crate::radio_task::dashboard_tests::{Script, expect_commands_again, expect_kiss_mode};
use crate::radio_task::ending::Stage;
use crate::radio_task::ending_tests::scripted_worker;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SECOND: Duration = Duration::from_secs(1);

fn terminal(_events: &mut EventHandler) -> Result<Terminal<TestBackend>, RunFailure> {
    Terminal::new(TestBackend::new(80, 24)).map_err(|never: Infallible| match never {})
}

/// What a terminal shows, without the spaces between the words.
fn shown(terminal: &Terminal<TestBackend>) -> String {
    let cells = terminal.backend().buffer().content();
    let text: String = cells.iter().map(Cell::symbol).collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The signals of a test, each this time after the one before.
fn signals<const COUNT: usize>(
    each: [(Duration, Signal); COUNT],
) -> mpsc::UnboundedReceiver<Signal> {
    let (sender, receiver) = mpsc::unbounded_channel();
    let _task = tokio::spawn(async move {
        for (delay, signal) in each {
            sleep(delay).await;
            let _sent = sender.send(signal);
        }
        // An end of the channel would be another signal.
        pending::<()>().await;
    });
    receiver
}

async fn next(signals: &mut mpsc::UnboundedReceiver<Signal>) -> Signal {
    match signals.recv().await {
        Some(signal) => signal,
        None => pending().await,
    }
}

/// Wait for an end, but not longer than any of these sessions needs. The clock
/// of the tests runs ahead, so a session without an end would never stop.
async fn in_time<T>(end: impl Future<Output = T>) -> Result<T, Elapsed> {
    timeout(Duration::from_mins(15), end).await
}

fn app() -> App {
    let mut app = App::new("script".to_owned(), None);
    app.connected = true;
    app
}

fn press_q(events: &EventHandler) -> TestResult {
    let key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
    Ok(events.sender().send(Message::Key(key))?)
}

/// A radio in KISS mode for APRS, which the program has to end.
fn aprs_radio() -> Script {
    let mut mock = MockTransport::new();
    mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    mock.expect(b"TY\r", b"TY K,2\r");
    expect_kiss_mode(&mut mock);
    mock.expect(b"\xC0\x06\x00\xC0", b"");
    expect_commands_again(&mut mock);
    mock.expect(b"AI 0\r", b"AI 0\r");
    Script::new(mock)
}

fn start_aprs() -> Result<RadioCommand, Box<dyn std::error::Error>> {
    Ok(RadioCommand::EnterAprs {
        band: TncDataBand::A,
        source: Ax25Address::new("N0CALL", 7)?,
    })
}

#[tokio::test(start_paused = true)]
async fn a_signal_ends_the_session_like_q() -> TestResult {
    for signal in [Signal::Terminate, Signal::Interrupt, Signal::Hangup] {
        let radio = aprs_radio();
        let (mut events, commands) = EventHandler::new();
        events.command_sender().send(start_aprs()?)?;
        let worker = scripted_worker(&radio, events.sender(), commands)?;
        // The second one comes while the program ends.
        let mut received = signals([
            (3 * SECOND, signal),
            (Duration::from_millis(1), Signal::Interrupt),
        ]);
        let ended = in_time(run(
            &mut app(),
            &mut events,
            Some(worker),
            terminal,
            &mut async || next(&mut received).await,
        ))
        .await?;
        assert_eq!(ended.signal, Some(signal), "what ended it");
        assert!(ended.failure.is_empty(), "{}", ended.failure);
        radio.assert_complete().await;
    }
    Ok(())
}

/// It came while the program connected to the radio.
#[tokio::test(start_paused = true)]
async fn a_signal_from_before_opens_no_screen() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"AI 0\r", b"AI 0\r");
    let radio = Script::new(mock);
    let (mut events, commands) = EventHandler::new();
    let worker = scripted_worker(&radio, events.sender(), commands)?;
    let mut is_open = false;
    let open = |events: &mut EventHandler| {
        is_open = true;
        terminal(events)
    };
    let mut once = Some(Signal::Interrupt);
    let signals = &mut async || match once.take() {
        Some(signal) => signal,
        None => pending().await,
    };
    let ended = in_time(run(&mut app(), &mut events, Some(worker), open, signals)).await?;
    assert!(!is_open, "the screen flashed");
    assert_eq!(ended.signal, Some(Signal::Interrupt), "what ended it");
    assert!(ended.failure.is_empty(), "{}", ended.failure);
    radio.assert_complete().await;
    Ok(())
}

/// Nobody can read the screen any more, and no key comes.
#[tokio::test(start_paused = true)]
async fn a_lost_terminal_does_not_keep_the_radio_in_kiss_mode() -> TestResult {
    let radio = aprs_radio();
    let (mut events, commands) = EventHandler::new();
    events.command_sender().send(start_aprs()?)?;
    let worker = scripted_worker(&radio, events.sender(), commands)?;
    let sender = events.sender();
    let _keyboard = tokio::spawn(async move {
        sleep(3 * SECOND).await;
        let error = std::io::Error::other("no terminal");
        let _sent = sender.send(Message::TerminalFailure(error));
    });
    let ended = in_time(run(
        &mut app(),
        &mut events,
        Some(worker),
        terminal,
        &mut pending,
    ))
    .await?;
    assert_eq!(ended.failure.to_string(), "The screen failed: no terminal");
    radio.assert_complete().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_task_that_hangs_is_given_up() -> TestResult {
    let cases = [
        (Stage::Kiss, 1, "Start thd75-repl once: it ends KISS mode."),
        (
            Stage::Programming,
            10,
            "If its display shows PROG MCP, switch it off and on.",
        ),
        (Stage::Commands, 1, "start this program once more"),
    ];
    for (stage, minutes, advice) in cases {
        let worker = RadioWorker::spawn(|_stop, current| async move {
            let _previous = current.send_replace(stage);
            pending().await
        });
        let (mut events, _commands) = EventHandler::new();
        press_q(&events)?;
        let began = Instant::now();
        let ended = in_time(run(
            &mut app(),
            &mut events,
            Some(worker),
            terminal,
            &mut pending,
        ))
        .await?;
        let time = began.elapsed().as_secs();
        assert_eq!(time, minutes * 60, "the time in seconds");
        let text = ended.failure.to_string();
        for part in ["The radio did not answer, so", advice, "auto-information"] {
            assert!(text.contains(part), "{part:?} is missing in {text}");
        }
    }
    Ok(())
}

/// The change of all channels by Bluetooth takes minutes, in which no message
/// comes.
#[tokio::test(start_paused = true)]
async fn the_end_waits_for_programming_mode_and_tells_why() -> TestResult {
    let image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    let reading = McpState::Reading {
        page: 4,
        total: 1955,
        start: None,
        cached: None,
    };
    let loaded = McpState::Loaded {
        image,
        requires_refresh: false,
    };
    for (memory, seconds, reason) in [
        (
            reading,
            6,
            "The reading of the memory ends after this page.",
        ),
        (loaded, 300, "The radio still changes its memory."),
    ] {
        let worker = RadioWorker::spawn(move |_stop, stage| async move {
            let _previous = stage.send_replace(Stage::Programming);
            sleep(seconds * SECOND).await;
            WorkerCompletion::default()
        });
        let (mut events, _commands) = EventHandler::new();
        let mut app = app();
        app.mcp = memory;
        let mut screen = Terminal::new(TestBackend::new(80, 24))?;
        let mut ended = Ended::default();
        in_time(finish(
            &mut app,
            &mut events,
            worker,
            Some(&mut screen),
            &mut pending,
            &mut ended,
        ))
        .await?;
        assert!(ended.failure.is_empty(), "{}", ended.failure);
        let picture = shown(&screen);
        for part in [
            reason,
            "Leave the radio switched on.",
            "The program then ends by itself.",
            "If it hears nothing of the radio for ten minutes, it ends without it.",
        ] {
            assert!(picture.contains(part), "{part:?} is missing: {picture}");
        }
    }
    Ok(())
}
