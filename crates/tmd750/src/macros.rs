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
            /// Returns [`ValidationError::NamedWireValue`] for a number that has one.
            ///
            /// [`ValidationError::NamedWireValue`]: crate::error::ValidationError::NamedWireValue
            pub const fn new(value: u8) -> Result<Self, crate::error::ValidationError> {
                match value {
                    $named => Err(crate::error::ValidationError::NamedWireValue { value }),
                    _ => Ok(Self(value)),
                }
            }

            /// The number.
            #[must_use]
            pub const fn get(self) -> u8 { self.0 }
        }

        ::checked_newtype::checked_integer_traits!($name, u8, get, crate::error::ValidationError);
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
            /// Returns [`ValidationError::PackedValueOutOfRange`] for one that does not.
            ///
            /// [`ValidationError::PackedValueOutOfRange`]: crate::error::ValidationError::PackedValueOutOfRange
            pub const fn new(value: u8) -> Result<Self, crate::error::ValidationError> {
                if value <= $maximum { Ok(Self(value)) } else {
                    Err(crate::error::ValidationError::PackedValueOutOfRange {
                        value, maximum: $maximum,
                    })
                }
            }

            /// The value.
            #[must_use]
            pub const fn get(self) -> u8 { self.0 }
        }

        ::checked_newtype::checked_integer_traits!($name, u8, get, crate::error::ValidationError);
        ::checked_newtype::forward_formats!($name, get: Display);
    };
}
