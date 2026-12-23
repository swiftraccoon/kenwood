//! Making and saving profiles, writing them to a scripted radio and taking them
//! back.

use super::*;
use crate::protocol::programming::{self, ACK, TOTAL_SIZE};
use crate::recovery::{RecoveryOutcome, test_journal};
use kenwood_transport::MockTransport;
use std::fs;

type TestResult = Result<(), Box<dyn std::error::Error>>;
const AE: &[u8] = b"AE SYN00001,K01\r";

fn baseline() -> [u8; PAGE_SIZE] {
    let mut page = [0; PAGE_SIZE];
    page[0x61] = 5;
    page[0x8d] = 0xa5;
    page
}

fn image(page: &[u8; PAGE_SIZE]) -> Result<MemoryImage, Box<dyn std::error::Error>> {
    let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    image.write_region(0x1000, page)?;
    Ok(image)
}

fn identify(mock: &mut MockTransport, serial: &[u8]) {
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    mock.expect(b"AE\r", serial);
}

fn read(mock: &mut MockTransport, bytes: &[u8; PAGE_SIZE]) {
    let page = preference_page();
    mock.expect(
        &programming::build_read_command(page.page()),
        programming::build_write_command(page, bytes),
    );
    mock.expect(&[ACK], &[ACK]);
}

fn session(
    mock: &mut MockTransport,
    original: &[u8; PAGE_SIZE],
    write: Option<(&[u8; PAGE_SIZE], &[u8; PAGE_SIZE])>,
) {
    identify(mock, AE);
    mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
    read(mock, original);
    if let Some((new, actual)) = write {
        mock.expect(
            programming::build_write_command(preference_page(), new),
            &[ACK],
        );
        read(mock, actual);
    }
    mock.expect(&[programming::EXIT], &[ACK]);
    mock.expect_reopen(Ok(()));
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"AE\r", AE);
}

fn complete(radio: &Radio<MockTransport>) {
    radio.transport.assert_complete();
    radio.transport.assert_reopen_script_complete();
}

#[test]
fn named_slots_round_trip_only_valid_preferences_and_guard_replacement() -> TestResult {
    let dir = test_journal()?;
    let store = ProfileStore::new(dir.path());
    let original = baseline();
    for slot in ProfileSlot::ALL {
        assert_eq!(slot.to_string().parse::<ProfileSlot>()?, slot);
        let profile = OperatingProfile::capture(slot, &image(&original)?, &ProfileField::ALL)?;
        assert_eq!(profile.values().len(), 16);
        for (field, value) in profile.values() {
            assert_eq!(field.to_string().parse::<ProfileField>()?, field);
            assert_eq!(field, value.field());
            assert!(
                !value.to_string().is_empty(),
                "missing display value for {field}"
            );
        }
        assert!(
            matches!(store.load(slot), Err(ProfileError::Missing(name)) if name == slot),
            "slot occupied"
        );
        store.save(&profile)?;
        assert_eq!(store.load(slot)?, profile);
        assert!(
            matches!(store.save(&profile), Err(ProfileError::Occupied(_))),
            "slot overwritten"
        );
        let mut sparse = original;
        sparse[0x61] = 255;
        sparse[0x62] = 1;
        let subset =
            OperatingProfile::capture(slot, &image(&sparse)?, &[ProfileField::Brightness])?;
        let plan = subset.plan(&image(&original)?)?;
        assert_eq!(plan.pages(), [preference_page()]);
        assert_eq!(plan.changes().len(), 1);
        assert_eq!(plan.identity(), None);
        assert_eq!(plan.prepared.exchange.replacement()[0x61], 5);
        assert_eq!(plan.prepared.exchange.replacement()[0x8d], 0xa5);
        store.replace_if(&profile, &subset)?;
        assert!(
            matches!(
                store.replace_if(&profile, &profile),
                Err(ProfileError::SlotChanged)
            ),
            "stale replacement"
        );
        assert_eq!(store.load(slot)?, subset);
    }
    fs::remove_dir_all(dir.path())?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn profile_rejects_unsafe_keys_corrupt_files_and_offline_apply_before_radio_io() -> TestResult
{
    let dir = test_journal()?;
    let store = ProfileStore::new(dir.path());
    let slot = ProfileSlot::Emergency;
    let mut page = baseline();
    page[0x71] = 2;
    let current = image(&page)?;
    for bad in [
        "radio.UsbFunction",
        "beacon",
        "tx",
        "radio.MyCallsign",
        "0x1071",
    ] {
        assert!(bad.parse::<ProfileField>().is_err(), "accepted {bad}");
    }
    assert!(
        "../home".parse::<ProfileSlot>().is_err(),
        "slot path traversal"
    );
    assert!(
        OperatingProfile::capture(slot, &current, &[ProfileField::Beep]).is_err(),
        "invalid boolean"
    );
    let mut radio = Radio::new(MockTransport::new());
    for fields in [&[][..], &[ProfileField::Grid, ProfileField::Grid]] {
        assert!(
            OperatingProfile::capture_live(slot, &mut radio, fields)
                .await
                .is_err(),
            "bad selection accepted"
        );
    }
    let profile = OperatingProfile::capture(slot, &current, &[ProfileField::Grid])?;
    let plan = profile.plan(&current)?;
    let blocked = plan.apply_journaled(&mut radio, &store).await;
    assert!(
        matches!(blocked, Err(ProfileError::LiveRequired)),
        "{blocked:?}"
    );
    store.save(&profile)?;
    let path = store.path(slot);
    let mut bytes = fs::read(&path)?;
    *bytes.get_mut(10).ok_or("profile value missing")? ^= 1;
    fs::write(&path, bytes)?;
    assert!(store.load(slot).is_err(), "corrupt slot accepted");
    fs::write(&path, [0; 46])?;
    assert!(store.load(slot).is_err(), "oversized slot accepted");
    complete(&radio);
    fs::remove_dir_all(dir.path())?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn live_profile_guards_neighboring_bytes_and_rolls_back_after_restart() -> TestResult {
    let dir = test_journal()?;
    let store = ProfileStore::new(dir.path());
    let initial = baseline();
    let mut target = initial;
    target[0x62] = 1;
    target[0x71] = 1;
    let mut stale = target;
    stale[0xf5] = 1;
    let mut mock = MockTransport::new();
    session(&mut mock, &target, None);
    session(&mut mock, &initial, None);
    session(&mut mock, &initial, Some((&target, &target)));
    let mut radio = Radio::new(mock);
    let profile =
        OperatingProfile::capture_live(ProfileSlot::Travel, &mut radio, &ProfileField::ALL).await?;
    store.save(&profile)?;
    let preview = profile.preview(&mut radio).await?;
    assert_eq!(preview.changes().len(), 2);
    assert_eq!(
        preview.apply_journaled(&mut radio, &store).await?,
        [preference_page()]
    );
    let blocked = preview.apply_journaled(&mut radio, &store).await;
    assert!(matches!(blocked, Err(ProfileError::Pending)), "{blocked:?}");
    complete(&radio);

    let reopened = ProfileStore::new(dir.path());
    let reviewed = reopened.pending()?.ok_or("missing profile journal")?;
    assert!(reviewed.ready(), "journal missing comparison marker");
    assert_eq!(reviewed.changes(), preview.changes());
    assert_eq!(Some(reviewed.identity()), preview.identity());
    let mut mock = MockTransport::new();
    identify(&mut mock, b"AE SYN00002,K01\r");
    let mut other = Radio::new(mock);
    let wrong = reopened.rollback(&mut other, &reviewed).await;
    assert!(
        matches!(wrong, Err(ProfileError::DifferentRadio)),
        "{wrong:?}"
    );
    complete(&other);

    let mut mock = MockTransport::new();
    session(&mut mock, &stale, None);
    session(&mut mock, &target, None);
    session(&mut mock, &target, Some((&initial, &initial)));
    let mut radio = Radio::new(mock);
    let changed = reopened.rollback(&mut radio, &reviewed).await;
    assert!(
        matches!(changed, Err(ProfileError::StalePage)),
        "{changed:?}"
    );
    assert_eq!(
        reopened.rollback(&mut radio, &reviewed).await?,
        RecoveryOutcome::Restored
    );
    assert!(
        reopened.pending()?.is_none(),
        "rollback did not consume journal"
    );
    complete(&radio);
    fs::remove_dir_all(dir.path())?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn profile_detects_stale_preview_and_retains_journal_after_failed_readback() -> TestResult {
    let dir = test_journal()?;
    let store = ProfileStore::new(dir.path());
    let initial = baseline();
    let mut target = initial;
    target[0x71] = 1;
    let mut stale = initial;
    stale[0xf4] = 1;
    let profile =
        OperatingProfile::capture(ProfileSlot::Mobile, &image(&target)?, &[ProfileField::Beep])?;
    let mut mock = MockTransport::new();
    session(&mut mock, &initial, None);
    session(&mut mock, &stale, None);
    session(&mut mock, &initial, Some((&target, &initial)));
    session(&mut mock, &initial, None);
    let mut radio = Radio::new(mock);
    store.save(&profile)?;
    let plan = profile.preview(&mut radio).await?;
    let stale = plan.apply_journaled(&mut radio, &store).await;
    assert!(matches!(stale, Err(ProfileError::Exchange(_))), "{stale:?}");
    assert!(store.pending()?.is_none(), "failed compare kept journal");
    let interrupted = plan.apply_journaled(&mut radio, &store).await;
    assert!(
        matches!(interrupted, Err(ProfileError::Exchange(_))),
        "{interrupted:?}"
    );
    let journal = store.pending()?.ok_or("missing uncertain write journal")?;
    assert_eq!(
        store.rollback(&mut radio, &journal).await?,
        RecoveryOutcome::Unchanged
    );
    complete(&radio);
    fs::remove_dir_all(dir.path())?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn changed_profile_and_another_radio_block_an_old_live_preview() -> TestResult {
    let dir = test_journal()?;
    let store = ProfileStore::new(dir.path());
    let initial = baseline();
    let mut target = initial;
    target[0x71] = 1;
    let slot = ProfileSlot::Emergency;
    let original = OperatingProfile::capture(slot, &image(&initial)?, &[ProfileField::Beep])?;
    let profile = OperatingProfile::capture(slot, &image(&target)?, &[ProfileField::Beep])?;
    store.save(&profile)?;
    let mut mock = MockTransport::new();
    session(&mut mock, &initial, None);
    session(&mut mock, &initial, None);
    let mut radio = Radio::new(mock);
    let plan = profile.preview(&mut radio).await?;
    store.replace_if(&profile, &original)?;
    let changed = plan.apply_journaled(&mut radio, &store).await;
    assert!(
        matches!(changed, Err(ProfileError::SlotChanged)),
        "{changed:?}"
    );
    let empty = original.preview(&mut radio).await?;
    assert!(
        empty.apply_journaled(&mut radio, &store).await?.is_empty(),
        "unchanged page written"
    );
    complete(&radio);
    store.replace_if(&original, &profile)?;
    let mut mock = MockTransport::new();
    identify(&mut mock, b"AE SYN00002,K01\r");
    let mut radio = Radio::new(mock);
    let different = plan.apply_journaled(&mut radio, &store).await;
    assert!(
        matches!(different, Err(ProfileError::DifferentRadio)),
        "{different:?}"
    );
    assert!(store.pending()?.is_none(), "preflight left a journal");
    complete(&radio);
    fs::remove_dir_all(dir.path())?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn interrupted_profile_marker_preserves_review_but_blocks_rollback() -> TestResult {
    let dir = test_journal()?;
    let store = ProfileStore::new(dir.path());
    let initial = baseline();
    let mut target = initial;
    target[0x71] = 1;
    let profile =
        OperatingProfile::capture(ProfileSlot::Home, &image(&target)?, &[ProfileField::Beep])?;
    let mut mock = MockTransport::new();
    session(&mut mock, &initial, None);
    session(&mut mock, &initial, Some((&target, &target)));
    let mut radio = Radio::new(mock);
    store.save(&profile)?;
    let preview = profile.preview(&mut radio).await?;
    let _written = preview.apply_journaled(&mut radio, &store).await?;
    let path = store.journal();
    let bytes = fs::read(path.path())?;
    let original = bytes
        .strip_suffix(crate::recovery::COMPARED)
        .ok_or("missing comparison marker")?;
    for len in original.len()..bytes.len() {
        fs::write(path.path(), bytes.get(..len).ok_or("missing prefix")?)?;
        let review = store.pending()?.ok_or("missing interrupted profile")?;
        assert!(!review.ready(), "partial marker permitted rollback");
        let result = store.rollback(&mut radio, &review).await;
        assert!(
            matches!(result, Err(ProfileError::Unconfirmed)),
            "{result:?}"
        );
        fs::write(path.path(), bytes.get(..=len).ok_or("missing next prefix")?)?;
        assert!(
            matches!(store.accept(&review), Err(ProfileError::JournalChanged)),
            "accepted a different marker"
        );
        let updated = store.pending()?.ok_or("lost profile journal")?;
        store.accept(&updated)?;
    }
    let mut invalid = original.to_vec();
    invalid.extend(b"COMX");
    fs::write(path.path(), invalid)?;
    assert!(
        matches!(store.pending(), Err(ProfileError::InvalidFile)),
        "bad marker accepted"
    );
    complete(&radio);
    fs::remove_dir_all(dir.path())?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn profile_restart_refuses_unconfirmed_replaced_locked_or_corrupt_journals() -> TestResult {
    use crate::recovery::RecoveryJournal;
    use crate::types::{ModelCode, SerialNumber};
    let dir = test_journal()?;
    let store = ProfileStore::new(dir.path());
    let initial = baseline();
    let mut target = initial;
    target[0x71] = 1;
    let profile =
        OperatingProfile::capture(ProfileSlot::Travel, &image(&target)?, &ProfileField::ALL)?;
    let prepared = profile.prepare(&initial)?;
    let identity = SerialInformation::new(SerialNumber::new("SYN00001")?, ModelCode::new("K01")?);
    let bytes = ProfileRollback::encode(&identity, &prepared);
    let mut radio = Radio::new(MockTransport::new());
    let journal = store.journal();
    drop(journal.create_bytes(&bytes)?);
    let partial = store.pending()?.ok_or("missing interrupted comparison")?;
    assert!(!partial.ready(), "incomplete compare marked ready");
    let rejected = store.rollback(&mut radio, &partial).await;
    assert!(
        matches!(rejected, Err(ProfileError::Unconfirmed)),
        "{rejected:?}"
    );
    store.accept(&partial)?;

    let lock = journal.create_bytes(&bytes)?;
    assert!(store.pending().is_err(), "read active writer's journal");
    RecoveryJournal::confirm_comparison(&lock)?;
    drop(lock);
    let ready = store.pending()?.ok_or("missing confirmed journal")?;
    let rejected = store.rollback(&mut radio, &partial).await;
    assert!(
        matches!(rejected, Err(ProfileError::JournalChanged)),
        "{rejected:?}"
    );
    assert!(
        matches!(store.accept(&partial), Err(ProfileError::JournalChanged)),
        "ignored replacement"
    );
    let mut corrupt = fs::read(journal.path())?;
    assert_eq!(corrupt.len(), 332, "maximum journal length");
    *corrupt.get_mut(50).ok_or("missing page bytes")? ^= 1;
    fs::write(journal.path(), &corrupt)?;
    let rejected = store.rollback(&mut radio, &ready).await;
    assert!(
        matches!(rejected, Err(ProfileError::InvalidFile)),
        "{rejected:?}"
    );
    complete(&radio);
    fs::remove_dir_all(dir.path())?;
    Ok(())
}

#[test]
fn structurally_invalid_slots_are_refused_even_with_correct_checksums() -> TestResult {
    use crate::recovery::checksum;
    let dir = test_journal()?;
    let store = ProfileStore::new(dir.path());
    let slot = ProfileSlot::Home;
    let profile = OperatingProfile::capture(slot, &image(&baseline())?, &[ProfileField::Grid])?;
    store.save(&profile)?;
    let path = store.path(slot);
    let bytes = fs::read(&path)?;
    let header = bytes.get(..9).ok_or("missing profile header")?;
    for bad in [
        &[255, 0][..],
        &[7, 2],
        &[7, 1, 7, 0],
        &[9, 2, 2, 3],
        &[1],
        &[],
    ] {
        let mut malformed = header.to_vec();
        malformed.extend(bad);
        malformed.extend(checksum(&malformed).to_le_bytes());
        fs::write(&path, malformed)?;
        assert!(store.load(slot).is_err(), "accepted invalid fields {bad:?}");
    }
    fs::write(store.path(ProfileSlot::Travel), &bytes)?;
    assert!(
        matches!(
            store.load(ProfileSlot::Travel),
            Err(ProfileError::InvalidFile)
        ),
        "slot substitution"
    );
    fs::remove_dir_all(dir.path())?;
    Ok(())
}
