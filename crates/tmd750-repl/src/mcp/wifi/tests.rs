use super::*;
use crate::mcp::backup::{REPORT_FORMAT, WIFI_FORMAT};
use crate::mcp::snapshot::tests::{patched_fixture, replace, write_new};
use serde_json::json;
use std::collections::BTreeMap;

type TestResult = AppResult<()>;

fn fixture() -> AppResult<Value> {
    let mut report = patched_fixture(&BTreeMap::from([(10, 0)]))?;
    replace(&mut report, "/operation", json!("wifi_backup"))?;
    replace(&mut report, "/format_version", json!(WIFI_FORMAT))?;
    let pages: Vec<_> = MemoryPart::AccessPoints
        .pages()
        .into_iter()
        .map(|page| {
            let mut data = vec![0_u8; page.len()];
            for entry in data.as_chunks_mut::<128>().0 {
                entry[32] = 1;
                entry[97] = 1;
                entry[98] = 0x42;
            }
            json!({"address":page.address().as_u32(),"length":page.len(),"data":data})
        })
        .collect();
    let _previous = report
        .get_mut("backup")
        .and_then(Value::as_object_mut)
        .ok_or("backup")?
        .insert("access_points".to_owned(), Value::Array(pages));
    Ok(report)
}

fn edit(flags: &[&str]) -> AppResult<Edit> {
    let request = WifiRequest::try_parse_from(
        ["wifi", "preview", "--backup", "file", "--slot", "6"]
            .into_iter()
            .chain(flags.iter().copied()),
    )?;
    let Command::Preview(edit) = request.command else {
        return Err("expected preview".into());
    };
    Ok(edit)
}

#[test]
fn incomplete_or_mislabelled_networks_are_refused() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut report = fixture()?;
    let check = |name: &str, document: &Value| -> TestResult {
        let path = dir.path().join(name);
        write_new(&path, document)?;
        assert!(Snapshot::load_wifi(&path).is_err(), "{name}");
        Ok(())
    };
    let mut mislabeled = report.clone();
    replace(&mut mislabeled, "/operation", json!("configuration_backup"))?;
    replace(&mut mislabeled, "/format_version", json!(REPORT_FORMAT))?;
    check("standard", &mislabeled)?;
    assert!(
        Snapshot::load(&dir.path().join("standard")).is_err(),
        "no export through a standard report"
    );
    let complete = "/post_exit_verification/transcript/complete";
    replace(&mut report, complete, json!(false))?;
    check("no-cat", &report)?;
    replace(&mut report, complete, json!(true))?;
    let key = "/backup/access_points";
    report
        .pointer_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or("pages")?
        .reverse();
    check("reordered", &report)?;
    report
        .pointer_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or("pages")?
        .reverse();
    replace(
        &mut report,
        "/backup/access_points/3/data",
        json!(vec![0; 127]),
    )?;
    check("short", &report)?;
    replace(&mut report, key, json!([]))?;
    check("missing", &report)
}

#[test]
fn password_input_is_bounded_and_private() -> TestResult {
    let password = "a".repeat(64);
    assert!(
        read_password(format!("{password}\r\n").as_bytes())? == password,
        "full length"
    );
    assert!(
        read_password(b" abc \n".as_slice())? == " abc ",
        "spaces retained"
    );
    for invalid in [
        "",
        "\n",
        "private\nsecond",
        "private\0",
        "private\r",
        &"p".repeat(65),
    ] {
        let result = read_password(invalid.as_bytes());
        let Err(error) = result else {
            return Err("unexpected password".into());
        };
        assert!(!format!("{error:?}").contains("private"), "error redacted");
    }
    Ok(())
}

#[test]
fn a_network_change_guards_every_slot_and_hides_the_password() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("report.json");
    write_new(&path, &fixture()?)?;
    let snapshot = Snapshot::load_wifi(&path)?;
    assert!(Snapshot::load(&path).is_err(), "no standard restore");
    let selection = edit(&[
        "--ssid",
        "Test",
        "--security",
        "mixed",
        "--password-stdin",
        "--auto-reconnect",
        "off",
    ])?;
    let prepared = selection.prepare(&snapshot, b"sample pass\n".as_slice())?;
    assert_eq!(summary(&prepared.before, 6), "empty", "no network yet");
    assert_eq!(
        summary(&prepared.after, 6),
        "\"Test\" mixed, Auto Reconnect off",
        "printed fields"
    );
    let network = prepared.after.get(6).ok_or("a network in slot 6")?;
    assert!(network.password() == "sample pass", "newline stripped");
    assert!(prepared.changed(), "one page changes");
    assert_eq!(prepared.pages.len(), 4, "all networks guarded");
    assert!(
        prepared.pages.iter().take(3).all(PageReplacement::is_noop),
        "three comparison pages"
    );
    let last = prepared.pages.last().ok_or("page for slot 6")?;
    assert_eq!(last.replacement().len(), 128, "short page");
    assert_eq!(last.replacement().get(98), Some(&0x42), "opaque byte");
    assert!(
        !format!("{prepared:?}").contains("sample pass"),
        "no debug password"
    );
    let result = edit(&["--ssid", "Another", "--security", "wpa2"])?
        .network(Some(network), io::empty())
        .map(|_network| ());
    assert!(result.is_err(), "a new name needs a new password");
    let network = edit(&["--auto-reconnect", "on"])?.network(Some(network), io::empty())?;
    assert!(
        network.auto_reconnect() && network.password() == "sample pass",
        "password retained"
    );
    let network = edit(&["--security", "open"])?.network(Some(&network), io::empty())?;
    assert!(network.password().is_empty(), "open removes password");
    let network = edit(&[
        "--ssid",
        "Next",
        "--security",
        "open",
        "--auto-reconnect",
        "off",
    ])?
    .network(Some(&network), io::empty())?;
    assert_eq!(
        (network.ssid(), network.auto_reconnect()),
        ("Next".to_owned(), false),
        "another open network"
    );
    assert!(
        !edit(&["--clear"])?
            .prepare(&snapshot, io::empty())?
            .changed(),
        "empty slot is unchanged"
    );
    Ok(())
}

#[test]
fn an_empty_slot_needs_a_whole_network() -> TestResult {
    for flags in [
        &["--auto-reconnect", "off"][..],
        &["--security", "open"],
        &["--ssid", "Test"],
        &["--ssid", "", "--security", "open"],
        &["--ssid", "Test", "--security", "wpa2"],
        &["--ssid", "Test", "--security", "open", "--password-stdin"],
    ] {
        let result = edit(flags)?.network(None, b"password".as_slice());
        assert!(result.is_err(), "{flags:?}: {result:?}");
    }
    let open = edit(&["--ssid", "Test", "--security", "open"])?.network(None, io::empty())?;
    assert!(open.auto_reconnect(), "a new network starts with on");
    assert_eq!(open.ssid(), "Test", "an open network needs no password");
    Ok(())
}

/// The operation panel may run a WPA2 password of 64 characters as a command
/// when it is no key.
#[test]
fn a_wpa2_password_has_to_fit() -> TestResult {
    let (key, text) = ("0aF9".repeat(16), "a b;".repeat(16));
    for (security, password, is_taken) in [
        ("wpa2", "7 chars", false),
        ("wpa2", "a b;a b;", true),
        ("wpa2", key.as_str(), true),
        ("wpa2", text.as_str(), false),
        ("mixed", text.as_str(), true),
        ("wpa3", text.as_str(), true),
    ] {
        let flags = ["--ssid", "Test", "--security", security, "--password-stdin"];
        let network = edit(&flags)?.network(None, password.as_bytes());
        assert_eq!(network.is_ok(), is_taken, "{security}: {password}");
    }
    // The password that stays has to fit the new security, too.
    let mixed = AccessPoint::new("Test", AccessPointSecurity::WpaPskSae, &text)?;
    let refused = edit(&["--security", "wpa2"])?.network(Some(&mixed), io::empty());
    assert!(refused.is_err(), "{refused:?}");
    let _wpa3 = edit(&["--security", "wpa3"])?.network(Some(&mixed), io::empty())?;
    Ok(())
}

#[test]
fn a_slot_that_cannot_be_read_is_shown_and_can_be_replaced() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("report.json");
    let mut report = fixture()?;
    // Slot 6 has the last page for itself. Its name has a control character.
    replace(&mut report, "/backup/access_points/3/data/0", json!(1))?;
    replace(&mut report, "/backup/access_points/3/data/1", json!(0))?;
    replace(&mut report, "/backup/access_points/3/data/2", json!(65))?;
    write_new(&path, &report)?;
    let snapshot = Snapshot::load_wifi(&path)?;
    let networks = AccessPointList::read(snapshot.configuration())?;
    let shown = summary(&networks, 6);
    assert!(shown.starts_with("cannot be read: the name"), "{shown}");
    assert_eq!(summary(&networks, 5), "empty", "the reason is of slot 6");
    let edit = edit(&["--ssid", "Test", "--security", "open"])?;
    let prepared = edit.prepare(&snapshot, io::empty())?;
    assert_eq!(
        summary(&prepared.after, 6),
        "\"Test\" open, Auto Reconnect on",
        "the new network"
    );
    Ok(())
}

#[test]
fn wifi_arguments_require_the_slot_confirmation_and_port() -> TestResult {
    let preview = ["wifi", "preview", "--backup", "report.json", "--slot"];
    for flags in [
        &["7", "--clear"][..],
        &["0", "--clear", "--password-stdin"],
        &["0", "--password", "secret"],
    ] {
        assert!(
            WifiRequest::try_parse_from(preview.iter().chain(flags)).is_err(),
            "invalid arguments"
        );
    }
    let apply = [
        "wifi",
        "apply",
        "--backup",
        "report.json",
        "--slot",
        "0",
        "--clear",
    ];
    assert!(
        WifiRequest::try_parse_from(apply).is_err(),
        "requires --apply"
    );
    let request = WifiRequest::try_parse_from(apply.into_iter().chain(["--apply"]))?;
    assert!(run_offline(&request).is_none(), "apply needs a radio");
    assert!(
        request.validate_endpoint_selection(false).is_err(),
        "no default USB port"
    );
    request.validate_endpoint_selection(true)?;
    Ok(())
}
