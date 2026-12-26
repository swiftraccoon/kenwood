//! Types for checked numbers that all have the same methods.

macro_rules! unnamed_wire_value {
    ($(#[$doc:meta])* $name:ident, [$named:pat]) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u8);

        impl $name {
            /// Keep a number that has no name of its own.
            ///
            /// # Errors
            ///
            /// Returns [`crate::ValidationError::NamedWireValue`] for a number that has
            /// one.
            pub const fn new(value: u8) -> Result<Self, crate::ValidationError> {
                match value {
                    $named => Err(crate::ValidationError::NamedWireValue { value }),
                    _ => Ok(Self(value)),
                }
            }

            /// The number.
            #[must_use]
            pub const fn get(self) -> u8 { self.0 }
        }

        ::checked_newtype::checked_integer_traits!($name, u8, get, crate::ValidationError);
        ::checked_newtype::forward_formats!($name, get: Display);
    };
}

macro_rules! packed_byte {
    ($(#[$doc:meta])* $name:ident, $maximum:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct $name(u8);

        impl $name {
            /// The value 0.
            pub const ZERO: Self = Self(0);

            /// Check that a value fits into its bits in the memory.
            ///
            /// # Errors
            ///
            /// Returns [`crate::ValidationError::PackedValueOutOfRange`] for one that
            /// does not.
            pub const fn new(value: u8) -> Result<Self, crate::ValidationError> {
                if value <= $maximum { Ok(Self(value)) } else {
                    Err(crate::ValidationError::PackedValueOutOfRange {
                        value, maximum: $maximum,
                    })
                }
            }

            /// The value.
            #[must_use]
            pub const fn get(self) -> u8 { self.0 }
        }

        ::checked_newtype::checked_integer_traits!($name, u8, get, crate::ValidationError);
        ::checked_newtype::forward_formats!($name, get: Display);
    };
}
