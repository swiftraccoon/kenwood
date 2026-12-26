use super::*;
use crate::types::CHANNEL_RECORD_SIZE;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The record that firmware 1.02 and 1.03 make in DR mode of a repeater in the
/// list, at 147.390 MHz.
const FROM_DR_MODE: [u8; CHANNEL_RECORD_SIZE] =
    *b"\x30\xFE\xC8\x08\xC0\x27\x09\x00\x22\x41\x01\xF5\x08\x00\x88REF030CLW1AW   CW1AW   G\x00";

fn with(place: usize, byte: u8) -> Result<[u8; CHANNEL_RECORD_SIZE], &'static str> {
    let mut record = FROM_DR_MODE;
    *record.get_mut(place).ok_or("a byte of the record")? = byte;
    Ok(record)
}

#[test]
fn a_channel_from_dr_mode_names_the_list_of_its_repeater() -> TestResult {
    for (byte, list, shown) in [
        (0xF5, RepeaterListKind::Repeater, "repeater list"),
        (0xF0, RepeaterListKind::Hotspot, "hotspot list"),
    ] {
        let record = with(11, byte)?;
        let channel = StoredChannel::from_bytes(&record)?;
        assert_eq!(channel.tone, StoredTone::List(list));
        assert_eq!(channel.tone.list(), Some(list));
        assert_eq!(channel.tone.to_string(), shown);
        assert_eq!(channel.to_bytes(), record, "the byte stays");
        assert_eq!(
            channel.cat_record()?.to_wire_fields(),
            "0147390000,0000600000,2,2,4,0,0,0,0,0,1,24,08,000,8,REF030CL,0,00",
            "as the radio reports it"
        );
    }
    let tone = ToneCode::new(8)?;
    let channel = StoredChannel::from_bytes(&with(11, 8)?)?;
    assert_eq!(channel.tone, tone.into(), "a DR channel can have a tone");
    assert_eq!(channel.tone.list(), None);
    assert_eq!(channel.tone.to_string(), "88.5 Hz");
    for byte in [50, 0xEF, 0xF1, 0xF4, 0xF6, 0xFF] {
        let refused = StoredChannel::from_bytes(&with(11, byte)?);
        assert!(refused.is_err(), "{byte:#04X} is neither: {refused:?}");
    }
    Ok(())
}

#[test]
fn a_route_is_two_bits_of_byte_14() -> TestResult {
    for (number, route) in (0..).zip(RepeaterRoute::ALL) {
        let record = with(14, 0x80 | number << 2)?;
        let channel = StoredChannel::from_bytes(&record)?;
        assert_eq!(channel.route, route);
        assert_eq!(route.as_raw(), number, "{route}");
        assert_eq!(channel.to_bytes(), record);
    }
    Ok(())
}

#[test]
fn the_repeaters_of_a_channel_set_both_callsigns_and_the_route() -> TestResult {
    let repeater = StoredCallsign::new("N0CALL B")?;
    let other = StoredCallsign::new("N0CALL C")?;
    let gateway = StoredCallsign::new("N0CALL G")?;
    for (repeaters, bits, callsigns) in [
        (ChannelRepeater::Direct, 0x0C, b"DIRECT\0\0DIRECT\0\0"),
        (
            ChannelRepeater::Repeater(repeater),
            0x00,
            b"N0CALL BN0CALL B",
        ),
        (
            ChannelRepeater::IntraZone { repeater, other },
            0x04,
            b"N0CALL BN0CALL C",
        ),
        (
            ChannelRepeater::Gateway { repeater, gateway },
            0x08,
            b"N0CALL BN0CALL G",
        ),
    ] {
        let mut channel = StoredChannel::from_bytes(&FROM_DR_MODE)?;
        channel.set_repeater(repeaters);
        let mut expected = with(14, 0x80 | bits)?;
        expected
            .get_mut(23..39)
            .ok_or("RPT1 and RPT2")?
            .copy_from_slice(callsigns);
        assert_eq!(channel.to_bytes(), expected, "{repeaters:?}");
    }
    Ok(())
}
