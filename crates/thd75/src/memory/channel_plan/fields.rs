//! Settings of channels as `key=value` words, for a command line.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use super::{ChannelDraft, ChannelPlan, ChannelPlanError, MemoryError, MemoryImage};
use crate::error::ValidationError;
use crate::memory::repeaterbook::AccessTone;
use crate::types::{
    ChannelDisplayName, ChannelMode, CrossToneType, CtcssCode, DcsCode, DigitalSquelchCode,
    DigitalSquelchType, DstarCallsign, FineStep, Frequency, MemoryChannelBand, MemoryGroup,
    RegularChannel, ShiftDirection, StepSize, ToneCode, ToneMode,
};

const SWITCH: [(&str, bool); 2] = [("on", true), ("off", false)];

const BANDS: [(&str, MemoryChannelBand); 4] = [
    ("vhf", MemoryChannelBand::Vhf),
    ("220", MemoryChannelBand::Band220),
    ("uhf", MemoryChannelBand::Uhf),
    ("50", MemoryChannelBand::Band50MHz),
];

const SHIFTS: [(&str, ShiftDirection); 4] = [
    ("simplex", ShiftDirection::Simplex),
    ("plus", ShiftDirection::Plus),
    ("minus", ShiftDirection::Minus),
    ("minus7.6", ShiftDirection::Minus7Point6MHz),
];

const SIGNALING: [(&str, ToneMode); 5] = [
    ("off", ToneMode::Off),
    ("tone", ToneMode::Tone),
    ("ctcss", ToneMode::Ctcss),
    ("dcs", ToneMode::Dcs),
    ("cross", ToneMode::CrossTone),
];

const CROSS_TONES: [(&str, CrossToneType); 4] = [
    ("d/o", CrossToneType::DcsOff),
    ("t/d", CrossToneType::ToneDcs),
    ("d/c", CrossToneType::DcsCtcss),
    ("t/c", CrossToneType::ToneCtcss),
];

const DIGITAL_SQUELCHES: [(&str, DigitalSquelchType); 3] = [
    ("off", DigitalSquelchType::Off),
    ("code", DigitalSquelchType::CodeSquelch),
    ("call", DigitalSquelchType::CallsignSquelch),
];

/// The key of a `key=value` word that sets one thing in a channel.
///
/// [`accepts`](Self::accepts) gives the values as a text, for a help or an
/// error message. Keys and fixed values such as `on` may be in upper or lower
/// case. Frequencies and steps are whole hertz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChannelKey {
    /// `name`: up to 16 ASCII characters. `%20` stands for a space, `%25` for a
    /// percent sign.
    Name,
    /// `group`: 0 to 29.
    Group,
    /// `lockout`: whether scans skip the channel, `on` or `off`.
    Lockout,
    /// `band`: the frequency range of `hz`: `vhf`, `220`, `uhf` or `50`. A new
    /// channel needs it.
    Band,
    /// `hz`: the receive frequency. A new channel needs it.
    Hz,
    /// `mode`: `FM`, `DV`, `AM`, `LSB`, `USB`, `CW`, `NFM`, `DR` or `WFM`.
    Mode,
    /// `rx-step`: the tuning step on receive, a [`StepSize`] such as `12500`.
    RxStep,
    /// `tx-step`: the tuning step on transmit, as `rx-step`.
    TxStep,
    /// `fine`: fine tuning, `on` or `off`.
    Fine,
    /// `fine-step`: the step of fine tuning: `20`, `100`, `500` or `1000`.
    FineStep,
    /// `reverse`: whether receive and transmit frequency change places, `on` or
    /// `off`. Beside it, `hz`, `shift`, `offset` and `tx` describe the channel
    /// without reverse, so the same words always give the same channel. An odd
    /// split has no reverse.
    Reverse,
    /// `shift`: the direction of the repeater offset: `simplex`, `plus`, `minus` or
    /// `minus7.6`.
    Shift,
    /// `offset`: the repeater offset. It ends an odd split.
    Offset,
    /// `tx`: an own transmit frequency (odd split), instead of `shift` and
    /// `offset`.
    Tx,
    /// `signaling`: which tone the channel uses: `off`, `tone`, `ctcss`, `dcs` or
    /// `cross`.
    Signaling,
    /// `tone`: the tone to send, `67.0` to `254.1` or `1750` hertz.
    Tone,
    /// `ctcss`: the CTCSS tone, `67.0` to `254.1` hertz.
    Ctcss,
    /// `dcs`: the DCS code, `D023` to `D754`.
    Dcs,
    /// `cross`: what cross tone sends and what it expects: `d/o`, `t/d`, `d/c` or
    /// `t/c`. `d` is the DCS code, `t` the tone, `c` the CTCSS tone and `o`
    /// nothing.
    Cross,
    /// `ur`: the D-STAR destination, up to 8 ASCII characters without a comma.
    /// `%20` stands for a space, `%25` for a percent sign.
    Ur,
    /// `rpt1`: the callsign of the D-STAR repeater, as `ur`.
    Rpt1,
    /// `rpt2`: the callsign of its gateway, as `ur`.
    Rpt2,
    /// `digital`: the digital squelch: `off`, `code` or `call`.
    Digital,
    /// `code`: the code of the digital squelch, 0 to 99.
    Code,
}

impl ChannelKey {
    /// All keys.
    pub const ALL: [Self; 24] = [
        Self::Name,
        Self::Group,
        Self::Lockout,
        Self::Band,
        Self::Hz,
        Self::Mode,
        Self::RxStep,
        Self::TxStep,
        Self::Fine,
        Self::FineStep,
        Self::Reverse,
        Self::Shift,
        Self::Offset,
        Self::Tx,
        Self::Signaling,
        Self::Tone,
        Self::Ctcss,
        Self::Dcs,
        Self::Cross,
        Self::Ur,
        Self::Rpt1,
        Self::Rpt2,
        Self::Digital,
        Self::Code,
    ];

    /// The key, such as `rx-step`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.definition().0
    }

    /// The values that it takes, such as `on or off` or `0 to 29`.
    #[must_use]
    pub const fn accepts(self) -> &'static str {
        self.definition().1
    }

    const fn definition(self) -> (&'static str, &'static str) {
        const SWITCH: &str = "on or off";
        const FREQUENCY: &str = "1 to 4294967294 hertz";
        const STEP: &str = "5000, 6250, 8330, 9000, 10000, 12500, 15000, 20000, 25000, \
                            30000, 50000 or 100000 hertz";
        const CALLSIGN: &str = "up to 8 printable ASCII characters without a comma, \
                                %20 for a space, %25 for %";
        match self {
            Self::Name => (
                "name",
                "up to 16 printable ASCII characters, %20 for a space, %25 for %",
            ),
            Self::Group => ("group", "0 to 29"),
            Self::Lockout => ("lockout", SWITCH),
            Self::Band => ("band", "vhf, 220, uhf or 50"),
            Self::Hz => ("hz", FREQUENCY),
            Self::Mode => ("mode", "FM, DV, AM, LSB, USB, CW, NFM, DR or WFM"),
            Self::RxStep => ("rx-step", STEP),
            Self::TxStep => ("tx-step", STEP),
            Self::Fine => ("fine", SWITCH),
            Self::FineStep => ("fine-step", "20, 100, 500 or 1000 hertz"),
            Self::Reverse => ("reverse", SWITCH),
            Self::Shift => ("shift", "simplex, plus, minus or minus7.6"),
            Self::Offset => ("offset", "0 to 4294967295 hertz"),
            Self::Tx => ("tx", FREQUENCY),
            Self::Signaling => ("signaling", "off, tone, ctcss, dcs or cross"),
            Self::Tone => ("tone", "a CTCSS tone from 67.0 to 254.1 hertz, or 1750"),
            Self::Ctcss => ("ctcss", "a CTCSS tone from 67.0 to 254.1 hertz"),
            Self::Dcs => ("dcs", "a DCS code from D023 to D754"),
            Self::Cross => ("cross", "d/o, t/d, d/c or t/c"),
            Self::Ur => ("ur", CALLSIGN),
            Self::Rpt1 => ("rpt1", CALLSIGN),
            Self::Rpt2 => ("rpt2", CALLSIGN),
            Self::Digital => ("digital", "off, code or call"),
            Self::Code => ("code", "0 to 99"),
        }
    }
}

impl fmt::Display for ChannelKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for ChannelKey {
    type Err = ChannelFieldError;

    /// Reads a key, in upper or lower case.
    ///
    /// # Errors
    ///
    /// [`ChannelFieldError::UnknownKey`] for another text.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|key| text.eq_ignore_ascii_case(key.as_str()))
            .ok_or_else(|| ChannelFieldError::UnknownKey(text.to_owned()))
    }
}

/// Why words are no settings of a channel.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ChannelFieldError {
    /// There is no word.
    #[error("give at least one channel setting as key=value")]
    NoSetting,
    /// A word has no `=`.
    #[error("{0:?} is no channel setting (use key=value)")]
    NoValue(String),
    /// The text before the `=` is no [`ChannelKey`].
    #[error("unknown channel setting {0:?} (use {list})", list = key_list())]
    UnknownKey(String),
    /// Two words have the same key.
    #[error("channel setting {0} appears twice")]
    RepeatedKey(ChannelKey),
    /// The key does not take the text after the `=`.
    #[error("channel setting {key} does not accept {value:?} (use {})", key.accepts())]
    InvalidValue {
        /// The key.
        key: ChannelKey,
        /// The text after the `=`.
        value: String,
    },
    /// There is `tx` beside `shift` or `offset`.
    #[error("channel setting tx replaces shift and offset (use tx, or shift and offset)")]
    TransmitConflict,
}

fn key_list() -> String {
    ChannelKey::ALL.map(ChannelKey::as_str).join(", ")
}

/// Settings of channels from words such as `shift=minus offset=600000`;
/// [`ChannelKey`] lists them.
///
/// [`create`](Self::create) makes a new channel of them, [`edit`](Self::edit)
/// changes them in channels that exist. What no word names stays as it is, so
/// the default changes nothing.
///
/// ```rust
/// use kenwood_thd75::memory::channel_plan::ChannelFields;
/// use kenwood_thd75::types::RegularChannel;
/// # use kenwood_thd75::memory::{ChannelEntry, MemoryImage};
/// # use kenwood_thd75::protocol::programming::TOTAL_SIZE;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
/// # for number in RegularChannel::all() {
/// #     image.channels_mut().set(&ChannelEntry::empty(number))?;
/// # }
/// let number = RegularChannel::new(42)?;
///
/// let fields = ChannelFields::parse(["band=vhf", "hz=145240000", "name=HOME"])?;
/// fields.create(&image, number)?.apply_to_image(&mut image)?;
///
/// let fields = ChannelFields::parse(["shift=minus", "offset=600000"])?;
/// fields.edit(&image, &[number])?.apply_to_image(&mut image)?;
/// assert_eq!(image.channels().name(number)?.as_str(), "HOME");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelFields {
    name: Option<ChannelDisplayName>,
    group: Option<MemoryGroup>,
    lockout: Option<bool>,
    band: Option<MemoryChannelBand>,
    hz: Option<Frequency>,
    mode: Option<ChannelMode>,
    rx_step: Option<StepSize>,
    tx_step: Option<StepSize>,
    fine: Option<bool>,
    fine_step: Option<FineStep>,
    reverse: Option<bool>,
    shift: Option<ShiftDirection>,
    offset: Option<Frequency>,
    tx: Option<Frequency>,
    signaling: Option<ToneMode>,
    tone: Option<ToneCode>,
    ctcss: Option<CtcssCode>,
    dcs: Option<DcsCode>,
    cross: Option<CrossToneType>,
    ur: Option<DstarCallsign>,
    rpt1: Option<DstarCallsign>,
    rpt2: Option<DstarCallsign>,
    digital: Option<DigitalSquelchType>,
    code: Option<DigitalSquelchCode>,
}

impl ChannelFields {
    /// Reads one or more words, in any order.
    ///
    /// # Errors
    ///
    /// [`ChannelFieldError`] if there is no word, if a word has no `=`, an unknown
    /// key or a value that its key does not take, if a key comes twice, and for
    /// `tx` beside `shift` or `offset`.
    pub fn parse<W: AsRef<str>>(
        words: impl IntoIterator<Item = W>,
    ) -> Result<Self, ChannelFieldError> {
        let mut fields = Self::default();
        let mut keys = BTreeSet::new();
        for word in words {
            let word = word.as_ref();
            let (key, value) = word
                .split_once('=')
                .ok_or_else(|| ChannelFieldError::NoValue(word.to_owned()))?;
            let key = key.parse()?;
            if !keys.insert(key) {
                return Err(ChannelFieldError::RepeatedKey(key));
            }
            fields
                .set(key, value)
                .ok_or_else(|| ChannelFieldError::InvalidValue {
                    key,
                    value: value.to_owned(),
                })?;
        }
        if keys.is_empty() {
            return Err(ChannelFieldError::NoSetting);
        }
        if fields.tx.is_some() && (fields.shift.is_some() || fields.offset.is_some()) {
            return Err(ChannelFieldError::TransmitConflict);
        }
        Ok(fields)
    }

    /// Plans a new channel. What no word names is as in [`ChannelDraft::new`]; the
    /// name is empty then.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::MissingField`] without `hz` or `band`,
    /// [`ChannelPlanError::Occupied`] if the number is in use and
    /// [`ChannelPlanError::Memory`] for a malformed channel and for one that
    /// [cannot have reverse](crate::types::StoredChannel::set_reverse).
    pub fn create(
        &self,
        current: &MemoryImage,
        number: RegularChannel,
    ) -> Result<ChannelPlan, ChannelPlanError> {
        let missing = |key| ChannelPlanError::MissingField {
            channel: number,
            key,
        };
        let hz = self.hz.ok_or_else(|| missing(ChannelKey::Hz))?;
        let band = self.band.ok_or_else(|| missing(ChannelKey::Band))?;
        let mut draft = ChannelDraft::new(number, ChannelDisplayName::default(), hz, band)
            .map_err(|error| MemoryError::InvalidChannelEntry {
                channel: number,
                detail: error.to_string(),
            })?;
        self.apply(&mut draft)?;
        ChannelPlan::create(current, &draft.into_entry()?)
    }

    /// Plans the same change for all channels `selected`.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Empty`] if there is no channel under one of the numbers,
    /// [`ChannelPlanError::RepeatedChannel`] if one comes twice,
    /// [`ChannelPlanError::OffsetRequired`] for `shift` without `offset` on a
    /// channel with an odd split, [`ChannelPlanError::ReverseRequired`] for
    /// `shift`, `offset` or `tx` without `reverse` on a channel with reverse on,
    /// and [`ChannelPlanError::Memory`] for a malformed channel and for one that
    /// [cannot have reverse](crate::types::StoredChannel::set_reverse).
    pub fn edit(
        &self,
        current: &MemoryImage,
        selected: &[RegularChannel],
    ) -> Result<ChannelPlan, ChannelPlanError> {
        let entries = selected
            .iter()
            .map(|&number| {
                let mut draft = ChannelDraft::from_entry(&current.channels().get(number)?)?;
                self.apply(&mut draft)?;
                draft.into_entry()
            })
            .collect::<Result<Vec<_>, _>>()?;
        ChannelPlan::edit_many(current, &entries)
    }

    /// Reads `value` for `key`, or returns `None` if the key does not take it.
    fn set(&mut self, key: ChannelKey, value: &str) -> Option<()> {
        match key {
            ChannelKey::Name => {
                self.name = Some(ChannelDisplayName::new(&unescape_word(value)).ok()?);
            }
            ChannelKey::Group => self.group = Some(value.parse().ok()?),
            ChannelKey::Lockout => self.lockout = Some(fixed(&SWITCH, value)?),
            ChannelKey::Band => self.band = Some(fixed(&BANDS, value)?),
            ChannelKey::Hz => self.hz = Some(frequency(value)?),
            ChannelKey::Mode => self.mode = Some(value.parse().ok()?),
            ChannelKey::RxStep => {
                self.rx_step = Some(by_hertz(&StepSize::ALL, StepSize::as_hz, value)?);
            }
            ChannelKey::TxStep => {
                self.tx_step = Some(by_hertz(&StepSize::ALL, StepSize::as_hz, value)?);
            }
            ChannelKey::Fine => self.fine = Some(fixed(&SWITCH, value)?),
            ChannelKey::FineStep => {
                self.fine_step = Some(by_hertz(&FineStep::ALL, FineStep::as_hz, value)?);
            }
            ChannelKey::Reverse => self.reverse = Some(fixed(&SWITCH, value)?),
            ChannelKey::Shift => self.shift = Some(fixed(&SHIFTS, value)?),
            ChannelKey::Offset => self.offset = Some(Frequency::new(value.parse().ok()?)),
            ChannelKey::Tx => self.tx = Some(frequency(value)?),
            ChannelKey::Signaling => self.signaling = Some(fixed(&SIGNALING, value)?),
            ChannelKey::Tone => self.tone = Some(tone(value)?),
            ChannelKey::Ctcss => self.ctcss = Some(tone(value)?.try_into().ok()?),
            ChannelKey::Dcs => {
                let AccessTone::Dcs(code) = AccessTone::parse(value)? else {
                    return None;
                };
                self.dcs = Some(code);
            }
            ChannelKey::Cross => self.cross = Some(fixed(&CROSS_TONES, value)?),
            ChannelKey::Ur => self.ur = Some(callsign(value)?),
            ChannelKey::Rpt1 => self.rpt1 = Some(callsign(value)?),
            ChannelKey::Rpt2 => self.rpt2 = Some(callsign(value)?),
            ChannelKey::Digital => self.digital = Some(fixed(&DIGITAL_SQUELCHES, value)?),
            ChannelKey::Code => {
                self.code = Some(DigitalSquelchCode::new(value.parse().ok()?).ok()?);
            }
        }
        Some(())
    }

    /// Sets the frequencies and the way between them. Reverse comes last, because
    /// the other words beside it describe the channel without reverse.
    fn set_frequencies(&self, draft: &mut ChannelDraft) -> Result<(), ChannelPlanError> {
        let channel = draft.number;
        let record = &mut draft.record;
        let refused = |error: ValidationError| MemoryError::InvalidChannelEntry {
            channel,
            detail: error.to_string(),
        };
        if record.split && self.shift.is_some() && self.offset.is_none() {
            return Err(ChannelPlanError::OffsetRequired(channel));
        }
        let transmit = self.shift.is_some() || self.offset.is_some() || self.tx.is_some();
        if self.reverse.is_none() {
            if record.reverse && transmit {
                return Err(ChannelPlanError::ReverseRequired(channel));
            }
        } else if self.hz.is_some() {
            // `hz` takes the place of the receive frequency, so none is exchanged.
            record.reverse = false;
        } else if transmit {
            record.set_reverse(false).map_err(refused)?;
        }
        if let Some(offset) = self.offset {
            record.split = false;
            record.transmit_offset_or_frequency = offset;
        }
        if let Some(frequency) = self.tx {
            record.split = true;
            record.shift = ShiftDirection::Simplex;
            record.transmit_offset_or_frequency = frequency;
        }
        replace(&mut record.shift, self.shift.as_ref());
        replace(&mut record.receive_frequency, self.hz.as_ref());
        if let Some(reverse) = self.reverse {
            record.set_reverse(reverse).map_err(refused)?;
        }
        Ok(())
    }

    fn apply(&self, draft: &mut ChannelDraft) -> Result<(), ChannelPlanError> {
        self.set_frequencies(draft)?;
        let record = &mut draft.record;
        replace(&mut record.mode, self.mode.as_ref());
        replace(&mut record.receive_step, self.rx_step.as_ref());
        replace(&mut record.transmit_step, self.tx_step.as_ref());
        replace(&mut record.fine_tuning, self.fine.as_ref());
        replace(&mut record.fine_step, self.fine_step.as_ref());
        replace(&mut record.tone_mode, self.signaling.as_ref());
        replace(&mut record.tone_code, self.tone.as_ref());
        replace(&mut record.ctcss_code, self.ctcss.as_ref());
        replace(&mut record.dcs_code, self.dcs.as_ref());
        replace(&mut record.cross_tone, self.cross.map(Into::into).as_ref());
        replace(&mut record.ur_call, self.ur.as_ref());
        replace(&mut record.rpt1, self.rpt1.as_ref());
        replace(&mut record.rpt2, self.rpt2.as_ref());
        replace(&mut record.digital_squelch, self.digital.as_ref());
        replace(&mut record.digital_squelch_code, self.code.as_ref());
        replace(&mut draft.name, self.name.as_ref());
        replace(&mut draft.group, self.group.as_ref());
        replace(&mut draft.scan_lockout, self.lockout.as_ref());
        replace(&mut draft.band, self.band.as_ref());
        Ok(())
    }
}

/// Reads a word in which `%20` stands for a space and `%25` for a percent sign.
/// Other percent signs stay as they are.
///
/// ```rust
/// use kenwood_thd75::memory::channel_plan::unescape_word;
///
/// assert_eq!(unescape_word("City%20Park"), "City Park");
/// assert_eq!(unescape_word("50%25"), "50%");
/// ```
#[must_use]
pub fn unescape_word(word: &str) -> String {
    // Percent signs come last, so that `%2520` becomes `%20` and not a space.
    word.replace("%20", " ").replace("%25", "%")
}

fn replace<T: Clone>(target: &mut T, value: Option<&T>) {
    if let Some(value) = value {
        target.clone_from(value);
    }
}

fn fixed<T: Copy>(words: &[(&str, T)], text: &str) -> Option<T> {
    words
        .iter()
        .find_map(|&(word, value)| text.eq_ignore_ascii_case(word).then_some(value))
}

/// Reads a frequency. 0 and [`u32::MAX`] stand for an empty channel, so they
/// are none.
fn frequency(text: &str) -> Option<Frequency> {
    let hertz = text.parse::<u32>().ok()?;
    (!matches!(hertz, 0 | u32::MAX)).then(|| Frequency::new(hertz))
}

fn by_hertz<T: Copy>(steps: &[T], as_hz: fn(T) -> u32, text: &str) -> Option<T> {
    let hertz = text.parse::<u32>().ok()?;
    steps.iter().copied().find(|&step| as_hz(step) == hertz)
}

fn tone(text: &str) -> Option<ToneCode> {
    match AccessTone::parse(text)? {
        AccessTone::Analog(tone) => Some(tone),
        _ => None,
    }
}

fn callsign(text: &str) -> Option<DstarCallsign> {
    DstarCallsign::new(&unescape_word(text)).ok()
}
