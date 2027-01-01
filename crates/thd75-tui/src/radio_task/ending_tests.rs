//! What the radio task leaves at the radio, and what it refuses meanwhile.

use super::dashboard_tests::{Script, dashboard_poll, expect_commands_again, expect_kiss_mode};
use super::*;
use kenwood_transport::MockTransport;
use tokio::time::Instant;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What the user does after a message.
enum Press {
    Nothing,
    Command(RadioCommand),
    /// End the program after this time.
    Quit(Duration),
}

/// A session, seen from the screen.
struct Session {
    completion: WorkerCompletion,
    messages: Vec<Message>,
    /// From the end of the program to the end of the task.
    ending: Duration,
}

/// Run the task with `radio`, until `press` ends it. A lost radio is found by
/// `replace`.
async fn session<Fut>(
    radio: &Script,
    mut press: impl FnMut(&Message) -> Press,
    replace: impl FnMut(
        Endpoint,
        SerialInformation,
        mpsc::UnboundedSender<Message>,
        watch::Receiver<bool>,
    ) -> Fut
    + Send,
) -> Result<Session, Box<dyn std::error::Error>>
where
    Fut: Future<Output = Found<Script>> + Send,
{
    let (tx, mut received) = mpsc::unbounded_channel();
    let (requests, commands) = mpsc::channel(4);
    let (stop, stopped) = watch::channel(false);
    let (stage, _current) = watch::channel(Stage::Commands);
    let inputs = WorkerInputs {
        endpoint: endpoint(),
        serial: identity()?,
        tx,
        commands,
        stop: stopped,
        stage,
    };
    let task = run_radio(ObservedRadio::new(radio.clone()), inputs, replace);
    let screen = async {
        let mut messages = Vec::new();
        let mut ended = Instant::now();
        while let Some(message) = received.recv().await {
            match press(&message) {
                Press::Nothing => {}
                Press::Command(command) => requests.try_send(command)?,
                Press::Quit(delay) => {
                    tokio::time::sleep(delay).await;
                    let _previous = stop.send_replace(true);
                    ended = Instant::now();
                }
            }
            messages.push(message);
        }
        Ok::<_, mpsc::error::TrySendError<RadioCommand>>((messages, ended.elapsed()))
    };
    let both = async { tokio::join!(Box::pin(task), screen) };
    let (completion, screen) = tokio::time::timeout(Duration::from_mins(2), both).await?;
    let (messages, ending) = screen?;
    Ok(Session {
        completion,
        messages,
        ending,
    })
}

fn endpoint() -> Endpoint {
    Endpoint::BluetoothSerial("fixture".to_owned())
}

fn identity() -> Result<SerialInformation, Box<dyn std::error::Error>> {
    Ok(SerialInformation::new(
        kenwood_thd75::SerialNumber::new("SYN00001")?,
        kenwood_thd75::ModelCode::new("K01")?,
    ))
}

/// The task with a scripted radio, which is not found again after a loss.
pub(crate) fn scripted_worker(
    radio: &Script,
    tx: mpsc::UnboundedSender<Message>,
    commands: mpsc::Receiver<RadioCommand>,
) -> Result<RadioWorker, Box<dyn std::error::Error>> {
    let serial = identity()?;
    let radio = ObservedRadio::new(radio.clone());
    Ok(RadioWorker::spawn(|stop, stage| {
        let inputs = WorkerInputs {
            endpoint: endpoint(),
            serial,
            tx,
            commands,
            stop,
            stage,
        };
        run_radio(radio, inputs, not_found)
    }))
}

/// What the task asks on each connection until it has read all values once.
/// With this firmware these are the ones of the dashboard.
fn expect_start(mock: &mut MockTransport) {
    mock.pend_when_empty();
    mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    mock.expect(b"TY\r", b"TY K,2\r");
    dashboard_poll(mock);
    mock.expect(b"SM 0\r", b"SM 0,0003\r");
}

/// A radio that is lost at once.
fn lost_radio() -> Script {
    let mut mock = MockTransport::new();
    mock.expect_eof(b"FV\r");
    Script::new(mock)
}

/// A search that ends without the radio.
fn not_found(
    _endpoint: Endpoint,
    _serial: SerialInformation,
    _tx: mpsc::UnboundedSender<Message>,
    _stop: watch::Receiver<bool>,
) -> std::future::Ready<Found<Script>> {
    std::future::ready(Ok(None))
}

/// The TH-D75 goes on with auto-information after the connection is closed.
#[tokio::test(start_paused = true)]
async fn the_reports_are_off_after_the_end() -> TestResult {
    let mut mock = MockTransport::new();
    expect_start(&mut mock);
    mock.expect(b"AI 0\r", b"AI 0\r");
    let radio = Script::new(mock);
    let quit = |message: &Message| match message {
        Message::RadioUpdate(_) => Press::Quit(Duration::ZERO),
        _ => Press::Nothing,
    };
    let ended = session(&radio, quit, not_found).await?;
    assert!(ended.completion.is_clean(), "{}", ended.completion);
    radio.assert_complete().await;

    let mut mock = MockTransport::new();
    expect_start(&mut mock);
    expect_kiss_mode(&mut mock);
    mock.expect(b"\xC0\x06\x00\xC0", b"");
    expect_commands_again(&mut mock);
    mock.expect(b"AI 0\r", b"AI 0\r");
    let radio = Script::new(mock);
    let source = Ax25Address::new("N0CALL", 7)?;
    let quit_in_aprs = |message: &Message| match message {
        Message::RadioUpdate(_) => Press::Command(RadioCommand::EnterAprs {
            band: TncDataBand::A,
            source: source.clone(),
        }),
        Message::AprsStarted { .. } => Press::Quit(Duration::ZERO),
        _ => Press::Nothing,
    };
    let ended = session(&radio, quit_in_aprs, not_found).await?;
    assert!(ended.completion.is_clean(), "{}", ended.completion);
    radio.assert_complete().await;
    Ok(())
}

/// The radio stops answering while the user ends the program.
#[tokio::test(start_paused = true)]
async fn a_silent_radio_is_asked_once_more_at_the_end() -> TestResult {
    for answers in [true, false] {
        let mut mock = MockTransport::new();
        expect_start(&mut mock);
        mock.expect_hang(b"FQ 0\r");
        if answers {
            mock.expect(b"ID\r", b"ID TH-D75\r");
            mock.expect(b"AI 0\r", b"AI 0\r");
        } else {
            mock.expect_any_write();
        }
        let radio = Script::new(mock);
        let quit = |message: &Message| match message {
            Message::RadioUpdate(_) => Press::Quit(Duration::from_secs(1)),
            _ => Press::Nothing,
        };
        let ended = session(&radio, quit, not_found).await?;
        assert_eq!(ended.completion.is_clean(), answers, "{}", ended.completion);
        // The command that waits has 5 seconds, and so has the last question.
        assert!(ended.ending < Duration::from_secs(12), "{:?}", ended.ending);
        radio.assert_complete().await;
    }
    Ok(())
}

/// The radio can have turned them on although its answer cannot be read.
#[tokio::test]
async fn a_failed_start_leaves_no_reports_on() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    mock.expect(b"AI 1\r", b"N\r");
    mock.expect(b"AI 0\r", b"AI 0\r");
    let radio = Script::new(mock);
    let started = connect("some-port", &endpoint(), radio.clone()).await;
    let Err(failure) = started else {
        return Err("a session without reports began".into());
    };
    assert_eq!(
        failure.to_string(),
        "The radio did not turn auto-information on: \
         the radio refuses the command AI in its present mode"
    );
    radio.assert_complete().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn commands_are_refused_while_the_radio_is_searched() -> TestResult {
    let radio = lost_radio();
    let searching = Arc::new(tokio::sync::Notify::new());
    let refused = Arc::clone(&searching);
    let press = |message: &Message| match message {
        Message::Disconnected => Press::Command(RadioCommand::SetVox(true)),
        Message::CommandRejected { .. } => {
            refused.notify_one();
            Press::Nothing
        }
        _ => Press::Nothing,
    };
    let ended = session(&radio, press, |_endpoint, _serial, _tx, _stop| {
        let searching = Arc::clone(&searching);
        async move {
            searching.notified().await;
            Ok(None)
        }
    })
    .await?;
    let refusal = ended.messages.iter().find_map(|message| match message {
        Message::CommandRejected { reason, .. } => Some(*reason),
        _ => None,
    });
    assert_eq!(refusal, Some(CommandRejection::NoConnection), "the reason");
    assert!(
        matches!(ended.completion.reports, Some(ReportsOn::RadioLost)),
        "{}",
        ended.completion
    );
    radio.assert_complete().await;
    Ok(())
}

/// The radio is found before the task has looked at its commands.
#[tokio::test]
async fn a_radio_found_at_once_gets_no_command_from_before() -> TestResult {
    let (tx, mut received) = mpsc::unbounded_channel();
    let (requests, mut commands) = mpsc::channel(4);
    for enabled in [true, false] {
        requests.try_send(RadioCommand::SetVox(enabled))?;
    }
    let search = std::future::ready("the radio");
    let found = refuse_during(search, &mut commands, &tx).await;
    assert_eq!(found, "the radio", "the result of the search");
    assert!(commands.is_empty(), "the radio gets them now");
    let mut refused = 0;
    while let Ok(message) = received.try_recv() {
        let reason = match message {
            Message::CommandRejected { reason, .. } => reason,
            other => return Err(format!("{other:?}").into()),
        };
        assert_eq!(reason, CommandRejection::NoConnection, "the reason");
        refused += 1;
    }
    assert_eq!(refused, 2, "the user hears of every command");
    Ok(())
}

/// The user ends the program while the search opens a port.
#[tokio::test]
async fn a_radio_found_at_the_end_gets_only_the_end_of_its_reports() -> TestResult {
    let cases: [(&[u8], bool); 2] = [(b"AE SYN00001,K01\r", true), (b"AE SYN00002,K01\r", false)];
    for (answer, is_same) in cases {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", answer);
        if is_same {
            mock.expect(b"AI 0\r", b"AI 0\r");
        }
        let radio = Script::new(mock);
        let (stop, mut stopped) = watch::channel(false);
        let (tx, mut received) = mpsc::unbounded_channel();
        let (port, stop) = (radio.clone(), Arc::new(stop));
        let found = search(
            &endpoint(),
            &identity()?,
            &tx,
            &mut stopped,
            |endpoint| Ok(vec![endpoint]),
            move |_endpoint| {
                let _previous = stop.send_replace(true);
                Ok(("some-port".to_owned(), port.clone()))
            },
        )
        .await
        .map_err(|failure| failure.to_string())?;
        assert_eq!(found.is_some(), is_same, "whether it is used");
        if let Some((_path, found)) = found {
            let completion = leave(found.radio, Stage::Commands, Vec::new()).await;
            assert!(completion.is_clean(), "{completion}");
        }
        let mut says_another = false;
        while let Ok(message) = received.try_recv() {
            says_another |=
                matches!(&message, Message::Status(text) if text.starts_with("Another radio"));
        }
        assert_eq!(says_another, !is_same, "what the screen says");
        radio.assert_complete().await;
    }
    Ok(())
}
