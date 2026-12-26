//! How the modem transmits.

use std::fmt;

use checked_newtype::{forward_formats, full_range_integer_traits};
use kiss_tnc::{KissCommand, KissFrame, KissPort};
use thiserror::Error;

/// How the modem transmits, for
/// [`KissLink::configure`](crate::KissLink::configure).
///
/// `None`, the default of every field, sends nothing and leaves the modem as it
/// is. The modem does not confirm a value, and ignores one that it does not
/// take.
///
/// | Field | Values | KISS command |
/// |-------|--------|--------------|
/// | `tx_delay` | 0 to 1200 ms | 1 |
/// | `persistence` | 0 to 255 | 2 |
/// | `slot_time` | 0 to 2500 ms | 3 |
/// | `tx_tail` | 0 to 2550 ms | 4 |
/// | `duplex` | half, full | 5 |
/// | `data_rate` | 1200, 9600 bit/s | 6 |
///
/// The limits and the values of `data_rate` are those of the TH-D75 and the
/// TM-D750. For another modem, send a [`KissFrame`] with its own values.
///
/// ```
/// use kiss_link::{KissSettings, Persistence, TxDelay};
///
/// let settings = KissSettings {
///     tx_delay: Some(TxDelay::from_milliseconds(300)?),
///     persistence: Some(Persistence::new(63)),
///     ..KissSettings::default()
/// };
/// // link.configure(&settings).await?;
/// # assert_eq!(settings.slot_time, None);
/// # Ok::<(), kiss_link::KissTimeError>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct KissSettings {
    /// Time between the start of a transmission and its first data.
    pub tx_delay: Option<TxDelay>,
    /// How likely the modem transmits when the channel is free.
    pub persistence: Option<Persistence>,
    /// Time between two tries to transmit.
    pub slot_time: Option<SlotTime>,
    /// Time between the last data and the end of the transmission.
    pub tx_tail: Option<TxTail>,
    /// Whether the modem waits for a free channel.
    pub duplex: Option<Duplex>,
    /// Speed of the packets on the air.
    pub data_rate: Option<DataRate>,
}

impl KissSettings {
    /// The frames that set the values, in the order of the fields.
    pub(crate) fn frames(&self) -> impl Iterator<Item = KissFrame> + use<> {
        [
            (KissCommand::TxDelay, self.tx_delay.map(u8::from)),
            (KissCommand::Persistence, self.persistence.map(u8::from)),
            (KissCommand::SlotTime, self.slot_time.map(u8::from)),
            (KissCommand::TxTail, self.tx_tail.map(u8::from)),
            (KissCommand::FullDuplex, self.duplex.map(u8::from)),
            (KissCommand::SetHardware, self.data_rate.map(u8::from)),
        ]
        .into_iter()
        .filter_map(|(command, value)| {
            Some(KissFrame {
                port: KissPort::ZERO,
                command,
                data: vec![value?],
            })
        })
    }
}

/// A time that a setting does not allow: it is too long, or no multiple of
/// 10 ms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("{setting} of {milliseconds} ms is invalid (expected 0 to {maximum} ms in steps of 10 ms)")]
#[non_exhaustive]
pub struct KissTimeError {
    /// Which setting.
    pub setting: &'static str,
    /// The time in ms.
    pub milliseconds: u16,
    /// The longest time that the setting allows, in ms.
    pub maximum: u16,
}

/// Units of 10 ms in a time, or `None` if it does not fit.
const fn units(milliseconds: u16, maximum: u16) -> Option<u8> {
    if milliseconds > maximum || !milliseconds.is_multiple_of(10) {
        return None;
    }
    match (milliseconds / 10).to_le_bytes() {
        [units, 0] => Some(units),
        _ => None,
    }
}

/// Defines a setting that is a time, sent as one byte in units of 10 ms.
macro_rules! time_setting {
    ($(#[$doc:meta])* $name:ident, $setting:literal, $maximum:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u8);

        impl $name {
            /// The longest time in ms.
            pub const MAX_MILLISECONDS: u16 = $maximum;

            /// Checks a time in ms.
            ///
            /// # Errors
            ///
            #[doc = concat!("Returns [`KissTimeError`] above ", $maximum, " ms and for a")]
            /// number that is not a multiple of 10.
            pub const fn from_milliseconds(milliseconds: u16) -> Result<Self, KissTimeError> {
                match units(milliseconds, Self::MAX_MILLISECONDS) {
                    Some(units) => Ok(Self(units)),
                    None => Err(KissTimeError {
                        setting: $setting,
                        milliseconds,
                        maximum: Self::MAX_MILLISECONDS,
                    }),
                }
            }

            /// The time in ms.
            #[must_use]
            pub const fn as_milliseconds(self) -> u16 {
                u16::from_le_bytes([self.0, 0]) * 10
            }

            /// The byte of the KISS command, in units of 10 ms.
            #[must_use]
            pub const fn to_wire_byte(self) -> u8 {
                self.0
            }
        }

        impl TryFrom<u8> for $name {
            type Error = KissTimeError;

            /// Checks a time in units of 10 ms.
            fn try_from(units: u8) -> Result<Self, Self::Error> {
                Self::from_milliseconds(u16::from(units) * 10)
            }
        }

        impl From<$name> for u8 {
            fn from(time: $name) -> Self {
                time.to_wire_byte()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{} ms", self.as_milliseconds())
            }
        }

        forward_formats!($name, as_milliseconds: Binary, Octal, LowerHex, UpperHex);
    };
}

time_setting! {
    /// Time between the start of a transmission and its first data: 0 to
    /// 1200 ms in steps of 10 ms.
    ///
    /// Other stations need it until their receivers are ready.
    TxDelay, "TX delay", 1_200
}

time_setting! {
    /// Time between two tries to transmit: 0 to 2500 ms in steps of 10 ms.
    SlotTime, "slot time", 2_500
}

time_setting! {
    /// Time between the last data and the end of the transmission: 0 to 2550 ms
    /// in steps of 10 ms.
    TxTail, "TX tail", 2_550
}

/// How likely the modem transmits when the channel is free: `(value + 1) / 256`
/// for each [`SlotTime`]. 255 transmits at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Persistence(u8);

impl Persistence {
    /// A value; all bytes are allowed.
    #[must_use]
    pub const fn new(value: u8) -> Self {
        Self(value)
    }

    /// The likelihood in 256ths, 1 to 256.
    #[must_use]
    pub const fn probability_numerator(self) -> u16 {
        u16::from_le_bytes([self.0, 0]) + 1
    }

    /// The byte of the KISS command.
    #[must_use]
    pub const fn to_wire_byte(self) -> u8 {
        self.0
    }
}

full_range_integer_traits!(Persistence, u8, to_wire_byte);

impl fmt::Display for Persistence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/256", self.probability_numerator())
    }
}

/// Whether the modem waits for a free channel before it transmits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Duplex {
    /// It waits. Byte 0.
    Half,
    /// It does not wait. Byte 1.
    Full,
}

impl Duplex {
    /// The byte of the KISS command.
    #[must_use]
    pub const fn to_wire_byte(self) -> u8 {
        match self {
            Self::Half => 0,
            Self::Full => 1,
        }
    }
}

impl From<Duplex> for u8 {
    fn from(duplex: Duplex) -> Self {
        duplex.to_wire_byte()
    }
}

impl fmt::Display for Duplex {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Half => "half duplex",
            Self::Full => "full duplex",
        })
    }
}

/// Speed of the packets on the air.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataRate {
    /// 1200 bit/s, as APRS uses it on 2 m. Byte 0.
    Bps1200,
    /// 9600 bit/s. Byte 5.
    Bps9600,
}

impl DataRate {
    /// The byte of the KISS command.
    #[must_use]
    pub const fn to_wire_byte(self) -> u8 {
        match self {
            Self::Bps1200 => 0,
            Self::Bps9600 => 5,
        }
    }
}

impl From<DataRate> for u8 {
    fn from(data_rate: DataRate) -> Self {
        data_rate.to_wire_byte()
    }
}

impl fmt::Display for DataRate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Bps1200 => "1200 bps",
            Self::Bps9600 => "9600 bps",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_time_is_a_multiple_of_ten_within_its_limit() -> TestResult {
        assert_eq!(
            TxDelay::from_milliseconds(500)?.to_wire_byte(),
            50,
            "500 ms"
        );
        assert_eq!(TxDelay::from_milliseconds(0)?.to_wire_byte(), 0, "0 ms");
        assert_eq!(
            SlotTime::from_milliseconds(2_500)?.to_wire_byte(),
            250,
            "limit"
        );
        assert_eq!(
            TxTail::from_milliseconds(2_550)?.to_wire_byte(),
            255,
            "limit"
        );
        let too_long = TxDelay::from_milliseconds(1_210);
        assert!(too_long.is_err(), "over the limit: {too_long:?}");
        let odd = TxDelay::from_milliseconds(505);
        assert!(odd.is_err(), "no multiple of 10: {odd:?}");
        let too_long = SlotTime::from_milliseconds(2_510);
        assert!(too_long.is_err(), "over the limit: {too_long:?}");
        // Its lower byte is 0, which is a valid time.
        let overflow = TxTail::from_milliseconds(2_560);
        assert!(overflow.is_err(), "more than a byte: {overflow:?}");
        Ok(())
    }

    #[test]
    fn a_wire_byte_counts_ten_milliseconds() -> TestResult {
        assert_eq!(TxDelay::try_from(120)?.as_milliseconds(), 1_200, "TX delay");
        assert!(TxDelay::try_from(121).is_err(), "TX delay over its limit");
        assert_eq!(
            SlotTime::try_from(250)?.as_milliseconds(),
            2_500,
            "slot time"
        );
        assert!(SlotTime::try_from(251).is_err(), "slot time over its limit");
        assert_eq!(TxTail::try_from(255)?.as_milliseconds(), 2_550, "TX tail");
        Ok(())
    }

    #[test]
    fn persistence_is_a_likelihood_in_256ths() {
        assert_eq!(Persistence::new(0).probability_numerator(), 1, "lowest");
        assert_eq!(
            Persistence::from(255).probability_numerator(),
            256,
            "highest"
        );
        assert_eq!(Persistence::new(128).to_string(), "129/256", "text");
    }

    #[test]
    fn an_error_names_the_setting_and_its_limit() -> TestResult {
        let error = TxDelay::from_milliseconds(1_205)
            .err()
            .ok_or("1205 ms was accepted")?;
        assert_eq!(
            error.to_string(),
            "TX delay of 1205 ms is invalid (expected 0 to 1200 ms in steps of 10 ms)",
            "text"
        );
        Ok(())
    }

    #[test]
    fn settings_become_frames_in_the_order_of_the_fields() -> TestResult {
        let settings = KissSettings {
            tx_delay: Some(TxDelay::from_milliseconds(500)?),
            persistence: Some(Persistence::new(128)),
            slot_time: Some(SlotTime::from_milliseconds(100)?),
            tx_tail: Some(TxTail::from_milliseconds(30)?),
            duplex: Some(Duplex::Full),
            data_rate: Some(DataRate::Bps9600),
        };
        let wire: Vec<_> = settings.frames().map(|frame| frame.to_bytes()).collect();
        assert_eq!(
            wire,
            [
                [0xC0, 0x01, 50, 0xC0],
                [0xC0, 0x02, 128, 0xC0],
                [0xC0, 0x03, 10, 0xC0],
                [0xC0, 0x04, 3, 0xC0],
                [0xC0, 0x05, 1, 0xC0],
                [0xC0, 0x06, 5, 0xC0],
            ],
            "every field"
        );

        let slow = KissSettings {
            duplex: Some(Duplex::Half),
            data_rate: Some(DataRate::Bps1200),
            ..KissSettings::default()
        };
        let wire: Vec<_> = slow.frames().map(|frame| frame.to_bytes()).collect();
        assert_eq!(
            wire,
            [[0xC0, 0x05, 0, 0xC0], [0xC0, 0x06, 0, 0xC0]],
            "the other values"
        );
        assert_eq!(
            KissSettings::default().frames().count(),
            0,
            "nothing to set"
        );
        Ok(())
    }
}
