//! A session goes on when a message between the computer and the main unit is
//! lost, damaged or late, and when the radio takes its time. It ends at another
//! port when the connection breaks.
//!
//! The main unit drops a message of which a byte is missing on the line inside
//! the radio, and says nothing. These tests also change and remove single bytes
//! where the firmware does not notice it.

use std::future::ready;
use std::slice::from_ref;
use std::time::Duration;

use kenwood_tmd750::error::McpError;
use kenwood_tmd750::protocol::mcp::{
    ACK, ENTER, EXIT, FILL, HEADER_LEN, Header, NAK, READ, WRITE, regions,
};
use kenwood_tmd750::radio::programming::{McpSession, PageReplacement};
use kenwood_tmd750::types::{
    Address, CatMemoryChannelRecord, ChannelName, MemoryChannelAddress, Page,
};
use kenwood_tmd750::{Channels, Error, Radio};
use kenwood_transport::Transport;
use tmd750_emu::radio::Direction::{self, ToComputer, ToRadio};
use tmd750_emu::radio::{EmulatedRadio, Fault, Port};
use tokio::time::{Instant, sleep};

use super::kiss::SlowLine;
use super::one_call::BothPorts;
use super::support::{
    Failure, Findings, PORTS_VANISH, TestResult, connect, find_radio, read_memory, stored_regions,
    switch_off_and_on, switch_on, write, write_memory,
};
use crate::checks;
use crate::checks::records::plain;

/// The bytes of a page that one request writes.
const HALF: usize = 128;

/// The bytes of a message on the line inside the radio beside those of the
/// computer.
const LINE_BYTES: usize = 24;

/// A value that [`pattern`] never has.
const OTHER: u8 = 0x2A;

/// How many milliseconds later a message can come to the radio. It waits for a
/// request for one second.
const LATE_TO_RADIO: [u64; 9] = [90, 250, 390, 410, 590, 610, 750, 850, 950];

/// How many milliseconds later an answer can come beside that. The session
/// waits for ten seconds, and keeps the radio in programming mode.
const LATER_TO_COMPUTER: [u64; 3] = [1_500, 4_000, 9_000];

fn page_at(address: u32) -> Result<Page, Failure> {
    Ok(regions::writable_page_for(Address::new(address)?).ok_or("no such page")?)
}

/// Bytes for a page. Those of two numbers in a row differ in every place. None
/// of them is a request, so that the radio does nothing when it takes one for
/// that.
fn pattern(number: u8) -> Vec<u8> {
    (0..=u8::MAX)
        .map(|place| 0x80 | (place % 127).wrapping_add(number))
        .collect()
}

/// Why a call was cut off.
fn cause<T>(result: Result<T, Error>) -> Option<McpError> {
    match result.err()? {
        Error::Mcp(McpError::Interrupted { source, .. }) => match *source {
            Error::Mcp(error) => Some(error),
            _ => None,
        },
        Error::Mcp(error) => Some(error),
        _ => None,
    }
}

fn late(milliseconds: impl IntoIterator<Item = u64>, direction: Direction) -> Vec<Fault> {
    milliseconds
        .into_iter()
        .map(|delay| Fault::late(direction, Duration::from_millis(delay)))
        .collect()
}

/// Each of the 8 bits of each byte of a header, changed in a message.
fn changed_bits(direction: Direction, header: [u8; HEADER_LEN]) -> Vec<Fault> {
    header
        .into_iter()
        .enumerate()
        .flat_map(|(at, byte)| (0..8).map(move |bit| (at, byte ^ (1 << bit))))
        .map(|(at, value)| Fault::byte_changed(direction, at, value))
        .collect()
}

/// What can happen while a page is read, without that the call fails. A byte of
/// the page itself does not change here, because nobody would notice that.
fn reading_faults(page: Page) -> Vec<Fault> {
    let late_answers = || {
        late(
            LATE_TO_RADIO.into_iter().chain(LATER_TO_COMPUTER),
            ToComputer,
        )
    };

    let mut requests = vec![Fault::lost(ToRadio)];
    requests.extend((0..HEADER_LEN).map(|at| Fault::byte_lost(ToRadio, at)));
    requests.extend((0..HEADER_LEN + LINE_BYTES).map(Fault::line_byte_lost));
    requests.extend(late(LATE_TO_RADIO, ToRadio));
    requests.extend(changed_bits(ToRadio, Header::read_request(page)));
    // `a_read_that_becomes_a_write_is_told` has this one.
    requests.retain(|fault| *fault != Fault::byte_changed(ToRadio, 0, FILL));

    let mut answers = vec![Fault::lost(ToComputer)];
    answers.extend((0..HEADER_LEN + page.len()).map(|at| Fault::byte_lost(ToComputer, at)));
    answers.extend(late_answers());
    answers.extend(changed_bits(ToComputer, Header::write_request(page)));
    // This would be one byte for the whole page.
    answers.push(Fault::byte_changed(ToComputer, 0, FILL));

    let mut confirmations = vec![Fault::lost(ToRadio), Fault::lost(ToComputer)];
    confirmations.extend((0..=LINE_BYTES).map(Fault::line_byte_lost));
    confirmations.extend(late(LATE_TO_RADIO, ToRadio));
    confirmations.extend(late_answers());
    confirmations.push(Fault::byte_changed(ToRadio, 0, OTHER));
    confirmations.push(Fault::byte_changed(ToComputer, 0, OTHER));

    [(requests, READ), (answers, WRITE), (confirmations, ACK)]
        .into_iter()
        .flat_map(|(faults, start)| {
            faults
                .into_iter()
                .map(move |fault| fault.starting_with(&[start]))
        })
        .collect()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_page_is_read_whatever_happens_to_a_message() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = page_at(0x1_2000)?;
    let first = session.read_page(page).await?;
    let expected = pattern(0);
    let change = PageReplacement::new(page, &first, &expected)?;
    let _report = write(&mut session, &[change]).await?;

    let mut findings = Findings::default();
    for fault in reading_faults(page) {
        let what = format!("{fault:?}");
        emulated.add_fault(fault)?;
        findings.equal(&what, session.read_page(page).await, &expected);
        findings.equal(&what, emulated.waiting_faults(), &0);
    }
    let _ended = findings.value("the exit", session.exit().await);
    findings.conclude()
}

/// What keeps a write from arriving.
fn lost_writes() -> Vec<Fault> {
    let mut faults = vec![Fault::lost(ToRadio)];
    faults.extend((0..HEADER_LEN + HALF + LINE_BYTES).map(Fault::line_byte_lost));
    faults.extend((0..8).map(|bit| Fault::byte_changed(ToRadio, 0, WRITE ^ (1 << bit))));
    faults
}

/// Lose a write after `passing` others, and the next one too, with which the
/// session repeats it.
fn lose_twice(emulated: &EmulatedRadio, fault: &Fault, passing: usize) -> TestResult {
    emulated.add_fault(fault.clone().after(passing))?;
    emulated.add_fault(fault.clone())?;
    Ok(())
}

/// The radio does not tell that it has missed a request. The session finds it
/// out, and the same change goes through when it is made again.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_write_that_does_not_arrive_twice_is_told() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = page_at(0x1_2000)?;
    let mut held = session.read_page(page).await?;

    let mut findings = Findings::default();
    let mut numbers = (0..=u8::MAX).cycle();
    for fault in lost_writes() {
        let fault = fault.starting_with(&[WRITE]);
        for (part, place) in [(0, 0), (1, 0x80)] {
            let what = format!("{fault:?} of part {part}");
            let new = pattern(numbers.next().ok_or("no number")?);
            let change = PageReplacement::new(page, &held, &new)?;
            lose_twice(&emulated, &fault, part)?;
            let result = write(&mut session, from_ref(&change)).await;
            let error = cause(result);
            let half = page.address().as_u32() + place;
            let is_told = matches!(
                error,
                Some(McpError::WriteNotTaken { address, len: HALF }) if address == half
            );
            findings.holds(is_told, format!("{what}: {error:?}"));

            let written = part * HALF;
            let mixed = new.iter().take(written).chain(held.iter().skip(written));
            let mixed: Vec<u8> = mixed.copied().collect();
            findings.equal(&what, session.read_page(page).await, &mixed);

            let again = write(&mut session, &[change]).await;
            findings.equal(
                &what,
                again.map(|report| report.verified_pages),
                &vec![page],
            );
            findings.equal(&what, emulated.waiting_faults(), &0);
            held = new;
        }
    }
    let _ended = findings.value("the exit", session.exit().await);
    findings.conclude()
}

/// What can happen while a page is written, without that the call fails.
fn writing_faults() -> Vec<Fault> {
    let delays = [90, 290, 310, 590, 610, 890, 950];
    let mut requests = lost_writes();
    requests.extend(late(delays, ToRadio));
    requests.push(Fault::byte_changed(ToRadio, 4, 0x7F));
    for at in HEADER_LEN..HEADER_LEN + HALF {
        requests.push(Fault::byte_lost(ToRadio, at));
        requests.push(Fault::byte_changed(ToRadio, at, OTHER));
    }
    let mut answers = late(delays.into_iter().chain(LATER_TO_COMPUTER), ToComputer);
    answers.push(Fault::lost(ToComputer));
    answers.extend([NAK, WRITE, OTHER].map(|value| Fault::byte_changed(ToComputer, 0, value)));

    let mut faults = Vec::new();
    for part in 0..2 {
        let requests = requests.iter().cloned();
        faults.extend(requests.map(|fault| fault.starting_with(&[WRITE]).after(part)));
        // The first confirmation is for the comparison before the write.
        let answers = answers.iter().cloned();
        faults.extend(answers.map(|fault| fault.starting_with(&[ACK]).after(1 + part)));
    }
    // One byte too many, which gets into the second part.
    faults.push(Fault::byte_changed(ToRadio, 4, 0x81).starting_with(&[WRITE]));
    faults
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_damaged_or_late_write_is_put_right() -> TestResult {
    let emulated = switch_on()?;
    let before = read_memory(&emulated).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = page_at(0x1_2000)?;
    let first = session.read_page(page).await?;
    let mut held = first.clone();
    let mut findings = Findings::default();
    for (fault, number) in writing_faults().into_iter().zip((0..=u8::MAX).cycle()) {
        let what = format!("{fault:?}");
        let new = pattern(number);
        let change = PageReplacement::new(page, &held, &new)?;
        emulated.add_fault(fault)?;
        let report = write(&mut session, &[change]).await;
        findings.equal(
            &what,
            report.map(|report| report.verified_pages),
            &vec![page],
        );
        findings.equal(&what, emulated.waiting_faults(), &0);
        held = new;
    }
    let change = PageReplacement::new(page, &held, &first)?;
    let _report = write(&mut session, &[change]).await?;
    session.exit().await?;
    drop(radio);
    sleep(PORTS_VANISH).await;
    findings.holds(read_memory(&emulated).await? == before, "another page");
    findings.conclude()
}

/// The panel can pass a request on in several messages, of which one gets lost.
/// The radio then waits for the rest of it, or takes that for other requests.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_change_survives_the_loss_of_any_piece() -> TestResult {
    // The two requests for the page, their confirmations, and the write of its
    // parts, which takes five pieces for each.
    const PIECES: u8 = 14;

    let emulated = switch_on()?;
    let mut radio = Radio::new(SlowLine(emulated.connect(Port::PanelUsb).await?));
    let mut session = radio.enter_mcp().await?;
    let page = page_at(0x1_2000)?;
    let mut held = session.read_page(page).await?;
    let mut findings = Findings::default();
    for lost in 0..PIECES {
        let what = format!("piece {lost}");
        let new = pattern(lost);
        let change = PageReplacement::new(page, &held, &new)?;
        emulated.add_fault(Fault::lost(ToRadio).after(lost.into()))?;
        let report = write(&mut session, &[change]).await;
        findings.equal(
            &what,
            report.map(|report| report.verified_pages),
            &vec![page],
        );
        findings.equal(&what, emulated.waiting_faults(), &0);
        held = new;
    }
    let _ended = findings.value("the exit", session.exit().await);
    findings.conclude()
}

/// A damaged request can name a part of the memory that the radio refuses.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_refused_page_does_not_end_the_session() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = page_at(0x1_0100)?;
    let before = session.read_page(page).await?;
    // 0x000100 in place of 0x010100.
    let refused = |start| Fault::byte_changed(ToRadio, 1, 0).starting_with(&[start]);

    emulated.add_fault(refused(READ))?;
    assert_eq!(session.read_page(page).await?, before, "asked once more");

    emulated.add_fault(refused(READ))?;
    emulated.add_fault(refused(READ))?;
    let read = cause(session.read_page(page).await);
    assert!(
        matches!(
            read,
            Some(McpError::Refused {
                address: 0x1_0100,
                len: 256
            })
        ),
        "{read:?}"
    );
    assert_eq!(
        session.read_page(page).await?,
        before,
        "the session goes on"
    );

    let new = pattern(0);
    let change = PageReplacement::new(page, &before, &new)?;
    lose_twice(&emulated, &refused(WRITE), 1)?;
    let written = cause(write(&mut session, from_ref(&change)).await);
    assert!(
        matches!(
            written,
            Some(McpError::Refused {
                address: 0x1_0180,
                len: HALF
            })
        ),
        "{written:?}"
    );
    let report = write(&mut session, &[change]).await?;
    assert_eq!(report.verified_pages, [page], "taken the next time");
    session.exit().await?;
    Ok(())
}

/// The 256 bytes at each of these addresses, if the radio hands them over.
async fn bytes_at<T: Transport>(
    session: &mut McpSession<'_, T>,
    addresses: &[u32],
) -> Vec<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    for address in addresses {
        let page = Address::new(*address).and_then(|address| Page::new(address, 256));
        bytes.push(match page {
            Ok(page) => session.read_page(page).await.ok(),
            Err(_) => None,
        });
    }
    bytes
}

/// The line inside the radio has no check value. One other bit in the address
/// of a write puts the bytes somewhere else, and one in its length takes what
/// follows for bytes of the page.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_write_that_changes_another_place_is_told() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = page_at(0x1_2000)?;
    let mut held = session.read_page(page).await?;

    let mut findings = Findings::default();
    let mut numbers = (0..=u8::MAX).cycle();
    let mut damages = 0;
    for (part, place) in [(0, 0), (1, 0x80)] {
        let half = Page::new(Address::new(page.address().as_u32() + place)?, HALF)?;
        let bits = (1..HEADER_LEN).flat_map(|at| (0..8).map(move |bit| (at, 1 << bit)));
        for (at, bit) in bits {
            let mut header = Header::write_request(half);
            let byte = header.get_mut(at).ok_or("no such byte")?;
            *byte ^= bit;
            let fault = Fault::byte_changed(ToRadio, at, *byte).starting_with(&[WRITE]);
            let what = format!("part {part} with {header:02x?}");
            // Where the bytes go then, and what lies behind the page.
            let [_, high, middle, low, _] = header;
            let start = u32::from_be_bytes([0, high, middle, low]);
            let mut others = vec![start & !0xFF, page.end()];
            others.retain(|other| *other != page.address().as_u32());

            let before = bytes_at(&mut session, &others).await;
            let new = pattern(numbers.next().ok_or("no number")?);
            let change = PageReplacement::new(page, &held, &new)?;
            emulated.add_fault(fault.after(part))?;
            let error = cause(write(&mut session, &[change]).await);
            findings.equal(&what, emulated.waiting_faults(), &0);
            findings.equal(&what, session.read_page(page).await, &new);
            let is_damaged = bytes_at(&mut session, &others).await != before;
            let is_right = match error {
                None => !is_damaged,
                // One part can also have gone to the place of the other one.
                Some(McpError::DamagedRequest { .. }) => is_damaged || (at, bit) == (3, 0x80),
                Some(_) => false,
            };
            findings.holds(is_right, format!("{what}: damage {is_damaged}, {error:?}"));
            damages += usize::from(is_damaged);
            held = new;
        }
    }
    findings.holds(damages > 0, "the radio does not check the address");
    let _ended = findings.value("the exit", session.exit().await);
    findings.conclude()
}

/// Another first byte makes a request to fill or to write the page of the one
/// to read it. The radio takes the lone [`ACK`]s after it for the bytes.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_read_that_becomes_a_write_is_told() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let whole = page_at(0x1_2000)?;
    let short = Page::new(whole.address(), 40)?;
    let changed = |first| Fault::byte_changed(ToRadio, 0, first).starting_with(&[READ]);

    let mut findings = Findings::default();
    for (page, first) in [(whole, FILL), (short, FILL), (short, WRITE)] {
        let what = format!("{} of {} bytes", char::from(first), page.len());
        let held = session.read_page(whole).await?;
        let change = PageReplacement::new(whole, &held, &pattern(0))?;
        let _report = write(&mut session, &[change]).await?;
        emulated.add_fault(changed(first))?;
        let read = cause(session.read_page(page).await);
        let is_told = matches!(
            read,
            Some(McpError::DamagedRequest { address: 0x1_2000, len }) if len == page.len()
        );
        findings.holds(is_told, format!("{what}: {read:?}"));
        let is_damaged = !pattern(0).starts_with(&session.read_page(page).await?);
        findings.holds(is_damaged, format!("{what}: the radio took the bytes"));
    }

    // The bytes for a whole page do not come in time. So the radio keeps the old
    // ones, and answers nothing more.
    let held = session.read_page(whole).await?;
    emulated.add_fault(changed(WRITE))?;
    let read = session.read_page(whole).await;
    findings.holds(
        matches!(read, Err(Error::Timeout { .. })),
        format!("{read:?}"),
    );
    findings.holds(!session.is_ready(), "nothing more is sent");
    drop(radio);
    let emulated = switch_off_and_on(emulated)?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    findings.equal("the page", session.read_page(whole).await, &held);
    session.exit().await?;
    findings.conclude()
}

/// Only what the radio sends is lost, from any message on. It hears the last
/// exit, and nobody has to turn it off.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_radio_that_nobody_hears_leaves_programming_mode() -> TestResult {
    // More answers than the radio gives until then.
    const ANSWERS: usize = 100;

    let page = page_at(0x1_2000)?;
    // The page, its confirmation, and those of the two parts of the write.
    for heard in 0..4 {
        let emulated = switch_on()?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let mut session = radio.enter_mcp().await?;
        let held = session.read_page(page).await?;
        let starts = emulated.starts()?;
        emulated.add_fault(Fault::lost(ToComputer).after(heard))?;
        for _ in 1..ANSWERS {
            emulated.add_fault(Fault::lost(ToComputer))?;
        }
        let change = PageReplacement::new(page, &held, &pattern(0))?;
        let result = write(&mut session, &[change]).await;
        let Err(Error::Mcp(McpError::Interrupted { source, .. })) = result else {
            return Err(format!("{heard} answers: {result:?}").into());
        };
        assert!(matches!(*source, Error::Timeout { .. }), "{source:?}");
        assert!(!session.is_ready(), "{heard} answers");
        assert!(emulated.waiting_faults()? > 0, "every answer was lost");
        drop(radio);
        sleep(PORTS_VANISH).await;
        assert_eq!(emulated.starts()?, starts + 1, "{heard} answers");
    }
    Ok(())
}

/// A change of three pages that was cut off at any of its six requests is
/// finished by the same pages, and taken back by the reversed ones.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn an_interrupted_change_is_finished_or_taken_back() -> TestResult {
    let mut emulated = switch_on()?;
    let mut changes = Vec::new();
    {
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let mut session = radio.enter_mcp().await?;
        for (address, number) in [(0x1_2000, 0), (0x1_2100, 1), (0x1_2200, 2)] {
            let page = page_at(address)?;
            let held = session.read_page(page).await?;
            changes.push(PageReplacement::new(page, &held, &pattern(number))?);
        }
        session.exit().await?;
    }
    sleep(PORTS_VANISH).await;
    let pages: Vec<Page> = changes.iter().map(PageReplacement::page).collect();
    let back: Vec<_> = changes
        .iter()
        .rev()
        .map(PageReplacement::reversed)
        .collect();

    let fault = Fault::lost(ToRadio).starting_with(&[WRITE]);
    for lost in 0..6 {
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let mut session = radio.enter_mcp().await?;
        let done = lost / 2;

        lose_twice(&emulated, &fault, lost)?;
        let error = cause(write(&mut session, &changes).await);
        assert!(
            matches!(error, Some(McpError::WriteNotTaken { .. })),
            "{error:?}"
        );
        let report = write(&mut session, &back).await?;
        // The pages that had not been written yet.
        assert_eq!(
            report.already_written_pages.len(),
            2 - done + usize::from(lost % 2 == 0)
        );
        for change in &changes {
            assert_eq!(session.read_page(change.page()).await?, change.expected());
        }

        lose_twice(&emulated, &fault, lost)?;
        let error = cause(write(&mut session, &changes).await);
        assert!(
            matches!(error, Some(McpError::WriteNotTaken { .. })),
            "{error:?}"
        );
        session.exit().await?;
        drop(radio);
        sleep(PORTS_VANISH).await;

        // The rest follows after the radio was switched off.
        emulated = switch_off_and_on(emulated)?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let mut session = radio.enter_mcp().await?;
        let report = write(&mut session, &changes).await?;
        assert_eq!(
            report.already_written_pages,
            pages.iter().copied().take(done).collect::<Vec<_>>()
        );
        let _report = write(&mut session, &back).await?;
        session.exit().await?;
        drop(radio);
        sleep(PORTS_VANISH).await;
    }
    Ok(())
}

/// Whichever request is lost, the radio has the whole channel or none.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn an_interrupted_change_leaves_no_broken_channel() -> TestResult {
    let address = MemoryChannelAddress::regular(5)?;
    let record = CatMemoryChannelRecord::from(plain(146_940_000)?);
    let emulated = switch_on()?;
    let empty = read_memory(&emulated).await?;
    let mut stored = empty.clone();
    let mut channels = Channels::read(&stored)?;
    channels.set(address, record.clone())?;
    channels.set_name(address, ChannelName::new("Club")?);
    channels.store(&mut stored)?;
    let store = empty.replacements(&stored)?;
    let clear = stored.replacements(&empty)?;

    let mut findings = Findings::default();
    for (what, changes, back) in [("stored", &store, &clear), ("cleared", &clear, &store)] {
        if what == "cleared" {
            let _stored = write_memory(&emulated, &store).await?;
        }
        let requests: Vec<_> = changes.iter().flat_map(PageReplacement::requests).collect();
        findings.holds(requests.len() == 3, "the data, the name and the mark");
        for (number, request) in requests.iter().enumerate() {
            let mut radio = connect(&emulated, Port::PanelUsb).await?;
            let mut session = radio.enter_mcp().await?;
            lose_twice(&emulated, &Fault::lost(ToRadio).starting_with(request), 0)?;
            let error = cause(write(&mut session, changes).await);
            let is_told = matches!(error, Some(McpError::WriteNotTaken { .. }));
            findings.holds(is_told, format!("{what}, request {number}: {error:?}"));
            session.exit().await?;
            drop(radio);
            sleep(PORTS_VANISH).await;

            let mut radio = connect(&emulated, Port::PanelUsb).await?;
            let found = radio.get_memory_channel(address).await;
            let is_whole = match &found {
                Ok(None) => true,
                Ok(Some(found)) => *found == record,
                Err(_) => false,
            };
            findings.holds(is_whole, format!("{what}, request {number}: {found:?}"));
            let mut session = radio.enter_mcp().await?;
            let _report = write(&mut session, back).await?;
            session.exit().await?;
            drop(radio);
            sleep(PORTS_VANISH).await;
        }
    }
    findings.conclude()
}

/// A connected radio has to pass this check, too. It takes longer to enter
/// programming mode than the emulated one, so the entry is late here.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_survives_losses() -> TestResult {
    let emulated = switch_on()?;
    let endpoint = find_radio(&emulated).await?.endpoint().clone();
    let before = read_memory(&emulated).await?;
    let entry = Fault::late(ToRadio, Duration::from_millis(600)).starting_with(ENTER);
    emulated.add_fault(entry.clone())?;
    emulated.add_fault(entry)?;

    let mut findings = Findings::default();
    checks::losses::a_session_survives_losses(&mut emulated.host(), &endpoint, &mut findings)
        .await?;
    findings.equal("the late entries", emulated.waiting_faults(), &0);
    findings.holds(read_memory(&emulated).await? == before, "another page");
    findings.conclude()
}

/// A connected radio has to pass this check, too. Here the connection breaks at
/// each of the two ports, and the session ends at the other one.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_break_costs_one_call() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let main_unit = BothPorts::main_unit_of(&emulated).await?;
    let panel = find_radio(&emulated).await?;
    let mut findings = Findings::default();
    for (name, endpoint) in [
        ("main unit", main_unit.endpoint()),
        ("panel", panel.endpoint()),
    ] {
        let folder = files.path().join(name);
        std::fs::create_dir(&folder)?;
        let (host, endpoint) = (main_unit.host().clone(), endpoint.clone());
        checks::losses::a_break_costs_one_call(host, endpoint, &folder, &mut findings).await?;
    }
    findings.conclude()
}

/// The main unit writes every change to a new place of its flash memory. When a
/// block is full, it answers a write only after it has erased another block.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_write_may_take_seconds() -> TestResult {
    const WRITES_IN_A_BLOCK: usize = 400;

    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = page_at(0x5_0500)?;
    let mut held = session.read_page(page).await?;
    for milliseconds in [900, 1_400, 5_000] {
        let time = Duration::from_millis(milliseconds);
        emulated.set_erase_time(time)?;
        let blocks = emulated.erased_blocks()?;
        let mut longest = Duration::ZERO;
        for _ in 0..WRITES_IN_A_BLOCK {
            let mut new = held.clone();
            let byte = new.get_mut(HALF - 1).ok_or("a short page")?;
            *byte ^= 1;
            let change = PageReplacement::new(page, &held, &new)?;
            let begin = Instant::now();
            let _report = write(&mut session, &[change]).await?;
            longest = longest.max(begin.elapsed());
            held = new;
            if emulated.erased_blocks()? > blocks {
                break;
            }
        }
        assert_eq!(emulated.erased_blocks()?, blocks + 1, "a block was erased");
        assert!(longest >= time, "{longest:?} in place of {time:?}");
    }
    session.exit().await?;
    Ok(())
}

/// What a program does before and after a write may take longer than the radio
/// waits for a request.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn saving_and_showing_may_take_seconds() -> TestResult {
    const PAUSE: Duration = Duration::from_secs(4);

    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = page_at(0x1_2000)?;
    let held = session.read_page(page).await?;
    let change = PageReplacement::new(page, &held, &pattern(0))?;
    let save = |_page: &PageReplacement| async {
        sleep(PAUSE).await;
        Ok(())
    };
    let report = session
        .compare_exchange_pages(&[change], save, |_progress| sleep(PAUSE))
        .await?;
    assert_eq!(report.verified_pages, [page], "written");
    let _memory = session
        .read_regions(&[page.region()], |_progress| sleep(PAUSE))
        .await?;
    session.exit().await?;
    Ok(())
}

/// The radio starts again once, whatever happens to the request for it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_ends_whatever_happens_to_a_message() -> TestResult {
    let delays = [90, 190, 210, 390, 410, 610];
    let mut requests = late(delays, ToRadio);
    // From the fourth byte to the fourteenth the radio takes what follows for a
    // part of the damaged message.
    requests.extend([0, 3, 4, 9, 14, 15, 24].map(Fault::line_byte_lost));
    requests.push(Fault::lost(ToRadio));
    requests.push(Fault::byte_changed(ToRadio, 0, OTHER));
    let mut answers = late(delays, ToComputer);
    answers.push(Fault::lost(ToComputer));
    answers.push(Fault::byte_changed(ToComputer, 0, OTHER));
    let faults = [(requests, EXIT), (answers, ACK)]
        .into_iter()
        .flat_map(|(faults, start)| {
            let faults = faults.into_iter();
            faults.map(move |fault| fault.starting_with(&[start]))
        });

    let emulated = switch_on()?;
    let mut findings = Findings::default();
    for fault in faults {
        let what = format!("{fault:?}");
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let session = radio.enter_mcp().await?;
        let starts = emulated.starts()?;
        emulated.add_fault(fault)?;
        let _ended = findings.value(&what, session.exit().await);
        drop(radio);
        sleep(PORTS_VANISH).await;
        findings.equal(&what, emulated.starts(), &(starts + 1));
        findings.equal(&what, emulated.waiting_faults(), &0);
    }
    let _radio = connect(&emulated, Port::PanelUsb).await?;
    findings.conclude()
}

/// The entry is late too, because a real radio takes longer for it than the
/// emulated one.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_begins_although_the_reply_is_lost_or_late() -> TestResult {
    let reply = |fault: Fault| fault.starting_with(b"0M");
    let emulated = switch_on()?;
    for fault in [
        Fault::lost(ToComputer),
        Fault::late(ToComputer, Duration::from_millis(500)),
        Fault::late(ToComputer, Duration::from_millis(800)),
    ] {
        let what = format!("{fault:?}");
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        emulated
            .add_fault(Fault::late(ToRadio, Duration::from_millis(600)).starting_with(ENTER))?;
        emulated.add_fault(reply(fault))?;
        let mut session = radio
            .enter_mcp()
            .await
            .map_err(|error| format!("{what}: {error}"))?;
        let _page = session.read_page(page_at(0x1_2000)?).await?;
        session.exit().await?;
        assert_eq!(emulated.waiting_faults()?, 0, "{what}");
        drop(radio);
        sleep(PORTS_VANISH).await;
    }
    Ok(())
}

/// A radio that starts as a cross-band repeater or for remote control answers
/// commands, but does not enter programming mode. One byte of its memory says
/// so.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_radio_that_does_not_enter_programming_mode_is_told() -> TestResult {
    const START: u32 = 0x4_F002;

    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    emulated.add_fault(Fault::lost(ToRadio).starting_with(ENTER))?;
    let lost = radio.enter_mcp().await.map(drop);
    assert!(
        matches!(cause(lost), Some(McpError::EntryIgnored)),
        "a lost request"
    );
    let session = radio.enter_mcp().await?;
    session.exit().await?;
    drop(radio);
    sleep(PORTS_VANISH).await;

    // `Configuration::replacements` refuses this byte.
    let page = page_at(START)?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let held = session.read_page(page).await?;
    let mut special = held.clone();
    let place = Address::new(START)?.as_usize() - page.address().as_usize();
    *special.get_mut(place).ok_or("outside the page")? = 1;
    let change = PageReplacement::new(page, &held, &special)?;
    let _report = write(&mut session, &[change]).await?;
    session.exit().await?;
    drop(radio);
    sleep(PORTS_VANISH).await;

    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let entry = radio.enter_mcp().await.map(drop);
    assert!(
        matches!(cause(entry), Some(McpError::EntryIgnored)),
        "not entered"
    );
    let _status = radio.read_status().await?;
    Ok(())
}

/// Everything that a backup reads comes right, although something happens to
/// every fifth page.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_whole_read_survives_many_losses() -> TestResult {
    let emulated = switch_on()?;
    let undisturbed = read_memory(&emulated).await?;
    let mut faults = reading_faults(page_at(0x1_2000)?).into_iter().step_by(3);
    let mut happened = 0;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let disturbed = session
        .read_regions(&stored_regions(), |progress| {
            if progress.done % 5 == 0
                && progress.done < progress.total
                && let Some(fault) = faults.next()
                && emulated.add_fault(fault).is_ok()
            {
                happened += 1;
            }
            ready(())
        })
        .await?;
    session.exit().await?;
    assert_eq!(emulated.waiting_faults()?, 0, "all of them happened");
    assert!(happened > 100, "{happened} pages were disturbed");
    assert!(disturbed == undisturbed, "every byte is right");
    Ok(())
}
