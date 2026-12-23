#![no_main]
//! Checks that every list or log that is read can be written as it was.

use kenwood_card::callsign_list::CallsignRow;
use kenwood_card::qso_log::QsoRow;
use kenwood_card::repeater_list::{HotspotRow, RepeaterRow};
use kenwood_card::{Encoding, Error, Row, Table};
use libfuzzer_sys::fuzz_target;

const HOTSPOT: &str = "Callsign\tGateway\tLockout\tName\tSub Name\tFrequency\tShift\tOffset\t\
    Mode\tUplink Tone\tDownlink Tone\tPosition\tLat DD\tLat MM.mm\tN/S\tLon DDD\tLon MM.mm\tE/W\t\
    Time Zone\tAux 1\tAux 2\tAux 3";
const REPEATER: &str = "Wn\tWorld Region\tCn\tCountry\tGn\tGroup\tCallsign\tGateway\tLockout\t\
    Name\tSub Name\tFrequency\tShift\tOffset\tMode\tUplink Tone\tDownlink Tone\tPosition\t\
    Lat DD\tLat MM.mm\tN/S\tLon DDD\tLon MM.mm\tE/W\tTime Zone\tTH-D74A\tTH-D74E\tTH-D74\t\
    Aux 1\tAux 2\tAux 3";
const TM_D750_LOG: &str = "TX/RX\tDate\tFrequency\tMode\tMy Latitude\tMy Longitude\tMy Altitude\t\
    RF Power\tS Meter\tCaller\tMemo\tCalled\tRPT1\tRPT2\tMessage\tRepeater Control\tBK\tEMR\t\
    Fast Data\tLatitude\tLongitude\tAltitude\tCourse\tSpeed\t";

fn check<R: Row + PartialEq>(file: &[u8]) {
    let Ok(table) = Table::<R>::parse(file) else {
        return;
    };
    let _unrecognized = table.unrecognized().count();
    let written = table.to_bytes();
    if table.encoding() != Encoding::ShiftJis {
        assert!(
            written.is_ok_and(|written| written == file),
            "an unchanged table is written as it was read"
        );
        return;
    }
    // A character with two codes can get the other one.
    match written {
        Ok(written) => assert!(
            Table::<R>::parse(&written).is_ok_and(|again| again.rows() == table.rows()),
            "the rows are the same again"
        ),
        Err(error) => assert!(
            matches!(error, Error::NotShiftJis { .. }),
            "only a character without a code is not written"
        ),
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((kind, content)) = data.split_first() else {
        return;
    };
    // Most inputs would fail at the header, so it is put before the rows.
    let with_header = |header: &str| [header.as_bytes(), content].concat();
    match kind % 5 {
        0 => check::<CallsignRow>(&with_header("Name\tCallsign\tMemo")),
        1 => check::<HotspotRow>(&with_header(HOTSPOT)),
        2 => check::<RepeaterRow>(&with_header(REPEATER)),
        3 => check::<QsoRow>(&with_header(TM_D750_LOG)),
        _ => check::<CallsignRow>(content),
    }
});
