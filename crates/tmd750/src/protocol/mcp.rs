//! The requests of programming mode, and the parts of the memory.
//!
//! In programming mode the radio hands over its memory in pages of 1 to 256
//! bytes:
//!
//! | To | The program sends | The radio answers |
//! |---|---|---|
//! | begin | [`ENTER`] | [`ENTER_RESPONSE`] and a carriage return |
//! | read a page | a [`Header`] with `R` | a header with `W` for the same page, then its bytes |
//! | confirm what was read | [`ACK`] | [`ACK`] |
//! | write a page | a header with `W`, then the bytes | [`ACK`] |
//! | fill a page with one byte | a header with `Z`, then the byte | [`ACK`] |
//! | end | [`EXIT`] | [`ACK`] |
//! | ask whether the radio waits for a request | [`ACK`] | [`NAK`] |
//!
//! The radio also answers with [`NAK`] when it refuses a page.
//!
//! [`McpSession`](crate::radio::programming::McpSession) never sends the
//! request to fill a page: one that is damaged on its way could overwrite more
//! than the page. It never sends an `F` either. That ends programming mode like
//! [`EXIT`], but before, the radio sets some bytes of its profiles to `0xFF`.
//!
//! A request has at most 240 bytes. The panel passes a longer one on in parts,
//! and the radio does not report a lost part. So a page of 256 bytes is written
//! in two halves.
//!
//! The protocol also has an answer to `R` with `Z` and one byte, for a page
//! whose bytes are all equal. Firmware 1.02 does not send it, but
//! [`McpSession`](crate::radio::programming::McpSession) takes it.

use std::collections::BTreeMap;

use crate::error::{CommandName, ProtocolError, ReplyField, SchemaError};
use crate::types::{Address, PAGE_SIZE, Page};

/// The speed of the port in programming mode, the same as for commands.
pub const BAUD: std::num::NonZeroU32 = std::num::NonZeroU32::new(9600).unwrap();
/// The command that begins programming mode.
pub const ENTER: &[u8] = b"0M PROGRAM\r";
/// The reply to [`ENTER`], without its carriage return.
pub const ENTER_RESPONSE: &[u8] = b"0M";
/// The byte that ends programming mode.
pub const EXIT: u8 = b'E';
/// The byte that confirms a page or the end.
///
/// The radio answers one that confirms nothing with [`NAK`], and goes on.
pub const ACK: u8 = 0x06;
/// The byte that refuses a request, such as one to read a page of
/// [`regions::REFUSED`]. The next request is answered.
pub const NAK: u8 = 0x15;
/// The first byte of a request to read a page.
pub const READ: u8 = b'R';
/// The first byte of a request to write a page, and of the answer to a read.
pub const WRITE: u8 = b'W';
/// The first byte of a request to fill a page with one byte, and of an answer
/// that has one byte for a whole page.
pub const FILL: u8 = b'Z';
/// The length of a [`Header`] in bytes.
pub const HEADER_LEN: usize = 5;

/// The first byte of a [`Header`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderCommand {
    /// `R`: the program wants the page.
    Read,
    /// `W`: the bytes of the page follow.
    Write,
    /// `Z`: one byte follows, and every byte of the page has its value.
    Fill,
}

impl HeaderCommand {
    /// The byte itself.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Read => READ,
            Self::Write => WRITE,
            Self::Fill => FILL,
        }
    }
}

impl TryFrom<u8> for HeaderCommand {
    type Error = ProtocolError;

    fn try_from(command: u8) -> Result<Self, Self::Error> {
        match command {
            READ => Ok(Self::Read),
            WRITE => Ok(Self::Write),
            FILL => Ok(Self::Fill),
            _ => Err(ProtocolError::UnknownHeaderCommand { command }),
        }
    }
}

impl From<HeaderCommand> for u8 {
    fn from(value: HeaderCommand) -> Self {
        value.as_byte()
    }
}

/// The five bytes before a page: what to do, the address in three bytes with
/// the highest first, and the length in one byte, in which 0 stands for 256.
///
/// ```
/// use kenwood_tmd750::protocol::mcp::{Header, HeaderCommand};
/// use kenwood_tmd750::types::{Address, Page};
///
/// let page = Page::new(Address::new(512)?, 256)?;
/// let header = Header::new(HeaderCommand::Read, page);
/// assert_eq!(header.encode(), [b'R', 0, 2, 0, 0]);
/// assert_eq!(Header::decode(&header.encode())?, header);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    command: HeaderCommand,
    page: Page,
}

impl Header {
    /// A header for `page`.
    #[must_use]
    pub const fn new(command: HeaderCommand, page: Page) -> Self {
        Self { command, page }
    }

    /// Its first byte.
    #[must_use]
    pub const fn command(self) -> HeaderCommand {
        self.command
    }

    /// The page that it is about.
    #[must_use]
    pub const fn page(self) -> Page {
        self.page
    }

    /// The five bytes to send.
    #[must_use]
    pub const fn encode(self) -> [u8; HEADER_LEN] {
        let [_, high, middle, low] = self.page.address().as_u32().to_be_bytes();
        // The validated 1..=256 domain uses its low byte: only 256 becomes 0.
        let [len, ..] = self.page.len().to_le_bytes();
        [self.command.as_byte(), high, middle, low, len]
    }

    /// Read the five bytes of a request or of an answer.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::UnknownHeaderCommand`] when the first byte is not
    /// `R`, `W` or `Z`, and [`ProtocolError::FieldParse`] when the page reaches
    /// beyond the end of the memory.
    pub fn decode(bytes: &[u8; HEADER_LEN]) -> Result<Self, ProtocolError> {
        let [command, high, middle, low, len] = *bytes;
        let command = HeaderCommand::try_from(command)?;
        let raw = u32::from_be_bytes([0, high, middle, low]);
        let address = Address::new(raw).map_err(|error| ProtocolError::FieldParse {
            command: CommandName::McpHeader,
            field: ReplyField::Address,
            source: error.into(),
        })?;
        let len = if len == 0 {
            PAGE_SIZE
        } else {
            usize::from(len)
        };
        let page = Page::new(address, len).map_err(|error| ProtocolError::FieldParse {
            command: CommandName::McpHeader,
            field: ReplyField::Page,
            source: error.into(),
        })?;
        Ok(Self::new(command, page))
    }
    /// The five bytes that ask for `page`.
    #[must_use]
    pub const fn read_request(page: Page) -> [u8; HEADER_LEN] {
        Self::new(HeaderCommand::Read, page).encode()
    }

    /// The five bytes that go before the new bytes of `page`.
    #[must_use]
    pub const fn write_request(page: Page) -> [u8; HEADER_LEN] {
        Self::new(HeaderCommand::Write, page).encode()
    }

    /// The five bytes that go before the byte that fills `page`.
    #[must_use]
    pub const fn fill_request(page: Page) -> [u8; HEADER_LEN] {
        Self::new(HeaderCommand::Fill, page).encode()
    }
}

impl From<Header> for [u8; HEADER_LEN] {
    fn from(value: Header) -> Self {
        value.encode()
    }
}

impl TryFrom<[u8; HEADER_LEN]> for Header {
    type Error = ProtocolError;
    fn try_from(value: [u8; HEADER_LEN]) -> Result<Self, Self::Error> {
        Self::decode(&value)
    }
}

/// New values for some bits of one byte in a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BytePatch {
    offset: u8,
    mask: u8,
    value: u8,
}

impl BytePatch {
    /// Give the bits of `mask` the values that they have in `value`, in the byte at
    /// `offset` of a page.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::InvalidBytePatch`] when `mask` is 0, or `value` has a
    /// bit that `mask` does not have.
    pub const fn new(offset: u8, mask: u8, value: u8) -> Result<Self, SchemaError> {
        if mask == 0 || value & !mask != 0 {
            Err(SchemaError::InvalidBytePatch { offset, mask })
        } else {
            Ok(Self {
                offset,
                mask,
                value,
            })
        }
    }

    /// The place of the byte in its page.
    #[must_use]
    pub const fn offset(self) -> u8 {
        self.offset
    }

    /// The bits that change.
    #[must_use]
    pub const fn mask(self) -> u8 {
        self.mask
    }

    /// The new values of these bits. All others are 0.
    #[must_use]
    pub const fn value(self) -> u8 {
        self.value
    }
}

/// New values for some bits of a page. All other bits keep theirs.
///
/// ```
/// use kenwood_tmd750::protocol::mcp::{BytePatch, PagePatch};
/// use kenwood_tmd750::types::{Address, Page};
///
/// let page = Page::new(Address::new(512)?, 256)?;
/// let patch = PagePatch::new(page, vec![BytePatch::new(3, 0x0F, 0x05)?])?;
///
/// let mut bytes = [0xF0; 256];
/// patch.apply(&mut bytes)?;
/// assert_eq!(bytes[3], 0xF5);
/// assert!(patch.is_applied(&bytes)?);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagePatch {
    page: Page,
    bytes: Vec<BytePatch>,
}

impl PagePatch {
    /// Put the changes for `page` together. Several for the same byte become one.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::EmptyPagePatch`] when there is no change,
    /// [`SchemaError::PatchOffsetOutOfBounds`] for a byte that is not in the page,
    /// and [`SchemaError::OverlappingPatchBits`] when two changes name the same
    /// bit, even with the same value.
    pub fn new(page: Page, bytes: Vec<BytePatch>) -> Result<Self, SchemaError> {
        if bytes.is_empty() {
            return Err(SchemaError::EmptyPagePatch {
                address: page.address().as_u32(),
            });
        }
        let mut merged: BTreeMap<u8, BytePatch> = BTreeMap::new();
        for patch in bytes {
            if usize::from(patch.offset) >= page.len() {
                return Err(SchemaError::PatchOffsetOutOfBounds {
                    address: page.address().as_u32(),
                    offset: patch.offset,
                    len: page.len(),
                });
            }
            if let Some(existing) = merged.get_mut(&patch.offset) {
                if existing.mask & patch.mask != 0 {
                    return Err(SchemaError::OverlappingPatchBits {
                        address: page.address().as_u32(),
                        offset: patch.offset,
                    });
                }
                existing.mask |= patch.mask;
                existing.value |= patch.value;
            } else {
                let _previous = merged.insert(patch.offset, patch);
            }
        }
        Ok(Self {
            page,
            bytes: merged.into_values().collect(),
        })
    }

    /// The page.
    #[must_use]
    pub const fn page(&self) -> Page {
        self.page
    }

    /// The changes in the order of their bytes, one for each byte.
    #[must_use]
    pub fn bytes(&self) -> &[BytePatch] {
        &self.bytes
    }

    /// Make the changes in `data`, the bytes of the page.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::PatchBufferLength`] when `data` does not have the
    /// length of the page. Nothing is changed then.
    pub fn apply(&self, data: &mut [u8]) -> Result<(), SchemaError> {
        self.validate_buffer(data)?;
        let actual = data.len();
        for patch in &self.bytes {
            let byte = data
                .get_mut(usize::from(patch.offset))
                .ok_or_else(|| self.buffer_error(actual))?;
            *byte = (*byte & !patch.mask) | patch.value;
        }
        Ok(())
    }

    /// Whether `data`, the bytes of the page, has all the new values.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::PatchBufferLength`] when `data` does not have the
    /// length of the page.
    pub fn is_applied(&self, data: &[u8]) -> Result<bool, SchemaError> {
        self.validate_buffer(data)?;
        Ok(self.bytes.iter().all(|patch| {
            data.get(usize::from(patch.offset))
                .is_some_and(|byte| byte & patch.mask == patch.value)
        }))
    }

    const fn validate_buffer(&self, data: &[u8]) -> Result<(), SchemaError> {
        if data.len() == self.page.len() {
            Ok(())
        } else {
            Err(self.buffer_error(data.len()))
        }
    }

    const fn buffer_error(&self, actual: usize) -> SchemaError {
        SchemaError::PatchBufferLength {
            address: self.page.address().as_u32(),
            expected: self.page.len(),
            actual,
        }
    }
}

/// The parts of the memory.
///
/// | Part | What it has | In a [backup](crate::radio::backup) |
/// |---|---|---|
/// | [`GLOBAL_SETTINGS`](regions::GLOBAL_SETTINGS) | the settings that all profiles share, the channels and the lists | always |
/// | [`profile_menu`](regions::profile_menu) | the settings of one profile | always |
/// | [`POSITION_MEMORY`](regions::POSITION_MEMORY) | the stored positions | on request |
/// | [`startup_picture`](regions::startup_picture) | the start-up picture of one profile | on request |
/// | [`APRS_STATIONS`](regions::APRS_STATIONS) | the APRS stations that the radio received | on request |
/// | [`APRS_MESSAGES`](regions::APRS_MESSAGES) | the APRS messages that it received and sent | on request |
/// | [`PAIRED_DEVICE_LIST`](regions::PAIRED_DEVICE_LIST) | the paired Bluetooth devices | on request |
/// | [`ACCESS_POINT_LIST`](regions::ACCESS_POINT_LIST) | the WLAN access points and passwords | on request |
/// | [`RX_HISTORY`](regions::RX_HISTORY) | the D-STAR calls that the radio received | on request |
/// | [`TX_HISTORY`](regions::TX_HISTORY) | the D-STAR calls that it sent | on request |
/// | [`LINK_HISTORY`](regions::LINK_HISTORY) | the reflectors that it was linked to | on request |
///
/// Kenwood's program MCP-D750 transfers the first four, but not the others.
/// This crate reads and writes them all.
///
/// The memory has more bytes between these parts. This crate can read them,
/// except for [`REFUSED`](regions::REFUSED), and never writes them.
pub mod regions {
    use crate::types::{Address, PAGE_SIZE_U32, Page, Profile, Region};

    /// The settings that all profiles share, the channels and the lists.
    pub const GLOBAL_SETTINGS: [Region; 9] = [
        Region::const_new(8, 48),
        Region::const_new(56, 256),
        Region::const_new(256, 416),
        Region::const_new(480, 512),
        Region::const_new(512, 2048),
        Region::const_new(2048, 86_016),
        Region::const_new(150_784, 311_296),
        Region::const_new(314_624, 315_136),
        Region::const_new(320_512, 327_424),
    ];

    /// The smallest page of [`GLOBAL_SETTINGS`], which costs the least time to
    /// read.
    pub(crate) const SMALLEST_PAGE: Page = Page::const_new(480, 32);

    /// The settings of PM Off. The official program leaves out the first byte,
    /// which is the key lock.
    const PROFILE_MENU_BASE: [Region; 4] = [
        Region::const_new(327_680, 327_936),
        Region::const_new(327_936, 332_032),
        Region::const_new(332_800, 332_928),
        Region::const_new(333_824, 335_360),
    ];

    /// The paired Bluetooth devices, `0x51200..0x51400`: ten records of 36 bytes,
    /// from the start of the region.
    pub const PAIRED_DEVICE_LIST: Region = Region::const_new(0x5_1200, 0x5_1400);

    /// The WLAN access points, `0x51480..0x51800`: seven records of 128 bytes.
    pub const ACCESS_POINT_LIST: Region = Region::const_new(0x5_1480, 0x5_1800);

    /// What the radio keeps by itself: the paired devices and the access points.
    pub const RADIO_OWNED: [Region; 2] = [PAIRED_DEVICE_LIST, ACCESS_POINT_LIST];

    /// The APRS stations that the radio received: the order of the list,
    /// `0x15000..0x15080`, and a hundred records of 256 bytes, which
    /// [`AprsStations`](crate::memory::aprs_stations::AprsStations) reads.
    pub const APRS_STATIONS: [Region; 2] = [
        Region::const_new(0x1_5000, 0x1_5080),
        Region::const_new(0x1_5100, 0x1_B500),
    ];

    /// The APRS messages that the radio received and sent: the order of the list,
    /// `0x15080..0x15100`, and a hundred records of 128 bytes, which
    /// [`AprsMessages`](crate::memory::aprs_messages::AprsMessages) reads.
    pub const APRS_MESSAGES: [Region; 2] = [
        Region::const_new(0x1_5080, 0x1_5100),
        Region::const_new(0x1_C000, 0x1_F200),
    ];

    /// The two ranges that the radio refuses to read.
    ///
    /// It answers a request that touches one of them with [`NAK`](super::NAK) and
    /// goes on. [`McpSession::read_page`] returns an error for such a page and
    /// sends nothing.
    ///
    /// [`McpSession::read_page`]: crate::radio::programming::McpSession::read_page
    pub const REFUSED: [Region; 2] = [
        Region::const_new(416, 480),
        Region::const_new(1_929_216, 1_929_472),
    ];

    /// The start-up pictures of all profiles: 256,000 bytes for each, which begin
    /// with the [`startup_picture`].
    pub const STARTUP_BITMAP: Region = Region::const_new(393_216, 1_929_216);

    /// The bytes for each profile in [`STARTUP_BITMAP`].
    const STARTUP_BITMAP_STRIDE: u32 = 256_000;
    /// The start-up picture of PM Off.
    const STARTUP_PICTURE_BASE: Region = Region::const_new(393_216, 546_816);

    /// The stored positions: 100 records of 32 bytes, then a page that says which
    /// records are in use and in which order.
    pub const POSITION_MEMORY: [Region; 2] = [
        Region::const_new(311_296, 314_624),
        Region::const_new(315_136, 315_392),
    ];

    /// The D-STAR calls that the radio received, `0x20000..0x23200`, and the
    /// position that came with each, `0x23400..0x24d00`: a hundred records of 128
    /// and of 64 bytes, which [`RxHistory`](crate::memory::rx_history::RxHistory)
    /// reads.
    pub const RX_HISTORY: [Region; 2] = [
        Region::const_new(0x2_0000, 0x2_3200),
        Region::const_new(0x2_3400, 0x2_4D00),
    ];

    /// The D-STAR calls that the radio sent, `0x1fb00..0x20000`: twenty records of
    /// 64 bytes, which [`TxHistory`](crate::memory::tx_history::TxHistory) reads.
    pub const TX_HISTORY: Region = Region::const_new(0x1_FB00, 0x2_0000);

    /// The page that begins with the last five commands to link a reflector,
    /// `0x23200..0x23300`, which
    /// [`LinkHistory`](crate::memory::tx_history::LinkHistory) reads.
    pub const LINK_HISTORY: Region = Region::const_new(0x2_3200, 0x2_3300);

    /// The settings of `profile`.
    ///
    /// The first byte is the key lock, 0 or 1
    /// ([`Setting::KeyLock`](crate::Setting::KeyLock)). Never write another value
    /// there. A radio that finds one in the first byte of PM Off when it starts
    /// resets PM 1 to PM 5, and hides every frequency range of PM Off (firmware
    /// 1.03 in an emulator).
    #[must_use]
    pub fn profile_menu(profile: Profile) -> [Region; 4] {
        PROFILE_MENU_BASE.map(|region| region.offset_by(profile.offset()).unwrap_or(region))
    }

    /// The picture that the radio can show when it is turned on with the settings
    /// of `profile`: 320 by 240 pixels of two bytes, which
    /// [`StartupPicture`](crate::StartupPicture) reads and writes.
    ///
    /// The other 102,400 bytes of the profile in [`STARTUP_BITMAP`] are not in
    /// [`writable_regions`].
    #[must_use]
    pub fn startup_picture(profile: Profile) -> Region {
        STARTUP_PICTURE_BASE
            .offset_by(u32::from(profile.index()) * STARTUP_BITMAP_STRIDE)
            .unwrap_or(STARTUP_PICTURE_BASE)
    }

    /// What every backup has: [`GLOBAL_SETTINGS`], then the [`profile_menu`] of
    /// each profile.
    #[must_use]
    pub fn menu_regions() -> Vec<Region> {
        let mut regions = GLOBAL_SETTINGS.to_vec();
        regions.extend(Profile::ALL.into_iter().flat_map(profile_menu));
        regions
    }

    /// Every region that this crate writes: the [`menu_regions`], the
    /// [`POSITION_MEMORY`], the [`startup_picture`] of each profile,
    /// [`RADIO_OWNED`], and the histories of D-STAR.
    ///
    /// The [`APRS_STATIONS`] and the [`APRS_MESSAGES`] are among them.
    #[must_use]
    pub fn writable_regions() -> Vec<Region> {
        let mut regions = menu_regions();
        regions.extend(POSITION_MEMORY);
        regions.extend(APRS_STATIONS);
        regions.extend(APRS_MESSAGES);
        regions.extend(Profile::ALL.map(startup_picture));
        regions.extend(RADIO_OWNED);
        regions.extend(RX_HISTORY);
        regions.extend([TX_HISTORY, LINK_HISTORY]);
        regions
    }

    /// What the radio takes from a `.d750` file when somebody imports it from the
    /// memory card (Menu 810).
    ///
    /// The radio puts the bytes of the file in place of all of this, whether the
    /// file has them from a radio or not.
    /// [`Configuration::missing_for_import`](crate::memory::Configuration::missing_for_import)
    /// says which of it was not read. The radio takes neither the APRS lists nor
    /// the start-up pictures, nor the histories of D-STAR, which it empties. It
    /// takes the page of the voice messages, `0x4ce00..0x4cf00`, only together with
    /// their sound (Menu 811), so that page is not in this list.
    #[must_use]
    pub fn card_import() -> Vec<Region> {
        vec![
            Region::const_new(6, 48),
            Region::const_new(56, 416),
            Region::const_new(512, 86_016),
            Region::const_new(0x2_4D00, 0x4_CE00),
            Region::const_new(0x4_CF00, 0x4_D400),
            Region::const_new(0x4_DD00, 0x4_E000),
            Region::const_new(0x4_E400, 0x4_FF00),
            Region::const_new(0x5_0000, 0x5_C000),
        ]
    }

    /// Whether `page` touches one of the ranges that the radio refuses to read.
    #[must_use]
    pub fn is_refused_page(page: Page) -> bool {
        REFUSED
            .into_iter()
            .any(|region| region.overlaps(page.region()))
    }

    /// Whether one of the [`writable_regions`] has the whole of `page`.
    #[must_use]
    pub fn is_writable_page(page: Page) -> bool {
        writable_regions()
            .into_iter()
            .any(|region| region.contains_region(page.region()))
    }

    /// The page to write for a change at `address`, or `None` if `address` is in
    /// none of the [`writable_regions`].
    ///
    /// Each region is divided into pages of 256 bytes from its start on, and its
    /// last page can be shorter. A session writes only these pages.
    #[must_use]
    pub fn writable_page_for(address: Address) -> Option<Page> {
        page_among(&writable_regions(), address)
    }

    /// The page that holds `address` when each of `regions` is walked from its
    /// start, if any does.
    fn page_among(regions: &[Region], address: Address) -> Option<Page> {
        let region = regions.iter().find(|region| region.contains(address))?;
        let offset = (address.as_u32() - region.start()) / PAGE_SIZE_U32 * PAGE_SIZE_U32;
        page_between(region.start() + offset, region.end())
    }

    /// The page from `start` on that ends at `end` or 256 bytes on.
    fn page_between(start: u32, end: u32) -> Option<Page> {
        let len = end.checked_sub(start)?.min(PAGE_SIZE_U32);
        Page::new(Address::new(start).ok()?, usize::try_from(len).ok()?).ok()
    }

    /// The pages to read for `regions`: each page that holds a byte of them,
    /// once, in address order.
    ///
    /// What can be written is read in whole pages of [`writable_page_for`], so
    /// that a changed byte always has its page. The bytes between the writable
    /// regions are read as far as `regions` ask for them.
    pub(crate) fn pages_holding(regions: &[Region]) -> Vec<Page> {
        let writable = writable_regions();
        let mut regions = regions.to_vec();
        regions.sort_unstable_by_key(|region| region.start());
        let mut pages: Vec<Page> = Vec::new();
        let mut next = 0;
        for region in regions {
            next = region.start().max(next);
            while next < region.end() {
                let whole = Address::new(next)
                    .ok()
                    .and_then(|address| page_among(&writable, address));
                let page = whole.or_else(|| {
                    let starts = writable.iter().map(|region| region.start());
                    let end = starts.filter(|start| *start > next);
                    page_between(next, end.fold(region.end(), u32::min))
                });
                let page = page.unwrap_or_else(|| unreachable!("a region lies in the memory"));
                next = page.end();
                pages.push(page);
            }
        }
        pages
    }
}

#[cfg(test)]
mod tests {
    use super::regions::{
        GLOBAL_SETTINGS, is_writable_page, menu_regions, profile_menu, writable_page_for,
    };
    use super::*;
    use crate::types::{Profile, Region};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn decoded_header_rejects_a_page_crossing_the_image_end() {
        let [_, high, middle, low] = (crate::types::IMAGE_LENGTH_U32 - 1).to_be_bytes();
        for command in [READ, WRITE, FILL] {
            let result = Header::decode(&[command, high, middle, low, 2]);
            assert!(
                matches!(result, Err(ProtocolError::FieldParse { .. })),
                "a valid start address cannot admit an out-of-image page: {result:?}"
            );
        }
    }

    #[test]
    fn header_command_domain_and_image_boundary_are_exact() -> TestResult {
        let last_address = Address::new(crate::types::IMAGE_LENGTH_U32 - 1)?;
        let last_page = Page::new(last_address, 1)?;
        for raw in u8::MIN..=u8::MAX {
            let command = HeaderCommand::try_from(raw);
            if matches!(raw, READ | WRITE | FILL) {
                let command = command?;
                assert_eq!(command.as_byte(), raw);
                let header = Header::new(command, last_page);
                assert_eq!(Header::decode(&header.encode())?, header);
            } else {
                assert!(
                    matches!(command, Err(ProtocolError::UnknownHeaderCommand { command }) if command == raw),
                    "unsupported command {raw} must preserve its diagnostic byte"
                );
            }
        }
        let [_, high, middle, low] = crate::types::IMAGE_LENGTH_U32.to_be_bytes();
        assert!(matches!(
            Header::decode(&[READ, high, middle, low, 1]),
            Err(ProtocolError::FieldParse {
                field: ReplyField::Address,
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn every_wire_length_preserves_the_complete_validated_page() -> TestResult {
        let address = Address::new(8)?;
        for len in 1..=PAGE_SIZE {
            let page = Page::new(address, len)?;
            for command in [
                HeaderCommand::Read,
                HeaderCommand::Write,
                HeaderCommand::Fill,
            ] {
                let wire = Header::new(command, page).encode();
                let decoded = Header::decode(&wire)?;
                assert_eq!(decoded.command(), command);
                assert_eq!(decoded.page(), page);
                assert_eq!(decoded.encode(), wire);
                assert_eq!(
                    wire.last().copied() == Some(0),
                    len == PAGE_SIZE,
                    "only a full page uses the zero length byte"
                );
            }
        }
        for len in [0, PAGE_SIZE + 1, usize::MAX] {
            assert!(
                Page::new(address, len).is_err(),
                "invalid length {len} cannot become a transfer page"
            );
        }
        Ok(())
    }

    #[test]
    fn headers_round_trip_with_256_as_zero() -> TestResult {
        let page = Page::new(Address::new(0x05_00_01)?, 256)?;
        let request = Header::read_request(page);
        assert_eq!(request, [b'R', 0x05, 0x00, 0x01, 0x00]);
        let decoded = Header::decode(&request)?;
        assert_eq!(decoded.command(), HeaderCommand::Read);
        assert_eq!(decoded.page(), page);
        let short = Header::write_request(Page::new(Address::new(8)?, 40)?);
        assert_eq!(short, [b'W', 0x00, 0x00, 0x08, 40]);
        let unknown = Header::decode(&[b'Q', 0, 0, 0, 0]);
        assert!(
            matches!(
                unknown,
                Err(ProtocolError::UnknownHeaderCommand { command: b'Q' })
            ),
            "{unknown:?}"
        );
        let outside = Header::decode(&[b'W', 0xFF, 0xFF, 0xFF, 0]);
        assert!(
            matches!(outside, Err(ProtocolError::FieldParse { .. })),
            "{outside:?}"
        );
        Ok(())
    }

    #[test]
    fn each_profile_has_its_own_menu_blocks() -> TestResult {
        let pm5 = profile_menu(Profile::Pm5);
        assert_eq!(pm5.first().copied(), Some(Region::new(368_640, 368_896)?));
        assert_eq!(menu_regions().len(), GLOBAL_SETTINGS.len() + 6 * 4);
        Ok(())
    }

    #[test]
    fn writable_pages_follow_the_region_walk() -> TestResult {
        let inside = writable_page_for(Address::new(327_700)?).ok_or("page missing")?;
        assert_eq!(inside.address().as_u32(), 327_680);
        assert_eq!(inside.len(), 256);
        assert!(is_writable_page(inside));
        let straddling = Page::new(Address::new(327_681)?, 256)?;
        assert!(!is_writable_page(straddling));
        for (address, start) in [(311_300, 311_296), (314_600, 314_368), (315_200, 315_136)] {
            let page = writable_page_for(Address::new(address)?).ok_or("position page")?;
            assert_eq!((page.address().as_u32(), page.len()), (start, 256));
        }
        for (address, start, len) in [
            (0x5_1200, 0x5_1200, 256),
            (0x5_1300, 0x5_1300, 256),
            (0x5_1480, 0x5_1480, 256),
            (0x5_1580, 0x5_1580, 256),
            (0x5_1680, 0x5_1680, 256),
            (0x5_1780, 0x5_1780, 128),
            (0x1_5000, 0x1_5000, 128),
            (0x1_5080, 0x1_5080, 128),
            (0x1_5101, 0x1_5100, 256),
            (0x1_B4FF, 0x1_B400, 256),
            (0x1_C000, 0x1_C000, 256),
            (0x1_F1FF, 0x1_F100, 256),
        ] {
            let page = writable_page_for(Address::new(address)?).ok_or("a page of a list")?;
            assert_eq!(
                (page.address().as_u32(), page.len()),
                (start, len),
                "the page at {address:#x}"
            );
            assert!(is_writable_page(page));
        }
        for address in [0x1_4FFF_u32, 0x1_B500, 0x1_BFFF, 0x1_F200] {
            let page = writable_page_for(Address::new(address)?);
            assert!(
                page.is_none_or(|page| page.end() <= 0x1_5000),
                "{address:#x} is beside the APRS lists: {page:?}"
            );
        }
        for region in regions::RADIO_OWNED {
            assert!(regions::writable_regions().contains(&region), "{region:?}");
        }
        Ok(())
    }

    #[test]
    fn the_histories_of_dstar_are_written_in_whole_pages() -> TestResult {
        let [calls, positions] = regions::RX_HISTORY;
        for region in [calls, positions, regions::TX_HISTORY, regions::LINK_HISTORY] {
            for address in [region.start(), region.end() - 1] {
                let page = writable_page_for(Address::new(address)?).ok_or("a history page")?;
                assert_eq!(page.address().as_u32(), address / 256 * 256);
                assert_eq!(page.len(), 256, "{address:#x}");
            }
        }
        for address in [0x1_FAFF, 0x2_3300, 0x2_33FF] {
            assert_eq!(
                writable_page_for(Address::new(address)?),
                None,
                "{address:#x} is in none of the histories"
            );
        }
        Ok(())
    }

    #[test]
    fn a_card_import_takes_more_than_a_standard_backup_has() {
        let import = regions::card_import();
        let pairs = import.iter().zip(import.iter().skip(1));
        for (region, next) in pairs {
            assert!(region.end() < next.start(), "{region:?} and {next:?}");
        }
        // 480..512 and the page of the voice messages are all that the radio
        // leaves out of a standard backup.
        for region in menu_regions() {
            let whole = import.iter().any(|part| part.contains_region(region));
            let expected = !matches!(region.start(), 480 | 314_624);
            assert_eq!(whole, expected, "{region:?}");
        }
        let [records, order] = regions::POSITION_MEMORY;
        let [paired, networks] = regions::RADIO_OWNED;
        for region in [records, order, paired, networks] {
            assert!(
                import.iter().any(|part| part.contains_region(region)),
                "the radio takes {region:?}"
            );
        }
        let [calls, positions] = regions::RX_HISTORY;
        let histories = [calls, positions, regions::TX_HISTORY, regions::LINK_HISTORY];
        let received = [regions::APRS_STATIONS, regions::APRS_MESSAGES].concat();
        let not_taken = histories.into_iter().chain(received);
        for region in not_taken.chain(regions::REFUSED) {
            assert!(
                !import.iter().any(|part| part.overlaps(region)),
                "the radio does not take {region:?}"
            );
        }
    }

    #[test]
    fn regions_are_read_in_whole_pages_and_each_page_once() -> TestResult {
        let spans = |regions: &[Region]| -> Vec<(u32, u32)> {
            regions::pages_holding(regions)
                .into_iter()
                .map(|page| (page.address().as_u32(), page.end()))
                .collect()
        };
        let schedule: Vec<Page> = menu_regions().into_iter().flat_map(Region::pages).collect();
        assert_eq!(
            regions::pages_holding(&menu_regions()),
            schedule,
            "the standard schedule stays as it is"
        );
        assert_eq!(
            spans(&[Region::new(300, 301)?, Region::new(8, 60)?]),
            [(8, 48), (48, 56), (56, 256), (256, 416)],
            "whole pages where the radio can be written, and the gap between them"
        );
        assert_eq!(
            spans(&[
                Region::new(0x4_9300, 0x4_9400)?,
                Region::new(0x4_93F4, 0x4_93F8)?,
                Region::new(0x4_93F0, 0x4_93F4)?,
            ]),
            [(0x4_9300, 0x4_9400)],
            "a page that several regions share is read once"
        );
        assert_eq!(
            spans(&[
                Region::new(0x5_D000, 0x5_D180)?,
                Region::new(0x5_D080, 0x5_D200)?
            ]),
            [
                (0x5_D000, 0x5_D100),
                (0x5_D100, 0x5_D180),
                (0x5_D180, 0x5_D200)
            ],
            "regions that overlap where nothing can be written"
        );
        assert_eq!(spans(&[]), []);
        Ok(())
    }

    #[test]
    fn only_the_picture_in_each_profiles_startup_bitmap_is_writable() -> TestResult {
        for profile in Profile::ALL {
            let picture = regions::startup_picture(profile);
            let start = 393_216 + 256_000 * u32::from(profile.index());
            assert_eq!(picture, Region::new(start, start + 153_600)?);
            for address in [start, start + 153_599] {
                let page = writable_page_for(Address::new(address)?).ok_or("picture page")?;
                assert_eq!(page.address().as_u32(), address / 256 * 256);
                assert_eq!(page.len(), 256);
            }
            for address in [start + 153_600, start + 255_999] {
                assert_eq!(writable_page_for(Address::new(address)?), None);
            }
        }
        Ok(())
    }

    #[test]
    fn refused_ranges_are_exact_and_outside_every_region_the_crate_names() -> TestResult {
        for (address, len, refused) in [
            (256, 160, false),
            (256, 161, true),
            (479, 1, true),
            (480, 32, false),
            (0x1d_6f00, 256, false),
            (0x1d_6f01, 256, true),
            (0x1d_70ff, 1, true),
        ] {
            let page = Page::new(Address::new(address)?, len)?;
            assert_eq!(regions::is_refused_page(page), refused, "{page:?}");
        }
        for region in regions::writable_regions()
            .into_iter()
            .chain([regions::STARTUP_BITMAP])
        {
            for refused in regions::REFUSED {
                assert!(!region.overlaps(refused), "{region:?} and {refused:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn fill_header_encodes_the_fill_command() -> TestResult {
        let page = Page::new(Address::new(0x5_1200)?, 256)?;
        assert_eq!(Header::fill_request(page), [b'Z', 0x05, 0x12, 0x00, 0x00]);
        assert_eq!(
            Header::decode(&Header::fill_request(page))?.command(),
            HeaderCommand::Fill
        );
        Ok(())
    }

    #[test]
    fn page_patches_apply_masked_bits() -> TestResult {
        let patch = PagePatch::new(
            Page::new(Address::new(8)?, 40)?,
            vec![
                BytePatch::new(0, 0x0F, 0x05)?,
                BytePatch::new(3, 0xFF, 0xAA)?,
            ],
        )?;
        let mut data = vec![0xF0; 40];
        assert!(
            !patch.is_applied(&data)?,
            "original bytes must not satisfy the new claims"
        );
        patch.apply(&mut data)?;
        assert_eq!(
            data.first().copied(),
            Some(0xF5),
            "unowned high bits must remain unchanged"
        );
        assert_eq!(
            data.get(3).copied(),
            Some(0xAA),
            "full-byte assignment must apply exactly"
        );
        assert!(
            patch.is_applied(&data)?,
            "complete applied page must satisfy every claim"
        );
        Ok(())
    }

    #[test]
    fn page_patch_construction_rejects_invalid_claims() -> TestResult {
        let page = Page::new(Address::new(8)?, 40)?;
        assert!(
            BytePatch::new(0, 0, 0).is_err(),
            "zero mask must not become a meaningless intent"
        );
        assert!(
            BytePatch::new(0, 1, 2).is_err(),
            "value bits outside the mask must be rejected"
        );
        assert!(
            PagePatch::new(page, vec![]).is_err(),
            "empty patch must not prove an intended change"
        );
        assert!(
            PagePatch::new(page, vec![BytePatch::new(40, 0xFF, 7)?]).is_err(),
            "first offset past the fragment must be rejected at construction"
        );
        assert!(
            PagePatch::new(
                page,
                vec![BytePatch::new(0, 1, 1)?, BytePatch::new(0, 1, 1)?]
            )
            .is_err(),
            "overlapping claims must be rejected even when their values agree"
        );
        let patch = PagePatch::new(
            page,
            vec![
                BytePatch::new(3, 1, 1)?,
                BytePatch::new(0, 1, 1)?,
                BytePatch::new(0, 2, 0)?,
            ],
        )?;
        assert_eq!(
            patch.page(),
            page,
            "construction must preserve the transfer page"
        );
        assert_eq!(
            patch.bytes(),
            &[BytePatch::new(0, 3, 1)?, BytePatch::new(3, 1, 1)?],
            "disjoint bit claims must coalesce in sorted offset order"
        );
        assert_eq!(
            patch.bytes().first().copied().map(BytePatch::offset),
            Some(0),
            "first coalesced offset must remain accessible"
        );
        assert_eq!(
            patch.bytes().first().copied().map(BytePatch::mask),
            Some(3),
            "coalesced mask must retain all owned bits"
        );
        assert_eq!(
            patch.bytes().first().copied().map(BytePatch::value),
            Some(1),
            "coalesced value must remain already masked"
        );
        Ok(())
    }

    #[test]
    fn page_patch_buffer_errors_leave_every_byte_unchanged() -> TestResult {
        let patch = PagePatch::new(
            Page::new(Address::new(8)?, 40)?,
            vec![BytePatch::new(0, 0xFF, 7)?],
        )?;
        for len in [0, 1, 39, 41] {
            let mut data = vec![0xA5; len];
            assert!(
                patch.apply(&mut data).is_err(),
                "{len}-byte buffer must not substitute for the complete page"
            );
            assert_eq!(
                data,
                vec![0xA5; len],
                "buffer validation must precede every mutation"
            );
            assert!(
                patch.is_applied(&data).is_err(),
                "partial or oversized data must not become verification evidence"
            );
        }
        Ok(())
    }
}
