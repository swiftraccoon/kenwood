//! Output rules that no captured output can show (R10, R11, R13 and R14).
//!
//! The print lints that `src/main.rs` denies refuse `print!` and its variants.
//! This test covers what they do not see: a direct write to a standard stream
//! and a second format for the time of day.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use rustix as _;
use {
    aprs as _, aprs_is as _, aprs_station as _, ax25_codec as _, clap as _, cli_console as _,
    dstar_gateway_core as _, durable_file as _, kenwood_schema as _, kenwood_thd75 as _,
    kenwood_transport as _, kiss_link as _, kiss_tnc as _, mmdvm as _, mmdvm_core as _,
    nmea_codec as _, proptest as _, time as _, tokio as _, tracing as _,
};

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_rs_files(&path, out)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

#[test]
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "the test looks for this text in the source"
)]
fn no_message_bypasses_the_shared_console() -> io::Result<()> {
    let mut files = Vec::new();
    collect_rs_files(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    )?;
    assert!(files.len() > 10, "the test must see the source: {files:?}");
    for file in files {
        let text = fs::read_to_string(&file)?;
        for bypass in ["stdout()", "stderr()", "{h:02}:{m:02}:{s:02}"] {
            assert!(
                !text.contains(bypass),
                "{} contains {bypass}; print with aprintln",
                file.display()
            );
        }
    }
    Ok(())
}
