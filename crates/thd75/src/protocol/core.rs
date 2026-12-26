//! Answers to the commands for frequency, power and band: `BC`, `FO`, `FQ`,
//! `FR`, `FV`, `ID`, `PC`, `PS` and `VM`.

use crate::error::ProtocolError;
use crate::types::channel::{
    CatChannelRecord, ChannelCodeUnidentifiedBits, CrossToneField, FineStep,
};
use crate::types::dstar::{DigitalSquelchCode, DigitalSquelchType, DstarCallsign};
use crate::types::frequency::Frequency;
use crate::types::mode::{ChannelMode, PowerLevel, ShiftDirection, StepSize};
use crate::types::radio_params::TuningMode;
use crate::types::tone::{CtcssCode, DcsCode, ToneCode, ToneMode};
use crate::types::{Band, FirmwareIdentity, RadioModel};

use super::Response;
use super::fields::{
    boolean, decimal_u8, fixed_decimal_u8, split_exact, upper_hex_nibble, zero_padded_decimal_u8,
};

/// Number of values in the answer to `FO`: the band and the settings.
const FO_FIELD_COUNT: usize = 21;

/// Number of settings in the answers to `FO` and `ME`.
pub(crate) const CHANNEL_FIELD_COUNT: usize = 20;

/// Reads an answer to one of these commands, `None` for any other.
pub(crate) fn parse_core(mnemonic: &str, payload: &str) -> Option<Result<Response, ProtocolError>> {
    match mnemonic {
        "ID" => Some(parse_radio_id(payload)),
        "FV" => Some(parse_firmware_version(payload)),
        "PS" => Some(boolean(payload, "PS", "value").map(|on| Response::PowerStatus { on })),
        "PC" => Some(parse_pc(payload)),
        "BC" => Some(parse_bc(payload)),
        "VM" => Some(parse_vm(payload)),
        "FR" => Some(boolean(payload, "FR", "value").map(|enabled| Response::FmRadio { enabled })),
        "FO" => Some(parse_fo(payload)),
        "FQ" => Some(parse_fq(payload)),
        _ => None,
    }
}

/// `ID`: the name of the model.
fn parse_radio_id(payload: &str) -> Result<Response, ProtocolError> {
    RadioModel::try_from(payload)
        .map(|model| Response::RadioId { model })
        .map_err(|error| ProtocolError::FieldParse {
            command: "ID".to_owned(),
            field: "model".to_owned(),
            detail: error.to_string(),
        })
}

/// `FV`: the version.
fn parse_firmware_version(payload: &str) -> Result<Response, ProtocolError> {
    FirmwareIdentity::new(payload)
        .map(|version| Response::FirmwareVersion { version })
        .map_err(|error| ProtocolError::FieldParse {
            command: "FV".to_owned(),
            field: "version".to_owned(),
            detail: error.to_string(),
        })
}

/// `PC`: band and level.
fn parse_pc(payload: &str) -> Result<Response, ProtocolError> {
    let [band_str, level_str] = split_exact::<2>(payload, "PC")?;
    let band_val = decimal_u8(band_str, "PC", "band")?;
    let band = Band::try_from(band_val).map_err(|e| ProtocolError::FieldParse {
        command: "PC".to_owned(),
        field: "band".to_owned(),
        detail: e.to_string(),
    })?;
    let level_val = decimal_u8(level_str, "PC", "level")?;
    let level = PowerLevel::try_from(level_val).map_err(|e| ProtocolError::FieldParse {
        command: "PC".to_owned(),
        field: "level".to_owned(),
        detail: e.to_string(),
    })?;
    Ok(Response::PowerLevel { band, level })
}

/// `VM`: band and mode, 0 VFO, 1 memory, 2 call, 3 D-STAR repeater.
fn parse_vm(payload: &str) -> Result<Response, ProtocolError> {
    let [band_str, mode_str] = split_exact::<2>(payload, "VM")?;
    let band_val = decimal_u8(band_str, "VM", "band")?;
    let band = Band::try_from(band_val).map_err(|e| ProtocolError::FieldParse {
        command: "VM".to_owned(),
        field: "band".to_owned(),
        detail: e.to_string(),
    })?;
    let mode_raw = decimal_u8(mode_str, "VM", "mode")?;
    let mode = TuningMode::try_from(mode_raw).map_err(|e| ProtocolError::FieldParse {
        command: "VM".to_owned(),
        field: "mode".to_owned(),
        detail: e.to_string(),
    })?;
    Ok(Response::TuningMode { band, mode })
}

/// `BC`: the band.
fn parse_bc(payload: &str) -> Result<Response, ProtocolError> {
    let band_val = decimal_u8(payload, "BC", "band")?;
    let band = Band::try_from(band_val).map_err(|e| ProtocolError::FieldParse {
        command: "BC".to_owned(),
        field: "band".to_owned(),
        detail: e.to_string(),
    })?;
    Ok(Response::Band { band })
}

/// Reads the 20 settings that the answers to `FO` and `ME` have in common.
/// `cmd` stands in the errors.
///
/// | Value | Setting | Form |
/// |---|---|---|
/// | 0 | receive frequency in Hz | 10 digits |
/// | 1 | repeater offset or transmit frequency in Hz | 10 digits |
/// | 2 | tuning step for receiving | `0` to `B` |
/// | 3 | tuning step for transmitting; `0` in a regular channel | `0` to `B` |
/// | 4 | mode, a [`ChannelMode`] | 1 digit |
/// | 5 | fine tuning | 0 or 1 |
/// | 6 | step of fine tuning | 1 digit |
/// | 7 to 10 | tone, CTCSS, DCS, cross tone: at most one is 1 | 0 or 1 |
/// | 11 | reverse | 0 or 1 |
/// | 12 | direction of the offset: 0 none, 1 plus, 2 minus, 3 minus 7.6 MHz | 1 digit |
/// | 13 | tone | 2 digits |
/// | 14 | CTCSS tone, with 2 unknown bits above it | 2 or 3 digits |
/// | 15 | DCS code, with an unknown bit above it | 3 digits |
/// | 16 | cross-tone type, with 2 unknown bits above it | `0` to `F` |
/// | 17 | URCALL | text, can be empty |
/// | 18 | type of digital squelch: 0 off, 1 code, 2 callsign | 1 digit |
/// | 19 | code of the digital squelch, with an unknown bit above it | 2 or 3 digits |
///
/// A channel in the memory holds the same values, see
/// [`types::channel`](crate::types::channel).
#[expect(
    clippy::too_many_lines,
    clippy::similar_names,
    reason = "Parser for the 20-field FO/ME CAT channel record. The single-function layout \
              mirrors the wire format 1:1 so the bit/field correspondence is visible in one \
              place; splitting it would fragment the protocol decoding across helpers and \
              obscure the mapping between wire field index and channel struct field. \
              `tone_code`/`ctcss_code`/`dtcs_code` share prefixes because they are the \
              established names of three distinct wire fields."
)]
pub(crate) fn parse_channel_fields(
    fields: &[&str],
    cmd: &str,
) -> Result<CatChannelRecord, ProtocolError> {
    let &[
        f_rx_freq,
        f_tx_offset,
        f_step,
        f_tx_step,
        f_mode,
        f_fine_tuning,
        f_fine_step,
        f_tone_en,
        f_ctcss_en,
        f_dcs_en,
        f_cross_tone,
        f_reverse,
        f_shift,
        f_tone_code,
        f_ctcss_code,
        f_dcs_code,
        f_cross_tone_type,
        f_urcall,
        f_digital_squelch,
        f_digital_code,
    ] = <&[&str; CHANNEL_FIELD_COUNT]>::try_from(fields).map_err(|_| {
        ProtocolError::FieldCount {
            command: cmd.to_owned(),
            expected: CHANNEL_FIELD_COUNT,
            actual: fields.len(),
        }
    })?;

    let rx_frequency = Frequency::from_wire_field(f_rx_freq, cmd, "rx_frequency")?;
    let tx_offset = Frequency::from_wire_field(f_tx_offset, cmd, "tx_offset")?;
    let step_val = upper_hex_nibble(f_step, cmd, "step_size")?;
    let step_size = StepSize::try_from(step_val).map_err(|e| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "step_size".to_owned(),
        detail: e.to_string(),
    })?;

    let tx_step_raw = upper_hex_nibble(f_tx_step, cmd, "tx_step")?;
    let tx_step_size = StepSize::try_from(tx_step_raw).map_err(|e| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "tx_step".to_owned(),
        detail: e.to_string(),
    })?;
    let mode_val = fixed_decimal_u8::<1>(f_mode, cmd, "mode")?;
    let mode = ChannelMode::try_from(mode_val).map_err(|e| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "mode".to_owned(),
        detail: e.to_string(),
    })?;
    let fine_tuning = boolean(f_fine_tuning, cmd, "fine_tuning")?;
    let fine_step_raw = fixed_decimal_u8::<1>(f_fine_step, cmd, "fine_step")?;
    let fine_step = FineStep::try_from(fine_step_raw).map_err(|e| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "fine_step".to_owned(),
        detail: e.to_string(),
    })?;
    // The memory has the four as one number.
    let tone_enable = boolean(f_tone_en, cmd, "tone_enable")?;
    let ctcss_enable = boolean(f_ctcss_en, cmd, "ctcss_enable")?;
    let dcs_enable = boolean(f_dcs_en, cmd, "dcs_enable")?;
    let cross_tone = boolean(f_cross_tone, cmd, "cross_tone")?;
    let tone_mode_raw = (u8::from(tone_enable) << 3)
        | (u8::from(ctcss_enable) << 2)
        | (u8::from(dcs_enable) << 1)
        | u8::from(cross_tone);
    let tone_mode =
        ToneMode::try_from(tone_mode_raw).map_err(|error| ProtocolError::FieldParse {
            command: cmd.to_owned(),
            field: "tone_mode".to_owned(),
            detail: error.to_string(),
        })?;

    let reverse = boolean(f_reverse, cmd, "reverse")?;
    let shift_val = fixed_decimal_u8::<1>(f_shift, cmd, "shift")?;
    let shift = ShiftDirection::try_from(shift_val).map_err(|e| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "shift".to_owned(),
        detail: e.to_string(),
    })?;

    let tone_val = fixed_decimal_u8::<2>(f_tone_code, cmd, "tone_code")?;
    let tone_code = ToneCode::new(tone_val).map_err(|e| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "tone_code".to_owned(),
        detail: e.to_string(),
    })?;

    let ctcss_wire = zero_padded_decimal_u8::<2>(f_ctcss_code, cmd, "ctcss_code")?;
    let ctcss_code = CtcssCode::new(ctcss_wire & 0x3F).map_err(|e| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "ctcss_code".to_owned(),
        detail: e.to_string(),
    })?;

    let dcs_wire = zero_padded_decimal_u8::<3>(f_dcs_code, cmd, "dcs_code")?;
    let dcs_code = DcsCode::new(dcs_wire & 0x7F).map_err(|e| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "dcs_code".to_owned(),
        detail: e.to_string(),
    })?;

    let cross_tone_raw = upper_hex_nibble(f_cross_tone_type, cmd, "cross_tone_type")?;
    let cross_tone =
        CrossToneField::new(cross_tone_raw).map_err(|e| ProtocolError::FieldParse {
            command: cmd.to_owned(),
            field: "cross_tone_field".to_owned(),
            detail: e.to_string(),
        })?;

    let ur_call = DstarCallsign::new(f_urcall).map_err(|e| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "urcall".to_owned(),
        detail: e.to_string(),
    })?;

    let ds_val = fixed_decimal_u8::<1>(f_digital_squelch, cmd, "digital_squelch")?;
    let digital_squelch =
        DigitalSquelchType::try_from(ds_val).map_err(|e| ProtocolError::FieldParse {
            command: cmd.to_owned(),
            field: "digital_squelch".to_owned(),
            detail: e.to_string(),
        })?;

    let digital_squelch_wire = zero_padded_decimal_u8::<2>(f_digital_code, cmd, "digital_code")?;
    let digital_squelch_code =
        DigitalSquelchCode::new(digital_squelch_wire & 0x7F).map_err(|e| {
            ProtocolError::FieldParse {
                command: cmd.to_owned(),
                field: "digital_code".to_owned(),
                detail: e.to_string(),
            }
        })?;
    let unidentified_code_bits = ChannelCodeUnidentifiedBits::new(
        ctcss_wire >> 6,
        dcs_wire & 0x80 != 0,
        digital_squelch_wire & 0x80 != 0,
    )
    .map_err(|error| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "unidentified_code_bits".to_owned(),
        detail: error.to_string(),
    })?;

    Ok(CatChannelRecord {
        receive_frequency: rx_frequency,
        transmit_offset_or_frequency: tx_offset,
        receive_step: step_size,
        transmit_step: tx_step_size,
        mode,
        fine_tuning,
        fine_step,
        tone_mode,
        reverse,
        shift,
        tone_code,
        ctcss_code,
        dcs_code,
        cross_tone,
        ur_call,
        digital_squelch,
        digital_squelch_code,
        unidentified_code_bits,
    })
}

/// `FQ`: band and frequency.
fn parse_fq(payload: &str) -> Result<Response, ProtocolError> {
    let [band_str, freq_str] = split_exact::<2>(payload, "FQ")?;
    let band_val = decimal_u8(band_str, "FQ", "band")?;
    let band = Band::try_from(band_val).map_err(|e| ProtocolError::FieldParse {
        command: "FQ".to_owned(),
        field: "band".to_owned(),
        detail: e.to_string(),
    })?;
    let frequency = Frequency::from_wire_field(freq_str, "FQ", "frequency")?;
    Ok(Response::Frequency { band, frequency })
}

/// `FO`: band and the 20 settings of [`parse_channel_fields`].
fn parse_fo(payload: &str) -> Result<Response, ProtocolError> {
    let cmd = "FO";
    let fields = split_exact::<FO_FIELD_COUNT>(payload, cmd)?;
    let band_str = fields[0];

    let band_val = decimal_u8(band_str, cmd, "band")?;
    let band = Band::try_from(band_val).map_err(|e| ProtocolError::FieldParse {
        command: cmd.to_owned(),
        field: "band".to_owned(),
        detail: e.to_string(),
    })?;

    let channel = parse_channel_fields(&fields[1..], cmd)?;

    Ok(Response::FrequencyFull { band, channel })
}
