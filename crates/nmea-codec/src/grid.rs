//! The Maidenhead locator system.

use std::fmt;

use crate::position::Position;

/// The part of the earth that a position is in, by the Maidenhead locator
/// system: `JN58TD` for example.
///
/// | Characters | Name a part of | Degrees of longitude | Degrees of latitude |
/// |---|---|---|---|
/// | `JN` | the earth | 20 | 10 |
/// | `58` | `JN` | 2 | 1 |
/// | `TD` | `JN58` | 1/12 | 1/24 |
///
/// The longitude comes first in each pair, and both are counted from the south
/// pole and the 180th meridian. A position on a border is in the part to the
/// north or east of it, and the north pole is in the part to the south.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[doc(alias("grid square", "Maidenhead", "QTH locator"))]
pub struct GridLocator {
    characters: [u8; 6],
}

impl GridLocator {
    /// The smallest parts from pole to pole, and around the earth: 18 letters,
    /// 10 digits and 24 letters.
    const PARTS: u16 = 18 * 10 * 24;

    pub(crate) fn of(position: Position) -> Self {
        let east = whole((position.longitude.degrees() + 180.0) * 12.0) % Self::PARTS;
        let north = whole((position.latitude.degrees() + 90.0) * 24.0).min(Self::PARTS - 1);
        let [first, third, fifth] = characters(east);
        let [second, fourth, sixth] = characters(north);
        Self {
            characters: [first, second, third, fourth, fifth, sixth],
        }
    }

    /// The six characters, with capital letters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        str::from_utf8(&self.characters).unwrap_or_default()
    }

    /// The first four characters.
    #[must_use]
    pub fn square(&self) -> &str {
        self.as_str().get(..4).unwrap_or_default()
    }
}

/// Writes [`GridLocator::as_str`].
impl fmt::Display for GridLocator {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(self.as_str())
    }
}

/// The whole parts in `parts`, which is 0 to [`GridLocator::PARTS`].
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a position has 0 to 4,320 parts"
)]
fn whole(parts: f64) -> u16 {
    // In floating point a whole number of parts can come out just below it.
    (parts + 1e-9) as u16
}

/// The letter, digit and letter of one coordinate.
const fn characters(parts: u16) -> [u8; 3] {
    let [letter, _] = (parts / 240).to_le_bytes();
    let [digit, _] = (parts / 24 % 10).to_le_bytes();
    let [last_letter, _] = (parts % 24).to_le_bytes();
    [b'A' + letter, b'0' + digit, b'A' + last_letter]
}
