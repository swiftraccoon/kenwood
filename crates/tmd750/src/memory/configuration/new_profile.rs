//! What each profile of a new TM-D750A holds.
//!
//! The radio stores it when it starts for the first time, the same with
//! firmware 1.02 and 1.03. The addresses are those of PM Off. A byte that is in
//! none of the lists here is zero.

use crate::types::{PROFILE_STRIDE, Profile};

/// The type of the radio that holds this.
pub(super) const RADIO_TYPE: &str = "K,2,1";

/// Where PM Off begins.
pub(super) const START: u32 = 0x5_0000;

/// Where the Power-on Message is.
const POWER_ON_MESSAGE: u32 = 0x5_0570;

/// The bytes that are `0xFF`, from an address up to another one.
const UNSET: [(u32, u32); 49] = [
    (0x5_004C, 0x5_0100),
    (0x5_016F, 0x5_018A),
    (0x5_01A4, 0x5_01B0),
    (0x5_01B2, 0x5_01BA),
    (0x5_01C0, 0x5_0200),
    // Eight bytes after the record of each VFO band.
    (0x5_0228, 0x5_0230),
    (0x5_0258, 0x5_0260),
    (0x5_0288, 0x5_0290),
    (0x5_02B8, 0x5_0300),
    (0x5_0328, 0x5_0330),
    (0x5_0358, 0x5_0360),
    (0x5_0388, 0x5_0390),
    (0x5_03B8, 0x5_03C0),
    (0x5_03E8, 0x5_0400),
    (0x5_0428, 0x5_0430),
    (0x5_0458, 0x5_0460),
    (0x5_0551, 0x5_056F),
    (0x5_0593, 0x5_0600),
    (0x5_060A, 0x5_0610),
    (0x5_0626, 0x5_0630),
    (0x5_0646, 0x5_0650),
    (0x5_0666, 0x5_0670),
    (0x5_0686, 0x5_0690),
    (0x5_06A6, 0x5_06B0),
    (0x5_06B4, 0x5_0700),
    (0x5_0718, 0x5_071F),
    (0x5_074B, 0x5_0750),
    (0x5_077B, 0x5_0780),
    (0x5_07AB, 0x5_07B0),
    (0x5_07DB, 0x5_0800),
    (0x5_082B, 0x5_0861),
    (0x5_08EC, 0x5_0900),
    (0x5_091D, 0x5_0960),
    (0x5_0996, 0x5_09A0),
    (0x5_0D6B, 0x5_0E00),
    (0x5_0EC4, 0x5_0F00),
    (0x5_0F15, 0x5_0F20),
    (0x5_0F22, 0x5_0F60),
    (0x5_0FC5, 0x5_0FD0),
    (0x5_0FE0, 0x5_1000),
    (0x5_1003, 0x5_1008),
    (0x5_1070, 0x5_1080),
    (0x5_10A8, 0x5_1100),
    (0x5_188B, 0x5_1900),
    (0x5_19C2, 0x5_1A00),
    (0x5_1AC2, 0x5_1B00),
    (0x5_1BC2, 0x5_1C00),
    (0x5_1CC2, 0x5_1D00),
    (0x5_1DC3, 0x5_1E00),
];

/// The web address of the list of reflectors. The radio has it four times, and
/// the settings use the first one.
const REFLECTORS: &[u8] =
    b"https://www.kenwood.com/jp/products/amateur/mobile/image/xlx_hostfile.txt";

/// The web address of the list of repeaters.
const REPEATERS: &[u8] =
    b"https://www.kenwood.com/jp/products/amateur/mobile/image/DPlus_Hosts.txt";

/// The record of a band in DR mode: 144 MHz, `CQCQCQ`, and no repeater.
const DR_RECORD: &[u8] =
    b"\x00\x44\x95\x08\xC0\x27\x09\x00\x22\x41\0\x08\x08\0\x80CQCQCQ\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";

/// All other bytes, with the address of the first one. A later piece can change
/// a byte of an earlier one.
const STORED: &[(u32, &[u8])] = &[
    (0x5_0001, b"\xFF"),
    // What the bands use, and their state: see `memory::vfo`.
    (0x5_0100, &record(144_000_000, 600_000, 0x22, 0x01)),
    (0x5_0128, &record(440_000_000, 5_000_000, 0x99, 0x01)),
    (0x5_0154, b"\x01"),
    (0x5_015B, b"\x02\0\0\0\xFF"),
    (0x5_0164, b"\x08"),
    (0x5_016B, b"\x02"),
    (0x5_0194, b"\x0A"),
    (0x5_019C, b"\x02\0\xFF"),
    // The repeaters and hotspots: see `memory::dr`.
    (0x5_01BC, b"\xFF"),
    // The VFO bands of band A, then those of band B.
    (0x5_0200, &record(118_000_000, 0, 0x66, 0x21)),
    (0x5_0230, &record(144_000_000, 600_000, 0x22, 0x01)),
    (0x5_0260, &record(223_000_000, 1_600_000, 0x88, 0x01)),
    (0x5_0290, &record(440_000_000, 5_000_000, 0x99, 0x01)),
    (0x5_0300, &record(118_000_000, 0, 0x66, 0x21)),
    (0x5_0330, &record(144_000_000, 600_000, 0x22, 0x01)),
    (0x5_0360, &record(180_750_000, 0, 0xBB, 0x01)),
    (0x5_0390, &record(223_000_000, 1_600_000, 0x88, 0x01)),
    (0x5_03C0, &record(440_000_000, 5_000_000, 0x99, 0x01)),
    (0x5_0400, &record(475_750_000, 0, 0xBB, 0x01)),
    // The DR records of band A and band B.
    (0x5_0430, DR_RECORD),
    (0x5_0460, DR_RECORD),
    // The limits of the VFO bands in the same order.
    (0x5_0488, &limits(108, 136)),
    (0x5_0490, &limits(136, 174)),
    (0x5_0498, &limits(216, 260)),
    (0x5_04A0, &limits(410, 470)),
    (0x5_04A8, &limits(108, 136)),
    (0x5_04B0, &limits(136, 174)),
    (0x5_04B8, &limits(174, 216)),
    (0x5_04C0, &limits(216, 410)),
    (0x5_04C8, &limits(410, 470)),
    (0x5_04D0, &limits(470, 524)),
    // The step and the mode of band B in each segment.
    (
        0x5_04DA,
        b"\x06\x02\x02\0\x02\0\x02\0\x0B\0\x06\0\x08\0\x06\0\x06\0\x06\0\x06\0\x06\0\x06\0\x06\0\
          \x09\0\x06\0\x0B\0\xFF\xFF\xFF\xFF",
    ),
    // The settings.
    (0x5_0503, b"\x0A\x01\x01\0\x02\0\x02\x05\x02"),
    (
        0x5_0513,
        b"\x01\0\0\x04\x01\0\x01\x02\0\0\0\x02\x01\0\x07\x02",
    ),
    (
        0x5_0526,
        b"\x09\x09\x09\x09\x09\x09\x09\x09\x09\x01\x04\0\x04\x06\0\0\x01\x1A\x1B\x22$#%\0$\x03",
    ),
    (0x5_054D, b"\x01\0\x01"),
    (0x5_0580, b"TM-D750"),
    (0x5_0600, b"\x01\0\0\x11\0\0\x0A\0\x01"),
    (0x5_061C, b"\x0B"),
    (0x5_063C, b"\x0B"),
    (0x5_065C, b"\x0B"),
    (0x5_067C, b"\x0B"),
    (0x5_069C, b"\x0B"),
    (0x5_06B0, b"\x05"),
    (0x5_0700, b"NOCALL"),
    (0x5_070D, b"\x02\0\x06"),
    (0x5_0714, b"\x0C\x01\0\x02"),
    (0x5_074A, b"\x04"),
    (0x5_077A, b"\x04"),
    (0x5_07AA, b"\x04"),
    (0x5_07DA, b"\x04"),
    (0x5_082A, b"\x04"),
    (
        0x5_0866,
        b"\x7F/>\xFF\x02\x02\x01\x01\x05F\x1Ex\x1C\x1A<\0\x01\x02\x01\x02",
    ),
    (0x5_087F, b"\x02"),
    (0x5_096D, b"\x1C"),
    (0x5_09A1, b"TEMP"),
    (0x5_09AC, b"\x02\xFF\xFF\xFF\0\x01"),
    (0x5_09F5, b"*"),
    (0x5_09FE, b"\xFF\xFF"),
    (0x5_0D00, b"ALL,QST,CQ,KWD"),
    (0x5_0D5F, b"\x01"),
    (0x5_0D69, b"\x02\x02"),
    (0x5_0E08, b"\x0B"),
    (0x5_0E13, b"\x01/E"),
    (0x5_0E48, b"\x0B"),
    (0x5_0E53, b"\x01/E"),
    (0x5_0E88, b"\x0B"),
    (0x5_0E93, b"\x01/E"),
    (0x5_0F00, b"\x01\0\0\x19\x01"),
    (0x5_0F0B, b"\x11\0\x01\x01\x01\x03"),
    (0x5_0F14, b"\x01"),
    (0x5_0FD0, b"TM-D750"),
    // The DV Gateway, with a record of its own for Terminal Mode, in which the
    // last piece is the kind of the destination: see
    // `memory::gateway_destination`.
    (0x5_1050, b"DIRECT\0\0DIRECT\0\0CQCQCQ\0\0CQCQCQ"),
    (0x5_1080, &record(150_000_000, 0, 0x22, 0x41)),
    (0x5_108E, b"\x9C"),
    // The network.
    (0x5_1402, b"\x01"),
    (
        0x5_1409,
        b"\x03\0\0\x01\x01\x01\x01\x01\x01\x01\x01\x01\x01\0\0\x01\0\x02",
    ),
    (
        0x5_1429,
        b"\x01\x01\0\0\x01\x01\x01\0\x09\x06\0\0\x04\0\x01\x01\0\xA8\xC0\0\xFF\xFF\xFF",
    ),
    (0x5_1804, b"\x01"),
    (0x5_1808, b"time.nist.gov"),
    (0x5_1889, b"\x01"),
    (0x5_1901, REFLECTORS),
    (0x5_1A01, REFLECTORS),
    (0x5_1B01, REFLECTORS),
    (0x5_1C01, REFLECTORS),
    (0x5_1D02, REPEATERS),
];

/// The record of a band, as [`StoredChannel`](crate::types::StoredChannel) has
/// it: the frequency and the offset in hertz, both steps, and the mode.
const fn record(frequency: u32, offset: u32, steps: u8, mode: u8) -> [u8; 40] {
    let [f0, f1, f2, f3] = frequency.to_le_bytes();
    let [o0, o1, o2, o3] = offset.to_le_bytes();
    let first = [f0, f1, f2, f3, o0, o1, o2, o3, steps, mode];
    let mut record = *b"\0\0\0\0\0\0\0\0\0\0\0\x08\x08\0\0CQCQCQ\0\0DIRECT\0\0DIRECT\0\0\0";
    record.split_at_mut(first.len()).0.copy_from_slice(&first);
    record
}

/// The limits of a VFO band: the lowest megahertz, and the first one above.
const fn limits(lower: u32, end: u32) -> [u8; 8] {
    let [l0, l1, l2, l3] = (lower * 1_000_000).to_le_bytes();
    let [e0, e1, e2, e3] = (end * 1_000_000).to_le_bytes();
    [l0, l1, l2, l3, e0, e1, e2, e3]
}

/// All bytes of `profile`, from its first one on.
pub(super) fn bytes(profile: Profile) -> Vec<u8> {
    let mut bytes = vec![0; PROFILE_STRIDE as usize];
    for (start, end) in UNSET {
        at(&mut bytes, start, (end - start) as usize).fill(0xFF);
    }
    let message = (POWER_ON_MESSAGE, power_on_message(profile));
    for (start, stored) in STORED.iter().chain([&message]) {
        at(&mut bytes, *start, stored.len()).copy_from_slice(stored);
    }
    bytes
}

/// The one text that is not the same in each profile.
const fn power_on_message(profile: Profile) -> &'static [u8] {
    match profile {
        Profile::PmOff => b"HELLO !!",
        Profile::Pm1 => b"PM 1",
        Profile::Pm2 => b"PM 2",
        Profile::Pm3 => b"PM 3",
        Profile::Pm4 => b"PM 4",
        Profile::Pm5 => b"PM 5",
    }
}

/// The `len` bytes of a profile at the address `start` of PM Off.
fn at(bytes: &mut [u8], start: u32, len: usize) -> &mut [u8] {
    let start = (start - START) as usize;
    bytes
        .get_mut(start..start + len)
        .unwrap_or_else(|| unreachable!("the lists have only addresses of a profile"))
}
