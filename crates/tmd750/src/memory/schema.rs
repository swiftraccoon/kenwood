//! Where and how the memory stores a field.

use std::collections::BTreeMap;

use kenwood_schema::{
    BooleanDecoding, ByteClaims, CodecError, CodecSpec, DecodeOptions, DecodedFieldValue,
    FieldCodec, FieldValue, MaskedByte, TextPolicy, ValueDomain, validate_choices,
};

use super::stored_text::{decode_start, encode_text};
use super::{Configuration, NotRead};
use crate::error::SchemaError;
use crate::protocol::mcp::regions::writable_page_for;
use crate::protocol::mcp::{BytePatch, PagePatch};
use crate::types::{Address, AprsCallsign, IMAGE_LENGTH, Profile, Region};

#[cfg(test)]
#[path = "schema_regression_tests.rs"]
mod regression_tests;

/// The one text that the radio stores in two parts, each filled with NUL: the
/// callsign without its SSID in [`BASE_LENGTH`] bytes, then the SSID with its
/// hyphen. The radio reads it the same way when it was written in one piece.
pub(super) const APRS_CALLSIGN: &str = "aprs.MyCallsign";

/// Bytes of [`APRS_CALLSIGN`] before the SSID.
const BASE_LENGTH: usize = 6;

/// Where and how the memory stores a field, which has one value for the whole
/// radio or one for each [`Profile`].
///
/// [`menu_field`](super::menu_field) finds the descriptor of a menu field by
/// its name. [`Configuration::field`] reads the field and
/// [`Configuration::set_field`] changes it:
///
/// ```
/// use kenwood_schema::{DecodedFieldValue, FieldValue};
/// use kenwood_tmd750::memory::{Configuration, menu_field};
///
/// /// Name PM1, and return the name that it had.
/// fn rename(memory: &mut Configuration) -> Result<DecodedFieldValue, Box<dyn std::error::Error>> {
///     let name = &menu_field("pm.PmName1").ok_or("no such field")?.descriptor;
///     let before = memory.field(name, None)?;
///     memory.set_field(name, None, FieldValue::Text("MOBILE"))?;
///     Ok(before)
/// }
/// ```
///
/// A [`PatchPlanner`] collects values for several fields without a
/// configuration.
///
/// The descriptor says which values the field can hold, not what they make the
/// radio do: [`Settings::plan`](crate::Settings::plan) checks that, too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldDescriptor {
    /// Its name in the registry, such as `radio.Beep`.
    pub name: &'static str,
    /// Address of the value, or of PM Off's value.
    pub base: u32,
    /// Bytes from the value of one profile to that of the next, or `None` for a
    /// field that all profiles share.
    pub stride: Option<u32>,
    /// The form in which the value is stored. For a text only its length counts:
    /// the radio stores each text in the form of
    /// [`StoredText`](super::StoredText), whatever encoding and padding are
    /// named here.
    pub codec: FieldCodec,
}

impl FieldDescriptor {
    /// A field with one value for the whole radio.
    #[must_use]
    pub const fn new(name: &'static str, base: u32, codec: FieldCodec) -> Self {
        Self {
            name,
            base,
            stride: None,
            codec,
        }
    }

    /// A field with a value for each profile, `stride` bytes apart. PM Off's is
    /// at `base`.
    #[must_use]
    pub const fn per_profile(
        name: &'static str,
        base: u32,
        stride: u32,
        codec: FieldCodec,
    ) -> Self {
        Self {
            name,
            base,
            stride: Some(stride),
            codec,
        }
    }

    /// Whether each profile has a value of its own.
    #[must_use]
    pub const fn is_per_profile(&self) -> bool {
        self.stride.is_some()
    }

    fn validate(&self) -> Result<(), SchemaError> {
        if self.codec.encoded_len() > IMAGE_LENGTH {
            return Err(SchemaError::OutOfBounds {
                field: self.name,
                address: u64::from(self.base),
                len: self.codec.encoded_len(),
                image_length: IMAGE_LENGTH,
            });
        }
        if let Some(registered) = super::menu_field(self.name)
            && registered.descriptor != *self
        {
            return Err(SchemaError::CatalogDescriptorMismatch { field: self.name });
        }
        Ok(())
    }

    /// The address of the value in `profile`. A field that all profiles share is
    /// at the same address in each, and needs no profile.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::ProfileRequired`] for a field with a value for each
    /// profile when none is named, [`SchemaError::OutOfBounds`] past the end of
    /// the image, and [`SchemaError::CatalogDescriptorMismatch`] for a descriptor
    /// with the name of a registered field and another content.
    pub fn address(&self, profile: Option<Profile>) -> Result<Address, SchemaError> {
        self.validate()?;
        let offset = match (self.stride, profile) {
            (None, _) => 0,
            (Some(stride), Some(profile)) => u64::from(stride) * u64::from(profile.index()),
            (Some(_), None) => return Err(SchemaError::ProfileRequired { field: self.name }),
        };
        let address = u64::from(self.base) + offset;
        let len = self.codec.encoded_len();
        u32::try_from(address)
            .ok()
            .and_then(|start| Address::new(start).ok())
            .filter(|start| start.as_usize() + len <= IMAGE_LENGTH)
            .ok_or(SchemaError::OutOfBounds {
                field: self.name,
                address,
                len,
                image_length: IMAGE_LENGTH,
            })
    }

    /// The bytes that hold the value in `profile`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::address`].
    pub fn region(&self, profile: Option<Profile>) -> Result<Region, SchemaError> {
        let start = self.address(profile)?.as_u32();
        Ok(u32::try_from(self.codec.encoded_len())
            .ok()
            .and_then(|len| Region::new(start, start + len).ok())
            .unwrap_or_else(|| unreachable!("a field has a byte and ends inside the memory")))
    }

    /// The bits of each of its bytes that belong to the field.
    pub(crate) const fn mask(&self) -> u8 {
        match self.codec.spec() {
            CodecSpec::BitBool { mask } | CodecSpec::BitField { mask, .. } => mask,
            CodecSpec::Byte { .. }
            | CodecSpec::Bool
            | CodecSpec::FixedString { .. }
            | CodecSpec::Unsigned { .. }
            | CodecSpec::Signed { .. }
            | CodecSpec::Bytes { .. } => 0xFF,
        }
    }

    /// The error for a value whose bytes were not read.
    pub(super) const fn not_read(&self, source: NotRead) -> SchemaError {
        SchemaError::NotRead {
            field: self.name,
            source,
        }
    }

    /// Decode the value from `stored`, the bytes of [`Self::region`].
    pub(crate) fn decode(&self, stored: &[u8]) -> Result<DecodedFieldValue, SchemaError> {
        let joined;
        let stored = if self.name == APRS_CALLSIGN {
            joined = join_callsign(stored);
            &joined
        } else {
            stored
        };
        if matches!(self.codec.spec(), CodecSpec::FixedString { .. }) {
            return decode_start(stored)
                .map(DecodedFieldValue::Text)
                .ok_or(SchemaError::NotText { field: self.name });
        }
        self.codec
            .decode(
                stored,
                DecodeOptions {
                    domain: ValueDomain::Stored,
                    boolean: BooleanDecoding::NonZero,
                    text: TextPolicy::FirstTerminator,
                },
            )
            .map_err(|source| self.refused(source))
    }

    /// The bits to set so that the field holds `value`. Their offsets count from
    /// the start of the field.
    ///
    /// A text takes the form of [`StoredText`](super::StoredText). The radio
    /// stores the SSID of the APRS callsign apart from the rest; the value here
    /// is the callsign in one piece.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::Choice`] for a number that the menu does not
    /// offer, [`SchemaError::InvalidCallsign`] for an APRS callsign that the
    /// radio would refuse, [`SchemaError::NotText`] for a text with a character
    /// that cannot be stored, and [`SchemaError::Codec`] for a value of another
    /// kind, a number out of range and a text that is too long. A descriptor
    /// with the name of a registered field and another content is a
    /// [`SchemaError::CatalogDescriptorMismatch`].
    pub fn encode(&self, value: FieldValue<'_>) -> Result<Vec<MaskedByte>, SchemaError> {
        self.validate()?;
        self.check_offered(value)?;
        let encoded = match (self.codec.spec(), value) {
            (CodecSpec::FixedString { len, .. }, FieldValue::Text(text)) => {
                let stored = self.stored_text(text, len)?;
                self.encode_with(CodecSpec::Bytes { len }, FieldValue::Bytes(&stored))?
            }
            (spec, value) => self.encode_with(spec, value)?,
        };
        Ok(if self.name == APRS_CALLSIGN {
            split_callsign(encoded)
        } else {
            encoded
        })
    }

    /// Refuse a number that the menu does not offer for a registered field, and an
    /// APRS callsign that is none.
    fn check_offered(&self, value: FieldValue<'_>) -> Result<(), SchemaError> {
        let Some(registered) = super::menu_field(self.name) else {
            return Ok(());
        };
        if self.name == APRS_CALLSIGN
            && let FieldValue::Text(text) = value
            && AprsCallsign::new(text).is_err()
        {
            return Err(SchemaError::InvalidCallsign { field: self.name });
        }
        let options = registered.options.iter().map(|option| option.raw);
        validate_choices(value, options, registered.allowed_values).map_err(|source| {
            SchemaError::Choice {
                field: self.name,
                source,
            }
        })
    }

    /// `text` in the form of [`StoredText`](super::StoredText), filled with NUL
    /// up to `len` bytes.
    fn stored_text(&self, text: &str, len: usize) -> Result<Vec<u8>, SchemaError> {
        let mut stored = encode_text(text).ok_or(SchemaError::NotText { field: self.name })?;
        if stored.len() > len {
            return Err(self.refused(CodecError::TextTooLong {
                actual: stored.len(),
                max: len,
            }));
        }
        stored.resize(len, 0);
        Ok(stored)
    }

    fn encode_with(
        &self,
        spec: CodecSpec,
        value: FieldValue<'_>,
    ) -> Result<Vec<MaskedByte>, SchemaError> {
        FieldCodec::new(spec)
            .and_then(|codec| {
                codec.encode(value, ValueDomain::Writable, TextPolicy::FirstTerminator)
            })
            .map_err(|source| self.refused(source))
    }

    const fn refused(&self, source: CodecError) -> SchemaError {
        SchemaError::Codec {
            field: self.name,
            source,
        }
    }
}

/// The text of [`APRS_CALLSIGN`] in one piece, filled with NUL.
fn join_callsign(stored: &[u8]) -> Vec<u8> {
    let (base, ssid) = stored.split_at(BASE_LENGTH.min(stored.len()));
    let is_text = |byte: &u8| *byte != 0;
    let base = base.iter().copied().take_while(is_text);
    let ssid = ssid.iter().copied().take_while(is_text);
    let mut joined: Vec<u8> = base.chain(ssid).collect();
    joined.resize(stored.len(), 0);
    joined
}

/// Move the SSID of an encoded callsign to the place where the radio keeps it.
fn split_callsign(mut encoded: Vec<MaskedByte>) -> Vec<MaskedByte> {
    let hyphen = encoded.iter().position(|byte| byte.value() == b'-');
    if let Some(hyphen) = hyphen.filter(|hyphen| *hyphen < BASE_LENGTH)
        && let Some(rest) = encoded.get_mut(hyphen..)
    {
        rest.rotate_right(BASE_LENGTH - hyphen);
    }
    encoded
        .into_iter()
        .enumerate()
        .map(|(offset, byte)| byte.with_offset(offset))
        .collect()
}

/// Values for several fields, collected before a configuration is there.
///
/// [`Configuration::set_field`] changes a field at once. A planner refuses two
/// values that do not go together, and says which pages the values are in.
#[derive(Debug, Default)]
pub struct PatchPlanner {
    claims: ByteClaims,
}

impl PatchPlanner {
    /// An empty plan.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            claims: ByteClaims::new(),
        }
    }

    /// Add `value` for `field` in `profile`. The same value can be added again.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`FieldDescriptor::address`] and
    /// [`FieldDescriptor::encode`], [`SchemaError::BlobNotPatchable`] for a
    /// picture or another field of binary data, [`SchemaError::NotWritable`]
    /// for a byte outside the regions that can be written, and
    /// [`SchemaError::Patch`] when another value was added for the same bits.
    /// The plan then stays as it was.
    pub fn set(
        &mut self,
        field: &FieldDescriptor,
        profile: Option<Profile>,
        value: FieldValue<'_>,
    ) -> Result<&mut Self, SchemaError> {
        let start = field.address(profile)?;
        if super::menu_field(field.name).is_some_and(|registered| registered.is_blob) {
            return Err(SchemaError::BlobNotPatchable { field: field.name });
        }
        let mut pending = Vec::new();
        for byte in field.encode(value)? {
            let address = start
                .checked_add(u32::try_from(byte.offset()).unwrap_or(u32::MAX))
                .map_err(|_| SchemaError::OutOfBounds {
                    field: field.name,
                    address: u64::from(start.as_u32())
                        + u64::try_from(byte.offset()).unwrap_or(u64::MAX),
                    len: 1,
                    image_length: IMAGE_LENGTH,
                })?;
            if writable_page_for(address).is_none() {
                return Err(SchemaError::NotWritable {
                    field: field.name,
                    address: address.as_u32(),
                });
            }
            pending.push(byte.with_offset(address.as_usize()));
        }
        self.claims.merge_atomic(field.name, &pending)?;
        Ok(self)
    }

    /// The bits to set in each page.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::NotWritable`] for a byte outside the regions that
    /// can be written. [`Self::set`] has refused these before.
    pub fn finish(self) -> Result<PatchSet, SchemaError> {
        let mut pages: BTreeMap<u32, (crate::types::Page, Vec<BytePatch>)> = BTreeMap::new();
        for (owner, claim) in self.claims.into_claims() {
            let address = u32::try_from(claim.offset()).map_err(|_| SchemaError::OutOfBounds {
                field: owner,
                address: u64::try_from(claim.offset()).unwrap_or(u64::MAX),
                len: 1,
                image_length: IMAGE_LENGTH,
            })?;
            let page = Address::new(address)
                .ok()
                .and_then(writable_page_for)
                .ok_or(SchemaError::NotWritable {
                    field: owner,
                    address,
                })?;
            let entry = pages
                .entry(page.address().as_u32())
                .or_insert_with(|| (page, Vec::new()));
            let offset = u8::try_from(address - page.address().as_u32()).map_err(|_| {
                SchemaError::OutOfBounds {
                    field: owner,
                    address: u64::from(address),
                    len: 1,
                    image_length: IMAGE_LENGTH,
                }
            })?;
            entry
                .1
                .push(BytePatch::new(offset, claim.mask(), claim.value())?);
        }
        Ok(PatchSet {
            pages: pages
                .into_values()
                .map(|(page, bytes)| PagePatch::new(page, bytes))
                .collect::<Result<_, _>>()?,
        })
    }
}

/// The bits to set in each page, from [`PatchPlanner::finish`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchSet {
    pages: Vec<PagePatch>,
}

impl PatchSet {
    /// The pages in address order, each with its bits.
    #[must_use]
    pub fn pages(&self) -> &[PagePatch] {
        &self.pages
    }

    /// Whether nothing is planned.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    /// How many pages there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.pages.len()
    }

    /// Set the bits in `memory`.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] for a page that was not read. `memory` then stays
    /// as it was.
    pub fn apply(&self, memory: &mut Configuration) -> Result<(), NotRead> {
        for patch in &self.pages {
            let _read = memory.bytes(patch.page().region())?;
        }
        for patch in &self.pages {
            let page = memory.bytes_mut(patch.page().region())?;
            patch
                .apply(page)
                .unwrap_or_else(|_| unreachable!("the patch fits the bytes of its own page"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_schema::{Endian, PatchError, StringEncoding};

    use crate::memory::configuration::fixture::standard;
    use crate::memory::menu_field;
    use crate::types::PROFILE_STRIDE;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const GLOBAL: FieldDescriptor = FieldDescriptor::new(
        "test.Global",
        323_593,
        FieldCodec::constant(CodecSpec::Byte { min: 0, max: 5 }),
    );
    const PER_PROFILE: FieldDescriptor = FieldDescriptor::per_profile(
        "test.PerProfile",
        328_995,
        PROFILE_STRIDE,
        FieldCodec::constant(CodecSpec::Byte { min: 0, max: 2 }),
    );
    const NAME: FieldDescriptor = FieldDescriptor::per_profile(
        "gps.MyPositionList[0].Name",
        329_246,
        PROFILE_STRIDE,
        FieldCodec::constant(CodecSpec::FixedString {
            len: 8,
            encoding: StringEncoding::MemoryMap,
            padding: 0,
        }),
    );

    #[test]
    fn each_profile_has_its_own_address() -> TestResult {
        assert_eq!(GLOBAL.address(None)?.as_u32(), 323_593);
        assert_eq!(GLOBAL.address(Some(Profile::Pm3))?.as_u32(), 323_593);
        assert_eq!(
            PER_PROFILE.address(Some(Profile::Pm2))?.as_u32(),
            328_995 + 16_384
        );
        let missing = PER_PROFILE.address(None);
        assert!(
            matches!(missing, Err(SchemaError::ProfileRequired { .. })),
            "{missing:?}"
        );
        Ok(())
    }

    #[test]
    fn a_field_ends_inside_the_image() -> TestResult {
        let field = |base, stride| {
            let codec = FieldCodec::new(CodecSpec::Bytes { len: 2 })?;
            let field = FieldDescriptor::per_profile("test.Last", base, stride, codec);
            Ok::<_, Box<dyn std::error::Error>>(field.address(Some(Profile::Pm1)))
        };
        assert_eq!(field(1_929_460, 10)?.map(Address::as_u32), Ok(1_929_470));
        for (base, stride, address) in [
            (1_929_460, 11, 1_929_471),
            (1_929_460, 12, 1_929_472),
            (u32::MAX, u32::MAX, 2 * u64::from(u32::MAX)),
        ] {
            assert_eq!(
                field(base, stride)?.map(Address::as_u32),
                Err(SchemaError::OutOfBounds {
                    field: "test.Last",
                    address,
                    len: 2,
                    image_length: IMAGE_LENGTH,
                })
            );
        }
        Ok(())
    }

    #[test]
    fn values_round_trip_through_the_memory() -> TestResult {
        let mut memory = standard(0)?;
        let profile = Some(Profile::Pm1);
        memory.set_field(&NAME, profile, FieldValue::Text("HOME"))?;
        assert_eq!(
            memory.field(&NAME, profile)?,
            DecodedFieldValue::Text("HOME".to_owned())
        );
        let signed = FieldDescriptor::new(
            "test.SignedAltitude",
            329_232,
            FieldCodec::new(CodecSpec::Signed {
                width: 4,
                endian: Endian::Little,
                min: -500,
                max: 15_000,
            })?,
        );
        memory.set_field(&signed, None, FieldValue::Signed(-500))?;
        assert_eq!(
            memory.field(&signed, None)?,
            DecodedFieldValue::Signed(-500)
        );
        let too_big = PER_PROFILE.encode(FieldValue::Unsigned(3));
        assert!(
            matches!(
                too_big,
                Err(SchemaError::Codec {
                    source: CodecError::UnsignedOutOfRange { value: 3, .. },
                    ..
                })
            ),
            "{too_big:?}"
        );
        let wrong_kind = PER_PROFILE.encode(FieldValue::Text("x"));
        assert!(
            matches!(
                wrong_kind,
                Err(SchemaError::Codec {
                    source: CodecError::TypeMismatch { .. },
                    ..
                })
            ),
            "{wrong_kind:?}"
        );
        Ok(())
    }

    #[test]
    fn a_text_is_stored_like_the_texts_of_the_lists() -> TestResult {
        let utf8 = menu_field("pm.PmName1").ok_or("no such field")?.descriptor;
        for (name, profile) in [(&NAME, Some(Profile::Pm1)), (&utf8, None)] {
            let mut memory = standard(0)?;
            memory.set_field(name, profile, FieldValue::Text("Gm\u{fc}nd \u{119}"))?;
            let stored = memory.stored(name.address(profile)?.as_u32(), 8)?;
            assert_eq!(stored, b"Gm\xfcnd \x01\x19", "{}", name.name);
            assert_eq!(
                memory.field(name, profile)?,
                DecodedFieldValue::Text("Gm\u{fc}nd \u{119}".to_owned())
            );
        }
        let too_long = NAME.encode(FieldValue::Text("\u{119}\u{119}\u{119}\u{119}\u{119}"));
        assert!(
            matches!(
                too_long,
                Err(SchemaError::Codec {
                    source: CodecError::TextTooLong { actual: 10, max: 8 },
                    ..
                })
            ),
            "{too_long:?}"
        );
        for text in ["\u{100}", "\u{20ac}", "a\nb", "a\0"] {
            let refused = NAME.encode(FieldValue::Text(text));
            let error = SchemaError::NotText { field: NAME.name };
            assert_eq!(refused, Err(error), "{text:?}");
        }
        assert_eq!(
            NAME.decode(b"A\x82\xa0\0\0\0\0\0"),
            Err(SchemaError::NotText { field: NAME.name })
        );
        Ok(())
    }

    #[test]
    fn planner_groups_claims_into_region_pages_and_refuses_conflicts() -> TestResult {
        let mut planner = PatchPlanner::new();
        let profile = Some(Profile::PmOff);
        let _first = planner.set(&PER_PROFILE, profile, FieldValue::Unsigned(1))?;
        let _second = planner.set(&NAME, profile, FieldValue::Text("HOME"))?;
        let set = planner.finish()?;
        assert_eq!(set.len(), 2);
        let first_page = set.pages().first().ok_or("no page")?;
        assert_eq!(first_page.page().address().as_u32(), 327_936 + 1024);
        let bit_a = FieldDescriptor::new(
            "radio.A",
            8,
            FieldCodec::new(CodecSpec::BitBool { mask: 0x01 })?,
        );
        let bit_b = FieldDescriptor::new(
            "radio.B",
            8,
            FieldCodec::new(CodecSpec::BitBool { mask: 0x01 })?,
        );
        let mut clash = PatchPlanner::new();
        let _claimed = clash.set(&bit_a, None, FieldValue::Bool(true))?;
        let conflict = clash.set(&bit_b, None, FieldValue::Bool(false));
        assert!(
            matches!(
                conflict,
                Err(SchemaError::Patch(PatchError::Conflict { offset: 8, .. }))
            ),
            "{conflict:?}"
        );
        // The first byte after the start-up picture of PM Off.
        let bitmap = FieldDescriptor::new(
            "test.Bitmap",
            546_816,
            FieldCodec::new(CodecSpec::Bytes { len: 2 })?,
        );
        let outside = PatchPlanner::new()
            .set(&bitmap, None, FieldValue::Bytes(&[0, 0]))
            .map(|_| ());
        assert!(
            matches!(
                outside,
                Err(SchemaError::NotWritable {
                    address: 546_816,
                    ..
                })
            ),
            "{outside:?}"
        );
        Ok(())
    }
}
