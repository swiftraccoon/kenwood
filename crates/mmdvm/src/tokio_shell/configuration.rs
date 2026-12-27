//! The configuration of a modem for D-STAR.
//!
//! The two public layouts follow `setConfig1` and `setConfig2` in
//! `MMDVMHost/Modem.cpp`, commit `be804801ac33f5b5d93278a2ad1507db0c269023`.

use checked_newtype::{checked_integer_traits, forward_formats, full_range_integer_traits};
use mmdvm_core::ProtocolVersion;

/// How long a modem waits before it sends data, once its transmitter is on:
/// steps of 10 ms, up to 500 ms.
///
/// With version 2 the modem refuses more (`setConfig` in
/// `MMDVM/SerialPort.cpp`, commit `57e692ad8ca380891b56a0988478ca76817e9f64`).
/// This type has the same limit for version 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TxDelay(u8);

impl TxDelay {
    /// Make a delay of 0 to 50 steps of 10 ms.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigurationError::InvalidTxDelay`] for more than 50.
    pub const fn new(units: u8) -> Result<Self, ConfigurationError> {
        if units <= 50 {
            Ok(Self(units))
        } else {
            Err(ConfigurationError::InvalidTxDelay { units })
        }
    }

    /// Return the number of steps of 10 ms.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(TxDelay, u8, get, ConfigurationError);
forward_formats!(TxDelay, get: Display);

/// The level of a signal in a modem, from 0 to 255.
///
/// The scale is that of the modem. It is no percentage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SignalLevel(u8);

impl SignalLevel {
    /// Make a level.
    #[must_use]
    pub const fn new(value: u8) -> Self {
        Self(value)
    }

    /// Return the level.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

full_range_integer_traits!(SignalLevel, u8, get);
forward_formats!(SignalLevel, get: Display);

/// The levels of the received and the transmitted signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignalLevels {
    /// The level of the received signal.
    pub receive: SignalLevel,
    /// The level of the transmitted D-STAR signal.
    pub transmit: SignalLevel,
}

/// The payload of `SET_CONFIG`, with which a modem works in D-STAR.
///
/// | Made by | For | Bytes |
/// | --- | --- | --- |
/// | [`th_d75_terminal`](Self::th_d75_terminal) | a TH-D75 in Reflector Terminal mode | 7 |
/// | [`tm_d750_terminal`](Self::tm_d750_terminal) | a TM-D750 in Terminal Mode | 6 |
/// | [`mmdvm_v1`](Self::mmdvm_v1) | another modem with version 1 of the protocol | 23 |
/// | [`mmdvm_v2`](Self::mmdvm_v2) | another modem with version 2 of the protocol | 37 |
///
/// [`AsyncModem::configure_dstar`](super::AsyncModem::configure_dstar) sends
/// it, but only to a modem that it fits.
///
/// ```
/// use mmdvm::{DstarConfiguration, SignalLevel, SignalLevels, TxDelay};
///
/// let configuration = DstarConfiguration::mmdvm_v2(
///     TxDelay::new(10)?, // 100 ms
///     SignalLevels {
///         receive: SignalLevel::new(128),
///         transmit: SignalLevel::new(128),
///     },
/// );
/// assert_eq!(configuration.protocol(), mmdvm_core::ProtocolVersion::V2);
/// # Ok::<(), mmdvm::ConfigurationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DstarConfiguration(Layout);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Layout {
    V1([u8; 23]),
    V2([u8; 37]),
    Terminal(KenwoodRadio),
}

/// A Kenwood radio that works as a D-STAR modem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum KenwoodRadio {
    ThD75,
    TmD750,
}

impl KenwoodRadio {
    /// The radio that the payload of a version reply names. The bytes are
    /// compared as they came, with the version of the protocol before them.
    pub(super) const fn from_version(payload: &[u8]) -> Option<Self> {
        match payload {
            b"\x01TH-D75 RTM1.00" => Some(Self::ThD75),
            b"\x01TM-D750 RTM1.00" => Some(Self::TmD750),
            _ => None,
        }
    }

    const fn configuration(self) -> &'static [u8] {
        match self {
            Self::ThD75 => &[0, 1, 0, 0, 128, 128, 0],
            Self::TmD750 => &[0, 1, 10, 1, 128, 128],
        }
    }
}

impl DstarConfiguration {
    /// Make the configuration of a TH-D75: `00 01 00 00 80 80 00`.
    ///
    /// It is sent only to a modem that reports version 1 of the protocol and
    /// exactly the description `TH-D75 RTM1.00`.
    #[must_use]
    pub const fn th_d75_terminal() -> Self {
        Self(Layout::Terminal(KenwoodRadio::ThD75))
    }

    /// Make the configuration of a TM-D750 in Terminal Mode:
    /// `00 01 0A 01 80 80`.
    ///
    /// It is sent only to a modem that reports version 1 of the protocol and
    /// exactly the description `TM-D750 RTM1.00`.
    #[must_use]
    pub const fn tm_d750_terminal() -> Self {
        Self(Layout::Terminal(KenwoodRadio::TmD750))
    }

    /// Make the configuration of a modem with version 1 of the protocol that is
    /// no Kenwood radio.
    ///
    /// It selects simplex, D-STAR as the only mode, no inverted signal, neutral
    /// offsets and [`ModemMode::Idle`](mmdvm_core::ModemMode::Idle) for the start.
    /// The levels of the other modes and the reserved bytes are 0.
    #[must_use]
    pub const fn mmdvm_v1(tx_delay: TxDelay, levels: SignalLevels) -> Self {
        let mut payload = [0_u8; 23];
        payload[0] = 0x80;
        payload[1] = 1;
        payload[2] = tx_delay.get();
        payload[4] = levels.receive.get();
        payload[8] = 128;
        payload[9] = levels.transmit.get();
        payload[13] = 128;
        payload[14] = 128;
        Self(Layout::V1(payload))
    }

    /// Make the configuration of a modem with version 2 of the protocol.
    ///
    /// It selects what [`mmdvm_v1`](Self::mmdvm_v1) selects.
    #[must_use]
    pub const fn mmdvm_v2(tx_delay: TxDelay, levels: SignalLevels) -> Self {
        let mut payload = [0_u8; 37];
        payload[0] = 0x80;
        payload[1] = 1;
        payload[3] = tx_delay.get();
        payload[5] = 128;
        payload[6] = 128;
        payload[7] = levels.receive.get();
        payload[9] = levels.transmit.get();
        payload[28] = 128;
        Self(Layout::V2(payload))
    }

    /// Return the version of the protocol that the modem must speak.
    #[must_use]
    pub const fn protocol(self) -> ProtocolVersion {
        match self.0 {
            Layout::V1(_) | Layout::Terminal(_) => ProtocolVersion::V1,
            Layout::V2(_) => ProtocolVersion::V2,
        }
    }

    /// The Kenwood radio that this configuration is for.
    pub(super) const fn radio(self) -> Option<KenwoodRadio> {
        match self.0 {
            Layout::Terminal(radio) => Some(radio),
            Layout::V1(_) | Layout::V2(_) => None,
        }
    }

    pub(crate) const fn payload(&self) -> &[u8] {
        match &self.0 {
            Layout::V1(payload) => payload,
            Layout::V2(payload) => payload,
            Layout::Terminal(radio) => radio.configuration(),
        }
    }
}

/// Why a value for a configuration was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigurationError {
    /// The delay is longer than 500 ms.
    #[error("TX delay {units} exceeds 50 ten-millisecond units")]
    InvalidTxDelay {
        /// The delay in steps of 10 ms.
        units: u8,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kenwood_radio_has_its_own_configuration() {
        for (configuration, radio, payload) in [
            (
                DstarConfiguration::th_d75_terminal(),
                KenwoodRadio::ThD75,
                &[0x00, 0x01, 0x00, 0x00, 0x80, 0x80, 0x00][..],
            ),
            (
                DstarConfiguration::tm_d750_terminal(),
                KenwoodRadio::TmD750,
                &[0x00, 0x01, 0x0A, 0x01, 0x80, 0x80][..],
            ),
        ] {
            assert_eq!(configuration.protocol(), ProtocolVersion::V1);
            assert_eq!(configuration.radio(), Some(radio));
            assert_eq!(configuration.payload(), payload, "{radio:?}");
        }
    }

    #[test]
    fn public_layouts_have_distinct_offsets_and_complete_reserved_bytes()
    -> Result<(), Box<dyn std::error::Error>> {
        let delay = TxDelay::try_from(10)?;
        let levels = SignalLevels {
            receive: SignalLevel::new(17),
            transmit: SignalLevel::new(239),
        };
        let v1 = DstarConfiguration::mmdvm_v1(delay, levels);
        let v2 = DstarConfiguration::mmdvm_v2(delay, levels);
        assert_eq!(
            [v1, v2].map(DstarConfiguration::protocol),
            [ProtocolVersion::V1, ProtocolVersion::V2]
        );
        assert_eq!([v1, v2].map(DstarConfiguration::radio), [None, None]);
        assert_eq!(
            v1.payload(),
            &[
                0x80, 1, 10, 0, 17, 0, 0, 0, 128, 239, 0, 0, 0, 128, 128, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
            "all 23 bytes of version 1"
        );
        assert_eq!(
            v2.payload(),
            &[
                0x80, 1, 0, 10, 0, 128, 128, 17, 0, 239, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 128, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
            "all 37 bytes of version 2, with the reserved byte for modes"
        );
        assert!(
            matches!(
                TxDelay::new(51),
                Err(ConfigurationError::InvalidTxDelay { units: 51 })
            ),
            "510 ms are more than a modem accepts"
        );
        Ok(())
    }
}
