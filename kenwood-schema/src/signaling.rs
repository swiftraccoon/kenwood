//! The tones and digital codes that a channel selects by an index.

/// The 50 CTCSS tones in tenths of a hertz, in the order of their index.
///
/// Index 0 is 67.0 Hz and index 49 is 254.1 Hz. Both radios store and send the
/// index.
pub const CTCSS_DECIHERTZ: [u16; 50] = [
    670, 693, 719, 744, 770, 797, 825, 854, 885, 915, // 0 to 9
    948, 974, 1000, 1035, 1072, 1109, 1148, 1188, 1230, 1273, // 10 to 19
    1318, 1365, 1413, 1462, 1514, 1567, 1598, 1622, 1655, 1679, // 20 to 29
    1713, 1738, 1773, 1799, 1835, 1862, 1899, 1928, 1966, 1995, // 30 to 39
    2035, 2065, 2107, 2181, 2257, 2291, 2336, 2418, 2503, 2541, // 40 to 49
];

/// The 104 DCS codes as they are printed, in the order of their index.
///
/// Index 0 is `D023`, here the number 23, and index 103 is `D754`. Both radios
/// store and send the index.
pub const DCS_CODES: [u16; 104] = [
    23, 25, 26, 31, 32, 36, 43, 47, 51, 53, 54, 65, 71, 72, 73, 74, 114, 115, 116, 122, 125, 131,
    132, 134, 143, 145, 152, 155, 156, 162, 165, 172, 174, 205, 212, 223, 225, 226, 243, 244, 245,
    246, 251, 252, 255, 261, 263, 265, 266, 271, 274, 306, 311, 315, 325, 331, 332, 343, 346, 351,
    356, 364, 365, 371, 411, 412, 413, 423, 431, 432, 445, 446, 452, 454, 455, 462, 464, 465, 466,
    503, 506, 516, 523, 526, 532, 546, 565, 606, 612, 624, 627, 631, 632, 654, 662, 664, 703, 712,
    723, 731, 732, 734, 743, 754,
];

/// Return the CTCSS tone at `index` in tenths of a hertz, or `None` from 50 on.
///
/// ```
/// use kenwood_schema::ctcss_decihertz;
///
/// assert_eq!(ctcss_decihertz(8), Some(885)); // 88.5 Hz
/// assert_eq!(ctcss_decihertz(50), None);
/// ```
#[must_use]
pub const fn ctcss_decihertz(index: u8) -> Option<u16> {
    entry(&CTCSS_DECIHERTZ, index)
}

/// Return the DCS code at `index` as it is printed, or `None` from 104 on.
///
/// ```
/// use kenwood_schema::dcs_code;
///
/// assert_eq!(dcs_code(0), Some(23)); // D023
/// assert_eq!(dcs_code(104), None);
/// ```
#[must_use]
pub const fn dcs_code(index: u8) -> Option<u16> {
    entry(&DCS_CODES, index)
}

/// `slice::get`, which a `const fn` cannot call.
const fn entry(table: &[u16], index: u8) -> Option<u16> {
    match table.split_at_checked(index as usize) {
        Some((_, &[value, ..])) => Some(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
