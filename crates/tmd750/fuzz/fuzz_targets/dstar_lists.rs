#![no_main]
//! Reads the D-STAR lists from any bytes: storing an unchanged list alters no
//! byte, a changed one is read back as it was stored, and a list goes through
//! its file.

use kenwood_tmd750::memory::callsign_list::CallsignList;
use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind, RepeaterNames};
use kenwood_tmd750::memory::rx_history::RxHistory;
use kenwood_tmd750::memory::tx_history::{LinkHistory, TxHistory};
use kenwood_tmd750::memory::{Configuration, MyCallsignList};
use kenwood_tmd750::radio::Identity;
use kenwood_tmd750::types::{FirmwareIdentity, Profile, RadioModel, RadioType, Region};
use libfuzzer_sys::fuzz_target;

type Checked<T> = Result<T, Box<dyn std::error::Error>>;

fuzz_target!(|data: &[u8]| {
    if !data.is_empty() {
        let checked = check(data);
        assert!(checked.is_ok(), "{checked:?}");
    }
});

/// The memory of `regions`, with `data` in it over and over.
fn memory(regions: &[Region], data: &[u8]) -> Checked<Configuration> {
    let identity = Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.03")?,
        radio_type: RadioType::new("K,2,1")?,
    };
    let mut bytes = data.iter().copied().cycle();
    let pages = regions.iter().flat_map(|region| region.pages());
    let pages = pages.map(|page| (page, bytes.by_ref().take(page.len()).collect()));
    Ok(Configuration::from_pages(identity, pages)?)
}

fn check(data: &[u8]) -> Checked<()> {
    check_hotspots(data)?;
    check_callsigns(data)?;
    check_histories(data)?;

    let mut stored = memory(&RepeaterNames::regions(), data)?;
    let before = stored.clone();
    RepeaterNames::read(&stored)?.store(&mut stored)?;
    assert_eq!(stored, before, "the names were not changed");

    let own = memory(&MyCallsignList::regions(Profile::PmOff), data)?;
    let own = MyCallsignList::read(&own, Profile::PmOff)?;
    let (read, unreadable) = (own.iter().count(), own.unreadable().count());
    assert!((6..=7).contains(&(read + unreadable)), "each entry is one");
    Ok(())
}

fn check_hotspots(data: &[u8]) -> Checked<()> {
    let kind = RepeaterListKind::Hotspot;
    let mut stored = memory(&RepeaterList::regions(kind), data)?;
    let before = stored.clone();
    let mut list = RepeaterList::read(&stored, kind)?;
    list.store(&mut stored)?;
    assert_eq!(stored, before, "the hotspots were not changed");
    list.mend_order();
    list.store(&mut stored)?;
    assert_eq!(RepeaterList::read(&stored, kind)?, list, "read back");

    let Ok(file) = list.to_hotspot_list() else {
        return Ok(());
    };
    let import = stored.import_hotspots(&file)?;
    let rows = (import.stored, import.skipped.len());
    assert_eq!(
        rows,
        (list.len(), 0),
        "every hotspot is taken from the file"
    );
    let imported = stored.clone();
    let file = RepeaterList::read(&stored, kind)?.to_hotspot_list()?;
    let _same = stored.import_hotspots(&file)?;
    assert_eq!(stored, imported, "a second file holds the same");
    Ok(())
}

fn check_callsigns(data: &[u8]) -> Checked<()> {
    let mut stored = memory(&CallsignList::regions(), data)?;
    let before = stored.clone();
    let mut list = CallsignList::read(&stored)?;
    list.store(&mut stored)?;
    assert_eq!(stored, before, "the callsigns were not changed");
    list.mend_order();
    list.store(&mut stored)?;
    assert_eq!(CallsignList::read(&stored)?, list, "read back");

    let Ok(file) = list.to_card() else {
        return Ok(());
    };
    let import = stored.import_callsigns(&file)?;
    let rows = (import.stored, import.skipped.len());
    assert_eq!(
        rows,
        (list.len(), 0),
        "every callsign is taken from the file"
    );
    let imported = stored.clone();
    let file = CallsignList::read(&stored)?.to_card()?;
    let _same = stored.import_callsigns(&file)?;
    assert_eq!(stored, imported, "a second file holds the same");
    Ok(())
}

fn check_histories(data: &[u8]) -> Checked<()> {
    let mut stored = memory(&RxHistory::regions(), data)?;
    let before = stored.clone();
    let mut received = RxHistory::read(&stored)?;
    received.store(&mut stored)?;
    assert_eq!(stored, before, "the received calls were not changed");
    for call in received.iter() {
        let position = call.position();
        let latitude = position.map(|position| position.latitude.degrees().abs());
        assert!(latitude.is_none_or(|degrees| degrees <= 90.0), "a latitude");
        let _texts = (call.message(), call.comment(), call.my_suffix());
        let _values = (call.received(), call.frequency());
    }
    let _oldest = received.remove(received.len().saturating_sub(1));
    received.store(&mut stored)?;
    let read = RxHistory::read(&stored)?;
    assert!(read.iter().eq(received.iter()), "the calls that are left");

    let mut stored = memory(&TxHistory::regions(), data)?;
    let before = stored.clone();
    let mut sent = TxHistory::read(&stored)?;
    sent.store(&mut stored)?;
    assert_eq!(stored, before, "the sent calls were not changed");
    let _newest = sent.remove(0);
    sent.store(&mut stored)?;
    let read = TxHistory::read(&stored)?;
    assert!(read.iter().eq(sent.iter()), "the calls that are left");

    let mut stored = memory(&LinkHistory::regions(), data)?;
    let before = stored.clone();
    LinkHistory::read(&stored)?.store(&mut stored)?;
    assert_eq!(stored, before, "the reflectors were not changed");
    Ok(())
}
