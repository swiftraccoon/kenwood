use super::*;
use crate::memory::Channels;
use crate::memory::configuration::fixture::{filled, standard};
use crate::memory::repeater_list::RepeaterListError;
use crate::memory::repeater_list::fixtures::{AKIHABARA, bytes};
use crate::memory::rx_history::RxHistory;
use crate::memory::tx_history::TxHistory;
use crate::protocol::mcp::regions::{RX_HISTORY, TX_HISTORY};
use crate::types::{MemoryChannelAddress, TransmitSetting, TuningMode};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Fixture<T> = Result<T, Box<dyn std::error::Error>>;

/// The profile of the tests. Its bytes are 8,192 above those of PM Off.
const PROFILE: Profile = Profile::Pm1;
const SLOTS_A: u32 = 0x5_21B6;
const SLOTS_B: u32 = 0x5_21B8;
const HOTSPOTS_A: u32 = 0x5_21BA;
const RECORD_A: u32 = 0x5_2430;
const RECORD_B: u32 = 0x5_2460;
const IN_USE_A: u32 = 0x5_2100;
const IN_USE_B: u32 = 0x5_2128;
const MODE_A: u32 = 0x5_2152;
const MODE_B: u32 = 0x5_2162;

/// A repeater of the tests: the callsigns, the frequency and the offset in
/// hertz, and the shift, 1 for minus and 2 for plus.
type Repeater = (&'static [u8; 8], &'static [u8; 8], u32, u32, u8);

/// The repeater list of the tests. Slot 3 is above band A, slot 4 has no
/// gateway, slot 5 is above both bands, and slot 6 has the callsign of slot 0
/// again.
const REPEATERS: [Repeater; 7] = [
    (b"W1AW   B", b"W1AW   G", 442_100_000, 5_000_000, 2),
    (b"W1AW   C", b"W1AW   G", 145_170_000, 600_000, 1),
    (b"JP1YLA A", b"JP1YLA G", 434_320_000, 5_000_000, 0),
    (b"JP1YLA B", b"JP1YLA G", 300_000_000, 0, 0),
    (b"JP1YLA C", b"\0\0\0\0\0\0\0\0", 146_520_000, 0, 0),
    (b"W1AW   A", b"W1AW   G", 1_283_000_000, 12_000_000, 1),
    (b"W1AW   B", b"W1AW   G", 442_200_000, 5_000_000, 2),
];

/// The hotspot list of the tests.
const HOTSPOT: Repeater = (b"N0CALL B", b"N0CALL G", 438_800_000, 0, 0);

/// The DR record that the radio makes of the first repeater.
const W1AW_B: [u8; 40] =
    *b"\x20\xE9\x59\x1A\x40\x4B\x4C\x00\x22\x41\x01\xF5\x08\x00\x80CQCQCQ\0\0W1AW   BW1AW   B\0";

fn list(kind: RepeaterListKind, repeaters: &[Repeater]) -> Fixture<RepeaterList> {
    let mut list = RepeaterList::new(kind);
    for (callsign, gateway, frequency, offset, shift) in repeaters {
        let mut record = bytes(AKIHABARA)?;
        for (place, field) in [
            (32, callsign.as_slice()),
            (40, gateway.as_slice()),
            (48, &frequency.to_le_bytes()),
            (52, &offset.to_le_bytes()),
            (67, &[*shift]),
        ] {
            record
                .get_mut(place..place + field.len())
                .ok_or("a field of the record")?
                .copy_from_slice(field);
        }
        let _slot = list.push(RepeaterRecord::from_bytes(record)?.ok_or("a record")?)?;
    }
    Ok(list)
}

/// A standard backup with these lists. Both bands of the profile are in VFO
/// mode and have the DR records of a new radio.
fn memory() -> Fixture<Configuration> {
    let mut memory = standard(0)?;
    list(RepeaterListKind::Repeater, &REPEATERS)?.store(&mut memory)?;
    list(RepeaterListKind::Hotspot, &[HOTSPOT])?.store(&mut memory)?;
    for address in [RECORD_A, RECORD_B, IN_USE_A, IN_USE_B] {
        memory.put(address, &NEW_RECORD)?;
    }
    Ok(memory)
}

fn slot(index: u16) -> Result<RepeaterSlot, RepeaterListError> {
    RepeaterSlot::new(RepeaterListKind::Repeater, index)
}

fn callsign(text: &str) -> Result<StoredCallsign, ValidationError> {
    StoredCallsign::new(text)
}

/// `memory` after `selection` was stored for `band`.
fn with(memory: &Configuration, selection: DrSelection, band: Band) -> Fixture<Configuration> {
    let mut changed = memory.clone();
    selection.store(&mut changed, PROFILE, band)?;
    Ok(changed)
}

#[test]
fn a_selection_is_stored_as_the_radio_does() -> TestResult {
    let before = memory()?;
    let selection = DrSelection::new(slot(0)?);
    let mut expected = before.clone();
    expected.put(RECORD_A, &W1AW_B)?;
    assert!(
        with(&before, selection, Band::A)? == expected,
        "the record of band A, and slot 0 as before"
    );

    let selection = DrSelection::new(slot(2)?);
    let mut record = W1AW_B;
    record[..4].copy_from_slice(&434_320_000_u32.to_le_bytes());
    record[10] = 0;
    record[23..31].copy_from_slice(b"JP1YLA A");
    record[31..39].copy_from_slice(b"JP1YLA A");
    let mut expected = before.clone();
    expected.put(SLOTS_B, &[2, 0])?;
    expected.put(RECORD_B, &record)?;
    let after = with(&before, selection, Band::B)?;
    assert!(after == expected, "the slot and the record of band B");
    assert_eq!(
        DrSelection::read(&after, PROFILE, Band::B)?,
        Some(selection),
        "it is read back"
    );
    assert_eq!(
        DrSelection::read(&after, PROFILE, Band::A)?,
        Some(DrSelection::new(slot(0)?)),
        "band A stays"
    );
    Ok(())
}

/// The radio switches reverse off when it goes to another repeater. The band
/// would transmit on the wrong side of it.
#[test]
fn a_selection_switches_reverse_off() -> TestResult {
    let before = memory()?;
    let mut reversed = W1AW_B;
    reversed[10] |= 1 << 3;
    let mut on_the_input = before.clone();
    on_the_input.put(RECORD_A, &reversed)?;
    let mut expected = before;
    expected.put(RECORD_A, &W1AW_B)?;
    let after = with(&on_the_input, DrSelection::new(slot(0)?), Band::A)?;
    assert!(after == expected, "the record of the repeater");
    let record = StoredChannel::from_bytes(&W1AW_B)?;
    assert_eq!(record.receive_frequency.as_hz(), 442_100_000);
    assert_eq!(record.transmit_frequency()?.as_hz(), 447_100_000);
    Ok(())
}

#[test]
fn each_route_has_its_rpt2() -> TestResult {
    let before = memory()?;
    let destination = callsign("REF030CL")?;
    let other = callsign("W1AW   C")?;
    // Byte 14 has the kind of the destination, the route and the squelch.
    for (route, number, rpt2) in [
        (DrRoute::Repeater, 0x80, "W1AW   B"),
        (DrRoute::IntraZone(other), 0x84, "W1AW   C"),
        (DrRoute::InterZone, 0xA8, "W1AW   G"),
        (DrRoute::DirectInput(other), 0x8C, "W1AW   C"),
    ] {
        let selection = DrSelection {
            route,
            destination,
            entry: slot(0)?,
        };
        let after = with(&before, selection, Band::A)?;
        let mut record = W1AW_B;
        record[14] = number;
        record[15..23].copy_from_slice(b"REF030CL");
        record[31..39].copy_from_slice(rpt2.as_bytes());
        assert_eq!(after.stored(RECORD_A, 40)?, record, "{route:?}");
        assert_eq!(
            DrSelection::read(&after, PROFILE, Band::A)?,
            Some(selection),
            "{route:?} is read back"
        );
    }
    assert_eq!(
        DrSelection::new(slot(0)?).through_gateway(destination),
        DrSelection {
            entry: slot(0)?,
            destination,
            route: DrRoute::InterZone,
        },
        "the call for a link"
    );
    Ok(())
}

/// By its kind the radio shows a destination in the words of the Reflector
/// menu, and remembers the reflector of a link.
#[test]
fn a_destination_through_the_gateway_has_its_kind() -> TestResult {
    let mut memory = memory()?;
    let repeater = DrSelection::new(slot(0)?);
    for (text, kind) in [
        ("CQCQCQ", 0x9),
        ("REF030CL", 0xA),
        ("       U", 0xB),
        ("       E", 0xC),
        ("       I", 0xD),
        ("W1AW", 0x8),
        ("/W1AW  C", 0x8),
    ] {
        let destination = callsign(text)?;
        memory = with(&memory, repeater.through_gateway(destination), Band::A)?;
        let stored = memory.stored(RECORD_A + 14, 1)?;
        assert_eq!(stored, [kind << 4 | 0x08], "{text:?} by the gateway");

        let selection = DrSelection {
            destination,
            ..repeater
        };
        memory = with(&memory, selection, Band::A)?;
        let stored = memory.stored(RECORD_A + 14, 1)?;
        assert_eq!(stored, [0x80], "{text:?} by the repeater alone");
    }
    Ok(())
}

#[test]
fn a_selection_that_is_stored_again_changes_nothing() -> TestResult {
    let link = DrSelection::new(slot(0)?).through_gateway(callsign("REF030CL")?);
    let mut typed = with(&memory()?, link, Band::A)?;
    // The operator has typed the callsign, and the radio shows it as it is.
    typed.put(RECORD_A + 14, &[0x88])?;
    let selection = DrSelection::read(&typed, PROFILE, Band::A)?;
    assert_eq!(selection, Some(link), "the same destination");
    assert!(with(&typed, link, Band::A)? == typed, "every byte stays");
    Ok(())
}

#[test]
fn a_repeater_is_found_by_its_callsign() -> TestResult {
    let memory = memory()?;
    let listed = DstarCallsign::new;
    let find = |kind, text| -> Fixture<Result<DrSelection, DrError>> {
        Ok(DrSelection::find(&memory, kind, listed(text)?))
    };
    let (repeater, hotspot) = (RepeaterListKind::Repeater, RepeaterListKind::Hotspot);
    assert_eq!(
        find(repeater, "JP1YLA B")?,
        Ok(DrSelection::new(slot(3)?)),
        "a repeater"
    );
    assert_eq!(
        find(hotspot, "N0CALL B")?,
        Ok(DrSelection::new(RepeaterSlot::new(hotspot, 0)?)),
        "a hotspot"
    );
    assert_eq!(
        find(repeater, "N0CALL B")?,
        Err(DrError::NotListed {
            kind: repeater,
            callsign: listed("N0CALL B")?
        }),
        "the hotspot is in the other list"
    );
    assert_eq!(
        find(repeater, "W1AW")?,
        Err(DrError::NotListed {
            kind: repeater,
            callsign: listed("W1AW")?
        }),
        "a callsign without a module"
    );
    let twice = find(repeater, "W1AW   B")?;
    assert_eq!(
        twice,
        Err(DrError::ListedTwice {
            callsign: listed("W1AW   B")?,
            first: slot(0)?,
            second: slot(6)?
        }),
        "two repeaters have it"
    );
    Ok(())
}

/// A call that the radio sent in DR mode (4) or in DV mode (1): its list, and
/// its destination, RPT1 and RPT2 with the spaces of the history. It has no
/// frequency.
fn sent(mode: u8, list: u8, callsigns: &[u8; 24]) -> Fixture<SentCall> {
    sent_on(0, mode, list, callsigns)
}

/// The same, while the radio received on this frequency in hertz.
fn sent_on(frequency: u32, mode: u8, list: u8, callsigns: &[u8; 24]) -> Fixture<SentCall> {
    let mut record = [0; 64];
    (record[0], record[55], record[56]) = (0x7F, mode << 4, list);
    record[16..40].copy_from_slice(callsigns);
    record[46..50].copy_from_slice(&frequency.to_le_bytes());
    let mut memory = filled(&TxHistory::regions(), 0xFF)?;
    memory.put(TX_HISTORY.start(), &record)?;
    Ok(TxHistory::read(&memory)?.get(0).ok_or("the call")?.clone())
}

#[test]
fn a_sent_call_is_made_again() -> TestResult {
    let memory = memory()?;
    let hotspot = DrSelection::new(RepeaterSlot::new(RepeaterListKind::Hotspot, 0)?);
    let repeater = |index| slot(index).map(DrSelection::new);
    for (list, callsigns, selection) in [
        (0xF5, b"CQCQCQ  JP1YLA AJP1YLA A", repeater(2)?),
        (
            0xF5,
            b"REF030CLJP1YLA BJP1YLA G",
            repeater(3)?.through_gateway(callsign("REF030CL")?),
        ),
        (
            0xF5,
            b"CQCQCQ  JP1YLA AJP1YLA C",
            DrSelection {
                route: DrRoute::DirectInput(callsign("JP1YLA C")?),
                ..repeater(2)?
            },
        ),
        (
            0xF0,
            b"W1AW    N0CALL BN0CALL G",
            hotspot.through_gateway(callsign("W1AW")?),
        ),
        // The number of a tone.
        (0x08, b"CQCQCQ  W1AW   CW1AW   C", repeater(1)?),
    ] {
        let call = sent(4, list, callsigns)?;
        assert_eq!(
            DrSelection::from_sent_call(&memory, &call)?,
            selection,
            "{call:?}"
        );
        let record = selection.channel(&memory)?;
        assert_eq!(
            (record.ur_call, record.rpt1, record.rpt2),
            (
                call.ur_callsign(),
                call.rpt1_callsign(),
                call.rpt2_callsign()
            ),
            "the radio sends the same callsigns"
        );
    }

    let refused = |mode, callsigns| -> Fixture<DrError> {
        let call = sent(mode, 0xF5, callsigns)?;
        let result = DrSelection::from_sent_call(&memory, &call);
        Ok(result.err().ok_or("it is refused")?)
    };
    for callsigns in [b"CQCQCQ  DIRECT  DIRECT  ", b"CQCQCQ  JP1YLA AJP1YLA A"] {
        assert_eq!(refused(1, callsigns)?, DrError::NotInDrMode);
    }
    let empty = refused(4, b"CQCQCQ          JP1YLA A")?;
    let source = ValidationError::EmptyCallsign;
    assert_eq!(empty, DrError::NoRepeater { source });
    let unreadable = refused(4, b"CQCQCQ  jp1yla AJP1YLA A")?;
    assert!(
        matches!(unreadable, DrError::NoRepeater { .. }),
        "{unreadable:?}"
    );
    assert_eq!(
        refused(4, b"CQCQCQ  N0CALL BN0CALL B")?,
        DrError::NotListed {
            kind: RepeaterListKind::Repeater,
            callsign: DstarCallsign::new("N0CALL B")?
        },
        "it is a hotspot"
    );
    assert!(
        matches!(
            refused(4, b"CQCQCQ  W1AW   BW1AW   B")?,
            DrError::ListedTwice { .. }
        ),
        "two repeaters have it"
    );
    Ok(())
}

/// The frequency tells entries with one callsign from each other. All hotspots
/// with `DIRECT` have one.
#[test]
fn a_sent_call_goes_by_the_frequency_when_a_callsign_is_there_twice() -> TestResult {
    let direct = |frequency| (b"DIRECT\0\0", b"DIRECT\0\0", frequency, 0, 0);
    let hotspots = [438_800_000, 433_500_000, 145_670_000, 145_670_000].map(direct);
    let mut memory = memory()?;
    list(RepeaterListKind::Hotspot, &hotspots)?.store(&mut memory)?;
    let hotspot = |index| RepeaterSlot::new(RepeaterListKind::Hotspot, index);
    let reflector = b"REF030CLDIRECT  DIRECT  ";
    let link = DrSelection::new(hotspot(1)?).through_gateway(callsign("REF030CL")?);
    let repeater = |index| slot(index).map(DrSelection::new);
    for (frequency, list, callsigns, selection) in [
        (433_500_000, 0xF0, reflector, link),
        (442_100_000, 0xF5, b"CQCQCQ  W1AW   BW1AW   B", repeater(0)?),
        (442_200_000, 0xF5, b"CQCQCQ  W1AW   BW1AW   B", repeater(6)?),
        // The list has another frequency for it since then.
        (145_180_000, 0xF5, b"CQCQCQ  W1AW   CW1AW   C", repeater(1)?),
    ] {
        let call = sent_on(frequency, 4, list, callsigns)?;
        let found = DrSelection::from_sent_call(&memory, &call)?;
        assert_eq!(found, selection, "{call:?}");
    }

    for (frequency, first, second) in [(430_000_000, 0, 1), (145_670_000, 2, 3)] {
        let call = sent_on(frequency, 4, 0xF0, reflector)?;
        assert_eq!(
            DrSelection::from_sent_call(&memory, &call),
            Err(DrError::ListedTwice {
                callsign: DstarCallsign::DIRECT,
                first: hotspot(first)?,
                second: hotspot(second)?,
            }),
            "none or two are on {frequency} Hz"
        );
    }
    Ok(())
}

#[test]
fn a_received_call_is_answered_by_the_gateway() -> TestResult {
    let mut received = filled(&RxHistory::regions(), 0xFF)?;
    let [calls, _positions] = RX_HISTORY;
    received.put(calls.start(), b"\x7F\0\0\0\xFF\xFF\xFF\xFFN0CALL  ")?;
    let history = RxHistory::read(&received)?;
    let call = history.get(0).ok_or("the call")?;
    let in_use = DrSelection {
        route: DrRoute::IntraZone(callsign("W1AW   C")?),
        destination: callsign("W1AW")?,
        entry: slot(0)?,
    };
    assert_eq!(
        in_use.reply_to(call),
        DrSelection::new(slot(0)?).through_gateway(callsign("N0CALL")?)
    );
    Ok(())
}

#[test]
fn the_digital_squelch_of_dr_mode_changes_alone() -> TestResult {
    let mut memory = memory()?;
    let selection = DrSelection::new(slot(0)?).through_gateway(callsign("REF030CL")?);
    selection.store(&mut memory, PROFILE, Band::A)?;
    selection.activate(&mut memory, PROFILE, Band::B)?;
    let squelch = DrSquelch {
        kind: DigitalSquelch::Code,
        code: DigitalCode::new(42)?,
    };
    for (band, record) in [(Band::A, RECORD_A), (Band::B, IN_USE_B)] {
        let off = DrSquelch::read(&memory, PROFILE, band)?;
        assert_eq!(off.kind, DigitalSquelch::Off, "{band}");
        let mut expected = memory.clone();
        expected.put(record + 14, &[0xA9])?;
        expected.put(record + 39, &[42])?;
        squelch.store(&mut memory, PROFILE, band)?;
        assert!(memory == expected, "{band}: two bytes of one record");
        assert_eq!(DrSquelch::read(&memory, PROFILE, band)?, squelch, "{band}");
        let read = DrSelection::read(&memory, PROFILE, band)?;
        assert_eq!(read, Some(selection), "{band}");
    }

    memory.put(RECORD_A, &[0xFF; 40])?;
    let before = memory.clone();
    let result = squelch.store(&mut memory, PROFILE, Band::A);
    assert!(
        matches!(result, Err(DrError::Record { band: Band::A, .. })),
        "{result:?}"
    );
    assert!(memory == before, "nothing changed");
    Ok(())
}

#[test]
fn a_band_goes_to_dr_mode_with_its_repeater() -> TestResult {
    let mut before = memory()?;
    // Band A is on its CALL channel, to which it went from Memory mode.
    before.put(MODE_A, &[1, 1])?;
    let mut after = before.clone();
    let selection = DrSelection::new(slot(0)?);
    selection.activate(&mut after, PROFILE, Band::A)?;
    let mut expected = before;
    expected.put(MODE_A, &[0, 2])?;
    expected.put(RECORD_A, &W1AW_B)?;
    expected.put(IN_USE_A, &W1AW_B)?;
    assert!(after == expected, "the mode and both records");
    assert_eq!(
        DrSelection::read(&after, PROFILE, Band::A)?,
        Some(selection),
        "it is read back"
    );
    Ok(())
}

/// In DR mode the radio has the destination and the route in the record in use.
#[test]
fn a_band_in_dr_mode_uses_the_selection_at_once() -> TestResult {
    let mut before = memory()?;
    before.put(MODE_B, &[0, 2])?;
    let selection = DrSelection::new(slot(0)?).through_gateway(callsign("REF030CL")?);
    let after = with(&before, selection, Band::B)?;
    assert_eq!(
        after.stored(IN_USE_B, 40)?,
        after.stored(RECORD_B, 40)?,
        "both records"
    );
    assert_eq!(after.stored(MODE_B, 2)?, [0, 2], "the mode stays");

    // The operator has turned to CQCQCQ since. The DR record does not have it yet.
    let mut turned = after;
    turned.put(IN_USE_B, &W1AW_B)?;
    assert_eq!(
        DrSelection::read(&turned, PROFILE, Band::B)?,
        Some(DrSelection::new(slot(0)?)),
        "the record in use counts"
    );
    turned.put(MODE_B, &[0, 0])?;
    assert_eq!(
        DrSelection::read(&turned, PROFILE, Band::B)?,
        Some(selection),
        "in another mode the DR record counts"
    );
    Ok(())
}

/// The DR record gets what the operator changes in DR mode only at its end.
#[test]
fn a_band_in_dr_mode_keeps_what_the_operator_has_changed() -> TestResult {
    let mut before = memory()?;
    before.put(MODE_A, &[0, 2])?;
    before.put(IN_USE_A, &W1AW_B)?;
    // The squelch opens for the code 42.
    before.put(IN_USE_A + 14, &[0x81])?;
    before.put(IN_USE_A + 39, &[42])?;
    let selection = DrSelection::new(slot(1)?);
    let mut activated = before.clone();
    selection.activate(&mut activated, PROFILE, Band::A)?;
    for after in [with(&before, selection, Band::A)?, activated] {
        for record in [IN_USE_A, RECORD_A] {
            assert_eq!(after.stored(record + 14, 1)?, [0x81], "{record:#x}");
            assert_eq!(after.stored(record + 39, 1)?, [42], "{record:#x}");
            assert_eq!(after.stored(record + 23, 8)?, b"W1AW   C");
        }
    }
    Ok(())
}

#[test]
fn a_hotspot_has_a_slot_and_a_list_of_its_own() -> TestResult {
    let mut before = memory()?;
    before.put(SLOTS_A, &[2, 0])?;
    before.put(HOTSPOTS_A, &[7, 0])?;
    let entry = RepeaterSlot::new(RepeaterListKind::Hotspot, 0)?;
    let selection = DrSelection::new(entry);
    let after = with(&before, selection, Band::A)?;
    assert_eq!(after.stored(HOTSPOTS_A, 2)?, [0, 0], "the hotspot");
    assert_eq!(after.stored(SLOTS_A, 2)?, [2, 0], "the repeater stays");
    assert_eq!(after.stored(RECORD_A + 11, 1)?, [0xF0], "the list");
    assert_eq!(
        DrSelection::read(&after, PROFILE, Band::A)?,
        Some(selection),
        "it is read back"
    );
    let repeater = DrSelection::new(slot(2)?);
    let back = with(&after, repeater, Band::A)?;
    assert_eq!(back.stored(RECORD_A + 11, 1)?, [0xF5], "the list");
    assert_eq!(
        DrSelection::read(&back, PROFILE, Band::A)?,
        Some(repeater),
        "it is read back"
    );
    Ok(())
}

/// A tone in the place of the list stands for the repeater list, and the other
/// fields that the selection does not name are the operator's.
#[test]
fn what_the_selection_does_not_name_stays() -> TestResult {
    let mut before = memory()?;
    let mut expected = before.clone();
    expected.put(RECORD_A, &W1AW_B)?;
    // Both steps, the unknown bits of the mode, the tones, the digital squelch and
    // its code.
    for (place, byte) in [
        (8, 0x99),
        (9, 0x4F),
        (11, 0x0C),
        (12, 0x0F),
        (13, 0x0A),
        (14, 0x82),
        (39, 42),
    ] {
        before.put(RECORD_A + place, &[byte])?;
        expected.put(RECORD_A + place, &[byte])?;
    }
    let after = with(&before, DrSelection::new(slot(0)?), Band::A)?;
    assert_eq!(
        after.stored(RECORD_A, 40)?,
        expected.stored(RECORD_A, 40)?,
        "the DR record"
    );
    assert_eq!(
        DrSelection::read(&after, PROFILE, Band::A)?,
        Some(DrSelection::new(slot(0)?)),
        "a tone is the repeater list"
    );

    before.put(RECORD_A, &[0xFF; 40])?;
    let after = with(&before, DrSelection::new(slot(0)?), Band::A)?;
    assert_eq!(
        after.stored(RECORD_A, 40)?,
        W1AW_B,
        "a record that cannot be read is replaced"
    );
    Ok(())
}

#[test]
fn what_the_radio_would_not_take_is_refused() -> TestResult {
    let before = memory()?;
    let refused = |selection: DrSelection, band| -> Fixture<DrError> {
        let mut after = before.clone();
        let error = selection.store(&mut after, PROFILE, band);
        let activated = selection.activate(&mut after, PROFILE, band);
        assert_eq!(activated, error, "{selection:?}: both methods");
        assert!(after == before, "{selection:?}: nothing changed");
        Ok(error.err().ok_or("it is refused")?)
    };
    assert_eq!(
        refused(DrSelection::new(slot(7)?), Band::A)?,
        DrError::NoEntry { entry: slot(7)? },
        "an empty slot"
    );
    let above = DrSelection::new(slot(3)?);
    assert_eq!(
        refused(above, Band::A)?,
        DrError::NotReceived {
            entry: slot(3)?,
            band: Band::A,
            frequency: Frequency::new(300_000_000)?
        },
        "band A does not receive 300 MHz"
    );
    let _band_b = with(&before, above, Band::B)?;
    let error = refused(DrSelection::new(slot(5)?), Band::B)?;
    assert!(
        matches!(error, DrError::Entry { entry, .. } if entry.index() == 5),
        "1283 MHz: {error:?}"
    );
    let lone = DrSelection::new(slot(4)?);
    assert_eq!(
        refused(lone.through_gateway(StoredCallsign::CQCQCQ), Band::A)?,
        DrError::NoGateway { entry: slot(4)? },
        "no gateway"
    );
    let _repeater = with(&before, lone, Band::A)?;
    for route in [
        DrRoute::IntraZone(callsign("        ")?),
        DrRoute::DirectInput(StoredCallsign::from_bytes([0; 8])),
    ] {
        let selection = DrSelection {
            route,
            ..DrSelection::new(slot(0)?)
        };
        assert_eq!(
            refused(selection, Band::A)?,
            DrError::NoCallsign,
            "{route:?}"
        );
    }
    Ok(())
}

/// The radio falls back to the first entry of the list, and to the repeater
/// when a route has no RPT2.
#[test]
fn a_selection_that_the_radio_does_not_use_is_not_read() -> TestResult {
    let mut memory = memory()?;
    for stored in [7, 1499, 1500, 0xFFFF_u16] {
        memory.put(SLOTS_A, &stored.to_le_bytes())?;
        assert_eq!(
            DrSelection::read(&memory, PROFILE, Band::A)?,
            None,
            "slot {stored} has no repeater"
        );
    }
    memory.put(SLOTS_A, &[4, 0])?;
    for (route, name) in [(1, "intra-zone"), (2, "inter-zone"), (3, "direct input")] {
        memory.put(RECORD_A + 14, &[0x80 | route << 2])?;
        assert_eq!(
            DrSelection::read(&memory, PROFILE, Band::A)?,
            Some(DrSelection::new(slot(4)?)),
            "{name} without RPT2"
        );
    }
    memory.put(RECORD_A, &[0xFF; 40])?;
    let result = DrSelection::read(&memory, PROFILE, Band::A);
    assert!(
        matches!(result, Err(DrError::Record { band: Band::A, .. })),
        "{result:?}"
    );
    Ok(())
}

/// DR mode passes over analog repeaters, so none is found, read or stored.
#[test]
fn an_analog_repeater_is_no_selection() -> TestResult {
    let mut memory = memory()?;
    let kind = RepeaterListKind::Repeater;
    let mut list = RepeaterList::read(&memory, kind)?;
    let analog = slot(0)?;
    list.get_mut(analog)
        .ok_or("the first repeater")?
        .set_mode(RepeaterMode::FmNarrow);
    list.store(&mut memory)?;
    assert_eq!(
        DrSelection::read(&memory, PROFILE, Band::A)?,
        None,
        "slot 0 is selected"
    );
    assert_eq!(
        DrSelection::find(&memory, kind, DstarCallsign::with_module("W1AW", 'B')?),
        Ok(DrSelection::new(slot(6)?)),
        "the other one with this callsign"
    );
    let selection = DrSelection::new(analog);
    let refused = DrError::Analog { entry: analog };
    assert_eq!(selection.channel(&memory), Err(refused.clone()), "channel");
    let before = memory.clone();
    assert_eq!(
        selection.store(&mut memory, PROFILE, Band::A),
        Err(refused),
        "store"
    );
    assert!(memory == before, "nothing changed");
    Ok(())
}

#[test]
fn a_repeater_can_be_kept_as_a_channel() -> TestResult {
    let mut memory = memory()?;
    let selection = DrSelection::new(slot(0)?).through_gateway(StoredCallsign::CQCQCQ);
    let record = selection.channel(&memory)?;
    let address = MemoryChannelAddress::regular(7)?;
    let mut channels = Channels::read(&memory)?;
    channels.set_record(address, &record, false)?;
    channels.store(&mut memory)?;
    let entry = Channels::read(&memory)?.entry(address)?;
    let stored = entry.record().ok_or("empty")?;
    assert_eq!(stored, &record, "the channel");
    assert_eq!(stored.mode.mode(), OperatingMode::Dr, "the mode");
    assert_eq!(
        stored.tone.list(),
        Some(RepeaterListKind::Repeater),
        "the list"
    );
    assert_eq!(stored.rpt1.text(), "W1AW   B", "RPT1");
    assert_eq!(stored.rpt2.text(), "W1AW   G", "RPT2");
    assert_eq!(
        DrSelection::new(slot(7)?).channel(&memory),
        Err(DrError::NoEntry { entry: slot(7)? }),
        "an empty slot"
    );
    Ok(())
}

/// The lists have other numbers for the shift than the channels.
#[test]
fn a_band_takes_the_shift_and_the_offset_of_the_repeater() -> TestResult {
    let memory = memory()?;
    for (index, shift, offset) in [
        (0, ShiftDirection::Plus, 5_000_000),
        (1, ShiftDirection::Minus, 600_000),
        (2, ShiftDirection::Simplex, 5_000_000),
    ] {
        let record = DrSelection::new(slot(index)?).channel(&memory)?;
        let offset = TransmitSetting::Offset(OffsetFrequency::new(offset)?);
        assert_eq!(
            (record.shift(), record.transmit()),
            (shift, offset),
            "slot {index}"
        );
    }
    Ok(())
}

#[test]
fn a_selection_that_was_not_read_is_an_error() -> TestResult {
    let whole = memory()?;
    let regions = DrSelection::regions(PROFILE);
    let mut part = filled(&regions, 0)?;
    for &region in &regions {
        let bytes = whole.bytes(region)?.to_vec();
        part.bytes_mut(region)?.copy_from_slice(&bytes);
    }
    let selection = DrSelection::new(slot(2)?);
    for band in [Band::A, Band::B] {
        selection.activate(&mut part, PROFILE, band)?;
        assert_eq!(
            DrSelection::read(&part, PROFILE, band)?,
            Some(selection),
            "the regions are enough"
        );
        let result = DrSelection::read(&part, Profile::Pm2, band);
        assert!(matches!(result, Err(DrError::NotRead(_))), "{result:?}");
        let result = selection.store(&mut part, Profile::Pm2, band);
        assert!(matches!(result, Err(DrError::NotRead(_))), "{result:?}");
    }
    Ok(())
}

/// The mode bytes are the ones that the VFO memory reads.
#[test]
fn the_vfo_memory_sees_the_dr_mode() -> TestResult {
    use crate::memory::vfo::{VfoBand, VfoMemory};

    let mut memory = memory()?;
    for (index, band) in (0_u32..).zip(VfoBand::ALL) {
        let hertz = |mhz: u16| (u32::from(mhz) * 1_000_000).to_le_bytes();
        let (lower, end) = band.range_mhz();
        let record = match index {
            0..4 => 0x5_2200 + 48 * index,
            4..9 => 0x5_2300 + 48 * (index - 4),
            _ => 0x5_2400,
        };
        memory.put(record, &NEW_RECORD)?;
        memory.put(record, &hertz(lower))?;
        memory.put(0x5_2488 + 8 * index, &hertz(lower))?;
        memory.put(0x5_248C + 8 * index, &hertz(end))?;
    }
    memory.put(MODE_B + 2, &[4])?;
    DrSelection::new(slot(0)?).activate(&mut memory, PROFILE, Band::B)?;
    let vfo = VfoMemory::read(&memory, PROFILE)?;
    assert_eq!(vfo.tuning_mode(Band::A), TuningMode::Vfo, "band A");
    assert_eq!(
        vfo.tuning_mode(Band::B),
        TuningMode::DStarRepeater,
        "band B"
    );
    assert_eq!(vfo.in_use(Band::B).to_bytes(), W1AW_B, "what band B uses");
    Ok(())
}
