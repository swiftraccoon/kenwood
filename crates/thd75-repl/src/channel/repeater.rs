//! Lists of repeaters from `RepeaterBook`: show one, and compare it with the
//! loaded backup.

use cli_console::aprintln;
use kenwood_thd75::memory::repeaterbook::{MatchStatus, RepeaterBook};

use super::{AppResult, MemoryImage, output};

pub(super) fn rows(book: &RepeaterBook) {
    for row in book.rows() {
        aprintln!(
            "Line {}: {:?}, {:?}, {:?}, {:?}.",
            row.line().get(),
            row.call(),
            row.location(),
            row.county(),
            row.state()
        );
        aprintln!(
            "Modes {:?}. Digital access {:?}. FM import {}.",
            row.modes(),
            row.digital_access(),
            output::on_off(row.importable())
        );
        aprintln!(
            "Output {} hertz. Input {} hertz. Uplink {}. Downlink {}.",
            row.output().as_hz(),
            row.input().as_hz(),
            row.uplink(),
            row.downlink()
        );
    }
    aprintln!("RepeaterBook rows: {}", book.rows().len());
}

pub(super) fn compare(image: &MemoryImage, book: &RepeaterBook) -> AppResult<()> {
    let comparisons = book.compare(image)?;
    let mut changed = 0;
    for entry in &comparisons {
        let slot = entry.channel();
        let name = image.channels().name(slot)?;
        let status = match entry.status() {
            MatchStatus::Unique => "unique match",
            MatchStatus::Ambiguous => "multiple matches",
            MatchStatus::NotFm => "different mode",
            MatchStatus::Unmatched => "no match",
        };
        aprintln!("Channel {slot} {:?}: {status}", name.as_str());
        if let Some(row) = entry.line().and_then(|line| book.row(line)) {
            let differences = match (entry.input_differs(), entry.tone_differs()) {
                (true, true) => "input and signaling differ",
                (true, false) => "input differs",
                (false, true) => "signaling differs",
                (false, false) => "no differences",
            };
            aprintln!("Line {}: {differences}", row.line().get());
            if entry.input_differs() || entry.tone_differs() {
                changed += 1;
                let input = entry.input().map_or_else(
                    || "invalid".to_owned(),
                    |hz| format!("{} hertz", hz.as_hz()),
                );
                aprintln!(
                    "Current input {input}. Uplink {}. Downlink {}.",
                    entry.uplink(),
                    entry.downlink()
                );
                aprintln!(
                    "Listed input {} hertz. Uplink {}. Downlink {}.",
                    row.input().as_hz(),
                    row.uplink(),
                    row.downlink()
                );
            }
        }
    }
    aprintln!(
        "Compared channels: {}. Unique matches with differences: {changed}.",
        comparisons.len()
    );
    Ok(())
}
