//! Channel fields shared by preview and apply.

use clap::Args;
use kenwood_tmd750::memory::{ChannelEdit, MemoryGroup};
use kenwood_tmd750::types::{
    ChannelName, ChannelRepeater, ChannelTone, ChannelTransmit, DcsCode, DigitalCode,
    DigitalSquelch, Frequency, OffsetFrequency, OperatingMode, StepSize, StoredCallsign, ToneCode,
    UrCallsign,
};

use crate::cat::{parse_step, parse_switch};
use crate::{CommandError, parse_selectable_mode};

/// Changes for one --edit or --store destination.
#[derive(Debug, Default, PartialEq, Eq, Args)]
#[command(next_line_help = true)]
pub(super) struct Fields {
    /// Receive frequency in MHz, with up to six decimal places.
    #[arg(long, value_name = "MHZ", value_parser = Frequency::from_mhz_str)]
    frequency: Option<Frequency>,
    /// FM, NFM, AM, DV or DR. DR needs a repeater.
    #[arg(long, value_parser = mode)]
    mode: Option<OperatingMode>,
    /// Signed offset in MHz, for example --offset=-0.600 or --offset=+5. Use 0 for
    /// simplex.
    #[arg(long, value_name = "MHZ", value_parser = offset, allow_negative_numbers = true, conflicts_with = "split")]
    offset: Option<ChannelTransmit>,
    /// Independent transmit frequency in MHz.
    #[arg(long, value_name = "MHZ", value_parser = Frequency::from_mhz_str)]
    split: Option<Frequency>,
    /// Receive step in kHz.
    #[arg(long, value_name = "KHZ", value_parser = parse_step)]
    step: Option<StepSize>,
    /// Transmit step in kHz for split operation.
    #[arg(long, value_name = "KHZ", value_parser = parse_step)]
    tx_step: Option<StepSize>,
    /// Turn reverse on or off, as the key REV does: the receive and transmit
    /// frequencies change places. --frequency and --offset of the same edit are
    /// those without reverse. A split channel has no reverse.
    #[arg(long, value_name = "on|off", value_parser = parse_switch)]
    reverse: Option<bool>,
    /// Send a tone in Hz, such as 88.5, or turn analog signaling off.
    #[arg(long, value_name = "HZ|off", value_parser = tone, group = "signaling")]
    tone: Option<ChannelTone>,
    /// Send and require this CTCSS tone in Hz.
    #[arg(long, value_name = "HZ", value_parser = hertz, group = "signaling")]
    ctcss: Option<ToneCode>,
    /// Send and require a DCS code, such as 023.
    #[arg(long, value_name = "CODE", value_parser = dcs, group = "signaling")]
    dcs: Option<DcsCode>,
    /// Cross tone, for example D023/off, 88.5/D023, D023/100.0 or 88.5/100.0.
    #[arg(long, value_name = "SEND/RECEIVE", value_parser = cross, group = "signaling")]
    cross: Option<ChannelTone>,
    /// D-STAR destination, up to eight characters.
    #[arg(long, value_name = "CALL", value_parser = UrCallsign::new)]
    urcall: Option<UrCallsign>,
    /// D-STAR repeater with its module (RPT1), such as "N0CALL B", or direct for
    /// none.
    #[arg(long, value_name = "CALL|direct", value_parser = callsign)]
    repeater: Option<StoredCallsign>,
    /// Gateway of the repeater (RPT2), such as "N0CALL G", for a reflector or a
    /// repeater elsewhere.
    #[arg(long, value_name = "CALL", value_parser = callsign, requires = "repeater")]
    gateway: Option<StoredCallsign>,
    /// Another repeater of the same zone (RPT2), which sends what the first one
    /// receives.
    #[arg(long, value_name = "CALL", value_parser = callsign, requires = "repeater", conflicts_with = "gateway")]
    other_repeater: Option<StoredCallsign>,
    /// D-STAR squelch (Menu 620).
    #[arg(long, value_name = "off|code|callsign", value_parser = squelch)]
    digital_squelch: Option<DigitalSquelch>,
    /// Code for D-STAR code squelch, 0 to 99 (Menu 621).
    #[arg(long, value_name = "CODE", value_parser = digital_code)]
    digital_code: Option<DigitalCode>,
    /// Skip channel 000 to 999 during a scan.
    #[arg(long, value_name = "on|off", value_parser = parse_switch)]
    lockout: Option<bool>,
    /// At most 16 characters.
    #[arg(long, value_parser = ChannelName::new, conflicts_with = "clear_name")]
    name: Option<ChannelName>,
    /// Remove the channel name.
    #[arg(long)]
    clear_name: bool,
    /// Memory group, 0 to 29, for channels 000 to 999.
    #[arg(long, value_parser = group)]
    group: Option<MemoryGroup>,
}

impl Fields {
    /// The edit without a source. Fails for a gateway or another repeater next to
    /// `--repeater direct`.
    pub(super) fn edit(&self) -> Result<ChannelEdit, CommandError> {
        Ok(ChannelEdit {
            source: None,
            frequency: self.frequency,
            mode: self.mode,
            transmit: self
                .offset
                .or_else(|| self.split.map(ChannelTransmit::Split)),
            receive_step: self.step,
            transmit_step: self.tx_step,
            reverse: self.reverse,
            tone: self
                .tone
                .or_else(|| self.ctcss.map(ChannelTone::Ctcss))
                .or_else(|| self.dcs.map(ChannelTone::Dcs))
                .or(self.cross),
            ur_call: self.urcall.clone(),
            repeater: self.repeaters()?,
            digital_squelch: self.digital_squelch,
            digital_code: self.digital_code,
            scan_lockout: self.lockout,
            name: self
                .name
                .or_else(|| self.clear_name.then_some(ChannelName::EMPTY)),
            group: self.group,
        })
    }

    fn repeaters(&self) -> Result<Option<ChannelRepeater>, CommandError> {
        let Some(repeater) = self.repeater else {
            return Ok(None);
        };
        let direct = repeater == StoredCallsign::DIRECT;
        Ok(Some(match (self.gateway, self.other_repeater) {
            (None, None) if direct => ChannelRepeater::Direct,
            _ if direct => {
                return Err(CommandError(
                    "--repeater direct takes no gateway and no other repeater".to_owned(),
                ));
            }
            (Some(gateway), _) => ChannelRepeater::Gateway { repeater, gateway },
            (None, Some(other)) => ChannelRepeater::IntraZone { repeater, other },
            (None, None) => ChannelRepeater::Repeater(repeater),
        }))
    }
}

fn mode(text: &str) -> Result<OperatingMode, CommandError> {
    match text.to_ascii_lowercase().as_str() {
        "dr" => Ok(OperatingMode::Dr),
        text => parse_selectable_mode(text).map(OperatingMode::from),
    }
}

/// A D-STAR callsign with its module in the eighth place, or `DIRECT`. One
/// space before the module is enough, so `N0CALL B` and `N0CALL  B` are the
/// same.
fn callsign(text: &str) -> Result<StoredCallsign, CommandError> {
    let text = text.trim().to_ascii_uppercase();
    let padded = match text.rsplit_once(' ') {
        Some((call, module)) if module.len() == 1 => format!("{:<7}{module}", call.trim_end()),
        _ => text,
    };
    StoredCallsign::new(&padded).map_err(|error| CommandError(error.to_string()))
}

fn offset(text: &str) -> Result<ChannelTransmit, CommandError> {
    let amount = OffsetFrequency::from_mhz_str(text.strip_prefix(['+', '-']).unwrap_or(text))
        .map_err(|error| CommandError(error.to_string()))?;
    Ok(if amount.as_hz() == 0 {
        ChannelTransmit::Simplex
    } else if text.starts_with('-') {
        ChannelTransmit::Minus(amount)
    } else {
        ChannelTransmit::Plus(amount)
    })
}

fn hertz(text: &str) -> Result<ToneCode, CommandError> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, "0"));
    let invalid = || CommandError(format!("expected a radio tone in Hz, got {text:?}"));
    if fraction.len() != 1 || !whole.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let tenth = fraction.parse::<u16>().map_err(|_| invalid())?;
    whole
        .parse::<u16>()
        .ok()
        .and_then(|hz| hz.checked_mul(10))
        .and_then(|hz| hz.checked_add(tenth))
        .and_then(ToneCode::from_decihertz)
        .ok_or_else(invalid)
}

fn tone(text: &str) -> Result<ChannelTone, CommandError> {
    if text == "off" {
        Ok(ChannelTone::Off)
    } else {
        hertz(text).map(ChannelTone::Tone)
    }
}

fn dcs(text: &str) -> Result<DcsCode, CommandError> {
    text.parse()
        .ok()
        .and_then(DcsCode::from_code)
        .ok_or_else(|| CommandError(format!("unknown DCS code {text:?}")))
}

fn cross(text: &str) -> Result<ChannelTone, CommandError> {
    let (send, receive) = text
        .split_once('/')
        .ok_or_else(|| CommandError("use SEND/RECEIVE, for example 88.5/D023".to_owned()))?;
    match (send.strip_prefix('D'), receive.strip_prefix('D')) {
        (Some(code), None) if receive == "off" => Ok(ChannelTone::DcsOff(dcs(code)?)),
        (Some(code), None) => Ok(ChannelTone::DcsCtcss(dcs(code)?, hertz(receive)?)),
        (None, Some(code)) => Ok(ChannelTone::ToneDcs(hertz(send)?, dcs(code)?)),
        (None, None) => Ok(ChannelTone::ToneCtcss(hertz(send)?, hertz(receive)?)),
        (Some(_), Some(_)) => Err(CommandError(
            "use --dcs for DCS in both directions".to_owned(),
        )),
    }
}

fn squelch(text: &str) -> Result<DigitalSquelch, CommandError> {
    match text {
        "off" => Ok(DigitalSquelch::Off),
        "code" => Ok(DigitalSquelch::Code),
        "callsign" => Ok(DigitalSquelch::Callsign),
        _ => Err(CommandError("choose off, code or callsign".to_owned())),
    }
}

fn digital_code(text: &str) -> Result<DigitalCode, CommandError> {
    text.parse()
        .ok()
        .and_then(|code| DigitalCode::new(code).ok())
        .ok_or_else(|| CommandError("digital code must be 0 to 99".to_owned()))
}

fn group(text: &str) -> Result<MemoryGroup, CommandError> {
    text.parse()
        .ok()
        .and_then(|index| MemoryGroup::new(index).ok())
        .ok_or_else(|| CommandError("memory group must be 0 to 29".to_owned()))
}
