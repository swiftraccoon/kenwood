//! A scripted radio that refuses commands, leaves them without an answer, or
//! loses its connection.

use super::*;
use crate::dstar::Failure;
use cli_console::Layout;
use cli_console::accessibility::check_output;
use kenwood_thd75::types::{OperatingMode, StepSize};
use kenwood_transport::{Lent, Loan, MockTransport, TransportError, lend};

type Tested<T> = Result<T, Failure>;

/// `enter_if_tap` on a radio that shows both bands, and has FM on 145 MHz in
/// steps of 10 kHz in Band B.
const ENTER: [&str; 20] = [
    "VM 1 > VM 1,0",
    "BC > BC 0",
    "DL > DL 0",
    "IO > IO 0",
    "SQ 1 > SQ 1,2",
    "MD 1 > MD 1,0",
    "FQ 1 > FQ 1,0145000000",
    "SF 1 > SF 1,4",
    "BC 1",
    "BC > BC 1",
    "DL 1",
    "DL > DL 1",
    "SF 1,0",
    "SF 1 > SF 1,0",
    "MD 1,4",
    "MD 1 > MD 1,4",
    "SQ 1,0",
    "SQ 1 > SQ 1,0",
    "IO 1",
    "IO > IO 1",
];

/// What `retune_if_tap` reads before the first step.
const AT_145_000: [&str; 4] = [
    "FQ 1 > FQ 1,0145000000",
    "SF 1 > SF 1,0",
    "VM 1 > VM 1,0",
    "BC > BC 1",
];
const AT_145_005: [&str; 4] = [
    "FQ 1 > FQ 1,0145005000",
    "SF 1 > SF 1,0",
    "VM 1 > VM 1,0",
    "BC > BC 1",
];

const IF_OFF: [&str; 2] = ["IO 0", "IO > IO 0"];
const IF_ON: [&str; 2] = ["IO 1", "IO > IO 1"];

/// `restore_if_tap` for the radio of `ENTER`, up to the frequency.
const RESTORE_TUNING: [&str; 5] = [
    "IO 0",
    "IO > IO 0",
    "SF 1,4",
    "SF 1 > SF 1,4",
    "FQ 1 > FQ 1,0145000000",
];
const RESTORE_SQUELCH: [&str; 2] = ["SQ 1,2", "SQ 1 > SQ 1,2"];
const REFUSE_SQUELCH: [&str; 2] = ["SQ 1,2 > ?", "SQ 1 > SQ 1,0"];
const RESTORE_REST: [&str; 6] = [
    "MD 1,0",
    "MD 1 > MD 1,0",
    "DL 0",
    "DL > DL 0",
    "BC 0",
    "BC > BC 0",
];

/// What makes the radio answer again after a missing answer.
const RECOVERY: [&str; 1] = ["ID > ID TH-D75"];

/// Return a radio that gets these commands and answers, such as `BC > BC 1`.
///
/// `BC 1` alone is a setting, which the radio confirms with the same words.
fn script(parts: &[&[&str]]) -> MockTransport {
    let mut radio = MockTransport::new();
    radio.pend_when_empty();
    add(&mut radio, parts);
    radio
}

fn add(radio: &mut MockTransport, parts: &[&[&str]]) {
    for exchange in parts.iter().copied().flatten() {
        let (command, answer) = exchange.split_once(" > ").unwrap_or((exchange, exchange));
        radio.expect(
            format!("{command}\r").into_bytes(),
            format!("{answer}\r").into_bytes(),
        );
    }
}

fn config() -> Tested<IfTapConfig> {
    Ok(IfTapConfig::new(OperatingMode::Usb)?.with_step(StepSize::Hz5000))
}

/// The frequency of `ENTER`.
fn before() -> Tested<ListenerFrequency> {
    Ok("145".parse()?)
}

/// A radio that sends its IF.
struct Listening {
    radio: Radio<Lent<MockTransport>>,
    saved: IfTapSavedState,
    script: Loan<MockTransport>,
}

impl Listening {
    async fn new(script: MockTransport) -> Tested<Self> {
        let (connection, script) = lend(script);
        let mut radio = Radio::new(connection);
        let saved = radio.enter_if_tap(config()?).await?.into_saved_state();
        Ok(Self {
            radio,
            saved,
            script,
        })
    }

    /// Do the command `tune`, for which the program must send exactly the
    /// script.
    async fn tune(mut self, target: &str) -> Tested<Result<ListenerFrequency, String>> {
        let result = tune(&mut self.radio, &self.saved, before()?, target.parse()?).await;
        self.script.recall().await.assert_complete();
        Ok(result)
    }

    /// Set the radio back, for which the program must send exactly the script.
    ///
    /// Return the warnings, which a screen reader can speak.
    async fn set_back(mut self) -> Tested<Vec<String>> {
        let warnings = set_back(&mut self.radio, &self.saved).await;
        for warning in &warnings {
            check_output(&Layout::Ascii.render(warning, None).join("\n"))?;
        }
        let script = self.script.recall().await;
        script.assert_complete();
        script.assert_reopen_script_complete();
        Ok(warnings)
    }
}

#[tokio::test(start_paused = true)]
async fn a_tune_that_stops_on_the_way_goes_back_to_the_if() -> Tested<()> {
    let radio = script(&[
        &ENTER,
        &AT_145_000,
        &IF_OFF,
        &["UP", "FQ 1 > FQ 1,0145005000", "UP > N"],
        &AT_145_005,
        &IF_OFF,
        &["DW", "FQ 1 > FQ 1,0145000000"],
        &IF_ON,
    ]);
    let present = Listening::new(radio).await?.tune("145.010").await?;
    assert_eq!(present, Ok(before()?));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_tune_without_an_answer_goes_back_after_a_recovery() -> Tested<()> {
    let mut radio = script(&[&ENTER, &AT_145_000, &IF_OFF]);
    // The radio takes the step, but nobody hears of it.
    radio.expect_hang(b"UP\r");
    add(
        &mut radio,
        &[
            &RECOVERY,
            &AT_145_005,
            &IF_OFF,
            &["DW", "FQ 1 > FQ 1,0145000000"],
            &IF_ON,
        ],
    );
    let present = Listening::new(radio).await?.tune("145.010").await?;
    assert_eq!(present, Ok(before()?));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_cannot_go_back_ends_the_session() -> Tested<()> {
    let radio = script(&[
        &ENTER,
        &AT_145_000,
        &IF_OFF,
        &["UP", "FQ 1 > FQ 1,0145005000", "UP > N"],
        &AT_145_005,
        &IF_OFF,
        &["DW > N"],
    ]);
    let ended = Listening::new(radio).await?.tune("145.010").await?;
    assert_eq!(
        ended,
        Err(
            "could not go back to 145.0 megahertz: the radio refuses the command DW in its \
             present mode."
                .to_owned()
        )
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_tune_that_is_refused_at_the_start_changes_nothing() -> Tested<()> {
    // Too far away: the radio is read again, and keeps its frequency and the IF.
    let radio = script(&[
        &ENTER,
        &["FQ 1 > FQ 1,0145000000", "SF 1 > SF 1,0"],
        &AT_145_000,
        &IF_ON,
    ]);
    let present = Listening::new(radio).await?.tune("151").await?;
    assert_eq!(present, Ok(before()?), "too far away");

    // Somebody has selected a memory channel, and can go back to the VFO.
    let radio = script(&[
        &ENTER,
        &["FQ 1 > FQ 1,0145000000", "SF 1 > SF 1,0", "VM 1 > VM 1,1"],
    ]);
    let present = Listening::new(radio).await?.tune("145.010").await?;
    assert_eq!(present, Ok(before()?), "a memory channel");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_setting_that_is_not_restored_is_named_with_the_cause() -> Tested<()> {
    let radio = script(&[&ENTER, &RESTORE_TUNING, &REFUSE_SQUELCH, &RESTORE_REST]);
    assert_eq!(
        Listening::new(radio).await?.set_back().await?,
        [
            "Warning: could not restore squelch level of Band B: the radio does not know the \
          command SQ or its value. Select Band B, press F, then MONI, choose 2, and press ENT."
        ]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_missing_answer_does_not_leave_the_radio_as_it_is() -> Tested<()> {
    let mut radio = script(&[&ENTER, &IF_OFF]);
    radio.expect_hang(b"SF 1,4\r");
    add(
        &mut radio,
        &[&RECOVERY, &RESTORE_TUNING, &RESTORE_SQUELCH, &RESTORE_REST],
    );
    let warnings = Listening::new(radio).await?.set_back().await?;
    assert!(warnings.is_empty(), "{warnings:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn after_a_lost_connection_every_old_value_can_be_set_by_hand() -> Tested<()> {
    const LEFT_OUT: [&str; 6] = [
        "Warning: also not restored: step of Band B. Select Band B, press VFO, F, then PF2, \
         choose 10.0 kilohertz, and press A/B.",
        "Warning: also not restored: frequency of Band B. Select Band B, press VFO, then ENT, \
         and enter 145.000 megahertz.",
        "Warning: also not restored: squelch level of Band B. Select Band B, press F, then MONI, \
         choose 2, and press ENT.",
        "Warning: also not restored: mode of Band B. Select Band B, and press MODE until the \
         display shows FM.",
        "Warning: also not restored: display of one band or both. Press F, then A/B, until both \
         bands are shown.",
        "Warning: also not restored: active band. Press A/B until Band A is selected.",
    ];
    // The connection ends with the first command, and does not come back.
    let mut radio = script(&[&ENTER]);
    radio.expect_eof(b"IO 0\r");
    radio.expect_eof(b"ID\r");
    radio.expect_reopen(Err(TransportError::NotFound));
    let warnings = Listening::new(radio).await?.set_back().await?;
    let (first, others) = warnings.split_first().ok_or("no warning")?;
    assert!(
        first.starts_with("Warning: could not restore received sound on the USB audio output: ")
            && first.ends_with(". Set Menu 102 to AF."),
        "{first}"
    );
    assert_eq!(others, LEFT_OUT);

    // It has ended before. The first warning says so, and not only that the
    // library sends no more commands.
    let mut radio = script(&[&ENTER]);
    radio.expect_eof(b"FQ 1\r");
    radio.expect_eof(b"ID\r");
    radio.expect_reopen(Err(TransportError::NotFound));
    let mut listening = Listening::new(radio).await?;
    let frequency = "145.010".parse()?;
    let tuned = retune(&mut listening.radio, &listening.saved, frequency).await;
    assert!(tuned.is_err(), "the connection has ended");
    let warnings = listening.set_back().await?;
    let (first, others) = warnings.split_first().ok_or("no warning")?;
    assert!(first.contains("not after a reconnect either"), "{first}");
    assert_eq!(others, LEFT_OUT);
    Ok(())
}

/// Let `session` run with this radio, to which the program must send exactly
/// the script.
fn run_with<S>(
    script: MockTransport,
    session: impl FnOnce(&Runtime, &mut EndSignals) -> Result<S, String>,
) -> Tested<Result<S, String>> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()?;
    let (connection, script) = lend(script);
    let mut radio = Radio::new(connection);
    let result = run(&rt, &mut radio, config()?, |_radio, _saved, signals| {
        session(&rt, signals)
    });
    rt.block_on(script.recall()).assert_complete();
    Ok(result)
}

#[test]
fn a_session_fails_if_the_radio_is_not_as_before() -> Tested<()> {
    let refusing = || script(&[&ENTER, &RESTORE_TUNING, &REFUSE_SQUELCH, &RESTORE_REST]);
    let after_quit = run_with(refusing(), |_rt, _signals| Ok(()))?;
    assert_eq!(after_quit, Err(output::not_restored().to_owned()));

    let after_an_error = run_with(refusing(), |_rt, _signals| {
        Err::<(), _>("no sound.".to_owned())
    })?;
    assert_eq!(
        after_an_error,
        Err(format!("no sound.\nError: {}", output::not_restored())),
        "the first error comes first"
    );
    Ok(())
}

#[test]
fn a_session_leaves_the_radio_as_before() -> Tested<()> {
    let radio = script(&[&ENTER, &RESTORE_TUNING, &RESTORE_SQUELCH, &RESTORE_REST]);
    assert_eq!(run_with(radio, |_rt, _signals| Ok(()))?, Ok(()));
    Ok(())
}

/// Nothing else would set the radio back afterwards.
#[cfg(unix)]
#[test]
fn a_signal_ends_the_wait_for_a_line_and_the_radio_is_as_before() -> Tested<()> {
    use cli_console::Signal;
    use cli_console::testing::raise;

    use crate::input::{self, Input};

    for signal in [Signal::Hangup, Signal::Interrupt, Signal::Terminate] {
        let radio = script(&[&ENTER, &RESTORE_TUNING, &RESTORE_SQUELCH, &RESTORE_REST]);
        let ended = run_with(radio, |rt, signals| {
            raise(signal).map_err(|error| error.to_string())?;
            rt.block_on(input::next(std::future::pending(), signals))
        })?;
        assert!(matches!(ended, Ok(Input::End(_))), "{signal}: {ended:?}");
    }
    Ok(())
}

#[test]
fn a_start_without_an_answer_is_undone() -> Tested<()> {
    let (settings, changes) = ENTER.split_at(8);
    assert_eq!(changes.first(), Some(&"BC 1"), "the first change");
    let mut radio = script(&[settings]);
    radio.expect_hang(b"BC 1\r");
    add(
        &mut radio,
        &[&RECOVERY, &RESTORE_TUNING, &RESTORE_SQUELCH, &RESTORE_REST],
    );
    let mut called = false;
    let result = run_with(radio, |_rt, _signals| {
        called = true;
        Ok(())
    })?;
    assert!(!called, "there is no session without the IF");
    assert_eq!(
        result,
        Err(
            "configuring the radio for listening: the IF output could not be selected: the radio \
             did not answer within 5s"
                .to_owned()
        )
    );
    Ok(())
}
