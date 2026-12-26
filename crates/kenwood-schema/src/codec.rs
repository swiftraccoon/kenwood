//! The formats of single fields.

use std::fmt;

use crate::MaskedByte;

#[cfg(test)]
mod tests;

/// The order of the bytes of a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endian {
    /// The lowest byte comes first.
    Little,
    /// The highest byte comes first.
    Big,
}

/// Which characters a text can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringEncoding {
    /// All characters, stored as UTF-8.
    Utf8,
    /// The printable characters of ASCII, `0x20` to `0x7E`.
    ///
    /// Any other byte or character is an error. It is not replaced by a similar
    /// one.
    MemoryMap,
}

/// The format of a field, and which numbers may be written to it.
///
/// This is a plain description that can be wrong. [`FieldCodec::new`] checks
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecSpec {
    /// A number in one byte.
    Byte {
        /// Smallest number that may be written.
        min: u8,
        /// Largest number that may be written.
        max: u8,
    },
    /// A boolean in one byte. It is written as 0 or 1.
    Bool,
    /// A boolean in one bit. The other bits of the byte belong to other fields.
    BitBool {
        /// The bit, as a mask with one bit set.
        mask: u8,
    },
    /// A number in neighboring bits of a byte. The other bits belong to other
    /// fields.
    BitField {
        /// The bits, as a mask without gaps.
        mask: u8,
        /// Position of the lowest bit of the mask, from 0 to 7.
        shift: u8,
        /// Smallest number that may be written, not shifted into the mask.
        min: u8,
        /// Largest number that may be written, not shifted into the mask.
        max: u8,
    },
    /// A text in a field of fixed length. [`TextPolicy`] says where it ends.
    FixedString {
        /// Length of the field in bytes with its padding, at least 1.
        len: usize,
        /// Which characters it can have.
        encoding: StringEncoding,
        /// The byte that fills the rest of the field.
        padding: u8,
    },
    /// A number without a sign, in 1 to 8 bytes.
    Unsigned {
        /// Length in bytes.
        width: u8,
        /// Order of the bytes.
        endian: Endian,
        /// Smallest number that may be written.
        min: u64,
        /// Largest number that may be written.
        max: u64,
    },
    /// A number with a sign, in 1 to 8 bytes as two's complement.
    Signed {
        /// Length in bytes.
        width: u8,
        /// Order of the bytes.
        endian: Endian,
        /// Smallest number that may be written.
        min: i64,
        /// Largest number that may be written.
        max: i64,
    },
    /// Bytes without a meaning.
    Bytes {
        /// Length in bytes, at least 1.
        len: usize,
    },
}

/// Reads and writes the bytes of a field.
///
/// It does not know the address of the field: [`decode`](Self::decode) takes
/// the bytes of the field, and [`encode`](Self::encode) counts from its first
/// byte.
///
/// ```
/// use kenwood_schema::{
///     BooleanDecoding, CodecSpec, DecodeOptions, DecodedFieldValue, Endian, FieldCodec,
///     TextPolicy, ValueDomain,
/// };
///
/// let spec = CodecSpec::Unsigned { width: 2, endian: Endian::Little, min: 0, max: 100 };
/// let counter = FieldCodec::new(spec)?;
/// let mut options = DecodeOptions {
///     domain: ValueDomain::Stored,
///     boolean: BooleanDecoding::Canonical,
///     text: TextPolicy::ExactPadding,
/// };
/// assert_eq!(counter.decode(&[200, 0], options)?, DecodedFieldValue::Unsigned(200));
///
/// options.domain = ValueDomain::Writable;
/// assert!(counter.decode(&[200, 0], options).is_err()); // more than `max`
/// # Ok::<(), kenwood_schema::CodecError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldCodec {
    spec: CodecSpec,
}

/// Which numbers [`FieldCodec`] accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueDomain {
    /// Every number that fits into the field. Use it to read what a radio has
    /// stored, which can be outside the range.
    Stored,
    /// Only the numbers from `min` to `max` of the [`CodecSpec`].
    Writable,
}

/// Which bytes [`FieldCodec::decode`] accepts for [`CodecSpec::Bool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BooleanDecoding {
    /// 0 is `false` and 1 is `true`. Any other byte is an error.
    Canonical,
    /// 0 is `false` and every other byte is `true`. Writing the result stores 1,
    /// whatever the byte was.
    NonZero,
}

/// Where a text ends, for [`CodecSpec::FixedString`].
///
/// ```
/// use kenwood_schema::{
///     BooleanDecoding, CodecSpec, DecodeOptions, DecodedFieldValue, FieldCodec,
///     StringEncoding, TextPolicy, ValueDomain,
/// };
///
/// let name = FieldCodec::new(CodecSpec::FixedString {
///     len: 6,
///     encoding: StringEncoding::MemoryMap,
///     padding: 0,
/// })?;
/// let read = |stored: &[u8], text| {
///     let boolean = BooleanDecoding::Canonical;
///     name.decode(stored, DecodeOptions { domain: ValueDomain::Stored, boolean, text })
/// };
///
/// let text = DecodedFieldValue::Text("W1AW".to_owned());
/// assert_eq!(read(b"W1AW\0\0", TextPolicy::ExactPadding)?, text);
/// assert!(read(b"W1AW\0A", TextPolicy::ExactPadding).is_err());
/// assert_eq!(read(b"W1AW\0A", TextPolicy::FirstTerminator)?, text);
/// # Ok::<(), kenwood_schema::CodecError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPolicy {
    /// The text ends before the padding at the end of the field.
    ///
    /// If the padding is NUL, only NUL may follow the first NUL. With another
    /// padding, the same byte inside the text belongs to the text.
    ///
    /// [`FieldCodec::encode`] refuses a text that would not be read back the same:
    /// one that contains NUL if the padding is NUL, and one that ends with any
    /// other padding.
    ExactPadding,
    /// The text ends at the first byte that is NUL or the padding. What follows is
    /// ignored, and is lost when the text is written back.
    ///
    /// [`FieldCodec::encode`] refuses a text that contains NUL or the padding.
    FirstTerminator,
}

/// How [`FieldCodec::decode`] reads a field. Each part concerns only fields of
/// its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeOptions {
    /// Which numbers are accepted.
    pub domain: ValueDomain,
    /// Which bytes are accepted for a boolean of one byte.
    pub boolean: BooleanDecoding,
    /// Where a text ends.
    pub text: TextPolicy,
}

/// The kind of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// A number without a sign.
    Unsigned,
    /// A number with a sign.
    Signed,
    /// `true` or `false`.
    Boolean,
    /// A text.
    Text,
    /// Bytes without a meaning.
    Bytes,
}

impl ValueKind {
    /// Return the name in lower case, such as `unsigned`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unsigned => "unsigned",
            Self::Signed => "signed",
            Self::Boolean => "boolean",
            Self::Text => "text",
            Self::Bytes => "bytes",
        }
    }
}

impl fmt::Display for ValueKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A value to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldValue<'a> {
    /// For [`CodecSpec::Byte`], [`CodecSpec::BitField`] and
    /// [`CodecSpec::Unsigned`].
    Unsigned(u64),
    /// For [`CodecSpec::Signed`].
    Signed(i64),
    /// For [`CodecSpec::Bool`] and [`CodecSpec::BitBool`].
    Bool(bool),
    /// For [`CodecSpec::FixedString`], without padding.
    Text(&'a str),
    /// For [`CodecSpec::Bytes`], in the full length of the field.
    Bytes(&'a [u8]),
}

impl FieldValue<'_> {
    /// Return the kind of the value.
    #[must_use]
    pub const fn kind(self) -> ValueKind {
        match self {
            Self::Unsigned(_) => ValueKind::Unsigned,
            Self::Signed(_) => ValueKind::Signed,
            Self::Bool(_) => ValueKind::Boolean,
            Self::Text(_) => ValueKind::Text,
            Self::Bytes(_) => ValueKind::Bytes,
        }
    }
}

/// A value that was read. The variants are those of [`FieldValue`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedFieldValue {
    /// A number without a sign.
    Unsigned(u64),
    /// A number with a sign.
    Signed(i64),
    /// `true` or `false`.
    Bool(bool),
    /// A text, without padding.
    Text(String),
    /// Bytes without a meaning.
    Bytes(Vec<u8>),
}

impl DecodedFieldValue {
    /// Return the same value for writing, without copying a text or bytes.
    #[must_use]
    pub const fn as_field_value(&self) -> FieldValue<'_> {
        match self {
            Self::Unsigned(value) => FieldValue::Unsigned(*value),
            Self::Signed(value) => FieldValue::Signed(*value),
            Self::Bool(value) => FieldValue::Bool(*value),
            Self::Text(value) => FieldValue::Text(value.as_str()),
            Self::Bytes(value) => FieldValue::Bytes(value.as_slice()),
        }
    }

    /// Return the kind of the value.
    #[must_use]
    pub const fn kind(&self) -> ValueKind {
        self.as_field_value().kind()
    }
}

/// Why a [`CodecSpec`] was refused, or a value could not be read or written.
///
/// Positions count from the first byte of the field or of the text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CodecError {
    /// The value has another kind than the field.
    #[error("expected {expected}, received {actual}")]
    TypeMismatch {
        /// Kind of the field.
        expected: ValueKind,
        /// Kind of the value.
        actual: ValueKind,
    },
    /// The number is not accepted.
    #[error("unsigned value {value} is outside {min}..={max}")]
    UnsignedOutOfRange {
        /// Rejected number.
        value: u64,
        /// Smallest accepted number.
        min: u64,
        /// Largest accepted number.
        max: u64,
    },
    /// The number is not accepted.
    #[error("signed value {value} is outside {min}..={max}")]
    SignedOutOfRange {
        /// Rejected number.
        value: i64,
        /// Smallest accepted number.
        min: i64,
        /// Largest accepted number.
        max: i64,
    },
    /// In the description, `min` is larger than `max`.
    #[error("unsigned range {min}..={max} is inverted")]
    InvalidUnsignedRange {
        /// Rejected `min`.
        min: u64,
        /// Rejected `max`.
        max: u64,
    },
    /// In the description, `min` is larger than `max`.
    #[error("signed range {min}..={max} is inverted")]
    InvalidSignedRange {
        /// Rejected `min`.
        min: i64,
        /// Rejected `max`.
        max: i64,
    },
    /// In the description, the length of a number is not 1 to 8 bytes.
    #[error("integer width {width} is outside 1..=8 bytes")]
    InvalidIntegerWidth {
        /// Rejected length.
        width: u8,
    },
    /// In the description, `min` or `max` does not fit into the length.
    #[error("integer domain exceeds its {width}-byte storage width")]
    DomainExceedsWidth {
        /// Length of the number in bytes.
        width: u8,
    },
    /// In the description of a bit field, the mask is empty or has a gap, `shift`
    /// is not the position of its lowest bit, `min` is larger than `max`, or `max`
    /// does not fit. In that of a boolean, the mask does not have exactly one bit.
    #[error("invalid bit field with mask 0x{mask:02X} and shift {shift}")]
    InvalidBitField {
        /// The mask.
        mask: u8,
        /// The shift, 0 for a boolean.
        shift: u8,
    },
    /// In the description, the length of a text or of bytes is 0.
    #[error("encoded length {len} must be positive")]
    InvalidEncodedLength {
        /// Rejected length.
        len: usize,
    },
    /// There are more or fewer bytes than the field has.
    #[error("byte length is {actual}, expected exactly {expected}")]
    ByteLength {
        /// Number of bytes given.
        actual: usize,
        /// Length of the field.
        expected: usize,
    },
    /// The byte of a boolean is neither 0 nor 1.
    #[error("boolean byte {value} is not canonical zero or one")]
    NonCanonicalBoolean {
        /// The byte.
        value: u8,
    },
    /// The text is longer than the field.
    #[error("text is {actual} bytes, exceeding the maximum {max}")]
    TextTooLong {
        /// Length of the text in bytes, not in characters.
        actual: usize,
        /// Length of the field in bytes.
        max: usize,
    },
    /// The text contains NUL, which is the padding.
    #[error("text contains a NUL terminator at byte {offset}")]
    TextContainsNul {
        /// Position of the first NUL.
        offset: usize,
    },
    /// The text ends with the padding.
    #[error("text ends with padding 0x{padding:02X} at byte {offset}")]
    TextEndsWithPadding {
        /// Position of the last byte.
        offset: usize,
        /// The padding.
        padding: u8,
    },
    /// The text contains NUL or the padding, where [`TextPolicy::FirstTerminator`]
    /// would end it.
    #[error("text byte 0x{value:02X} at {offset} is NUL or padding 0x{padding:02X}")]
    TextTerminator {
        /// Position of the first such byte.
        offset: usize,
        /// The byte.
        value: u8,
        /// The padding.
        padding: u8,
    },
    /// Something else than NUL follows the first NUL of a stored text.
    #[error("byte {offset} is 0x{value:02X} after the NUL terminator at {terminator_offset}")]
    FixedStringDataAfterNul {
        /// Position of the first NUL.
        terminator_offset: usize,
        /// Position of the first other byte after it.
        offset: usize,
        /// That byte.
        value: u8,
    },
    /// The text contains a byte that is not printable ASCII.
    #[error("text byte 0x{value:02X} at {offset} is outside printable ASCII 0x20..=0x7E")]
    InvalidMemoryMapTextByte {
        /// Position of the first such byte.
        offset: usize,
        /// The byte.
        value: u8,
    },
    /// The stored text is not UTF-8.
    #[error("invalid UTF-8 at byte {valid_up_to} (invalid sequence length {error_len:?})")]
    InvalidUtf8 {
        /// Number of bytes before the mistake.
        valid_up_to: usize,
        /// Number of wrong bytes, or `None` if the last character is incomplete.
        error_len: Option<usize>,
    },
}

impl FieldCodec {
    /// Reads and writes [`CodecSpec::Bool`].
    pub const BOOL: Self = Self {
        spec: CodecSpec::Bool,
    };

    /// Check a description.
    ///
    /// There is no limit for the length of a text or of bytes. See
    /// [`encode`](Self::encode) if the description comes from a file.
    ///
    /// # Errors
    ///
    /// Returns [`CodecError::InvalidUnsignedRange`],
    /// [`CodecError::InvalidSignedRange`], [`CodecError::InvalidIntegerWidth`],
    /// [`CodecError::DomainExceedsWidth`], [`CodecError::InvalidBitField`] or
    /// [`CodecError::InvalidEncodedLength`].
    pub const fn new(spec: CodecSpec) -> Result<Self, CodecError> {
        match validate_spec(spec) {
            Ok(()) => Ok(Self { spec }),
            Err(error) => Err(error),
        }
    }

    /// Create the codec of a constant, where a wrong description does not compile.
    ///
    /// ```
    /// use kenwood_schema::{CodecSpec, FieldCodec};
    ///
    /// const LEVEL: FieldCodec = FieldCodec::constant(CodecSpec::Byte { min: 0, max: 9 });
    /// ```
    ///
    /// # Panics
    ///
    /// Panics if [`new`](Self::new) refuses the description. Use that one for a
    /// description that is only known when the program runs.
    #[must_use]
    pub const fn constant(spec: CodecSpec) -> Self {
        assert!(
            validate_spec(spec).is_ok(),
            "the description of the field is wrong"
        );
        Self { spec }
    }

    /// Return the description.
    #[must_use]
    pub const fn spec(self) -> CodecSpec {
        self.spec
    }

    /// Return the length of the field in bytes, at least 1. A field of single bits
    /// has one byte.
    #[must_use]
    pub const fn encoded_len(self) -> usize {
        match self.spec {
            CodecSpec::Byte { .. }
            | CodecSpec::Bool
            | CodecSpec::BitBool { .. }
            | CodecSpec::BitField { .. } => 1,
            CodecSpec::FixedString { len, .. } | CodecSpec::Bytes { len } => len,
            CodecSpec::Unsigned { width, .. } | CodecSpec::Signed { width, .. } => width as usize,
        }
    }

    /// Return the kind of value that the field has.
    #[must_use]
    pub const fn value_kind(self) -> ValueKind {
        match self.spec {
            CodecSpec::Byte { .. } | CodecSpec::BitField { .. } | CodecSpec::Unsigned { .. } => {
                ValueKind::Unsigned
            }
            CodecSpec::Bool | CodecSpec::BitBool { .. } => ValueKind::Boolean,
            CodecSpec::FixedString { .. } => ValueKind::Text,
            CodecSpec::Signed { .. } => ValueKind::Signed,
            CodecSpec::Bytes { .. } => ValueKind::Bytes,
        }
    }

    /// Read the value from `bytes`, which must be the bytes of this field and
    /// nothing else.
    ///
    /// # Errors
    ///
    /// | Error | For |
    /// | --- | --- |
    /// | [`CodecError::ByteLength`] | all fields |
    /// | [`CodecError::UnsignedOutOfRange`], [`CodecError::SignedOutOfRange`] | numbers, with [`ValueDomain::Writable`] |
    /// | [`CodecError::NonCanonicalBoolean`] | [`CodecSpec::Bool`], with [`BooleanDecoding::Canonical`] |
    /// | [`CodecError::FixedStringDataAfterNul`] | texts with the padding NUL, with [`TextPolicy::ExactPadding`] |
    /// | [`CodecError::InvalidMemoryMapTextByte`], [`CodecError::InvalidUtf8`] | texts |
    pub fn decode(
        self,
        bytes: &[u8],
        options: DecodeOptions,
    ) -> Result<DecodedFieldValue, CodecError> {
        validate_length(bytes.len(), self.encoded_len())?;
        let first = bytes.first().copied().unwrap_or_default();
        Ok(match self.spec {
            CodecSpec::Byte { min, max } => {
                let value = u64::from(first);
                if options.domain == ValueDomain::Writable {
                    validate_unsigned(value, u64::from(min), u64::from(max))?;
                }
                DecodedFieldValue::Unsigned(value)
            }
            CodecSpec::Bool => {
                if options.boolean == BooleanDecoding::Canonical && first > 1 {
                    return Err(CodecError::NonCanonicalBoolean { value: first });
                }
                DecodedFieldValue::Bool(first != 0)
            }
            CodecSpec::BitBool { mask } => DecodedFieldValue::Bool(first & mask != 0),
            CodecSpec::BitField {
                mask,
                shift,
                min,
                max,
            } => {
                let value = u64::from((first & mask) >> shift);
                if options.domain == ValueDomain::Writable {
                    validate_unsigned(value, u64::from(min), u64::from(max))?;
                }
                DecodedFieldValue::Unsigned(value)
            }
            CodecSpec::FixedString {
                encoding, padding, ..
            } => {
                let semantic = semantic_text(bytes, padding, options.text)?;
                validate_text_encoding(semantic, encoding)?;
                let text =
                    std::str::from_utf8(semantic).map_err(|error| CodecError::InvalidUtf8 {
                        valid_up_to: error.valid_up_to(),
                        error_len: error.error_len(),
                    })?;
                DecodedFieldValue::Text(text.to_owned())
            }
            CodecSpec::Unsigned {
                endian, min, max, ..
            } => {
                let value = decode_unsigned(bytes, endian);
                if options.domain == ValueDomain::Writable {
                    validate_unsigned(value, min, max)?;
                }
                DecodedFieldValue::Unsigned(value)
            }
            CodecSpec::Signed {
                width,
                endian,
                min,
                max,
            } => {
                let value = decode_signed(bytes, IntegerWidth(width), endian);
                if options.domain == ValueDomain::Writable {
                    validate_signed(value, min, max)?;
                }
                DecodedFieldValue::Signed(value)
            }
            CodecSpec::Bytes { .. } => DecodedFieldValue::Bytes(bytes.to_vec()),
        })
    }

    /// Return the bytes that store `value`, in ascending order.
    ///
    /// There is one [`MaskedByte`] for each byte of the field, also for padding.
    /// Their offsets count from the first byte of the field:
    /// [`with_offset`](MaskedByte::with_offset) moves them to an address. For
    /// [`CodecSpec::BitBool`] and [`CodecSpec::BitField`], the mask leaves out the
    /// bits of other fields.
    ///
    /// `domain` only concerns numbers, and `text` only texts.
    ///
    /// # Errors
    ///
    /// | Error | For |
    /// | --- | --- |
    /// | [`CodecError::TypeMismatch`] | a value of another kind |
    /// | [`CodecError::UnsignedOutOfRange`], [`CodecError::SignedOutOfRange`] | numbers that `domain` does not accept |
    /// | [`CodecError::ByteLength`] | [`FieldValue::Bytes`] of another length than the field |
    /// | [`CodecError::TextTooLong`], [`CodecError::InvalidMemoryMapTextByte`] | texts |
    /// | [`CodecError::TextContainsNul`], [`CodecError::TextEndsWithPadding`] | texts, with [`TextPolicy::ExactPadding`] |
    /// | [`CodecError::TextTerminator`] | texts, with [`TextPolicy::FirstTerminator`] |
    ///
    /// # Panics
    ///
    /// Panics if the field of a text is longer than a vector can be. If there is
    /// not enough memory, the program is aborted. Before you use a description from
    /// a file, check its [`encoded_len`](Self::encoded_len): even an empty text
    /// takes this many [`MaskedByte`]s.
    pub fn encode(
        self,
        value: FieldValue<'_>,
        domain: ValueDomain,
        text: TextPolicy,
    ) -> Result<Vec<MaskedByte>, CodecError> {
        match (self.spec, value) {
            (CodecSpec::Byte { min, max }, FieldValue::Unsigned(raw)) => {
                let byte = bounded_byte(raw, min, max, u8::MAX, domain)?;
                Ok(vec![masked_byte(u8::MAX, byte)])
            }
            (CodecSpec::Bool, FieldValue::Bool(flag)) => {
                Ok(vec![masked_byte(u8::MAX, u8::from(flag))])
            }
            (CodecSpec::BitBool { mask }, FieldValue::Bool(flag)) => {
                Ok(vec![masked_byte(mask, if flag { mask } else { 0 })])
            }
            (
                CodecSpec::BitField {
                    mask,
                    shift,
                    min,
                    max,
                },
                FieldValue::Unsigned(raw),
            ) => {
                let byte = bounded_byte(raw, min, max, mask >> shift, domain)?;
                Ok(vec![masked_byte(mask, (byte << shift) & mask)])
            }
            (
                CodecSpec::FixedString {
                    len,
                    encoding,
                    padding,
                },
                FieldValue::Text(value),
            ) => encode_text(value, len, encoding, padding, text),
            (
                CodecSpec::Unsigned {
                    width,
                    endian,
                    min,
                    max,
                },
                FieldValue::Unsigned(raw),
            ) => {
                let width = IntegerWidth(width);
                let (min, max) = match domain {
                    ValueDomain::Stored => (0, width.unsigned_max()),
                    ValueDomain::Writable => (min, max),
                };
                validate_unsigned(raw, min, max)?;
                Ok(encode_integer(raw, width, endian))
            }
            (
                CodecSpec::Signed {
                    width,
                    endian,
                    min,
                    max,
                },
                FieldValue::Signed(raw),
            ) => {
                let width = IntegerWidth(width);
                let (min, max) = match domain {
                    ValueDomain::Stored => width.signed_bounds(),
                    ValueDomain::Writable => (min, max),
                };
                validate_signed(raw, min, max)?;
                Ok(encode_integer(
                    u64::from_ne_bytes(raw.to_ne_bytes()),
                    width,
                    endian,
                ))
            }
            (CodecSpec::Bytes { len }, FieldValue::Bytes(bytes)) => {
                validate_length(bytes.len(), len)?;
                Ok(full_bytes(bytes.iter().copied()))
            }
            (_, other) => Err(CodecError::TypeMismatch {
                expected: self.value_kind(),
                actual: other.kind(),
            }),
        }
    }
}

impl TryFrom<CodecSpec> for FieldCodec {
    type Error = CodecError;

    /// Check a description, like [`FieldCodec::new`].
    fn try_from(spec: CodecSpec) -> Result<Self, Self::Error> {
        Self::new(spec)
    }
}

impl From<FieldCodec> for CodecSpec {
    /// Return the description, like [`FieldCodec::spec`].
    fn from(codec: FieldCodec) -> Self {
        codec.spec()
    }
}

const fn validate_spec(spec: CodecSpec) -> Result<(), CodecError> {
    match spec {
        CodecSpec::Byte { min, max } => validate_unsigned_range(min as u64, max as u64),
        CodecSpec::Bool => Ok(()),
        CodecSpec::BitBool { mask } => {
            if mask.is_power_of_two() {
                Ok(())
            } else {
                Err(CodecError::InvalidBitField { mask, shift: 0 })
            }
        }
        CodecSpec::BitField {
            mask,
            shift,
            min,
            max,
        } => validate_bit_field(mask, shift, min, max),
        CodecSpec::FixedString { len, .. } | CodecSpec::Bytes { len } => {
            if len == 0 {
                Err(CodecError::InvalidEncodedLength { len })
            } else {
                Ok(())
            }
        }
        CodecSpec::Unsigned {
            width, min, max, ..
        } => {
            let storage = match IntegerWidth::new(width) {
                Ok(storage) => storage,
                Err(error) => return Err(error),
            };
            if let Err(error) = validate_unsigned_range(min, max) {
                return Err(error);
            }
            if max > storage.unsigned_max() {
                Err(CodecError::DomainExceedsWidth { width })
            } else {
                Ok(())
            }
        }
        CodecSpec::Signed {
            width, min, max, ..
        } => {
            let storage = match IntegerWidth::new(width) {
                Ok(storage) => storage,
                Err(error) => return Err(error),
            };
            if min > max {
                return Err(CodecError::InvalidSignedRange { min, max });
            }
            let (storage_min, storage_max) = storage.signed_bounds();
            if min < storage_min || max > storage_max {
                Err(CodecError::DomainExceedsWidth { width })
            } else {
                Ok(())
            }
        }
    }
}

const fn masked_byte(mask: u8, value: u8) -> MaskedByte {
    MaskedByte {
        offset: 0,
        mask,
        value,
    }
}

fn full_bytes(bytes: impl Iterator<Item = u8>) -> Vec<MaskedByte> {
    bytes
        .enumerate()
        .map(|(offset, value)| MaskedByte {
            offset,
            mask: u8::MAX,
            value,
        })
        .collect()
}

const fn validate_length(actual: usize, expected: usize) -> Result<(), CodecError> {
    if actual == expected {
        Ok(())
    } else {
        Err(CodecError::ByteLength { actual, expected })
    }
}

const fn validate_unsigned_range(min: u64, max: u64) -> Result<(), CodecError> {
    if min <= max {
        Ok(())
    } else {
        Err(CodecError::InvalidUnsignedRange { min, max })
    }
}

const fn validate_unsigned(value: u64, min: u64, max: u64) -> Result<(), CodecError> {
    if value < min || value > max {
        Err(CodecError::UnsignedOutOfRange { value, min, max })
    } else {
        Ok(())
    }
}

const fn validate_signed(value: i64, min: i64, max: i64) -> Result<(), CodecError> {
    if value < min || value > max {
        Err(CodecError::SignedOutOfRange { value, min, max })
    } else {
        Ok(())
    }
}

fn bounded_byte(
    value: u64,
    min: u8,
    max: u8,
    storage_max: u8,
    domain: ValueDomain,
) -> Result<u8, CodecError> {
    let (min, max) = match domain {
        ValueDomain::Stored => (0, u64::from(storage_max)),
        ValueDomain::Writable => (u64::from(min), u64::from(max)),
    };
    validate_unsigned(value, min, max)?;
    u8::try_from(value).map_err(|_| CodecError::UnsignedOutOfRange { value, min, max })
}

const fn validate_bit_field(mask: u8, shift: u8, min: u8, max: u8) -> Result<(), CodecError> {
    let shifted = if shift < 8 { mask >> shift } else { 0 };
    let lower = if shift == 0 || shift >= 8 {
        0
    } else {
        u8::MAX >> (8 - shift)
    };
    if mask == 0
        || shift >= 8
        || mask & lower != 0
        || shifted & shifted.wrapping_add(1) != 0
        || min > max
        || max > shifted
    {
        Err(CodecError::InvalidBitField { mask, shift })
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
struct IntegerWidth(u8);

impl IntegerWidth {
    const fn new(width: u8) -> Result<Self, CodecError> {
        if width == 0 || width > 8 {
            Err(CodecError::InvalidIntegerWidth { width })
        } else {
            Ok(Self(width))
        }
    }

    const fn unsigned_max(self) -> u64 {
        if self.0 == 8 {
            u64::MAX
        } else {
            (1_u64 << (self.0 as u32 * 8)) - 1
        }
    }

    const fn signed_bounds(self) -> (i64, i64) {
        if self.0 == 8 {
            (i64::MIN, i64::MAX)
        } else {
            let half = 1_i64 << (self.0 as u32 * 8 - 1);
            (-half, half - 1)
        }
    }
}

fn decode_unsigned(bytes: &[u8], endian: Endian) -> u64 {
    match endian {
        Endian::Little => bytes
            .iter()
            .rev()
            .fold(0_u64, |value, &byte| (value << 8) | u64::from(byte)),
        Endian::Big => bytes
            .iter()
            .fold(0_u64, |value, &byte| (value << 8) | u64::from(byte)),
    }
}

fn decode_signed(bytes: &[u8], width: IntegerWidth, endian: Endian) -> i64 {
    let raw = decode_unsigned(bytes, endian);
    let bits = u32::from(width.0) * 8;
    let extended = if bits < 64 && raw & (1_u64 << (bits - 1)) != 0 {
        raw | (u64::MAX << bits)
    } else {
        raw
    };
    i64::from_ne_bytes(extended.to_ne_bytes())
}

fn encode_integer(raw: u64, width: IntegerWidth, endian: Endian) -> Vec<MaskedByte> {
    let bytes = raw.to_le_bytes().into_iter().take(usize::from(width.0));
    match endian {
        Endian::Little => full_bytes(bytes),
        Endian::Big => full_bytes(bytes.rev()),
    }
}

fn semantic_text(bytes: &[u8], padding: u8, policy: TextPolicy) -> Result<&[u8], CodecError> {
    let end = match policy {
        TextPolicy::FirstTerminator => bytes
            .iter()
            .position(|&byte| byte == 0 || byte == padding)
            .unwrap_or(bytes.len()),
        TextPolicy::ExactPadding if padding == 0 => {
            let Some(terminator_offset) = bytes.iter().position(|&byte| byte == 0) else {
                return Ok(bytes);
            };
            if let Some((offset, &value)) = bytes
                .iter()
                .enumerate()
                .skip(terminator_offset + 1)
                .find(|(_, value)| **value != 0)
            {
                return Err(CodecError::FixedStringDataAfterNul {
                    terminator_offset,
                    offset,
                    value,
                });
            }
            terminator_offset
        }
        TextPolicy::ExactPadding => bytes
            .iter()
            .rposition(|&byte| byte != padding)
            .map_or(0, |offset| offset + 1),
    };
    bytes.get(..end).ok_or(CodecError::ByteLength {
        actual: bytes.len(),
        expected: end,
    })
}

fn validate_text_encoding(bytes: &[u8], encoding: StringEncoding) -> Result<(), CodecError> {
    if encoding == StringEncoding::MemoryMap
        && let Some((offset, &value)) = bytes
            .iter()
            .enumerate()
            .find(|(_, value)| !(b' '..=b'~').contains(value))
    {
        return Err(CodecError::InvalidMemoryMapTextByte { offset, value });
    }
    Ok(())
}

fn encode_text(
    value: &str,
    len: usize,
    encoding: StringEncoding,
    padding: u8,
    policy: TextPolicy,
) -> Result<Vec<MaskedByte>, CodecError> {
    let bytes = value.as_bytes();
    if bytes.len() > len {
        return Err(CodecError::TextTooLong {
            actual: bytes.len(),
            max: len,
        });
    }
    match policy {
        TextPolicy::FirstTerminator => {
            if let Some((offset, &value)) = bytes
                .iter()
                .enumerate()
                .find(|(_, value)| **value == 0 || **value == padding)
            {
                return Err(CodecError::TextTerminator {
                    offset,
                    value,
                    padding,
                });
            }
        }
        TextPolicy::ExactPadding if padding == 0 => {
            if let Some(offset) = bytes.iter().position(|&byte| byte == 0) {
                return Err(CodecError::TextContainsNul { offset });
            }
        }
        TextPolicy::ExactPadding => {
            if let Some((offset, &last)) = bytes.iter().enumerate().next_back()
                && last == padding
            {
                return Err(CodecError::TextEndsWithPadding { offset, padding });
            }
        }
    }
    validate_text_encoding(bytes, encoding)?;
    Ok(full_bytes((0..len).map(|offset| {
        bytes.get(offset).copied().unwrap_or(padding)
    })))
}
