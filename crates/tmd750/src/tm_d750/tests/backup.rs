//! A backup, and what a restore puts back.

use super::*;
use crate::file::{D750File, D750Layout, UnreadFill};

#[tokio::test]
async fn a_backup_puts_everything_back() -> TestResult {
    let folder = Folder::new()?;
    let old = folder.file("old.d750");
    let mut radio = fresh()?;
    let steps_seen = watch(&mut radio);
    let configuration = radio.back_up(&old).await?;
    assert!(configuration.is_standard(), "the file holds everything");
    assert_eq!(taken(&steps_seen), steps(EVERYTHING, true, 0));
    let original = memory(&radio);
    let nothing = radio.restore(folder.file("none.d750"), &old).await?;
    assert_eq!(
        nothing.to_string(),
        "Nothing to restore: the radio holds this already."
    );
    assert_eq!(folder.files()?, 1, "nothing was worth a backup");

    let _report = radio
        .change_settings(
            folder.file("change.d750"),
            [
                Setting::BeepVolume.to("Level 3")?,
                Setting::TxInhibit.to("On")?,
                Setting::TxInhibit.to("On")?.in_profile(Profile::Pm4),
            ],
        )
        .await?;
    let channel = 0x4000;
    if let Some(byte) = radio.host().machine().memory.get_mut(channel) {
        *byte ^= 1;
    }
    let before = folder.file("before.d750");
    let report = radio.restore(&before, &old).await?;
    assert_eq!(
        report.to_string(),
        format!(
            "Menu 921 Beep Volume: Level 3 -> Level 5\n\
             Memory channels, lists or band states were restored.\n\
             Kept Menu 110 TX Inhibit: On (the file has Off)\n\
             Kept Menu 110 TX Inhibit in PM4: On (the file has Off)\n\
             The settings from before are in {}.",
            before.display()
        )
    );
    assert!(report.memory_changed(), "a channel was changed");
    let changes: Vec<Change> = report
        .kept()
        .iter()
        .filter_map(|kept| kept.to_change().map(Change::allow_transmit))
        .collect();
    let _report = radio
        .change_settings(folder.file("kept.d750"), changes)
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

#[tokio::test]
async fn a_file_cannot_make_the_radio_call_for_help() -> TestResult {
    let folder = Folder::new()?;
    let emergency = Setting::AprsPositionComment
        .to("EMERGENCY!")?
        .allow_transmit()
        .in_profile(Profile::Pm3);
    let other = Setting::AprsPositionComment.to("Special")?;
    let louder = Setting::BeepVolume.to("Level 7")?;
    let settings = factory()?;
    let foreign = stored(settings.configuration(), &[emergency, other, louder])?;
    let file = D750File::from_configuration(&foreign, D750Layout::Radio, UnreadFill::Erased)?;
    let path = folder.file("foreign.d750");
    std::fs::write(&path, file.to_bytes())?;
    let mut radio = fresh()?;
    let report = radio.restore(folder.file("before.d750"), &path).await?;
    assert_eq!(report.changed().len(), 2);
    let [kept] = report.kept() else {
        return Err(format!("one setting is kept: {report}").into());
    };
    assert_eq!(
        kept.to_string(),
        "Menu 502 APRS Position Comment in PM3: In Service -> EMERGENCY!"
    );
    let now = radio.read_settings().await?;
    let comment = |profile| now.get_in(Setting::AprsPositionComment, profile);
    assert_eq!(comment(Profile::Pm3), "In Service");
    assert_eq!(comment(Profile::PmOff), "Special");
    Ok(())
}

#[tokio::test]
async fn a_file_that_cannot_be_restored_does_not_reach_the_radio() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = fresh()?;
    let missing = folder.file("missing.d750");
    let error = failed(radio.restore(folder.file("a.d750"), &missing).await)?;
    let start = format!("{} was not read: ", missing.display());
    assert!(error.to_string().starts_with(&start), "{error}");
    let text = folder.file("text.d750");
    std::fs::write(&text, "no settings")?;
    let error = failed(radio.restore(folder.file("a.d750"), &text).await)?;
    let start = format!("{} cannot be restored: ", text.display());
    assert!(error.to_string().starts_with(&start), "{error}");
    let good = folder.file("good.d750");
    let _configuration = radio.back_up(&good).await?;
    let opens = opens_and_closes(&radio);
    let error = failed(radio.restore(&text, &good).await)?;
    assert!(matches!(error.failure(), Failure::Backup(_)), "{error}");
    assert_eq!(opens_and_closes(&radio), opens);
    Ok(())
}
