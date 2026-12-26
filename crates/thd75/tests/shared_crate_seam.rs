//! This crate re-exports no type of another workspace crate; its users import
//! each type from the crate that defines it.

// Deps visible to every kenwood-thd75 test target but unused here.
use aprs_station as _;
use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use durable_file as _;
use kenwood_card as _;
use kenwood_schema as _;
use kenwood_thd75 as _;
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use nmea_codec as _;
use proptest as _;
use serde_json as _;
use thiserror as _;
use tokio as _;
use tokio_serial as _;
use tracing as _;

use std::path::{Path, PathBuf};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The workspace crates that this crate depends on.
const SHARED_CRATES: [&str; 12] = [
    "ax25_codec",
    "checked_newtype",
    "dstar_gateway_core",
    "durable_file",
    "kenwood_card",
    "kenwood_schema",
    "kenwood_transport",
    "kiss_link",
    "kiss_tnc",
    "mmdvm",
    "mmdvm_core",
    "nmea_codec",
];

/// The shared crate that a line re-exports from, if any.
fn re_exported_crate(line: &str) -> Option<&'static str> {
    let name = line
        .trim_start()
        .strip_prefix("pub use ")?
        .trim_start_matches("::")
        .split(|character: char| character != '_' && !character.is_ascii_alphanumeric())
        .next()?;
    SHARED_CRATES.into_iter().find(|shared| *shared == name)
}

fn rust_sources(directory: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            rust_sources(&path, found)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
    Ok(())
}

#[test]
fn a_re_export_is_found_by_the_name_of_its_crate() {
    for (line, shared) in [
        ("pub use ax25_codec::Ax25Address;", Some("ax25_codec")),
        ("pub use ::mmdvm::ShellError;", Some("mmdvm")),
        ("pub use mmdvm_core::{", Some("mmdvm_core")),
        ("    pub use kiss_tnc;", Some("kiss_tnc")),
        ("pub use aprs::AprsAccess;", None),
        ("use kiss_tnc::FEND;", None),
    ] {
        assert_eq!(re_exported_crate(line), shared, "{line}");
    }
}

#[test]
fn no_source_re_exports_a_type_of_a_shared_crate() -> TestResult {
    let mut sources = Vec::new();
    rust_sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut sources,
    )?;
    let mut offenders = Vec::new();
    for path in &sources {
        let source = std::fs::read_to_string(path)?;
        for line in source.lines() {
            if let Some(shared) = re_exported_crate(line) {
                offenders.push(format!("{}: {shared}", path.display()));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "re-exports of types that belong to another crate: {offenders:?}"
    );
    Ok(())
}
