//! The `.d750` file, in which the radio and the official program save the
//! radio's memory.
//!
//! It has no checksum. Reading it checks the header and the size only, so a
//! damaged file can hold values that the radio never saved. A
//! [restore](crate::memory::restore#what-is-restored) leaves out those that are
//! no value of their setting.

use std::fmt;
use std::iter::{once, repeat};

use crate::error::{FileError, ValidationError};
use crate::memory::part::{note_of, parts_in};
use crate::memory::{Configuration, MemoryPart};
use crate::protocol::mcp::regions::{STARTUP_BITMAP, menu_regions};
use crate::radio::Identity;
use crate::types::{FirmwareIdentity, IMAGE_LENGTH, RadioModel, RadioType, Region};

#[cfg(test)]
mod tests;

const PROGRAM: &[u8; 8] = b"MCP-D750";
const RADIO: &[u8; 7] = b"TM-D750";
/// Where the version is in a header.
const VERSION: usize = 8;
/// The room for the version, up to the name of the model.
const VERSION_SIZE: usize = MODEL - VERSION;
const MODEL: usize = 16;
const ZERO: usize = 32;
/// Where the comment is in a header.
const COMMENT: usize = 64;
/// The room for the comment, up to the type.
const COMMENT_SIZE: usize = TYPE - COMMENT;
const TYPE: usize = 128;

/// Whose `.d750` file it is: they differ in their header and in how much of the
/// memory they hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum D750Layout {
    /// The file that the official program saves, with the whole memory:
    /// 1,929,728 bytes.
    Program,
    /// The file that the radio writes to its microSD card with Menu 800. It
    /// ends before the start-up pictures: 393,472 bytes.
    Radio,
}

impl D750Layout {
    /// How many bytes of the memory such a file has.
    #[must_use]
    pub const fn image_size(self) -> usize {
        match self {
            Self::Program => IMAGE_LENGTH,
            Self::Radio => STARTUP_BITMAP.start() as usize,
        }
    }

    /// How many bytes such a file has, its header included.
    #[must_use]
    pub const fn file_size(self) -> usize {
        D750Header::SIZE + self.image_size()
    }

    /// What such a file has of the memory and `memory` does not hold, in
    /// address order.
    ///
    /// [`D750File::from_configuration`] fills these bytes. The first bytes,
    /// which a file has in a form of its own, are not among them.
    #[must_use]
    pub fn unread(self, memory: &Configuration) -> Vec<Region> {
        let address = |bytes: usize| {
            u32::try_from(bytes).unwrap_or_else(|_| unreachable!("addresses fit u32"))
        };
        let gap = |start: u32, end: u32| {
            Region::new(start, end)
                .unwrap_or_else(|_| unreachable!("a gap between regions is in the memory"))
        };
        let end = address(self.image_size());
        let mut start = address(self.own_bytes());
        let mut gaps = Vec::new();
        for held in memory.regions().take_while(|held| held.start() < end) {
            if held.start() > start {
                gaps.push(gap(start, held.start()));
            }
            start = start.max(held.end());
        }
        if start < end {
            gaps.push(gap(start, end));
        }
        gaps
    }

    /// Whether such a file has room for `part`. Only that of the program has
    /// room for a start-up picture.
    #[must_use]
    pub fn has_room_for(self, part: MemoryPart) -> bool {
        let mut regions = part.regions().into_iter();
        regions.all(|region| region.end() as usize <= self.image_size())
    }

    /// How many of the first bytes of the memory such a file has in a form of
    /// its own.
    const fn own_bytes(self) -> usize {
        match self {
            Self::Program => 8,
            Self::Radio => 6,
        }
    }
}

/// The first 256 bytes of a `.d750` file, which say whose file it is and what
/// radio it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct D750Header {
    bytes: [u8; Self::SIZE],
    layout: D750Layout,
}

impl D750Header {
    /// How many bytes a header has.
    pub const SIZE: usize = 256;

    /// The header that a file for the radio `identity` begins with, without a
    /// comment.
    ///
    /// # Errors
    ///
    /// Returns [`FileError::UnsupportedRadioType`] unless the type is three
    /// characters with commas between them, such as `K,2,1`. A file of the
    /// radio names the firmware too: [`FileError::UnsupportedFirmware`] is for
    /// a version of more than seven characters.
    pub fn new(layout: D750Layout, identity: &Identity) -> Result<Self, FileError> {
        let radio_type = type_characters(&identity.radio_type)?;
        let (signature, version) = match layout {
            D750Layout::Program => (PROGRAM.as_slice(), "V1.00".to_owned()),
            D750Layout::Radio => (RADIO.as_slice(), format!("V{}", identity.firmware)),
        };
        if version.len() > VERSION_SIZE {
            return Err(FileError::UnsupportedFirmware {
                payload: identity.firmware.as_str().to_owned(),
            });
        }
        let mut bytes = [0xFF; Self::SIZE];
        for (offset, field) in [
            (0, signature),
            (VERSION, version.as_bytes()),
            (MODEL, RADIO.as_slice()),
            (ZERO, &[0]),
            (TYPE, radio_type.as_slice()),
        ] {
            for (place, byte) in bytes.iter_mut().skip(offset).zip(field) {
                *place = *byte;
            }
        }
        Ok(Self { bytes, layout })
    }

    /// The header as it is in the file.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; Self::SIZE] {
        &self.bytes
    }

    /// Whose file it is.
    #[must_use]
    pub const fn layout(&self) -> D750Layout {
        self.layout
    }

    /// The radio that the file belongs to.
    ///
    /// In a file of the official program, [`Identity::firmware`] is the version
    /// of the program: such a file does not say which firmware the radio has.
    ///
    /// # Errors
    ///
    /// Returns a [`ValidationError`] when the header names no version or no
    /// type of a radio.
    pub fn identity(&self) -> Result<Identity, ValidationError> {
        let [first, second, third] = field::<3>(&self.bytes, TYPE).map(char::from);
        Ok(Identity {
            model: RadioModel::TmD750,
            firmware: self.version()?,
            radio_type: RadioType::new(&format!("{first},{second},{third}"))?,
        })
    }

    /// The version, which has a `V` before it and `0xFF` after it.
    fn version(&self) -> Result<FirmwareIdentity, ValidationError> {
        let stored: [u8; VERSION_SIZE] = field(&self.bytes, VERSION);
        let last = stored.iter().rposition(|byte| *byte != 0xFF);
        let mut version = String::new();
        for (place, byte) in (0..=last.unwrap_or(0)).zip(stored) {
            match byte {
                b'V' if place == 0 => {}
                byte if place > 0 && byte.is_ascii_graphic() => version.push(char::from(byte)),
                value => {
                    return Err(ValidationError::InvalidFirmwareIdentityByte {
                        offset: VERSION + place,
                        value,
                    });
                }
            }
        }
        FirmwareIdentity::new(&version)
    }

    /// What the file holds besides a standard backup, if its comment says so.
    ///
    /// A file that this crate made says it when there is something. `None` is
    /// for a file with another comment or none. [`Configuration::from_d750`]
    /// then goes by the bytes.
    #[must_use]
    pub fn parts(&self) -> Option<Vec<MemoryPart>> {
        let comment: [u8; COMMENT_SIZE] = field(&self.bytes, COMMENT);
        let text = comment.split(|byte| *byte == 0xFF).next()?;
        parts_in(std::str::from_utf8(text).ok()?)
    }

    /// Say in the comment that the file holds `parts`.
    fn name_parts(&mut self, parts: &[MemoryPart]) {
        let note = note_of(parts).into_bytes();
        let places = self.bytes.iter_mut().skip(COMMENT).take(COMMENT_SIZE);
        for (place, byte) in places.zip(note.into_iter().chain(repeat(0xFF))) {
            *place = byte;
        }
    }
}

/// The `N` bytes of a header from `offset` on.
fn field<const N: usize>(header: &[u8; D750Header::SIZE], offset: usize) -> [u8; N] {
    header
        .get(offset..offset + N)
        .and_then(|bytes| bytes.try_into().ok())
        .unwrap_or_else(|| unreachable!("a header is longer than any of its fields"))
}

impl TryFrom<[u8; Self::SIZE]> for D750Header {
    type Error = FileError;

    fn try_from(bytes: [u8; Self::SIZE]) -> Result<Self, Self::Error> {
        let signature = field(&bytes, 0);
        let layout = if signature == *PROGRAM {
            D750Layout::Program
        } else if signature.starts_with(RADIO) {
            D750Layout::Radio
        } else {
            return Err(FileError::InvalidSignature { found: signature });
        };
        let model = field(&bytes, MODEL);
        if model != *RADIO {
            return Err(FileError::InvalidModel { found: model });
        }
        let [zero] = field(&bytes, ZERO);
        if zero != 0 {
            return Err(FileError::NonzeroReservedByte { value: zero });
        }
        Ok(Self { bytes, layout })
    }
}

/// The characters of a radio's type without the commas.
fn type_characters(radio_type: &RadioType) -> Result<[u8; 3], FileError> {
    match *radio_type.as_str().as_bytes() {
        [first, b',', second, b',', third] if ![first, second, third].contains(&b',') => {
            Ok([first, second, third])
        }
        _ => Err(FileError::UnsupportedRadioType {
            payload: radio_type.as_str().to_owned(),
        }),
    }
}

/// What the program stores in byte 0 of the memory for a radio of this type.
fn type_code(radio_type: &RadioType) -> Result<u8, FileError> {
    match radio_type.as_str() {
        "K,2,1" => Ok(0x02),
        other => Err(FileError::UnknownImageTypeCode {
            payload: other.to_owned(),
        }),
    }
}

/// The bytes that tell a radio how to start, each with its address and a value
/// with which it starts as usual. No standard backup reads them.
const START_BYTES: [(usize, u8); 2] = [(6, 0), (7, 0xFF)];

/// The value that a new file has where the memory was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnreadFill {
    /// `0xFF`, which the official program puts into a new file.
    Erased,
    /// `0x00`, which a radio with firmware 1.02 held in the place of the
    /// start-up pictures before one was stored.
    Zero,
}

impl UnreadFill {
    /// The value.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::Erased => 0xFF,
            Self::Zero => 0x00,
        }
    }
}

/// A `.d750` file, in which the radio and the official program save the radio's
/// memory.
///
/// The radio writes one to its microSD card with Menu 800 and takes one back
/// with Menu 810. The program MCP-D750 saves a longer one, which has the
/// start-up pictures too. This reads both and makes both. What a file holds is
/// read and changed as a [`Configuration`], like what was read from a radio:
///
/// ```no_run
/// use kenwood_tmd750::types::MemoryChannelAddress;
/// use kenwood_tmd750::{Channels, Configuration, D750File};
///
/// let mut file = D750File::from_bytes(&std::fs::read("radio.d750")?)?;
/// let mut memory = Configuration::from_d750(&file)?;
/// let mut channels = Channels::read(&memory)?;
/// let channel = MemoryChannelAddress::regular(40)?;
/// channels.set_name(channel, "Simplex".parse()?);
/// channels.store(&mut memory)?;
/// memory.store(&mut file)?;
/// std::fs::write("changed.d750", file.to_bytes())?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// `Debug` shows no byte of the memory, which holds passwords.
///
/// # What an import at the radio does
///
/// With Menu 810 the radio puts the bytes of a file in place of its settings,
/// its channels and its lists, and starts again. It takes all that
/// [`card_import`] lists, those bytes too that nobody read from a radio. So
/// import only
///
/// - a file that the radio saved itself (Menu 800), also after
///   [`Configuration::store`] has changed it
/// - a file of [`TmD750::back_up_for_card`](crate::TmD750::back_up_for_card)
///
/// A standard backup lacks the position memory, the paired Bluetooth devices,
/// the Wi-Fi networks and more. An import of its file would put the fill in
/// their place. [`Configuration::missing_for_import`] lists what a new file
/// would lack.
///
/// An import also sets what a [restore](crate::memory::restore) leaves as it is
/// in the radio, such as beacons and the profile in use. The APRS lists and the
/// start-up pictures stay as they are.
///
/// Every import empties the lists of received and sent D-STAR calls and of the
/// last reflectors, whatever the file has. Those of an earlier backup with
/// [`MemoryPart::ReceivedLists`] can be stored again with
/// [`TmD750::change_memory_with`](crate::TmD750::change_memory_with). A restore
/// of that backup puts them back, too, but undoes the import.
///
/// To import a file:
///
/// 1. Copy it to the folder `KENWOOD/TM-D750/SETTINGS/DATA` of the memory card.
///    The radio lists only names that end with `.d750` in lower case. A name
///    may have 100 bytes with that.
/// 2. Compare the copy with the original. The radio checks neither the values
///    in a file nor how long it is. When one ends too early, it takes the first
///    part and waits for the rest until it is turned off. At its next start it
///    resets all settings and channels, and all lists but those of repeaters
///    and hotspots.
/// 3. Select the file with Menu 810.
///
/// Firmware 1.02 and 1.03 did this in an emulator. No file that was made here
/// has been imported at a radio.
///
/// # Format
///
/// A header of 256 bytes comes first, then the memory from its address 0 on:
///
/// | Offset | Bytes | In a file of the radio | In a file of the program |
/// |---|---|---|---|
/// | 0 | 8 | `TM-D750`, then `0xFF` | `MCP-D750` |
/// | 8 | 8 | `V` and the firmware: `V1.02` | its own version: `V1.00` |
/// | 16 | 8 | `TM-D750`, then `0xFF` | the same |
/// | 32 | 1 | 0 | 0 |
/// | 64 | 64 | | the comment of its user, in the code page of the computer |
/// | 128 | 3 | the radio's type: `K21` for `K,2,1` | the same |
/// | 256 | | the memory up to the start-up pictures | the whole memory |
///
/// A new file has `0xFF` in all other places of the header, and after the
/// version and the comment. Reading a file checks the places in the table, but
/// for the comment, and keeps the others as they are. It does not check the
/// `0xFF` behind `TM-D750`, nor whether the header names a version and a type,
/// which only [`D750Header::identity`] needs.
///
/// The program keeps the comment of its user in the memory as well, in the 64
/// bytes from the address `0x4E800`. A standard backup has them, too.
///
/// A file does not say which of its bytes were read from a radio. A file that
/// this crate makes therefore names in its comment what it holds besides a
/// standard backup, such as `With networks, positions`. [`D750Header::parts`]
/// reads that.
///
/// The first bytes of the memory are not stored as the radio holds them. A file
/// of the radio has `0xFF` in the bytes 0 to 5. One of the program has a code
/// for the radio's type in byte 0 and `0xFF` in the bytes 1 to 7. The code is 2
/// for `K,2,1`, and is not known for other types.
///
/// A radio of the type `K,2,1` with firmware 1.02 wrote its file as described
/// here.
///
/// [`card_import`]: crate::protocol::mcp::regions::card_import
#[derive(Clone, PartialEq, Eq)]
pub struct D750File {
    header: D750Header,
    image: Vec<u8>,
}

impl D750File {
    /// Put a file together.
    ///
    /// # Errors
    ///
    /// Returns [`FileError::ImageLength`] unless `image` has
    /// [`D750Layout::image_size`] bytes.
    pub fn new(header: D750Header, image: Vec<u8>) -> Result<Self, FileError> {
        let expected = header.layout().image_size();
        if image.len() != expected {
            return Err(FileError::ImageLength {
                actual: image.len(),
                expected,
            });
        }
        Ok(Self { header, image })
    }

    /// Make a file with what was read from a radio.
    ///
    /// `memory` has to hold what a standard backup reads. What else it holds
    /// goes into the file too, as far as the file reaches, and the header names
    /// each [`MemoryPart`] among it ([`D750Header::parts`]). All other bytes,
    /// which [`D750Layout::unread`] lists, get the value `fill`: the radio
    /// writes its own bytes there, and the official program those of the file
    /// that is open in it. To change a file that is there already, use
    /// [`Configuration::store`], which leaves these bytes alone.
    ///
    /// An [import at the radio](Self#what-an-import-at-the-radio-does) takes many
    /// of the filled bytes too, and none when
    /// [`Configuration::missing_for_import`] is empty. The two bytes that tell the
    /// radio how to start, 6 and 7, do not get the fill, but their usual values.
    ///
    /// No file that was made here has been opened with the official program.
    ///
    /// # Errors
    ///
    /// Returns [`FileError::NotRead`] when `memory` holds less than a standard
    /// backup, and the errors of [`D750Header::new`]. For a file of the program
    /// it returns [`FileError::UnknownImageTypeCode`] unless the radio is of
    /// the type `K,2,1`.
    pub fn from_configuration(
        memory: &Configuration,
        layout: D750Layout,
        fill: UnreadFill,
    ) -> Result<Self, FileError> {
        memory.require(&menu_regions())?;
        let identity = memory.identity();
        let header = D750Header::new(layout, identity)?;
        let first = match layout {
            D750Layout::Program => type_code(&identity.radio_type)?,
            D750Layout::Radio => 0xFF,
        };
        let mut image = vec![fill.byte(); layout.image_size()];
        for (address, byte) in START_BYTES {
            if let Some(place) = image.get_mut(address) {
                *place = byte;
            }
        }
        let own_bytes = once(first).chain(repeat(0xFF)).take(layout.own_bytes());
        for (place, byte) in image.iter_mut().zip(own_bytes) {
            *place = byte;
        }
        let mut new = Self { header, image };
        new.put(memory);
        let mut parts = memory.parts();
        parts.retain(|part| layout.has_room_for(*part));
        if !parts.is_empty() {
            new.header.name_parts(&parts);
        }
        Ok(new)
    }

    /// Put in what `memory` holds, as far as the file reaches. A header that
    /// names the parts of the file names those of `memory` too.
    pub(crate) fn put(&mut self, memory: &Configuration) {
        if let Some(mut parts) = self.header.parts() {
            parts.extend(memory.parts());
            parts.retain(|part| self.layout().has_room_for(*part));
            self.header.name_parts(&parts);
        }
        let own_bytes = self.layout().own_bytes();
        for (page, bytes) in memory.pages() {
            let start = page.address().as_usize();
            let places = self.image.iter_mut().skip(start);
            for (address, (place, byte)) in (start..).zip(places.zip(bytes)) {
                if address >= own_bytes {
                    *place = *byte;
                }
            }
        }
    }

    /// Read a file, of the radio or of the program.
    ///
    /// # Errors
    ///
    /// Returns [`FileError::HeaderTooShort`] for less than a header,
    /// [`FileError::InvalidSignature`], [`FileError::InvalidModel`] or
    /// [`FileError::NonzeroReservedByte`] for a header of something else, and
    /// [`FileError::Length`] when the file is not as long as its header says.
    pub fn from_bytes(data: &[u8]) -> Result<Self, FileError> {
        let Some((header, image)) = data.split_first_chunk::<{ D750Header::SIZE }>() else {
            return Err(FileError::HeaderTooShort {
                actual: data.len(),
                minimum: D750Header::SIZE,
            });
        };
        let header = D750Header::try_from(*header)?;
        let expected = header.layout().file_size();
        if data.len() != expected {
            return Err(FileError::Length {
                actual: data.len(),
                expected,
            });
        }
        Self::new(header, image.to_vec())
    }

    /// The bytes of the file.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        [self.header.as_bytes(), self.image.as_slice()].concat()
    }

    /// The header.
    #[must_use]
    pub const fn header(&self) -> &D750Header {
        &self.header
    }

    /// Whose file it is.
    #[must_use]
    pub const fn layout(&self) -> D750Layout {
        self.header.layout()
    }

    /// The memory in the file, from its address 0 on.
    #[must_use]
    pub fn image_bytes(&self) -> &[u8] {
        &self.image
    }

    /// The header and the memory, to change bytes that this crate does not know
    /// and to put them together again with [`Self::new`].
    #[must_use]
    pub fn into_parts(self) -> (D750Header, Vec<u8>) {
        (self.header, self.image)
    }
}

impl fmt::Debug for D750File {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("D750File")
            .field("header", &self.header)
            .field("image", &format_args!("{} bytes", self.image.len()))
            .finish()
    }
}
