//! Restores planned from two backup reports: the pages and kept settings, the
//! journal description and the endpoint gate.

use std::path::Path;

use kenwood_tmd750::Identity;
use kenwood_tmd750::file::D750Header;
use kenwood_tmd750::types::{FirmwareIdentity, RadioModel, RadioType};

use super::*;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// What the layout of the memory and the profile in use are in every backup and
/// file here. The other bytes are the fixture's.
const BASE: [(u32, u8); 2] = [(0xA, 0), (0x4_F009, 0)];

/// A standard backup named `name` whose bytes are the fixture's except [`BASE`]
/// and the patched ones.
fn backup(directory: &Path, name: &str, patches: &[(u32, u8)]) -> Result<PathBuf, TestError> {
    let patches = BASE.iter().chain(patches).copied().collect();
    let document = crate::mcp::snapshot::tests::patched_fixture(&patches)?;
    let path = directory.join(name);
    crate::mcp::snapshot::tests::write_new(&path, &document)?;
    Ok(path)
}

/// The settings in the backup `path`.
fn settings_of(path: &Path) -> Result<Settings, TestError> {
    Ok(Settings::new(
        Snapshot::load(path)?.configuration().clone(),
    )?)
}

/// Bluetooth is on and the radio in APRS mode in the restored backup, but
/// nothing turns them on in the radio. The display stays with the DV Gateway
/// Mode, whose byte is that of the fixture and so not off.
#[test]
fn a_restore_writes_the_changed_pages_and_keeps_the_operating_modes() -> TestResult {
    const BLUETOOTH: u32 = 0x5_0535;
    const TNC_MODE: u32 = 0x5_0198;
    const ONE_BAND_SHOWN: u32 = 0x5_0196;
    let directory = tempfile::tempdir()?;
    let now = [(BLUETOOTH, 0), (TNC_MODE, 0), (ONE_BAND_SHOWN, 0)];
    let current = backup(directory.path(), "current.json", &now)?;
    let then = [(BLUETOOTH, 1), (TNC_MODE, 1), (ONE_BAND_SHOWN, 1)];
    let target = backup(
        directory.path(),
        "target.json",
        &[&[(0x40, 0x31)][..], &then].concat(),
    )?;
    let selection = RestoreSelection {
        backup: current.clone(),
        from: Some(target.clone()),
        from_file: None,
    };
    let radio = settings_of(&current)?;
    let plan = selection.prepare(&radio)?;
    let pages: Vec<u32> = plan
        .replacements()
        .iter()
        .map(|replacement| replacement.page().address().as_u32())
        .collect();
    assert_eq!(pages, [0x38]);
    assert_eq!(changed_bytes(&plan), 1);
    assert_eq!(
        description(&radio, &plan, &selection.source()?).get("restore"),
        Some(&json!({
            "source": "backup",
            "from": target.display().to_string(),
            "pages": 1,
            "changed_bytes": 1,
            "kept": [
                {"setting": "TncMode", "slot": 0, "before": "Off", "after": "APRS"},
                {"setting": "Bluetooth", "slot": 0, "before": "Off", "after": "On"},
            ],
            "kept_displays": [0],
        }))
    );
    let unchanged = RestoreSelection {
        backup: current.clone(),
        from: Some(current),
        from_file: None,
    }
    .prepare(&radio)?;
    assert_eq!(unchanged.replacements(), []);
    Ok(())
}

/// A full `.d750` file for `radio_type` holding the fixture backup's bytes,
/// `0xFF` elsewhere, [`BASE`] and the patched bytes.
fn d750(directory: &Path, radio_type: &str, patches: &[(u32, u8)]) -> Result<PathBuf, TestError> {
    let mut image = vec![0xFF_u8; kenwood_tmd750::types::IMAGE_LENGTH];
    let document = crate::mcp::snapshot::tests::fixture();
    let segments = document
        .get("backup")
        .and_then(|backup| backup.get("segments"))
        .and_then(Value::as_array)
        .ok_or("fixture segments")?;
    for segment in segments {
        let address = segment
            .get("address")
            .and_then(Value::as_u64)
            .ok_or("segment address")?;
        let data = segment
            .get("data")
            .and_then(Value::as_array)
            .ok_or("segment data")?;
        for (offset, value) in (usize::try_from(address)?..).zip(data) {
            if let Some(byte) = image.get_mut(offset) {
                *byte = u8::try_from(value.as_u64().ok_or("a byte")?)?;
            }
        }
    }
    for (address, value) in BASE.iter().chain(patches) {
        if let Some(byte) = image.get_mut(usize::try_from(*address)?) {
            *byte = *value;
        }
    }
    let identity = Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.02")?,
        radio_type: RadioType::new(radio_type)?,
    };
    let header = D750Header::new(D750Layout::Program, &identity)?;
    let path = directory.join(format!("{radio_type}.d750"));
    std::fs::write(&path, D750File::new(header, image)?.to_bytes())?;
    Ok(path)
}

#[test]
fn a_d750_file_restores_the_bytes_it_holds_for_the_radio_type() -> TestResult {
    let directory = tempfile::tempdir()?;
    let current = backup(directory.path(), "current.json", &[])?;
    let file = d750(directory.path(), "K,2,1", &[(0x40, 0x31)])?;
    let selection = RestoreSelection {
        backup: current.clone(),
        from: None,
        from_file: Some(file),
    };
    let radio = settings_of(&current)?;
    let plan = selection.prepare(&radio)?;
    assert_eq!(changed_bytes(&plan), 1);
    assert_eq!(
        description(&radio, &plan, &selection.source()?)
            .get("restore")
            .and_then(|restore| restore.get("source")),
        Some(&json!("d750"))
    );
    let other = RestoreSelection {
        backup: current.clone(),
        from: None,
        from_file: Some(d750(directory.path(), "E,2,1", &[])?),
    }
    .prepare(&radio);
    assert!(
        matches!(&other, Err(error) if error.to_string().contains("different radios")),
        "{:?}",
        other.err().map(|error| error.to_string())
    );
    let neither = RestoreSelection {
        backup: current,
        from: None,
        from_file: None,
    };
    assert!(
        matches!(neither.source(), Err(error) if error.to_string().contains("--from-file")),
        "a source is required"
    );
    Ok(())
}

#[test]
fn apply_requires_apply_an_explicit_port_and_one_source() -> TestResult {
    let arguments = |extra: &[&str]| {
        ["mcp", "restore", "apply", "--backup", "now.json"]
            .iter()
            .chain(extra)
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>()
    };
    assert!(
        crate::mcp::parse(&arguments(&[
            "--from",
            "a.json",
            "--from-file",
            "b.d750",
            "--apply"
        ]))
        .is_err(),
        "--from conflicts with --from-file"
    );
    assert!(
        crate::mcp::parse(&arguments(&["--from", "then.json"])).is_err(),
        "--apply is required"
    );
    let request = crate::mcp::parse(&arguments(&["--from", "then.json", "--apply"]))?;
    let refused = request.validate_endpoint_selection(false);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("--port")),
        "{refused:?}"
    );
    request.validate_endpoint_selection(true)?;
    Ok(())
}
