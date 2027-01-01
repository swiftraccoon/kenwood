//! Files with the memory of a radio. This needs no connected one.

use std::path::Path;

use kenwood_tmd750::Configuration;
use kenwood_tmd750::file::D750File;

use crate::checks::{Findings, TestResult};
use crate::reading::everything_is_known;

/// The library knows all that is in the `.d750` files of the folder that
/// `TMD750_FILES` names, whether a radio, the program MCP-D750 or this library
/// wrote them. A difference names the setting and never what is stored.
#[test]
#[ignore = "needs files with the memory of a radio"]
fn every_file_is_understood() -> TestResult {
    let Some(folder) = std::env::var_os("TMD750_FILES") else {
        println!("no file was read, because TMD750_FILES names no folder");
        return Ok(());
    };
    let mut findings = Findings::default();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.extension().is_some_and(|kind| kind == "d750") {
            let name = path.display().to_string();
            let outcome = is_understood(&path, &name, &mut findings);
            let _done = findings.value(name, outcome);
        }
    }
    findings.conclude()
}

fn is_understood(path: &Path, name: &str, findings: &mut Findings) -> TestResult {
    let bytes = std::fs::read(path)?;
    let file = D750File::from_bytes(&bytes)?;
    let is_same = file.to_bytes() == bytes;
    findings.holds(is_same, format!("{name}: written again it is another file"));
    everything_is_known(name, &Configuration::from_d750(&file)?, findings)
}
