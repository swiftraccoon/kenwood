//! `watch` against a simulated radio: what it prints, how it ends and whose
//! Ctrl-C it is.

use std::error::Error as StdError;
use std::time::Duration;

use tokio::time::{sleep, timeout};

use super::bench::{Bench, Wire};
use super::*;
use crate::{Command, LoopAction, execute_command};

type TestResult = Result<(), Box<dyn StdError + Send + Sync>>;

const SECOND: Duration = Duration::from_secs(1);

/// By then every `watch` here has long ended, unless it never does.
const LIMIT: Duration = Duration::from_secs(60);

async fn live(bench: &Bench) -> Result<LiveStatus<Wire>, Error> {
    Radio::new(bench.connect()).watch().await
}

/// Follow until `stop` completes. The result has a line for every report.
async fn lines(
    live: &mut LiveStatus<Wire>,
    watch: Watch,
    stop: impl Future<Output = io::Result<()>>,
) -> (Vec<String>, AppResult<()>) {
    let mut lines = Vec::new();
    let following = follow(live, watch, stop, |change| {
        lines.push(match change {
            Ok(event) => event.to_string(),
            Err(error) => format!("error: {error}"),
        });
        Ok(())
    });
    let result = timeout(LIMIT, following).await;
    (lines, result.unwrap_or_else(|late| Err(late.into())))
}

#[tokio::test(start_paused = true)]
async fn the_signal_strength_is_left_out_unless_all_is_asked_for() -> TestResult {
    let open = "Band A squelch: closed -> open";
    let signal = "Band A signal: S0 -> S7";
    let tuned = "Band A frequency: 145.190000 MHz -> 146.520000 MHz";
    for (watch, expected) in [
        (Watch::WithoutSignal, vec![open, tuned]),
        (Watch::All, vec![open, signal, tuned]),
    ] {
        let bench = Bench::new();
        let mut live = live(&bench).await?;
        let operator = async {
            sleep(SECOND).await;
            bench.show("BY 0", "BY 0,1");
            bench.show("SM 0", "SM 0,7");
            sleep(SECOND).await;
            bench.show(
                "FO 0",
                "FO 0,0146520000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00",
            );
            sleep(SECOND).await;
            Ok(())
        };
        let (lines, result) = lines(&mut live, watch, operator).await;
        result?;
        assert_eq!(lines, expected, "{watch:?}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_unreadable_value_is_reported_and_the_rest_goes_on() -> TestResult {
    let bench = Bench::new();
    let mut live = live(&bench).await?;
    let operator = async {
        bench.show("SQ 0", "SQ 0,many");
        sleep(5 * SECOND).await;
        bench.show("BY 0", "BY 0,1");
        sleep(SECOND).await;
        Ok(())
    };
    let (lines, result) = lines(&mut live, Watch::WithoutSignal, operator).await;
    result?;
    assert!(
        matches!(lines.as_slice(), [error, open] if error.starts_with("error: ")
            && open == "Band A squelch: closed -> open"),
        "{lines:?}"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_lost_connection_ends_watch_with_the_reading_that_failed() -> TestResult {
    let bench = Bench::new();
    let mut live = live(&bench).await?;
    bench.unplug();
    let forever = std::future::pending();
    let (lines, result) = lines(&mut live, Watch::WithoutSignal, forever).await;
    let error = result.err().ok_or("a lost connection is no success")?;
    assert_eq!(error.to_string(), "the connection to the radio was lost");
    let cause = error.source().ok_or("the cause is missing")?.to_string();
    assert_eq!(lines, [format!("error: {cause}")]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn watch_ends_when_it_cannot_print_or_listen_for_ctrl_c() -> TestResult {
    let bench = Bench::new();
    let mut live = live(&bench).await?;
    bench.show("BY 0", "BY 0,1");
    let forever = std::future::pending();
    let closed = follow(&mut live, Watch::All, forever, |_change| {
        Err(io::Error::other("the output is closed").into())
    });
    assert!(
        closed
            .await
            .is_err_and(|error| error.to_string() == "the output is closed")
    );

    let deaf = std::future::ready(Err(io::Error::other("no signals")));
    let (_lines, result) = lines(&mut live, Watch::All, deaf).await;
    assert!(result.is_err_and(|error| error.to_string() == "no signals"));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_connection_comes_back_from_watch_ready_for_the_next_command() -> TestResult {
    let bench = Bench::new();
    let cancelled = AtomicBool::new(false);
    let policy = CommandPolicy::GatewayOff(&cancelled);
    let radio = Radio::new(bench.connect());
    let operator = async {
        sleep(SECOND).await;
        cancelled.store(true, Ordering::Relaxed);
        bench.show("BY 0", "BY 0,1");
    };
    let watch = execute_command(radio, Command::Watch(Watch::WithoutSignal), policy);
    let ((radio, watched), ()) = timeout(LIMIT, async { tokio::join!(watch, operator) }).await?;
    assert!(
        watched.is_err_and(|error| error.to_string().contains("cancelled")),
        "a session that ends does so at the next change"
    );

    let (_radio, action) = execute_command(radio, Command::Status, CommandPolicy::Direct).await;
    assert_eq!(action?, LoopAction::Continue);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_status_that_cannot_be_read_starts_no_watch() -> TestResult {
    let bench = Bench::new();
    bench.show("BC", "BC 7,7");
    let radio = Radio::new(bench.connect());
    let watch = Command::Watch(Watch::All);
    let (radio, watched) = execute_command(radio, watch, CommandPolicy::Direct).await;
    assert!(watched.is_err(), "the bands have no such roles");
    let (_radio, action) = execute_command(radio, Command::Identity, CommandPolicy::Direct).await;
    assert_eq!(action?, LoopAction::Continue);
    Ok(())
}

/// Ctrl-C. Whoever waits for it learns of the next press.
struct Keyboard(tokio::sync::watch::Sender<u32>);

impl Keyboard {
    fn new() -> Self {
        Self(tokio::sync::watch::Sender::new(0))
    }

    fn press(&self) {
        self.0.send_modify(|presses| *presses += 1);
    }

    async fn pressed(&self) -> io::Result<()> {
        let mut presses = self.0.subscribe();
        presses.changed().await.map_err(io::Error::other)
    }
}

#[tokio::test(start_paused = true)]
async fn ctrl_c_stops_a_watch_and_otherwise_the_session() -> TestResult {
    let bench = Bench::new();
    let mut live = live(&bench).await?;
    let (keyboard, watching) = (Keyboard::new(), AtomicBool::new(false));
    let cancelled = AtomicBool::new(false);
    let session = async {
        for _ in 0..2 {
            let running = Running::start(&watching);
            let operator = async {
                sleep(SECOND).await;
                keyboard.press();
            };
            let (watched, ()) =
                tokio::join!(lines(&mut live, Watch::All, keyboard.pressed()), operator);
            drop(running);
            watched.1?;
            assert!(
                !cancelled.load(Ordering::Relaxed),
                "the Ctrl-C was for the watch"
            );
        }
        sleep(SECOND).await;
        keyboard.press();
        sleep(SECOND).await;
        TestResult::Ok(())
    };
    let interrupt = interrupt_unless(&watching, || keyboard.pressed());
    let (session, no_error) = crate::mcp::finish_on_interrupt(session, interrupt, &cancelled).await;
    session?;
    assert!(no_error.is_none(), "{no_error:?}");
    assert!(
        cancelled.load(Ordering::Relaxed),
        "without a watch, Ctrl-C is for the session"
    );
    Ok(())
}
