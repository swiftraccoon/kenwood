//! Made-up firmware files for tests, with the feature `testing`.
//!
//! They have the form of real files and a few bytes in each part. Nothing in
//! them comes from a release.

use std::io::Write as _;

use flate2::Compression;
use flate2::write::DeflateEncoder;

use crate::dtb::FIP_KERNEL_DTB_OFFSET;
use crate::firmware::{
    BOOT_INFO_LEN, DECK_HEADER_LEN, MAGIC, METADATA_LEN, MODEL, PANEL_HEADER_LEN, PREFIX_LEN,
    PrefixMask, crc32, encode_prefix,
};
use crate::mcu::{ArmVectorTable, MARKER};
use crate::release::{FirmwareKey, FirmwareVersion};

/// The parts of a made-up release. Change a field before a file is made of it.
///
/// ```
/// use tmd750_fw::mcu::DeckFirmware;
/// use tmd750_fw::release::FirmwareVersion;
/// use tmd750_fw::testing::Release;
///
/// let mut release = Release::new(FirmwareVersion::V102);
/// release.entry = 0xC000_0100;
/// let deck = DeckFirmware::parse(&release.deck_image())?;
/// assert_eq!(deck.vector_table().reset_target(), Some(0xC000_0100));
/// # Ok::<(), tmd750_fw::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct Release {
    /// Version in the first record of both headers, up to 12 characters.
    pub version: String,
    /// UUIDs of the boot sides 0 and 1.
    pub uuids: [String; 2],
    /// Boot images of the sides A and B.
    pub boot: [Vec<u8>; 2],
    /// Image of the root filesystem.
    pub rootfs: Vec<u8>,
    /// Sections of the deck image. The vectors and the marker are written over
    /// the start of the first one, as far as it goes.
    pub sections: [Vec<u8>; 3],
    /// Address that the reset vector of the deck image loads.
    pub entry: u32,
    /// Length of the signature at the end of both images.
    pub signature: usize,
}

impl Release {
    /// A small release of this version.
    ///
    /// Only the first boot image has a [`device_tree`]. Only the images of
    /// firmware 1.03 have a signature.
    #[must_use]
    pub fn new(version: FirmwareVersion) -> Self {
        let (version, signature) = match version {
            FirmwareVersion::V102 => ("V1.02.000", 0),
            FirmwareVersion::V103 => ("V1.03.000", 0x100),
        };
        Self {
            version: version.to_owned(),
            uuids: [1, 2].map(|side| format!("00000000-0000-4000-8000-{side:012}")),
            boot: [
                boot_image(&device_tree(&["test,board"])),
                [b"\x01\x00\x64\xAA".as_slice(), &[0xB2; 0x30]].concat(),
            ],
            rootfs: root_filesystem(),
            sections: [vec![0xD0; 0x120], vec![0xD1; 0x20], vec![0xD2; 0x28]],
            entry: 0xC000_0100,
            signature,
        }
    }

    /// The panel image: header, UUIDs, boot images, root filesystem and
    /// signature.
    #[must_use]
    pub fn panel_image(&self) -> Vec<u8> {
        let [boot_a, boot_b] = &self.boot;
        let content = [
            self.uuids.concat().as_bytes(),
            boot_a.as_slice(),
            boot_b.as_slice(),
            self.rootfs.as_slice(),
        ]
        .concat();
        let mut image = header::<PANEL_HEADER_LEN>([
            (&self.version, content.len()),
            ("V1.00.000", 0),
            ("V1.00.000", 0),
        ])
        .to_vec();
        put(&mut image, 0x252, &[u8::from(self.signature == 0)]);
        for (offset, length) in [
            (0x254, boot_a.len()),
            (0x258, boot_b.len()),
            (0x25C, self.rootfs.len()),
            (0x270, self.signature),
        ] {
            put(&mut image, offset, &word(length));
        }
        image.extend(content);
        image.extend(vec![0xA5; self.signature]);
        image
    }

    /// The deck image: header, sections and signature.
    #[must_use]
    pub fn deck_image(&self) -> Vec<u8> {
        let [first, second, third] = &self.sections;
        let mut image = header::<DECK_HEADER_LEN>([
            (&self.version, first.len()),
            ("TM1.00.00R00", second.len()),
            ("V1.00.000", third.len()),
        ])
        .to_vec();
        put(&mut image, 0x262, &[u8::from(self.signature == 0)]);
        put(&mut image, 0x264, &word(self.signature));
        let mut code = first.clone();
        let vectors = ArmVectorTable::DECK.map(u32::to_le_bytes);
        put(&mut code, 0, vectors.as_flattened());
        put(&mut code, 0x20, &[0; 4]);
        // The word that the reset vector loads.
        put(&mut code, 0x24, &self.entry.to_le_bytes());
        put(&mut code, 0x80, MARKER.as_bytes());
        put(&mut code, 0x80 + MARKER.len(), &[0]);
        image.extend([&code, second, third].into_iter().flatten());
        image.extend(vec![0xA5; self.signature]);
        image
    }

    /// A release file: both images, some zeros, and both images again.
    #[must_use]
    pub fn file(&self) -> Vec<u8> {
        let panel = self.panel_image();
        let deck = self.deck_image();
        [&panel, &deck, [0; 0x40].as_slice(), &deck, &panel].concat()
    }

    /// An update archive with both images.
    #[must_use]
    pub fn archive(&self, mask: PrefixMask, key: FirmwareKey) -> Vec<u8> {
        let images = [self.panel_image(), self.deck_image()];
        archive_of(
            &self.version,
            images.each_ref().map(Vec::as_slice),
            mask,
            key,
        )
    }
}

/// An update archive with these two images.
pub(crate) fn archive_of(
    version: &str,
    images: [&[u8]; 2],
    mask: PrefixMask,
    key: FirmwareKey,
) -> Vec<u8> {
    const NAME: &[u8] = b"EX-5240_Release.bin";
    let iv = [0x5A; 16];
    let encrypted = images.map(|image| key.encrypt(&iv, image));
    let member = encrypted.concat();
    let [panel, deck] = &encrypted;
    let lengths = [member.len(), panel.len(), deck.len()];
    let mut prefix = header::<PREFIX_LEN>(lengths.map(|length| (version, length)));
    put(&mut prefix, 0x50, &iv);

    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
    // Writing to a vector cannot fail.
    let compressed = encoder
        .write_all(&member)
        .and_then(|()| encoder.finish())
        .unwrap_or_default();
    let mut archive = encode_prefix(prefix, mask).to_vec();
    archive.extend(b"PK\x03\x04\x14\0\0\0\x08\0\0\0\0\0");
    archive.extend(crc32(&member).to_le_bytes());
    archive.extend(word(compressed.len()));
    archive.extend(word(member.len()));
    archive.extend(word(NAME.len()));
    archive.extend(NAME);
    archive.extend(compressed);
    archive
}

/// A boot image with this device tree.
#[must_use]
pub fn boot_image(device_tree: &[u8]) -> Vec<u8> {
    let mut image = b"\x01\x00\x64\xAA".to_vec();
    image.resize(usize::try_from(FIP_KERNEL_DTB_OFFSET).unwrap_or(0), 0xB1);
    image.extend(device_tree);
    image.extend([0xB1; 8]);
    image
}

/// The superblock of an ext4 filesystem with 4096 bytes, in an image with 8192.
/// It has no files.
#[must_use]
pub fn root_filesystem() -> Vec<u8> {
    let mut image = vec![0; 8192];
    // Four blocks of 1024 bytes, and the magic number.
    put(&mut image, 0x404, &4_u32.to_le_bytes());
    put(&mut image, 0x438, &[0x53, 0xEF]);
    image
}

/// A device tree with the model `Test Board`, these names in `compatible`,
/// arguments for the kernel and 256 MiB of memory at `0x80000000`.
#[must_use]
pub fn device_tree(compatible: &[&str]) -> Vec<u8> {
    let mut tree = TreeBuilder::default();
    let names: Vec<u8> = compatible
        .iter()
        .flat_map(|name| name.bytes().chain([0]))
        .collect();
    let memory = [0, 0x8000_0000, 0, 0x1000_0000_u32].map(u32::to_be_bytes);
    tree.begin_node("");
    tree.property("#address-cells", &2_u32.to_be_bytes());
    tree.property("#size-cells", &2_u32.to_be_bytes());
    tree.property("model", b"Test Board\0");
    tree.property("compatible", &names);
    tree.begin_node("chosen");
    tree.property("bootargs", b"root=/dev/vda rw\0");
    tree.property("stdout-path", b"serial0:115200n8\0");
    tree.end_node();
    tree.begin_node("memory@80000000");
    tree.property("reg", memory.as_flattened());
    tree.end_node();
    tree.end_node();
    tree.finish()
}

/// The boot metadata of a radio with this active and this previous bank.
///
/// With the banks 0 and 1 its CRC-32 is that of a new radio. The GUIDs are
/// those of the STM32MP1 boot loader and of ST's flash layouts.
#[must_use]
pub fn boot_metadata(active: u32, previous: u32) -> Vec<u8> {
    const SIZE: usize = 0x78;
    let mut block = vec![0; METADATA_LEN];
    for (offset, value) in [
        (0x04, 2),
        (0x08, active),
        (0x0C, previous),
        (0x10, 0x78),
        (0x14, 0x20),
        (0x18, 0xFFFF_FCFC),
        // Two banks, one image, an entry of 80 and a bank record of 24 bytes.
        (0x20, 0x0001_0002),
        (0x24, 0x0018_0050),
        // Both images are accepted.
        (0x58, 1),
        (0x70, 1),
    ] {
        put(&mut block, offset, &u32::to_le_bytes(value));
    }
    for (offset, guid) in [
        // Type: FIP.
        (0x28, 0x83DF_D519_B011_7B45_BE2C_7559_C131_42A5_u128),
        // Location: the type of the metadata partitions.
        (0x38, 0xA084_7A8A_8783_F640_AB41_A8B9_A5A6_0D23),
        // `fip-a` and `fip-b`.
        (0x48, 0x934C_D84F_EF54_3F46_A7EF_AE25_FF88_7087),
        (0x60, 0x5249_C509_BFD5_AF45_ACEE_3353_0376_6FB3),
    ] {
        put(&mut block, offset, &guid.to_be_bytes());
    }
    let crc = crc32(block.get(4..SIZE).unwrap_or_default());
    put(&mut block, 0, &crc.to_le_bytes());
    block
}

/// The boot information of a radio with this active side and these versions of
/// both sides, each filled up with spaces to 12 bytes.
#[must_use]
pub fn boot_info(side: u32, versions: [[&str; 6]; 2]) -> Vec<u8> {
    let mut block = vec![0; BOOT_INFO_LEN];
    put(&mut block, 0, &side.to_le_bytes());
    for (side, versions) in versions.iter().enumerate() {
        for (slot, version) in versions.iter().enumerate() {
            let offset = 4 + side * 608 + slot * 16;
            put(&mut block, offset, format!("{version:12}").as_bytes());
        }
    }
    block
}

/// Builds a device tree node by node, without a check.
#[derive(Debug, Default)]
pub(crate) struct TreeBuilder {
    structure: Vec<u8>,
    strings: Vec<u8>,
}

impl TreeBuilder {
    pub(crate) fn begin_node(&mut self, name: &str) {
        self.structure.extend(1_u32.to_be_bytes());
        self.structure.extend(name.bytes().chain([0]));
        self.pad();
    }

    pub(crate) fn end_node(&mut self) {
        self.structure.extend(2_u32.to_be_bytes());
    }

    pub(crate) fn property(&mut self, name: &str, value: &[u8]) {
        for number in [3, number(value.len()), number(self.strings.len())] {
            self.structure.extend(number.to_be_bytes());
        }
        self.structure.extend(value);
        self.pad();
        self.strings.extend(name.bytes().chain([0]));
    }

    pub(crate) fn finish(mut self) -> Vec<u8> {
        self.structure.extend(9_u32.to_be_bytes());
        assemble_tree(&self.structure, &self.strings, &[0; 16])
    }

    fn pad(&mut self) {
        let length = self.structure.len().next_multiple_of(4);
        self.structure.resize(length, 0);
    }
}

/// Put a header of version 17 in front of the three blocks of a device tree.
pub(crate) fn assemble_tree(structure: &[u8], strings: &[u8], reserved: &[u8]) -> Vec<u8> {
    let structure_at = 40 + reserved.len();
    let strings_at = structure_at + structure.len();
    let mut tree = vec![0xD0, 0x0D, 0xFE, 0xED];
    for value in [
        strings_at + strings.len(),
        structure_at,
        strings_at,
        40,
        17,
        16,
        0,
        strings.len(),
        structure.len(),
    ] {
        tree.extend(number(value).to_be_bytes());
    }
    [&tree, reserved, structure, strings].concat()
}

/// The start of a header: the magic, the model and three records, then zeros.
fn header<const N: usize>(records: [(&str, usize); 3]) -> [u8; N] {
    let mut header = [0; N];
    put(&mut header, 0, &MAGIC);
    put(&mut header, 0x10, &MODEL);
    for (offset, (version, size)) in [0x20, 0x30, 0x40].into_iter().zip(records) {
        put(&mut header, offset, format!("{version:12}").as_bytes());
        put(&mut header, offset + 12, &word(size));
    }
    header
}

/// Write over `bytes` from `offset` on, as far as they go.
fn put(bytes: &mut [u8], offset: usize, data: &[u8]) {
    for (target, byte) in bytes.iter_mut().skip(offset).zip(data) {
        *target = *byte;
    }
}

/// A length with 32 bits. No made-up file is longer.
fn number(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

fn word(length: usize) -> [u8; 4] {
    number(length).to_le_bytes()
}
