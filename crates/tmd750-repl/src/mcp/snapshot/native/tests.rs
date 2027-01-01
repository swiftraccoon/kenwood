//! Tests of the backups that were made over native Bluetooth: which reports are
//! taken, and for which writes.

use serde_json::{Value, json};

use super::super::tests::replace;
use super::super::{NOT_CONFIRMED, Provenance, Snapshot, read_document};
use crate::AppResult;
use crate::mcp::backup::REPORT_FORMAT;

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

fn fixture() -> AppResult<Value> {
    over_bluetooth(super::super::tests::fixture())
}

/// The backup `usb` as a report that was made over native Bluetooth, of the
/// radio with the address 01-23-45-67-89-AB. It has only what the loader reads.
pub(in crate::mcp::snapshot) fn over_bluetooth(mut usb: Value) -> AppResult<Value> {
    let backup = usb
        .as_object_mut()
        .ok_or("USB fixture is not an object")?
        .remove("backup")
        .ok_or("USB fixture has no backup")?;
    let endpoint = json!({"address":"01-23-45-67-89-AB","rfcomm_channel":11});
    let identity = backup.get("identity").ok_or("identity missing")?.clone();
    let transcript = json!({"complete":true,"error":null});
    Ok(json!({
        "format_version":REPORT_FORMAT,"operation":{"kind":"configuration_backup"},
        "transport":"native_bluetooth","signal_error":null,"cancelled":false,
        "workflow":{
            "original_endpoint":endpoint,
            "original":{"kind":"configuration_backup","backup":backup,
                "close_error":null,"transcript":transcript},
            "fresh_endpoint":endpoint,
            "fresh_cat":{"identity":identity,"gateway":0,"operation_error":null,
                "close_error":null,"capture_error":null,"cancelled":false,
                "transcript":transcript},
            "settle_error":null
        }
    }))
}

fn remove(document: &mut Value, path: &str) -> TestResult {
    let (parent, field) = path.rsplit_once('/').ok_or("invalid fixture pointer")?;
    let _removed = document
        .pointer_mut(parent)
        .and_then(Value::as_object_mut)
        .ok_or("fixture parent missing")?
        .remove(field)
        .ok_or("fixture field missing")?;
    Ok(())
}

fn load(document: &Value) -> AppResult<Snapshot> {
    read_document(serde_json::to_vec(document)?.as_slice())?.into_snapshot()
}

#[test]
fn a_failed_check_after_the_session_is_named_as_the_reason() -> TestResult {
    let mut document = fixture()?;
    replace(&mut document, "/workflow/fresh_cat/identity", Value::Null)?;
    replace(&mut document, "/workflow/fresh_cat/gateway", Value::Null)?;
    replace(
        &mut document,
        "/workflow/fresh_cat/operation_error",
        json!({"message":"ID timed out after 1500ms","causes":[]}),
    )?;
    let error = load(&document).err().ok_or("it was accepted")?;
    let expected = "the check after the session failed: ID timed out after 1500ms";
    assert!(error.to_string().contains(expected), "{error}");
    Ok(())
}

#[test]
fn an_answer_that_is_not_in_the_report_is_not_assumed() -> TestResult {
    let source = fixture()?;
    for field in ["identity", "gateway"] {
        let path = format!("/workflow/fresh_cat/{field}");
        let mut absent = source.clone();
        remove(&mut absent, &path)?;
        let mut empty = source.clone();
        replace(&mut empty, &path, Value::Null)?;
        for document in [absent, empty] {
            let error = load(&document).err().ok_or("it was accepted")?;
            assert!(
                error.to_string().contains(NOT_CONFIRMED),
                "{field}: {error}"
            );
        }
    }
    Ok(())
}

#[test]
fn duplicate_source_and_nested_fields_retain_specific_rejection() -> TestResult {
    let encoded = serde_json::to_string(&fixture()?)?;
    let object = encoded.strip_prefix('{').ok_or("fixture object missing")?;
    for (field, value) in [
        ("transport", "\"native_bluetooth\""),
        ("format_version", "5"),
    ] {
        let duplicate = format!("{{\"{field}\":{value},{object}");
        let error = read_document(duplicate.as_bytes())
            .err()
            .ok_or("duplicate top-level field was normalized")?;
        assert!(
            error
                .to_string()
                .contains(&format!("duplicate field `{field}`")),
            "duplicate source field must retain its exact schema error: {error}"
        );
    }
    let nested = encoded.replacen(
        "\"operation_error\":null",
        "\"operation_error\":null,\"operation_error\":null",
        1,
    );
    assert_ne!(nested, encoded, "nested duplicate fixture must change");
    let error = read_document(nested.as_bytes())
        .err()
        .ok_or("duplicate nested failure field was normalized")?;
    assert!(
        error
            .to_string()
            .contains("duplicate field `operation_error`"),
        "nested duplicate must retain its exact schema error: {error}"
    );
    Ok(())
}

#[test]
fn native_snapshot_preserves_bytes_and_cannot_supply_usb_write_provenance() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("native.json");
    let bytes = serde_json::to_vec(&fixture()?)?;
    std::fs::write(&path, &bytes)?;
    let snapshot = Snapshot::load(&path)?;
    assert_eq!(snapshot.identity().firmware.as_str(), "1.02");
    assert!(matches!(
        &snapshot.provenance,
        Provenance::NativeBluetooth { address, channel }
            if address.as_str() == "01-23-45-67-89-AB" && channel.get() == 11
    ));
    assert_eq!(
        snapshot
            .configuration()
            .bytes(kenwood_tmd750::types::Region::new(8, 48)?)?,
        [0x42; 40]
    );
    assert!(snapshot.configuration().is_standard());
    let error = Snapshot::load_for_usb_write(&path)
        .err()
        .ok_or("native evidence incorrectly authorized a USB write source")?;
    assert!(
        error.to_string().contains("requires a USB backup"),
        "{error}"
    );
    assert_eq!(std::fs::read(&path)?, bytes);

    let usb = directory.path().join("usb.json");
    std::fs::write(&usb, serde_json::to_vec(&super::super::tests::fixture())?)?;
    assert!(matches!(
        Snapshot::load_for_usb_write(&usb)?.provenance,
        Provenance::Usb
    ));
    Ok(())
}

#[test]
fn native_writes_load_only_native_backups_and_learn_their_address() -> TestResult {
    let directory = tempfile::tempdir()?;
    let native = directory.path().join("native.json");
    std::fs::write(&native, serde_json::to_vec(&fixture()?)?)?;
    let (snapshot, address) = Snapshot::load_for_native_write(&native)?;
    assert_eq!(address.as_str(), "01-23-45-67-89-AB");
    assert_eq!(snapshot.identity().firmware.as_str(), "1.02");
    let usb = directory.path().join("usb.json");
    std::fs::write(&usb, serde_json::to_vec(&super::super::tests::fixture())?)?;
    let error = Snapshot::load_for_native_write(&usb)
        .err()
        .ok_or("a USB backup names no Bluetooth address to write to")?;
    assert!(
        error.to_string().contains("native Bluetooth backup"),
        "{error}"
    );
    Ok(())
}

#[test]
fn a_report_of_another_kind_and_a_cancelled_run_are_refused() -> TestResult {
    let source = fixture()?;
    for (path, value) in [
        ("/format_version", json!(REPORT_FORMAT - 1)),
        ("/format_version", json!(REPORT_FORMAT + 1)),
        ("/operation/kind", json!("fixed_mcp")),
        ("/transport", json!("usb")),
        ("/cancelled", json!(true)),
        ("/workflow/fresh_cat/cancelled", json!(true)),
        ("/workflow/original/transcript/complete", json!(false)),
        ("/workflow/fresh_cat/transcript/complete", json!(false)),
    ] {
        let mut document = source.clone();
        replace(&mut document, path, value)?;
        assert!(load(&document).is_err(), "accepted with {path}");
    }
    Ok(())
}

#[test]
fn every_error_is_refused_and_so_is_a_report_that_does_not_mention_one() -> TestResult {
    let source = fixture()?;
    for path in [
        "/signal_error",
        "/workflow/settle_error",
        "/workflow/original/close_error",
        "/workflow/original/transcript/error",
        "/workflow/fresh_cat/operation_error",
        "/workflow/fresh_cat/close_error",
        "/workflow/fresh_cat/capture_error",
        "/workflow/fresh_cat/transcript/error",
    ] {
        let mut failed = source.clone();
        replace(&mut failed, path, json!({"message":"failure","causes":[]}))?;
        assert!(load(&failed).is_err(), "accepted with {path}");
        let mut absent = source.clone();
        remove(&mut absent, path)?;
        assert!(load(&absent).is_err(), "accepted without {path}");
    }
    Ok(())
}

#[test]
fn a_backup_is_read_whichever_gateway_mode_it_was_made_in() -> TestResult {
    for mode in [0, 1, 2] {
        let mut document = fixture()?;
        replace(&mut document, "/workflow/fresh_cat/gateway", json!(mode))?;
        let _snapshot = load(&document)?;
    }
    Ok(())
}

#[test]
fn the_address_and_the_channel_are_those_of_the_report() -> TestResult {
    let with = |field: &str, value: Value| -> AppResult<Value> {
        let mut document = fixture()?;
        for endpoint in ["original_endpoint", "fresh_endpoint"] {
            let path = format!("/workflow/{endpoint}/{field}");
            replace(&mut document, &path, value.clone())?;
        }
        Ok(document)
    };
    assert!(matches!(
        load(&with("rfcomm_channel", json!(19))?)?.provenance,
        Provenance::NativeBluetooth { channel, .. } if channel.get() == 19
    ));
    for (field, value) in [
        ("rfcomm_channel", json!(0)),
        ("address", json!("the name of a radio")),
    ] {
        assert!(load(&with(field, value)?).is_err(), "accepted the {field}");
    }
    Ok(())
}

#[test]
fn identity_and_selected_endpoint_must_match_every_phase() -> TestResult {
    let source = fixture()?;
    for (path, value) in [
        (
            "/workflow/original_endpoint/address",
            json!("01-23-45-67-89-AC"),
        ),
        ("/workflow/fresh_endpoint/rfcomm_channel", json!(12)),
        ("/workflow/original/backup/identity/model", json!("TH-D75")),
        ("/workflow/original/backup/identity/firmware", json!("1.03")),
        ("/workflow/fresh_cat/identity/radio_type", json!("E,2,1")),
    ] {
        let mut document = source.clone();
        replace(&mut document, path, value)?;
        assert!(load(&document).is_err(), "admitted mismatch at {path}");
    }
    Ok(())
}

/// Whether a radio can be written is for the library to say.
#[test]
fn a_backup_of_any_firmware_and_type_loads() -> TestResult {
    for (field, value) in [("firmware", "1.03"), ("radio_type", "E,2,1")] {
        let mut document = fixture()?;
        for phase in ["original/backup", "fresh_cat"] {
            let path = format!("/workflow/{phase}/identity/{field}");
            replace(&mut document, &path, json!(value))?;
        }
        let snapshot = load(&document)?;
        let identity = snapshot.identity();
        let loaded = [identity.firmware.as_str(), identity.radio_type.as_str()];
        assert!(loaded.contains(&value), "{loaded:?}");
        assert!(snapshot.configuration().is_standard(), "{value}");
    }
    Ok(())
}

#[test]
fn native_backup_cannot_promote_partial_or_malformed_configuration_pages() -> TestResult {
    let source = fixture()?;
    for mutation in 0..5 {
        let mut document = source.clone();
        let segments = document
            .pointer_mut("/workflow/original/backup/segments")
            .and_then(Value::as_array_mut)
            .ok_or("segments missing")?;
        match mutation {
            0 => {
                let _removed = segments.pop();
            }
            1 => segments.swap(0, 1),
            2 => segments.push(segments.first().ok_or("first segment missing")?.clone()),
            3 => replace(
                segments.first_mut().ok_or("first segment missing")?,
                "/length",
                json!(41),
            )?,
            _ => replace(
                segments.first_mut().ok_or("first segment missing")?,
                "/data",
                json!([66]),
            )?,
        }
        assert!(
            load(&document).is_err(),
            "admitted invalid page mutation {mutation}"
        );
    }
    for (path, value) in [
        (
            "/workflow/original/backup/complete_configuration",
            json!(false),
        ),
        ("/workflow/original/backup/entry_reply", json!([48, 77, 13])),
        ("/workflow/original/backup/exit", json!("recovery_required")),
        (
            "/workflow/original/backup/outcome/status",
            json!("cancelled"),
        ),
    ] {
        let mut document = source.clone();
        replace(&mut document, path, value)?;
        assert!(load(&document).is_err(), "admitted failed backup at {path}");
    }
    Ok(())
}

#[test]
fn a_report_that_mixes_both_connections_is_refused() -> TestResult {
    let mut usb = super::super::tests::fixture();
    let object = usb.as_object_mut().ok_or("USB object missing")?;
    let _previous = object.insert("transport".to_owned(), json!("native_bluetooth"));
    assert!(load(&usb).is_err(), "a USB report with the native word");

    for field in ["transport", "cancelled"] {
        let mut native = fixture()?;
        remove(&mut native, &format!("/{field}"))?;
        assert!(load(&native).is_err(), "a native report without {field}");
    }
    Ok(())
}
