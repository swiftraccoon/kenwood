//! Every macro in a crate without `std` and without a name for `alloc`.

#![no_std]

use checked_newtype::{
    checked_integer_traits, checked_string_traits, checked_text_traits, checked_value_traits,
    finite_float_traits, forward_formats, full_range_integer_traits,
};

/// The value that a constructor refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Refused(i32);

impl core::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(formatter, "{} is refused", self.0)
    }
}

impl core::error::Error for Refused {}

/// A temperature that is never above 100 degrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Degrees(i16);

impl Degrees {
    fn new(value: i16) -> Result<Self, Refused> {
        if value <= 100 {
            Ok(Self(value))
        } else {
            Err(Refused(i32::from(value)))
        }
    }

    const fn get(self) -> i16 {
        self.0
    }
}

checked_integer_traits!(Degrees, i16, get, Refused);
forward_formats!(Degrees, get: Display, LowerExp, UpperExp);

/// Eight flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Flags(u8);

impl Flags {
    const fn bits(self) -> u8 {
        self.0
    }
}

full_range_integer_traits!(Flags, u8, bits);

/// A finite voltage.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Volts(f32);

impl Volts {
    const fn new(value: f32) -> Result<Self, Refused> {
        if value.is_finite() {
            Ok(Self(value))
        } else {
            Err(Refused(0))
        }
    }

    const fn get(self) -> f32 {
        self.0
    }
}

checked_value_traits!(Volts, f32, get, Refused);
finite_float_traits!(Volts, get);

/// Two letters, stored as bytes in upper case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pair([u8; 2]);

impl Pair {
    const fn new(value: &str) -> Result<Self, Refused> {
        match *value.as_bytes() {
            [first, second] if first.is_ascii_alphabetic() && second.is_ascii_alphabetic() => {
                Ok(Self([
                    first.to_ascii_uppercase(),
                    second.to_ascii_uppercase(),
                ]))
            }
            _ => Err(Refused(0)),
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.0).unwrap_or_default()
    }
}

checked_text_traits!(Pair, Refused);

// `alloc` is declared in the modules that name it and not at the root, so that
// the macro calls at the root cannot depend on it.
mod word {
    extern crate alloc;

    use alloc::borrow::ToOwned;
    use alloc::string::String;

    use super::Refused;

    /// One to five bytes of text.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(super) struct Word(pub(super) String);

    impl Word {
        pub(super) fn new(value: &str) -> Result<Self, Refused> {
            Self::validate(value)?;
            Ok(Self(value.to_owned()))
        }

        pub(super) fn validate(value: &str) -> Result<(), Refused> {
            match value.len() {
                1..=5 => Ok(()),
                length => Err(Refused(i32::try_from(length).unwrap_or(i32::MAX))),
            }
        }

        pub(super) fn as_str(&self) -> &str {
            &self.0
        }
    }
}

checked_string_traits!(word::Word, Refused);

mod tests {
    extern crate alloc;

    use alloc::boxed::Box;
    use alloc::collections::BTreeSet;
    use alloc::format;
    use alloc::string::{String, ToString};
    use alloc::vec::Vec;
    use core::cmp::Ordering;
    use core::hash::{Hash, Hasher};

    use super::word::Word;
    use super::{Degrees, Flags, Pair, Refused, Volts};

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    #[test]
    fn integers_format_like_the_number_that_they_hold() -> TestResult {
        for raw in [-200_i16, -1, 0, 7, 100] {
            let value = Degrees::new(raw)?;
            assert_eq!(format!("{value}"), format!("{raw}"), "decimal {raw}");
            assert_eq!(format!("{value:+06}"), format!("{raw:+06}"), "sign {raw}");
            assert_eq!(format!("{value:b}"), format!("{raw:b}"), "binary {raw}");
            assert_eq!(format!("{value:#o}"), format!("{raw:#o}"), "octal {raw}");
            assert_eq!(format!("{value:#08x}"), format!("{raw:#08x}"), "hex {raw}");
            assert_eq!(format!("{value:<9X}"), format!("{raw:<9X}"), "HEX {raw}");
            assert_eq!(format!("{value:e}"), format!("{raw:e}"), "exp {raw}");
            assert_eq!(format!("{value:E}"), format!("{raw:E}"), "EXP {raw}");
        }
        Ok(())
    }

    #[test]
    fn checked_integers_convert_through_their_constructor() -> TestResult {
        for raw in [i16::MIN, 0, 100] {
            assert_eq!(i16::from(Degrees::try_from(raw)?), raw, "value {raw}");
        }
        assert_eq!(Degrees::try_from(101), Err(Refused(101)), "101 is refused");
        Ok(())
    }

    #[test]
    fn full_range_integers_keep_every_value() {
        for raw in 0..=u8::MAX {
            let flags = Flags::from(raw);
            assert_eq!(u8::from(flags), raw, "value {raw}");
            assert_eq!(format!("{flags:08b}"), format!("{raw:08b}"), "bits {raw}");
        }
    }

    /// Collects the bytes that a value gives to its hasher.
    #[derive(Default)]
    struct HashedBytes(Vec<u8>);

    impl Hasher for HashedBytes {
        fn finish(&self) -> u64 {
            0
        }

        fn write(&mut self, bytes: &[u8]) {
            self.0.extend_from_slice(bytes);
        }
    }

    fn hashed(value: Volts) -> Vec<u8> {
        let mut hasher = HashedBytes::default();
        value.hash(&mut hasher);
        hasher.0
    }

    #[test]
    fn checked_values_convert_through_their_constructor() -> TestResult {
        let volts = Volts::try_from(13.8)?;
        assert_eq!(volts, Volts::new(13.8)?, "both ways check the same");
        assert_eq!(f32::from(volts).to_bits(), 13.8_f32.to_bits(), "the value");
        assert_eq!(Volts::try_from(f32::NAN), Err(Refused(0)), "NaN is refused");
        Ok(())
    }

    #[test]
    fn floats_have_the_numeric_order() -> TestResult {
        let ascending = [f32::MIN, -1.5, -f32::MIN_POSITIVE, 0.0, 1e-40, 2.0];
        let mut set = BTreeSet::new();
        for raw in ascending.into_iter().rev() {
            assert!(set.insert(Volts::new(raw)?), "{raw} is a new value");
        }
        let sorted: Vec<f32> = set.into_iter().map(f32::from).collect();
        assert_eq!(sorted, ascending, "sorted from low to high");
        Ok(())
    }

    #[test]
    fn both_zeros_are_one_value() -> TestResult {
        let (positive, negative) = (Volts::new(0.0)?, Volts::new(-0.0)?);
        assert_eq!(positive, negative, "equality");
        assert_eq!(positive.cmp(&negative), Ordering::Equal, "order");
        assert_eq!(negative.cmp(&positive), Ordering::Equal, "reversed order");
        assert_eq!(hashed(positive), hashed(negative), "hash");
        assert_ne!(hashed(positive), hashed(Volts::new(1.0)?), "other value");
        Ok(())
    }

    #[test]
    fn texts_convert_through_their_constructor() -> TestResult {
        let pair: Pair = "ab".parse()?;
        assert_eq!(pair, Pair::try_from("AB")?, "both ways check the same");
        assert_eq!(pair.as_ref(), "AB", "the stored form");
        assert_eq!(format!("{pair:->4}|{pair:.1}"), "--AB|A", "format options");
        assert_eq!("a1".parse::<Pair>(), Err(Refused(0)), "a digit is refused");
        Ok(())
    }

    #[test]
    fn strings_keep_their_allocation() -> TestResult {
        let text = String::from("seven");
        let address = text.as_ptr();
        let word = Word::try_from(text)?;
        assert_eq!(word, "seven".parse()?, "both ways store the same");
        assert_eq!(word.to_string(), "seven", "displayed text");
        let text = String::from(word);
        assert_eq!(text, "seven", "stored text");
        assert_eq!(text.as_ptr(), address, "no copy on the way in and out");
        assert_eq!(
            Word::try_from(String::from("eleven")),
            Err(Refused(6)),
            "six letters are refused"
        );
        Ok(())
    }
}
