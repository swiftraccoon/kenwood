use super::*;
use crate::protocol::mcp::regions::{is_refused_page, is_writable_page, menu_regions};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Every choice of parts, each in the order of [`MemoryPart::ALL`].
fn choices() -> impl Iterator<Item = Vec<MemoryPart>> {
    (0_u32..1 << MemoryPart::ALL.len()).map(|choice| {
        MemoryPart::ALL
            .into_iter()
            .enumerate()
            .filter(|(bit, _)| choice & (1 << bit) != 0)
            .map(|(_, part)| part)
            .collect()
    })
}

#[test]
fn a_part_has_a_place_of_its_own() {
    let mut taken = menu_regions();
    for part in MemoryPart::ALL {
        let regions = part.regions();
        assert_ne!(regions, [], "{part}");
        for region in &regions {
            assert!(
                !taken.iter().any(|other| other.overlaps(*region)),
                "{part}: {region:?}"
            );
        }
        taken.extend(regions);
        let pages = part.pages();
        assert_ne!(pages, [], "{part}");
        assert!(!pages.iter().copied().any(is_refused_page), "{part}");
        assert_eq!(
            part.is_restorable(),
            pages.iter().copied().all(is_writable_page),
            "{part}"
        );
    }
}

#[test]
fn a_note_names_the_parts_and_is_read_again() -> TestResult {
    for parts in choices().filter(|parts| !parts.is_empty()) {
        let note = note_of(&parts);
        assert!(note.len() <= 60 && note.is_ascii(), "{note}");
        let read = parts_in(&note).ok_or_else(|| format!("{note} is a note"))?;
        assert_eq!(read.len(), parts.len(), "{note}");
        assert!(parts.iter().all(|part| read.contains(part)), "{note}");
    }
    assert_eq!(
        note_of(&MemoryPart::ALL),
        "With networks, devices, positions, received, pictures 012345"
    );
    Ok(())
}

#[test]
fn another_text_is_no_note() {
    for text in [
        "",
        "With ",
        "With",
        "with networks",
        "With networks and devices",
        "With networks,devices",
        "With my new channels",
        "With pictures 6",
        "Backup of October",
    ] {
        assert_eq!(parts_in(text), None, "{text:?}");
    }
}
