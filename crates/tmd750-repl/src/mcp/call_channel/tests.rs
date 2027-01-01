//! CALL channel edits planned from backup reports: the record and page they
//! change, the band check, the journal description and the endpoint gate.

use clap::ValueEnum;
use kenwood_tmd750::types::{ChannelTransmit, OffsetFrequency};

use super::*;
use crate::mcp::channels::tests::{TestError, stored_backup};

type TestResult = Result<(), TestError>;

fn edit(backup: PathBuf, channel: Channel, frequency: &str) -> EditRequest {
    EditRequest {
        backup,
        channel,
        frequency: frequency.to_owned(),
    }
}

#[test]
fn an_edit_replaces_only_the_receive_frequency() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = stored_backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(report, Channel::UhfFm, "446.100").prepare(&snapshot)?;
    assert_eq!(prepared.before.receive_frequency.as_hz(), 446_000_000);
    let mut expected = prepared.before.clone();
    expected.receive_frequency = Frequency::new(446_100_000)?;
    assert_eq!(prepared.after, expected);
    let replacement = prepared.replacement.as_ref().ok_or("one changed page")?;
    assert_eq!(replacement.page().address().as_u32(), 0xFD00);
    assert_eq!(
        description(&prepared).get("call_channel"),
        Some(&json!({
            "channel": "uhf-fm",
            "before_hz": 446_000_000,
            "after_hz": 446_100_000,
        }))
    );
    Ok(())
}

/// A change of the receive frequency moves the transmit frequency, unless the
/// channel has one of its own.
#[test]
fn the_text_says_where_the_channel_transmits() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = stored_backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    let prepared = edit(report, Channel::UhfFm, "446.100").prepare(&snapshot)?;
    let record = prepared.after;
    let with = |transmit| {
        let mut record = record.clone();
        record.set_transmit(transmit);
        record
    };
    let offset = OffsetFrequency::new(5_000_000)?;
    let mut in_reverse = with(ChannelTransmit::Plus(offset));
    in_reverse.set_reverse(true)?;
    // No command could send such a URCALL.
    let mut with_a_strange_call = with(ChannelTransmit::Minus(offset));
    with_a_strange_call.ur_call = StoredCallsign::from_bytes([0xFF; 8]);
    let split = ChannelTransmit::Split(Frequency::new(447_000_000)?);
    for (record, expected) in [
        (
            with(ChannelTransmit::Simplex),
            "446.100000 MHz FM, simplex, step 25 kHz",
        ),
        (
            in_reverse,
            "451.100000 MHz FM, offset +5.000000 MHz, step 25 kHz, reverse, \
             transmits on 446.100000 MHz",
        ),
        (
            with_a_strange_call,
            "446.100000 MHz FM, offset -5.000000 MHz, step 25 kHz",
        ),
        (
            with(split),
            "446.100000 MHz FM, split, transmits on 447.000000 MHz, step 25 kHz",
        ),
    ] {
        assert_eq!(text(&record), expected);
    }
    Ok(())
}

#[test]
fn an_edit_stays_inside_the_channel_band() -> TestResult {
    let directory = tempfile::tempdir()?;
    let report = stored_backup(directory.path())?;
    let snapshot = Snapshot::load(&report)?;
    for (channel, frequency, expected) in [
        (Channel::VhfFm, "223.500", "outside 136000000..174000000 Hz"),
        (
            Channel::Band220Dv,
            "174.000",
            "outside 216000000..260000000 Hz",
        ),
        (Channel::UhfDv, "four", "\"four\""),
    ] {
        let result = edit(report.clone(), channel, frequency).prepare(&snapshot);
        assert!(
            matches!(&result, Err(error) if error.to_string().contains(expected)),
            "{frequency}: {:?}",
            result.err().map(|error| error.to_string())
        );
    }
    let unchanged = edit(report, Channel::Band220Dv, "223.000").prepare(&snapshot)?;
    assert!(unchanged.replacement.is_none());
    Ok(())
}

#[test]
fn every_channel_name_maps_to_its_call_channel_and_journal_label() {
    for value in Channel::value_variants() {
        let name = value
            .to_possible_value()
            .map(|possible| possible.get_name().to_owned());
        assert_eq!(name.as_deref(), Some(label(value.call_channel())));
    }
    let channels: Vec<CallChannel> = Channel::value_variants()
        .iter()
        .map(|value| value.call_channel())
        .collect();
    assert_eq!(channels, CallChannel::ALL);
}

#[test]
fn set_requires_apply_and_an_explicit_port() -> TestResult {
    let arguments = |extra: &[&str]| {
        [
            "mcp",
            "call-channel",
            "set",
            "--backup",
            "report.json",
            "--channel",
            "uhf-fm",
            "--frequency",
            "446.1",
        ]
        .iter()
        .chain(extra)
        .map(|word| (*word).to_owned())
        .collect::<Vec<_>>()
    };
    assert!(
        crate::mcp::parse(&arguments(&[])).is_err(),
        "--apply is required"
    );
    let request = crate::mcp::parse(&arguments(&["--apply"]))?;
    let refused = request.validate_endpoint_selection(false);
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains("--port")),
        "{refused:?}"
    );
    request.validate_endpoint_selection(true)?;
    Ok(())
}
