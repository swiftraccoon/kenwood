//! `mcp card-backup`: a file that the radio can import from its memory card.
//!
//! One call of [`TmD750`] reads the radio and saves the file. It needs a
//! session of its own, because the report of `mcp backup` lacks some of what an
//! import replaces.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use clap::Parser;
use cli_console::aprintln;
use kenwood_tmd750::TmD750;
use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate};

use crate::{AppResult, CommandError, end_signal};

/// Save a `.d750` file that the radio can import from its memory card.
///
/// An import (Menu 810) replaces the settings, the channels and the lists, also
/// the paired Bluetooth devices and the Wi-Fi networks. This file has all of
/// that. It holds the Wi-Fi passwords as plain text: keep it private.
///
/// To import it, copy it to the folder KENWOOD/TM-D750/SETTINGS/DATA of the
/// card, and compare the copy with it: from a copy that was cut off, the radio
/// loses all its settings. Then select it with Menu 810.
///
/// Every import empties the lists of received and sent D-STAR calls and of the
/// last reflectors. To keep a copy of them, save a file with Menu 800 first:
/// `mcp dstar-history list --file` shows what it has.
///
/// This command changes nothing in the radio. But if WLAN (Menu 710) is on, it
/// is off for some seconds meanwhile: look at it when the program was killed.
#[derive(Debug, Parser)]
pub(crate) struct CardBackupRequest {
    /// The new file. The radio lists it only when its name ends with .d750 in lower
    /// case.
    #[arg(long, value_name = "NEW_FILE")]
    out: PathBuf,
}

/// Save the file from the radio at the USB port `endpoint`.
pub(super) async fn run(
    endpoint: &SerialCandidate,
    baud: NonZeroU32,
    request: &CardBackupRequest,
) -> AppResult<()> {
    if baud != DEFAULT_BAUD {
        return Err(CommandError(format!(
            "mcp card-backup works at {DEFAULT_BAUD} baud only: leave --baud out"
        ))
        .into());
    }
    let mut radio = TmD750::at(&endpoint.path)?;
    radio.stop_when(end_signal::listen()?);
    aprintln!("Reading the radio. It starts again for this, which takes up to a minute.");
    let _saved = radio.back_up_for_card(&request.out).await?;
    aprintln!("{}", told(&request.out));
    Ok(())
}

/// What was saved, and what to do with it.
fn told(file: &Path) -> String {
    format!(
        "Saved {}. It holds the Wi-Fi passwords as plain text. To import it, copy it to the \
         folder KENWOOD/TM-D750/SETTINGS/DATA of the memory card, compare the copy with it, and \
         select it with Menu 810. Every import empties the lists of D-STAR calls.",
        file.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::{McpCommand, parse, run_offline};

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    fn request(line: &str) -> Result<McpCommand, clap::Error> {
        let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
        parse(&words)
    }

    #[test]
    fn a_card_backup_needs_a_port_and_a_file() -> TestResult {
        let command = request("mcp card-backup --out radio.d750")?;
        assert!(run_offline(&command).is_none(), "it reads a radio");
        let refused = command.validate_endpoint_selection(false);
        assert_eq!(
            refused.map_err(|error| error.to_string()),
            Err("mcp card-backup requires an explicit --port before mcp".to_owned())
        );
        command.validate_endpoint_selection(true)?;
        assert!(request("mcp card-backup").is_err(), "no file is named");
        Ok(())
    }

    #[tokio::test]
    async fn another_speed_is_refused_before_the_port_is_opened() -> TestResult {
        let endpoint = SerialCandidate {
            path: "/not/a/port".to_owned(),
            vid: None,
            pid: None,
        };
        let McpCommand::CardBackup(request) = request("mcp card-backup --out radio.d750")? else {
            return Err("another command".into());
        };
        let speed = NonZeroU32::new(115_200).ok_or("no speed")?;
        let refused = run(&endpoint, speed, &request).await;
        assert_eq!(
            refused.map_err(|error| error.to_string()),
            Err("mcp card-backup works at 9600 baud only: leave --baud out".to_owned())
        );
        Ok(())
    }

    #[test]
    fn a_saved_file_comes_with_the_way_to_import_it() {
        let told = told(Path::new("radio.d750"));
        for part in [
            "Saved radio.d750.",
            "passwords as plain text",
            "KENWOOD/TM-D750/SETTINGS/DATA",
            "compare",
            "Menu 810",
            "empties the lists of D-STAR calls",
        ] {
            assert!(told.contains(part), "{part}: {told}");
        }
    }
}
