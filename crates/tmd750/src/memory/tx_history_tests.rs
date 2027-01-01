use super::*;
use crate::memory::configuration::fixture::{filled, standard, whole};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;
type Record = [u8; TX_HISTORY_RECORD_SIZE];

/// `N0CALL` calls `CQCQCQ` directly in DV mode on 147.390 MHz at 2026-12-26
/// 01:23:45.
const DIRECT: &str = "7f00000030fec8084e3043414c4c2020435143514351202044495245435420204449524543542020 1a0c1a01172d 30fec808 c0270900 2210 0000000000000000";
/// A call through a repeater of the list, 600 kHz above the receive frequency.
const REPEATER: &str = "7f000000f025d2084e3043414c4c202043514351435120205731415720202043573141572020204 7 1a0c1a01172e 30fec808 c0270900 2241 f500000000000000";
/// A command to link a reflector through a hotspot of the list.
const HOTSPOT: &str = "7f00000030fec8084e3043414c4c202052454630303143 4c 57314157202020435731415720202047 1a0c1a01172f 30fec808 00000000 2240 f000000000000000";
/// A call through the DV Gateway.
const GATEWAY: &str = "7f000000ffffffff4e3043414c4c2020435143514351202044495245435420204449524543542020 1a0c1a011730 ffffffff c0270900 2210 0000000000000000";

fn record(text: &str) -> Fixture<Record> {
    let digits: Vec<u8> = text.bytes().filter(|byte| *byte != b' ').collect();
    let bytes = digits.as_chunks::<2>().0.iter();
    let bytes: Vec<u8> = bytes
        .map(|pair| Ok(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?))
        .collect::<Fixture<_>>()?;
    let bytes = bytes.try_into();
    bytes.map_err(|bytes: Vec<u8>| format!("{} bytes", bytes.len()).into())
}

/// A memory whose history has these calls in these slots, and `0xFF` in the
/// other slots.
fn memory(calls: &[(usize, Record)]) -> Fixture<Configuration> {
    let mut memory = whole(0x5A)?;
    let table = memory.bytes_mut(TX_HISTORY)?;
    table.fill(0xFF);
    let (slots, _none) = table.as_chunks_mut();
    for (slot, record) in calls {
        *slots.get_mut(*slot).ok_or("a slot")? = *record;
    }
    Ok(memory)
}

#[test]
fn a_call_gives_its_route_its_time_and_its_frequencies() -> TestResult {
    let calls = [DIRECT, REPEATER, HOTSPOT, GATEWAY];
    let calls: Vec<(usize, Record)> = calls
        .into_iter()
        .enumerate()
        .map(|(slot, call)| Ok((slot, record(call)?)))
        .collect::<Fixture<_>>()?;
    let history = TxHistory::read(&memory(&calls)?)?;
    let mut listed = history.iter();
    let mut next = || listed.next().ok_or("a call");
    let hertz = |frequency: Option<Frequency>| frequency.map(Frequency::as_hz);

    let gateway = next()?;
    assert_eq!(gateway.my_callsign(), StoredCallsign::new("N0CALL")?);
    assert_eq!(gateway.transmit_frequency(), None);
    assert_eq!(gateway.receive_frequency(), None);
    assert_eq!(
        gateway.sent().map(|time| time.to_string()).as_deref(),
        Some("2026-12-26 01:23:48"),
        "the newest first"
    );

    let hotspot = next()?;
    assert_eq!(hotspot.ur_callsign(), StoredCallsign::new("REF001CL")?);
    assert_eq!(hotspot.repeater_list(), Some(RepeaterListKind::Hotspot));
    assert_eq!(hotspot.mode(), OperatingMode::Dr);

    let repeater = next()?;
    assert_eq!(repeater.rpt1_callsign(), StoredCallsign::new("W1AW   C")?);
    assert_eq!(repeater.rpt2_callsign(), StoredCallsign::new("W1AW   G")?);
    assert_eq!(repeater.repeater_list(), Some(RepeaterListKind::Repeater));
    assert_eq!(hertz(repeater.transmit_frequency()), Some(147_990_000));
    assert_eq!(hertz(repeater.receive_frequency()), Some(147_390_000));

    let direct = next()?;
    assert_eq!(direct.ur_callsign(), StoredCallsign::new("CQCQCQ")?);
    assert_eq!(direct.rpt1_callsign(), StoredCallsign::DIRECT);
    assert_eq!(direct.mode(), OperatingMode::Dv);
    assert_eq!(direct.repeater_list(), None);
    assert_eq!(hertz(direct.transmit_frequency()), Some(147_390_000));
    assert_eq!(direct.to_bytes(), record(DIRECT)?);
    assert!(
        format!("{direct:?}").contains("ur_callsign: \"CQCQCQ\""),
        "{direct:?}"
    );
    assert!(next().is_err(), "sixteen slots are empty");
    Ok(())
}

#[test]
fn the_newest_call_is_one_with_a_time() -> TestResult {
    let mut unset = record(DIRECT)?;
    unset.get_mut(40..46).ok_or("the time")?.fill(0xFF);
    let [older, newer] = [record(REPEATER)?, record(HOTSPOT)?];
    let history = TxHistory::read(&memory(&[(0, older), (1, unset), (2, newer)])?)?;
    let first = history.get(0).map(SentCall::to_bytes);
    assert_eq!(first, Some(unset), "the radio lists it first");
    assert_eq!(history.newest().map(SentCall::to_bytes), Some(newer));

    let history = TxHistory::read(&memory(&[(1, unset)])?)?;
    assert_eq!(history.len(), 1);
    assert_eq!(history.newest(), None, "nothing tells when it was");
    Ok(())
}

#[test]
fn removed_calls_leave_the_table_as_the_radio_does() -> TestResult {
    let [direct, repeater, hotspot] = [record(DIRECT)?, record(REPEATER)?, record(HOTSPOT)?];
    let mut stored = memory(&[(0, repeater), (1, direct), (2, hotspot)])?;
    let before = stored.clone();
    let mut history = TxHistory::read(&stored)?;
    history.store(&mut stored)?;
    assert_eq!(stored, before, "an unchanged list alters no byte");

    let removed = history.remove(2).ok_or("the oldest call")?;
    assert_eq!(removed.to_bytes(), direct);
    assert_eq!(history.remove(2), None, "past the end");
    history.store(&mut stored)?;
    assert_eq!(stored, memory(&[(0, repeater), (1, hotspot)])?);

    history.clear();
    history.store(&mut stored)?;
    assert_eq!(stored, memory(&[])?, "0xFF in every freed slot");
    assert!(TxHistory::read(&stored)?.is_empty(), "no call is left");
    Ok(())
}

#[test]
fn the_reflectors_are_read_up_to_the_first_empty_place() -> TestResult {
    let mut stored = whole(0x5A)?;
    let commands = b"REF001CLXRF012ALDCS005BL\0\0\0\0\0\0\0\0REF030CL";
    stored.put(LINK_HISTORY.start(), commands)?;
    let before = stored.clone();
    let mut history = LinkHistory::read(&stored)?;
    let listed: Vec<String> = history.iter().map(|command| command.text()).collect();
    assert_eq!(listed, ["REF001CL", "XRF012AL", "DCS005BL"]);
    history.store(&mut stored)?;
    assert_eq!(stored, before, "an unchanged list alters no byte");

    assert_eq!(history.remove(0), Some(StoredCallsign::new("REF001CL")?));
    assert_eq!(history.remove(2), None, "past the end");
    history.store(&mut stored)?;
    let mut expected = before;
    expected.put(LINK_HISTORY.start(), b"XRF012ALDCS005BL")?;
    expected.put(LINK_HISTORY.start() + 16, &[0; 24])?;
    assert_eq!(stored, expected, "the others move up");

    history.clear();
    history.store(&mut stored)?;
    expected.put(LINK_HISTORY.start(), &[0; 40])?;
    assert_eq!(stored, expected, "zeros in every place");
    assert_eq!(LinkHistory::read(&stored)?, LinkHistory::default());

    let full = b"REF001AL".repeat(LINK_HISTORY_CAPACITY);
    stored.put(LINK_HISTORY.start(), &full)?;
    assert_eq!(LinkHistory::read(&stored)?.len(), LINK_HISTORY_CAPACITY);
    Ok(())
}

#[test]
fn the_histories_have_to_be_read() -> TestResult {
    assert_eq!(TxHistory::regions(), [TX_HISTORY]);
    assert_eq!(LinkHistory::regions(), [LINK_HISTORY]);
    assert_eq!(
        TX_HISTORY.len() as usize,
        TX_HISTORY_CAPACITY * TX_HISTORY_RECORD_SIZE,
        "a slot for each call"
    );
    let backup = standard(0)?;
    let calls = NotRead { region: TX_HISTORY };
    assert_eq!(TxHistory::read(&backup), Err(calls));
    let commands = NotRead { region: COMMANDS };
    assert_eq!(LinkHistory::read(&backup), Err(commands));
    let mut other = backup.clone();
    assert_eq!(TxHistory::default().store(&mut other), Err(calls));
    assert_eq!(LinkHistory::default().store(&mut other), Err(commands));
    assert_eq!(other, backup, "nothing was stored");
    let both = [TxHistory::regions(), LinkHistory::regions()].concat();
    for fill in [0, 0xFF] {
        let empty = filled(&both, fill)?;
        assert!(TxHistory::read(&empty)?.is_empty(), "no call");
        assert!(LinkHistory::read(&empty)?.is_empty(), "no reflector");
    }
    Ok(())
}
