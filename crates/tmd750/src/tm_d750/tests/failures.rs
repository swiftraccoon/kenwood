//! What goes wrong while settings are read and written, and what the error
//! says.

use super::*;

#[tokio::test]
async fn a_break_while_writing_leaves_the_way_back() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    set_fault(&radio, Fault::BreakAfterWrites(1));
    let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
    assert_eq!(error.written(), Written::Partly);
    assert!(error.needs_power_cycle(), "the radio waits for a page");
    assert_eq!(error.backup_file(), Some(backup.as_path()));
    assert_eq!(error.undo().len(), 2);
    let [uncertain] = error.uncertain() else {
        return Err(format!("the last page holds one setting: {error}").into());
    };
    assert_eq!(uncertain.setting(), Setting::AprsStatusText1);
    assert_eq!(uncertain.after(), "Hello");
    assert_eq!(
        error.to_string(),
        format!(
            "the connection to the radio broke before it confirmed the last change; \
             some of the changes were made; {} holds its old or its new value; \
             the backup is {}; \
             turn the radio off and on, then read the settings or restore the backup",
            Setting::AprsStatusText1,
            backup.display()
        )
    );
    let saved = Settings::from_d750(&std::fs::read(&backup)?)?;
    assert_eq!(saved.differences(&factory()?), []);
    Ok(())
}

/// In programming mode its transmitter would stay on.
#[tokio::test(start_paused = true)]
async fn a_radio_that_transmits_is_neither_read_nor_written() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    let before = memory(&radio);
    set_fault(&radio, Fault::Transmits);
    let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
    assert_eq!(
        error.to_string(),
        "the radio goes on transmitting, so programming mode was not begun; nothing was changed; \
         end the transmission and try again"
    );
    assert_eq!(error.written(), Written::Nothing);
    assert!(!error.needs_power_cycle(), "it takes commands");
    let heard = heard(&radio);
    assert!(!was_programmed(&radio), "{heard:?}");
    assert!(!heard.contains(&"RX".to_owned()), "it is not ours to end");
    assert!(memory(&radio) == before, "nothing has changed");
    assert_eq!(folder.files()?, 0, "nothing was read for a backup");

    let by_command = [Setting::VoxGain.to(7)?];
    let error = failed(radio.change_settings(&backup, by_command).await)?;
    assert_eq!(
        error.to_string(),
        "VG answered N: the radio transmits, scans, does not show the band, or is in a mode that \
         does not have this; nothing was changed"
    );
    assert_eq!(error.written(), Written::Nothing);

    radio.host().machine().fault = None;
    let report = radio.change_settings(&backup, two_pages()?).await?;
    assert_eq!(report.changed().len(), 2, "{report}");
    Ok(())
}

#[tokio::test]
async fn memory_that_changed_in_the_meantime_is_left_alone() -> TestResult {
    let folder = Folder::new()?;
    let plan = factory()?.plan(two_pages()?)?;
    let last = plan.replacements().last().ok_or("two pages")?.page();
    let mut radio = fresh()?;
    set_fault(&radio, Fault::Changes(last.address().as_u32()));
    let backup = folder.file("before.d750");
    let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
    assert_eq!(
        error.to_string(),
        format!(
            "the radio changed its memory after it was read; nothing was changed; \
             the backup is {}; try again",
            backup.display()
        )
    );
    assert_eq!(error.written(), Written::Nothing);
    assert_eq!(error.undo(), []);
    assert!(!error.needs_power_cycle(), "the session ended in order");
    assert_eq!(
        radio.host().machine().writes(),
        0,
        "not even the first page"
    );
    Ok(())
}

#[tokio::test]
async fn a_change_that_the_radio_does_not_keep_is_an_error() -> TestResult {
    let folder = Folder::new()?;
    let plan = factory()?.plan(two_pages()?)?;
    let first = plan.replacements().first().ok_or("two pages")?.page();
    let mut radio = fresh()?;
    set_fault(&radio, Fault::Forgets(first.address().as_u32()));
    let backup = folder.file("before.d750");
    let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
    assert_eq!(
        error.to_string(),
        format!(
            "the radio does not hold what was written to it; {} holds its old or its new value; \
             the backup is {}; read the settings to see what the radio holds, or restore the \
             backup",
            Setting::BeepVolume,
            backup.display()
        )
    );
    assert_eq!(error.written(), Written::Partly);
    assert!(!error.needs_power_cycle(), "the session ended in order");
    assert_eq!(
        radio.host().machine().writes(),
        2,
        "once more, and no other page"
    );
    Ok(())
}

/// The request for a page arrives as another one, which overwrites it. A stop
/// at that moment does not hide it.
#[tokio::test(start_paused = true)]
async fn a_call_that_only_reads_says_what_it_may_have_changed() -> TestResult {
    let plan = factory()?.plan(two_pages()?)?;
    let page = plan.replacements().first().ok_or("two pages")?.page();
    for is_stopped in [false, true] {
        let mut radio = fresh()?;
        let before = memory(&radio);
        set_fault(&radio, Fault::FillsOnRead(page));
        let (stop, computer) = (radio.stop_handle(), radio.host().clone());
        let ctrl_c = async move {
            if is_stopped {
                while computer.machine().fault.is_some() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                stop.stop();
            }
        };
        let (read, ()) = tokio::join!(radio.read_settings(), ctrl_c);
        let error = failed(read)?;
        assert!(memory(&radio) != before, "the bytes of the page are lost");
        assert_eq!(
            error.to_string(),
            format!(
                "a request was damaged on its way inside the radio, which may have changed its \
                 memory in the wrong place (address {}, len {}); restore a backup to put it right",
                page.address().as_u32(),
                page.len()
            ),
            "stopped: {is_stopped}"
        );
        assert_eq!(error.written(), Written::Partly);
        assert!(!error.needs_power_cycle(), "the session ended in order");
    }
    Ok(())
}

#[tokio::test]
async fn a_file_that_appears_in_the_meantime_is_kept() -> TestResult {
    let folder = Folder::new()?;
    let backup = folder.file("before.d750");
    let mut radio = fresh()?;
    let appearing = backup.clone();
    radio.on_progress(move |step| {
        if step == SessionStep::SavingBackup {
            let _written = std::fs::write(&appearing, "mine");
        }
    });
    let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
    assert!(matches!(error.failure(), Failure::Backup(_)), "{error}");
    assert_eq!(error.written(), Written::Nothing);
    assert_eq!(error.backup_file(), None, "the file is not the backup");
    assert!(!error.needs_power_cycle(), "the session ended in order");
    assert_eq!(radio.host().machine().writes(), 0);
    assert_eq!(std::fs::read_to_string(&backup)?, "mine");
    Ok(())
}

#[tokio::test]
async fn a_failure_after_writing_says_that_the_changes_are_made() -> TestResult {
    for (fault, power_cycle, reason, advice) in [
        (
            Fault::ExitUnanswered,
            true,
            "the radio stopped answering after the last change",
            "; turn the radio off and on",
        ),
        (
            Fault::PortStaysAway,
            false,
            "the port of the radio has not come back after its restart",
            "; check the cable, or turn the radio off and on",
        ),
        (
            Fault::HostFails,
            false,
            "the connection is closed, but the host did not finish its work on it: \
             the record was not written",
            "",
        ),
    ] {
        let folder = Folder::new()?;
        let backup = folder.file("before.d750");
        let mut radio = fresh()?;
        set_fault(&radio, fault);
        let error = failed(radio.change_settings(&backup, two_pages()?).await)?;
        assert_eq!(error.written(), Written::Everything, "{fault:?}");
        assert_eq!(error.needs_power_cycle(), power_cycle, "{fault:?}");
        assert_eq!(error.backup_file(), Some(backup.as_path()), "{fault:?}");
        assert_eq!(error.undo().len(), 2, "{fault:?}");
        assert_eq!(error.uncertain(), [], "{fault:?}");
        assert_eq!(
            error.to_string(),
            format!(
                "{reason}; the changes were made; the backup is {}{advice}",
                backup.display()
            )
        );
        assert!(error.session().is_some(), "{fault:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_failure_while_reading_changed_nothing() -> TestResult {
    for (fault, power_cycle) in [
        (Fault::PortBusy(Interface::MainUnitUsb), false),
        (Fault::ExitUnanswered, true),
        (Fault::PortStaysAway, false),
        (Fault::HostFails, false),
    ] {
        let mut radio = fresh()?;
        set_fault(&radio, fault);
        let error = failed(radio.read_settings().await)?;
        assert_eq!(error.written(), Written::Nothing, "{fault:?}");
        assert_eq!(error.needs_power_cycle(), power_cycle, "{fault:?}");
        assert_eq!(error.backup_file(), None, "{fault:?}");
    }
    Ok(())
}

#[tokio::test]
async fn a_command_that_fails_later_keeps_what_was_made() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    set_fault(&radio, Fault::HostFails);
    let error = failed(
        radio
            .change_settings(folder.file("a.d750"), [Setting::VoxGain.to(7)?])
            .await,
    )?;
    assert_eq!(error.written(), Written::Everything);
    assert_eq!(error.undo().len(), 1);
    let error = failed(
        radio
            .change_settings(folder.file("a.d750"), [Setting::VoxGain.to(7)?])
            .await,
    )?;
    assert_eq!(error.written(), Written::Nothing, "it was 7 already");
    assert_eq!(error.undo(), []);
    Ok(())
}

/// A connection that does not close properly is dropped, and what was done on
/// it is done.
#[tokio::test]
async fn a_failure_to_close_is_none_of_the_call() -> TestResult {
    let folder = Folder::new()?;
    let failing = || -> Result<_, Box<dyn std::error::Error>> {
        let radio = fresh()?;
        set_fault(&radio, Fault::CloseFails);
        Ok(radio)
    };
    let report = failing()?
        .change_settings(folder.file("before.d750"), two_pages()?)
        .await?;
    assert_eq!(report.changed().len(), 2);
    assert_eq!(failing()?.read_setting(Setting::VoxGain).await?, "4");
    let _status = failing()?.read_status().await?;
    Ok(())
}

#[tokio::test]
async fn writing_needs_a_known_firmware() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    radio.host().machine().firmware = "1.00";
    let [beep, status] = two_pages()?;
    for changes in [vec![beep, status], vec![Setting::VoxGain.to(7)?]] {
        let error = failed(radio.change_settings(folder.file("a.d750"), changes).await)?;
        assert!(
            matches!(
                error.failure(),
                Failure::Radio(Error::UnsupportedWriteTarget { .. })
            ),
            "{error}"
        );
        assert_eq!(error.written(), Written::Nothing, "{error}");
        assert_eq!(error.undo(), []);
    }
    assert!(!was_programmed(&radio), "both were refused before that");
    assert_eq!(
        radio.read_settings().await?.get(Setting::BeepVolume),
        "Level 5",
        "reading works with any"
    );
    Ok(())
}
