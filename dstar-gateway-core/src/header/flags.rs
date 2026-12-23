//! The flags of a header.
//!
//! `ircDDBGateway/Common/DStarDefines.h`.

/// A flag in the first byte of [`HeaderFlags`]. Each is set or not, whatever
/// the others are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeaderFlag {
    /// Bit `0x80`: data mode.
    Data,
    /// Bit `0x40`: the transmission goes through a repeater.
    Repeater,
    /// Bit `0x20`: the transmission was interrupted.
    Interrupted,
    /// Bit `0x10`: control signal.
    ControlSignal,
    /// Bit `0x08`: urgent.
    Urgent,
}

impl HeaderFlag {
    const fn mask(self) -> u8 {
        match self {
            Self::Data => 0x80,
            Self::Repeater => 0x40,
            Self::Interrupted => 0x20,
            Self::ControlSignal => 0x10,
            Self::Urgent => 0x08,
        }
    }
}

/// The code for repeater control in the low three bits of the first byte of
/// [`HeaderFlags`]. Only one of them can be set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepeaterControl {
    /// `0`: no code.
    Normal,
    /// `1`: relay unavailable.
    RelayUnavailable,
    /// `2`: no response.
    NoResponse,
    /// `3`: acknowledgment.
    Acknowledge,
    /// `4`: request to send again.
    ResendRequested,
    /// `5`: has no name in `ircDDBGateway`.
    Unassigned,
    /// `6`: automatic reply.
    AutoReply,
    /// `7`: repeater control.
    Control,
}

impl RepeaterControl {
    const fn bits(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::RelayUnavailable => 1,
            Self::NoResponse => 2,
            Self::Acknowledge => 3,
            Self::ResendRequested => 4,
            Self::Unassigned => 5,
            Self::AutoReply => 6,
            Self::Control => 7,
        }
    }
}

/// The three flag bytes of a header.
///
/// The first one has five [`HeaderFlag`]s and a [`RepeaterControl`]. The other
/// two are reserved. Received bytes stay as they are, whatever they hold.
///
/// ```
/// use dstar_gateway_core::{HeaderFlag, HeaderFlags};
///
/// let flags = HeaderFlags::NONE.with(HeaderFlag::Repeater, true);
/// assert!(flags.contains(HeaderFlag::Repeater));
/// assert_eq!(flags.as_bytes(), &[0x40, 0, 0]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeaderFlags([u8; 3]);

impl HeaderFlags {
    /// No flag and no code: three zeros.
    pub const NONE: Self = Self([0; 3]);

    /// The flags as they were received.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 3]) -> Self {
        Self(bytes)
    }

    /// The flags as they are sent.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 3] {
        &self.0
    }

    /// Whether `flag` is set.
    #[must_use]
    pub const fn contains(self, flag: HeaderFlag) -> bool {
        let [control, _, _] = self.0;
        control & flag.mask() != 0
    }

    /// The flags with `flag` set or cleared.
    #[must_use]
    pub const fn with(self, flag: HeaderFlag, enabled: bool) -> Self {
        let [control, second, third] = self.0;
        let control = if enabled {
            control | flag.mask()
        } else {
            control & !flag.mask()
        };
        Self([control, second, third])
    }

    /// The code for repeater control.
    #[must_use]
    pub const fn control(self) -> RepeaterControl {
        let [control, _, _] = self.0;
        match control & 0x07 {
            0 => RepeaterControl::Normal,
            1 => RepeaterControl::RelayUnavailable,
            2 => RepeaterControl::NoResponse,
            3 => RepeaterControl::Acknowledge,
            4 => RepeaterControl::ResendRequested,
            5 => RepeaterControl::Unassigned,
            6 => RepeaterControl::AutoReply,
            _ => RepeaterControl::Control,
        }
    }

    /// The flags with another code for repeater control.
    #[must_use]
    pub const fn with_control(self, code: RepeaterControl) -> Self {
        let [control, second, third] = self.0;
        Self([(control & !0x07) | code.bits(), second, third])
    }
}
