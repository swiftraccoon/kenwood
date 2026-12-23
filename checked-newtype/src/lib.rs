#![doc = include_str!("../README.md")]
#![no_std]

extern crate alloc;

/// Names that the expansions use in crates without `std`.
#[doc(hidden)]
pub mod __private {
    pub use alloc::string::String;
}

/// Implements the named [`core::fmt`] traits with what an accessor returns.
///
/// `forward_formats!(Type, accessor: Trait, ...)` takes a method of `Type`
/// without arguments. Its result must implement every named trait. The width,
/// fill, sign, precision and `#` of the caller apply to that result.
///
/// ```
/// use checked_newtype::forward_formats;
///
/// struct Knots(f64);
///
/// impl Knots {
///     const fn value(&self) -> f64 {
///         self.0
///     }
/// }
///
/// forward_formats!(Knots, value: Display, LowerExp);
///
/// assert_eq!(format!("{:6.1}", Knots(12.34)), "  12.3");
/// assert_eq!(format!("{:e}", Knots(1500.0)), "1.5e3");
/// ```
#[macro_export]
macro_rules! forward_formats {
    ($type:ty, $accessor:ident: $($format:ident),+ $(,)?) => {
        $(
            impl ::core::fmt::$format for $type {
                fn fmt(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                    ::core::fmt::$format::fmt(&self.$accessor(), formatter)
                }
            }
        )+
    };
}

/// Implements the conversions of a checked value.
///
/// `checked_value_traits!(Type, value, accessor, Error)` needs
/// `Type::new(value) -> Result<Type, Error>` and a method `accessor` that
/// returns the value. It implements `TryFrom<value>` for `Type`, which is
/// `new`, and `From<Type>` for `value`, which is `accessor`.
///
/// The value can have any type from another crate, for example `f64`, `char` or
/// `Duration`. An integer also has the formats of [`checked_integer_traits!`],
/// a text has the traits of [`checked_text_traits!`].
///
/// ```
/// use checked_newtype::checked_value_traits;
///
/// #[derive(Clone, Copy, Debug, PartialEq)]
/// struct Module(char);
///
/// #[derive(Debug, PartialEq)]
/// struct ModuleError(char);
///
/// impl Module {
///     const fn new(value: char) -> Result<Self, ModuleError> {
///         match value {
///             'A'..='Z' => Ok(Self(value)),
///             _ => Err(ModuleError(value)),
///         }
///     }
///
///     const fn letter(self) -> char {
///         self.0
///     }
/// }
///
/// checked_value_traits!(Module, char, letter, ModuleError);
///
/// let module = Module::try_from('C')?;
/// assert_eq!(char::from(module), 'C');
/// assert_eq!(Module::try_from('c'), Err(ModuleError('c')));
/// # Ok::<(), ModuleError>(())
/// ```
#[macro_export]
macro_rules! checked_value_traits {
    ($type:ty, $value:ty, $accessor:ident, $error:ty) => {
        impl ::core::convert::TryFrom<$value> for $type {
            type Error = $error;

            fn try_from(value: $value) -> ::core::result::Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl ::core::convert::From<$type> for $value {
            fn from(value: $type) -> Self {
                value.$accessor()
            }
        }
    };
}

/// Implements the conversions and number formats of a checked integer.
///
/// `checked_integer_traits!(Type, integer, accessor, Error)` needs the same
/// methods as [`checked_value_traits!`]. It implements the conversions of that
/// macro and `Binary`, `Octal`, `LowerHex` and `UpperHex`, which format the
/// integer.
///
/// `Display` stays with the type, because a number often has a unit or a fixed
/// width. Add a plain number with [`forward_formats!`].
///
/// ```
/// use checked_newtype::{checked_integer_traits, forward_formats};
///
/// #[derive(Clone, Copy, Debug, PartialEq)]
/// struct Slot(u8);
///
/// #[derive(Debug, PartialEq)]
/// struct SlotError(u8);
///
/// impl Slot {
///     const fn new(value: u8) -> Result<Self, SlotError> {
///         if value < 5 { Ok(Self(value)) } else { Err(SlotError(value)) }
///     }
///
///     const fn get(self) -> u8 {
///         self.0
///     }
/// }
///
/// checked_integer_traits!(Slot, u8, get, SlotError);
/// forward_formats!(Slot, get: Display);
///
/// let slot = Slot::try_from(4)?;
/// assert_eq!(u8::from(slot), 4);
/// assert_eq!(format!("{slot} {slot:#05b}"), "4 0b100");
/// assert_eq!(Slot::try_from(5), Err(SlotError(5)));
/// # Ok::<(), SlotError>(())
/// ```
#[macro_export]
macro_rules! checked_integer_traits {
    ($type:ty, $integer:ty, $accessor:ident, $error:ty) => {
        $crate::checked_value_traits!($type, $integer, $accessor, $error);
        $crate::forward_formats!($type, $accessor: Binary, Octal, LowerHex, UpperHex);
    };
}

/// Implements the conversions and number formats of an integer newtype that
/// accepts every value.
///
/// `full_range_integer_traits!(Type, integer, accessor)` needs a tuple struct
/// `Type(integer)` and a method `accessor` that returns the integer. It
/// implements `From<integer>` for `Type`, `From<Type>` for `integer`, `Binary`,
/// `Octal`, `LowerHex` and `UpperHex`.
///
/// ```
/// use checked_newtype::full_range_integer_traits;
///
/// #[derive(Clone, Copy, Debug, PartialEq)]
/// struct Flags(u16);
///
/// impl Flags {
///     const fn bits(self) -> u16 {
///         self.0
///     }
/// }
///
/// full_range_integer_traits!(Flags, u16, bits);
///
/// let flags = Flags::from(0x8001);
/// assert_eq!(u16::from(flags), 0x8001);
/// assert_eq!(format!("{flags:#018b}"), "0b1000000000000001");
/// ```
#[macro_export]
macro_rules! full_range_integer_traits {
    ($type:ty, $integer:ty, $accessor:ident) => {
        impl ::core::convert::From<$integer> for $type {
            fn from(value: $integer) -> Self {
                Self(value)
            }
        }

        impl ::core::convert::From<$type> for $integer {
            fn from(value: $type) -> Self {
                value.$accessor()
            }
        }

        $crate::forward_formats!($type, $accessor: Binary, Octal, LowerHex, UpperHex);
    };
}

/// Implements `Eq`, `Ord`, `PartialOrd` and `Hash` for a newtype of a float.
///
/// `finite_float_traits!(Type, accessor)` needs a derived `PartialEq` and a
/// method `accessor` that returns the `f32` or `f64`. The type must never hold
/// NaN. The order is the numeric order; `0.0` and `-0.0` are equal and have the
/// same hash.
///
/// ```
/// use checked_newtype::finite_float_traits;
///
/// #[derive(Clone, Copy, Debug, PartialEq)]
/// struct Volts(f64);
///
/// impl Volts {
///     fn new(value: f64) -> Option<Self> {
///         value.is_finite().then_some(Self(value))
///     }
///
///     const fn get(self) -> f64 {
///         self.0
///     }
/// }
///
/// finite_float_traits!(Volts, get);
///
/// let readings = [12.1, 13.8, f64::NAN, 13.2];
/// let highest = readings.into_iter().filter_map(Volts::new).max();
/// assert_eq!(highest, Volts::new(13.8));
/// ```
#[macro_export]
macro_rules! finite_float_traits {
    ($type:ty, $accessor:ident) => {
        impl ::core::cmp::Eq for $type {}

        impl ::core::cmp::Ord for $type {
            fn cmp(&self, other: &Self) -> ::core::cmp::Ordering {
                // The sum of -0.0 and 0.0 is 0.0; other values do not change.
                (self.$accessor() + 0.0).total_cmp(&(other.$accessor() + 0.0))
            }
        }

        impl ::core::cmp::PartialOrd for $type {
            fn partial_cmp(&self, other: &Self) -> ::core::option::Option<::core::cmp::Ordering> {
                ::core::option::Option::Some(::core::cmp::Ord::cmp(self, other))
            }
        }

        impl ::core::hash::Hash for $type {
            fn hash<H: ::core::hash::Hasher>(&self, state: &mut H) {
                ::core::hash::Hash::hash(&(self.$accessor() + 0.0).to_bits(), state);
            }
        }
    };
}

/// Implements the text conversions and `Display` of a checked text.
///
/// `checked_text_traits!(Type, Error)` needs
/// `Type::new(&str) -> Result<Type, Error>` and `Type::as_str(&self) -> &str`.
/// It implements:
///
/// - `FromStr` and `TryFrom<&str>`, which are `new`
/// - `AsRef<str>` and `Display`, which are `as_str`; `Display` keeps to the
///   width, fill and precision of the caller
///
/// The type may store its text in any form, for example as bytes or in upper
/// case. [`checked_string_traits!`] adds the conversions of a type that stores
/// a `String`.
///
/// ```
/// use checked_newtype::checked_text_traits;
///
/// #[derive(Debug, PartialEq)]
/// struct Side(&'static str);
///
/// #[derive(Debug, PartialEq)]
/// struct SideError;
///
/// impl Side {
///     const fn new(value: &str) -> Result<Self, SideError> {
///         match value.as_bytes() {
///             b"a" | b"A" => Ok(Self("A")),
///             b"b" | b"B" => Ok(Self("B")),
///             _ => Err(SideError),
///         }
///     }
///
///     const fn as_str(&self) -> &str {
///         self.0
///     }
/// }
///
/// checked_text_traits!(Side, SideError);
///
/// let side: Side = "b".parse()?;
/// assert_eq!(side.as_ref(), "B");
/// assert_eq!(format!("{side:>3}"), "  B");
/// assert_eq!(Side::try_from("c"), Err(SideError));
/// # Ok::<(), SideError>(())
/// ```
#[macro_export]
macro_rules! checked_text_traits {
    ($type:ty, $error:ty) => {
        impl ::core::convert::AsRef<str> for $type {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl ::core::str::FromStr for $type {
            type Err = $error;

            fn from_str(value: &str) -> ::core::result::Result<Self, Self::Err> {
                Self::new(value)
            }
        }

        impl ::core::convert::TryFrom<&str> for $type {
            type Error = $error;

            fn try_from(value: &str) -> ::core::result::Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        $crate::forward_formats!($type, as_str: Display);
    };
}

/// Implements the text conversions and `Display` of a checked `String`.
///
/// `checked_string_traits!(Type, Error)` needs a tuple struct `Type(String)`
/// with `new` and `as_str` as in [`checked_text_traits!`], and with
/// `Type::validate(&str) -> Result<(), Error>`, the whole check of `new`. It
/// implements the traits of [`checked_text_traits!`] and:
///
/// - `TryFrom<String>`, which is `validate` and keeps the allocation
/// - `From<Type>` for `String`, which returns the stored text
///
/// A type whose `new` changes the text, for example to upper case, uses
/// [`checked_text_traits!`] instead.
///
/// ```
/// use checked_newtype::checked_string_traits;
///
/// #[derive(Debug, PartialEq)]
/// struct Name(String);
///
/// #[derive(Debug, PartialEq)]
/// struct EmptyName;
///
/// impl Name {
///     fn new(value: &str) -> Result<Self, EmptyName> {
///         Self::validate(value)?;
///         Ok(Self(value.to_owned()))
///     }
///
///     const fn validate(value: &str) -> Result<(), EmptyName> {
///         if value.is_empty() { Err(EmptyName) } else { Ok(()) }
///     }
///
///     fn as_str(&self) -> &str {
///         &self.0
///     }
/// }
///
/// checked_string_traits!(Name, EmptyName);
///
/// let name = Name::try_from(String::from("repeater"))?;
/// assert_eq!(name.to_string(), "repeater");
/// assert_eq!(String::from(name), "repeater");
/// assert_eq!("".parse::<Name>(), Err(EmptyName));
/// # Ok::<(), EmptyName>(())
/// ```
#[macro_export]
macro_rules! checked_string_traits {
    ($type:ty, $error:ty) => {
        $crate::checked_text_traits!($type, $error);

        impl ::core::convert::TryFrom<$crate::__private::String> for $type {
            type Error = $error;

            fn try_from(
                value: $crate::__private::String,
            ) -> ::core::result::Result<Self, Self::Error> {
                Self::validate(&value)?;
                Ok(Self(value))
            }
        }

        impl ::core::convert::From<$type> for $crate::__private::String {
            fn from(value: $type) -> Self {
                value.0
            }
        }
    };
}
