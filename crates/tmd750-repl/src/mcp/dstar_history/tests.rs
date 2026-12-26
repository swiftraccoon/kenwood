//! The D-STAR calls without a radio: the lines that the histories of a `.d750`
//! file print, the options for the source, and the error for a file or a backup
//! without them.

use std::path::Path;

use kenwood_tmd750::Identity;
use kenwood_tmd750::file::{D750File, D750Header, D750Layout};
use kenwood_tmd750::types::{FirmwareIdentity, RadioModel, RadioType};

use super::*;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// `N0CALL` calls `CQCQCQ` through `W1AW   B` and `W1AW   G` at
/// 2026-09-13 13:37:11, with no suffix and no message, through the DV Gateway.
const PLAIN: &str = "7f000000ffffffff4e3043414c4c2020202020204351435143512020573141572020204257314157202020471a090d0d250b20202020202020202020202020202020202020200000000000ff00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
/// `N0CALL` with the suffix `D750` calls `CQCQCQ` directly at 2026-09-21
/// 23:05:36 on 145.670 MHz, with a message of twenty characters.
const MESSAGE: &str = "7f00000070bfae084e3043414c4c2020443735304351435143512020444952454354202044495245435420201a091517052454657374206d65737361676520323020636861720000000000ff00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
/// `W1AW` with the suffix `ID52` calls directly, with the comment `DMR 00000,
/// DStar Test007`.
const COMMENT: &str = "7f000000ffffffff5731415720202020494435324351435143512020444952454354202044495245435420201a090d0d251f20202020202020202020202020202020202020200000000000ff00444d522030303030302c20445374617220546573743030370d0000000000000000000000000000000000000000000000000000";
/// 47 degrees 12.34 minutes north and 8 degrees 25.67 minutes east at 305 meters,
/// with the course 90 degrees and 36 knots, sent at 01:23:45.
const POSITION: &str = "310100002f0c480d08192c1a5a002400004a4e3437464500000001172d206f6e2074686520726f61640d00000000000000002f3e07000400ffffffffffffffff";
/// 33 degrees 45.5 minutes south and 71 degrees 12.25 minutes west, and nothing
/// else.
const SOUTH_WEST: &str = "41420f00212d8813470cc409ffffffff30464634364a460000000000006f62696c650d0000000000000000000000000000002f2d03000000ffffffffffffffff";
/// `N0CALL` sends to `REF001CL` through a repeater at 2026-12-26 01:23:46.
const SENT: &str = "7f000000f025d2084e3043414c4c202052454630303143 4c 57314157202020435731415720202047 1a0c1a01172e 30fec808 c0270900 2241 f500000000000000";

fn hex(text: &str) -> Result<Vec<u8>, TestError> {
    let digits: Vec<u8> = text.bytes().filter(|byte| *byte != b' ').collect();
    let pairs = digits.as_chunks::<2>().0.iter();
    pairs
        .map(|pair| Ok(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?))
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

/// A `.d750` file in `directory` with these bytes in its memory, and `0xFF` in
/// all others.
fn d750(directory: &Path, parts: &[(usize, Vec<u8>)]) -> Result<PathBuf, TestError> {
    let mut image = vec![0xFF; D750Layout::Radio.image_size()];
    for (start, bytes) in parts {
        let place = image.get_mut(*start..start + bytes.len());
        place.ok_or("bytes of the memory")?.copy_from_slice(bytes);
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
fn the_calls_of_a_file_are_listed_with_the_newest_first() -> TestResult {
    let directory = tempfile::tempdir()?;
    let mut unset = hex(PLAIN)?;
    unset.get_mut(44..50).ok_or("the time")?.fill(0xFF);
    let path = d750(
        directory.path(),
        &[
            (0x2_0000, hex(PLAIN)?),
            (0x2_0080, hex(COMMENT)?),
            (0x2_3440, hex(POSITION)?),
            (0x2_0800, hex(MESSAGE)?),
            (0x2_3800, hex(SOUTH_WEST)?),
            (0x2_0880, unset),
            (0x1_FB40, hex(SENT)?),
            (0x2_3200, b"REF001CLXRF012AL\0".to_vec()),
        ],
    )?;
    let request = parse(&["list", "--file", &path.to_string_lossy()])?;
    let DstarHistoryCommand::List(list) = &request.command;
    assert_eq!(
        list.histories()?.lines(),
        [
            "Received calls: 4 of 100.",
            "  1. clock not set  N0CALL  UR CQCQCQ  RPT1 W1AW   B  RPT2 W1AW   G",
            "  2. 2026-09-21 23:05:36  N0CALL/D750  UR CQCQCQ  RPT1 DIRECT  RPT2 DIRECT  145.670000 MHz  message \"Test message 20 char\"",
            "     at -33.75833, -71.20417 (FF46JF)  symbol /-",
            "  3. 2026-09-13 13:37:31  W1AW/ID52  UR CQCQCQ  RPT1 DIRECT  RPT2 DIRECT",
            "     at 47.20567, 8.42783 (JN47FE)  305 m  course 90  36 knots  sent 01:23:45 UTC  symbol />  comment \"DMR 00000, DStar Test007\"",
            "  4. 2026-09-13 13:37:11  N0CALL  UR CQCQCQ  RPT1 W1AW   B  RPT2 W1AW   G",
            "Sent calls: 1 of 20.",
            "  1. 2026-12-26 01:23:46  N0CALL  UR REF001CL  RPT1 W1AW   C  RPT2 W1AW   G  DR  147.990000 MHz",
            "Linked reflectors: 2 of 5.",
            "  1. REF001CL",
            "  2. XRF012AL",
        ],
        "what a call does not have is left out"
    );
    run(&request)?;
    Ok(())
}

#[test]
fn a_file_without_the_calls_is_refused() -> TestResult {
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
fn a_standard_backup_does_not_have_the_calls() -> TestResult {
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
