//! A session goes on when a message between the computer and the main unit is
//! lost, damaged or late, and when the radio takes its time.
//!
//! The main unit drops a message of which a byte is missing on the line inside
//! the radio, and says nothing. These tests also change and remove single bytes
//! where the firmware does not notice it.

use std::future::ready;
use std::slice::from_ref;
use std::time::Duration;

use kenwood_tmd750::protocol::mcp::{ACK, ENTER, EXIT, FILL, HEADER_LEN, Header, NAK, READ, WRITE};
use kenwood_tmd750::types::{
    Address, CatMemoryChannelRecord, ChannelName, MemoryChannelAddress, Page, Region,
};
use kenwood_tmd750::{Channels, Error, McpError, PageReplacement, regions};
use tmd750_emu::radio::Direction::{self, ToComputer, ToRadio};
use tmd750_emu::radio::{Fault, Port};
use tokio::time::{Instant, sleep};

use crate::checks::records::plain;
use crate::support::{
    Failure, Findings, PORTS_VANISH, TestResult, connect, read_memory, stored_regions,
    switch_off_and_on, switch_on, write, write_memory,
};

/// The bytes of a page that one request writes.
const HALF: usize = 128;

/// The bytes of a message on the line inside the radio beside those of the
/// computer.
const LINE_BYTES: usize = 24;

/// A value that [`pattern`] never has.
const OTHER: u8 = 0x2A;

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

/// What can happen while a page is read. Only a byte of the page itself does
/// not change here, because nobody would notice that.
fn reading_faults(page: Page) -> Vec<Fault> {
    let short = [90, 250, 390, 410, 590, 610, 750];
    let long = [850, 950];
    // This one asks the radio to fill the page.
    let fill = Fault::byte_changed(ToRadio, 0, FILL);

    let mut requests = vec![Fault::lost(ToRadio)];
    requests.extend((0..HEADER_LEN).map(|at| Fault::byte_lost(ToRadio, at)));
    requests.extend((0..HEADER_LEN + LINE_BYTES).map(Fault::line_byte_lost));
    requests.extend(late(short.into_iter().chain(long), ToRadio));
    requests.extend(changed_bits(ToRadio, Header::read_request(page)));
    requests.retain(|fault| *fault != fill);

    let mut answers = vec![Fault::lost(ToComputer)];
    answers.extend((0..HEADER_LEN + page.len()).map(|at| Fault::byte_lost(ToComputer, at)));
    answers.extend(late(short.into_iter().chain(long), ToComputer));
    answers.extend(changed_bits(ToComputer, Header::write_request(page)));

    let mut confirmations = vec![Fault::lost(ToRadio), Fault::lost(ToComputer)];
    confirmations.extend((0..=LINE_BYTES).map(Fault::line_byte_lost));
    confirmations.extend(late(short, ToRadio));
    confirmations.extend(late(short, ToComputer));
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

/// The radio does not tell that it has missed a request. The session finds it
/// out, and the same change goes through when it is made again.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_write_that_does_not_arrive_is_told() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let page = page_at(0x1_2000)?;
    let mut held = session.read_page(page).await?;

    let mut faults = vec![Fault::lost(ToRadio)];
    faults.extend((0..HEADER_LEN + HALF + LINE_BYTES).map(Fault::line_byte_lost));
    faults.extend((0..8).map(|bit| Fault::byte_changed(ToRadio, 0, WRITE ^ (1 << bit))));
    let mut findings = Findings::default();
    let mut numbers = (0..=u8::MAX).cycle();
    for fault in faults {
        for (part, place) in [(0, 0), (1, 0x80)] {
            let fault = fault.clone().starting_with(&[WRITE]).after(part);
            let what = format!("{fault:?}");
            let new = pattern(numbers.next().ok_or("no number")?);
            let change = PageReplacement::new(page, &held, &new)?;
            emulated.add_fault(fault)?;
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
    let mut requests = late(delays, ToRadio);
    requests.push(Fault::byte_changed(ToRadio, 4, 0x7F));
    for at in HEADER_LEN..HEADER_LEN + HALF {
        requests.push(Fault::byte_lost(ToRadio, at));
        requests.push(Fault::byte_changed(ToRadio, at, OTHER));
    }
    let mut answers = late(delays, ToComputer);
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
    emulated.add_fault(refused(WRITE).after(1))?;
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
    assert_eq!(report.verified_pages, [page], "taken the second time");
    session.exit().await?;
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

    for lost in 0..6 {
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let mut session = radio.enter_mcp().await?;
        let done = lost / 2;

        emulated.add_fault(Fault::lost(ToRadio).starting_with(&[WRITE]).after(lost))?;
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

        emulated.add_fault(Fault::lost(ToRadio).starting_with(&[WRITE]).after(lost))?;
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
    let record = CatMemoryChannelRecord::from_channel(plain(146_940_000)?, false);
    let emulated = switch_on()?;
    let empty = read_memory(&emulated).await?;
    let mut stored = empty.clone();
    let mut channels = Channels::read(&stored)?;
    channels.set(address, &record)?;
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
            emulated.add_fault(Fault::lost(ToRadio).starting_with(request))?;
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
    const START: Region = Region::const_new(0x4_F002, 0x4_F003);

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

    let memory = read_memory(&emulated).await?;
    let mut special = memory.clone();
    special.bytes_mut(START)?.copy_from_slice(&[1]);
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let _report = write(&mut session, &memory.replacements(&special)?).await?;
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
