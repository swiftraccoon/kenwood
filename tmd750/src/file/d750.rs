//! Validated `.d750` containers with exact stored-byte coverage.
//!
//! A 256-byte header declares either the full 1,929,472-byte image or the
//! 393,216-byte prefix before the startup-screen area. The signature, model
//! marker, reserved byte, and exact signature-selected length are validated.
//! All other header bytes and every stored image byte are preserved exactly.
//! Short files retain only their actual bytes; no erased tail is invented.
//!
//! Scope: container structure only. Firmware layout, radio-type compatibility
//! and settings values are neither validated nor normalized. [`D750Export`]
//! builds the file for a captured configuration in either [`ExportLayout`]:
//! the full layout the official program saves, or the short layout the radio
//! exports to its microSD card. It is the one constructor that fills bytes a
//! capture did not read, and it names that fill.

use crate::error::FileError;
use crate::memory::Configuration;
use crate::protocol::mcp::regions::menu_regions;
use crate::types::{FirmwareIdentity, IMAGE_LENGTH, RadioType, Region};

/// Header length.
pub const HEADER_SIZE: usize = 256;
/// First byte of the startup-screen area; the short file layout ends here.
pub const STARTUP_SCREEN_START: usize = 393_216;
/// Length of a file that carries the whole image.
pub const FILE_SIZE_FULL: usize = HEADER_SIZE + IMAGE_LENGTH;
/// Length of a file saved without the startup-screen area.
pub const FILE_SIZE_WITHOUT_STARTUP_SCREEN: usize = HEADER_SIZE + STARTUP_SCREEN_START;

const FULL_SIGNATURE: &[u8; 8] = b"MCP-D750";
const MODEL_MARKER: &[u8; 7] = b"TM-D750";
/// Header bytes from offset 8 that hold a version marker, before the model
/// marker at offset 16.
const VERSION_FIELD_SIZE: usize = 8;

/// Image coverage selected by a validated configuration header's signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileLayout {
    /// `MCP-D750` at header offset zero: header plus the whole image.
    Full,
    /// `TM-D750` at header offset zero: only the image prefix before the
    /// startup-screen area. Bytes beyond the prefix are absent, not erased.
    WithoutStartupScreen,
}

impl FileLayout {
    /// Image bytes stored in a file of this layout.
    #[must_use]
    pub const fn image_bytes(self) -> usize {
        match self {
            Self::Full => IMAGE_LENGTH,
            Self::WithoutStartupScreen => STARTUP_SCREEN_START,
        }
    }

    /// Total file length.
    #[must_use]
    pub const fn file_size(self) -> usize {
        HEADER_SIZE + self.image_bytes()
    }
}

/// A validated 256-byte header with an immutable, signature-selected layout.
///
/// [`TryFrom`] checks the known signature, `TM-D750` model marker at offset 16,
/// and zero reserved byte at offset 32. The short signature occupies seven
/// bytes; its eighth byte remains opaque. Version, radio-type, comment, and
/// other metadata bytes are retained without interpreting their semantics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigHeader {
    raw: [u8; HEADER_SIZE],
    layout: FileLayout,
}

impl ConfigHeader {
    /// Construct the blank-comment MCP-D750 V1.00 compatibility header.
    ///
    /// This header is for [`FileLayout::Full`]. It contains `MCP-D750` at offset
    /// 0, the format's application-version marker `V1.00` at offset 8, `TM-D750`
    /// at offset 16, zero at offset 32, and the three radio-type components at
    /// offset 128 without their separators. All other bytes are `0xFF`.
    /// The application marker describes the reproduced file format, not this
    /// library's version or the radio's firmware.
    ///
    /// Radio-type components are stored without their separators, so `K,2,1`
    /// becomes the three ASCII bytes `K21`; no component meaning is inferred.
    /// Construction does not touch, validate, or normalize an image;
    /// [`D750Export`] builds the image for a captured configuration and names
    /// the fill of the bytes the capture did not read.
    ///
    /// # Errors
    ///
    /// Returns [`FileError::UnsupportedRadioType`] unless `radio_type` consists
    /// of exactly three non-comma graphic ASCII bytes, separated by commas.
    /// Other shapes remain valid opaque [`RadioType`] values but have no
    /// supported representation in a newly constructed header.
    pub fn for_mcp_d750(radio_type: &RadioType) -> Result<Self, FileError> {
        let components = type_components(radio_type)?;
        Ok(Self {
            raw: header_bytes(&[
                (0, FULL_SIGNATURE.as_slice()),
                (8, b"V1.00".as_slice()),
                (16, MODEL_MARKER.as_slice()),
                (32, &[0]),
                (128, components.as_slice()),
            ]),
            layout: FileLayout::Full,
        })
    }

    /// Construct the header of the configuration file the radio exports to
    /// its microSD card (Menu 800, Config Data).
    ///
    /// This header is for [`FileLayout::WithoutStartupScreen`]. It contains
    /// `TM-D750` at offset 0, `V` followed by `firmware` at offset 8,
    /// `TM-D750` at offset 16, zero at offset 32, and the three radio-type
    /// components at offset 128 as [`Self::for_mcp_d750`] stores them. All
    /// other bytes are `0xFF`. Firmware 1.02, type `K,2,1`, exported exactly
    /// these bytes, with `V1.02` at offset 8.
    ///
    /// # Errors
    ///
    /// Returns [`FileError::UnsupportedRadioType`] for a radio type
    /// [`Self::for_mcp_d750`] refuses, and [`FileError::UnsupportedFirmware`]
    /// for an eight-byte firmware version, which with its `V` overruns the
    /// eight bytes before offset 16.
    pub fn for_radio_export(
        radio_type: &RadioType,
        firmware: &FirmwareIdentity,
    ) -> Result<Self, FileError> {
        let components = type_components(radio_type)?;
        let version = [b"V".as_slice(), firmware.as_str().as_bytes()].concat();
        if version.len() > VERSION_FIELD_SIZE {
            return Err(FileError::UnsupportedFirmware {
                payload: firmware.as_str().to_owned(),
            });
        }
        Ok(Self {
            raw: header_bytes(&[
                (0, MODEL_MARKER.as_slice()),
                (8, &version),
                (16, MODEL_MARKER.as_slice()),
                (32, &[0]),
                (128, components.as_slice()),
            ]),
            layout: FileLayout::WithoutStartupScreen,
        })
    }

    /// Every original header byte, including uninterpreted metadata.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; HEADER_SIZE] {
        &self.raw
    }

    /// The layout declared by this header's validated signature.
    #[must_use]
    pub const fn layout(&self) -> FileLayout {
        self.layout
    }

    /// The three radio-type bytes at offset 128: the type's components
    /// without their separators, `K21` for `K,2,1`.
    #[must_use]
    pub fn radio_type_bytes(&self) -> [u8; 3] {
        let mut bytes = [0; 3];
        for (destination, source) in bytes.iter_mut().zip(self.raw.iter().skip(128)) {
            *destination = *source;
        }
        bytes
    }
}

impl TryFrom<[u8; HEADER_SIZE]> for ConfigHeader {
    type Error = FileError;

    fn try_from(raw: [u8; HEADER_SIZE]) -> Result<Self, Self::Error> {
        let signature = raw
            .first_chunk::<8>()
            .copied()
            .unwrap_or_else(|| unreachable!("a fixed-size header contains its signature"));
        let layout = if &signature == FULL_SIGNATURE {
            FileLayout::Full
        } else if signature.starts_with(MODEL_MARKER) {
            FileLayout::WithoutStartupScreen
        } else {
            return Err(FileError::InvalidSignature { found: signature });
        };
        let model: [u8; 7] = raw
            .get(16..23)
            .and_then(|bytes| bytes.try_into().ok())
            .unwrap_or_else(|| unreachable!("a fixed-size header contains its model marker"));
        if &model != MODEL_MARKER {
            return Err(FileError::InvalidModel { found: model });
        }
        let reserved = raw
            .get(32)
            .copied()
            .unwrap_or_else(|| unreachable!("a fixed-size header contains its reserved byte"));
        if reserved != 0 {
            return Err(FileError::NonzeroReservedByte { value: reserved });
        }
        Ok(Self { raw, layout })
    }
}

/// The three radio-type components without their separators.
fn type_components(radio_type: &RadioType) -> Result<[u8; 3], FileError> {
    let unsupported = || FileError::UnsupportedRadioType {
        payload: radio_type.as_str().to_owned(),
    };
    let [first, b',', second, b',', third] = radio_type.as_str().as_bytes() else {
        return Err(unsupported());
    };
    let components = [*first, *second, *third];
    if components.contains(&b',') {
        return Err(unsupported());
    }
    Ok(components)
}

/// A header of `0xFF` bytes holding each field's bytes from its offset.
fn header_bytes(fields: &[(usize, &[u8])]) -> [u8; HEADER_SIZE] {
    let mut bytes = [0xFF; HEADER_SIZE];
    for &(offset, value) in fields {
        for (destination, source) in bytes.iter_mut().skip(offset).zip(value) {
            *destination = *source;
        }
    }
    bytes
}

/// A validated header and exactly the image bytes declared by its signature.
///
/// Header and payload lengths cannot diverge after construction. Short files
/// retain no synthetic startup-screen bytes and cannot be silently promoted
/// to full files. To construct a different container, supply a matching
/// validated header and complete payload to [`Self::new`].
///
/// ```compile_fail
/// use kenwood_tmd750::{FileLayout, RadioConfig};
/// fn change_layout(config: &mut RadioConfig) {
///     config.layout = FileLayout::Full;
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadioConfig {
    header: ConfigHeader,
    image: Vec<u8>,
}

impl RadioConfig {
    /// Combine a validated header with its complete, exact-length image payload.
    ///
    /// The payload is stored verbatim: no gap filling or image normalization
    /// occurs, so the caller owns the provenance of every supplied byte.
    ///
    /// # Errors
    ///
    /// Returns [`FileError::ImageLength`] unless `image` contains exactly the
    /// image length declared by `header.layout()`.
    pub fn new(header: ConfigHeader, image: Vec<u8>) -> Result<Self, FileError> {
        let expected = header.layout().image_bytes();
        if image.len() != expected {
            return Err(FileError::ImageLength {
                actual: image.len(),
                expected,
            });
        }
        Ok(Self { header, image })
    }

    /// Borrow the validated header and its unchanged opaque metadata.
    #[must_use]
    pub const fn header(&self) -> &ConfigHeader {
        &self.header
    }

    /// The immutable layout selected by the header signature.
    #[must_use]
    pub const fn layout(&self) -> FileLayout {
        self.header.layout()
    }

    /// Borrow only image bytes actually stored in the file, excluding the header.
    ///
    /// The slice length is [`FileLayout::image_bytes`] for this configuration's
    /// layout. Image address zero is slice offset zero; short-file bytes at or
    /// beyond [`STARTUP_SCREEN_START`] do not exist.
    #[must_use]
    pub fn image_bytes(&self) -> &[u8] {
        &self.image
    }

    /// Mutably borrow the fixed-length stored payload without changing coverage.
    ///
    /// Setting values are not validated. Header bytes and payload length remain
    /// immutable, and serialization retains every supplied payload byte without
    /// normalization.
    #[must_use]
    pub fn image_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.image
    }

    /// Consume the container without changing its validated header or payload.
    #[must_use]
    pub fn into_parts(self) -> (ConfigHeader, Vec<u8>) {
        (self.header, self.image)
    }

    /// Serialize the validated header followed by the exact stored payload.
    ///
    /// Unmodified parsed files round-trip byte for byte. No image normalization,
    /// padding, gap filling, or layout conversion occurs.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.layout().file_size());
        bytes.extend_from_slice(self.header.as_bytes());
        bytes.extend_from_slice(&self.image);
        bytes
    }
    /// Parse a structurally valid full or short `.d750` configuration.
    ///
    /// The header signature selects the required payload length; total length
    /// alone is not a format discriminator. All opaque header metadata and image
    /// bytes are retained. No bytes beyond a short file's coverage are invented.
    ///
    /// # Errors
    ///
    /// Returns [`FileError::HeaderTooShort`] for an incomplete header,
    /// [`FileError::InvalidSignature`], [`FileError::InvalidModel`], or
    /// [`FileError::NonzeroReservedByte`] for an invalid known header field, and
    /// [`FileError::Length`] when the remaining length disagrees with the signature.
    pub fn from_bytes(data: &[u8]) -> Result<Self, FileError> {
        let header_length_error = || FileError::HeaderTooShort {
            actual: data.len(),
            minimum: HEADER_SIZE,
        };
        let header = data
            .first_chunk::<HEADER_SIZE>()
            .copied()
            .ok_or_else(header_length_error)?;
        let header = ConfigHeader::try_from(header)?;
        let expected = header.layout().file_size();
        if data.len() != expected {
            return Err(FileError::Length {
                actual: data.len(),
                expected,
            });
        }
        let image = data
            .get(HEADER_SIZE..)
            .ok_or_else(header_length_error)?
            .to_vec();
        Self::new(header, image)
    }
}

/// Fill for image bytes a capture did not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UncapturedFill {
    /// `0xFF`, the official program's fresh-container fill.
    Erased,
    /// `0x00`, the value every byte of the startup-screen area held on
    /// firmware 1.02.
    Zero,
}

impl UncapturedFill {
    /// The fill byte.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::Erased => 0xFF,
            Self::Zero => 0x00,
        }
    }
}

/// The `.d750` file an export reproduces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportLayout {
    /// The file the official program saves: [`FileLayout::Full`] under
    /// [`ConfigHeader::for_mcp_d750`], with image byte 0 holding the radio
    /// type's image type code and bytes 1 to 7 holding `0xFF`.
    Program,
    /// The file the radio exports to its microSD card (Menu 800, Config
    /// Data): [`FileLayout::WithoutStartupScreen`] under
    /// [`ConfigHeader::for_radio_export`], with image bytes 0 to 5 holding
    /// `0xFF`. Captured bytes at or past [`STARTUP_SCREEN_START`] lie outside
    /// it.
    Radio,
}

impl ExportLayout {
    /// The image bytes the export normalizes, whatever the capture holds
    /// there: bytes 0 to 7 of [`Self::Program`], 0 to 5 of [`Self::Radio`].
    const fn normalized_prefix(self) -> usize {
        match self {
            Self::Program => 8,
            Self::Radio => 6,
        }
    }
}

/// Image byte 0 as the official program's serializer stores it for `radio_type`.
///
/// `K,2,1` stores `0x02`, the value firmware 1.02 also holds at address 0.
/// No other type's code is established.
fn image_type_code(radio_type: &RadioType) -> Option<u8> {
    match radio_type.as_str() {
        "K,2,1" => Some(0x02),
        _ => None,
    }
}

/// The ranges of `start..end` that `coverage` (sorted, non-overlapping)
/// leaves unread, in address order.
fn uncaptured(coverage: &[Region], start: u32, end: u32) -> Vec<Region> {
    let gap = |start: u32, end: u32| {
        Region::new(start, end)
            .unwrap_or_else(|_| unreachable!("a gap between sorted regions is inside the image"))
    };
    let mut gaps = Vec::new();
    let mut cursor = start;
    for region in coverage {
        if region.start() >= end {
            break;
        }
        if region.start() > cursor {
            gaps.push(gap(cursor, region.start()));
        }
        cursor = cursor.max(region.end());
    }
    if cursor < end {
        gaps.push(gap(cursor, end));
    }
    gaps
}

/// A `.d750` file built from a captured configuration in an
/// [`ExportLayout`].
///
/// The header is the layout's. The image holds every captured page at its
/// address, up to the layout's image length, and the named
/// [`UncapturedFill`] everywhere else, then the layout's normalization of its
/// first bytes. The official program seeds unread bytes from its current
/// model instead, so an [`ExportLayout::Program`] export equals an official
/// save only where the capture reached. On firmware 1.02, type `K,2,1`, the
/// radio's own export held its stored image after byte 5, so an
/// [`ExportLayout::Radio`] export equals that export where the capture
/// reached. No exported file has been opened by the official program or
/// imported by the radio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct D750Export {
    config: RadioConfig,
    layout: ExportLayout,
    uncaptured: Vec<Region>,
    fill: UncapturedFill,
}

impl D750Export {
    /// Build the `layout` file for `configuration`, which must hold every
    /// standard page.
    ///
    /// # Errors
    ///
    /// Returns [`FileError::IncompleteStandardCoverage`] naming the first
    /// standard region the capture lacks, then the errors of the layout's
    /// header constructor, [`ConfigHeader::for_mcp_d750`] or
    /// [`ConfigHeader::for_radio_export`], and for [`ExportLayout::Program`]
    /// [`FileError::UnknownImageTypeCode`] when the radio type has no pinned
    /// image type code.
    pub fn new(
        configuration: &Configuration,
        layout: ExportLayout,
        fill: UncapturedFill,
    ) -> Result<Self, FileError> {
        if let Some(missing) = menu_regions()
            .into_iter()
            .find(|region| !configuration.covers(*region))
        {
            return Err(FileError::IncompleteStandardCoverage {
                start: missing.start(),
                end: missing.end(),
            });
        }
        let identity = configuration.identity();
        let (header, first_byte) = match layout {
            ExportLayout::Program => {
                let header = ConfigHeader::for_mcp_d750(&identity.radio_type)?;
                let code = image_type_code(&identity.radio_type).ok_or_else(|| {
                    FileError::UnknownImageTypeCode {
                        payload: identity.radio_type.as_str().to_owned(),
                    }
                })?;
                (header, code)
            }
            ExportLayout::Radio => (
                ConfigHeader::for_radio_export(&identity.radio_type, &identity.firmware)?,
                0xFF,
            ),
        };
        let mut image = vec![fill.byte(); header.layout().image_bytes()];
        for page in configuration.pages() {
            let bytes = configuration
                .bytes(page.region())
                .unwrap_or_else(|_| unreachable!("a captured page has coverage"));
            for (destination, source) in image.iter_mut().skip(page.address().as_usize()).zip(bytes)
            {
                *destination = *source;
            }
        }
        for (index, byte) in image
            .iter_mut()
            .take(layout.normalized_prefix())
            .enumerate()
        {
            *byte = if index == 0 { first_byte } else { 0xFF };
        }
        let to_address = |length: usize| {
            u32::try_from(length).unwrap_or_else(|_| unreachable!("image offsets fit u32"))
        };
        let uncaptured = uncaptured(
            configuration.coverage(),
            to_address(layout.normalized_prefix()),
            to_address(image.len()),
        );
        Ok(Self {
            config: RadioConfig::new(header, image)?,
            layout,
            uncaptured,
            fill,
        })
    }

    /// The file.
    #[must_use]
    pub const fn config(&self) -> &RadioConfig {
        &self.config
    }

    /// The file, consuming the export.
    #[must_use]
    pub fn into_config(self) -> RadioConfig {
        self.config
    }

    /// The layout the file reproduces.
    #[must_use]
    pub const fn layout(&self) -> ExportLayout {
        self.layout
    }

    /// Image regions of the file the capture did not read and the fill wrote,
    /// in address order; the layout's normalized first bytes are not listed.
    #[must_use]
    pub fn uncaptured(&self) -> &[Region] {
        &self.uncaptured
    }

    /// The fill written to the uncaptured regions.
    #[must_use]
    pub const fn fill(&self) -> UncapturedFill {
        self.fill
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::restore::RestorePlan;
    use crate::protocol::mcp::regions::STARTUP_BITMAP;
    use crate::radio::Identity;
    use crate::types::{Address, IMAGE_LENGTH_U32, Page, RadioModel};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Bytes of a page derived from its addresses.
    fn pattern(page: Page) -> Vec<u8> {
        (0..page.len())
            .map(|offset| u8::try_from((page.address().as_usize() + offset) % 251).unwrap_or(0))
            .collect()
    }

    /// A TM-D750 identity reporting `firmware` and `radio_type`.
    fn identity(firmware: &str, radio_type: &str) -> Result<Identity, Box<dyn std::error::Error>> {
        Ok(Identity {
            model: RadioModel::TmD750,
            firmware: FirmwareIdentity::new(firmware)?,
            radio_type: RadioType::new(radio_type)?,
        })
    }

    /// Every standard page, patterned, plus `extra` pages, for `radio_type`
    /// on firmware 1.02.
    fn captured(
        radio_type: &str,
        extra: &[(u32, Vec<u8>)],
    ) -> Result<Configuration, Box<dyn std::error::Error>> {
        captured_as(identity("1.02", radio_type)?, extra)
    }

    /// Every standard page, patterned, plus `extra` pages, read from
    /// `identity`.
    fn captured_as(
        identity: Identity,
        extra: &[(u32, Vec<u8>)],
    ) -> Result<Configuration, Box<dyn std::error::Error>> {
        let mut pages: Vec<(Page, Vec<u8>)> = menu_regions()
            .into_iter()
            .flat_map(Region::pages)
            .map(|page| (page, pattern(page)))
            .collect();
        for (address, data) in extra {
            pages.push((
                Page::new(Address::new(*address)?, data.len())?,
                data.clone(),
            ));
        }
        Ok(Configuration::from_pages(identity, pages)?)
    }

    #[test]
    fn uncaptured_fill_bytes_are_erased_or_zero() {
        assert_eq!(UncapturedFill::Erased.byte(), 0xFF);
        assert_eq!(UncapturedFill::Zero.byte(), 0x00);
    }

    #[test]
    fn export_places_captured_pages_fills_the_rest_and_normalizes_the_prefix() -> TestResult {
        let configuration = captured("K,2,1", &[])?;
        for fill in [UncapturedFill::Erased, UncapturedFill::Zero] {
            let export = D750Export::new(&configuration, ExportLayout::Program, fill)?;
            assert_eq!(export.layout(), ExportLayout::Program);
            let config = export.config();
            assert_eq!(
                config.header(),
                &ConfigHeader::for_mcp_d750(&RadioType::new("K,2,1")?)?,
                "the export carries the official full-layout header"
            );
            let image = config.image_bytes();
            assert_eq!(image.len(), IMAGE_LENGTH);
            assert_eq!(
                image.first().copied(),
                Some(0x02),
                "byte 0 is the image type code"
            );
            assert_eq!(
                image.get(1..8),
                Some([0xFF; 7].as_slice()),
                "bytes 1 to 7 are 0xFF"
            );
            let page = Page::new(Address::new(56)?, 200)?;
            assert_eq!(
                image.get(56..256),
                Some(pattern(page).as_slice()),
                "a captured page is placed at its address"
            );
            for address in [48, 416, 86_016, 393_216, IMAGE_LENGTH - 1] {
                assert_eq!(
                    image.get(address).copied(),
                    Some(fill.byte()),
                    "uncaptured byte {address} holds the {fill:?} fill"
                );
            }
            assert_eq!(export.fill(), fill);
        }
        Ok(())
    }

    #[test]
    fn export_normalizes_the_first_eight_bytes_even_when_captured() -> TestResult {
        let configuration = captured("K,2,1", &[(0, vec![0x11; 8]), (48, vec![0x11; 8])])?;
        let export = D750Export::new(
            &configuration,
            ExportLayout::Program,
            UncapturedFill::Erased,
        )?;
        let image = export.config().image_bytes();
        assert_eq!(
            image.get(..8),
            Some([0x02, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF].as_slice()),
            "the official save rewrites bytes 0 to 7 whatever the capture holds"
        );
        assert_eq!(
            image.get(48..56),
            Some([0x11; 8].as_slice()),
            "a captured page outside the prefix is placed as read"
        );
        assert_eq!(
            export.uncaptured().first().copied(),
            Some(Region::new(416, 480)?),
            "with 0..8 and 48..56 captured, the first uncaptured region is 416..480"
        );
        Ok(())
    }

    #[test]
    fn export_lists_every_uncaptured_region_outside_the_normalized_prefix() -> TestResult {
        let configuration = captured("K,2,1", &[])?;
        let export = D750Export::new(
            &configuration,
            ExportLayout::Program,
            UncapturedFill::Erased,
        )?;
        let regions = export.uncaptured();
        assert_eq!(regions.first().copied(), Some(Region::new(48, 56)?));
        assert!(regions.contains(&Region::new(416, 480)?));
        assert!(regions.contains(&Region::new(86_016, 150_784)?));
        assert_eq!(
            regions.last().copied(),
            Some(Region::new(376_320, IMAGE_LENGTH_U32)?),
            "everything after slot 5's last block is uncaptured"
        );
        let covered: u32 = configuration
            .coverage()
            .iter()
            .map(|region| region.len())
            .sum();
        let gaps: u32 = regions.iter().map(|region| region.len()).sum();
        assert_eq!(
            covered + gaps + 8,
            IMAGE_LENGTH_U32,
            "coverage, the gaps and the normalized bytes 0 to 7 partition the image"
        );
        assert!(
            regions.iter().all(|gap| configuration
                .coverage()
                .iter()
                .all(|region| { gap.end() <= region.start() || region.end() <= gap.start() })),
            "no uncaptured region overlaps the coverage"
        );
        let with_screen = captured(
            "K,2,1",
            &STARTUP_BITMAP
                .pages()
                .into_iter()
                .map(|page| (page.address().as_u32(), vec![0; page.len()]))
                .collect::<Vec<_>>(),
        )?;
        let export = D750Export::new(&with_screen, ExportLayout::Program, UncapturedFill::Erased)?;
        assert_eq!(
            export.uncaptured().last().copied(),
            Some(Region::new(STARTUP_BITMAP.end(), IMAGE_LENGTH_U32)?),
            "a captured startup-screen area leaves only the final page uncaptured after it"
        );
        assert_eq!(
            export.config().image_bytes().get(393_216).copied(),
            Some(0),
            "captured startup-screen bytes are placed, not filled"
        );
        Ok(())
    }

    #[test]
    fn export_requires_every_standard_region() -> TestResult {
        let pages: Vec<(Page, Vec<u8>)> = menu_regions()
            .into_iter()
            .flat_map(Region::pages)
            .filter(|page| page.address().as_u32() != 8)
            .map(|page| (page, pattern(page)))
            .collect();
        let configuration = Configuration::from_pages(identity("1.02", "K,2,1")?, pages)?;
        for layout in [ExportLayout::Program, ExportLayout::Radio] {
            let result = D750Export::new(&configuration, layout, UncapturedFill::Erased);
            assert_eq!(
                result.err(),
                Some(FileError::IncompleteStandardCoverage { start: 8, end: 48 }),
                "the first missing standard region is named for {layout:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn export_rejects_types_without_a_header_form_or_a_pinned_image_code() -> TestResult {
        let no_code = D750Export::new(
            &captured("J,0,1", &[])?,
            ExportLayout::Program,
            UncapturedFill::Erased,
        );
        assert_eq!(
            no_code.err(),
            Some(FileError::UnknownImageTypeCode {
                payload: "J,0,1".to_owned()
            })
        );
        for layout in [ExportLayout::Program, ExportLayout::Radio] {
            let no_header =
                D750Export::new(&captured("K,22,1", &[])?, layout, UncapturedFill::Erased);
            assert_eq!(
                no_header.err(),
                Some(FileError::UnsupportedRadioType {
                    payload: "K,22,1".to_owned()
                }),
                "{layout:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn export_round_trips_through_the_parser_and_restores_nothing() -> TestResult {
        let configuration = captured("K,2,1", &[])?;
        let export = D750Export::new(&configuration, ExportLayout::Program, UncapturedFill::Zero)?;
        let bytes = export.config().to_bytes();
        assert_eq!(bytes.len(), FILE_SIZE_FULL);
        assert_eq!(
            RadioConfig::from_bytes(&bytes)?,
            *export.config(),
            "the exported file parses back to the same container"
        );
        let plan = RestorePlan::from_d750(&configuration, export.config())?;
        assert!(
            plan.replacements().is_empty(),
            "restoring an export onto its own capture changes no page"
        );
        assert_eq!(export.clone().into_config(), *export.config());
        Ok(())
    }

    /// The header firmware 1.02, type `K,2,1`, wrote to its microSD export.
    fn radio_export_header() -> Result<[u8; HEADER_SIZE], Box<dyn std::error::Error>> {
        let mut expected = [0xFF; HEADER_SIZE];
        for (range, bytes) in [
            (0..8, b"TM-D750\xFF".as_slice()),
            (8..16, b"V1.02\xFF\xFF\xFF".as_slice()),
            (16..23, b"TM-D750".as_slice()),
            (32..33, b"\x00".as_slice()),
            (128..131, b"K21".as_slice()),
        ] {
            expected
                .get_mut(range)
                .ok_or("a header field")?
                .copy_from_slice(bytes);
        }
        Ok(expected)
    }

    #[test]
    fn radio_export_header_pins_every_byte() -> TestResult {
        let header = ConfigHeader::for_radio_export(
            &RadioType::new("K,2,1")?,
            &FirmwareIdentity::new("1.02")?,
        )?;
        let expected = radio_export_header()?;
        assert_eq!(
            header.as_bytes(),
            &expected,
            "the radio-export header reproduces every byte the radio wrote"
        );
        assert_eq!(header.layout(), FileLayout::WithoutStartupScreen);
        assert_eq!(header.radio_type_bytes(), *b"K21");
        assert_eq!(
            ConfigHeader::try_from(expected)?,
            header,
            "the constructed header satisfies the parsing invariants"
        );
        Ok(())
    }

    #[test]
    fn radio_export_header_holds_the_firmware_after_a_v() -> TestResult {
        let radio_type = RadioType::new("K,2,1")?;
        let longest =
            ConfigHeader::for_radio_export(&radio_type, &FirmwareIdentity::new("1.02.AZ")?)?;
        assert_eq!(
            longest.as_bytes().get(8..16),
            Some(b"V1.02.AZ".as_slice()),
            "a seven-byte version fills the field up to the model marker"
        );
        assert_eq!(
            longest.as_bytes().get(16..23),
            Some(b"TM-D750".as_slice()),
            "the model marker follows unchanged"
        );
        let short = ConfigHeader::for_radio_export(&radio_type, &FirmwareIdentity::new("2")?)?;
        assert_eq!(
            short.as_bytes().get(8..16),
            Some(b"V2\xFF\xFF\xFF\xFF\xFF\xFF".as_slice()),
            "a shorter version is padded with 0xFF"
        );
        assert_eq!(
            ConfigHeader::for_radio_export(&radio_type, &FirmwareIdentity::new("1.02.AZM")?),
            Err(FileError::UnsupportedFirmware {
                payload: "1.02.AZM".to_owned()
            }),
            "an eight-byte version with its V overruns the model marker"
        );
        for payload in ["J", "K,22,1", "K,2,1,0"] {
            assert_eq!(
                ConfigHeader::for_radio_export(
                    &RadioType::new(payload)?,
                    &FirmwareIdentity::new("1.02")?
                ),
                Err(FileError::UnsupportedRadioType {
                    payload: payload.to_owned()
                }),
                "the type rule is the official header's"
            );
        }
        Ok(())
    }

    #[test]
    fn radio_export_blanks_bytes_0_to_5_and_keeps_the_captured_bytes_6_and_7() -> TestResult {
        let configuration = captured(
            "K,2,1",
            &[(0, vec![0x02, 0x01, 0xFF, 0x00, 0x00, 0xFF, 0x00, 0xFF])],
        )?;
        let export = D750Export::new(&configuration, ExportLayout::Radio, UncapturedFill::Zero)?;
        assert_eq!(export.layout(), ExportLayout::Radio);
        let config = export.config();
        assert_eq!(
            config.header().as_bytes(),
            &radio_export_header()?,
            "the export carries the radio's header"
        );
        let image = config.image_bytes();
        assert_eq!(
            image.get(..8),
            Some([0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0xFF].as_slice()),
            "the radio's export blanks bytes 0 to 5 and keeps bytes 6 and 7"
        );
        let other = captured("K,2,1", &[(0, vec![0x11; 8])])?;
        let image = D750Export::new(&other, ExportLayout::Radio, UncapturedFill::Zero)?
            .into_config()
            .into_parts()
            .1;
        assert_eq!(
            image.get(5..8),
            Some([0xFF, 0x11, 0x11].as_slice()),
            "bytes 6 and 7 are whatever the capture holds"
        );
        Ok(())
    }

    #[test]
    fn radio_export_is_the_short_layout_with_the_fill_in_unread_bytes() -> TestResult {
        let configuration = captured("K,2,1", &[])?;
        for fill in [UncapturedFill::Erased, UncapturedFill::Zero] {
            let export = D750Export::new(&configuration, ExportLayout::Radio, fill)?;
            let image = export.config().image_bytes();
            assert_eq!(image.len(), STARTUP_SCREEN_START);
            assert_eq!(
                image.get(..6),
                Some([0xFF; 6].as_slice()),
                "bytes 0 to 5 are 0xFF whatever the fill"
            );
            for address in [6, 7, 48, 416, 86_016, 0x2_0000, 393_215] {
                assert_eq!(
                    image.get(address).copied(),
                    Some(fill.byte()),
                    "uncaptured byte {address} holds the {fill:?} fill"
                );
            }
            let page = Page::new(Address::new(56)?, 200)?;
            assert_eq!(
                image.get(56..256),
                Some(pattern(page).as_slice()),
                "a captured page is placed at its address"
            );
            let regions = export.uncaptured();
            assert_eq!(regions.first().copied(), Some(Region::new(6, 8)?));
            assert_eq!(
                regions.last().copied(),
                Some(Region::new(376_320, 393_216)?),
                "the short layout ends at the startup-screen area"
            );
            let covered: u32 = configuration
                .coverage()
                .iter()
                .map(|region| region.len())
                .sum();
            let gaps: u32 = regions.iter().map(|region| region.len()).sum();
            assert_eq!(
                covered + gaps + 6,
                393_216,
                "coverage, the gaps and the blanked bytes 0 to 5 partition the image"
            );
        }
        Ok(())
    }

    #[test]
    fn radio_export_round_trips_through_the_parser_and_restores_nothing() -> TestResult {
        let configuration = captured("K,2,1", &[])?;
        let export = D750Export::new(&configuration, ExportLayout::Radio, UncapturedFill::Erased)?;
        let bytes = export.config().to_bytes();
        assert_eq!(bytes.len(), 393_472);
        assert_eq!(bytes.len(), FILE_SIZE_WITHOUT_STARTUP_SCREEN);
        let parsed = RadioConfig::from_bytes(&bytes)?;
        assert_eq!(parsed.layout(), FileLayout::WithoutStartupScreen);
        assert_eq!(
            parsed,
            *export.config(),
            "the exported file parses back to the same container"
        );
        let plan = RestorePlan::from_d750(&configuration, &parsed)?;
        assert!(
            plan.replacements().is_empty(),
            "restoring a radio-layout export onto its own capture changes no page"
        );
        Ok(())
    }

    #[test]
    fn radio_export_refuses_nothing_the_program_export_accepts_but_a_long_firmware() -> TestResult {
        let screen: Vec<(u32, Vec<u8>)> = STARTUP_BITMAP
            .pages()
            .into_iter()
            .map(|page| (page.address().as_u32(), vec![0; page.len()]))
            .collect();
        let configurations = [
            captured("K,2,1", &[])?,
            captured("K,2,1", &[(0, vec![0x11; 8])])?,
            captured("K,2,1", &screen)?,
            captured("J,0,1", &[])?,
            captured("K,22,1", &[])?,
            captured_as(identity("1.0", "K,2,1")?, &[])?,
        ];
        for configuration in &configurations {
            for fill in [UncapturedFill::Erased, UncapturedFill::Zero] {
                let program = D750Export::new(configuration, ExportLayout::Program, fill);
                let radio = D750Export::new(configuration, ExportLayout::Radio, fill);
                assert!(
                    program.is_err() || radio.is_ok(),
                    "{:?}: {radio:?}",
                    configuration.identity()
                );
            }
        }
        let unknown_code = D750Export::new(
            &captured("J,0,1", &[])?,
            ExportLayout::Radio,
            UncapturedFill::Erased,
        )?;
        assert_eq!(
            unknown_code.config().header().radio_type_bytes(),
            *b"J01",
            "the radio layout stores no image type code, so it needs none"
        );
        let with_screen = D750Export::new(
            &captured("K,2,1", &screen)?,
            ExportLayout::Radio,
            UncapturedFill::Erased,
        )?;
        assert_eq!(
            with_screen.config().image_bytes().len(),
            STARTUP_SCREEN_START,
            "captured startup-screen bytes lie outside the radio's layout"
        );
        let long_firmware = captured_as(identity("1.02.AZM", "K,2,1")?, &[])?;
        assert!(
            D750Export::new(
                &long_firmware,
                ExportLayout::Program,
                UncapturedFill::Erased
            )
            .is_ok(),
            "the program layout carries no firmware"
        );
        assert_eq!(
            D750Export::new(&long_firmware, ExportLayout::Radio, UncapturedFill::Erased).err(),
            Some(FileError::UnsupportedFirmware {
                payload: "1.02.AZM".to_owned()
            }),
            "an eight-byte firmware has no radio-layout header"
        );
        Ok(())
    }

    fn sample_header(layout: FileLayout) -> Result<[u8; HEADER_SIZE], Box<dyn std::error::Error>> {
        let mut bytes = [0xA5; HEADER_SIZE];
        let signature = match layout {
            FileLayout::Full => b"MCP-D750".as_slice(),
            FileLayout::WithoutStartupScreen => b"TM-D750".as_slice(),
        };
        bytes
            .get_mut(..signature.len())
            .ok_or("signature range missing")?
            .copy_from_slice(signature);
        bytes
            .get_mut(16..23)
            .ok_or("model range missing")?
            .copy_from_slice(b"TM-D750");
        *bytes.get_mut(32).ok_or("reserved byte missing")? = 0;
        Ok(bytes)
    }

    fn sample(layout: FileLayout) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut data = sample_header(layout)?.to_vec();
        for index in 0..layout.image_bytes() {
            data.push(u8::try_from(index % 251)?);
        }
        Ok(data)
    }

    #[test]
    fn full_files_round_trip() -> TestResult {
        let data = sample(FileLayout::Full)?;
        let config = RadioConfig::from_bytes(&data)?;
        assert_eq!(
            config.layout(),
            FileLayout::Full,
            "full signature selects full coverage"
        );
        assert_eq!(
            config.image_bytes().len(),
            IMAGE_LENGTH,
            "full files retain the exact image length"
        );
        // 1000 % 251 == 247
        assert_eq!(
            config.image_bytes().get(1000).copied(),
            Some(247),
            "image offsets exclude the header"
        );
        assert_eq!(
            config.to_bytes(),
            data,
            "full files round-trip every header and image byte"
        );
        Ok(())
    }

    #[test]
    fn short_files_preserve_only_their_actual_coverage_and_round_trip() -> TestResult {
        let data = sample(FileLayout::WithoutStartupScreen)?;
        let config = RadioConfig::from_bytes(&data)?;
        assert_eq!(
            config.layout(),
            FileLayout::WithoutStartupScreen,
            "short signature selects prefix-only coverage"
        );
        assert_eq!(
            config.image_bytes().len(),
            STARTUP_SCREEN_START,
            "short files must not acquire a synthetic tail"
        );
        assert_eq!(
            config.image_bytes().get(STARTUP_SCREEN_START),
            None,
            "absent startup-screen bytes must not read as erased flash"
        );
        assert_eq!(
            config.to_bytes(),
            data,
            "short files round-trip every stored byte without normalization"
        );
        Ok(())
    }

    #[test]
    fn file_length_errors_name_the_signature_selected_length() -> TestResult {
        for layout in [FileLayout::Full, FileLayout::WithoutStartupScreen] {
            let mut data = sample(layout)?;
            let _removed = data.pop();
            assert_eq!(
                RadioConfig::from_bytes(&data),
                Err(FileError::Length {
                    actual: layout.file_size() - 1,
                    expected: layout.file_size(),
                }),
                "length diagnostics must describe the specific header's layout"
            );
        }
        assert_eq!(
            RadioConfig::from_bytes(&[0; HEADER_SIZE - 1]),
            Err(FileError::HeaderTooShort {
                actual: HEADER_SIZE - 1,
                minimum: HEADER_SIZE
            }),
            "incomplete-header errors must not guess an image layout"
        );
        Ok(())
    }

    #[test]
    fn headers_validate_each_known_marker_and_preserve_exact_failure_bytes() -> TestResult {
        for layout in [FileLayout::Full, FileLayout::WithoutStartupScreen] {
            let original = sample_header(layout)?;
            let signature_length = if layout == FileLayout::Full { 8 } else { 7 };
            for offset in 0..signature_length {
                let mut bytes = original;
                *bytes.get_mut(offset).ok_or("signature byte missing")? ^= 1;
                let found = bytes
                    .first_chunk::<8>()
                    .copied()
                    .ok_or("signature missing")?;
                assert_eq!(
                    ConfigHeader::try_from(bytes),
                    Err(FileError::InvalidSignature { found }),
                    "every declared signature byte must be validated"
                );
            }
            for offset in 16..23 {
                let mut bytes = original;
                *bytes.get_mut(offset).ok_or("model byte missing")? ^= 1;
                let found = bytes.get(16..23).ok_or("model range missing")?.try_into()?;
                assert_eq!(
                    ConfigHeader::try_from(bytes),
                    Err(FileError::InvalidModel { found }),
                    "every model marker byte must be validated"
                );
            }
            for value in 1..=u8::MAX {
                let mut bytes = original;
                *bytes.get_mut(32).ok_or("reserved byte missing")? = value;
                assert_eq!(
                    ConfigHeader::try_from(bytes),
                    Err(FileError::NonzeroReservedByte { value }),
                    "every nonzero reserved byte is unsupported"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn every_uninterpreted_header_byte_is_preserved() -> TestResult {
        for layout in [FileLayout::Full, FileLayout::WithoutStartupScreen] {
            let signature_length = if layout == FileLayout::Full { 8 } else { 7 };
            for offset in signature_length..HEADER_SIZE {
                if (16..23).contains(&offset) || offset == 32 {
                    continue;
                }
                let mut bytes = sample_header(layout)?;
                *bytes.get_mut(offset).ok_or("metadata byte missing")? = u8::try_from(offset)?;
                let header = ConfigHeader::try_from(bytes)?;
                assert_eq!(
                    header.as_bytes(),
                    &bytes,
                    "metadata at offset {offset} must not be rewritten"
                );
                assert_eq!(
                    header.layout(),
                    layout,
                    "opaque metadata cannot change the declared layout"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn constructor_requires_exact_payload_coverage_for_each_header() -> TestResult {
        for layout in [FileLayout::Full, FileLayout::WithoutStartupScreen] {
            let header = ConfigHeader::try_from(sample_header(layout)?)?;
            let expected = layout.image_bytes();
            for actual in [0, expected - 1, expected + 1] {
                assert_eq!(
                    RadioConfig::new(header.clone(), vec![0; actual]),
                    Err(FileError::ImageLength { actual, expected }),
                    "a configuration cannot be constructed with mismatched header/payload coverage"
                );
            }
            let config = RadioConfig::new(header, vec![0x42; expected])?;
            let bytes = config.to_bytes();
            let (header, image) = config.into_parts();
            assert_eq!(
                image.len(),
                expected,
                "consuming a config preserves exact coverage"
            );
            assert_eq!(
                RadioConfig::new(header, image)?.to_bytes(),
                bytes,
                "reconstructing a config preserves every byte"
            );
        }
        Ok(())
    }

    #[test]
    fn payload_mutation_preserves_the_header_and_all_other_image_bytes() -> TestResult {
        for layout in [FileLayout::Full, FileLayout::WithoutStartupScreen] {
            let original = sample(layout)?;
            let mut config = RadioConfig::from_bytes(&original)?;
            let last = layout.image_bytes() - 1;
            *config
                .image_bytes_mut()
                .first_mut()
                .ok_or("first image byte missing")? = 0xE1;
            *config
                .image_bytes_mut()
                .get_mut(last)
                .ok_or("last image byte missing")? = 0xE2;
            let mut expected = original;
            *expected
                .get_mut(HEADER_SIZE)
                .ok_or("first serialized image byte missing")? = 0xE1;
            *expected
                .last_mut()
                .ok_or("last serialized image byte missing")? = 0xE2;
            assert_eq!(
                config.to_bytes(),
                expected,
                "serialization changes only the explicitly edited payload bytes"
            );
            assert_eq!(
                config.header().layout(),
                layout,
                "payload changes cannot alter header layout"
            );
            assert_eq!(
                RadioConfig::from_bytes(&expected)?,
                config,
                "modified valid containers round-trip exactly"
            );
        }
        Ok(())
    }

    #[test]
    fn constructed_header_pins_every_byte_without_touching_an_image() -> TestResult {
        let header = ConfigHeader::for_mcp_d750(&RadioType::new("K,2,1")?)?;
        let mut expected = [0xFF; HEADER_SIZE];
        expected
            .get_mut(..8)
            .ok_or("product field")?
            .copy_from_slice(b"MCP-D750");
        expected
            .get_mut(8..13)
            .ok_or("version field")?
            .copy_from_slice(b"V1.00");
        expected
            .get_mut(16..23)
            .ok_or("model field")?
            .copy_from_slice(b"TM-D750");
        *expected.get_mut(32).ok_or("reserved byte")? = 0;
        expected
            .get_mut(128..131)
            .ok_or("type field")?
            .copy_from_slice(b"K21");
        assert_eq!(
            header.as_bytes(),
            &expected,
            "the known full-layout constructor pins every header byte"
        );
        assert_eq!(
            header.layout(),
            FileLayout::Full,
            "the official header constructor declares a full image"
        );
        assert_eq!(
            ConfigHeader::try_from(expected)?,
            header,
            "constructed headers satisfy the parsing invariants"
        );
        Ok(())
    }

    #[test]
    fn constructed_header_preserves_other_single_byte_type_components() -> TestResult {
        let header = ConfigHeader::for_mcp_d750(&RadioType::new("J,0,1")?)?;
        assert_eq!(
            header.as_bytes().get(128..131),
            Some(b"J01".as_slice()),
            "type components retain their original ordering"
        );
        Ok(())
    }

    #[test]
    fn constructed_header_rejects_unrepresentable_opaque_type_shapes() -> TestResult {
        for payload in ["J", "K,22,1", "K,2", "K,2,1,0", ",,2,1", "K,,,1", "K,2,,"] {
            let result = ConfigHeader::for_mcp_d750(&RadioType::new(payload)?);
            assert_eq!(
                result,
                Err(FileError::UnsupportedRadioType {
                    payload: payload.to_owned(),
                }),
                "unrepresentable type shapes must not be silently rewritten"
            );
        }
        Ok(())
    }
}
