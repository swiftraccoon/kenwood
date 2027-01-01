//! Tests of `profile`: previews, writes with their journal, and undoing them.

use super::*;
use crate::command::CommandError;
use crate::programming_script::{AE, Script, begin, exit, identify, read, write, write_command};
use kenwood_thd75::MemoryImage;
use kenwood_thd75::protocol::programming::{ACK, TOTAL_SIZE};
use kenwood_transport::MockTransport;

struct Directory(PathBuf);

impl Directory {
    fn new() -> AppResult<Self> {
        let path = Editor::simulated().isolated.ok_or("missing test path")?;
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn editor(&self) -> Editor {
        Editor {
            isolated: Some(self.0.clone()),
            review: None,
        }
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _cleaned = std::fs::remove_dir_all(&self.0);
    }
}

fn image(beep: u8) -> AppResult<MemoryImage> {
    let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    image.write_region(0x1071, &[beep])?;
    Ok(image)
}

fn home(beep: u8) -> AppResult<OperatingProfile> {
    Ok(OperatingProfile::capture(
        ProfileSlot::Home,
        &image(beep)?,
        &[ProfileField::Beep],
    )?)
}

fn session(
    mock: &mut MockTransport,
    before: &MemoryImage,
    after: Option<&MemoryImage>,
) -> AppResult<()> {
    let pages = [WritableMcpPage::new(0x10)?];
    begin(mock, before, &pages)?;
    if let Some(after) = after {
        write(mock, after, &pages)?;
    }
    exit(mock);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn save_live_reads_only_the_requested_preferences_and_never_overwrites() -> AppResult<()> {
    let directory = Directory::new()?;
    let mut editor = directory.editor();
    let mut mock = MockTransport::new();
    session(&mut mock, &image(1)?, None)?;
    session(&mut mock, &image(1)?, None)?;
    let (script, mut radio) = Script::radio(mock);
    assert_eq!(selection(&[])?, ProfileField::ALL);
    editor
        .execute(&mut radio, &["save", "Home", "beep"])
        .await?;
    assert_eq!(editor.store()?.load(ProfileSlot::Home)?, home(1)?);
    editor.execute(&mut radio, &["preview", "home"]).await?;
    assert!(
        editor.review.is_none(),
        "an unchanged profile armed a write"
    );
    let writes = script.writes().await;
    for args in [
        &["save", "home"][..],
        &["save", "invalid"],
        &["save", "travel", "beep", "Beep"],
        &["save", "travel", "unknown"],
        &["apply", "home"],
        &["accept"],
        &["rollback"],
        &["replace", "home"],
    ] {
        assert!(editor.execute(&mut radio, args).await.is_err(), "{args:?}");
    }
    assert_eq!(script.writes().await, writes);
    script.complete().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn preview_apply_and_restart_rollback_require_separate_reviews() -> AppResult<()> {
    let directory = Directory::new()?;
    let mut editor = directory.editor();
    let store = editor.store()?;
    store.save(&home(1)?)?;
    let mut mock = MockTransport::new();
    let before = image(0)?;
    let after = image(1)?;
    session(&mut mock, &before, None)?;
    session(&mut mock, &before, Some(&after))?;
    session(&mut mock, &after, None)?;
    session(&mut mock, &after, Some(&before))?;
    let (script, mut radio) = Script::radio(mock);
    let signals = SignalRouter::default();
    editor
        .run(&mut radio, &["preview", "home"], &signals)
        .await?;
    editor.run(&mut radio, &["apply", "home"], &signals).await?;
    let pending = store.pending()?.ok_or("missing recovery record")?;
    assert_eq!(pending.slot(), ProfileSlot::Home);
    assert_eq!(pending.changes().len(), 1);
    assert!(editor.review.is_none(), "apply left a reusable review");
    let mut restarted = directory.editor();
    let writes = script.writes().await;
    for args in [&["rollback"][..], &["accept"], &["preview", "home"]] {
        assert!(
            restarted.execute(&mut radio, args).await.is_err(),
            "{args:?}"
        );
    }
    assert_eq!(script.writes().await, writes);
    restarted.execute(&mut radio, &["journal"]).await?;
    restarted.execute(&mut radio, &["rollback"]).await?;
    assert!(store.pending()?.is_none(), "verified journal retained");
    assert_eq!(store.load(ProfileSlot::Home)?, home(1)?);
    script.complete().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn unrelated_page_drift_blocks_the_write_and_consumes_the_preview() -> AppResult<()> {
    let directory = Directory::new()?;
    let mut editor = directory.editor();
    let store = editor.store()?;
    store.save(&home(1)?)?;
    let before = image(0)?;
    let mut drifted = before.clone();
    drifted.write_region(0x1072, &[3])?;
    let mut mock = MockTransport::new();
    session(&mut mock, &before, None)?;
    session(&mut mock, &drifted, None)?;
    let (script, mut radio) = Script::radio(mock);
    editor.execute(&mut radio, &["preview", "home"]).await?;
    let result = editor.execute(&mut radio, &["apply", "home"]).await;
    let error = result
        .err()
        .ok_or("unrelated settings changed since preview")?;
    assert!(editor.review.is_none(), "stale preview retained");
    assert!(
        store.pending()?.is_none(),
        "unconfirmed write left a journal"
    );
    assert!(
        !error.to_string().contains("profile journal"),
        "there is no journal to look at: {error}"
    );
    assert!(
        !radio.cat_recovery_required(),
        "missing clean exit on comparison failure"
    );
    script.complete().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn after_a_write_that_failed_the_error_names_the_journal() -> AppResult<()> {
    let directory = Directory::new()?;
    let mut editor = directory.editor();
    let store = editor.store()?;
    store.save(&home(1)?)?;
    let (before, after) = (image(0)?, image(1)?);
    let page = WritableMcpPage::new(0x10)?;
    let mut mock = MockTransport::new();
    session(&mut mock, &before, None)?;
    begin(&mut mock, &before, &[page])?;
    mock.expect(write_command(&after, page)?, &[ACK]);
    // The page still has the old bytes.
    read(&mut mock, &before, page)?;
    exit(&mut mock);
    let (script, mut radio) = Script::radio(mock);
    editor.execute(&mut radio, &["preview", "home"]).await?;
    let result = editor.execute(&mut radio, &["apply", "home"]).await;
    let error = result.err().ok_or("the write failed")?.to_string();
    assert!(
        error.ends_with(". Use profile journal to review the pending change."),
        "{error}"
    );
    assert!(store.pending()?.is_some(), "the way back is lost");
    script.complete().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn accept_removes_only_a_reviewed_journal_without_radio_io() -> AppResult<()> {
    let directory = Directory::new()?;
    let mut editor = directory.editor();
    let store = editor.store()?;
    store.save(&home(1)?)?;
    let mut mock = MockTransport::new();
    session(&mut mock, &image(0)?, None)?;
    session(&mut mock, &image(0)?, Some(&image(1)?))?;
    let (script, mut radio) = Script::radio(mock);
    editor.execute(&mut radio, &["preview", "home"]).await?;
    editor.execute(&mut radio, &["apply", "home"]).await?;
    let writes = script.writes().await;
    editor.execute(&mut radio, &["journal"]).await?;
    editor.execute(&mut radio, &["discard"]).await?;
    assert!(
        editor.execute(&mut radio, &["accept"]).await.is_err(),
        "discard retained review"
    );
    assert!(store.pending()?.is_some(), "discard deleted recovery file");
    editor.execute(&mut radio, &["journal"]).await?;
    editor.execute(&mut radio, &["accept"]).await?;
    assert!(store.pending()?.is_none(), "accept retained recovery file");
    assert_eq!(script.writes().await, writes);
    script.complete().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn replaced_journal_with_the_same_visible_changes_requires_new_review() -> AppResult<()> {
    let directory = Directory::new()?;
    let mut writer = directory.editor();
    let store = writer.store()?;
    store.save(&home(1)?)?;
    let mut mock = MockTransport::new();
    for volume in [0, 3] {
        let mut before = image(0)?;
        let mut after = image(1)?;
        before.write_region(0x1072, &[volume])?;
        after.write_region(0x1072, &[volume])?;
        session(&mut mock, &before, None)?;
        session(&mut mock, &before, Some(&after))?;
    }
    let (script, mut radio) = Script::radio(mock);
    writer.execute(&mut radio, &["preview", "home"]).await?;
    writer.execute(&mut radio, &["apply", "home"]).await?;
    let first = store.pending()?.ok_or("first journal missing")?;
    let mut keep = directory.editor();
    let mut undo = directory.editor();
    keep.execute(&mut radio, &["journal"]).await?;
    undo.execute(&mut radio, &["journal"]).await?;
    store.accept(&first)?;
    writer.execute(&mut radio, &["preview", "home"]).await?;
    writer.execute(&mut radio, &["apply", "home"]).await?;
    let second = store.pending()?.ok_or("second journal missing")?;
    assert_eq!(first.changes(), second.changes());
    assert_ne!(first, second);
    let prior_count = script.writes().await;
    for (editor, action) in [(&mut keep, "accept"), (&mut undo, "rollback")] {
        let result = editor.execute(&mut radio, &[action]).await;
        assert!(
            result.is_err_and(|error| matches!(
                error.downcast_ref::<ProfileError>(),
                Some(ProfileError::JournalChanged)
            )),
            "{action} used an unreviewed replacement"
        );
    }
    assert_eq!(script.writes().await, prior_count);
    assert_eq!(store.pending()?, Some(second));
    script.complete().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_diff_bad_command_wrong_slot_or_replaced_file_cannot_authorize_apply() -> AppResult<()> {
    let directory = Directory::new()?;
    let mut editor = directory.editor();
    let store = editor.store()?;
    store.save(&home(1)?)?;
    let mut mock = MockTransport::new();
    for _ in 0..4 {
        session(&mut mock, &image(0)?, None)?;
    }
    let (script, mut radio) = Script::radio(mock);
    editor.execute(&mut radio, &["diff", "home"]).await?;
    assert!(editor.review.is_none(), "diff staged a write");
    for args in [&["apply", "mobile"][..], &["preview", "home", "extra"]] {
        editor.execute(&mut radio, &["preview", "home"]).await?;
        let writes = script.writes().await;
        assert!(editor.execute(&mut radio, args).await.is_err(), "{args:?}");
        assert!(editor.review.is_none(), "bad command left a review");
        assert_eq!(script.writes().await, writes);
    }
    editor.execute(&mut radio, &["preview", "home"]).await?;
    store.replace_if(&home(1)?, &home(0)?)?;
    let writes = script.writes().await;
    let result = editor.execute(&mut radio, &["apply", "home"]).await;
    assert!(
        result.is_err_and(|e| e.to_string().contains("not what the preview showed")),
        "a profile that changed since its preview was applied"
    );
    assert!(store.pending()?.is_none(), "journal staged on changed slot");
    assert_eq!(script.writes().await, writes);
    script.complete().await;
    Ok(())
}

#[tokio::test]
async fn replacement_requires_the_same_reviewed_file_and_explicit_fields() -> AppResult<()> {
    let directory = Directory::new()?;
    let mut editor = directory.editor();
    let store = editor.store()?;
    let path = directory.0.join("backup.bin");
    std::fs::write(&path, image(0)?.as_raw())?;
    let file = path.to_str().ok_or("UTF-8 test path")?;
    store.save(&home(1)?)?;
    let (script, mut radio) = Script::radio(MockTransport::new());
    let args = ["replace", "home", "from", file, "beep"];
    editor.execute(&mut radio, &["inspect", "home"]).await?;
    assert!(
        editor
            .execute(&mut radio, &["replace", "travel", "from", file])
            .await
            .is_err(),
        "wrong slot replaced"
    );
    assert!(
        editor.execute(&mut radio, &args).await.is_err(),
        "stale review authorized replacement"
    );
    editor.execute(&mut radio, &["inspect", "home"]).await?;
    store.replace_if(&home(1)?, &home(0)?)?;
    assert!(
        editor.execute(&mut radio, &args).await.is_err(),
        "changed file replaced"
    );
    store.replace_if(&home(0)?, &home(1)?)?;
    editor.execute(&mut radio, &["inspect", "home"]).await?;
    editor.execute(&mut radio, &args).await?;
    assert_eq!(store.load(ProfileSlot::Home)?, home(0)?);
    assert_eq!(script.writes().await, 0);
    script.complete().await;
    Ok(())
}

#[tokio::test]
async fn capture_aborts_the_session_if_the_radio_identity_changes() -> AppResult<()> {
    let directory = Directory::new()?;
    let mut editor = directory.editor();
    let mut mock = MockTransport::new();
    mock.expect(b"AE\r", AE);
    identify(&mut mock, b"AE SYN00002,K01\r");
    let (script, mut radio) = Script::radio(mock);
    let _identity = radio.get_serial_information().await?;
    let signals = SignalRouter::default();
    let result = editor.run(&mut radio, &["save", "mobile"], &signals).await;
    assert!(
        matches!(result, Err(CommandError::SessionEnds(_))),
        "changed identity allowed command dispatch: {result:?}"
    );
    assert!(radio.cat_recovery_required(), "connection remained usable");
    assert!(
        !editor.store()?.path(ProfileSlot::Mobile).try_exists()?,
        "saved from an unverified radio"
    );
    script.complete().await;
    Ok(())
}
