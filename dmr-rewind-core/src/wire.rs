//! Numbers and flags of the wire format, each with a type of its own.

use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, BitXorAssign, Not};

use checked_newtype::{forward_formats, full_range_integer_traits};

// Every value of the wire width is valid in these types.
macro_rules! wire_value {
    ($(#[$meta:meta])* $name:ident, $raw:ty) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub struct $name($raw);

        impl $name {
            /// Take the number as it is on the wire. Every value is accepted.
            #[must_use]
            pub const fn new(value: $raw) -> Self { Self(value) }

            /// Return the number.
            #[must_use]
            pub const fn get(self) -> $raw { self.0 }
        }

        full_range_integer_traits!($name, $raw, get);
        forward_formats!($name, get: Display);
    };
}

wire_value!(
    /// The number with which a program names itself in [`VersionData`].
    ///
    /// On the service Open DMR Terminal it is the DMR ID of the user.
    ///
    /// [`VersionData`]: crate::VersionData
    RemoteId, u32
);
wire_value!(
    /// A DMR ID in a subscription, a poll or a super-header.
    ///
    /// It has 32 bits there, and every value is accepted. The ID in a full link
    /// control has 24 bits, see [`DmrId`].
    ///
    /// [`DmrId`]: crate::DmrId
    WireDmrId, u32
);
wire_value!(
    /// The sequence number of a packet.
    ///
    /// Zero follows `u32::MAX`, so a smaller number can belong to a later packet.
    TransportSequence, u32
);
wire_value!(
    /// The service that a program asks a server for.
    ServiceCode, u8
);
wire_value!(
    /// What a [`SessionPoll`](crate::SessionPoll) asks about.
    PollKind, u32
);
wire_value!(
    /// The state in a [`SessionPoll`](crate::SessionPoll).
    PollState, u32
);
wire_value!(
    /// The feature set of a [`FullLinkControl`](crate::FullLinkControl).
    FeatureId, u8
);
wire_value!(
    /// The first byte of a [`FullLinkControl`](crate::FullLinkControl).
    ///
    /// Bits 0 to 5 are the opcode (FLCO), bit 6 is reserved, and bit 7 is the
    /// protection flag.
    ControlOctet, u8
);

impl ServiceCode {
    /// Open DMR Terminal, service `0x21`: a user logs in with a DMR ID and the
    /// Hotspot Security password of that ID.
    pub const OPEN_TERMINAL: Self = Self(0x21);
}

impl ControlOctet {
    /// Name the opcode.
    #[must_use]
    pub const fn call_type(self) -> crate::FullLinkControlType {
        crate::FullLinkControlType::from_flco(self.0)
    }
}

macro_rules! wire_flags {
    ($(#[$meta:meta])* $name:ident, $raw:ty) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub struct $name($raw);

        impl $name {
            /// No flag is set.
            pub const NONE: Self = Self(0);

            /// Take the bits as they are on the wire. Bits without a name are kept.
            #[must_use]
            pub const fn from_bits(bits: $raw) -> Self { Self(bits) }

            /// Return the bits.
            #[must_use]
            pub const fn bits(self) -> $raw { self.0 }

            /// Whether all bits of `other` are set.
            #[must_use]
            pub const fn contains(self, other: Self) -> bool { self.0 & other.0 == other.0 }
        }

        full_range_integer_traits!($name, $raw, bits);
        forward_formats!($name, bits: Display);

        impl BitOr for $name {
            type Output = Self;
            fn bitor(self, rhs: Self) -> Self { Self(self.0 | rhs.0) }
        }

        impl BitAnd for $name {
            type Output = Self;
            fn bitand(self, rhs: Self) -> Self { Self(self.0 & rhs.0) }
        }

        impl BitXor for $name {
            type Output = Self;
            fn bitxor(self, rhs: Self) -> Self { Self(self.0 ^ rhs.0) }
        }

        impl Not for $name {
            type Output = Self;
            fn not(self) -> Self { Self(!self.0) }
        }

        impl BitOrAssign for $name {
            fn bitor_assign(&mut self, rhs: Self) { self.0 |= rhs.0; }
        }

        impl BitAndAssign for $name {
            fn bitand_assign(&mut self, rhs: Self) { self.0 &= rhs.0; }
        }

        impl BitXorAssign for $name {
            fn bitxor_assign(&mut self, rhs: Self) { self.0 ^= rhs.0; }
        }
    };
}

wire_flags!(
    /// The flags of a packet, combined with `|`, `&`, `^` and `!`.
    ///
    /// ```
    /// use dmr_rewind_core::PacketFlags;
    ///
    /// let flags = PacketFlags::from_bits(0x8001);
    /// assert!(flags.contains(PacketFlags::REAL_TIME_1));
    /// assert_eq!((flags | PacketFlags::BUFFERING).bits(), 0x8005);
    /// ```
    PacketFlags, u16
);
wire_flags!(
    /// The flags of a [`SessionPoll`](crate::SessionPoll).
    PollFlags, u32
);
wire_flags!(
    /// The service options of a [`FullLinkControl`](crate::FullLinkControl).
    ServiceOptions, u8
);

impl PacketFlags {
    /// The sequence number counts in the first real-time sequence.
    pub const REAL_TIME_1: Self = Self(1);
    /// The sequence number counts in the second real-time sequence.
    pub const REAL_TIME_2: Self = Self(2);
    /// The packet was buffered.
    pub const BUFFERING: Self = Self(4);
}
