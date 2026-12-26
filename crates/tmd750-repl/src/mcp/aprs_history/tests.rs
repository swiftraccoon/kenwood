//! Offline listing of the APRS stations and messages: the lines that a `.d750`
//! file gives, the source options, and a file or a backup without the lists.

use std::path::Path;

use kenwood_tmd750::Identity;
use kenwood_tmd750::file::{D750File, D750Header, D750Layout};
use kenwood_tmd750::types::{FirmwareIdentity, RadioModel, RadioType};

use super::*;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

/// What a slot of the stations has when it is unused.
const UNUSED_STATION: [(usize, &[u8]); 6] = [
    (15, &[0xFF, 0x41, 0x42, 0x0F, 0, 0xFF, 0xFF, 0xFF, 0xFF]),
    (
        24,
        &[0xFF, 0xFF, 0xE9, 0x03, 0xE9, 0x03, 0xFF, 0xFF, 0xFF, 0xFF],
    ),
    (34, &[0x61, 0xEA, 0xFF]),
    (42, &[0xFF; 5]),
    (48, &[0xFF; 8]),
    (179, &[0xFF]),
];

/// A `.d750` file of the radio in `directory` with the memory `image`.
fn write(directory: &Path, image: Vec<u8>) -> Result<PathBuf, TestError> {
    let identity = Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.03")?,
        radio_type: RadioType::new("K,2,1")?,
    };
    let header = D750Header::new(D750Layout::Radio, &identity)?;
    let path = directory.join("radio.d750");
    std::fs::write(&path, D750File::new(header, image)?.to_bytes())?;
    Ok(path)
}

fn put(image: &mut [u8], address: usize, bytes: &[u8]) -> TestResult {
    image
        .get_mut(address..address + bytes.len())
        .ok_or("bytes inside the image")?
        .copy_from_slice(bytes);
    Ok(())
}

/// A memory in which each slot is unused.
fn image() -> Result<Vec<u8>, TestError> {
    let mut image = vec![0; D750Layout::Radio.image_size()];
    put(&mut image, 0x1_5000, &[0xFF; 0x100])?;
    for slot in 0..100 {
        for (offset, bytes) in UNUSED_STATION {
            put(&mut image, 0x1_5100 + 256 * slot + offset, bytes)?;
        }
        put(&mut image, 0x1_C000 + 128 * slot + 100, &[0xFF; 28])?;
    }
    Ok(image)
}

/// `mcp aprs-history` with `arguments`.
fn parse(arguments: &[&str]) -> Result<AprsHistoryRequest, TestError> {
    let arguments: Vec<String> = ["mcp", "aprs-history"]
        .iter()
        .chain(arguments)
        .map(|word| (*word).to_owned())
        .collect();
    match crate::mcp::parse(&arguments)? {
        crate::mcp::McpCommand::AprsHistory(request) => Ok(request),
        other => Err(format!("parsed {other:?}").into()),
    }
}

/// The lines of `mcp aprs-history list --file` for `image`.
fn listed(image: Vec<u8>) -> Result<Vec<String>, TestError> {
    let directory = tempfile::tempdir()?;
    let path = write(directory.path(), image)?;
    let request = parse(&["list", "--file", &path.to_string_lossy()])?;
    run(&request)?;
    let AprsHistoryCommand::List(list) = &request.command;
    Ok(list.histories()?.lines())
}

#[test]
fn a_station_is_listed_with_the_fields_that_it_sent() -> TestResult {
    let mut image = image()?;
    put(&mut image, 0x1_5000, &[2, 0, 1, 120])?;
    let slots: [&[(usize, &[u8])]; 3] = [
        &[
            (0, b"W1AW-9"),
            (9, &[26, 12, 24, 10, 11, 12]),
            (15, &[2, 120, 0, 0, 0, 45, 0, 3, 0]),
            (37, &[0x2A]),
            (40, b"/["),
            (47, &[0x08, 41, 42, 0x74, 0x22, 72, 43, 0xB0, 0x18]),
            (56, b"On foot"),
            (98, b"W1AW-1"),
            (161, b"W1AW-2"),
        ],
        &[
            (0, b"FLOOD"),
            (26, &[5, 0, 77, 0, 14, 1, 10, 0, 0x94, 0x27, 50]),
            (37, &[0x05]),
            (42, b"7264"),
            (170, b"W1AW"),
        ],
        &[(0, b"W1AW-5"), (37, &[0x8A])],
    ];
    for (slot, fields) in slots.iter().enumerate() {
        for (offset, bytes) in *fields {
            put(&mut image, 0x1_5100 + 256 * slot + offset, bytes)?;
        }
    }
    put(&mut image, 0x8A0, b"zFT-99")?;
    assert_eq!(
        listed(image)?,
        [
            "Stations: 3 of 100.",
            "  1. clock not set  W1AW-5  FT-99",
            "  2. 2026-12-24 10:11:12  W1AW-9  TH-D75  at 41.71470, -72.72720  120 m  course 45  3 knots  symbol /[  via W1AW-1, W1AW-2  In Service  text \"On foot\"",
            "  3. clock not set  FLOOD  Object  from W1AW",
            "     wind from 270 degrees  wind 10 mph  77 F  rain 0.05 inch in an hour  humidity 50 %  1013.2 hPa",
            "     49 W  antenna 40 feet high  gain 6 dB  to 180 degrees",
            "Not listed: row 3 names slot 120, which there is not.",
            "Messages: 0 of 100.",
        ]
    );
    Ok(())
}

#[test]
fn a_message_is_listed_with_its_direction_and_state() -> TestResult {
    let mut image = image()?;
    put(&mut image, 0x1_5080, &[3, 2, 1, 0])?;
    let clock = [26, 12, 24, 10, 0];
    let slots: [&[(usize, &[u8])]; 4] = [
        &[
            (0, b"\x19W1AW-9"),
            (10, b"12"),
            (18, b"M"),
            (19, &clock),
            (33, b"See you at \"eight\""),
        ],
        &[(0, b"\x1CW1AW"), (10, b"3"), (18, b"B"), (33, b"Net")],
        &[(0, b"\x19W1AW"), (18, b"G"), (24, b"QST      ")],
        &[
            (0, b"\x1DW1AW-9"),
            (10, b"1"),
            (18, b"*"),
            (19, &clock),
            (33, b"Yes"),
        ],
    ];
    for (slot, fields) in slots.iter().enumerate() {
        for (offset, bytes) in *fields {
            put(&mut image, 0x1_C000 + 128 * slot + offset, bytes)?;
        }
    }
    assert_eq!(
        listed(image)?,
        [
            "Stations: 0 of 100.",
            "Messages: 4 of 100.",
            "  1. 2026-12-24 10:00  to W1AW-9  acknowledged  message 1  \"Yes\"",
            "  2. clock not set  from W1AW  unread  group message  group QST  \"\"",
            "  3. clock not set  from W1AW  read  bulletin 3  \"Net\"",
            "  4. 2026-12-24 10:00  from W1AW-9  unread  message 12  \"See you at \\\"eight\\\"\"",
        ]
    );
    Ok(())
}

#[test]
fn a_file_without_the_lists_is_refused() -> TestResult {
    let directory = tempfile::tempdir()?;
    for fill in [0xFF, 0x00] {
        let image = vec![fill; D750Layout::Radio.image_size()];
        let path = write(directory.path(), image)?;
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
fn a_standard_backup_does_not_have_the_lists() -> TestResult {
    let directory = tempfile::tempdir()?;
    let backup = directory.path().join("report.json");
    crate::mcp::snapshot::tests::write_new(&backup, &crate::mcp::snapshot::tests::fixture())?;
    let refused = run(&parse(&["list", "--backup", &backup.to_string_lossy()])?);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("--file")),
        "{:?}",
        refused.err().map(|error| error.to_string())
    );
    Ok(())
}

#[test]
fn exactly_one_source_is_given_and_no_port() -> TestResult {
    assert!(
        parse(&["list", "--file", "a.d750", "--backup", "b.json"]).is_err(),
        "--file conflicts with --backup"
    );
    let neither = run(&parse(&["list"])?);
    assert!(
        matches!(&neither, Err(error) if error.to_string().contains("--file FILE or --backup REPORT")),
        "{neither:?}"
    );
    let request =
        crate::mcp::parse(&["mcp", "aprs-history", "list", "--file", "a.d750"].map(str::to_owned))?;
    request.validate_endpoint_selection(false)?;
    assert!(
        crate::mcp::run_offline(&request).is_some(),
        "the listing runs from files alone"
    );
    Ok(())
}
