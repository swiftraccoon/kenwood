//! Offline RX history listing: the lines a `.d750` file's history and
//! positions print, the source options, and the coverage error of a standard
//! backup.

use std::path::Path;

use kenwood_tmd750::Identity;
use kenwood_tmd750::file::{D750File, D750Header, D750Layout};
use kenwood_tmd750::memory::rx_history::{RX_HISTORY_RECORD_SIZE, RX_POSITION_RECORD_SIZE};
use kenwood_tmd750::types::{FirmwareIdentity, RadioModel, RadioType};

use super::*;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// The empty-slot form.
const EMPTY: &str = "ffffffffffffffff000000000000000000000000000000000000000000000000000000000000000000000000ffffffffffff0000000000000000000000000000000000000000ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
/// `N0CALL` calling `CQCQCQ` through `W1AW   B` and `W1AW   G` at
/// 2026-09-13 13:37:11, with no suffix or message.
const PLAIN: &str = "7f000000ffffffff4e3043414c4c2020202020204351435143512020573141572020204257314157202020471a090d0d250b20202020202020202020202020202020202020200000000000ff00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
/// `N0CALL` with suffix `D750` calling `CQCQCQ` direct at 2026-09-21
/// 23:05:36 with a twenty-character message.
const MESSAGE: &str = "7f000000ffffffff4e3043414c4c2020443735304351435143512020444952454354202044495245435420201a091517052454657374206d65737361676520323020636861720000000000ff00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
/// The received-position record of a call that carried no position.
const NO_POSITION: &str = "41420f00ffffffffffffffffffffffff000000000000000000000000000000000000000000000000000000000000000000000000ff000000ffffffffffffffff";
/// An invented position, 47 degrees 12.3400 minutes and 8 degrees 25.6700
/// minutes, locator `JN47FE`, symbol `/>` and text `Test position text`.
const POSITION: &str = "f7ffffff2f0c480d08192c1affffffff004a4e343746450000000c22005465737420706f736974696f6e20746578742020002f3e03000000ffffffffffffffff";
/// An invented position, 10 degrees and 20 degrees, locator `KK00AA`,
/// symbol `/-` and a text of spaces.
const BLANK_TEXT: &str = "f7ffffff0a00000014000000ffffffff004b4b303041410000000705002020202020202020202020202020202020202020002f2d03000000ffffffffffffffff";

fn hex(text: &str) -> Result<Vec<u8>, TestError> {
    (0..text.len())
        .step_by(2)
        .map(|index| {
            let digits = text.get(index..index + 2).ok_or("an even digit count")?;
            Ok(u8::from_str_radix(digits, 16)?)
        })
        .collect()
}

/// A `.d750` file of the radio with the memory `image`.
fn file(image: Vec<u8>) -> Result<Vec<u8>, TestError> {
    let identity = Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.02")?,
        radio_type: RadioType::new("K,2,1")?,
    };
    let header = D750Header::new(D750Layout::Radio, &identity)?;
    Ok(D750File::new(header, image)?.to_bytes())
}

/// A radio-layout `.d750` in `directory` whose history holds `records` at
/// their slots and the empty-slot form in every other slot, and whose
/// position table holds `positions` at their slots and the no-position form
/// in every other record's slot.
fn d750(
    directory: &Path,
    records: &[(usize, Vec<u8>)],
    positions: &[(usize, Vec<u8>)],
) -> Result<PathBuf, TestError> {
    let mut image = vec![0xFF; D750Layout::Radio.image_size()];
    let empty = hex(EMPTY)?;
    let no_position = hex(NO_POSITION)?;
    let (history, table) = (0x2_0000, 0x2_3400);
    let at = |stored: &[(usize, Vec<u8>)], slot: usize| {
        stored
            .iter()
            .find(|(index, _)| *index == slot)
            .map(|(_, bytes)| bytes.clone())
    };
    for slot in 0..100 {
        let start = history + slot * RX_HISTORY_RECORD_SIZE;
        let record = at(records, slot);
        image
            .get_mut(start..start + RX_HISTORY_RECORD_SIZE)
            .ok_or("a slot inside the image")?
            .copy_from_slice(record.as_ref().unwrap_or(&empty));
        if record.is_some() {
            let start = table + slot * RX_POSITION_RECORD_SIZE;
            image
                .get_mut(start..start + RX_POSITION_RECORD_SIZE)
                .ok_or("a position inside the image")?
                .copy_from_slice(&at(positions, slot).unwrap_or_else(|| no_position.clone()));
        }
    }
    let path = directory.join("radio.d750");
    std::fs::write(&path, file(image)?)?;
    Ok(path)
}

/// `mcp dstar-history` with `arguments`.
fn parse(arguments: &[&str]) -> Result<DstarHistoryRequest, TestError> {
    let arguments: Vec<String> = ["mcp", "dstar-history"]
        .iter()
        .chain(arguments)
        .map(|word| (*word).to_owned())
        .collect();
    match crate::mcp::parse(&arguments)? {
        crate::mcp::McpCommand::DstarHistory(request) => Ok(request),
        other => Err(format!("parsed {other:?}").into()),
    }
}

#[test]
fn a_d750_files_history_lists_each_record_in_slot_order() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = d750(
        directory.path(),
        &[(0, hex(PLAIN)?), (16, hex(MESSAGE)?)],
        &[],
    )?;
    let request = parse(&["list", "--file", &path.to_string_lossy()])?;
    let DstarHistoryCommand::List(list) = &request.command;
    assert_eq!(
        lines(&list.history()?),
        [
            "2 of 100 RX history slots hold a record.",
            "  0  2026-09-13 13:37:11  N0CALL  UR CQCQCQ  RPT1 W1AW   B  RPT2 W1AW   G",
            " 16  2026-09-21 23:05:36  N0CALL/D750  UR CQCQCQ  RPT1 DIRECT  RPT2 DIRECT  message \"Test message 20 char\"",
        ],
        "padding is trimmed and an empty suffix or message is left out"
    );
    run(&request)?;
    Ok(())
}

#[test]
fn a_record_whose_call_carried_a_position_is_followed_by_it() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = d750(
        directory.path(),
        &[(0, hex(PLAIN)?), (1, hex(MESSAGE)?), (2, hex(PLAIN)?)],
        &[(0, hex(POSITION)?), (2, hex(BLANK_TEXT)?)],
    )?;
    let request = parse(&["list", "--file", &path.to_string_lossy()])?;
    let DstarHistoryCommand::List(list) = &request.command;
    assert_eq!(
        lines(&list.history()?),
        [
            "3 of 100 RX history slots hold a record.",
            "  0  2026-09-13 13:37:11  N0CALL  UR CQCQCQ  RPT1 W1AW   B  RPT2 W1AW   G",
            "     position JN47FE  latitude 47 12.3400'  longitude 8 25.6700'  symbol />  text \"Test position text\"",
            "  1  2026-09-21 23:05:36  N0CALL/D750  UR CQCQCQ  RPT1 DIRECT  RPT2 DIRECT  message \"Test message 20 char\"",
            "  2  2026-09-13 13:37:11  N0CALL  UR CQCQCQ  RPT1 W1AW   B  RPT2 W1AW   G",
            "     position KK00AA  latitude 10 00.0000'  longitude 20 00.0000'  symbol /-",
        ],
        "a call that carried no position has no position line, and a text of spaces is left out"
    );
    run(&request)?;
    Ok(())
}

#[test]
fn a_malformed_record_is_refused_with_its_slot() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut malformed = hex(PLAIN)?;
    *malformed.get_mut(8).ok_or("the MY callsign")? = 0x07;
    let path = d750(directory.path(), &[(3, malformed)], &[])?;
    let refused = run(&parse(&["list", "--file", &path.to_string_lossy()])?);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("RX history slot 3")),
        "{refused:?}"
    );
    let mut mismatch = hex(POSITION)?;
    mismatch
        .get_mut(17..23)
        .ok_or("the locator")?
        .copy_from_slice(b"JN47FF");
    let other = tempfile::tempdir()?;
    let path = d750(other.path(), &[(5, hex(PLAIN)?)], &[(5, mismatch)])?;
    let refused = run(&parse(&["list", "--file", &path.to_string_lossy()])?);
    assert!(
        matches!(
            &refused,
            Err(error) if error.to_string().contains("RX history slot 5")
                && error.to_string().contains("locator")
        ),
        "{:?}",
        refused.err().map(|error| error.to_string())
    );
    Ok(())
}

#[test]
fn a_file_without_the_history_is_refused() -> TestResult {
    let directory = tempfile::tempdir()?;
    for fill in [0xFF, 0x00] {
        let path = directory.path().join(format!("{fill}.d750"));
        std::fs::write(&path, file(vec![fill; D750Layout::Radio.image_size()])?)?;
        let refused = run(&parse(&["list", "--file", &path.to_string_lossy()])?);
        assert!(
            matches!(&refused, Err(error) if error.to_string().contains("Menu 800 wrote")),
            "{:?}",
            refused.err().map(|error| error.to_string())
        );
    }
    Ok(())
}

#[test]
fn a_standard_backup_reports_the_uncovered_history() -> TestResult {
    let directory = tempfile::tempdir()?;
    let backup = directory.path().join("report.json");
    crate::mcp::snapshot::tests::write_new(&backup, &crate::mcp::snapshot::tests::fixture())?;
    let refused = run(&parse(&["list", "--backup", &backup.to_string_lossy()])?);
    assert!(
        matches!(
            &refused,
            Err(error) if error.to_string().contains("131072..143872")
                && error.to_string().contains("--file")
        ),
        "{:?}",
        refused.err().map(|error| error.to_string())
    );
    Ok(())
}

#[test]
fn exactly_one_source_is_given() -> TestResult {
    assert!(
        parse(&["list", "--file", "a.d750", "--backup", "b.json"]).is_err(),
        "--file conflicts with --backup"
    );
    let neither = run(&parse(&["list"])?);
    assert!(
        matches!(&neither, Err(error) if error.to_string().contains("--file FILE or --backup REPORT")),
        "{neither:?}"
    );
    Ok(())
}

#[test]
fn the_listing_is_offline_and_needs_no_port() -> TestResult {
    let request = crate::mcp::parse(
        &["mcp", "dstar-history", "list", "--file", "a.d750"].map(str::to_owned),
    )?;
    request.validate_endpoint_selection(false)?;
    assert!(
        crate::mcp::run_offline(&request).is_some(),
        "the listing runs from files alone"
    );
    Ok(())
}
