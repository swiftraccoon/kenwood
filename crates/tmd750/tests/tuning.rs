//! Tuning, steps and channels over a scripted connection.

use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use dstar_station as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use std::time::Duration;

use kenwood_tmd750::error::{CommandName, ProtocolError, ValidationError};
use kenwood_tmd750::protocol::cat::Response;
use kenwood_tmd750::protocol::line::CatLine;
use kenwood_tmd750::types::{
    CatChannelRecord, CatMemoryChannelRecord, ChannelSelector, ChannelTone, ChannelTransmit,
    CurrentMemorySelector, Frequency, MemoryChannelAddress, OffsetFrequency, SelectableMode,
    StepCount, StepDirection, StepSize, Stepped, ToneCode, Tuning, TuningMode, UrCallsign,
    WeatherChannel,
};
use kenwood_tmd750::{Band, Error, Radio};
use kenwood_transport::MockTransport;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What band A is tuned to on 2 m.
const TWO_METERS: &str = "0145190000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00";

/// What is asked after an answer that does not confirm a command.
const ID: (&str, &str) = ("ID", "ID TM-D750");

/// Band A is in VFO mode.
const IN_VFO_MODE: (&str, &str) = ("VM 0", "VM 0,0");

/// No band is on a memory channel.
const ON_NO_CHANNEL: [(&str, &str); 2] = [IN_VFO_MODE, ("VM 1", "VM 1,0")];

/// A radio that is identified and then answers like this. It is asked for its
/// `ID` after each `N`, which the script leaves out.
async fn radio(script: &[(&str, &str)]) -> Result<Radio<MockTransport>, Error> {
    let mut mock = MockTransport::new();
    for (command, reply) in [ID, ("FV", "FV 1.03"), ("TY", "TY K,2,1")]
        .iter()
        .chain(script)
    {
        mock.expect(
            format!("{command}\r").into_bytes(),
            format!("{reply}\r").into_bytes(),
        );
        if *reply == "N" {
            mock.expect(b"ID\r", b"ID TM-D750\r");
        }
    }
    let mut radio = Radio::new(mock);
    let _identity = radio.identify().await?;
    Ok(radio)
}

/// The record with these 18 fields.
async fn record(fields: &str) -> Result<CatChannelRecord, Error> {
    let reply = format!("FO 0,{fields}");
    radio(&[("FO 0", &reply)])
        .await?
        .get_channel_record(Band::A)
        .await
}

fn mhz(text: &str) -> Result<Frequency, Box<dyn std::error::Error>> {
    Ok(Frequency::from_mhz_str(text)?)
}

#[tokio::test]
async fn tuning_sets_the_whole_band_and_keeps_its_step() -> TestResult {
    let before = "FO 0,0146940000,0000600000,5,5,1,0,1,0,0,1,1,08,20,050,2,W1AW,1,42";
    let after = "FO 0,0146940000,0000600000,5,5,0,1,0,0,0,0,2,12,20,050,2,CQCQCQ,0,42";
    let mut radio = radio(&[
        ("VM 0", "VM 0,0"),
        ("FQ 0,0146940000", "FQ 0,0146940000"),
        ("FO 0", before),
        (after, after),
        ("FO 0", after),
    ])
    .await?;
    let repeater = Tuning::new(mhz("146.94")?, SelectableMode::Fm)
        .transmit(ChannelTransmit::Minus(OffsetFrequency::from_mhz_str(
            "0.6",
        )?))
        .tone(ChannelTone::Tone(ToneCode::from_hz_str("100.0")?));
    let tuned = radio.tune(Band::A, &repeater).await?;
    assert_eq!(
        tuned.to_string(),
        "146.940000 MHz FM, offset -0.600000 MHz, step 10 kHz, tone 100.0 Hz"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn tuning_replaces_a_record_that_cannot_be_read() -> TestResult {
    let two_tones = "FO 0,0146940000,0000600000,5,5,0,1,1,0,0,0,2,12,20,050,2,CQCQCQ,0,42";
    let after = "FO 0,0146940000,0000000000,2,2,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00";
    let mut radio = radio(&[
        ("FO 0", two_tones),
        ("VM 0", "VM 0,0"),
        ("FQ 0,0146940000", "FQ 0,0146940000"),
        ("FO 0", two_tones),
        (after, after),
        ("FO 0", after),
    ])
    .await?;
    let unreadable = radio.get_channel_record(Band::A).await;
    assert!(
        matches!(
            unreadable,
            Err(Error::Protocol(ProtocolError::FieldParse { .. }))
        ),
        "{unreadable:?}"
    );
    let tuning = Tuning::new(mhz("146.94")?, SelectableMode::Fm);
    let tuned = radio.tune(Band::A, &tuning).await?;
    assert_eq!(tuned, tuning.into());
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn tuning_leaves_memory_mode_and_changes_a_step_that_does_not_fit() -> TestResult {
    // The radio rounds the first command, and the record sets the frequency.
    let before = "FO 1,0446000000,0005000000,9,9,0,0,0,0,0,0,1,08,08,000,0,CQCQCQ,0,00";
    for (step, digit) in [(None, '3'), (Some(StepSize::Hz2500), '1')] {
        let hz = if step.is_none() {
            446_006_250
        } else {
            446_002_500
        };
        let frequency = format!("FQ 1,0{hz}");
        let rounded = (&*frequency, "FQ 1,0446000000");
        let after =
            format!("FO 1,0{hz},0005000000,{digit},9,3,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00");
        let mut radio = radio(&[
            ("VM 1", "VM 1,1"),
            ("VM 1,0", "VM 1,0"),
            ("VM 1", "VM 1,0"),
            rounded,
            ID,
            rounded,
            ID,
            ("FO 1", before),
            (&after, &after),
            ("FO 1", &after),
        ])
        .await?;
        let mut tuning = Tuning::new(Frequency::new(hz)?, SelectableMode::Nfm);
        tuning.step = step;
        let tuned = radio.tune(Band::B, &tuning).await?;
        assert_eq!(tuned.receive_frequency.as_hz(), hz);
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn a_step_in_the_tuning_takes_the_place_of_one_that_fits() -> TestResult {
    let after = TWO_METERS.replacen(",2,2,0,0,0,0,0,0,2,", ",5,2,0,0,0,0,0,0,0,", 1);
    let mut radio = radio(&[
        ("VM 0", "VM 0,0"),
        ("FQ 0,0145190000", "FQ 0,0145190000"),
        ("FO 0", &format!("FO 0,{TWO_METERS}")),
        (&format!("FO 0,{after}"), &format!("FO 0,{after}")),
        ("FO 0", &format!("FO 0,{after}")),
    ])
    .await?;
    let tuning = Tuning::new(mhz("145.19")?, SelectableMode::Fm).step(StepSize::Hz10000);
    let tuned = radio.tune(Band::A, &tuning).await?;
    assert_eq!(tuned.receive_step, StepSize::Hz10000);
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn what_a_band_cannot_have_is_refused_before_anything_is_sent() -> TestResult {
    let mut split = record(TWO_METERS).await?;
    split.set_transmit(ChannelTransmit::Split(mhz("146.0")?));
    let mut between = record(TWO_METERS).await?;
    between.receive_frequency = mhz("145.1925")?;
    let mut elsewhere = record(TWO_METERS).await?;
    elsewhere.receive_frequency = mhz("200")?;

    let mut radio = Radio::new(MockTransport::new());
    let fm = |text: &str| mhz(text).map(|frequency| Tuning::new(frequency, SelectableMode::Fm));
    let own = ChannelTransmit::Split(mhz("146.0")?);

    for result in [
        radio.tune(Band::A, &fm("200")?).await.map(drop),
        radio.set_frequency(Band::A, mhz("200")?).await,
        radio
            .set_channel_record(Band::A, &elsewhere)
            .await
            .map(drop),
    ] {
        assert!(
            matches!(result, Err(Error::NotReceived { band: Band::A, .. })),
            "{result:?}"
        );
    }
    for result in [
        radio
            .tune(Band::A, &fm("433.92")?.step(StepSize::Hz25000))
            .await,
        radio.set_channel_record(Band::A, &between).await,
    ] {
        assert!(
            matches!(result, Err(Error::StepDoesNotFit { .. })),
            "{result:?}"
        );
    }
    let nowhere = radio.tune(Band::A, &fm("145.0003")?).await;
    assert!(
        matches!(nowhere, Err(Error::NoStepFits { .. })),
        "{nowhere:?}"
    );
    for result in [
        radio.tune(Band::A, &fm("146.52")?.transmit(own)).await,
        radio.set_transmit(Band::A, own).await,
        radio.set_channel_record(Band::A, &split).await,
    ] {
        assert!(
            matches!(result, Err(Error::SplitNeedsChannel { band: Band::A, .. })),
            "{result:?}"
        );
    }
    assert_eq!(radio.into_transport().writes().len(), 0);
    Ok(())
}

#[tokio::test]
async fn a_record_that_lands_one_step_too_high_is_sent_again() -> TestResult {
    for (digit, high) in [('7', "0145215000"), ('A', "0145230000")] {
        let exact =
            format!("0145200000,0000600000,{digit},2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00");
        let wanted = record(&exact).await?;
        let (write, wrong) = (
            format!("FO 0,{exact}"),
            format!("FO 0,{}", exact.replacen("0145200000", high, 1)),
        );
        let script = [(&*write, &*wrong), ID, (&write, &write), ("FO 0", &write)];
        let mut radio = radio(&script).await?;
        assert_eq!(radio.set_channel_record(Band::A, &wanted).await?, wanted);
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn any_other_answer_to_a_record_is_an_error() -> TestResult {
    let fields = |hz: &str, step: char, tone: &str| {
        format!("{hz},0000600000,{step},2,0,0,0,0,0,0,2,{tone},08,000,0,CQCQCQ,0,00")
    };
    for (what, step, hz, tone) in [
        ("one step of 10 kHz", '5', "0145210000", "08"),
        ("two steps of 15 kHz", '7', "0145230000", "08"),
        ("one step of 15 kHz down", '7', "0145185000", "08"),
        ("another tone too", '7', "0145215000", "09"),
    ] {
        let (fields, wrong) = (fields("0145200000", step, "08"), fields(hz, step, tone));
        let wanted = record(&fields).await?;
        let (write, answer) = (format!("FO 0,{fields}"), format!("FO 0,{wrong}"));
        let otherwise = (&*write, &*answer);
        let mut radio = radio(&[otherwise, ID, otherwise, ID]).await?;
        let result = radio.set_channel_record(Band::A, &wanted).await;
        assert!(
            matches!(
                result,
                Err(Error::Protocol(ProtocolError::EchoMismatch {
                    command: CommandName::Fo,
                    ref requested,
                    ref echoed,
                })) if *requested == fields && *echoed == wrong
            ),
            "{what}: {result:?}"
        );
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn a_record_is_compared_with_what_the_radio_reports_afterwards() -> TestResult {
    let fields = TWO_METERS.replacen("CQCQCQ", "", 1);
    let wanted = record(&fields).await?;
    assert_eq!(wanted.ur_call, UrCallsign::new("")?);
    let kept = format!("FO 0,{TWO_METERS}");
    let write = format!("FO 0,{fields}");
    let other = kept.replacen("CQCQCQ", "N0CALL", 1);
    let filled = (&*write, &*kept);
    let mut radio = radio(&[
        filled,
        ID,
        filled,
        ID,
        ("FO 0", &kept),
        filled,
        ID,
        filled,
        ID,
        ("FO 0", &other),
    ])
    .await?;
    let stored = radio.set_channel_record(Band::A, &wanted).await?;
    assert_eq!(
        stored.ur_call.as_str(),
        "CQCQCQ",
        "the radio keeps an empty URCALL like this"
    );
    let result = radio.set_channel_record(Band::A, &wanted).await;
    assert!(
        matches!(
            result,
            Err(Error::Protocol(ProtocolError::ReadbackMismatch {
                command: CommandName::Fo,
                ref requested,
                ref observed,
            })) if requested == TWO_METERS && observed.contains("N0CALL")
        ),
        "{result:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn offset_and_tone_change_only_their_part_of_the_record() -> TestResult {
    let before = format!("FO 0,{TWO_METERS}");
    let shift = before
        .replacen("0000600000", "0001600000", 1)
        .replacen(",0,2,08", ",0,1,08", 1);
    let tone = before.replacen(",0,0,0,0,0,0,2,08,", ",0,1,0,0,0,0,2,12,", 1);
    let mut radio = radio(&[
        IN_VFO_MODE,
        ("FO 0", &before),
        (&shift, &shift),
        ("FO 0", &shift),
        IN_VFO_MODE,
        ("FO 0", &before),
        (&tone, &tone),
        ("FO 0", &tone),
    ])
    .await?;
    let plus = ChannelTransmit::Plus(OffsetFrequency::new(1_600_000)?);
    let shifted = radio.set_transmit(Band::A, plus).await?;
    assert_eq!(format!("FO 0,{}", shifted.to_wire_fields()), shift);
    let toned = radio
        .set_tone(Band::A, ChannelTone::Tone(ToneCode::new(12)?))
        .await?;
    assert_eq!(format!("FO 0,{}", toned.to_wire_fields()), tone);
    radio.into_transport().assert_complete();
    Ok(())
}

/// An `FO` line of band A with an offset of 600 kHz and a step of 5 kHz.
fn repeater(hz: u32, reverse: u8, shift: u8) -> String {
    format!("FO 0,{hz:010},0000600000,2,2,0,0,0,0,0,{reverse},{shift},08,08,000,0,CQCQCQ,0,00")
}

/// The numbers are those of the key `[REV]` with firmware 1.02 and 1.03 in the
/// emulator.
#[tokio::test]
async fn reverse_exchanges_the_two_frequencies_as_the_key_does() -> TestResult {
    for (shift, normal, reversed) in [
        (1, 145_000_000, 145_600_000),
        (2, 145_000_000, 144_400_000),
        (0, 145_000_000, 145_000_000),
    ] {
        let off = repeater(normal, 0, shift);
        let on = repeater(reversed, 1, shift);
        let mut radio = radio(&[
            IN_VFO_MODE,
            ("FO 0", &off),
            (&on, &on),
            ("FO 0", &on),
            // It is so already, and nothing is sent.
            IN_VFO_MODE,
            ("FO 0", &on),
            IN_VFO_MODE,
            ("FO 0", &on),
            (&off, &off),
            ("FO 0", &off),
        ])
        .await?;
        for (reverse, line, transmits) in [
            (true, &on, normal),
            (true, &on, normal),
            (false, &off, reversed),
        ] {
            let record = radio.set_reverse(Band::A, reverse).await?;
            assert_eq!(&format!("FO 0,{}", record.to_wire_fields()), line);
            assert_eq!(record.transmit_frequency()?.as_hz(), transmits, "{line}");
        }
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn a_new_transmit_frequency_switches_reverse_off() -> TestResult {
    let reversed = repeater(145_600_000, 1, 1);
    let minus = ChannelTransmit::Minus(OffsetFrequency::new(600_000)?);
    let shifted = repeater(145_600_000, 0, 2);
    let mut one = radio(&[
        IN_VFO_MODE,
        ("FO 0", &reversed),
        (&shifted, &shifted),
        ("FO 0", &shifted),
    ])
    .await?;
    let record = one.set_transmit(Band::A, minus).await?;
    assert_eq!(record.receive_frequency, mhz("145.6")?);
    assert_eq!(record.transmit_frequency()?, mhz("145")?);
    one.into_transport().assert_complete();

    // The radio keeps reverse with `FQ`.
    let (near, tuned) = (repeater(146_940_000, 1, 1), repeater(146_940_000, 0, 2));
    let mut other = radio(&[
        IN_VFO_MODE,
        ("FQ 0,0146940000", "FQ 0,0146940000"),
        ("FO 0", &near),
        (&tuned, &tuned),
        ("FO 0", &tuned),
    ])
    .await?;
    let repeater = Tuning::new(mhz("146.94")?, SelectableMode::Fm).transmit(minus);
    let record = other.tune(Band::A, &repeater).await?;
    assert_eq!(record.receive_frequency, mhz("146.94")?);
    assert_eq!(record.transmit_frequency()?, mhz("146.34")?);
    other.into_transport().assert_complete();
    Ok(())
}

/// The key goes to a frequency between the steps, but the radio rounds the one
/// in a record, and the band would transmit beside the one that was meant.
#[tokio::test]
async fn a_frequency_between_the_steps_is_never_sent() -> TestResult {
    let line = |hz: u32, reverse: u8| {
        format!("FO 0,{hz:010},0000605000,9,9,0,0,0,0,0,{reverse},1,08,08,000,0,CQCQCQ,0,00")
    };
    let (off, on) = (line(145_000_000, 0), line(145_605_000, 1));
    let mut radio = radio(&[
        IN_VFO_MODE,
        ("FO 0", &off),
        IN_VFO_MODE,
        ("FO 0", &on),
        IN_VFO_MODE,
        ("FO 0", &on),
        // The way back leads to a multiple of the step.
        IN_VFO_MODE,
        ("FO 0", &on),
        (&off, &off),
        ("FO 0", &off),
    ])
    .await?;
    for result in [
        radio.set_reverse(Band::A, true).await,
        radio.set_tone(Band::A, ChannelTone::Off).await,
        radio.set_transmit(Band::A, ChannelTransmit::Simplex).await,
    ] {
        assert!(
            matches!(
                result,
                Err(Error::StepDoesNotFit { frequency, step: StepSize::Hz25000 })
                    if frequency.as_hz() == 145_605_000
            ),
            "{result:?}"
        );
    }
    let record = radio.set_reverse(Band::A, false).await?;
    assert_eq!(format!("FO 0,{}", record.to_wire_fields()), off);
    radio.into_transport().assert_complete();
    Ok(())
}

/// The key `[REV]` does nothing in each of these cases, with firmware 1.02 and
/// 1.03 in the emulator.
#[tokio::test]
async fn reverse_stays_as_it_is_when_the_band_cannot_go_there() -> TestResult {
    let nowhere = repeater(108_300_000, 0, 2);
    let not_received = repeater(173_900_000, 0, 1);
    let to_the_air_band = repeater(136_300_000, 0, 2);
    let from_the_air_band = repeater(135_700_000, 1, 2);
    let mut radio = radio(&[
        IN_VFO_MODE,
        ("FO 0", &nowhere),
        IN_VFO_MODE,
        ("FO 0", &not_received),
        IN_VFO_MODE,
        ("FO 0", &to_the_air_band),
        IN_VFO_MODE,
        ("FO 0", &from_the_air_band),
    ])
    .await?;
    let result = radio.set_reverse(Band::A, true).await;
    assert!(
        matches!(
            result,
            Err(Error::Validation(ValidationError::FrequencyOutOfRange {
                hz: 107_700_000
            }))
        ),
        "{result:?}"
    );
    let result = radio.set_reverse(Band::A, true).await;
    assert!(
        matches!(
            result,
            Err(Error::NotReceived { band: Band::A, frequency }) if frequency.as_hz() == 174_500_000
        ),
        "{result:?}"
    );
    for (reverse, hz, text) in [
        (
            true,
            135_700_000,
            "band A has no reverse here, because 135.700000 MHz is in another of its ranges",
        ),
        (
            false,
            136_300_000,
            "band A has no reverse here, because 136.300000 MHz is in another of its ranges",
        ),
    ] {
        let result = radio.set_reverse(Band::A, reverse).await;
        let Err(error) = result else {
            return Err(format!("{hz}: {result:?}").into());
        };
        assert!(
            matches!(
                error,
                Error::ReverseLeavesRange { band: Band::A, frequency } if frequency.as_hz() == hz
            ),
            "{error:?}"
        );
        assert_eq!(error.to_string(), text);
    }
    radio.into_transport().assert_complete();
    Ok(())
}

/// Nothing about the record matters then, so it is not even read: a channel can
/// transmit on a frequency of its own, or be between the steps.
#[tokio::test]
async fn offset_tone_and_reverse_need_vfo_mode() -> TestResult {
    for (reply, mode, text) in [
        ("VM 0,1", TuningMode::Memory, "Memory"),
        ("VM 0,2", TuningMode::Call, "CALL"),
        ("VM 0,3", TuningMode::DStarRepeater, "DR"),
    ] {
        let mut radio = radio(&[("VM 0", reply); 3]).await?;
        for result in [
            radio.set_transmit(Band::A, ChannelTransmit::Simplex).await,
            radio.set_tone(Band::A, ChannelTone::Off).await,
            radio.set_reverse(Band::A, true).await,
        ] {
            let Err(error) = result else {
                return Err(format!("{reply}: {result:?}").into());
            };
            assert!(
                matches!(error, Error::NotInVfoMode { band: Band::A, mode: is } if is == mode),
                "{reply}: {error:?}"
            );
            assert_eq!(
                error.to_string(),
                format!("band A has to be in VFO mode for this change; it is in {text} mode")
            );
        }
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn a_frequency_that_the_radio_changes_is_an_error_that_says_why() -> TestResult {
    let by_the_step = ("FQ 0,0433920000", "FQ 0,0433900000");
    let by_the_limits = ("FQ 0,0146520000", "FQ 0,0145000000");
    let mut radio = radio(&[
        ("VM 0", "VM 0,0"),
        by_the_step,
        ID,
        by_the_step,
        ID,
        ("SF 0", "SF 0,9"),
        ("VM 0", "VM 0,0"),
        by_the_limits,
        ID,
        by_the_limits,
        ID,
        ("SF 0", "SF 0,2"),
    ])
    .await?;
    let rounded = radio.set_frequency(Band::A, mhz("433.92")?).await;
    assert!(
        matches!(
            rounded,
            Err(Error::FrequencyAdjusted {
                band: Band::A,
                step: StepSize::Hz25000,
                ..
            })
        ),
        "{rounded:?}"
    );
    let limited = radio.set_frequency(Band::A, mhz("146.52")?).await;
    let messages = [rounded, limited].map(|result| result.err().map(|error| error.to_string()));
    assert_eq!(
        messages.map(Option::unwrap_or_default),
        [
            "band A tuned 433.900000 MHz, not 433.920000 MHz, because its step is 25 kHz",
            "band A tuned 145.000000 MHz, not 146.520000 MHz, because of the limits of its VFO \
             (Menu 100)",
        ]
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// The radio also tunes a band in Memory or DR mode, which then goes on
/// reporting that mode and refuses to change its step and its mode.
#[tokio::test(start_paused = true)]
async fn a_frequency_is_set_in_vfo_mode() -> TestResult {
    let mut radio = radio(&[
        ("VM 1", "VM 1,3"),
        ("VM 1,0", "VM 1,0"),
        ("VM 1", "VM 1,0"),
        ("FQ 1,0446000000", "FQ 1,0446000000"),
        ("FQ 1", "FQ 1,0446000000"),
    ])
    .await?;
    radio.set_frequency(Band::B, mhz("446")?).await?;
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_control_band_goes_all_its_steps_with_one_command() -> TestResult {
    let mut radio = radio(&[
        ("BC", "BC 0,1"),
        ("VM 0", "VM 0,0"),
        ("FQ 0", "FQ 0,0145190000"),
        ("UP 005", "UP"),
        ("FQ 0", "FQ 0,0145215000"),
        ("BC", "BC 0,1"),
        ("VM 0", "VM 0,2"),
        ("FQ 0", "FQ 0,0146520000"),
        ("DW 001", "DW"),
        ("FQ 0", "FQ 0,0146515000"),
        ("BC", "BC 0,1"),
    ])
    .await?;
    let vfo = radio
        .step(Band::A, StepDirection::Up, StepCount::new(5)?)
        .await?;
    assert_eq!(
        vfo,
        Stepped {
            frequency: mhz("145.215")?,
            channel: None
        }
    );
    let from_call = radio
        .step(Band::A, StepDirection::Down, StepCount::ONE)
        .await?;
    assert_eq!(from_call.to_string(), "146.515000 MHz");
    let refused = radio.step(Band::B, StepDirection::Up, StepCount::ONE).await;
    assert!(
        matches!(
            refused,
            Err(Error::NotControlBand {
                band: Band::B,
                control: Band::A
            })
        ),
        "{refused:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// The radio refuses changes for up to 21 ms after one step, and for up to 72
/// ms after 100.
#[tokio::test(start_paused = true)]
async fn after_steps_the_radio_is_left_alone_until_it_takes_changes_again() -> TestResult {
    let before = [
        ("BC", "BC 0,0"),
        ("VM 0", "VM 0,0"),
        ("FQ 0", "FQ 0,0145000000"),
    ];
    let one = [("UP 001", "UP"), ("FQ 0", "FQ 0,0145005000")];
    let hundred = [
        ("SF 0", "SF 0,2"),
        ("UP 100", "UP"),
        ("FQ 0", "FQ 0,0145500000"),
    ];
    for (count, busy, steps) in [(1, 21, &one[..]), (100, 72, &hundred)] {
        let mut radio = radio(&[&before, steps].concat()).await?;
        let started = tokio::time::Instant::now();
        let _position = radio
            .step(Band::A, StepDirection::Up, StepCount::new(count)?)
            .await?;
        let waited = started.elapsed();
        assert!(
            waited > Duration::from_millis(busy),
            "{count} steps: {waited:?}"
        );
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The refused step has ended a scan, and for up to 20 ms the radio takes no
/// other change.
#[tokio::test(start_paused = true)]
async fn after_a_refused_step_the_radio_is_left_alone_as_well() -> TestResult {
    let mut radio = radio(&[
        ("BC", "BC 0,0"),
        ("VM 0", "VM 0,0"),
        ("FQ 0", "FQ 0,0145000000"),
        ("UP 001", "N"),
    ])
    .await?;
    let started = tokio::time::Instant::now();
    let refused = radio.step(Band::A, StepDirection::Up, StepCount::ONE).await;
    assert!(
        matches!(
            refused,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Up
            }))
        ),
        "{refused:?}"
    );
    let waited = started.elapsed();
    assert!(waited > Duration::from_millis(20), "{waited:?}");
    radio.into_transport().assert_complete();
    Ok(())
}

/// Channels 021 and 022 have the same frequency, as repeaters with different
/// tones have it.
#[tokio::test(start_paused = true)]
async fn in_memory_mode_each_step_is_a_command_and_goes_to_a_channel() -> TestResult {
    let mut radio = radio(&[
        ("BC", "BC 1,1"),
        ("VM 1", "VM 1,1"),
        ("MR 1", "MR 021"),
        ("FQ 1", "FQ 1,0145000000"),
        ("UP 001", "UP"),
        ("MR 1", "MR 022"),
        ("FQ 1", "FQ 1,0145000000"),
        ("UP 001", "UP"),
        ("MR 1", "MR AP "),
        ("FQ 1", "FQ 1,0144390000"),
    ])
    .await?;
    let started = tokio::time::Instant::now();
    let stepped = radio
        .step(Band::B, StepDirection::Up, StepCount::new(2)?)
        .await?;
    assert_eq!(
        stepped,
        Stepped {
            frequency: mhz("144.39")?,
            channel: Some(CurrentMemorySelector::Aprs)
        }
    );
    assert!(
        started.elapsed() >= Duration::from_millis(90),
        "50 ms between two steps and 40 ms after the last one: {:?}",
        started.elapsed()
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn in_dr_mode_the_next_repeater_may_have_the_same_frequency() -> TestResult {
    let mut radio = radio(&[
        ("BC", "BC 0,0"),
        ("VM 0", "VM 0,3"),
        ("FQ 0", "FQ 0,0145250000"),
        ("DW 002", "DW"),
        ("FQ 0", "FQ 0,0145250000"),
    ])
    .await?;
    let stepped = radio
        .step(Band::A, StepDirection::Down, StepCount::new(2)?)
        .await?;
    assert_eq!(stepped.to_string(), "145.250000 MHz");
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_step_that_leads_nowhere_is_an_error() -> TestResult {
    let nowhere = |result: Result<Stepped, Error>, text: &str| match result {
        Err(error @ Error::StepNotApplied { .. }) => assert_eq!(error.to_string(), text),
        other => assert!(other.is_err(), "{other:?}"),
    };
    let mut one = radio(&[
        ("BC", "BC 0,0"),
        ("VM 0", "VM 0,0"),
        ("FQ 0", "FQ 0,0145190000"),
        ("DW 001", "DW"),
        ("FQ 0", "FQ 0,0145190000"),
        ("DW 001", "DW"),
        ("FQ 0", "FQ 0,0145190000"),
        ("DW 001", "DW"),
        ("FQ 0", "FQ 0,0145190000"),
        ("DW 001", "DW"),
        ("FQ 0", "FQ 0,0145190000"),
    ])
    .await?;
    let started = tokio::time::Instant::now();
    nowhere(
        one.step(Band::A, StepDirection::Down, StepCount::ONE).await,
        "band A is still on 145.190000 MHz after a step down; is the key lock on?",
    );
    let took = started.elapsed();
    assert!(
        (Duration::from_millis(400)..Duration::from_millis(600)).contains(&took),
        "longer and longer pauses, but no more than half a second: {took:?}"
    );
    one.into_transport().assert_complete();

    let mut channel = radio(&[
        ("BC", "BC 0,0"),
        ("VM 0", "VM 0,1"),
        ("MR 0", "MR 021"),
        ("FQ 0", "FQ 0,0145000000"),
        ("UP 001", "UP"),
        ("MR 0", "MR 021"),
        ("FQ 0", "FQ 0,0145000000"),
        ("UP 001", "UP"),
        ("MR 0", "MR 021"),
        ("FQ 0", "FQ 0,0145000000"),
        ("UP 001", "UP"),
        ("MR 0", "MR 021"),
        ("FQ 0", "FQ 0,0145000000"),
        ("UP 001", "UP"),
        ("MR 0", "MR 021"),
        ("FQ 0", "FQ 0,0145000000"),
    ])
    .await?;
    nowhere(
        channel
            .step(Band::A, StepDirection::Up, StepCount::new(3)?)
            .await,
        "band A is still on channel 021 on 145.000000 MHz after a step up; is the key lock on?",
    );
    channel.into_transport().assert_complete();
    Ok(())
}

/// The radio acknowledges a step and stays where it is: three times in VFO
/// mode, and then once at the second of two channels.
#[tokio::test(start_paused = true)]
async fn a_lost_step_is_sent_again() -> TestResult {
    let mut vfo = radio(&[
        ("BC", "BC 0,0"),
        ("VM 0", "VM 0,0"),
        ("FQ 0", "FQ 0,0145190000"),
        ("DW 007", "DW"),
        ("FQ 0", "FQ 0,0145190000"),
        ("DW 007", "DW"),
        ("FQ 0", "FQ 0,0145190000"),
        ("DW 007", "DW"),
        ("FQ 0", "FQ 0,0145190000"),
        ("DW 007", "DW"),
        ("FQ 0", "FQ 0,0145155000"),
    ])
    .await?;
    let stepped = vfo
        .step(Band::A, StepDirection::Down, StepCount::new(7)?)
        .await?;
    assert_eq!(stepped.to_string(), "145.155000 MHz");
    vfo.into_transport().assert_complete();

    let mut channels = radio(&[
        ("BC", "BC 0,0"),
        ("VM 0", "VM 0,1"),
        ("MR 0", "MR 021"),
        ("FQ 0", "FQ 0,0145000000"),
        ("UP 001", "UP"),
        ("MR 0", "MR 022"),
        ("FQ 0", "FQ 0,0145000000"),
        ("UP 001", "UP"),
        ("MR 0", "MR 022"),
        ("FQ 0", "FQ 0,0145000000"),
        ("UP 001", "UP"),
        ("MR 0", "MR 023"),
        ("FQ 0", "FQ 0,0145000000"),
    ])
    .await?;
    let stepped = channels
        .step(Band::A, StepDirection::Up, StepCount::new(2)?)
        .await?;
    assert_eq!(stepped.to_string(), "channel 023 on 145.000000 MHz");
    channels.into_transport().assert_complete();
    Ok(())
}

/// Between the narrowest limits (Menu 100), which are 1 MHz apart, ten steps of
/// 100 kHz lead back to where they began. One command never goes that far.
#[tokio::test(start_paused = true)]
async fn one_command_does_not_go_round_the_narrowest_range() -> TestResult {
    let mut round = radio(&[
        ("BC", "BC 0,0"),
        ("VM 0", "VM 0,0"),
        ("FQ 0", "FQ 0,0144100000"),
        ("SF 0", "SF 0,C"),
        ("UP 009", "UP"),
        ("FQ 0", "FQ 0,0144000000"),
        ("UP 001", "UP"),
        ("FQ 0", "FQ 0,0144100000"),
    ])
    .await?;
    let stepped = round
        .step(Band::A, StepDirection::Up, StepCount::new(10)?)
        .await?;
    assert_eq!(stepped.to_string(), "144.100000 MHz");
    round.into_transport().assert_complete();

    let mut parts = radio(&[
        ("BC", "BC 0,0"),
        ("VM 0", "VM 0,0"),
        ("FQ 0", "FQ 0,0440000000"),
        ("SF 0", "SF 0,9"),
        ("UP 039", "UP"),
        ("FQ 0", "FQ 0,0440975000"),
        ("SF 0", "SF 0,9"),
        ("UP 039", "UP"),
        ("FQ 0", "FQ 0,0441950000"),
        ("SF 0", "SF 0,9"),
        ("UP 022", "UP"),
        ("FQ 0", "FQ 0,0442500000"),
    ])
    .await?;
    let stepped = parts
        .step(Band::A, StepDirection::Up, StepCount::new(100)?)
        .await?;
    assert_eq!(stepped.to_string(), "442.500000 MHz");
    parts.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn the_channel_is_none_outside_memory_mode() -> TestResult {
    let mut radio = radio(&[
        ("VM 0", "VM 0,2"),
        ("VM 0", "VM 0,1"),
        ("MR 0", "MR A07"),
        ("VM 0", "VM 0,1"),
        ("MR 0", "N"),
        ("VM 0", "VM 0,0"),
    ])
    .await?;
    let in_call_mode = radio.get_current_channel(Band::A).await?;
    assert_eq!(in_call_mode, None, "the radio can name an old channel");
    assert_eq!(
        radio.get_current_channel(Band::A).await?,
        Some(CurrentMemorySelector::Weather(WeatherChannel::new(7)?))
    );
    let just_left = radio.get_current_channel(Band::A).await?;
    assert_eq!(just_left, None);
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_recall_goes_to_memory_mode_by_itself() -> TestResult {
    let stored = "0145190000,0000600000,2,2,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00,0";
    let mut radio = radio(&[
        ("ME 021", &format!("ME 021,{stored}")),
        ("VM 0", "VM 0,0"),
        ("VM 0,1", "VM 0,1"),
        ("VM 0", "VM 0,1"),
        ("MR 0,021", "MR 0,021"),
        ("MR 0", "MR 021"),
        ("ME A01", &format!("ME A01,{stored}")),
        ("VM 0", "VM 0,1"),
        ("MR 0,A01", "MR 0,A01"),
        ("MR 0", "MR A01"),
        ("ME 022", &format!("ME 022,{stored}")),
        ("VM 0", "VM 0,1"),
        ("MR 0,022", "MR 0,022"),
        ("MR 0", "MR 021"),
    ])
    .await?;
    let address = MemoryChannelAddress::regular(21)?;
    radio.recall_channel(Band::A, address).await?;
    radio
        .recall_channel(Band::A, WeatherChannel::new(1)?)
        .await?;
    let elsewhere = radio
        .recall_channel(Band::A, MemoryChannelAddress::regular(22)?)
        .await;
    assert!(
        matches!(
            elsewhere,
            Err(Error::Protocol(ProtocolError::ReadbackMismatch {
                command: CommandName::Mr,
                ref requested,
                ref observed,
            })) if requested == "022" && observed == "021"
        ),
        "{elsewhere:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// With Menu 202 on Current Band, a range without a channel has no Memory mode.
#[tokio::test]
async fn a_recall_goes_to_the_range_of_the_channel_when_memory_mode_is_refused() -> TestResult {
    let stored = "ME 021,0145190000,0000600000,2,2,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00,0";
    let rounded = ("FQ 0,0145190000", "FQ 0,0145175000");
    let mut radio = radio(&[
        ("ME 021", stored),
        ("VM 0", "VM 0,0"),
        ("VM 0,1", "N"),
        ("VM 0,1", "N"),
        rounded,
        ID,
        rounded,
        ID,
        ("VM 0,1", "VM 0,1"),
        ("VM 0", "VM 0,1"),
        ("MR 0,021", "MR 0,021"),
        ("MR 0", "MR 021"),
    ])
    .await?;
    radio
        .recall_channel(Band::A, MemoryChannelAddress::regular(21)?)
        .await?;
    radio.into_transport().assert_complete();
    Ok(())
}

/// The radio answers `N` for it in every tuning mode. The band does not go to
/// Memory mode for that.
#[tokio::test]
async fn a_refused_priority_channel_leaves_the_band_in_its_tuning_mode() -> TestResult {
    let mut radio = radio(&[("MR 0,Pri", "N"), ("MR 0,Pri", "N")]).await?;
    let refused = radio
        .recall_channel(Band::A, MemoryChannelAddress::Priority)
        .await;
    assert!(
        matches!(
            refused,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Mr
            }))
        ),
        "{refused:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_channel_that_cannot_be_recalled_leaves_the_band_as_it_is() -> TestResult {
    let mut radio = radio(&[
        ("ME 021", "N"),
        ("ME A10", "N"),
        (
            "ME 022",
            "ME 022,0300000000,0001600000,2,2,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00,0",
        ),
    ])
    .await?;
    let empty = MemoryChannelAddress::regular(21)?;
    let weather = WeatherChannel::new(10)?;
    let refused = radio.recall_channel(Band::A, empty).await;
    assert!(
        matches!(refused, Err(Error::ChannelEmpty { channel }) if channel == empty.into()),
        "{refused:?}"
    );
    let refused = radio.recall_channel(Band::A, weather).await;
    assert!(
        matches!(
            refused,
            Err(Error::ChannelEmpty { channel: ChannelSelector::Weather(channel) })
                if channel == weather
        ),
        "{refused:?}"
    );
    let refused = radio
        .recall_channel(Band::A, MemoryChannelAddress::regular(22)?)
        .await;
    assert!(
        matches!(
            refused,
            Err(Error::NotReceived { band: Band::A, frequency })
                if frequency.as_hz() == 300_000_000
        ),
        "{refused:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// The radio answers `N` for a channel that is empty, and always for the
/// priority channel.
#[tokio::test]
async fn an_unreadable_channel_is_not_an_empty_one() -> TestResult {
    let mut radio = radio(&[("ME 021", "N"), ("ME Pri", "N")]).await?;
    let empty = radio
        .get_memory_channel(MemoryChannelAddress::regular(21)?)
        .await?;
    assert_eq!(empty, None, "channel 021");
    let priority = radio
        .get_memory_channel(MemoryChannelAddress::Priority)
        .await;
    assert!(
        matches!(
            priority,
            Err(Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Me
            }))
        ),
        "{priority:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_channel_is_stored_from_a_tuning_and_erased() -> TestResult {
    let stored = "ME 040,0146940000,0000600000,2,2,0,1,0,0,0,0,0,2,12,08,000,0,CQCQCQ,0,00,0";
    // Nobody tunes the control band.
    let at_rest = [("BC", "BC 1,0"), ("FQ 1", "FQ 1,0446000000")];
    let write = [&ON_NO_CHANNEL[..], &[(stored, stored), ("ME 040", stored)]].concat();
    let erase = [
        &at_rest[..],
        &ON_NO_CHANNEL,
        &at_rest,
        &[("ME 040,", "ME 040")],
    ]
    .concat();
    // The first time, it is seen twice at the same frequency.
    let first = [&at_rest[..], &erase].concat();
    let mut radio = radio(
        &[
            &write[..],
            &first,
            &[("ME 040", "N")],
            &erase,
            &[("ME 040", stored)],
        ]
        .concat(),
    )
    .await?;
    let address = MemoryChannelAddress::regular(40)?;
    let tuning = Tuning::new(mhz("146.94")?, SelectableMode::Fm)
        .transmit(ChannelTransmit::Minus(OffsetFrequency::new(600_000)?))
        .tone(ChannelTone::Tone(ToneCode::new(12)?));
    let kept = radio.write_memory_channel(address, tuning).await?;
    assert_eq!(kept, CatMemoryChannelRecord::from(tuning));
    radio.clear_memory_channel(address).await?;
    let still_there = radio.clear_memory_channel(address).await;
    assert!(
        matches!(
            still_there,
            Err(Error::Protocol(ProtocolError::ReadbackMismatch {
                command: CommandName::Me,
                ..
            }))
        ),
        "{still_there:?}"
    );
    radio.into_transport().assert_complete();
    Ok(())
}

/// The radio would take such a change and answer nothing more, so nothing is
/// sent. In CALL mode a band goes back to the channel from before.
#[tokio::test(start_paused = true)]
async fn a_channel_is_not_changed_under_a_band_that_cannot_follow() -> TestResult {
    let address = MemoryChannelAddress::regular(21)?;
    let near = Tuning::new(mhz("145.5")?, SelectableMode::Fm);
    let only_on_b = Tuning::new(mhz("300")?, SelectableMode::Fm);
    let near_line = format!(
        "ME 021,{}",
        CatMemoryChannelRecord::from(near).to_wire_fields()
    );
    let lines = [near_line.as_str(), "ME 021,", "ME 021,x"].map(CatLine::new);
    let at_rest = [("BC", "BC 1,1"), ("FQ 1", "FQ 1,0446000000")];
    for mode in ["VM 0,1", "VM 0,2"] {
        let on_it = [("VM 0", mode), ("MR 0", "MR 021")];
        let hidden = [&on_it[..], &[("DL", "DL 1"), ("BC", "BC 1,1")]].concat();
        let shown = [&on_it[..], &[("DL", "DL 0")]].concat();
        let mut radio = radio(
            &[
                &hidden[..],
                &shown,
                &at_rest,
                &at_rest,
                &hidden,
                &hidden,
                &at_rest,
                &hidden,
                &hidden,
            ]
            .concat(),
        )
        .await?;
        let mut refused = vec![
            radio.write_memory_channel(address, near).await.map(drop),
            radio
                .write_memory_channel(address, only_on_b)
                .await
                .map(drop),
            radio.clear_memory_channel(address).await,
        ];
        for line in &lines {
            let line = line.as_ref().map_err(ToString::to_string)?;
            refused.push(radio.send_cat_line(line).await.map(drop));
        }
        for refused in refused {
            assert!(
                matches!(
                    refused,
                    Err(Error::ChannelInUse { band: Band::A, channel }) if channel == address
                ),
                "{mode}: {refused:?}"
            );
        }
        radio.into_transport().assert_complete();
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_channel_is_changed_when_no_band_is_in_the_way() -> TestResult {
    let write = "ME 021,0145500000,0000600000,0,0,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0";
    let line = CatLine::new(write)?;
    let other_band = ("VM 1", "VM 1,3");
    for (what, before) in [
        (
            "both bands follow",
            &[
                ("VM 0", "VM 0,1"),
                ("MR 0", "MR 021"),
                ("DL", "DL 0"),
                ("VM 1", "VM 1,2"),
                ("MR 1", "MR 021"),
                ("DL", "DL 0"),
            ][..],
        ),
        (
            "the only band that is shown follows",
            &[
                ("VM 0", "VM 0,1"),
                ("MR 0", "MR 021"),
                ("DL", "DL 1"),
                ("BC", "BC 0,0"),
                other_band,
            ],
        ),
        (
            "on another channel",
            &[("VM 0", "VM 0,1"), ("MR 0", "MR 022"), other_band],
        ),
        (
            "on a weather channel",
            &[("VM 0", "VM 0,1"), ("MR 0", "MR A01"), other_band],
        ),
        (
            "on no channel before CALL mode",
            &[("VM 0", "VM 0,2"), ("MR 0", "N"), other_band],
        ),
    ] {
        let mut radio = radio(&[before, &[(write, write)]].concat()).await?;
        let echoed = radio
            .send_cat_line(&line)
            .await
            .map_err(|error| format!("{what}: {error}"))?;
        assert!(
            matches!(echoed, Response::MemoryChannel { .. }),
            "{echoed:?}"
        );
        radio.into_transport().assert_complete();
    }

    // Nothing is asked before a line that changes no channel.
    let mut radio = radio(&[("ME 021", write), ("MR 0", "MR 021")]).await?;
    for line in ["ME 021", "MR 0"] {
        let _reply = radio.send_cat_line(&CatLine::new(line)?).await?;
    }
    radio.into_transport().assert_complete();
    Ok(())
}

/// The first change ends a scan, which can stop on the very channel.
#[tokio::test(start_paused = true)]
async fn a_channel_is_looked_at_again_after_a_scan() -> TestResult {
    let address = MemoryChannelAddress::regular(21)?;
    let only_on_b = Tuning::new(mhz("300")?, SelectableMode::Fm);
    let fields = CatMemoryChannelRecord::from(only_on_b).to_wire_fields();
    let write = format!("ME 021,{fields}");
    for (stopped_on, is_changed) in [("MR 022", true), ("MR 021", false)] {
        let during = [
            ("VM 0", "VM 0,1"),
            ("MR 0", "MR 030"),
            ("VM 1", "VM 1,0"),
            (&write, "N"),
        ];
        let after = [("VM 0", "VM 0,1"), ("MR 0", stopped_on)];
        let then = if is_changed {
            &[("VM 1", "VM 1,0"), (&*write, &*write), ("ME 021", &write)][..]
        } else {
            &[("DL", "DL 0")]
        };
        let mut radio = radio(&[&during[..], &after, then].concat()).await?;
        let changed = radio.write_memory_channel(address, only_on_b).await;
        if is_changed {
            let _stored = changed?;
        } else {
            assert!(
                matches!(changed, Err(Error::ChannelInUse { band: Band::A, .. })),
                "{changed:?}"
            );
        }
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// The radio answers with what was sent, and keeps something else.
#[tokio::test]
async fn a_channel_is_compared_with_what_the_radio_keeps() -> TestResult {
    let own_frequency = "0145190000,0446000000,2,2,0,0,0,0,0,1,1,0,08,08,000,0,,0,00,1";
    let regular = "0145190000,0446000000,2,2,0,0,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00,1";
    let limit = "0145190000,0446000000,2,2,0,0,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00,0";
    let reversed = "0145190000,0446000000,2,2,0,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00";
    let mut channel = record(reversed).await?;
    channel.ur_call = UrCallsign::new("")?;
    let wanted = CatMemoryChannelRecord::from_channel(channel, true);
    for (address, name, kept) in [
        (MemoryChannelAddress::regular(21)?, "021", regular),
        (MemoryChannelAddress::program_scan_lower(3)?, "L03", limit),
        (MemoryChannelAddress::program_scan_upper(3)?, "U03", limit),
    ] {
        let write = format!("ME {name},{own_frequency}");
        let read = format!("ME {name}");
        let other = kept.replacen("0145190000", "0145200000", 1);
        let mut script = Vec::new();
        for kept in [kept, &other].map(|kept| format!("ME {name},{kept}")) {
            script.extend(ON_NO_CHANNEL.map(|(line, reply)| (line.into(), reply.into())));
            script.push((write.clone(), write.clone()));
            script.push((read.clone(), kept));
        }
        let script: Vec<_> = script
            .iter()
            .map(|(line, reply)| (&**line, &**reply))
            .collect();
        let mut radio = radio(&script).await?;
        let stored = radio.write_memory_channel(address, wanted.clone()).await?;
        assert_eq!(stored.to_wire_fields(), kept, "{name}");
        let differing = radio.write_memory_channel(address, wanted.clone()).await;
        assert!(
            matches!(
                differing,
                Err(Error::Protocol(ProtocolError::ReadbackMismatch {
                    command: CommandName::Me,
                    ref requested,
                    ref observed,
                })) if requested == kept && *observed == other
            ),
            "{name}: {differing:?}"
        );
        radio.into_transport().assert_complete();
    }
    Ok(())
}
