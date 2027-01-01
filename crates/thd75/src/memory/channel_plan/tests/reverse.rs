//! Where a radio receives and transmits after the words of an edit.

use super::*;

const PLUS: u8 = 1;
const MINUS: u8 = 2;
const MINUS_7_6: u8 = 3;
const SPLIT: u8 = 4;
const REVERSE: u8 = 8;

/// An image whose channel 5 has these frequencies and these bits of byte
/// `0x0A`.
fn stored(receives: u32, value: u32, bits: u8) -> Result<MemoryImage, BoxError> {
    let mut draft = ChannelDraft::from_entry(&entry(5, "FIRST")?)?;
    let mut bytes = draft.record.to_bytes();
    bytes[..4].copy_from_slice(&receives.to_le_bytes());
    bytes[4..8].copy_from_slice(&value.to_le_bytes());
    bytes[0x0A] = bits;
    draft.record = StoredChannel::from_bytes(&bytes)?;
    let mut image = blank()?;
    image.channels_mut().set(&draft.into_entry()?)?;
    Ok(image)
}

/// Where a radio receives and transmits on channel 5. This reads the stored
/// bytes, so it does not depend on the arithmetic that it tests.
fn on_the_air(image: &MemoryImage) -> Result<(u32, u32), BoxError> {
    let entry = image.channels().get(RegularChannel::new(5)?)?;
    let bytes = entry.programmed().ok_or("channel 5 is empty")?.to_bytes();
    let [r0, r1, r2, r3, v0, v1, v2, v3, _, _, bits, ..] = bytes;
    let receives = u32::from_le_bytes([r0, r1, r2, r3]);
    let value = u32::from_le_bytes([v0, v1, v2, v3]);
    let reversed = bits & REVERSE != 0;
    let transmits = match bits & 7 {
        0 => receives,
        PLUS if reversed => receives - value,
        PLUS => receives + value,
        MINUS if reversed => receives + value,
        MINUS => receives - value,
        MINUS_7_6 if reversed => receives + 7_600_000,
        MINUS_7_6 => receives - 7_600_000,
        _ => value,
    };
    Ok((receives, transmits))
}

fn edit(image: &mut MemoryImage, words: &str) -> TestResult {
    ChannelFields::parse(words.split(' '))?
        .edit(image, &[RegularChannel::new(5)?])?
        .apply_to_image(image)?;
    Ok(())
}

#[test]
fn an_edit_with_reverse_gives_the_frequencies_of_the_repeater() -> TestResult {
    let normal = (146_940_000, 600_000, MINUS);
    let reversed = (146_340_000, 600_000, MINUS | REVERSE);
    let split = (145_000_000, 147_500_000, SPLIT);
    let whole = "hz=146940000 shift=minus offset=600000 reverse=on";
    for ((receives, value, bits), words, wanted) in [
        (normal, "reverse=on", (146_340_000, 146_940_000)),
        (normal, "reverse=off", (146_940_000, 146_340_000)),
        (reversed, "reverse=off", (146_940_000, 146_340_000)),
        (reversed, "reverse=on", (146_340_000, 146_940_000)),
        (
            (147_120_000, 600_000, PLUS),
            "reverse=on",
            (147_720_000, 147_120_000),
        ),
        (
            (145_000_000, 600_000, PLUS),
            "reverse=on",
            (145_600_000, 145_000_000),
        ),
        (
            (439_100_000, 0, MINUS_7_6),
            "reverse=on",
            (431_500_000, 439_100_000),
        ),
        (
            (146_520_000, 600_000, 0),
            "reverse=on",
            (146_520_000, 146_520_000),
        ),
        // The other words describe the channel without reverse.
        (normal, whole, (146_340_000, 146_940_000)),
        (reversed, whole, (146_340_000, 146_940_000)),
        (split, whole, (146_340_000, 146_940_000)),
        (
            reversed,
            "shift=plus reverse=on",
            (147_540_000, 146_940_000),
        ),
        (
            reversed,
            "offset=1000000 reverse=off",
            (146_940_000, 145_940_000),
        ),
        (
            reversed,
            "tx=147000000 reverse=off",
            (146_940_000, 147_000_000),
        ),
        // Without `reverse` the frequency is the one that is received.
        (reversed, "hz=146400000", (146_400_000, 147_000_000)),
        (reversed, "name=OTHER", (146_340_000, 146_940_000)),
        // The flag has no effect on an odd split.
        (
            (145_000_000, 147_500_000, SPLIT | REVERSE),
            "reverse=off",
            (145_000_000, 147_500_000),
        ),
    ] {
        let mut image = stored(receives, value, bits)?;
        for time in ["once", "twice"] {
            edit(&mut image, words)?;
            assert_eq!(on_the_air(&image)?, wanted, "{words} {time}");
        }
    }
    Ok(())
}

#[test]
fn reverse_twice_gives_the_same_channel() -> TestResult {
    for (receives, value, bits) in [
        (146_940_000, 600_000, MINUS),
        (147_120_000, 600_000, PLUS),
        (439_100_000, 0, MINUS_7_6),
        (146_520_000, 600_000, 0),
    ] {
        let image = stored(receives, value, bits)?;
        let mut twice = image.clone();
        for words in ["reverse=on", "reverse=off"] {
            edit(&mut twice, words)?;
        }
        assert_eq!(
            twice.channels().get(RegularChannel::new(5)?)?,
            image.channels().get(RegularChannel::new(5)?)?,
            "{receives} {bits:#x}"
        );
    }
    Ok(())
}

#[test]
fn an_edit_that_reverse_does_not_allow_says_why() -> TestResult {
    let five = RegularChannel::new(5)?;
    let reversed = (146_340_000, 600_000, MINUS | REVERSE);
    let needs = "channel 5 has reverse on, so shift, offset and tx need reverse";
    let split = "channel 5 cannot be stored: reverse value 1 out of range (a channel with its own \
                 transmit frequency has no reverse)";
    for ((receives, value, bits), words, reason) in [
        (reversed, "shift=plus", needs),
        (reversed, "offset=1000000", needs),
        (reversed, "tx=147000000", needs),
        (reversed, "tx=147000000 reverse=on", split),
        ((145_000_000, 147_500_000, SPLIT), "reverse=on", split),
        (
            (500_000, 600_000, MINUS),
            "reverse=on",
            "channel 5 cannot be stored: stored channel transmit frequency value -100000 out of \
             range (must be 1-4,294,967,294 Hz)",
        ),
    ] {
        let image = stored(receives, value, bits)?;
        let refused = ChannelFields::parse(words.split(' '))?.edit(&image, &[five]);
        assert_eq!(
            refused.err().ok_or(words)?.to_string(),
            reason,
            "{receives} {words}"
        );
    }
    Ok(())
}
