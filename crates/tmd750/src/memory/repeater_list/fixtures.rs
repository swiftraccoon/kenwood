//! Stored records for the tests of the repeater and hotspot lists: five
//! repeaters of a radio's list, with every pair of hemispheres, and an empty
//! slot.

use super::REPEATER_RECORD_SIZE;

/// Slot 0 of the radio's list: Akihabara, JP1YLA A, north and east.
pub(in crate::memory) const AKIHABARA: &str = "416b6968616261726100000000000000546f6b796f00000000000000000000004a5031594c4120414a5031594c4120478032e319404b4c002329e4258b2e6009f3015c02ffff0000000000eeffff0100";
/// Slot 1: Hamacyo, JP1YIU A, with an exact position.
pub(in crate::memory) const HAMACYO: &str = "48616d6163796f000000000000000000546f6b796f00000000000000000000004a503159495520414a50315949552047006be419404b4c002329d0078b2f5c12f3025c02ffff0000000000ea00000200";
/// Slot 221: Reykjavik, TF3RPI B, north and west.
pub(in crate::memory) const REYKJAVIK: &str = "5265796b6a6176696b000000000000004361706974616c00000000000000000054463352504920425446335250492047b01a391a404b4c003f3abc1b1526c800fb013c01ffff021e470000eedc00de00";
/// Slot 97: Farm Ozondjisse, V53DV C, south and east.
pub(in crate::memory) const OZONDJISSE: &str = "4661726d204f7a6f6e646a697373650045726f6e676f000000000000000000005635334456202043563533445620204700aead08c0270900150c1c2510110019f7013c01ffff010a140000ee60006200";
/// Slot 1410: Buenos Aires, LU3AOC B, south and west.
pub(in crate::memory) const BUENOS_AIRES: &str = "4275656e6f73204169726573000000004275656e6f73204169726573000000004c5533414f4320424c5533414f43204770cfec19404b4c00222498083a169821ff012c02ffff043cc70000ee81058305";
/// A slot without a repeater.
pub(super) const UNUSED: &str = "000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000ffffffffffffffff0000000000000000fbffffffffffffffffff00f0ffffffff";

/// The bytes of the record that `hex` spells.
pub(in crate::memory) fn bytes(
    hex: &str,
) -> Result<[u8; REPEATER_RECORD_SIZE], Box<dyn std::error::Error>> {
    let raw = (0..hex.len())
        .step_by(2)
        .map(|index| {
            let digits = hex.get(index..index + 2).ok_or("an even digit count")?;
            Ok(u8::from_str_radix(digits, 16)?)
        })
        .collect::<Result<Vec<u8>, Box<dyn std::error::Error>>>()?;
    Ok(raw
        .try_into()
        .map_err(|_raw: Vec<u8>| "a record is 80 bytes")?)
}

/// The stored form of two slots; `None` is `FFFF`.
pub(super) fn slots(first: Option<u16>, second: Option<u16>) -> [u8; 4] {
    let [a, b] = first.unwrap_or(u16::MAX).to_le_bytes();
    let [c, d] = second.unwrap_or(u16::MAX).to_le_bytes();
    [a, b, c, d]
}

/// The bytes of the record that `hex` spells, between these slots.
pub(super) fn linked(
    hex: &str,
    previous: Option<u16>,
    next: Option<u16>,
) -> Result<[u8; REPEATER_RECORD_SIZE], Box<dyn std::error::Error>> {
    let mut raw = bytes(hex)?;
    *raw.last_chunk_mut().ok_or("the slots beside it")? = slots(previous, next);
    Ok(raw)
}
