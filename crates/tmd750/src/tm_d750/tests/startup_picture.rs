//! The start-up pictures.

use super::*;
use crate::memory::{StartupPicture, StartupPictureError};
use crate::settings::SettingsError;

/// The pages of a picture.
const PICTURE: usize = 600;

/// A picture of one color.
fn plain(color: [u8; 3]) -> Result<StartupPicture, StartupPictureError> {
    StartupPicture::from_rgb(&color.repeat(320 * 240))
}

/// A radio that holds a black picture in each profile, as the tested one did.
fn black() -> Result<TmD750<Computer>, Box<dyn std::error::Error>> {
    let radio = fresh()?;
    radio
        .host()
        .machine()
        .memory
        .iter_mut()
        .skip(0x6_0000)
        .for_each(|byte| *byte = 0);
    Ok(radio)
}

/// Whether `profile` shows its own picture.
async fn is_shown(radio: &mut TmD750<Computer>, profile: Profile) -> Result<bool, TmD750Error> {
    let settings = radio.read_settings().await?;
    Ok(settings
        .get_in(Setting::CustomStartupScreen, profile)
        .is_on())
}

#[tokio::test]
async fn a_picture_is_stored_and_shown_and_taken_back() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = black()?;
    let original = memory(&radio);
    let steps_seen = watch(&mut radio);
    let old_file = folder.file("old.bmp");
    let red = plain([255, 0, 0])?;
    let report = radio.change_startup_picture(&old_file, &red).await?;
    assert_eq!(
        report.to_string(),
        format!(
            "The start-up picture was changed.\n\
             Custom Start-up Screen: Off -> On\n\
             The picture from before is in {}.",
            old_file.display()
        )
    );
    let pages = Settings::pages().len() + PICTURE;
    assert_eq!(taken(&steps_seen), steps(pages, true, PICTURE + 1));
    assert_eq!(radio.read_startup_picture().await?, red);
    assert_eq!(taken(&steps_seen), steps(pages, false, 0));
    assert!(is_shown(&mut radio, Profile::PmOff).await?);
    let changed = original
        .iter()
        .zip(memory(&radio))
        .filter(|(before, after)| **before != *after);
    assert_eq!(changed.count(), 320 * 240 + 1, "nothing else is written");

    assert!(report.picture_changed());
    let old = StartupPicture::from_bmp(&std::fs::read(&old_file)?)?;
    assert_eq!(old, plain([0, 0, 0])?);
    let back = radio
        .change_startup_picture(folder.file("new.bmp"), &old)
        .await?;
    assert_eq!(
        back.to_string(),
        format!(
            "The start-up picture was changed.\nThe picture from before is in {}.",
            folder.file("new.bmp").display()
        )
    );
    assert_eq!(back.undo(), [], "it was on already");
    let _report = radio
        .change_settings(folder.file("between.d750"), report.undo())
        .await?;
    assert!(memory(&radio) == original, "every byte is back");
    Ok(())
}

#[tokio::test]
async fn a_picture_that_the_radio_holds_is_not_written_again() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = black()?;
    let file = folder.file("old.bmp");
    let picture = plain([0, 0, 0])?;
    let turned_on = radio.change_startup_picture(&file, &picture).await?;
    assert_eq!(
        turned_on.to_string(),
        "The radio held this start-up picture already.\nCustom Start-up Screen: Off -> On"
    );
    assert_eq!(turned_on.undo().len(), 1);
    assert_eq!(radio.host().machine().writes(), 1, "the switch");

    let nothing = radio.change_startup_picture(&file, &picture).await?;
    assert_eq!(
        nothing.to_string(),
        "Nothing to change: the radio shows this picture already."
    );
    assert_eq!((nothing.backup_file(), nothing.undo()), (None, Vec::new()));
    assert_eq!(radio.host().machine().writes(), 1);
    assert_eq!(folder.files()?, 0, "there is nothing to go back to");
    Ok(())
}

#[tokio::test]
async fn each_profile_has_a_picture_of_its_own() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = black()?;
    // PM2 is in use.
    if let Some(profile) = radio.host().machine().memory.get_mut(0x4_F009) {
        *profile = 2;
    }
    let (green, blue) = (plain([0, 255, 0])?, plain([0, 0, 255])?);
    let _in_use = radio
        .change_startup_picture(folder.file("pm2.bmp"), &green)
        .await?;
    let named = radio
        .change_startup_picture_in(Profile::Pm5, folder.file("pm5.bmp"), &blue)
        .await?;
    assert!(
        named
            .to_string()
            .contains("Custom Start-up Screen in PM5: Off -> On"),
        "{named}"
    );
    assert_eq!(radio.read_startup_picture().await?, green);
    for profile in Profile::ALL {
        let (picture, shown) = match profile {
            Profile::Pm2 => (green.clone(), true),
            Profile::Pm5 => (blue.clone(), true),
            _ => (plain([0, 0, 0])?, false),
        };
        assert_eq!(radio.read_startup_picture_in(profile).await?, picture);
        assert_eq!(is_shown(&mut radio, profile).await?, shown, "{profile}");
    }
    Ok(())
}

#[tokio::test]
async fn half_a_picture_is_not_shown() -> TestResult {
    let folder = Folder::new()?;
    let mut radio = black()?;
    let file = folder.file("old.bmp");
    set_fault(&radio, Fault::BreakAfterWrites(PICTURE / 2));
    let red = plain([255, 0, 0])?;
    let error = failed(radio.change_startup_picture(&file, &red).await)?;
    assert_eq!(error.written(), Written::Partly);
    assert_eq!(error.backup_file(), Some(file.as_path()));
    let undo = error.undo();
    let undo: Vec<String> = undo.iter().map(ToString::to_string).collect();
    assert_eq!(undo, ["Custom Start-up Screen in PM Off: Off"]);
    let old = StartupPicture::from_bmp(&std::fs::read(&file)?)?;
    assert_eq!(old, plain([0, 0, 0])?);
    let machine = radio.host().machine();
    assert_eq!(
        machine.memory.get(0x5_0002),
        Some(&0),
        "the built-in picture is still selected"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn without_a_known_profile_no_picture_is_read() -> TestResult {
    let mut radio = black()?;
    if let Some(profile) = radio.host().machine().memory.get_mut(0x4_F009) {
        *profile = 6;
    }
    let error = failed(radio.read_startup_picture().await)?;
    assert!(
        matches!(
            error.failure(),
            Failure::Settings(SettingsError::ActiveProfile { stored: 6 })
        ),
        "{error}"
    );
    assert!(!error.needs_power_cycle(), "the radio is left in order");
    let heard = heard(&radio);
    let reads = heard.iter().filter(|line| line.starts_with('R')).count();
    assert_eq!(reads, WLAN_PAGES + Settings::pages().len());
    Ok(())
}

#[tokio::test]
async fn a_picture_needs_what_other_changes_need() -> TestResult {
    let folder = Folder::new()?;
    let taken = folder.file("old.bmp");
    std::fs::write(&taken, "a picture")?;
    let red = plain([255, 0, 0])?;
    let mut radio = black()?;
    let error = failed(radio.change_startup_picture(&taken, &red).await)?;
    assert!(matches!(error.failure(), Failure::Backup(_)), "{error}");
    assert_eq!(opens_and_closes(&radio), (0, 0), "the radio is left alone");
    assert_eq!(std::fs::read(&taken)?, b"a picture");

    radio.host().machine().firmware = "1.00";
    let error = failed(
        radio
            .change_startup_picture(folder.file("new.bmp"), &red)
            .await,
    )?;
    assert!(
        matches!(
            error.failure(),
            Failure::Radio(Error::UnsupportedWriteTarget { .. })
        ),
        "{error}"
    );
    assert_eq!(error.written(), Written::Nothing);
    assert_eq!(radio.read_startup_picture().await?, plain([0, 0, 0])?);
    Ok(())
}
