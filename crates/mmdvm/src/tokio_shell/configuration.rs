//! The configuration of a modem for D-STAR.
//!
//! The two public layouts follow `setConfig1` and `setConfig2` in
//! `MMDVMHost/Modem.cpp`, commit `be804801ac33f5b5d93278a2ad1507db0c269023`.

use checked_newtype::{checked_integer_traits, forward_formats, full_range_integer_traits};
use mmdvm_core::ProtocolVersion;

/// The layout of a [`DstarConfiguration`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigurationProfile {
    /// Version 1 of the protocol, with 23 bytes.
    MmdvmV1,
    /// Version 2 of the protocol, with 37 bytes.
    MmdvmV2,
    /// A Kenwood radio in Terminal mode whose layout is not known.
    ///
    /// [`DstarConfiguration::new`] refuses it. The TH-D75 has
    /// [`DstarConfiguration::th_d75_terminal`].
    KenwoodTerminal,
}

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
/// | [`new`](Self::new) with [`MmdvmV1`](ConfigurationProfile::MmdvmV1) | version 1 of the protocol | 23 |
/// | [`new`](Self::new) with [`MmdvmV2`](ConfigurationProfile::MmdvmV2) | version 2 of the protocol | 37 |
/// | [`th_d75_terminal`](Self::th_d75_terminal) | a TH-D75 in Reflector Terminal mode | 7 |
///
/// [`AsyncModem::configure_dstar`](super::AsyncModem::configure_dstar) sends
/// it, but only to a modem that it fits.
///
/// ```
/// use mmdvm::{ConfigurationProfile, DstarConfiguration, SignalLevel, SignalLevels, TxDelay};
///
/// let configuration = DstarConfiguration::new(
///     ConfigurationProfile::MmdvmV2,
///     TxDelay::new(10)?, // 100 ms
///     SignalLevels {
///         receive: SignalLevel::new(128),
///         transmit: SignalLevel::new(128),
///     },
/// )?;
/// assert_eq!(configuration.protocol(), mmdvm_core::ProtocolVersion::V2);
/// # Ok::<(), mmdvm::ConfigurationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DstarConfiguration(Layout);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Layout {
    V1([u8; 23]),
    V2([u8; 37]),
    ThD75Terminal,
}

impl DstarConfiguration {
    /// Make the configuration of a TH-D75: `00 01 00 00 80 80 00`.
    ///
    /// It is sent only to a modem that reports version 1 of the protocol and
    /// exactly the description `TH-D75 RTM1.00`.
    #[must_use]
    pub const fn th_d75_terminal() -> Self {
        Self(Layout::ThD75Terminal)
    }

    /// Make the configuration of a modem with one of the two public layouts.
    ///
    /// It selects simplex, D-STAR as the only mode, no inverted signal, neutral
    /// offsets and [`ModemMode::Idle`](mmdvm_core::ModemMode::Idle) for the start.
    /// The levels of the other modes and the reserved bytes are 0.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigurationError::UnsupportedProfile`] for
    /// [`ConfigurationProfile::KenwoodTerminal`].
    pub const fn new(
        profile: ConfigurationProfile,
        tx_delay: TxDelay,
        levels: SignalLevels,
    ) -> Result<Self, ConfigurationError> {
        match profile {
            ConfigurationProfile::MmdvmV1 => {
                let mut payload = [0_u8; 23];
                payload[0] = 0x80;
                payload[1] = 1;
                payload[2] = tx_delay.get();
                payload[4] = levels.receive.get();
                payload[8] = 128;
                payload[9] = levels.transmit.get();
                payload[13] = 128;
                payload[14] = 128;
                Ok(Self(Layout::V1(payload)))
            }
            ConfigurationProfile::MmdvmV2 => {
                let mut payload = [0_u8; 37];
                payload[0] = 0x80;
                payload[1] = 1;
                payload[3] = tx_delay.get();
                payload[5] = 128;
                payload[6] = 128;
                payload[7] = levels.receive.get();
                payload[9] = levels.transmit.get();
                payload[28] = 128;
                Ok(Self(Layout::V2(payload)))
            }
            ConfigurationProfile::KenwoodTerminal => {
                Err(ConfigurationError::UnsupportedProfile { profile })
            }
        }
    }

    /// Return the version of the protocol that the modem must speak.
    #[must_use]
    pub const fn protocol(self) -> ProtocolVersion {
        match self.0 {
            Layout::V1(_) | Layout::ThD75Terminal => ProtocolVersion::V1,
            Layout::V2(_) => ProtocolVersion::V2,
        }
    }

    pub(super) const fn requires_th_d75(self) -> bool {
        matches!(self.0, Layout::ThD75Terminal)
    }

    pub(crate) const fn payload(&self) -> &[u8] {
        match &self.0 {
            Layout::V1(payload) => payload,
            Layout::V2(payload) => payload,
            Layout::ThD75Terminal => &[0, 1, 0, 0, 128, 128, 0],
        }
    }
}

/// Why a configuration cannot be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigurationError {
    /// The layout of the modem is not known.
    #[error("no supported D-STAR configuration layout for {profile:?}")]
    UnsupportedProfile {
        /// The profile.
        profile: ConfigurationProfile,
    },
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
    fn public_layouts_have_distinct_offsets_and_complete_reserved_bytes()
    -> Result<(), Box<dyn std::error::Error>> {
        let delay = TxDelay::try_from(10)?;
        let levels = SignalLevels {
            receive: SignalLevel::new(17),
            transmit: SignalLevel::new(239),
        };
        let v1 = DstarConfiguration::new(ConfigurationProfile::MmdvmV1, delay, levels)?;
        let v2 = DstarConfiguration::new(ConfigurationProfile::MmdvmV2, delay, levels)?;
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
                DstarConfiguration::new(ConfigurationProfile::KenwoodTerminal, delay, levels,),
                Err(ConfigurationError::UnsupportedProfile {
                    profile: ConfigurationProfile::KenwoodTerminal,
                })
            ),
            "a profile without a known layout has no configuration"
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
