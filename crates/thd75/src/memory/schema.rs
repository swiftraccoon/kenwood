//! Every menu setting of the radio, by its name.
//!
//! [`MCP_D75_MENU_FIELDS`](super::MCP_D75_MENU_FIELDS) lists 400 settings of
//! firmware 1.03, among them the entries of lists such as the stored positions.
//! A name begins with `radio.`, `gps.`, `aprs.` or `dv.`, such as `radio.Beep`;
//! [`menu_field`](super::menu_field) finds the setting and
//! [`MenuField`](super::MenuField) says which values it takes.
//!
//! This switches the key beep on and sets its volume to 3 in a copy of the
//! memory:
//!
//! ```rust
//! use kenwood_schema::{DecodedFieldValue, FieldValue};
//! use kenwood_thd75::memory::{MemoryImage, PatchPlanner, menu_field};
//! # use kenwood_thd75::protocol::programming::TOTAL_SIZE;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
//! let beep = menu_field("radio.Beep").ok_or("no such setting")?;
//! let volume = menu_field("radio.BeepVolume").ok_or("no such setting")?;
//!
//! let mut planner = PatchPlanner::new();
//! beep.plan_value(&mut planner, FieldValue::Bool(true))?;
//! volume.plan_value(&mut planner, FieldValue::Unsigned(3))?;
//! let patches = planner.finish()?;
//!
//! image.apply_menu_patches(&patches)?;
//! assert_eq!(image.menu_setting("radio.Beep")?, Some(DecodedFieldValue::Bool(true)));
//! # Ok(())
//! # }
//! ```
//!
//! [`Radio::apply_menu_patches`](crate::Radio::apply_menu_patches) makes the
//! same change in a connected radio, and
//! [`Radio::read_menu_snapshot`](crate::Radio::read_menu_snapshot) reads
//! settings from it. [`MenuRestore`](super::backup::MenuRestore) takes the
//! values from a backup.
//!
//! # Values
//!
//! - The radio can store numbers that its menu does not offer, such as 31 for
//!   `[PF1]`. The methods with `stored` in their name read them, the others
//!   return an error, and a [`PatchPlanner`] never writes them.
//! - A switch is stored as 0 or 1; any other number is an error.
//! - A short text is filled up, with zero bytes in most settings and with
//!   spaces in some. Other bytes after the first zero byte are an error.
//!
//! # Left out
//!
//! Six settings of firmware 1.03 are not in the list. The picture of the GPS
//! log, `radio.GpsLogBitmap`, reaches into the factory calibration, which this
//! crate never writes. For the five `MyPositionChannel` the values are unknown.

use std::collections::BTreeMap;

use kenwood_schema::{
    BooleanDecoding, ByteClaims, ChoiceError, CodecError, DecodeOptions, DecodedFieldValue,
    FieldCodec, FieldValue, MaskedByte, PatchError, TextPolicy, ValueDomain,
};

use crate::protocol::programming::{self, McpPage, WritableMcpPage};

/// Where a setting stands in the memory, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldDescriptor {
    /// Name, such as `radio.Beep`.
    pub name: &'static str,
    /// Address of the first byte.
    pub offset: usize,
    /// Format: number, switch, text or bytes, and the values that the menu offers.
    pub codec: FieldCodec,
}

impl FieldDescriptor {
    /// Describes a setting that [`MCP_D75_MENU_FIELDS`](super::MCP_D75_MENU_FIELDS)
    /// does not have.
    #[must_use]
    pub const fn new(name: &'static str, offset: usize, codec: FieldCodec) -> Self {
        Self {
            name,
            offset,
            codec,
        }
    }

    /// The page of the first byte.
    ///
    /// # Errors
    ///
    /// [`SchemaError::OutOfBounds`] or [`SchemaError::OffsetTooLarge`] if the
    /// address is not in the memory of the radio.
    pub fn page(self) -> Result<McpPage, SchemaError> {
        let page = self.offset / programming::PAGE_SIZE;
        let page = u16::try_from(page).map_err(|_| SchemaError::OffsetTooLarge {
            field: self.name,
            offset: self.offset,
        })?;
        McpPage::new(page).map_err(|_| SchemaError::OutOfBounds {
            field: self.name,
            offset: self.offset,
            len: 1,
            image_len: programming::TOTAL_SIZE,
        })
    }

    /// All pages that the setting touches, in ascending order.
    ///
    /// # Errors
    ///
    /// [`SchemaError::OutOfBounds`] or [`SchemaError::OffsetTooLarge`] if it ends
    /// outside of the memory of the radio.
    pub fn pages(self) -> Result<Vec<McpPage>, SchemaError> {
        let len = self.codec.encoded_len();
        let last_offset = self
            .offset
            .checked_add(len - 1)
            .ok_or(SchemaError::OffsetTooLarge {
                field: self.name,
                offset: self.offset,
            })?;
        if last_offset >= programming::TOTAL_SIZE {
            return Err(SchemaError::OutOfBounds {
                field: self.name,
                offset: self.offset,
                len,
                image_len: programming::TOTAL_SIZE,
            });
        }
        let first_page = self.offset / programming::PAGE_SIZE;
        let last_page = last_offset / programming::PAGE_SIZE;
        let mut pages = Vec::with_capacity(last_page - first_page + 1);
        for page in first_page..=last_page {
            let page = u16::try_from(page).map_err(|_| SchemaError::OffsetTooLarge {
                field: self.name,
                offset: last_offset,
            })?;
            let page = McpPage::new(page).map_err(|_| SchemaError::OutOfBounds {
                field: self.name,
                offset: self.offset,
                len,
                image_len: programming::TOTAL_SIZE,
            })?;
            pages.push(page);
        }
        Ok(pages)
    }

    /// Reads the setting from the bytes of a [`MemoryImage`](super::MemoryImage).
    ///
    /// # Errors
    ///
    /// [`SchemaError::Codec`] or [`SchemaError::Choice`] if the stored value is
    /// none that the menu offers, [`SchemaError::OutOfBounds`] if the bytes end
    /// before it, and [`SchemaError::CatalogDescriptorMismatch`] if the list has
    /// another setting of this name.
    pub fn read(self, image: &[u8]) -> Result<DecodedFieldValue, SchemaError> {
        self.decode(image, ValueDomain::Writable)
    }

    /// Reads the setting as [`read`](Self::read) does, also a number that the menu
    /// does not offer.
    ///
    /// # Errors
    ///
    /// As for [`read`](Self::read), but [`SchemaError::Codec`] only for a switch
    /// that is neither 0 nor 1 and for a malformed text.
    pub fn read_stored(self, image: &[u8]) -> Result<DecodedFieldValue, SchemaError> {
        self.decode(image, ValueDomain::Stored)
    }

    /// Checks that the setting can store a value, even if the menu does not offer
    /// it.
    ///
    /// # Errors
    ///
    /// [`SchemaError::Codec`] for a value of another kind, a number that is too
    /// large and a text or bytes of a wrong length.
    /// [`SchemaError::CatalogDescriptorMismatch`] as for [`read`](Self::read).
    pub fn validate_stored_value(self, value: FieldValue<'_>) -> Result<(), SchemaError> {
        let _catalog_field = self.validate_catalog_descriptor()?;
        let _encoded = encode_field(&self, value, ValueDomain::Stored)?;
        Ok(())
    }

    /// The entry of this name in the list, which must have the same address and
    /// format.
    fn validate_catalog_descriptor(self) -> Result<Option<&'static super::MenuField>, SchemaError> {
        let menu_field = super::menu_field(self.name);
        if let Some(field) = menu_field
            && field.descriptor != self
        {
            return Err(SchemaError::CatalogDescriptorMismatch {
                field: self.name,
                offset: self.offset,
                expected_offset: field.descriptor.offset,
            });
        }
        Ok(menu_field)
    }

    fn decode(self, image: &[u8], domain: ValueDomain) -> Result<DecodedFieldValue, SchemaError> {
        let bytes = read_range(image, self.name, self.offset, self.codec.encoded_len())?;
        self.decode_bytes(bytes, domain)
    }

    /// Reads the setting from its own bytes.
    pub(crate) fn decode_bytes(
        self,
        bytes: &[u8],
        domain: ValueDomain,
    ) -> Result<DecodedFieldValue, SchemaError> {
        let menu_field = self.validate_catalog_descriptor()?;
        let decoded = self
            .codec
            .decode(
                bytes,
                DecodeOptions {
                    domain,
                    boolean: BooleanDecoding::Canonical,
                    text: TextPolicy::ExactPadding,
                },
            )
            .map_err(|source| self.codec_error(source))?;

        if domain == ValueDomain::Writable
            && let Some(field) = menu_field
        {
            field.validate_patch_value(decoded.as_field_value())?;
        }

        Ok(decoded)
    }

    const fn codec_error(self, source: CodecError) -> SchemaError {
        SchemaError::Codec {
            field: self.name,
            source,
        }
    }
}

/// Why a menu setting cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SchemaError {
    /// The value does not fit the format of the setting.
    #[error("setting {field}: {source}")]
    Codec {
        /// Name of the setting.
        field: &'static str,
        /// What does not fit. Its byte positions count from the start of the
        /// setting.
        source: CodecError,
    },
    /// Two changes give the same bits different values.
    #[error(transparent)]
    Patch(#[from] PatchError),
    /// The menu does not offer the value.
    #[error("setting {field}: {source}")]
    Choice {
        /// Name of the setting.
        field: &'static str,
        /// The number, or that the value is no number.
        source: ChoiceError,
    },
    /// The list has a setting of this name with another address or format.
    #[error(
        "the setting {field} is not as in the menu list (its address is 0x{offset:X}, in the \
         list 0x{expected_offset:X})"
    )]
    CatalogDescriptorMismatch {
        /// Name of the setting.
        field: &'static str,
        /// The address that was given.
        offset: usize,
        /// The address in the list.
        expected_offset: usize,
    },
    /// The setting ends outside of the image or of the memory of the radio.
    #[error(
        "the setting {field} has {len} bytes at 0x{offset:X}, which are not in an image of \
         {image_len} bytes"
    )]
    OutOfBounds {
        /// Name of the setting.
        field: &'static str,
        /// Address of its first byte.
        offset: usize,
        /// Number of its bytes.
        len: usize,
        /// Number of bytes that there are.
        image_len: usize,
    },
    /// The [`MenuFieldSnapshot`](crate::radio::menu::MenuFieldSnapshot) lacks a
    /// page of the setting.
    #[error("the setting {field} is in memory page 0x{page:04X}, which was not read")]
    SnapshotPageMissing {
        /// Name of the setting.
        field: &'static str,
        /// The page.
        page: McpPage,
    },
    /// The address is above all pages.
    #[error("the setting {field} has the address 0x{offset:X}, which is above all memory pages")]
    OffsetTooLarge {
        /// Name of the setting.
        field: &'static str,
        /// The address.
        offset: usize,
    },
    /// The setting stands in the factory calibration, which this crate never
    /// writes.
    #[error(
        "the setting {field} is in memory page 0x{page:04X}, which holds the factory calibration \
         and is never written"
    )]
    WriteProtected {
        /// Name of the setting.
        field: &'static str,
        /// The page.
        page: McpPage,
    },
}

/// The changes in one page of 256 bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagePatch {
    page: WritableMcpPage,
    bytes: Vec<MaskedByte>,
}

impl PagePatch {
    /// The page.
    #[must_use]
    pub const fn page(&self) -> WritableMcpPage {
        self.page
    }

    /// The changed bytes, in ascending order.
    #[must_use]
    pub fn bytes(&self) -> &[MaskedByte] {
        &self.bytes
    }

    /// Makes the changes in the bytes of the page. The other bits stay as they are.
    pub fn apply_to_page(&self, page: &mut [u8; programming::PAGE_SIZE]) {
        for patch in &self.bytes {
            if let Some(byte) = page.get_mut(patch.offset()) {
                *byte = patch.apply(*byte);
            }
        }
    }
}

/// Changes of menu settings, ordered by page. A [`PatchPlanner`] makes them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PatchSet {
    pages: Vec<PagePatch>,
}

impl PatchSet {
    /// Whether there is no change.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    /// Number of pages with changes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.pages.len()
    }

    /// The changes, in ascending order of the pages.
    #[must_use]
    pub fn page_patches(&self) -> &[PagePatch] {
        &self.pages
    }

    /// The pages with changes, in ascending order.
    pub fn pages(&self) -> impl Iterator<Item = WritableMcpPage> + '_ {
        self.pages.iter().map(PagePatch::page)
    }

    /// The changes in one page.
    #[must_use]
    pub fn page(&self, page: WritableMcpPage) -> Option<&PagePatch> {
        self.pages.iter().find(|patch| patch.page == page)
    }

    /// Makes the changes in the bytes of a [`MemoryImage`](super::MemoryImage).
    ///
    /// # Errors
    ///
    /// [`SchemaError::OutOfBounds`] if a change is behind the end of the bytes,
    /// which then stay as they were.
    pub fn apply_to_image(&self, image: &mut [u8]) -> Result<(), SchemaError> {
        for page_patch in &self.pages {
            let page_start = usize::from(page_patch.page.as_raw()) * programming::PAGE_SIZE;
            for patch in &page_patch.bytes {
                let absolute = page_start + patch.offset();
                if absolute >= image.len() {
                    return Err(SchemaError::OutOfBounds {
                        field: "patch set",
                        offset: absolute,
                        len: 1,
                        image_len: image.len(),
                    });
                }
            }
        }
        for page_patch in &self.pages {
            let page_start = usize::from(page_patch.page.as_raw()) * programming::PAGE_SIZE;
            for patch in &page_patch.bytes {
                let absolute = page_start + patch.offset();
                if let Some(byte) = image.get_mut(absolute) {
                    *byte = patch.apply(*byte);
                }
            }
        }
        Ok(())
    }
}

/// Collects changes of menu settings for a [`PatchSet`]. The [module](self) has
/// an example.
#[derive(Debug, Default)]
pub struct PatchPlanner {
    bytes: ByteClaims,
}

impl PatchPlanner {
    /// A plan without changes.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: ByteClaims::new(),
        }
    }

    /// Adds the new value of a setting.
    ///
    /// The same setting may come twice only with the same value. After an error the
    /// plan is as it was and can be used on.
    /// [`MenuField::plan_value`](super::MenuField::plan_value) does the same for a
    /// setting from the list.
    ///
    /// # Errors
    ///
    /// [`SchemaError::Codec`] or [`SchemaError::Choice`] if the menu does not offer
    /// the value, [`SchemaError::Patch`] if the plan gives one of its bits another
    /// value already, and [`SchemaError::CatalogDescriptorMismatch`] if the list
    /// has another setting of this name.
    pub fn set(
        &mut self,
        field: &FieldDescriptor,
        value: FieldValue<'_>,
    ) -> Result<&mut Self, SchemaError> {
        if let Some(menu_field) = field.validate_catalog_descriptor()? {
            menu_field.validate_patch_value(value)?;
        }
        let encoded = encode_field(field, value, ValueDomain::Writable)?;
        self.bytes.merge_atomic(field.name, &encoded)?;
        Ok(self)
    }

    /// The collected changes.
    ///
    /// # Errors
    ///
    /// [`SchemaError::OutOfBounds`] or [`SchemaError::WriteProtected`] if a setting
    /// that is not from the list stands outside of the memory or in the factory
    /// calibration.
    pub fn finish(self) -> Result<PatchSet, SchemaError> {
        let mut pages: BTreeMap<WritableMcpPage, Vec<MaskedByte>> = BTreeMap::new();
        for (owner, claim) in self.bytes.into_claims() {
            let absolute = claim.offset();
            if absolute >= programming::TOTAL_SIZE {
                return Err(SchemaError::OutOfBounds {
                    field: owner,
                    offset: absolute,
                    len: 1,
                    image_len: programming::TOTAL_SIZE,
                });
            }
            let page_number = absolute / programming::PAGE_SIZE;
            let page = u16::try_from(page_number).map_err(|_| SchemaError::OffsetTooLarge {
                field: owner,
                offset: absolute,
            })?;
            let physical_page = McpPage::new(page).map_err(|_| SchemaError::OutOfBounds {
                field: owner,
                offset: absolute,
                len: 1,
                image_len: programming::TOTAL_SIZE,
            })?;
            let writable_page = WritableMcpPage::from_page(physical_page).map_err(|_| {
                SchemaError::WriteProtected {
                    field: owner,
                    page: physical_page,
                }
            })?;
            let in_page = absolute % programming::PAGE_SIZE;
            pages
                .entry(writable_page)
                .or_default()
                .push(claim.with_offset(in_page));
        }
        Ok(PatchSet {
            pages: pages
                .into_iter()
                .map(|(page, bytes)| PagePatch { page, bytes })
                .collect(),
        })
    }
}

fn encode_field(
    field: &FieldDescriptor,
    value: FieldValue<'_>,
    domain: ValueDomain,
) -> Result<Vec<MaskedByte>, SchemaError> {
    let len = field.codec.encoded_len();
    if len > programming::TOTAL_SIZE {
        return Err(SchemaError::OutOfBounds {
            field: field.name,
            offset: field.offset,
            len,
            image_len: programming::TOTAL_SIZE,
        });
    }
    let _last_offset = checked_offset(field, len - 1)?;
    field
        .codec
        .encode(value, domain, TextPolicy::ExactPadding)
        .map_err(|source| field.codec_error(source))?
        .into_iter()
        .map(|byte| Ok(byte.with_offset(checked_offset(field, byte.offset())?)))
        .collect()
}

fn checked_offset(field: &FieldDescriptor, relative: usize) -> Result<usize, SchemaError> {
    field
        .offset
        .checked_add(relative)
        .ok_or(SchemaError::OffsetTooLarge {
            field: field.name,
            offset: field.offset,
        })
}

fn read_range<'a>(
    image: &'a [u8],
    field: &'static str,
    offset: usize,
    len: usize,
) -> Result<&'a [u8], SchemaError> {
    let end = offset
        .checked_add(len)
        .ok_or(SchemaError::OffsetTooLarge { field, offset })?;
    image.get(offset..end).ok_or(SchemaError::OutOfBounds {
        field,
        offset,
        len,
        image_len: image.len(),
    })
}

#[cfg(test)]
mod tests {
    use kenwood_schema::FieldCodec as SharedFieldCodec;
    use kenwood_schema::{CodecSpec, Endian, StringEncoding};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const ENABLE: FieldDescriptor = FieldDescriptor::new(
        "test.enable",
        0x1010,
        FieldCodec::constant(CodecSpec::BitField {
            mask: 0b0000_0100,
            shift: 2,
            min: 0,
            max: 1,
        }),
    );

    #[test]
    fn stored_boolean_stays_canonical_with_a_typed_shared_error() -> TestResult {
        let codec: SharedFieldCodec = FieldCodec::BOOL;
        let field = FieldDescriptor::new("test.bool", 0, codec);
        let Err(error) = field.read_stored(&[2]) else {
            return Err("stored decoding must not normalize an invalid boolean".into());
        };
        assert_eq!(
            error,
            SchemaError::Codec {
                field: "test.bool",
                source: CodecError::NonCanonicalBoolean { value: 2 },
            }
        );
        assert!(
            std::error::Error::source(&error)
                .and_then(|source| source.downcast_ref::<CodecError>())
                .is_some_and(|source| *source == CodecError::NonCanonicalBoolean { value: 2 })
        );
        Ok(())
    }

    #[test]
    fn oversized_spans_are_rejected_before_allocation_or_plan_mutation() -> TestResult {
        let mut planner = PatchPlanner::new();
        let _planner = planner.set(&ENABLE, FieldValue::Unsigned(1))?;
        for len in [programming::TOTAL_SIZE + 1, usize::MAX] {
            let huge = FieldDescriptor::new(
                "test.huge",
                0,
                FieldCodec::new(CodecSpec::FixedString {
                    len,
                    encoding: StringEncoding::Utf8,
                    padding: 0,
                })?,
            );
            assert!(matches!(huge.pages(), Err(SchemaError::OutOfBounds { .. })));
            assert!(matches!(
                planner.set(&huge, FieldValue::Text("")),
                Err(SchemaError::OutOfBounds { .. })
            ));
        }
        let mut expected = PatchPlanner::new();
        let _expected = expected.set(&ENABLE, FieldValue::Unsigned(1))?;
        assert_eq!(planner.finish()?, expected.finish()?);
        Ok(())
    }

    #[test]
    fn field_page_is_physical_and_bounds_checked() -> TestResult {
        assert_eq!(ENABLE.page()?.as_raw(), 0x10);

        let beyond = FieldDescriptor::new(
            "test.beyond",
            programming::TOTAL_SIZE,
            FieldCodec::new(CodecSpec::Byte { min: 0, max: 255 })?,
        );
        assert!(matches!(
            beyond.page(),
            Err(SchemaError::OutOfBounds {
                field: "test.beyond",
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn bit_patch_preserves_fresh_unrelated_bits() -> TestResult {
        let mut planner = PatchPlanner::new();
        let _planner = planner.set(&ENABLE, FieldValue::Unsigned(1))?;
        let patches = planner.finish()?;
        let page_patch = patches
            .page(WritableMcpPage::new(0x10)?)
            .ok_or("page 0x10 missing")?;
        let mut page = [0b1010_0011; programming::PAGE_SIZE];
        page_patch.apply_to_page(&mut page);
        assert_eq!(page.get(0x10), Some(&0b1010_0111));
        Ok(())
    }

    #[test]
    fn boolean_bit_patch_uses_boolean_values() -> TestResult {
        let field = FieldDescriptor::new(
            "test.boolean_bit",
            0x1010,
            FieldCodec::new(CodecSpec::BitBool { mask: 0b0000_0100 })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner.set(&field, FieldValue::Bool(true))?;
        let patches = planner.finish()?;
        let mut page = [0b1010_0011; programming::PAGE_SIZE];
        patches
            .page(WritableMcpPage::new(0x10)?)
            .ok_or("page 0x10 missing")?
            .apply_to_page(&mut page);
        assert_eq!(page.get(0x10), Some(&0b1010_0111));
        let mut image = vec![0; 0x1011];
        if let Some(byte) = image.get_mut(0x1010) {
            *byte = 0b0000_0100;
        }
        assert_eq!(field.read(&image)?, DecodedFieldValue::Bool(true));
        Ok(())
    }

    #[test]
    fn independent_bits_coalesce_and_conflicts_fail() -> TestResult {
        let second = FieldDescriptor::new(
            "test.second",
            ENABLE.offset,
            FieldCodec::new(CodecSpec::BitField {
                mask: 0b0000_1000,
                shift: 3,
                min: 0,
                max: 1,
            })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner
            .set(&ENABLE, FieldValue::Unsigned(1))?
            .set(&second, FieldValue::Unsigned(1))?;
        let patches = planner.finish()?;
        let bytes = patches
            .page(WritableMcpPage::new(0x10)?)
            .ok_or("page missing")?
            .bytes();
        assert_eq!(bytes.len(), 1);
        assert_eq!(bytes.first().map(|patch| patch.mask()), Some(0x0C));
        assert_eq!(bytes.first().map(|patch| patch.value()), Some(0x0C));

        let contradictory = FieldDescriptor::new(
            "test.contradictory",
            ENABLE.offset,
            FieldCodec::new(CodecSpec::BitField {
                mask: 0b0000_0100,
                shift: 2,
                min: 0,
                max: 1,
            })?,
        );
        let mut conflict = PatchPlanner::new();
        let _planner = conflict.set(&ENABLE, FieldValue::Unsigned(1))?;
        let result = conflict.set(&contradictory, FieldValue::Unsigned(0));
        assert!(
            matches!(
                result,
                Err(SchemaError::Patch(PatchError::Conflict {
                    owner: "test.contradictory",
                    existing: "test.enable",
                    ..
                }))
            ),
            "conflict must name both fields: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn rejected_assignment_preserves_the_entire_existing_plan() -> TestResult {
        let anchor = FieldDescriptor::new(
            "test.anchor",
            0x1011,
            FieldCodec::new(CodecSpec::Byte { min: 0, max: 255 })?,
        );
        let crossing = FieldDescriptor::new(
            "test.crossing",
            0x1010,
            FieldCodec::new(CodecSpec::Bytes { len: 2 })?,
        );
        for prefix_claimed in [false, true] {
            let mut planner = PatchPlanner::new();
            let mut expected = PatchPlanner::new();
            if prefix_claimed {
                let _planner = planner.set(&ENABLE, FieldValue::Unsigned(0))?;
                let _expected = expected.set(&ENABLE, FieldValue::Unsigned(0))?;
            }
            let _planner = planner.set(&anchor, FieldValue::Unsigned(1))?;
            let _expected = expected.set(&anchor, FieldValue::Unsigned(1))?;

            let result = planner.set(&crossing, FieldValue::Bytes(&[0x08, 0]));
            assert!(
                matches!(
                    result,
                    Err(SchemaError::Patch(PatchError::Conflict {
                        owner: "test.crossing",
                        existing: "test.anchor",
                        offset: 0x1011,
                        ..
                    }))
                ),
                "the later byte must reject the entire assignment: {result:?}"
            );
            assert_eq!(
                planner.finish()?,
                expected.finish()?,
                "failed assignment must neither insert bytes nor expand existing bit claims"
            );
        }
        Ok(())
    }

    #[test]
    fn string_crosses_page_and_is_padded() -> TestResult {
        let field = FieldDescriptor::new(
            "test.text",
            0x10FE,
            FieldCodec::new(CodecSpec::FixedString {
                len: 5,
                encoding: StringEncoding::Utf8,
                padding: 0,
            })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner.set(&field, FieldValue::Text("OK"))?;
        let patches = planner.finish()?;
        assert_eq!(
            patches
                .pages()
                .map(WritableMcpPage::as_raw)
                .collect::<Vec<_>>(),
            vec![0x10, 0x11]
        );
        let mut image = vec![0xFF; 0x1200];
        patches.apply_to_image(&mut image)?;
        assert_eq!(image.get(0x10FE..0x1103), Some(&b"OK\0\0\0"[..]));
        assert_eq!(field.read(&image)?, DecodedFieldValue::Text("OK".into()));
        Ok(())
    }

    #[test]
    fn nul_padded_string_rejects_embedded_nul_on_write() -> TestResult {
        let field = FieldDescriptor::new(
            "test.nul_text",
            0,
            FieldCodec::new(CodecSpec::FixedString {
                len: 5,
                encoding: StringEncoding::Utf8,
                padding: 0,
            })?,
        );
        let mut planner = PatchPlanner::new();
        let result = planner.set(&field, FieldValue::Text("A\0B"));

        assert!(
            matches!(
                result,
                Err(SchemaError::Codec {
                    field: "test.nul_text",
                    source: CodecError::TextContainsNul { offset: 1 },
                })
            ),
            "embedded NUL must not be accepted as semantic text: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn nul_padded_string_rejects_image_data_after_terminator() -> TestResult {
        let field = FieldDescriptor::new(
            "test.nul_image",
            0,
            FieldCodec::new(CodecSpec::FixedString {
                len: 5,
                encoding: StringEncoding::Utf8,
                padding: 0,
            })?,
        );
        let image = *b"A\0B\0\0";
        let result = field.read(&image);

        assert!(
            matches!(
                result,
                Err(SchemaError::Codec {
                    field: "test.nul_image",
                    source: CodecError::FixedStringDataAfterNul {
                        terminator_offset: 1,
                        offset: 2,
                        value: b'B',
                    },
                })
            ),
            "non-NUL data after the terminator must be rejected: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn space_padded_string_rejects_semantic_trailing_space() -> TestResult {
        let field = FieldDescriptor::new(
            "test.space_text",
            0,
            FieldCodec::new(CodecSpec::FixedString {
                len: 5,
                encoding: StringEncoding::Utf8,
                padding: b' ',
            })?,
        );
        let mut planner = PatchPlanner::new();
        let result = planner.set(&field, FieldValue::Text("AB "));

        assert!(
            matches!(
                result,
                Err(SchemaError::Codec {
                    field: "test.space_text",
                    source: CodecError::TextEndsWithPadding {
                        offset: 2,
                        padding: b' '
                    },
                })
            ),
            "semantic trailing space would be lost on read: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn space_padded_string_preserves_interior_space() -> TestResult {
        let field = FieldDescriptor::new(
            "test.interior_space",
            0,
            FieldCodec::new(CodecSpec::FixedString {
                len: 6,
                encoding: StringEncoding::Utf8,
                padding: b' ',
            })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner.set(&field, FieldValue::Text("A B"))?;
        let patches = planner.finish()?;
        let mut image = [0_u8; programming::PAGE_SIZE];
        patches.apply_to_image(&mut image)?;

        assert_eq!(image.get(..6), Some(&b"A B   "[..]));
        assert_eq!(field.read(&image)?, DecodedFieldValue::Text("A B".into()));
        Ok(())
    }

    #[test]
    fn fixed_string_exact_full_width_round_trips_without_terminator() -> TestResult {
        let field = FieldDescriptor::new(
            "test.full_width",
            0,
            FieldCodec::new(CodecSpec::FixedString {
                len: 5,
                encoding: StringEncoding::Utf8,
                padding: 0,
            })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner.set(&field, FieldValue::Text("A BCD"))?;
        let patches = planner.finish()?;
        let mut image = [0_u8; programming::PAGE_SIZE];
        patches.apply_to_image(&mut image)?;

        assert_eq!(image.get(..5), Some(&b"A BCD"[..]));
        assert_eq!(field.read(&image)?, DecodedFieldValue::Text("A BCD".into()));
        Ok(())
    }

    #[test]
    fn memory_map_text_accepts_exact_printable_ascii_boundaries() -> TestResult {
        let field = FieldDescriptor::new(
            "test.memory_map_text",
            0,
            FieldCodec::new(CodecSpec::FixedString {
                len: 4,
                encoding: StringEncoding::MemoryMap,
                padding: 0,
            })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner.set(&field, FieldValue::Text(" ~"))?;
        let patches = planner.finish()?;
        let mut image = [0_u8; programming::PAGE_SIZE];
        patches.apply_to_image(&mut image)?;

        assert_eq!(image.get(..4), Some(&b" ~\0\0"[..]));
        assert_eq!(field.read(&image)?, DecodedFieldValue::Text(" ~".into()));
        Ok(())
    }

    #[test]
    fn memory_map_text_rejects_non_printable_input_without_mutating_the_plan() -> TestResult {
        let existing = FieldDescriptor::new("test.existing", 0, FieldCodec::BOOL);
        let text = FieldDescriptor::new(
            "test.memory_map_text",
            8,
            FieldCodec::new(CodecSpec::FixedString {
                len: 4,
                encoding: StringEncoding::MemoryMap,
                padding: 0,
            })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner.set(&existing, FieldValue::Bool(true))?;

        for (value, offset, byte) in [("A\n", 1, b'\n'), ("\u{7f}", 0, 0x7F), ("✓", 0, 0xE2)] {
            let result = planner.set(&text, FieldValue::Text(value));
            assert!(matches!(
                result,
                Err(SchemaError::Codec {
                    field: "test.memory_map_text",
                    source: CodecError::InvalidMemoryMapTextByte {
                        offset: actual_offset,
                        value: actual_value,
                    },
                }) if actual_offset == offset && actual_value == byte
            ));
        }

        let patches = planner.finish()?;
        let mut image = [0_u8; programming::PAGE_SIZE];
        patches.apply_to_image(&mut image)?;
        assert_eq!(image.first(), Some(&1));
        assert_eq!(image.get(8..12), Some(&[0; 4][..]));
        Ok(())
    }

    #[test]
    fn memory_map_text_read_reports_the_exact_non_printable_byte() -> TestResult {
        let field = FieldDescriptor::new(
            "test.memory_map_text",
            0,
            FieldCodec::new(CodecSpec::FixedString {
                len: 4,
                encoding: StringEncoding::MemoryMap,
                padding: 0,
            })?,
        );
        let image = [b'A', 0x1F, 0, 0];

        assert!(matches!(
            field.read(&image),
            Err(SchemaError::Codec {
                field: "test.memory_map_text",
                source: CodecError::InvalidMemoryMapTextByte {
                    offset: 1,
                    value: 0x1F
                },
            })
        ));
        Ok(())
    }

    #[test]
    fn nonstandard_padding_rejects_semantic_trailing_padding_byte() -> TestResult {
        let field = FieldDescriptor::new(
            "test.other_padding",
            0,
            FieldCodec::new(CodecSpec::FixedString {
                len: 5,
                encoding: StringEncoding::Utf8,
                padding: b'~',
            })?,
        );
        let mut planner = PatchPlanner::new();
        let result = planner.set(&field, FieldValue::Text("END~"));

        assert!(
            matches!(
                result,
                Err(SchemaError::Codec {
                    field: "test.other_padding",
                    source: CodecError::TextEndsWithPadding {
                        offset: 3,
                        padding: b'~'
                    },
                })
            ),
            "semantic trailing padding would be lost on read: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn integers_round_trip_in_both_orders() -> TestResult {
        let little = FieldDescriptor::new(
            "test.le",
            2,
            FieldCodec::new(CodecSpec::Unsigned {
                width: 2,
                endian: Endian::Little,
                min: 0,
                max: u64::from(u16::MAX),
            })?,
        );
        let big = FieldDescriptor::new(
            "test.be",
            4,
            FieldCodec::new(CodecSpec::Signed {
                width: 2,
                endian: Endian::Big,
                min: i64::from(i16::MIN),
                max: i64::from(i16::MAX),
            })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner
            .set(&little, FieldValue::Unsigned(0x1234))?
            .set(&big, FieldValue::Signed(-2))?;
        let patches = planner.finish()?;
        let mut image = vec![0; 256];
        patches.apply_to_image(&mut image)?;
        assert_eq!(image.get(2..6), Some(&[0x34, 0x12, 0xFF, 0xFE][..]));
        assert_eq!(little.read(&image)?, DecodedFieldValue::Unsigned(0x1234));
        assert_eq!(big.read(&image)?, DecodedFieldValue::Signed(-2));
        Ok(())
    }

    #[test]
    fn validation_rejects_bad_values_and_lengths() -> TestResult {
        let byte = FieldDescriptor::new(
            "test.byte",
            0,
            FieldCodec::new(CodecSpec::Byte { min: 1, max: 3 })?,
        );
        let bytes = FieldDescriptor::new(
            "test.bytes",
            0,
            FieldCodec::new(CodecSpec::Bytes { len: 2 })?,
        );
        let mut planner = PatchPlanner::new();
        assert!(matches!(
            planner.set(&byte, FieldValue::Unsigned(4)),
            Err(SchemaError::Codec {
                source: CodecError::UnsignedOutOfRange { .. },
                ..
            })
        ));
        assert!(matches!(
            planner.set(&byte, FieldValue::Bool(true)),
            Err(SchemaError::Codec {
                source: CodecError::TypeMismatch { .. },
                ..
            })
        ));
        assert!(matches!(
            planner.set(&bytes, FieldValue::Bytes(&[1])),
            Err(SchemaError::Codec {
                source: CodecError::ByteLength { .. },
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn reads_reject_values_outside_declared_domains() -> TestResult {
        let byte = FieldDescriptor::new(
            "test.byte",
            0,
            FieldCodec::new(CodecSpec::Byte { min: 1, max: 3 })?,
        );
        let boolean = FieldDescriptor::new("test.bool", 1, FieldCodec::BOOL);
        let bit_field = FieldDescriptor::new(
            "test.bits",
            2,
            FieldCodec::new(CodecSpec::BitField {
                mask: 0b0000_1100,
                shift: 2,
                min: 1,
                max: 2,
            })?,
        );
        let unsigned = FieldDescriptor::new(
            "test.unsigned",
            3,
            FieldCodec::new(CodecSpec::Unsigned {
                width: 2,
                endian: Endian::Little,
                min: 10,
                max: 20,
            })?,
        );
        let signed = FieldDescriptor::new(
            "test.signed",
            5,
            FieldCodec::new(CodecSpec::Signed {
                width: 1,
                endian: Endian::Little,
                min: -2,
                max: 2,
            })?,
        );
        let image = [4, 2, 0, 9, 0, 3];

        for field in [byte, bit_field, unsigned] {
            assert!(matches!(
                field.read(&image),
                Err(SchemaError::Codec {
                    source: CodecError::UnsignedOutOfRange { .. },
                    ..
                })
            ));
        }
        assert!(matches!(
            boolean.read(&image),
            Err(SchemaError::Codec {
                source: CodecError::NonCanonicalBoolean { value: 2 },
                ..
            })
        ));
        assert!(matches!(
            signed.read(&image),
            Err(SchemaError::Codec {
                source: CodecError::SignedOutOfRange { .. },
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn finish_rejects_offsets_beyond_the_radio_image() -> TestResult {
        let field = FieldDescriptor::new(
            "test.beyond",
            programming::TOTAL_SIZE,
            FieldCodec::new(CodecSpec::Byte { min: 0, max: 255 })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner.set(&field, FieldValue::Unsigned(1))?;
        let result = planner.finish();
        assert!(
            matches!(
                result,
                Err(SchemaError::OutOfBounds {
                    field: "test.beyond",
                    ..
                })
            ),
            "plan-time bounds check must name the field: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn finish_rejects_factory_calibration_pages() -> TestResult {
        let field = FieldDescriptor::new(
            "test.calibration",
            0x7A100,
            FieldCodec::new(CodecSpec::Byte { min: 0, max: 255 })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner.set(&field, FieldValue::Unsigned(1))?;
        let result = planner.finish();
        assert!(
            matches!(
                result,
                Err(SchemaError::WriteProtected {
                    field: "test.calibration",
                    page,
                }) if page.as_raw() == 0x7A1
            ),
            "calibration pages must be rejected at plan time: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn apply_to_image_never_partially_patches_on_error() -> TestResult {
        let low = FieldDescriptor::new(
            "test.low",
            0x1000,
            FieldCodec::new(CodecSpec::Byte { min: 0, max: 255 })?,
        );
        let high = FieldDescriptor::new(
            "test.high",
            0x1200,
            FieldCodec::new(CodecSpec::Byte { min: 0, max: 255 })?,
        );
        let mut planner = PatchPlanner::new();
        let _planner = planner
            .set(&low, FieldValue::Unsigned(0xA5))?
            .set(&high, FieldValue::Unsigned(0x5A))?;
        let patches = planner.finish()?;

        // The image ends between the two changed bytes.
        let mut image = vec![0_u8; 0x1100];
        let result = patches.apply_to_image(&mut image);
        assert!(
            matches!(result, Err(SchemaError::OutOfBounds { .. })),
            "short image must be rejected: {result:?}"
        );
        assert_eq!(
            image.get(0x1000),
            Some(&0),
            "no byte may change when any patch is out of bounds"
        );
        Ok(())
    }

    #[test]
    fn encoded_len_covers_every_codec_shape() -> TestResult {
        let cases = [
            (CodecSpec::Byte { min: 0, max: 5 }, 1),
            (CodecSpec::Bool, 1),
            (CodecSpec::BitBool { mask: 0x08 }, 1),
            (
                CodecSpec::BitField {
                    mask: 0x30,
                    shift: 4,
                    min: 0,
                    max: 3,
                },
                1,
            ),
            (
                CodecSpec::FixedString {
                    len: 16,
                    encoding: StringEncoding::Utf8,
                    padding: 0,
                },
                16,
            ),
            (
                CodecSpec::Unsigned {
                    width: 4,
                    endian: Endian::Little,
                    min: 0,
                    max: 100,
                },
                4,
            ),
            (
                CodecSpec::Signed {
                    width: 2,
                    endian: Endian::Big,
                    min: -5,
                    max: 5,
                },
                2,
            ),
            (CodecSpec::Bytes { len: 300 }, 300),
        ];
        for (spec, expected) in cases {
            assert_eq!(FieldCodec::new(spec)?.encoded_len(), expected, "{spec:?}");
        }
        Ok(())
    }

    #[test]
    fn pages_lists_the_whole_span_in_ascending_order() -> TestResult {
        let single = FieldDescriptor::new("test.single", 10, FieldCodec::BOOL);
        assert_eq!(single.pages()?, vec![McpPage::new(0)?]);

        let straddles = FieldDescriptor::new(
            "test.straddle",
            programming::PAGE_SIZE - 1,
            FieldCodec::new(CodecSpec::Bytes { len: 2 })?,
        );
        assert_eq!(straddles.pages()?, vec![McpPage::new(0)?, McpPage::new(1)?]);

        let wide = FieldDescriptor::new(
            "test.wide_span",
            0,
            FieldCodec::new(CodecSpec::Bytes { len: 300 })?,
        );
        assert_eq!(wide.pages()?, vec![McpPage::new(0)?, McpPage::new(1)?]);

        let outside =
            FieldDescriptor::new("test.outside", programming::TOTAL_SIZE, FieldCodec::BOOL);
        let outside_result = outside.pages();
        assert!(
            matches!(outside_result, Err(SchemaError::OutOfBounds { .. })),
            "a span outside the image must be refused: {outside_result:?}"
        );
        Ok(())
    }
}
