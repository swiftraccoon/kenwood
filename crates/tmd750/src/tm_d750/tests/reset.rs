//! A reset in one call.

use super::*;
use crate::error::{CommandName, ProtocolError};
use crate::memory::MemoryPart;
use crate::radio::readiness::ReadinessError;
use crate::types::DvGatewayMode;

/// What the radio heard, without the pages.
fn commands(radio: &TmD750<Computer>) -> Vec<String> {
    let is_page = |line: &String| line.starts_with("R ") || line.starts_with("W ");
    let heard = heard(radio).into_iter();
    heard.filter(|line| !is_page(line)).collect()
}

#[tokio::test(start_paused = true)]
async fn a_reset_saves_first_and_waits_for_the_radio() -> TestResult {
    let folder = Folder::new()?;
    for (kind, command, parts, mode) in [
        (ResetKind::Vfo, "SR 0", vec![], DvGatewayMode::Direct),
        (
            ResetKind::Partial,
            "SR 1",
            MemoryPart::ALL.to_vec(),
            DvGatewayMode::Off,
        ),
        (
            ResetKind::Full,
            "SR 2",
            MemoryPart::ALL.to_vec(),
            DvGatewayMode::Off,
        ),
    ] {
        let mut radio = fresh()?;
        radio.host().machine().set_gateway(1);
        let backup = folder.file(&format!("{command}.d750"));
        let held = radio.reset(&backup, kind).await?;
        let heard = commands(&radio);
        let place = |line: &str| heard.iter().position(|heard| heard == line);
        assert!(place("E") < place(command), "{kind}: saved first");
        assert_eq!(held.parts(), parts, "{kind}");
        let saved = Settings::from_d750(&std::fs::read(&backup)?)?;
        assert_eq!(saved.get(Setting::DvGatewayMode), "Direct Mode");
        assert_eq!(saved.configuration().parts(), parts, "{kind}");

        // The next call has nothing to wait for.
        let now = radio.host().now();
        let status = radio.read_status().await?;
        assert_eq!(radio.host().now(), now, "{kind}: at once");
        assert_eq!(status.gateway(), mode, "{kind}: it was reset");
        let (opens, closes) = opens_and_closes(&radio);
        assert_eq!(opens, closes, "{kind}: all closed");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_reset_that_the_radio_refuses_changes_nothing() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    set_fault(&radio, Fault::RefusesReset);
    let error = failed(radio.reset(&backup, ResetKind::Vfo).await)?;
    assert!(
        matches!(
            error.failure(),
            Failure::Radio(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Sr
            }))
        ),
        "{error}"
    );
    assert_eq!(error.written(), Written::Nothing, "{error}");
    assert_eq!(error.backup_file(), Some(backup.as_path()));
    assert!(backup.exists(), "it was saved");
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

/// The main unit does so when it has just started.
#[tokio::test(start_paused = true)]
async fn a_reset_that_the_radio_ignores_once_is_repeated() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    set_fault(&radio, Fault::IgnoresResets(1));
    let _held = radio
        .reset(folder.file("before.d750"), ResetKind::Vfo)
        .await?;
    let sent = commands(&radio)
        .into_iter()
        .filter(|line| line == "SR 0")
        .count();
    assert_eq!(sent, 2);
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_reset_that_the_radio_always_ignores_changes_nothing() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    set_fault(&radio, Fault::IgnoresResets(usize::MAX));
    let backup = folder.file("before.d750");
    let error = failed(radio.reset(&backup, ResetKind::Vfo).await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::ResetIgnored)),
        "{error:?}"
    );
    assert_eq!(error.written(), Written::Nothing, "{error}");
    assert_eq!(opens_and_closes(&radio), (3, 3), "all closed");
    let now = radio.host().now();
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    assert_eq!(radio.host().now(), now, "there is no start to wait for");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_reset_without_an_answer_is_in_doubt() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    set_fault(&radio, Fault::SilentAfterReset(false));
    let error = failed(radio.reset(&backup, ResetKind::Vfo).await)?;
    assert!(
        matches!(error.failure(), Failure::Radio(Error::Timeout { .. })),
        "{error:?}"
    );
    assert_eq!(error.written(), Written::Partly, "{error}");
    assert!(
        error.to_string().contains("the radio may have been reset"),
        "{error}"
    );
    assert_eq!(opens_and_closes(&radio), (3, 3), "all closed");

    // It starts later than that, and the next call waits for it.
    radio.host().machine().restart();
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_stays_away_after_a_reset_was_reset() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    let machine = radio.host().clone();
    let mut starts = 0;
    radio.on_progress(move |step| {
        if step == SessionStep::Restarting {
            starts += 1;
            if starts == 2 {
                machine.machine().fault = Some(Fault::PortStaysAway);
            }
        }
    });
    let error = failed(radio.reset(&backup, ResetKind::Vfo).await)?;
    assert!(
        matches!(
            error.failure(),
            Failure::NoAnswer(ReadinessError::EndpointAbsent { .. })
        ),
        "{error}"
    );
    assert_eq!(error.written(), Written::Everything);
    assert_eq!(
        error.to_string(),
        format!(
            "the port of the radio has not come back after its restart; the radio was reset; the \
             backup is {}; check the cable, or turn the radio off and on",
            backup.display()
        )
    );
    radio.host().machine().fault = None;
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

/// The radio starts again whether the program waits for that or not.
#[tokio::test(start_paused = true)]
async fn a_call_after_a_dropped_reset_waits_for_the_radio() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let computer = radio.host().clone();
    {
        let reset = radio.reset(folder.file("before.d750"), ResetKind::Vfo);
        let mut reset = std::pin::pin!(reset);
        let sent = "SR 0".to_owned();
        while !computer.machine().heard.contains(&sent) {
            tokio::select! {
                biased;
                ended = &mut reset => return Err(format!("not dropped: {ended:?}").into()),
                () = tokio::task::yield_now() => {}
            }
        }
    }
    assert_eq!(radio.read_setting(Setting::VoxGain).await?, "4");
    Ok(())
}

/// Only the firmware that was tried is reset, and it is checked first.
#[tokio::test(start_paused = true)]
async fn a_reset_needs_a_known_firmware() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    radio.host().machine().firmware = "1.09";
    let error = failed(radio.reset(&backup, ResetKind::Vfo).await)?;
    assert!(
        matches!(
            error.failure(),
            Failure::Radio(Error::UnsupportedWriteTarget { .. })
        ),
        "{error}"
    );
    assert!(!was_programmed(&radio), "it was not even read");
    assert!(!backup.exists(), "nothing to save");
    Ok(())
}

/// The file is refused before anything else.
#[tokio::test(start_paused = true)]
async fn a_reset_never_overwrites_a_file() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    std::fs::write(&backup, "a file")?;
    let mut radio = fresh()?;
    let error = failed(radio.reset(&backup, ResetKind::Full).await)?;
    assert!(matches!(error.failure(), Failure::Backup(_)), "{error}");
    assert_eq!(heard(&radio), Vec::<String>::new(), "nothing was sent");
    assert_eq!(std::fs::read(&backup)?, b"a file");
    Ok(())
}
