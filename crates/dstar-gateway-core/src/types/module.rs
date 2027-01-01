//! The module letters of reflectors, repeaters and stations.

use std::fmt;
use std::str::FromStr;

use checked_newtype::forward_formats;

use super::type_error::TypeError;

/// The letter of a module, `A` to `Z`.
///
/// A reflector has several modules, and the stations that are linked to the
/// same one hear each other. The radios of a repeater have such letters, too.
///
/// ```
/// use dstar_gateway_core::Module;
///
/// assert_eq!(Module::try_from('C')?, Module::C);
/// assert_eq!("c".parse::<Module>()?, Module::C);
/// assert_eq!(Module::C.to_string(), "C");
/// # Ok::<(), dstar_gateway_core::TypeError>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[doc(alias = "channel-module")]
#[doc(alias = "module-letter")]
pub struct Module(u8);

impl Module {
    /// Module A.
    pub const A: Self = Self(b'A');
    /// Module B.
    pub const B: Self = Self(b'B');
    /// Module C.
    pub const C: Self = Self(b'C');
    /// Module D.
    pub const D: Self = Self(b'D');
    /// Module E.
    pub const E: Self = Self(b'E');
    /// Module F.
    pub const F: Self = Self(b'F');
    /// Module G.
    pub const G: Self = Self(b'G');
    /// Module H.
    pub const H: Self = Self(b'H');
    /// Module I.
    pub const I: Self = Self(b'I');
    /// Module J.
    pub const J: Self = Self(b'J');
    /// Module K.
    pub const K: Self = Self(b'K');
    /// Module L.
    pub const L: Self = Self(b'L');
    /// Module M.
    pub const M: Self = Self(b'M');
    /// Module N.
    pub const N: Self = Self(b'N');
    /// Module O.
    pub const O: Self = Self(b'O');
    /// Module P.
    pub const P: Self = Self(b'P');
    /// Module Q.
    pub const Q: Self = Self(b'Q');
    /// Module R.
    pub const R: Self = Self(b'R');
    /// Module S.
    pub const S: Self = Self(b'S');
    /// Module T.
    pub const T: Self = Self(b'T');
    /// Module U.
    pub const U: Self = Self(b'U');
    /// Module V.
    pub const V: Self = Self(b'V');
    /// Module W.
    pub const W: Self = Self(b'W');
    /// Module X.
    pub const X: Self = Self(b'X');
    /// Module Y.
    pub const Y: Self = Self(b'Y');
    /// Module Z.
    pub const Z: Self = Self(b'Z');

    /// The letter as a character.
    #[must_use]
    pub const fn as_char(self) -> char {
        self.0 as char
    }

    /// The letter as its ASCII byte.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        self.0
    }
}

forward_formats!(Module, as_char: Display);

impl fmt::Debug for Module {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Module")
            .field(&self.as_char())
            .finish()
    }
}

/// Takes a capital letter.
///
/// # Errors
///
/// [`TypeError::InvalidModule`] for every other character.
impl TryFrom<char> for Module {
    type Error = TypeError;

    fn try_from(letter: char) -> Result<Self, Self::Error> {
        u8::try_from(letter)
            .ok()
            .filter(u8::is_ascii_uppercase)
            .map(Self)
            .ok_or(TypeError::InvalidModule { got: letter })
    }
}

/// Takes a capital letter as its ASCII byte, as it stands in a packet.
///
/// # Errors
///
/// [`TypeError::InvalidModule`] for every other byte.
impl TryFrom<u8> for Module {
    type Error = TypeError;

    fn try_from(byte: u8) -> Result<Self, Self::Error> {
        Self::try_from(char::from(byte))
    }
}

/// Reads one letter in upper or lower case, as people type it.
///
/// # Errors
///
/// [`TypeError::InvalidModuleLength`] for text that is not one byte long, and
/// [`TypeError::InvalidModule`] for a byte that is no letter.
impl FromStr for Module {
    type Err = TypeError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.as_bytes() {
            [letter] => Self::try_from(letter.to_ascii_uppercase()),
            bytes => Err(TypeError::InvalidModuleLength { got: bytes.len() }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_module_is_a_capital_letter() -> TestResult {
        for letter in 'A'..='Z' {
            let module = Module::try_from(letter)?;
            assert_eq!(module.as_char(), letter, "the character");
            assert_eq!(Module::try_from(module.as_byte())?, module, "the byte");
            let debug = format!("Module({letter:?})");
            assert_eq!(format!("{module:?}"), debug, "the debug form");
        }
        for got in ['a', '1', '@', '[', '\u{c4}', '\u{141}'] {
            assert_eq!(
                Module::try_from(got),
                Err(TypeError::InvalidModule { got }),
                "{got:?}"
            );
        }
        for byte in [0, b'@', b'[', b'a', 0xC4] {
            assert_eq!(
                Module::try_from(byte),
                Err(TypeError::InvalidModule {
                    got: char::from(byte)
                }),
                "{byte:#04X}"
            );
        }
        Ok(())
    }

    #[test]
    fn text_is_one_letter_in_either_case() -> TestResult {
        for (text, module) in [("C", Module::C), ("c", Module::C), ("z", Module::Z)] {
            assert_eq!(text.parse::<Module>()?, module, "{text:?}");
        }
        for (text, error) in [
            ("", TypeError::InvalidModuleLength { got: 0 }),
            ("CC", TypeError::InvalidModuleLength { got: 2 }),
            (" C", TypeError::InvalidModuleLength { got: 2 }),
            ("\u{c4}", TypeError::InvalidModuleLength { got: 2 }),
            ("1", TypeError::InvalidModule { got: '1' }),
        ] {
            assert_eq!(text.parse::<Module>(), Err(error), "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn a_module_displays_its_letter() {
        assert_eq!(Module::C.to_string(), "C", "alone");
        assert_eq!(format!("{:>3}", Module::C), "  C", "padded");
    }
}
