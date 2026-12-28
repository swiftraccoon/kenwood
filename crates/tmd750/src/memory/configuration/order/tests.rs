use super::*;
use crate::memory::configuration::fixture;
use crate::protocol::mcp::regions::writable_page_for;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What a standard backup reads, with these channels stored and all others
/// empty.
fn stored(slots: &[u16]) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = fixture::standard(0)?;
    for slot in CHANNELS {
        let is_stored = slots.contains(&slot);
        let code = if is_stored { 5 } else { BandCode::EMPTY };
        memory.put(flag_region(slot).start(), &[code])?;
        if is_stored {
            memory.put(record_region(slot).start(), &[7; 40])?;
            memory.put(name_region(slot).start(), b"Name")?;
        }
    }
    Ok(memory)
}

/// The addresses of the pages that turn `before` into `after`, in their order.
fn written(
    before: &Configuration,
    after: &Configuration,
) -> Result<Vec<u32>, Box<dyn std::error::Error>> {
    let pages = before.replacements(after)?;
    Ok(pages
        .iter()
        .map(|change| change.page().address().as_u32())
        .collect())
}

#[test]
fn a_channel_is_marked_as_stored_after_its_data() -> TestResult {
    let (none, some) = (stored(&[])?, stored(&[5, 700])?);
    assert_eq!(
        written(&none, &some)?,
        [0x4000, 0xB400, 0x1_0000, 0x1_2B00, 0x2000, 0x2A00],
        "the records, the names, the marks"
    );
    assert_eq!(
        written(&some, &none)?,
        [0x2000, 0x2A00, 0x4000, 0xB400, 0x1_0000, 0x1_2B00],
        "a channel that is cleared loses its mark first"
    );
    Ok(())
}

#[test]
fn a_page_with_a_stored_and_a_cleared_channel_goes_before_the_marks() -> TestResult {
    let (before, after) = (stored(&[5, 20])?, stored(&[4, 20])?);
    assert_eq!(written(&before, &after)?, [0x4000, 0x1_0000, 0x2000]);
    // The records of the channels 5 and 6 are in different pages.
    let after = stored(&[6, 20])?;
    assert_eq!(
        written(&before, &after)?,
        [0x4100, 0x1_0000, 0x2000, 0x4000]
    );
    Ok(())
}

#[test]
fn everything_else_is_written_in_address_order_before_the_marks() -> TestResult {
    let before = stored(&[5])?;
    let mut after = stored(&[])?;
    // A setting, the name of a CALL channel, the name of a group and a setting of
    // PM Off.
    for address in [0x40, 0x1_4700, 0x1_4800, 0x5_0002] {
        after.put(address, &[1])?;
    }
    assert_eq!(
        written(&before, &after)?,
        [0x38, 0x1_4700, 0x1_4800, 0x5_0000, 0x2000, 0x4000, 0x1_0000]
    );
    // The mark of a CALL channel comes after its record too.
    let mut after = before.clone();
    after.put(flag_region(1137).start(), &[3])?;
    after.put(record_region(1137).start(), &[1])?;
    assert_eq!(written(&before, &after)?, [0xFD00, 0x3100]);
    Ok(())
}

/// The names alone can be read and written without the flags.
#[test]
fn channels_whose_flags_were_not_read_count_as_stored() -> TestResult {
    let names = [Region::new(0x1_0000, 0x1_0200)?];
    let before = fixture::filled(&names, 0)?;
    let after = fixture::filled(&names, 1)?;
    assert_eq!(written(&before, &after)?, [0x1_0000, 0x1_0100]);
    for change in before.replacements(&after)? {
        assert_eq!(turn(&change, &after), Turn::Data);
    }
    Ok(())
}

#[test]
fn pages_that_are_only_compared_go_first() -> TestResult {
    let (before, after) = (stored(&[5])?, stored(&[])?);
    let unchanged = [0x1_4800, 0x4100].map(|address| {
        let address = Address::new(address).ok();
        address.and_then(writable_page_for)
    });
    let pages = before.guarded_replacements(&after, unchanged.into_iter().flatten())?;
    let pages: Vec<_> = pages
        .iter()
        .map(|change| (change.page().address().as_u32(), change.is_noop()))
        .collect();
    assert_eq!(
        pages,
        [
            (0x4100, true),
            (0x1_4800, true),
            (0x2000, false),
            (0x4000, false),
            (0x1_0000, false)
        ]
    );
    Ok(())
}
