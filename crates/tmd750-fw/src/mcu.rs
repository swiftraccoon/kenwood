//! The deck image: the firmware of the main unit.
//!
//! A header of `0x270` bytes is followed by the payload for the ARM processor.
//! The payload starts with the exception vectors and consists of three
//! sections, each with a version. A signature can follow it.
//!
//! Offsets count from the start of the image. Subtract [`PAYLOAD_OFFSET`] for
//! an offset into the payload.
//!
//! [`crate::release`] takes a deck image out of a release.

use std::fmt;
use std::ops::Range;

use checked_newtype::forward_formats;

use crate::firmware::{DECK_HEADER_LEN, DeckHeader, array_at};
use crate::{Error, Result};

/// Offset of the payload, right after the header.
pub const PAYLOAD_OFFSET: FileOffset = FileOffset::new(0x270);
/// Offset of the marker, `0x80` bytes into the payload.
const MARKER_OFFSET: usize = 0x2F0;
/// Length of the area for the marker in bytes.
const MARKER_LEN: usize = 32;
/// The marker of a deck image.
#[cfg(any(test, feature = "testing"))]
pub(crate) const MARKER: &str = "EX-5240 Firmware";
/// Bytes of an image up to the end of the marker. No image is shorter.
pub(crate) const START_LEN: usize = MARKER_OFFSET + MARKER_LEN;

/// Define a position that counts bytes. `Display` writes it in hexadecimal
/// digits after `0x`.
macro_rules! position {
    ($(#[$attribute:meta])* pub struct $name:ident;) => {
        $(#[$attribute])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);

        impl $name {
            /// Take the number of bytes before the position.
            #[must_use]
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            /// The number of bytes before the position.
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }

            /// The position `length` bytes later, or `None` above `u64::MAX`.
            #[must_use]
            pub fn checked_add(self, length: u64) -> Option<Self> {
                self.0.checked_add(length).map(Self)
            }
        }

        impl From<$name> for u64 {
            fn from(position: $name) -> Self {
                position.get()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{:#x}", self.0)
            }
        }

        forward_formats!($name, get: Binary, Octal, LowerHex, UpperHex);
    };
}

position! {
    /// A place in an image file, in bytes from its start.
    ///
    /// A place in the memory of the program is a [`GuestAddress`].
    pub struct FileOffset;
}

impl FileOffset {
    /// The offset as an index of a slice, or `None` when it does not fit.
    #[must_use]
    pub fn to_usize(self) -> Option<usize> {
        usize::try_from(self.0).ok()
    }
}

position! {
    /// An address in the memory of the processor that runs a deck image, the
    /// guest of an emulator.
    ///
    /// A place in the image file is a [`FileOffset`].
    pub struct GuestAddress;
}

/// Address in the memory of the main unit at which section 0 of the payload
/// stands. It begins with the exception vectors, and its absolute addresses are
/// right at this place.
///
/// Sections 1 and 2 are not in the memory when the program starts. The program
/// reads them from the flash, and copies section 2 to `0xC2800000`.
pub const LOAD_ADDRESS: GuestAddress = GuestAddress::new(0xC000_0000);

impl GuestAddress {
    /// The address with 32 bits, or `None` when it is higher.
    #[must_use]
    pub fn to_u32(self) -> Option<u32> {
        u32::try_from(self.0).ok()
    }
}

/// The eight exception vectors at the start of the payload.
///
/// Each one is an instruction that loads `pc` from a word after the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArmVectorTable {
    words: [u32; 8],
    reset_target: Option<u32>,
}

impl ArmVectorTable {
    /// `ldr pc, [pc, #0x1c]`.
    const LOAD_1C: u32 = 0xE59F_F01C;
    /// `ldr pc, [pc, #0x18]`.
    const LOAD_18: u32 = 0xE59F_F018;
    /// The vectors of a deck image: reset, undefined instruction, supervisor
    /// call, prefetch abort, data abort, one that is not used, IRQ and FIQ.
    pub(crate) const DECK: [u32; 8] = [
        Self::LOAD_1C,
        Self::LOAD_1C,
        Self::LOAD_1C,
        Self::LOAD_1C,
        Self::LOAD_1C,
        0,
        Self::LOAD_18,
        Self::LOAD_18,
    ];

    /// Read the vectors of an image.
    fn parse(image: &[u8]) -> Result<Self> {
        let table: [u8; 32] = array_at(image, DECK_HEADER_LEN, "deck image")?;
        let mut words = [0; 8];
        for (word, bytes) in words.iter_mut().zip(table.as_chunks().0) {
            *word = u32::from_le_bytes(*bytes);
        }
        let [reset, ..] = words;
        Ok(Self {
            words,
            reset_target: loaded_address(image, DECK_HEADER_LEN, reset),
        })
    }

    /// Address at which the program starts: what the reset vector loads into
    /// `pc`.
    ///
    /// `None` when the vector is not `ldr pc, [pc, #imm]` with a positive
    /// offset, and when the image ends before the word that it loads.
    #[must_use]
    pub const fn reset_target(&self) -> Option<u32> {
        self.reset_target
    }

    /// Whether the instructions are those of a deck image: `ldr pc, [pc, #0x1c]`
    /// five times, zero, and `ldr pc, [pc, #0x18]` twice.
    #[must_use]
    pub fn is_deck_table(&self) -> bool {
        self.words == Self::DECK
    }
}

/// The word that `ldr pc, [pc, #imm]` at `offset` loads.
fn loaded_address(image: &[u8], offset: usize, instruction: u32) -> Option<u32> {
    const LDR_PC_FORWARD: u32 = 0xE59F_F000;
    if instruction & 0xFFFF_F000 != LDR_PC_FORWARD {
        return None;
    }
    let immediate = usize::try_from(instruction & 0xFFF).ok()?;
    // In ARM state `pc` reads as the address of the instruction plus eight.
    let word = array_at(image, offset + 8 + immediate, "deck image").ok()?;
    Some(u32::from_le_bytes(word))
}

/// One of the three sections of the payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmwareSection {
    index: u8,
    offset: FileOffset,
    length: u64,
    version: String,
}

impl FirmwareSection {
    /// Number of the section, 0 to 2.
    #[must_use]
    pub const fn index(&self) -> u8 {
        self.index
    }

    /// Offset of the section in the image. The first one starts at
    /// [`PAYLOAD_OFFSET`], and each other one where the one before it ends.
    #[must_use]
    pub const fn offset(&self) -> FileOffset {
        self.offset
    }

    /// Length in bytes.
    #[must_use]
    pub const fn length(&self) -> u64 {
        self.length
    }

    /// Version, such as `V1.02.000`.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }
}

/// Header, exception vectors and sections of a deck image.
///
/// ```no_run
/// use tmd750_fw::mcu::DeckFirmware;
///
/// let deck = DeckFirmware::parse(&std::fs::read("deck.bin")?)?;
/// for section in deck.sections() {
///     println!("{} at {}", section.version(), section.offset());
/// }
/// println!("starts at {:x?}", deck.vector_table().reset_target());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeckFirmware {
    header: DeckHeader,
    vector_table: ArmVectorTable,
    marker: Option<String>,
    sections: [FirmwareSection; 3],
    payload_end: FileOffset,
}

impl DeckFirmware {
    /// Parse a whole image. Bytes after the last section are ignored.
    ///
    /// # Errors
    /// Returns [`Error::Firmware`] when the header is malformed or the image
    /// ends before the marker does, and [`Error::InvalidDeck`] when the marker is
    /// no UTF-8 or the image ends before its last section does.
    pub fn parse(image: &[u8]) -> Result<Self> {
        let firmware = Self::parse_start(image)?;
        let end = firmware.payload_end;
        if u64::try_from(image.len()).is_ok_and(|length| length < end.get()) {
            return Err(Error::InvalidDeck {
                reason: format!(
                    "its sections end at {end}, and it has {:#x} bytes",
                    image.len()
                ),
            });
        }
        Ok(firmware)
    }

    /// Parse an image of which only the first [`START_LEN`] bytes are needed.
    pub(crate) fn parse_start(image: &[u8]) -> Result<Self> {
        let header = DeckHeader::parse(image)?;
        let vector_table = ArmVectorTable::parse(image)?;
        let area: [u8; MARKER_LEN] = array_at(image, MARKER_OFFSET, "deck image")?;
        let marker = area.split(|byte| *byte == 0).next().unwrap_or_default();
        let marker = std::str::from_utf8(marker).map_err(|_| Error::InvalidDeck {
            reason: "its marker is no UTF-8".to_owned(),
        })?;
        let mut payload_end = PAYLOAD_OFFSET;
        let mut index = 0;
        let sections = header.records.each_ref().map(|record| {
            let section = FirmwareSection {
                index,
                offset: payload_end,
                length: record.size.into(),
                version: record.version.clone(),
            };
            index += 1;
            // Three lengths of 32 bits do not overflow.
            payload_end.0 += section.length;
            section
        });
        Ok(Self {
            header,
            vector_table,
            marker: (!marker.is_empty()).then(|| marker.to_owned()),
            sections,
            payload_end,
        })
    }

    /// The header.
    #[must_use]
    pub const fn header(&self) -> &DeckHeader {
        &self.header
    }

    /// The exception vectors at [`PAYLOAD_OFFSET`].
    #[must_use]
    pub const fn vector_table(&self) -> &ArmVectorTable {
        &self.vector_table
    }

    /// Where the program starts: what the reset vector loads into `pc`. Bit 0 is
    /// set for Thumb instructions and is no part of the address.
    ///
    /// `None` when the vector loads nothing, zero, or a value that is no address
    /// of an instruction.
    #[must_use]
    pub fn entry_point(&self) -> Option<u32> {
        self.vector_table
            .reset_target()
            .filter(|target| target & !1 != 0 && target & 3 != 2)
    }

    /// Place of the payload in the image: all sections, without the header and a
    /// signature.
    #[must_use]
    pub const fn payload_range(&self) -> Range<FileOffset> {
        PAYLOAD_OFFSET..self.payload_end
    }

    /// Text at offset `0x2F0`, up to a NUL byte and at most 32 bytes. `None` when
    /// there is none. A deck image has `EX-5240 Firmware`.
    #[must_use]
    pub fn marker(&self) -> Option<&str> {
        self.marker.as_deref()
    }

    /// The three sections in the order of the image.
    #[must_use]
    pub const fn sections(&self) -> &[FirmwareSection; 3] {
        &self.sections
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::firmware::FirmwareError;
    use crate::release::FirmwareVersion;
    use crate::testing::Release;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// Write over the bytes at `offset`.
    fn put(bytes: &mut [u8], offset: usize, data: &[u8]) -> TestResult {
        bytes
            .get_mut(offset..offset + data.len())
            .ok_or("offset")?
            .copy_from_slice(data);
        Ok(())
    }

    fn image() -> Vec<u8> {
        Release::new(FirmwareVersion::V103).deck_image()
    }

    #[test]
    fn an_image_has_three_sections_and_a_signature_behind_them() -> TestResult {
        let release = Release::new(FirmwareVersion::V103);
        let image = release.deck_image();
        let deck = DeckFirmware::parse(&image)?;
        assert_eq!(
            deck.sections().each_ref().map(|section| (
                section.index(),
                section.offset().get(),
                section.length()
            )),
            [(0, 0x270, 0x120), (1, 0x390, 0x20), (2, 0x3B0, 0x28)],
            "places"
        );
        assert_eq!(
            deck.sections().each_ref().map(FirmwareSection::version),
            ["V1.03.000", "TM1.00.00R00", "V1.00.000"],
            "versions"
        );
        assert_eq!(
            deck.payload_range(),
            PAYLOAD_OFFSET..FileOffset::new(0x3D8),
            "payload"
        );
        assert_eq!(image.len(), 0x3D8 + release.signature, "signed image");
        assert_eq!(deck.marker(), Some(MARKER), "marker");
        assert!(deck.vector_table().is_deck_table(), "vectors");
        assert_eq!(
            deck.vector_table().reset_target(),
            Some(release.entry),
            "reset target"
        );

        let unsigned = image.get(..0x3D8).ok_or("image")?;
        assert_eq!(DeckFirmware::parse(unsigned)?, deck, "without signature");
        let cut = DeckFirmware::parse(image.get(..0x3D7).ok_or("image")?);
        assert!(
            matches!(&cut, Err(Error::InvalidDeck { reason })
                if reason == "its sections end at 0x3d8, and it has 0x3d7 bytes"),
            "{cut:?}"
        );
        let start = image.get(..START_LEN).ok_or("image")?;
        assert_eq!(DeckFirmware::parse_start(start)?, deck, "its start");
        Ok(())
    }

    #[test]
    fn the_reset_vector_loads_a_word_behind_it() -> TestResult {
        // Of `ldr pc, [pc, #0x1c]` at `0x270`, `pc` is `0x278`.
        for (instruction, word, expected) in [
            (0xE59F_F01C_u32, 0x294, Some(0x1234_5678)),
            (0xE59F_F000, 0x278, Some(0x1234_5678)),
            (0xE59F_F0FC, 0x374, Some(0x1234_5678)),
            // The word is not within the image.
            (0xE59F_FFFC, 0x294, None),
            // `ldr pc, [pc, #-0x1c]` and `b .`.
            (0xE51F_F01C, 0x294, None),
            (0xEAFF_FFFE, 0x294, None),
        ] {
            let mut image = image();
            put(&mut image, 0x270, &instruction.to_le_bytes())?;
            put(&mut image, word, &0x1234_5678_u32.to_le_bytes())?;
            let table = *DeckFirmware::parse(&image)?.vector_table();
            assert_eq!(table.reset_target(), expected, "{instruction:#010x}");
            assert_eq!(
                table.is_deck_table(),
                instruction == ArmVectorTable::LOAD_1C,
                "{instruction:#010x}"
            );
        }
        Ok(())
    }

    #[test]
    fn the_entry_point_is_an_address_of_an_instruction() -> TestResult {
        for (target, expected) in [
            (0xC010_0000, Some(0xC010_0000)),
            (0xC010_0001, Some(0xC010_0001)),
            (0xC010_0003, Some(0xC010_0003)),
            (0xC010_0002, None),
            (0, None),
            (1, None),
        ] {
            let mut release = Release::new(FirmwareVersion::V102);
            release.entry = target;
            let deck = DeckFirmware::parse(&release.deck_image())?;
            assert_eq!(deck.entry_point(), expected, "{target:#x}");
        }
        Ok(())
    }

    #[test]
    fn the_marker_is_text_of_up_to_32_bytes() -> TestResult {
        for (area, expected) in [
            ([b'A'; 32], Some("A".repeat(32))),
            ([0; 32], None),
            (*b"A\0CDEFGHIJKLMNOPQRSTUVWXYZ012345", Some("A".to_owned())),
        ] {
            let mut image = image();
            put(&mut image, 0x2F0, &area)?;
            let deck = DeckFirmware::parse(&image)?;
            assert_eq!(deck.marker(), expected.as_deref(), "{area:?}");
        }
        let mut image = image();
        put(&mut image, 0x2F0, &[0xFF])?;
        let result = DeckFirmware::parse(&image);
        assert!(
            matches!(result, Err(Error::InvalidDeck { .. })),
            "{result:?}"
        );
        Ok(())
    }

    #[test]
    fn an_image_without_a_whole_start_is_refused() -> TestResult {
        let image = image();
        for length in [0, 0x10, DECK_HEADER_LEN, 0x28F, START_LEN - 1] {
            let result = DeckFirmware::parse_start(image.get(..length).ok_or("image")?);
            assert!(
                matches!(result, Err(Error::Firmware(FirmwareError::TooShort { actual, .. }))
                    if actual == length),
                "{length} bytes: {result:?}"
            );
        }
        let mut other = image;
        put(&mut other, 0, b"X")?;
        let result = DeckFirmware::parse(&other);
        assert!(
            matches!(result, Err(Error::Firmware(FirmwareError::MagicMismatch))),
            "{result:?}"
        );
        Ok(())
    }

    #[test]
    fn a_position_is_written_in_every_number_format() {
        let offset = FileOffset::new(0x1A);
        let address = GuestAddress::new(0x1A);
        for texts in [
            [
                format!("{offset}"),
                format!("{offset:x}"),
                format!("{offset:X}"),
                format!("{offset:o}"),
                format!("{offset:b}"),
            ],
            [
                format!("{address}"),
                format!("{address:x}"),
                format!("{address:X}"),
                format!("{address:o}"),
                format!("{address:b}"),
            ],
        ] {
            assert_eq!(texts, ["0x1a", "1a", "1A", "32", "11010"], "formats");
        }
    }

    #[test]
    fn a_position_has_checked_arithmetic_and_conversions() {
        let offset = FileOffset::new(0x1000);
        assert_eq!(
            offset.checked_add(0x20),
            Some(FileOffset::new(0x1020)),
            "sum of an offset"
        );
        assert_eq!(FileOffset::new(u64::MAX).checked_add(1), None, "overflow");
        assert_eq!(offset.to_usize(), Some(0x1000), "slice index");
        assert_eq!(u64::from(offset), 0x1000, "value of an offset");
        let address = GuestAddress::new(0xC000_0000);
        assert_eq!(
            address.checked_add(0x0010_0000),
            Some(GuestAddress::new(0xC010_0000)),
            "sum of an address"
        );
        assert_eq!(GuestAddress::new(u64::MAX).checked_add(1), None, "overflow");
        assert_eq!(address.to_u32(), Some(0xC000_0000), "32-bit address");
        assert_eq!(GuestAddress::new(1 << 32).to_u32(), None, "33 bits");
        assert_eq!(u64::from(address), 0xC000_0000, "value of an address");
    }
}
