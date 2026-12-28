//! Property-based round trips for the TM-D750 value types, the CAT setter
//! echoes, the stored channel codecs and the `.d750` container.
//!
//! Every strategy generates values inside the documented domains, so a
//! failure is a codec or validator defect, not an out-of-domain input.

use ax25_codec as _;
use checked_newtype as _;
use dstar_station as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

// Dev-dependencies visible to every kenwood-tmd750 test target but unused
// here, acknowledged so `unused_crate_dependencies` stays silent.
use kenwood_transport as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use thiserror as _;
use tokio as _;
use tokio_serial as _;
use tracing as _;

use kenwood_schema::{CodecSpec, DecodedFieldValue};
use kenwood_tmd750::error::SchemaError;
use kenwood_tmd750::file::{D750File, D750Header, D750Layout};
use kenwood_tmd750::memory::repeater_list::{REPEATER_TEXT_SIZE, RepeaterListKind};
use kenwood_tmd750::memory::{
    Configuration, ConfigurationError, MCP_D750_MENU_FIELDS, MenuField, MenuWritePolicy,
    PatchPlanner, StoredText, TextSetting,
};

/// The stored text of one repeater-list name.
type RepeaterName = StoredText<REPEATER_TEXT_SIZE>;
use kenwood_tmd750::Identity;
use kenwood_tmd750::protocol::cat::{Command, Response};
use kenwood_tmd750::protocol::mcp::regions::{menu_regions, writable_page_for};
use kenwood_tmd750::protocol::mcp::{BytePatch, Header, HeaderCommand, PagePatch};
use kenwood_tmd750::radio::menu::{MenuAssignment, MenuUpdateError, MenuUpdatePlan};
use kenwood_tmd750::types::{
    Address, AmHighCut, AprsCallsign, BacklightControl, Band, BandControl, BandDisplay,
    BeaconMethod, CHANNEL_NAME_SIZE, CatChannelRecord, CatMemoryChannelRecord, ChannelModeBits,
    ChannelName, ChannelSelector, ChannelTone, ChannelTransmit, CrossToneField, DcsCode,
    DigitalCode, DigitalSquelch, DstarCallsignEntry, DstarCallsignText, DstarSlot,
    FirmwareIdentity, Frequency, GpsSettings, IMAGE_LENGTH, IMAGE_LENGTH_U32, MemoryChannelAddress,
    MyPositionSelection, NmeaSentences, OffsetFrequency, OperatingMode, PacketDataRate, Page,
    PowerLevel, Profile, RadioModel, RadioType, Region, RepeaterRoute, SelectableMode,
    ShiftDirection, SquelchLevel, StepSize, StoredCallsign, StoredChannel, StoredChannelFlag,
    StoredMode, StoredTone, ToneCode, ToneMode, TransmitSetting, Tuning, TuningMode, VoxDelay,
    VoxGain, WIRE_DIGITS, WeatherChannel,
};

/// Convert any debug-printable error into a `TestCaseError` so `?` can be used
/// inside `proptest!` blocks.
fn to_test_err<E: std::fmt::Debug>(error: E) -> TestCaseError {
    TestCaseError::fail(format!("{error:?}"))
}

/// A character with a stored repeater-text form.
fn arb_repeater_character() -> impl Strategy<Value = char> {
    prop_oneof![0x20_u32..0x7F, 0xA0_u32..=0xFF, 0x101_u32..=0x1FF]
        .prop_filter_map("a scalar value", char::from_u32)
}

/// Text whose stored form fits the sixteen bytes of a repeater-list name.
fn arb_repeater_text() -> impl Strategy<Value = String> {
    vec(arb_repeater_character(), 0..=16).prop_map(|characters| {
        let mut text = String::new();
        let mut stored = 0;
        for character in characters {
            stored += if u32::from(character) > 0xFF { 2 } else { 1 };
            if stored > REPEATER_TEXT_SIZE {
                break;
            }
            text.push(character);
        }
        text
    })
}

/// A stored text form, with one byte replaced in half of the cases.
fn arb_stored_repeater_text() -> impl Strategy<Value = [u8; REPEATER_TEXT_SIZE]> {
    (
        arb_repeater_text(),
        0..REPEATER_TEXT_SIZE,
        any::<u8>(),
        any::<bool>(),
    )
        .prop_filter_map("a storable text", |(text, offset, byte, replace)| {
            let mut stored = *RepeaterName::new(&text).ok()?.as_bytes();
            if replace {
                *stored.get_mut(offset)? = byte;
            }
            Some(stored)
        })
}

// ============================================================================
// Value strategies
// ============================================================================

fn arb_band() -> impl Strategy<Value = Band> {
    prop_oneof![Just(Band::A), Just(Band::B)]
}

fn arb_frequency() -> impl Strategy<Value = Frequency> {
    (Frequency::MIN_HZ..=Frequency::MAX_HZ)
        .prop_filter_map("frequency inside the receiver range", |hz| {
            Frequency::new(hz).ok()
        })
}

fn arb_offset() -> impl Strategy<Value = OffsetFrequency> {
    (0..=OffsetFrequency::MAX_HZ).prop_filter_map("offset inside the configurable range", |hz| {
        OffsetFrequency::new(hz).ok()
    })
}

fn arb_step() -> impl Strategy<Value = StepSize> {
    proptest::sample::select(StepSize::ALL.to_vec())
}

fn arb_tone_mode() -> impl Strategy<Value = ToneMode> {
    prop_oneof![
        Just(ToneMode::Off),
        Just(ToneMode::Tone),
        Just(ToneMode::Ctcss),
        Just(ToneMode::Dcs),
        Just(ToneMode::CrossTone),
    ]
}

fn arb_tone_code() -> impl Strategy<Value = ToneCode> {
    (0..=ToneCode::MAX).prop_filter_map("tone table index", |index| ToneCode::new(index).ok())
}

fn arb_stored_tone() -> impl Strategy<Value = StoredTone> {
    prop_oneof![
        arb_tone_code().prop_map(StoredTone::Tone),
        Just(StoredTone::List(RepeaterListKind::Repeater)),
        Just(StoredTone::List(RepeaterListKind::Hotspot)),
    ]
}

fn arb_dcs_code() -> impl Strategy<Value = DcsCode> {
    (0..=DcsCode::MAX).prop_filter_map("DCS table index", |index| DcsCode::new(index).ok())
}

fn arb_shift() -> impl Strategy<Value = ShiftDirection> {
    prop_oneof![
        Just(ShiftDirection::Simplex),
        Just(ShiftDirection::Plus),
        Just(ShiftDirection::Minus),
        Just(ShiftDirection::Minus7Point6MHz),
    ]
}

fn arb_digital_squelch() -> impl Strategy<Value = DigitalSquelch> {
    prop_oneof![
        Just(DigitalSquelch::Off),
        Just(DigitalSquelch::Code),
        Just(DigitalSquelch::Callsign),
    ]
}

fn arb_callsign_field() -> impl Strategy<Value = StoredCallsign> {
    any::<[u8; 8]>().prop_map(StoredCallsign::from_bytes)
}

fn arb_transmit() -> impl Strategy<Value = TransmitSetting> {
    prop_oneof![
        arb_offset().prop_map(TransmitSetting::Offset),
        arb_frequency().prop_map(TransmitSetting::Split),
    ]
}

fn arb_dstar_slot() -> impl Strategy<Value = DstarSlot> {
    (DstarSlot::MIN..=DstarSlot::MAX).prop_filter_map("MY slot", |slot| DstarSlot::new(slot).ok())
}

/// A complete stored channel record built from in-domain components.
fn arb_stored_channel() -> impl Strategy<Value = StoredChannel> {
    let tuning = (
        arb_frequency(),
        arb_transmit(),
        arb_step(),
        arb_step(),
        (0u8..=15).prop_filter_map("stored mode nibble", |raw| StoredMode::try_from(raw).ok()),
        any::<bool>(),
        (0u8..=7).prop_filter_map("stored mode low bits", |raw| ChannelModeBits::new(raw).ok()),
        arb_tone_mode(),
        any::<bool>(),
        arb_shift(),
    );
    let signaling = (
        arb_stored_tone(),
        arb_tone_code(),
        arb_dcs_code(),
        (0..=CrossToneField::MAX)
            .prop_filter_map("cross tone nibble", |value| CrossToneField::new(value).ok()),
        proptest::sample::select(RepeaterRoute::ALL.to_vec()),
        arb_callsign_field(),
        arb_callsign_field(),
        arb_callsign_field(),
        arb_digital_squelch(),
        (0..=DigitalCode::MAX)
            .prop_filter_map("digital code", |value| DigitalCode::new(value).ok()),
    );
    (tuning, signaling).prop_map(
        |(
            (
                receive_frequency,
                transmit,
                receive_step,
                transmit_step,
                mode_nibble,
                narrow_fm,
                mode_low_bits,
                tone_mode,
                reverse,
                shift,
            ),
            (
                tone,
                ctcss_code,
                dcs_code,
                cross_tone,
                route,
                ur_call,
                rpt1,
                rpt2,
                digital_squelch,
                digital_code,
            ),
        )| StoredChannel {
            receive_frequency,
            transmit,
            receive_step,
            transmit_step,
            mode: mode_nibble,
            narrow_fm,
            mode_low_bits,
            tone_mode,
            reverse,
            shift,
            tone,
            ctcss_code,
            dcs_code,
            cross_tone,
            route,
            ur_call,
            rpt1,
            rpt2,
            digital_squelch,
            digital_code,
        },
    )
}

fn arb_memory_address() -> impl Strategy<Value = MemoryChannelAddress> {
    prop_oneof![
        (0u16..=999).prop_filter_map("regular channel", |channel| {
            MemoryChannelAddress::regular(channel).ok()
        }),
        (0u8..=49).prop_filter_map("program scan lower", |index| {
            MemoryChannelAddress::program_scan_lower(index).ok()
        }),
        (0u8..=49).prop_filter_map("program scan upper", |index| {
            MemoryChannelAddress::program_scan_upper(index).ok()
        }),
        Just(MemoryChannelAddress::Priority),
    ]
}

fn arb_channel_selector() -> impl Strategy<Value = ChannelSelector> {
    prop_oneof![
        arb_memory_address().prop_map(ChannelSelector::from),
        proptest::sample::select(WeatherChannel::all().collect::<Vec<_>>())
            .prop_map(ChannelSelector::from),
    ]
}

fn arb_channel_transmit() -> impl Strategy<Value = ChannelTransmit> {
    prop_oneof![
        Just(ChannelTransmit::Simplex),
        arb_offset().prop_map(ChannelTransmit::Plus),
        arb_offset().prop_map(ChannelTransmit::Minus),
        arb_frequency().prop_map(ChannelTransmit::Split),
    ]
}

fn arb_channel_tone() -> impl Strategy<Value = ChannelTone> {
    let tones = || (arb_tone_code(), arb_tone_code());
    let both = || (arb_tone_code(), arb_dcs_code());
    prop_oneof![
        Just(ChannelTone::Off),
        arb_tone_code().prop_map(ChannelTone::Tone),
        arb_tone_code().prop_map(ChannelTone::Ctcss),
        arb_dcs_code().prop_map(ChannelTone::Dcs),
        arb_dcs_code().prop_map(ChannelTone::DcsOff),
        both().prop_map(|(tone, code)| ChannelTone::ToneDcs(tone, code)),
        both().prop_map(|(tone, code)| ChannelTone::DcsCtcss(code, tone)),
        tones().prop_map(|(sent, needed)| ChannelTone::ToneCtcss(sent, needed)),
    ]
}

fn arb_tuning() -> impl Strategy<Value = Tuning> {
    (
        arb_frequency(),
        proptest::sample::select(vec![
            SelectableMode::Fm,
            SelectableMode::Dv,
            SelectableMode::Am,
            SelectableMode::Nfm,
        ]),
        arb_channel_transmit(),
        arb_channel_tone(),
        proptest::option::of(arb_step()),
    )
        .prop_map(|(frequency, mode, transmit, tone, step)| Tuning {
            frequency,
            mode,
            transmit,
            tone,
            step,
        })
}

fn arb_dstar_entry() -> impl Strategy<Value = DstarCallsignEntry> {
    (arb_dstar_slot(), "[A-Z0-9 /]{0,8}", "[ -~]{0,4}").prop_filter_map(
        "entry inside the accepted text domain",
        |(slot, callsign, memo)| {
            DstarCallsignEntry::new(
                slot,
                DstarCallsignText {
                    callsign: callsign.into(),
                    memo: memo.into(),
                },
            )
            .ok()
        },
    )
}

// ============================================================================
// Setter echo strategies: a command paired with the response its exact echo
// must parse to.
// ============================================================================

fn arb_band_setter_echo() -> impl Strategy<Value = (Command, Response)> {
    prop_oneof![
        (arb_band(), arb_frequency()).prop_map(|(band, frequency)| (
            Command::SetFrequency { band, frequency },
            Response::Frequency { band, frequency },
        )),
        (
            arb_band(),
            prop_oneof![
                Just(PowerLevel::High),
                Just(PowerLevel::Medium),
                Just(PowerLevel::Low)
            ]
        )
            .prop_map(|(band, level)| (
                Command::SetPowerLevel { band, level },
                Response::PowerLevel { band, level },
            )),
        (
            arb_band(),
            prop_oneof![
                Just(TuningMode::Vfo),
                Just(TuningMode::Memory),
                Just(TuningMode::Call),
                Just(TuningMode::DStarRepeater)
            ]
        )
            .prop_map(|(band, mode)| (
                Command::SetTuningMode { band, mode },
                Response::TuningMode { band, mode },
            )),
        (
            arb_band(),
            (0..=SquelchLevel::MAX)
                .prop_filter_map("squelch level", |level| SquelchLevel::new(level).ok())
        )
            .prop_map(|(band, level)| (
                Command::SetSquelch { band, level },
                Response::Squelch { band, level },
            )),
        (arb_band(), any::<bool>()).prop_map(|(band, enabled)| (
            Command::SetAttenuator { band, enabled },
            Response::Attenuator { band, enabled },
        )),
        (arb_band(), arb_step()).prop_map(|(band, step)| (
            Command::SetStepSize { band, step },
            Response::StepSize { band, step },
        )),
        (
            arb_band(),
            prop_oneof![
                Just(SelectableMode::Fm),
                Just(SelectableMode::Dv),
                Just(SelectableMode::Am),
                Just(SelectableMode::Nfm)
            ]
        )
            .prop_map(|(band, mode)| (
                Command::SetOperatingMode { band, mode },
                Response::OperatingMode {
                    band,
                    mode: OperatingMode::from(mode),
                },
            )),
        (arb_band(), arb_channel_selector()).prop_map(|(band, channel)| (
            Command::RecallChannel { band, channel },
            Response::RecallAck { band, channel },
        )),
    ]
}

fn arb_global_setter_echo() -> impl Strategy<Value = (Command, Response)> {
    prop_oneof![
        prop_oneof![
            Just(AmHighCut::Hz3000),
            Just(AmHighCut::Hz4500),
            Just(AmHighCut::Hz6000),
            Just(AmHighCut::Hz7500)
        ]
        .prop_map(|cut| (Command::SetAmHighCut { cut }, Response::AmHighCut(cut))),
        (arb_band(), arb_band()).prop_map(|(control, ptt)| {
            let roles = BandControl { control, ptt };
            (
                Command::SetBandControl { roles },
                Response::BandControl(roles),
            )
        }),
        prop_oneof![Just(BandDisplay::Dual), Just(BandDisplay::Single)].prop_map(|display| (
            Command::SetBandDisplay { display },
            Response::BandDisplay(display),
        )),
        arb_dstar_slot()
            .prop_map(|slot| (Command::SetDstarSlot { slot }, Response::DstarSlot(slot))),
        (0..=BacklightControl::MAX)
            .prop_filter_map("backlight control", |value| BacklightControl::new(value)
                .ok())
            .prop_map(|control| (
                Command::SetBacklightControl { control },
                Response::BacklightControl(control),
            )),
        (0..=MyPositionSelection::MAX)
            .prop_filter_map("position selection", |value| {
                MyPositionSelection::new(value).ok()
            })
            .prop_map(|selection| (
                Command::SetMyPositionSelection { selection },
                Response::MyPositionSelection(selection),
            )),
        prop_oneof![Just(PacketDataRate::Bps1200), Just(PacketDataRate::Bps9600)].prop_map(
            |rate| (
                Command::SetPacketDataRate { rate },
                Response::PacketDataRate(rate),
            )
        ),
        prop_oneof![
            Just(BeaconMethod::Manual),
            Just(BeaconMethod::Ptt),
            Just(BeaconMethod::Auto),
            Just(BeaconMethod::SmartBeaconing)
        ]
        .prop_map(|method| (
            Command::SetBeaconMethod { method },
            Response::BeaconMethod(method),
        )),
        (0..=VoxDelay::MAX)
            .prop_filter_map("VOX delay", |value| VoxDelay::new(value).ok())
            .prop_map(|delay| (Command::SetVoxDelay { delay }, Response::VoxDelay(delay))),
        (0..=VoxGain::MAX)
            .prop_filter_map("VOX gain", |value| VoxGain::new(value).ok())
            .prop_map(|gain| (Command::SetVoxGain { gain }, Response::VoxGain(gain))),
        any::<bool>().prop_map(|enabled| (
            Command::SetBluetooth { enabled },
            Response::Bluetooth { enabled },
        )),
    ]
}

fn arb_structured_setter_echo() -> impl Strategy<Value = (Command, Response)> {
    prop_oneof![
        arb_dstar_entry().prop_map(|entry| (
            Command::SetDstarCallsign {
                entry: entry.clone()
            },
            Response::DstarCallsign(entry),
        )),
        (any::<bool>(), any::<bool>()).prop_map(|(gps_enabled, pc_output)| {
            let settings = GpsSettings {
                gps_enabled,
                pc_output,
            };
            (
                Command::SetGpsSettings { settings },
                Response::GpsSettings(settings),
            )
        }),
        any::<[bool; 6]>().prop_map(|flags| {
            let sentences = NmeaSentences::from_flags(flags);
            (
                Command::SetGpsSentences { sentences },
                Response::GpsSentences(sentences),
            )
        }),
        "[A-Z0-9]{1,6}(-([1-9]|1[0-5]))?"
            .prop_filter_map("APRS callsign", |text| AprsCallsign::new(&text).ok())
            .prop_map(|callsign| (
                Command::SetAprsCallsign {
                    callsign: callsign.clone()
                },
                Response::AprsCallsign(callsign),
            )),
    ]
}

fn arb_setter_echo() -> impl Strategy<Value = (Command, Response)> {
    prop_oneof![
        arb_band_setter_echo(),
        arb_global_setter_echo(),
        arb_structured_setter_echo(),
    ]
}

// ============================================================================
// MCP framing and registry strategies
// ============================================================================

/// One validated transfer page anywhere inside the image.
fn arb_page() -> impl Strategy<Value = Page> {
    (0u32..IMAGE_LENGTH_U32, 1usize..=256)
        .prop_filter_map("a page inside the image", |(address, len)| {
            Page::new(Address::new(address).ok()?, len).ok()
        })
}

fn arb_header_command() -> impl Strategy<Value = HeaderCommand> {
    prop_oneof![
        Just(HeaderCommand::Read),
        Just(HeaderCommand::Write),
        Just(HeaderCommand::Fill),
    ]
}

/// One masked bit claim at an offset inside a page of `len` bytes.
fn arb_byte_patch(len: usize) -> impl Strategy<Value = BytePatch> {
    (0..len, 1u8..=u8::MAX, any::<u8>())
        .prop_filter_map("a masked claim inside the page", |(offset, mask, bits)| {
            BytePatch::new(u8::try_from(offset).ok()?, mask, bits & mask).ok()
        })
}

/// A page, one to seven claims inside it, and a random buffer of its length.
fn arb_page_patch_case() -> impl Strategy<Value = (Page, Vec<BytePatch>, Vec<u8>)> {
    arb_page().prop_flat_map(|page| {
        (
            Just(page),
            vec(arb_byte_patch(page.len()), 1..8),
            vec(any::<u8>(), page.len()),
        )
    })
}

/// One writable value inside `field`'s registered domain: a listed option or
/// allowed value when the registry lists them, a callsign with or without SSID
/// for the APRS callsign, otherwise the codec's range.
fn arb_field_value(field: &'static MenuField) -> BoxedStrategy<DecodedFieldValue> {
    if field.descriptor.name == "aprs.MyCallsign" {
        return "[A-Z0-9]{1,6}(-([1-9]|1[0-5]))?"
            .prop_map(DecodedFieldValue::Text)
            .boxed();
    }
    if !field.options.is_empty() {
        let raws: Vec<u64> = field.options.iter().map(|option| option.raw).collect();
        return proptest::sample::select(raws)
            .prop_map(DecodedFieldValue::Unsigned)
            .boxed();
    }
    if !field.allowed_values.is_empty() {
        return proptest::sample::select(field.allowed_values.to_vec())
            .prop_map(DecodedFieldValue::Unsigned)
            .boxed();
    }
    match field.descriptor.codec.spec() {
        CodecSpec::Byte { min, max } | CodecSpec::BitField { min, max, .. } => (u64::from(min)
            ..=u64::from(max))
            .prop_map(DecodedFieldValue::Unsigned)
            .boxed(),
        CodecSpec::Unsigned { min, max, .. } => {
            (min..=max).prop_map(DecodedFieldValue::Unsigned).boxed()
        }
        CodecSpec::Signed { min, max, .. } => {
            (min..=max).prop_map(DecodedFieldValue::Signed).boxed()
        }
        CodecSpec::Bool | CodecSpec::BitBool { .. } => {
            any::<bool>().prop_map(DecodedFieldValue::Bool).boxed()
        }
        CodecSpec::FixedString { len, .. } => vec(
            prop_oneof![
                proptest::char::range('A', 'Z'),
                proptest::char::range('0', '9'),
                Just(' '),
            ],
            1..=len,
        )
        .prop_map(|text| DecodedFieldValue::Text(text.into_iter().collect()))
        .boxed(),
        CodecSpec::Bytes { len } => vec(any::<u8>(), len)
            .prop_map(DecodedFieldValue::Bytes)
            .boxed(),
    }
}

/// Any profile.
fn arb_profile() -> impl Strategy<Value = Profile> {
    proptest::sample::select(&Profile::ALL[..])
}

/// A scalar, untransformed registry field, a profile when each has its own
/// value, and one writable value.
fn arb_registry_write()
-> impl Strategy<Value = (&'static MenuField, Option<Profile>, DecodedFieldValue)> {
    (0..MCP_D750_MENU_FIELDS.len(), arb_profile())
        .prop_filter_map(
            "a scalar, untransformed registry field",
            |(index, profile)| {
                let field = MCP_D750_MENU_FIELDS.get(index)?;
                if field.is_blob || field.storage_transform.is_some() {
                    return None;
                }
                Some((field, field.descriptor.is_per_profile().then_some(profile)))
            },
        )
        .prop_flat_map(|(field, profile)| {
            arb_field_value(field).prop_map(move |value| (field, profile, value))
        })
}

/// One supported text setting, a profile when each has its own text, and text
/// inside its storage width made of uppercase letters, digits and spaces.
fn arb_text_setting_write() -> impl Strategy<Value = (TextSetting, Option<Profile>, String)> {
    (0..TextSetting::all().len(), arb_profile())
        .prop_filter_map("a registered text setting", |(index, profile)| {
            let setting = *TextSetting::all().get(index)?;
            let metadata = setting.metadata().ok()?;
            let profile = metadata.per_profile.then_some(profile);
            Some((setting, profile, metadata.max_bytes))
        })
        .prop_flat_map(|(setting, profile, max_bytes)| {
            vec(
                prop_oneof![
                    proptest::char::range('A', 'Z'),
                    proptest::char::range('0', '9'),
                    Just(' '),
                ],
                1..=max_bytes,
            )
            .prop_map(move |text| (setting, profile, text.into_iter().collect()))
        })
}

/// One value inside `field`'s ordinary domain: the supplemental selector
/// domains and the MY callsign text policy narrow the codec's range.
fn arb_ordinary_value(field: &'static MenuField) -> BoxedStrategy<DecodedFieldValue> {
    let name = field.descriptor.name;
    if name == "dv.MyCallsignSelectDvGateway" || name == "dv.MyDvMessageSelect" {
        return (0_u64..=5).prop_map(DecodedFieldValue::Unsigned).boxed();
    }
    if name.starts_with("radio.GroupLink") {
        let links: Vec<u64> = (0_u64..=29).chain(std::iter::once(255)).collect();
        return proptest::sample::select(links)
            .prop_map(DecodedFieldValue::Unsigned)
            .boxed();
    }
    if name.starts_with("dv.MyCallsignDvGatewayList[") && name.ends_with("].MyCallsignDvGateway") {
        return vec(
            prop_oneof![
                proptest::char::range('A', 'Z'),
                proptest::char::range('0', '9'),
            ],
            1..=6,
        )
        .prop_map(|text| DecodedFieldValue::Text(text.into_iter().collect()))
        .boxed();
    }
    arb_field_value(field)
}

/// An ordinary, untransformed registry field, a profile when each has its own
/// value, one value inside its ordinary domain, and that value as the text a
/// `MenuAssignment` parses.
fn arb_ordinary_assignment() -> impl Strategy<
    Value = (
        &'static MenuField,
        Option<Profile>,
        DecodedFieldValue,
        String,
    ),
> {
    (0..MCP_D750_MENU_FIELDS.len(), arb_profile())
        .prop_filter_map("an ordinary registry field", |(index, profile)| {
            let field = MCP_D750_MENU_FIELDS.get(index)?;
            if field.write_policy() != MenuWritePolicy::Ordinary
                || field.storage_transform.is_some()
            {
                return None;
            }
            Some((field, field.descriptor.is_per_profile().then_some(profile)))
        })
        .prop_flat_map(|(field, profile)| {
            arb_ordinary_value(field).prop_filter_map("a scalar value", move |value| {
                let text = match &value {
                    DecodedFieldValue::Unsigned(raw) => raw.to_string(),
                    DecodedFieldValue::Signed(raw) => raw.to_string(),
                    DecodedFieldValue::Bool(flag) => flag.to_string(),
                    DecodedFieldValue::Text(text) => text.clone(),
                    DecodedFieldValue::Bytes(_) => return None,
                };
                Some((field, profile, value, text))
            })
        })
}

/// The identity every menu plan is pinned to.
fn pinned_identity() -> Result<Identity, TestCaseError> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new("1.02").map_err(to_test_err)?,
        radio_type: RadioType::new("K,2,1").map_err(to_test_err)?,
    })
}

/// A radio of which `pages` were read, with `fill` in every byte.
fn filled(pages: &[Page], fill: u8) -> Result<Configuration, TestCaseError> {
    let pages = pages.iter().map(|page| (*page, vec![fill; page.len()]));
    Configuration::from_pages(pinned_identity()?, pages).map_err(to_test_err)
}

/// The page with the format of the memory and `target`, with every byte set to
/// `seed` but the format, which is 0.
fn plan_pages(target: Page, seed: u8) -> Result<Vec<(Page, Vec<u8>)>, TestCaseError> {
    let format = Page::new(Address::new(8).map_err(to_test_err)?, 40).map_err(to_test_err)?;
    let mut pages = vec![(format, vec![seed; format.len()])];
    set_format(&mut pages, 0)?;
    if target != format {
        pages.push((target, vec![seed; target.len()]));
    }
    pages.sort_by_key(|(page, _)| page.address());
    Ok(pages)
}

/// Store the number of the memory format.
fn set_format(pages: &mut [(Page, Vec<u8>)], format: u8) -> Result<(), TestCaseError> {
    let (_, bytes) = pages
        .iter_mut()
        .find(|(page, _)| page.address().as_u32() == 8)
        .ok_or_else(|| to_test_err("format page"))?;
    *bytes.get_mut(2).ok_or_else(|| to_test_err("format byte"))? = format;
    Ok(())
}

// ============================================================================
// Properties
// ============================================================================

proptest! {
    #[test]
    fn mcp_header_round_trips_and_encodes_length_256_as_zero(
        (command, page) in (arb_header_command(), arb_page()),
    ) {
        let header = Header::new(command, page);
        let bytes = header.encode();
        prop_assert_eq!(Header::decode(&bytes).map_err(to_test_err)?, header);
        let [command_byte, high, middle, low, len] = bytes;
        prop_assert_eq!(command_byte, command.as_byte());
        prop_assert_eq!(u32::from_be_bytes([0, high, middle, low]), page.address().as_u32());
        prop_assert_eq!(usize::from(len), page.len() % 256);
        prop_assert_eq!(Header::read_request(page), Header::new(HeaderCommand::Read, page).encode());
        prop_assert_eq!(Header::write_request(page), Header::new(HeaderCommand::Write, page).encode());
    }

    #[test]
    fn mcp_header_decode_admits_exactly_the_in_image_pages(bytes in any::<[u8; 5]>()) {
        let [command, high, middle, low, len] = bytes;
        let address = u32::from_be_bytes([0, high, middle, low]);
        let length = if len == 0 { 256 } else { usize::from(len) };
        let inside = address < IMAGE_LENGTH_U32
            && usize::try_from(address).map_err(to_test_err)? + length <= IMAGE_LENGTH;
        let known = matches!(command, b'R' | b'W' | b'Z');
        prop_assert_eq!(Header::decode(&bytes).is_ok(), known && inside);
    }

    #[test]
    fn page_patch_admits_disjoint_claims_and_changes_only_their_bits(
        (page, claims, data) in arb_page_patch_case(),
    ) {
        let overlapping = claims.iter().enumerate().any(|(index, claim)| {
            claims.iter().skip(index + 1).any(|other| {
                other.offset() == claim.offset() && other.mask() & claim.mask() != 0
            })
        });
        let patch = match PagePatch::new(page, claims.clone()) {
            Ok(patch) => {
                prop_assert!(!overlapping, "overlapping claims must be rejected");
                patch
            }
            Err(error) => {
                prop_assert!(overlapping, "disjoint claims must be accepted: {error:?}");
                return Ok(());
            }
        };
        prop_assert!(
            patch
                .bytes()
                .iter()
                .copied()
                .map(BytePatch::offset)
                .is_sorted_by(|left, right| left < right),
            "claims are coalesced in ascending offset order"
        );
        let mut written = data.clone();
        patch.apply(&mut written).map_err(to_test_err)?;
        prop_assert!(patch.is_applied(&written).map_err(to_test_err)?);
        for (offset, (before, after)) in data.iter().zip(&written).enumerate() {
            let mask = claims
                .iter()
                .filter(|claim| usize::from(claim.offset()) == offset)
                .fold(0_u8, |mask, claim| mask | claim.mask());
            let value = claims
                .iter()
                .filter(|claim| usize::from(claim.offset()) == offset)
                .fold(0_u8, |value, claim| value | claim.value());
            prop_assert_eq!(
                after & !mask,
                before & !mask,
                "byte {} outside the claimed bits changed",
                offset
            );
            prop_assert_eq!(
                after & mask,
                value,
                "byte {} inside the claimed bits differs",
                offset
            );
        }
        let mut longer = written.clone();
        longer.push(0);
        prop_assert!(patch.apply(&mut longer).is_err(), "a longer buffer is rejected");
        let shorter = data
            .get(..page.len() - 1)
            .ok_or_else(|| to_test_err("a buffer one byte short"))?;
        prop_assert!(patch.is_applied(shorter).is_err(), "a shorter buffer is rejected");
    }

    #[test]
    fn registry_field_values_round_trip_through_encode_apply_and_read(
        (field, profile, value) in arb_registry_write(),
        seed in any::<u8>(),
    ) {
        let descriptor = &field.descriptor;
        let region = descriptor.region(profile).map_err(to_test_err)?;
        let len = descriptor.codec.encoded_len();
        let encoded = descriptor.encode(value.as_field_value()).map_err(to_test_err)?;
        prop_assert!(!encoded.is_empty(), "{} encodes at least one byte", descriptor.name);
        let mut memory = filled(&region.pages(), seed)?;
        let mut set = memory.clone();
        let image = memory.bytes_mut(region).map_err(to_test_err)?;
        let mut claimed = vec![0_u8; len];
        for byte in &encoded {
            let owned = claimed.get_mut(byte.offset()).ok_or_else(|| {
                to_test_err(format!(
                    "{} claims offset {} beyond its {len} bytes",
                    descriptor.name,
                    byte.offset()
                ))
            })?;
            prop_assert_eq!(
                *owned & byte.mask(),
                0,
                "{} claims a bit twice at offset {}",
                descriptor.name,
                byte.offset()
            );
            *owned |= byte.mask();
            let stored = image
                .get_mut(byte.offset())
                .ok_or_else(|| to_test_err("the field inside the buffer"))?;
            *stored = (*stored & !byte.mask()) | byte.value();
        }
        prop_assert_eq!(image.len(), len);
        for (offset, (stored, mask)) in image.iter().zip(&claimed).enumerate() {
            prop_assert_eq!(
                stored & !mask,
                seed & !mask,
                "{} changed unclaimed bits at offset {}",
                descriptor.name,
                offset
            );
        }
        prop_assert_eq!(memory.field(descriptor, profile).map_err(to_test_err)?, value.clone());
        set.set_field(descriptor, profile, value.as_field_value()).map_err(to_test_err)?;
        prop_assert!(set == memory, "{} is set as it is encoded", descriptor.name);
    }

    #[test]
    fn patch_planner_admits_exactly_the_writable_claims_and_repeats_them_idempotently(
        (field, profile, value) in arb_registry_write(),
        seed in any::<u8>(),
    ) {
        let descriptor = &field.descriptor;
        let start = descriptor.address(profile).map_err(to_test_err)?;
        let claims = descriptor.encode(value.as_field_value()).map_err(to_test_err)?;
        let writable = claims.iter().all(|byte| {
            u32::try_from(byte.offset())
                .ok()
                .and_then(|offset| start.as_u32().checked_add(offset))
                .and_then(|address| Address::new(address).ok())
                .and_then(writable_page_for)
                .is_some()
        });
        let mut planner = PatchPlanner::new();
        match planner.set(descriptor, profile, value.as_field_value()) {
            Ok(_accepted) => {
                prop_assert!(
                    writable,
                    "{} was planned although a claim lies outside the writable regions",
                    descriptor.name
                );
            }
            Err(SchemaError::NotWritable { .. }) => {
                prop_assert!(
                    !writable,
                    "{} was refused although every claim lies inside the writable regions",
                    descriptor.name
                );
                return Ok(());
            }
            Err(error) => return Err(to_test_err(error)),
        }
        let _repeated = planner
            .set(descriptor, profile, value.as_field_value())
            .map_err(to_test_err)?;
        let set = planner.finish().map_err(to_test_err)?;
        prop_assert!(!set.is_empty(), "{} plans at least one page", descriptor.name);
        let planned: usize = set.pages().iter().map(|page| page.bytes().len()).sum();
        prop_assert_eq!(planned, claims.len(), "a repeated equal assignment adds no claim");
        let region = descriptor.region(profile).map_err(to_test_err)?;
        let mut pages: Vec<Page> = (region.start()..region.end())
            .filter_map(|address| writable_page_for(Address::new(address).ok()?))
            .collect();
        pages.dedup();
        let mut memory = filled(&pages, seed)?;
        set.apply(&mut memory).map_err(to_test_err)?;
        prop_assert_eq!(memory.field(descriptor, profile).map_err(to_test_err)?, value);
    }

    #[test]
    fn text_previews_plan_exactly_the_text_that_reads_back(
        (setting, profile, text) in arb_text_setting_write(),
    ) {
        let pages: Vec<Page> = menu_regions().into_iter().flat_map(Region::pages).collect();
        let mut memory = filled(&pages, 0)?;
        prop_assert_eq!(setting.read(&memory, profile).map_err(to_test_err)?, "");
        let preview = setting.preview(&memory, profile, &text).map_err(to_test_err)?;
        prop_assert_eq!(preview.setting(), setting);
        prop_assert_eq!(preview.profile(), profile);
        prop_assert_eq!(preview.before(), "");
        prop_assert_eq!(preview.after(), text.as_str());
        prop_assert_eq!(preview.patches().len(), 1, "one text field lies on one page");
        let other = profile.is_none().then_some(Profile::PmOff);
        prop_assert!(
            setting.preview(&memory, other, &text).is_err(),
            "a profile too many or too few is rejected"
        );
        preview.patches().apply(&mut memory).map_err(to_test_err)?;
        prop_assert_eq!(setting.read(&memory, profile).map_err(to_test_err)?, text);
    }

    #[test]
    fn menu_plans_change_only_the_assigned_bytes_and_refuse_another_format(
        (field, profile, value, text) in arb_ordinary_assignment(),
        seed in any::<u8>(),
    ) {
        let descriptor = &field.descriptor;
        let start = descriptor.address(profile).map_err(to_test_err)?;
        let target = writable_page_for(start).ok_or_else(|| to_test_err("target page"))?;
        let pages = plan_pages(target, seed)?;
        let identity = pinned_identity()?;
        let memory =
            Configuration::from_pages(identity.clone(), pages.clone()).map_err(to_test_err)?;
        let assignment = MenuAssignment::new(descriptor.name, profile, &text).map_err(to_test_err)?;
        let plan = MenuUpdatePlan::new(&memory, vec![assignment]).map_err(to_test_err)?;
        let planned: Vec<u32> = plan
            .replacements()
            .iter()
            .map(|replacement| replacement.page().address().as_u32())
            .collect();
        let captured: Vec<u32> = pages.iter().map(|(page, _)| page.address().as_u32()).collect();
        prop_assert_eq!(planned, captured, "the plan covers the format and the target, in address order");
        let claims = descriptor.encode(value.as_field_value()).map_err(to_test_err)?;
        let base = start.as_usize() - target.address().as_usize();
        for replacement in plan.replacements() {
            let page = replacement.page();
            let before = pages
                .iter()
                .find(|(candidate, _)| *candidate == page)
                .map(|(_, bytes)| bytes.as_slice())
                .ok_or_else(|| to_test_err("captured page"))?;
            prop_assert_eq!(replacement.expected(), before, "the expected image is the captured page");
            if page != target {
                prop_assert!(replacement.is_noop(), "the format is compared, not written");
                continue;
            }
            for (offset, (old, new)) in before.iter().zip(replacement.replacement()).enumerate() {
                let mask = claims
                    .iter()
                    .filter(|claim| base + claim.offset() == offset)
                    .fold(0_u8, |mask, claim| mask | claim.mask());
                prop_assert_eq!(new & !mask, old & !mask, "byte {} outside the field changed", offset);
            }
            prop_assert_eq!(replacement.is_noop(), before == replacement.replacement());
            let written = [(target, replacement.replacement().to_vec())];
            let written =
                Configuration::from_pages(identity.clone(), written).map_err(to_test_err)?;
            prop_assert_eq!(&written.field(descriptor, profile).map_err(to_test_err)?, &value);
        }
        let mut pages = pages;
        set_format(&mut pages, 1)?;
        let memory = Configuration::from_pages(identity, pages).map_err(to_test_err)?;
        let assignment = MenuAssignment::new(descriptor.name, profile, &text).map_err(to_test_err)?;
        let refused = MenuUpdatePlan::new(&memory, vec![assignment]);
        prop_assert!(
            matches!(refused, Err(MenuUpdateError::MemoryFormat { actual: 1 })),
            "{refused:?}"
        );
    }

    #[test]
    fn configuration_diffs_report_exactly_the_changed_bytes(
        seed in any::<u8>(),
        mutations in vec((any::<u16>(), any::<u8>(), 1_u8..=u8::MAX), 0..8),
    ) {
        let schedule: Vec<Page> = menu_regions().into_iter().flat_map(Region::pages).collect();
        prop_assert_eq!(schedule.len(), 1_138, "the standard schedule has 1,138 pages");
        let before: Vec<Vec<u8>> = schedule.iter().map(|page| vec![seed; page.len()]).collect();
        let mut after = before.clone();
        for (index, offset, flip) in &mutations {
            let index = usize::from(*index) % schedule.len();
            let page = schedule.get(index).ok_or_else(|| to_test_err("schedule page"))?;
            let offset = usize::from(*offset) % page.len();
            let byte = after
                .get_mut(index)
                .and_then(|bytes| bytes.get_mut(offset))
                .ok_or_else(|| to_test_err("page byte"))?;
            *byte ^= flip;
        }
        let mut expected = Vec::new();
        for ((page, old), new) in schedule.iter().zip(&before).zip(&after) {
            for (offset, (old, new)) in old.iter().zip(new).enumerate() {
                if old != new {
                    let address = page.address().as_u32()
                        + u32::try_from(offset).map_err(to_test_err)?;
                    expected.push((address, *old, *new));
                }
            }
        }
        let identity = pinned_identity()?;
        let pages = |bytes: &[Vec<u8>]| schedule.iter().copied().zip(bytes.to_vec());
        let earlier = Configuration::from_pages(identity.clone(), pages(&before))
            .map_err(to_test_err)?;
        let later = Configuration::from_pages(identity.clone(), pages(&after))
            .map_err(to_test_err)?;
        let diff = earlier.diff(&later).map_err(to_test_err)?;
        prop_assert_eq!(diff.compared_pages(), 1_138);
        prop_assert_eq!(diff.compared_bytes(), 289_968, "every standard byte is compared");
        let actual: Vec<(u32, u8, u8)> = diff
            .pages()
            .iter()
            .flat_map(|page| {
                page.changes()
                    .iter()
                    .map(|change| (change.address().as_u32(), change.before(), change.after()))
            })
            .collect();
        prop_assert_eq!(&actual, &expected, "every changed byte and nothing else, in address order");
        prop_assert_eq!(diff.changed_bytes(), diff.pages().iter().map(|page| page.changes().len()).sum::<usize>());
        prop_assert!(diff.pages().iter().all(|page| !page.changes().is_empty()), "an equal page is not listed");
        let mut written: Vec<(u32, u8, u8)> = earlier
            .replacements(&later)
            .map_err(to_test_err)?
            .iter()
            .flat_map(|replacement| {
                let values = replacement.expected().iter().zip(replacement.replacement());
                (replacement.page().address().as_u32()..)
                    .zip(values)
                    .filter(|(_, (old, new))| old != new)
                    .map(|(address, (old, new))| (address, *old, *new))
                    .collect::<Vec<_>>()
            })
            .collect();
        written.sort_unstable();
        prop_assert_eq!(&written, &expected, "the pages to write change the same bytes");
        let unchanged = earlier.diff(&earlier).map_err(to_test_err)?;
        prop_assert_eq!(unchanged.changed_bytes(), 0);
        prop_assert!(unchanged.pages().is_empty());
        let other = Identity {
            firmware: FirmwareIdentity::new("1.03").map_err(to_test_err)?,
            ..identity
        };
        let foreign = Configuration::from_pages(other, pages(&after)).map_err(to_test_err)?;
        prop_assert!(
            matches!(
                earlier.diff(&foreign),
                Err(ConfigurationError::IdentityMismatch { .. })
            ),
            "a differing identity is refused before any byte is compared"
        );
    }

    #[test]
    fn cat_line_parsing_never_panics(bytes in vec(any::<u8>(), 0..48)) {
        let _response = Response::from_bytes(&bytes);
    }

    #[test]
    fn configuration_file_parsing_never_panics(bytes in vec(any::<u8>(), 0..2048)) {
        let _file = D750File::from_bytes(&bytes);
    }

    #[test]
    fn frequency_wire_field_round_trips(frequency in arb_frequency()) {
        let wire = frequency.to_wire_string();
        prop_assert_eq!(wire.len(), WIRE_DIGITS);
        prop_assert_eq!(Frequency::from_wire_str(&wire).map_err(to_test_err)?, frequency);
    }

    #[test]
    fn frequency_outside_the_receiver_range_is_rejected(hz in any::<u32>()) {
        let inside = (Frequency::MIN_HZ..=Frequency::MAX_HZ).contains(&hz);
        prop_assert_eq!(Frequency::new(hz).is_ok(), inside);
    }

    #[test]
    fn megahertz_text_is_exact_integer_arithmetic(
        whole in 100u32..=530,
        fraction in 0u32..1_000_000,
        digits in 0usize..=6,
    ) {
        let scale = 10u32.pow(u32::try_from(6 - digits).map_err(to_test_err)?);
        let fraction = fraction / scale;
        let text = if digits == 0 {
            whole.to_string()
        } else {
            format!("{whole}.{fraction:0digits$}")
        };
        let hz = whole * 1_000_000 + fraction * scale;
        prop_assert_eq!(Frequency::from_mhz_str(&text).ok(), Frequency::new(hz).ok());
    }

    #[test]
    fn transmit_wire_field_selects_the_range_that_contains_it(transmit in arb_transmit()) {
        let wire = transmit.to_wire_string();
        prop_assert_eq!(wire.len(), WIRE_DIGITS);
        prop_assert_eq!(TransmitSetting::from_wire_str(&wire).map_err(to_test_err)?, transmit);
    }

    #[test]
    fn step_wire_digit_round_trips(step in arb_step()) {
        let text = step.wire_char().to_string();
        prop_assert_eq!(StepSize::from_wire_str(&text).map_err(to_test_err)?, step);
        prop_assert_eq!(StepSize::try_from(step.as_raw()).map_err(to_test_err)?, step);
    }

    #[test]
    fn a_rounded_frequency_is_on_the_raster_and_stays_there(
        frequency in arb_frequency(),
        step in arb_step(),
    ) {
        let tuned = frequency.rounded_to(step);
        prop_assert!(tuned.is_aligned_to(step), "{tuned} with {step}");
        prop_assert_eq!(tuned.rounded_to(step), tuned);
        prop_assert!(tuned.as_hz().abs_diff(frequency.as_hz()) < step.as_hz() + 10);
        prop_assert_eq!(frequency.is_aligned_to(step), tuned == frequency);
    }

    #[test]
    fn a_tuning_becomes_records_that_the_commands_carry(tuning in arb_tuning()) {
        let record = CatChannelRecord::from(tuning);
        prop_assert_eq!(record.receive_frequency, tuning.frequency);
        prop_assert!(tuning.step.is_none_or(|step| step == record.receive_step));
        let reply = Response::from_bytes(format!("FO 1,{}", record.to_wire_fields()).as_bytes());
        let read = Response::ChannelRecord { band: Band::B, record };
        prop_assert_eq!(reply.map_err(to_test_err)?, read);

        let stored = CatMemoryChannelRecord::from(tuning);
        prop_assert_eq!(stored.split(), matches!(tuning.transmit, ChannelTransmit::Split(_)));
        let reply = Response::from_bytes(format!("ME 021,{}", stored.to_wire_fields()).as_bytes());
        let channel = MemoryChannelAddress::regular(21).map_err(to_test_err)?.into();
        let read = Response::MemoryChannel { channel, record: stored };
        prop_assert_eq!(reply.map_err(to_test_err)?, read);
    }

    #[test]
    fn stored_channel_record_round_trips(channel in arb_stored_channel()) {
        let bytes = channel.to_bytes();
        let decoded = StoredChannel::from_bytes(&bytes).map_err(to_test_err)?;
        prop_assert_eq!(&decoded, &channel);
        prop_assert_eq!(decoded.to_bytes(), bytes);
    }

    #[test]
    fn any_decodable_channel_record_re_encodes_to_the_same_bytes(
        bytes in vec(any::<u8>(), 40),
    ) {
        let bytes = <[u8; 40]>::try_from(bytes).map_err(to_test_err)?;
        if let Ok(channel) = StoredChannel::from_bytes(&bytes) {
            prop_assert_eq!(channel.to_bytes(), bytes);
        }
    }

    #[test]
    fn any_decodable_flag_record_re_encodes_to_the_same_bytes(bytes in any::<[u8; 4]>()) {
        if let Ok(flag) = StoredChannelFlag::from_bytes(bytes) {
            prop_assert_eq!(flag.to_bytes(), bytes);
        }
    }

    #[test]
    fn setter_echo_parses_to_the_command_values((command, expected) in arb_setter_echo()) {
        let response = Response::from_bytes(&command.encode()).map_err(to_test_err)?;
        prop_assert!(
            command.correlates(&response),
            "{command:?} must correlate with {response:?}"
        );
        prop_assert_eq!(response, expected);
    }

    #[test]
    fn dstar_callsign_echo_carries_the_entry_verbatim(entry in arb_dstar_entry()) {
        let command = Command::SetDstarCallsign {
            entry: entry.clone(),
        };
        let response = Response::from_bytes(&command.encode()).map_err(to_test_err)?;
        prop_assert_eq!(response, Response::DstarCallsign(entry));
    }

    #[test]
    fn dstar_callsign_entry_rejects_the_field_separator(
        slot in arb_dstar_slot(),
        callsign in "[ -~]{0,3},[ -~]{0,3}",
        memo in "[ -~]{0,1},[ -~]{0,1}",
    ) {
        prop_assert!(DstarCallsignEntry::new(slot, DstarCallsignText { callsign: callsign.as_str().into(), memo: "".into() }).is_err(), "{callsign:?}");
        prop_assert!(DstarCallsignEntry::new(slot, DstarCallsignText { callsign: "".into(), memo: memo.as_str().into() }).is_err(), "{memo:?}");
    }

    #[test]
    fn aprs_callsign_grammar_is_accepted_verbatim(text in "[A-Z0-9]{1,6}(-([1-9]|1[0-5]))?") {
        let callsign = AprsCallsign::new(&text).map_err(to_test_err)?;
        prop_assert_eq!(callsign.as_str(), text.as_str());
    }

    #[test]
    fn aprs_callsign_outside_the_grammar_is_rejected(
        text in prop_oneof![
            "[A-Z0-9]{7,9}",
            "[a-z][A-Z0-9]{0,5}",
            "[A-Z0-9]{1,6}-(0|1[6-9]|[2-9][0-9])",
            "[A-Z0-9]{1,6}-",
        ],
    ) {
        prop_assert!(AprsCallsign::new(&text).is_err(), "{text:?}");
    }

    #[test]
    fn a_channel_name_is_filled_with_nul(text in "[ -~]{0,16}") {
        let name = ChannelName::new(&text).map_err(to_test_err)?;
        prop_assert_eq!(name.text(), text.as_str());
        let field = name.as_bytes();
        prop_assert_eq!(field.len(), CHANNEL_NAME_SIZE);
        let (prefix, padding) = field.split_at(text.len());
        prop_assert_eq!(prefix, text.as_bytes());
        prop_assert!(padding.iter().all(|&byte| byte == 0));
    }

    #[test]
    fn a_channel_name_outside_the_field_is_rejected(
        text in prop_oneof!["[ -~]{17,32}", "[ -~]{0,15}[\\x00-\\x1f\\x7f][ -~]{0,15}"],
    ) {
        prop_assert!(ChannelName::new(&text).is_err(), "{text:?}");
    }

    #[test]
    fn a_stored_channel_name_keeps_its_bytes(bytes in any::<[u8; CHANNEL_NAME_SIZE]>()) {
        let name = ChannelName::from_bytes(bytes);
        prop_assert_eq!(name.as_bytes(), &bytes);
        if let Ok(typed) = ChannelName::new(&name.text()) {
            prop_assert_eq!(typed.text(), name.text());
        }
    }

    #[test]
    fn page_is_valid_exactly_inside_the_image(
        address in 0u32..IMAGE_LENGTH_U32,
        len in 0usize..=512,
    ) {
        let start = Address::new(address).map_err(to_test_err)?;
        let inside = (1..=256).contains(&len)
            && usize::try_from(address).map_err(to_test_err)? + len <= IMAGE_LENGTH;
        prop_assert_eq!(Page::new(start, len).is_ok(), inside);
    }

    #[test]
    fn address_region_and_profile_bounds_hold(
        address in any::<u32>(),
        start in any::<u32>(),
        end in any::<u32>(),
        profile in any::<u8>(),
    ) {
        prop_assert_eq!(Address::new(address).is_ok(), address < IMAGE_LENGTH_U32);
        prop_assert_eq!(
            Region::new(start, end).is_ok(),
            start < end && end <= IMAGE_LENGTH_U32
        );
        prop_assert_eq!(Profile::try_from(profile).is_ok(), profile < 6);
    }

    #[test]
    fn a_d750_file_keeps_every_byte(
        header in vec(any::<u8>(), D750Header::SIZE),
        program in any::<bool>(),
        seed in any::<u8>(),
    ) {
        let (layout, signature) = if program {
            (D750Layout::Program, b"MCP-D750".as_slice())
        } else {
            (D750Layout::Radio, b"TM-D750".as_slice())
        };
        let mut header: [u8; D750Header::SIZE] = header.try_into().map_err(to_test_err)?;
        for (offset, field) in [(0, signature), (16, b"TM-D750".as_slice()), (32, &[0])] {
            for (place, byte) in header.iter_mut().skip(offset).zip(field) {
                *place = *byte;
            }
        }
        let mut bytes = header.to_vec();
        bytes.extend((0..layout.image_size()).map(|address| {
            seed.wrapping_add(u8::try_from(address % 251).unwrap_or_default())
        }));
        let file = D750File::from_bytes(&bytes).map_err(to_test_err)?;
        prop_assert_eq!(file.layout(), layout);
        prop_assert_eq!(file.header().as_bytes(), &header);
        prop_assert!(file.to_bytes() == bytes, "{layout:?}: another byte");
    }

    #[test]
    fn repeater_text_round_trips_through_its_stored_form(text in arb_repeater_text()) {
        let stored = RepeaterName::new(&text).map_err(to_test_err)?;
        let decoded = RepeaterName::from_bytes(*stored.as_bytes()).map_err(to_test_err)?;
        prop_assert_eq!(decoded.to_string(), text);
    }

    #[test]
    fn stored_repeater_text_decodes_only_to_text_that_re_encodes_exactly(
        stored in arb_stored_repeater_text(),
    ) {
        if let Ok(text) = RepeaterName::from_bytes(stored) {
            let encoded = RepeaterName::new(&text.to_string()).map_err(to_test_err)?;
            prop_assert_eq!(encoded.as_bytes(), &stored);
        }
    }
}
