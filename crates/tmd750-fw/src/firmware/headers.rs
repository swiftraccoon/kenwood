//! The headers of the two images in a release.

use super::prefix::{HeaderRecord, parse_records};
use super::{FirmwareError, array_at};

/// Length of the header of a panel image in bytes.
pub(crate) const PANEL_HEADER_LEN: usize = 0x27C;
/// Offsets of the UUIDs of the boot sides 0 and 1, text right after that
/// header.
pub(crate) const PANEL_UUID_OFFSETS: [usize; 2] = [0x27C, 0x2A0];
/// Offset of the first boot image, right after the UUIDs.
pub(crate) const PANEL_CONTENT_OFFSET: usize = 0x2C4;
/// Length of the header of a deck image in bytes.
pub(crate) const DECK_HEADER_LEN: usize = 0x270;
/// Length of the area for a public key in both headers in bytes.
const KEY_LEN: usize = 0x202;

/// Header at the start of the panel image.
///
/// Two UUIDs, the boot images of both sides and the root filesystem follow it,
/// then the kernels, data and quick-boot images. An update writes the images of
/// one side; [`UPDATE_STAGES`](super::UPDATE_STAGES) names the partitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelHeader {
    /// Versions and lengths: the software of the panel without its data images,
    /// then the images of the partitions `data2` and `data3`. The lengths and
    /// that of the header, `0x27C`, add up to where the signature starts.
    pub records: [HeaderRecord; 3],
    /// RSA public key as base64 text, empty when the area holds zeros.
    pub rsa_public_key: String,
    /// Whether the signature is not to be checked.
    pub skip_rsa: bool,
    /// Side A boot image size in bytes.
    pub boot_size_a: u32,
    /// Side B boot image size in bytes.
    pub boot_size_b: u32,
    /// Root filesystem size in bytes.
    pub rootfs_size: u32,
    /// Side A kernel image size in bytes.
    pub kernel_size_a: u32,
    /// Side B kernel image size in bytes.
    pub kernel_size_b: u32,
    /// Bank A quick-boot image size in bytes.
    pub quick_boot_size_a: u32,
    /// Bank B quick-boot image size in bytes.
    pub quick_boot_size_b: u32,
    /// Length of the signature in bytes, zero for an unsigned image.
    pub signature_length: u32,
}

impl PanelHeader {
    /// Parse the header at the start of a panel image.
    pub(crate) fn parse(image: &[u8]) -> Result<Self, FirmwareError> {
        const WHAT: &str = "panel header";
        let header: [u8; PANEL_HEADER_LEN] = array_at(image, 0, WHAT)?;
        let size = |offset| array_at(&header, offset, WHAT).map(u32::from_le_bytes);
        Ok(Self {
            records: parse_records(&header)?,
            rsa_public_key: key_text(&header, 0x50)?,
            skip_rsa: array_at(&header, 0x252, WHAT)? != [0; 2],
            boot_size_a: size(0x254)?,
            boot_size_b: size(0x258)?,
            rootfs_size: size(0x25C)?,
            kernel_size_a: size(0x260)?,
            kernel_size_b: size(0x264)?,
            quick_boot_size_a: size(0x268)?,
            quick_boot_size_b: size(0x26C)?,
            signature_length: size(0x270)?,
        })
    }
}

/// Header at the start of the deck image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeckHeader {
    /// Versions and lengths of the three sections that follow the header.
    /// [`DeckFirmware`](crate::mcu::DeckFirmware) has their offsets.
    pub records: [HeaderRecord; 3],
    /// RSA public key as base64 text, empty when the area holds zeros.
    pub rsa_public_key: String,
    /// Whether the signature is not to be checked.
    pub skip_rsa: bool,
    /// Length of the signature in bytes, zero for an unsigned image.
    pub signature_length: u32,
}

impl DeckHeader {
    /// Parse the header at the start of a deck image.
    pub(crate) fn parse(image: &[u8]) -> Result<Self, FirmwareError> {
        const WHAT: &str = "deck header";
        let header: [u8; DECK_HEADER_LEN] = array_at(image, 0, WHAT)?;
        Ok(Self {
            records: parse_records(&header)?,
            rsa_public_key: key_text(&header, 0x60)?,
            skip_rsa: array_at(&header, 0x262, WHAT)? != [0; 2],
            signature_length: array_at(&header, 0x264, WHAT).map(u32::from_le_bytes)?,
        })
    }
}

/// Read the text of a public key, which ends at a NUL byte or with its area.
fn key_text(header: &[u8], offset: usize) -> Result<String, FirmwareError> {
    let area: [u8; KEY_LEN] = array_at(header, offset, "RSA public key")?;
    let text = area.split(|byte| *byte == 0).next().unwrap_or_default();
    let text = std::str::from_utf8(text).map_err(|_| FirmwareError::InvalidText { offset })?;
    Ok(text.trim().to_owned())
}

/// Read a UUID as text in the form 8-4-4-4-12.
pub(crate) fn uuid_at(image: &[u8], offset: usize) -> Result<String, FirmwareError> {
    let invalid = || FirmwareError::InvalidUuid { offset };
    let text: [u8; 36] = array_at(image, offset, "UUID").map_err(|_| invalid())?;
    let valid = text.iter().enumerate().all(|(index, byte)| match index {
        8 | 13 | 18 | 23 => *byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    });
    if !valid {
        return Err(invalid());
    }
    String::from_utf8(text.to_vec()).map_err(|_| invalid())
}

#[cfg(test)]
mod tests {
    use super::super::prefix::{MAGIC, MODEL};
    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// Write over the bytes at `offset`.
    fn put(bytes: &mut [u8], offset: usize, data: &[u8]) -> TestResult {
        bytes
            .get_mut(offset..offset + data.len())
            .ok_or("offset")?
            .copy_from_slice(data);
        Ok(())
    }

    /// The start of a header, and the records in it.
    fn start(length: usize) -> (Vec<u8>, [HeaderRecord; 3]) {
        let mut header = [MAGIC, MODEL].concat();
        let records = [
            ("V1.02.000   ", 1),
            ("TM1.00.00R00", 2),
            ("V1.00.000\0\0\0", 3),
        ];
        for (version, size) in records {
            header.extend(version.bytes());
            header.extend(u32::to_le_bytes(size));
        }
        header.resize(length, 0);
        let records = records.map(|(version, size)| HeaderRecord {
            version: version.trim_end_matches([' ', '\0']).to_owned(),
            size,
        });
        (header, records)
    }

    #[test]
    fn each_field_has_its_place() -> TestResult {
        let (mut panel, records) = start(PANEL_HEADER_LEN);
        put(&mut panel, 0x50, b" KEY\n\0text")?;
        for (offset, size) in (0x254..=0x270).step_by(4).zip(10_u32..) {
            put(&mut panel, offset, &size.to_le_bytes())?;
        }
        let expected = PanelHeader {
            records: records.clone(),
            rsa_public_key: "KEY".to_owned(),
            skip_rsa: false,
            boot_size_a: 10,
            boot_size_b: 11,
            rootfs_size: 12,
            kernel_size_a: 13,
            kernel_size_b: 14,
            quick_boot_size_a: 15,
            quick_boot_size_b: 16,
            signature_length: 17,
        };
        assert_eq!(PanelHeader::parse(&panel)?, expected, "panel header");

        let (mut deck, _) = start(DECK_HEADER_LEN);
        put(&mut deck, 0x60, b" KEY\n\0text")?;
        put(&mut deck, 0x264, &10_u32.to_le_bytes())?;
        let expected = DeckHeader {
            records,
            rsa_public_key: "KEY".to_owned(),
            skip_rsa: false,
            signature_length: 10,
        };
        assert_eq!(DeckHeader::parse(&deck)?, expected, "deck header");

        // Each byte of the flag counts.
        for byte in [0, 1] {
            let mut panel = panel.clone();
            put(&mut panel, 0x252 + byte, &[1])?;
            assert!(PanelHeader::parse(&panel)?.skip_rsa, "panel, byte {byte}");
            let mut deck = deck.clone();
            put(&mut deck, 0x262 + byte, &[1])?;
            assert!(DeckHeader::parse(&deck)?.skip_rsa, "deck, byte {byte}");
        }
        Ok(())
    }

    #[test]
    fn a_public_key_can_fill_its_area_and_is_text() -> TestResult {
        let (mut header, _) = start(PANEL_HEADER_LEN);
        put(&mut header, 0x50, &[b'A'; KEY_LEN])?;
        let key = PanelHeader::parse(&header)?.rsa_public_key;
        assert_eq!(key, "A".repeat(KEY_LEN), "whole area");
        put(&mut header, 0x51, &[0xFF])?;
        assert_eq!(
            PanelHeader::parse(&header),
            Err(FirmwareError::InvalidText { offset: 0x50 }),
            "no text"
        );
        Ok(())
    }

    #[test]
    fn a_uuid_has_hyphens_between_its_digits() -> TestResult {
        let uuid = "01234567-89ab-4def-8000-ABCDEF000001";
        let image = [b"start", uuid.as_bytes()].concat();
        assert_eq!(uuid_at(&image, 5)?, uuid, "UUID");
        for (offset, image) in [
            (4, image.clone()),
            (6, image),
            (0, uuid.replacen('0', "g", 1).into_bytes()),
            (0, uuid.replacen('0', "-", 1).into_bytes()),
            (0, uuid.replacen('-', "0", 1).into_bytes()),
        ] {
            assert_eq!(
                uuid_at(&image, offset),
                Err(FirmwareError::InvalidUuid { offset }),
                "{:?} from {offset}",
                String::from_utf8_lossy(&image)
            );
        }
        Ok(())
    }
}
