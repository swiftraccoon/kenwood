use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const EMPTY: [u8; 6] = [0, 1, 0xFF, 0xFF, 0xFF, 0xFF];
/// A value that [`Number`] cannot be.
const WRONG: u8 = 0xEE;

/// An entry of a number and a byte that is 0 when the slot is in use.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Number(u8);

impl Linked<6> for Number {
    type Error = u8;

    const EMPTY_SLOT: [u8; 6] = EMPTY;

    fn is_empty_slot([_, state, ..]: &[u8; 6]) -> bool {
        *state != 0
    }

    fn from_slot([number, ..]: [u8; 6]) -> Result<Self, u8> {
        if number == WRONG {
            Err(number)
        } else {
            Ok(Self(number))
        }
    }

    fn to_slot(&self) -> [u8; 6] {
        [self.0, 0, 0xFF, 0xFF, 0xFF, 0xFF]
    }
}

/// A slot in use, with the slots before and after it.
fn slot(number: u8, before: Option<u16>, after: Option<u16>) -> [u8; 6] {
    let [a, b, c, d] = pair_bytes(before, after);
    [number, 0, a, b, c, d]
}

fn read(stored: &[[u8; 6]], first: Option<u16>) -> Chain<Number, 6> {
    // The radio does not look at the last slot.
    Chain::read(stored, pair_bytes(first, Some(77)))
}

fn order(chain: &Chain<Number, 6>) -> Vec<(u16, u8)> {
    chain
        .iter()
        .map(|(slot, number)| (slot, number.0))
        .collect()
}

/// What the slots and the ends hold after `chain` was written over `stored`.
fn written(chain: &Chain<Number, 6>, stored: &[[u8; 6]]) -> (Vec<[u8; 6]>, [u8; 4]) {
    let mut stored = stored.to_vec();
    let ends = chain.write(&mut stored);
    (stored, ends)
}

#[test]
fn the_order_follows_the_slot_after_each_entry() {
    // The slots before the entries are wrong, and the radio does not look at them.
    let stored = [
        slot(10, Some(9), None),
        EMPTY,
        slot(12, None, Some(3)),
        slot(13, Some(5), Some(0)),
    ];
    let chain = read(&stored, Some(2));
    assert_eq!(order(&chain), [(2, 12), (3, 13), (0, 10)]);
    assert_eq!(chain.faults(), [], "nothing is wrong with it");
    let backwards: Vec<u16> = chain.iter().rev().map(|(slot, _)| slot).collect();
    assert_eq!(backwards, [0, 3, 2], "from the end");
    assert_eq!(order(&read(&[EMPTY, EMPTY], None)), [], "an empty list");
}

#[test]
fn an_empty_slot_on_the_way_is_passed_over() {
    let stored = [
        slot(10, None, Some(1)),
        [99, 1, 0, 0, 2, 0],
        slot(12, Some(0), None),
    ];
    let chain = read(&stored, Some(0));
    assert_eq!(order(&chain), [(0, 10), (2, 12)]);
    assert_eq!(chain.faults(), []);
}

#[test]
fn an_order_that_leads_nowhere_or_round_in_a_circle_is_named() {
    let nowhere = [slot(10, None, Some(4)), slot(11, None, None)];
    let circle = [
        slot(10, None, Some(1)),
        slot(11, Some(0), Some(0)),
        slot(12, None, None),
    ];
    for (stored, first, expected, broken) in [
        (&nowhere[..], 0, vec![(0, 10), (1, 11)], 4),
        (&nowhere[..], 9, vec![(0, 10), (1, 11)], 9),
        (&circle[..], 0, vec![(0, 10), (1, 11), (2, 12)], 0),
        (&circle[..], 1, vec![(1, 11), (0, 10), (2, 12)], 1),
    ] {
        let mut chain = read(stored, Some(first));
        assert_eq!(
            order(&chain),
            expected,
            "from {first}: every entry is there"
        );
        let fault = OrderFault::Broken { slot: broken };
        assert_eq!(chain.faults(), [fault], "from {first}");
        chain.mend_order();
        assert_eq!(chain.faults(), [], "from {first}");
        let (slots, _ends) = written(&chain, stored);
        let first = expected.first().map(|(slot, _)| *slot);
        assert_eq!(read(&slots, first), chain, "its order is whole now");
    }
}

#[test]
fn an_entry_that_the_order_misses_comes_last_and_is_named() {
    let stored = [
        slot(10, None, None),
        slot(11, None, None),
        slot(12, None, Some(1)),
        EMPTY,
        slot(14, None, None),
    ];
    let chain = read(&stored, Some(2));
    assert_eq!(order(&chain), [(2, 12), (1, 11), (0, 10), (4, 14)]);
    let missed = [0, 4].map(|slot| OrderFault::Missed { slot });
    assert_eq!(chain.faults(), missed);
    assert_eq!(read(&stored, None).faults().len(), 4, "no first slot");

    // Every change gives the list a whole order.
    let calls: [fn(&mut Chain<Number, 6>); 3] = [
        |chain| chain.insert(3, Number(13), None),
        |chain| {
            let _removed = chain.remove(4);
        },
        |chain| chain.relocate(4, None),
    ];
    for call in calls {
        let mut changed = chain.clone();
        call(&mut changed);
        assert_eq!(changed.faults(), []);
    }
    let mut same = chain.clone();
    assert_eq!(same.remove(3), None, "an empty slot");
    same.relocate(3, None);
    assert_eq!(same, chain, "nothing has changed");
}

#[test]
fn bytes_that_are_no_entry_keep_their_place_and_are_written_back() {
    let wrong = [WRONG, 0, 1, 2, 2, 0];
    let stored = [slot(10, None, Some(1)), wrong, slot(12, Some(1), None)];
    let mut chain = read(&stored, Some(0));
    assert_eq!(order(&chain), [(0, 10), (2, 12)], "the entries around it");
    assert!(chain.unreadable().eq([(1, WRONG)]), "its slot and why");
    assert!(chain.uses(1), "its slot is not free");
    let (slots, ends) = written(&chain, &stored);
    assert_eq!(slots, [stored[0], slot(WRONG, Some(0), Some(2)), stored[2]]);
    assert_eq!(ends, pair_bytes(Some(0), Some(2)));
    assert_eq!(read(&slots, Some(0)), chain, "its wrong links do not count");

    assert_eq!(chain.remove(1), None, "no entry comes back");
    assert_eq!(chain.unreadable().count(), 0, "but it is gone");
    let (slots, _ends) = written(&chain, &stored);
    let without = [slot(10, None, Some(2)), EMPTY, slot(12, Some(0), None)];
    assert_eq!(slots, without);
}

#[test]
fn writing_links_the_entries_and_empties_only_slots_that_were_in_use() {
    // Slot 2 is empty in a form of its own.
    let own = [7, 9, 1, 2, 3, 4];
    let stored = [slot(10, None, Some(1)), slot(11, Some(0), None), own, EMPTY];
    let mut chain = read(&stored, Some(0));
    assert_eq!(chain.remove(0), Some(Number(10)));
    assert_eq!(chain.remove(0), None, "the slot is empty now");
    chain.insert(3, Number(13), Some(1));
    assert_eq!(order(&chain), [(3, 13), (1, 11)]);
    let (slots, ends) = written(&chain, &stored);
    let expected = [EMPTY, slot(11, Some(3), None), own, slot(13, None, Some(1))];
    assert_eq!(slots, expected);
    assert_eq!(ends, [3, 0, 1, 0], "first and last");
    assert_eq!(order(&read(&slots, Some(3))), order(&chain), "read back");

    let (slots, ends) = written(&Chain::new(), &stored);
    assert_eq!(slots, [EMPTY, EMPTY, own, EMPTY]);
    assert_eq!(ends, [0xFF; 4]);
}

#[test]
fn an_entry_keeps_its_slot_when_it_is_moved() -> TestResult {
    let mut chain = Chain::from_entries([10, 11, 12].map(Number));
    assert_eq!(order(&chain), [(0, 10), (1, 11), (2, 12)]);
    chain.relocate(2, Some(0));
    assert_eq!(order(&chain), [(2, 12), (0, 10), (1, 11)], "to the front");
    chain.relocate(2, Some(1));
    assert_eq!(order(&chain), [(0, 10), (2, 12), (1, 11)], "backwards");
    chain.relocate(2, Some(2));
    assert_eq!(order(&chain), [(0, 10), (2, 12), (1, 11)], "itself");
    chain.relocate(0, None);
    assert_eq!(order(&chain), [(2, 12), (1, 11), (0, 10)], "to the end");
    chain.relocate(8, Some(1));
    assert_eq!(chain.iter().count(), 3, "there is nothing in slot 8");

    assert_eq!(chain.first_free(3), None, "all three slots are in use");
    assert_eq!(chain.first_free(4), Some(3));
    let _removed = chain.remove(1).ok_or("slot 1 is in use")?;
    assert_eq!(chain.first_free(3), Some(1), "the first one that is free");
    chain.insert(1, Number(20), None);
    assert_eq!(order(&chain), [(2, 12), (0, 10), (1, 20)], "at the end");
    for (_, number) in chain.iter_mut() {
        number.0 += 1;
    }
    let entries: Vec<_> = chain.into_entries().map(|(_, number)| number.0).collect();
    assert_eq!(entries, [13, 11, 21]);
    Ok(())
}
