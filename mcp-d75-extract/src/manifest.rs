//! The manifest: its types, which are also its JSON.
//!
//! The order of the fields of a struct is the order of the keys. A field that
//! is `None` is left out, but `name` and `index_expression` are written as
//! `null`.

use serde::{Deserialize, Serialize};

use crate::address::{Address, Term};
use crate::error::{ExtractError, Result};
use crate::{
    LanguageEncoding, RadioModel, RawEncoding, RecordLayout, SourceKind, TextEncoding,
    TransformKind, ValueType,
};

/// Version of the JSON format. A manifest with another one is refused.
pub const SCHEMA_VERSION: u64 = 4;

/// Reads and writes a list of pairs as a JSON object, in the order of the list.
pub(crate) mod ordered {
    use std::fmt;
    use std::marker::PhantomData;

    use serde::de::{MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// Write the pairs as a JSON object.
    pub(crate) fn serialize<S, V>(entries: &[(String, V)], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        V: Serialize,
    {
        let mut map = serializer.serialize_map(Some(entries.len()))?;
        for (key, value) in entries {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }

    struct EntriesVisitor<V>(PhantomData<V>);

    impl<'de, V: Deserialize<'de>> Visitor<'de> for EntriesVisitor<V> {
        type Value = Vec<(String, V)>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON object")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Self::Value, M::Error> {
            let mut entries = Vec::with_capacity(access.size_hint().unwrap_or(0));
            while let Some((key, value)) = access.next_entry::<String, V>()? {
                entries.push((key, value));
            }
            Ok(entries)
        }
    }

    /// Read the pairs in the order of the text.
    pub(crate) fn deserialize<'de, D, V>(deserializer: D) -> Result<Vec<(String, V)>, D::Error>
    where
        D: Deserializer<'de>,
        V: Deserialize<'de>,
    {
        deserializer.deserialize_map(EntriesVisitor(PhantomData))
    }
}

/// What a write of the program is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A setting: the value comes from a public property.
    Field,
    /// A value from a private field, which is not a setting.
    Internal,
    /// A fixed value.
    Constant,
    /// A range that is filled with `0xFF`.
    Clear,
}

impl Role {
    /// Return the name in the JSON.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Field => "field",
            Self::Internal => "internal",
            Self::Constant => "constant",
            Self::Clear => "clear",
        }
    }
}

/// How a value stands in the memory image. The JSON names the variant in
/// `kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Codec {
    /// A number in one byte.
    Byte {
        /// Type of the value in the program, if known.
        #[serde(skip_serializing_if = "Option::is_none")]
        csharp_type: Option<String>,
        /// Kind of the value.
        value_type: ValueType,
        /// The fixed value as the program writes it, for a constant.
        #[serde(skip_serializing_if = "Option::is_none")]
        value_expression: Option<String>,
        /// Name of the [`EnumCatalog`] with the options, for an enum.
        #[serde(skip_serializing_if = "Option::is_none")]
        enum_type: Option<String>,
    },
    /// One byte that is `0` or `1`.
    Bool {
        /// Type of the value in the program, if known.
        #[serde(skip_serializing_if = "Option::is_none")]
        csharp_type: Option<String>,
        /// Kind of the value.
        value_type: ValueType,
        /// The fixed value as the program writes it, for a constant.
        #[serde(skip_serializing_if = "Option::is_none")]
        value_expression: Option<String>,
    },
    /// A sequence of bytes.
    RawBytes {
        /// Type of the value in the program, if known.
        #[serde(skip_serializing_if = "Option::is_none")]
        csharp_type: Option<String>,
        /// Kind of the value.
        value_type: ValueType,
        /// Number of bytes. A [`Manifest`] always has it.
        #[serde(skip_serializing_if = "Option::is_none")]
        length: Option<u64>,
        /// What the bytes mean, if known.
        #[serde(skip_serializing_if = "Option::is_none")]
        encoding: Option<RawEncoding>,
        /// The fixed value as the program writes it, for a constant.
        #[serde(skip_serializing_if = "Option::is_none")]
        value_expression: Option<String>,
    },
    /// Some bits of one byte.
    BitField {
        /// Lowest bit, from 0.
        bit: u64,
        /// Number of bits. The highest one is at most bit 7.
        width: u64,
        /// Type of the value in the program, if known.
        #[serde(skip_serializing_if = "Option::is_none")]
        csharp_type: Option<String>,
        /// Kind of the value.
        value_type: ValueType,
        /// The fixed value as the program writes it, for a constant.
        #[serde(skip_serializing_if = "Option::is_none")]
        value_expression: Option<String>,
        /// Name of the [`EnumCatalog`] with the options, for an enum.
        #[serde(skip_serializing_if = "Option::is_none")]
        enum_type: Option<String>,
    },
    /// An integer without a sign, lowest byte first. An `int` of the program that
    /// takes fewer than four bytes is one, too.
    UnsignedLe {
        /// Number of bytes, 1 to 8.
        width: u64,
        /// Type of the value in the program.
        csharp_type: String,
        /// Kind of the value.
        value_type: ValueType,
        /// Name of the [`EnumCatalog`] with the options, for an enum.
        #[serde(skip_serializing_if = "Option::is_none")]
        enum_type: Option<String>,
    },
    /// An integer with a sign, lowest byte first.
    SignedLe {
        /// Number of bytes, 1 to 8.
        width: u64,
        /// Type of the value in the program.
        csharp_type: String,
        /// Kind of the value.
        value_type: ValueType,
        /// Name of the [`EnumCatalog`] with the options, for an enum.
        #[serde(skip_serializing_if = "Option::is_none")]
        enum_type: Option<String>,
    },
    /// A text in a fixed number of bytes.
    FixedString {
        /// Character set.
        encoding: TextEncoding,
        /// Number of bytes.
        length: u64,
        /// Byte that fills the space after the text.
        padding: u64,
        /// Type of the value in the program.
        csharp_type: String,
        /// Kind of the value.
        value_type: ValueType,
    },
    /// A range in which every byte gets the same value.
    ClearRange {
        /// Number of bytes.
        length: u64,
        /// The value.
        fill: u64,
    },
}

impl Codec {
    /// Return the name of the variant in the JSON, such as `bit_field`.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Byte { .. } => "byte",
            Self::Bool { .. } => "bool",
            Self::RawBytes { .. } => "raw_bytes",
            Self::BitField { .. } => "bit_field",
            Self::UnsignedLe { .. } => "unsigned_le",
            Self::SignedLe { .. } => "signed_le",
            Self::FixedString { .. } => "fixed_string",
            Self::ClearRange { .. } => "clear_range",
        }
    }

    /// Return the kind of the value, or `None` for a cleared range.
    #[must_use]
    pub const fn value_type(&self) -> Option<ValueType> {
        match self {
            Self::Byte { value_type, .. }
            | Self::Bool { value_type, .. }
            | Self::RawBytes { value_type, .. }
            | Self::BitField { value_type, .. }
            | Self::UnsignedLe { value_type, .. }
            | Self::SignedLe { value_type, .. }
            | Self::FixedString { value_type, .. } => Some(*value_type),
            Self::ClearRange { .. } => None,
        }
    }

    /// Return the type of the value in the program, if known.
    #[must_use]
    pub fn csharp_type(&self) -> Option<&str> {
        match self {
            Self::Byte { csharp_type, .. }
            | Self::Bool { csharp_type, .. }
            | Self::RawBytes { csharp_type, .. }
            | Self::BitField { csharp_type, .. } => csharp_type.as_deref(),
            Self::UnsignedLe { csharp_type, .. }
            | Self::SignedLe { csharp_type, .. }
            | Self::FixedString { csharp_type, .. } => Some(csharp_type),
            Self::ClearRange { .. } => None,
        }
    }

    /// Return the name of the [`EnumCatalog`] with the options, for an enum.
    #[must_use]
    pub fn enum_type(&self) -> Option<&str> {
        match self {
            Self::Byte { enum_type, .. }
            | Self::BitField { enum_type, .. }
            | Self::UnsignedLe { enum_type, .. }
            | Self::SignedLe { enum_type, .. } => enum_type.as_deref(),
            _ => None,
        }
    }

    /// Return the number of bytes in the image. Every codec of a [`Manifest`] has
    /// one.
    #[must_use]
    pub const fn encoded_length(&self) -> Option<u64> {
        match self {
            Self::Byte { .. } | Self::Bool { .. } | Self::BitField { .. } => Some(1),
            Self::UnsignedLe { width, .. } | Self::SignedLe { width, .. } => Some(*width),
            Self::FixedString { length, .. } | Self::ClearRange { length, .. } => Some(*length),
            Self::RawBytes { length, .. } => *length,
        }
    }
}

/// The values that a field accepts: the stored numbers, not those on the
/// screen.
///
/// `provenance` says where the limits come from:
///
/// | Text | Source |
/// | --- | --- |
/// | `ui_numeric` | an input field for numbers in the program |
/// | `ui_numeric_scaled` | the same, but the screen shows the number in another scale |
/// | `ui_numeric_scaled_with_off` | the same, and 0 means off |
/// | `ui_choices` | a list in the program |
/// | `model_validation` | a check in the program |
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Domain {
    /// All numbers from `min` to `max` that are `step` apart.
    Range {
        /// Smallest number.
        min: i64,
        /// Largest number.
        max: i64,
        /// Distance between two numbers.
        step: u64,
        /// Where the limits come from.
        provenance: String,
    },
    /// These numbers only.
    Choices {
        /// The numbers, in rising order.
        allowed_values: Vec<i64>,
        /// Where the numbers come from.
        provenance: String,
    },
}

/// How to calculate the stored number of a field from the number that people
/// use.
///
/// The stored number is `value * numerator / denominator`, rounded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageTransform {
    /// Kind of the calculation.
    pub kind: TransformKind,
    /// Unit of the number that people use, such as `seconds`.
    pub input_unit: String,
    /// Formula for storing, as text for people.
    pub encode: String,
    /// Formula for reading, as text for people.
    pub decode: String,
    /// Factor.
    pub numerator: i64,
    /// Divisor.
    pub denominator: i64,
}

/// One write of a menu into the memory image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    /// Position in the writes of the menu, from 0.
    pub sequence: u64,
    /// What the write is for.
    pub role: Role,
    /// Name of the setting or of the private field; `null` in the JSON for a
    /// constant and for a clear.
    pub name: Option<String>,
    /// Class of the program that has the write.
    pub writer_class: String,
    /// Address for index 0 of every dimension, the same as `address.base`.
    pub offset: u64,
    /// `offset` as text, see [`offset_hex`].
    pub offset_hex: String,
    /// Address in the image.
    pub address: Address,
    /// How the value stands there.
    pub codec: Codec,
    /// Accepted values, if they are known and not those of an enum.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<Domain>,
    /// Set for large data, such as a picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<crate::FieldCategory>,
    /// `false` if a program must not write the field; not set for all others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writable: Option<bool>,
    /// Why it must not. Always there with `writable: false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_writable_reason: Option<String>,
}

/// A call of the writer of one menu to the writer of another class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NestedSerializer {
    /// The object as the program writes it, such as `this.m_a` or
    /// `ObjectList[num6]`.
    pub target: String,
    /// Name of the called method.
    pub method: String,
    /// The index that the call passes on, or `null`.
    pub index_expression: Option<String>,
}

/// Where the records of a list begin.
///
/// Record `n` begins at `base + n * stride`, or at the address that `overrides`
/// has for `n`. The offset of each of the `terms` is added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OffsetLayout {
    /// Which of the parts are used.
    pub kind: RecordLayout,
    /// Address of record 0, for index 0 of every dimension.
    pub base: u64,
    /// Bytes from one record to the next. Not there for [`RecordLayout::Fixed`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stride: Option<u64>,
    /// Records that begin somewhere else: index as decimal text, and address.
    #[serde(default, with = "ordered", skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<(String, u64)>,
    /// The dimensions that move the whole list.
    pub terms: Vec<Term>,
}

/// One write of each record of a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordField {
    /// Position in the writes of the record, from 0.
    pub sequence: u64,
    /// What the write is for.
    pub role: Role,
    /// Name of the field, or `null` for a constant.
    pub name: Option<String>,
    /// Bytes from the start of the record.
    pub relative_offset: u64,
    /// How the value stands there.
    pub codec: Codec,
    /// Other public names of the value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
    /// Calculation of the stored number, if it is not the number that people use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage_transform: Option<StorageTransform>,
    /// Accepted values, if they are known and not those of an enum.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<Domain>,
    /// `false` if a program must not write the field; not set for all others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writable: Option<bool>,
    /// Why it must not. Always there with `writable: false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_writable_reason: Option<String>,
}

/// A field of one record, with its own address and its full name.
///
/// The other parts are those of the [`RecordField`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpandedField {
    /// Index of the record, from 0.
    pub record_index: u64,
    /// Name with the list and the index, such as `StatusTextList[4].StatusText`.
    pub name: String,
    /// Class of the record.
    pub writer_class: String,
    /// Address for index 0 of every dimension, the same as `address.base`.
    pub offset: u64,
    /// `offset` as text, see [`offset_hex`].
    pub offset_hex: String,
    /// Address in the image.
    pub address: Address,
    /// How the value stands there.
    pub codec: Codec,
    /// Other public names of the value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
    /// Calculation of the stored number, if it is not the number that people use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage_transform: Option<StorageTransform>,
    /// Accepted values, if they are known and not those of an enum.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<Domain>,
    /// `false` if a program must not write the field; not set for all others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writable: Option<bool>,
    /// Why it must not. Always there with `writable: false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_writable_reason: Option<String>,
}

/// A list of the same settings, such as the five status texts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Name of the list, such as `StatusTextList`.
    pub name: String,
    /// Class of a record in the program.
    pub source_class: String,
    /// File of this class, from the directory of the project.
    pub source_file: String,
    /// Its method that writes a record, with the parameters.
    pub write_method: String,
    /// Line in which the body of this method begins.
    pub write_method_line: u64,
    /// Number of records.
    pub count: u64,
    /// Where the records begin.
    pub offset_layout: OffsetLayout,
    /// Address of each record, calculated from `offset_layout` for index 0 of every
    /// dimension.
    pub record_base_offsets: Vec<u64>,
    /// Number of `fields`.
    pub operation_count_per_record: u64,
    /// Number of `fields` with [`Role::Field`].
    pub field_count_per_record: u64,
    /// The writes of one record.
    pub fields: Vec<RecordField>,
    /// The settings of all records: record 0 first, each in the order of `fields`.
    pub expanded_fields: Vec<ExpandedField>,
}

/// Data that the program writes without a public name for any part of it.
///
/// A manifest says where the data begins, and nothing about its content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateRecord {
    /// Name for this data with its address, such as `private_pair_848`.
    pub name: String,
    /// Class of the program that writes it.
    pub source_class: String,
    /// How often the writer of the menu calls this class.
    pub call_count: u64,
    /// Number of records.
    pub count: u64,
    /// Where the records begin.
    pub offset_layout: OffsetLayout,
    /// Why its parts are not in the manifest.
    pub unsupported_public_reason: String,
}

/// A list with its fields, or private data. In the JSON, the keys make the
/// difference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RecordEntry {
    /// A list.
    Extracted(Record),
    /// Private data.
    Unsupported(PrivateRecord),
}

/// One choice of a setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumOption {
    /// Stored number.
    pub value: i64,
    /// Name in the enum of the program, often one letter.
    pub member: String,
    /// Key of the label in the language file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_key: Option<String>,
    /// Text on the screen, in the language of the language file. Without such a
    /// file, only choices that are numbers have one, and the few that
    /// [`ModelSpec::choice_labels`](crate::ModelSpec::choice_labels) knows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// All choices of a setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumCatalog {
    /// Name with its class, such as `m9.a`. [`Codec::enum_type`] refers to it.
    pub name: String,
    /// Name without the class.
    pub csharp_name: String,
    /// Integer type of the enum in the program, such as `byte`.
    pub underlying_type: String,
    /// The choices, in the order of the program.
    pub options: Vec<EnumOption>,
}

/// The settings of one menu, and the class of the program that writes them.
///
/// The TM-D750 keeps most settings once for each Programmable Memory. For
/// these, the menu has a second class, the detail class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Menu {
    /// Short name: `radio`, `gps`, `aprs` or `dv`, for the TM-D750 also `ipnet` and
    /// `pm`.
    pub menu: String,
    /// Name in the program, such as `RadioMenuData`.
    pub public_name: String,
    /// Class that writes the menu.
    pub csharp_class: String,
    /// File of this class, from the directory of the project.
    pub source_file: String,
    /// Its method that writes, with the parameter, such as `a0(m6 A_0)`.
    pub write_method: String,
    /// Line in which the body of this method begins.
    pub write_method_line: u64,
    /// The detail class, if the menu has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail_class: Option<String>,
    /// Its method that writes, with the parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail_write_method: Option<String>,
    /// Line in which the body of this method begins.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail_write_method_line: Option<u64>,
    /// Number of `operations`.
    pub operation_count: u64,
    /// Number of `operations` with [`Role::Field`].
    pub field_count: u64,
    /// The single writes, first those of the class and then those of the detail
    /// class.
    pub operations: Vec<Operation>,
    /// The calls that write lists, private data and the detail class.
    pub nested_serializers: Vec<NestedSerializer>,
    /// The lists, and then the private data.
    pub repeated_records: Vec<RecordEntry>,
    /// The enums that the settings of this menu use, by name.
    pub enum_types: Vec<EnumCatalog>,
}

/// The radio and its programming software.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// The radio.
    pub radio: RadioModel,
    /// Name of the radio, such as `TH-D75`.
    pub product: String,
    /// Name of the software, which its file must have, too (`AssemblyProduct`).
    pub mcp_product: String,
    /// Size of the memory image in bytes.
    pub image_length: u64,
}

/// The versions that a manifest is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    /// Version of the software, as given to
    /// [`BuildOptions::new`](crate::BuildOptions::new).
    pub mcp_version: String,
    /// Version that its file has (`AssemblyVersion`).
    pub assembly_version: String,
    /// Firmware of the radio, as given to
    /// [`BuildOptions::new`](crate::BuildOptions::new).
    pub firmware_target: String,
}

/// A property through which a class of the program gets the offset of an index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchor {
    /// Name of the property.
    pub property: String,
    /// Bytes from one index to the next.
    pub stride: u64,
}

/// An index on which addresses depend.
///
/// The TM-D750 has one, `pm_slot`: six slots, which are 8,192 bytes apart, or
/// 256,000 for the picture that the radio shows when it starts. The TH-D75 has
/// none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dimension {
    /// Name of the index. [`Term::dimension`] refers to it.
    pub name: String,
    /// How many indices there are; the first one is 0.
    pub count: u64,
    /// The properties, each with its own distance.
    pub anchors: Vec<Anchor>,
}

/// A method of the program that writes a menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteMethodRef {
    /// Name of the class.
    pub class: String,
    /// Name of the method.
    pub method: String,
    /// Line in which its body begins.
    pub line: u64,
}

/// The language file that the labels come from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageFileInfo {
    /// Name without the directory.
    pub file_name: String,
    /// SHA-256 of the file.
    pub sha256: String,
    /// Its character set.
    pub encoding: LanguageEncoding,
}

/// What was read, and which parts of the program were found.
///
/// The program is obfuscated: the names of its classes and methods are other
/// ones in each version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceInfo {
    /// Kind of the input.
    pub kind: SourceKind,
    /// SHA-256 of all C# files with their names, in sorted order and with LF as the
    /// line break.
    pub normalized_source_sha256: String,
    /// For each menu, the class that writes it.
    #[serde(with = "ordered")]
    pub serializer_classes: Vec<(String, String)>,
    /// Class whose methods put a value into the memory image.
    pub writer_class: String,
    /// Class that has the labels.
    pub resource_class: String,
    /// For each menu, the method that writes it.
    #[serde(with = "ordered")]
    pub write_methods: Vec<(String, WriteMethodRef)>,
    /// For each menu that has one, the detail class.
    #[serde(with = "ordered")]
    pub detail_classes: Vec<(String, String)>,
    /// The language file, if there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_file: Option<LanguageFileInfo>,
}

/// Counts over all menus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    /// Menus.
    pub menu_count: u64,
    /// Single writes.
    pub operation_count: u64,
    /// Single writes with [`Role::Field`].
    pub field_count: u64,
    /// Settings in lists, in all records together.
    pub expanded_record_field_count: u64,
    /// The sum of the two numbers before.
    pub total_public_field_count: u64,
    /// Those of them without `writable: false`, which
    /// [`rust_text`](crate::rust_text) returns.
    pub writable_registry_field_count: u64,
    /// Single writes with [`Role::Constant`].
    pub constant_operation_count: u64,
    /// Single writes with [`Role::Internal`].
    pub internal_operation_count: u64,
    /// Single writes with [`Role::Clear`].
    pub clear_operation_count: u64,
    /// Calls in [`Menu::nested_serializers`].
    pub nested_serializer_call_count: u64,
    /// Lists.
    pub repeated_record_type_count: u64,
    /// Entries for private data.
    pub unsupported_public_record_type_count: u64,
    /// Enums.
    pub enum_type_count: u64,
    /// Their options.
    pub enum_option_count: u64,
    /// Options with a label.
    pub labeled_enum_option_count: u64,
    /// Options with a key of the language file.
    pub resource_enum_option_count: u64,
    /// Enums that the lists on the screens of the program show. The manifest does
    /// not have all of them, so [`ManifestCandidate::validate`] cannot check this
    /// number.
    pub combo_enum_type_count: u64,
    /// Options of these enums. This number cannot be checked either.
    pub combo_option_mapping_count: u64,
    /// Dimensions.
    pub dimension_count: u64,
    /// Those of `writable_registry_field_count` whose address depends on a
    /// dimension.
    pub slot_relative_field_count: u64,
}

/// The content of a manifest before it is checked. All fields can be changed,
/// and [`validate`](Self::validate) makes a [`Manifest`] of it.
///
/// ```
/// use mcp_d75_extract::Manifest;
///
/// # let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../thd75/data/mcp_d75_menu_schema.json");
/// let manifest = Manifest::from_json(&std::fs::read_to_string(path)?)?;
/// let mut candidate = manifest.into_candidate();
/// candidate.release.firmware_target = "1.10".to_owned();
/// assert_eq!(candidate.validate()?.release().firmware_target, "1.10");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestCandidate {
    /// [`SCHEMA_VERSION`].
    pub schema_version: u64,
    /// Name of this crate.
    pub generator: String,
    /// The radio.
    pub model: ModelInfo,
    /// The versions.
    pub release: ReleaseInfo,
    /// The indices on which addresses depend; none for the TH-D75.
    pub dimensions: Vec<Dimension>,
    /// What was read.
    pub source: SourceInfo,
    /// Counts.
    pub summary: Summary,
    /// The menus, in the order of the [`ModelSpec`](crate::ModelSpec).
    pub menus: Vec<Menu>,
}

/// The memory layout of a radio, checked.
///
/// ```
/// use mcp_d75_extract::Manifest;
///
/// # let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../thd75/data/mcp_d75_menu_schema.json");
/// let manifest = Manifest::from_json(&std::fs::read_to_string(path)?)?;
/// let beep = manifest
///     .menus()
///     .iter()
///     .flat_map(|menu| &menu.operations)
///     .find(|write| write.name.as_deref() == Some("Beep"))
///     .ok_or("no such setting")?;
/// assert_eq!(beep.offset_hex, "0x1071");
/// assert_eq!(beep.codec.kind(), "bool");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// However it was created, also with Serde, this is true:
///
/// - Names, image size, dimensions and menus are those of the
///   [`ModelSpec`](crate::ModelSpec) of the radio.
/// - The classes in [`SourceInfo`] are those of the menus.
/// - Every address, with every index, lies in the image.
/// - Every codec fits the kind, the options and the accepted values of its
///   field.
/// - The settings of every record follow from their list.
/// - The counts are right, except the two that [`Summary`] names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ManifestCandidate")]
pub struct Manifest {
    pub(crate) schema_version: u64,
    pub(crate) generator: String,
    pub(crate) model: ModelInfo,
    pub(crate) release: ReleaseInfo,
    pub(crate) dimensions: Vec<Dimension>,
    pub(crate) source: SourceInfo,
    pub(crate) summary: Summary,
    pub(crate) menus: Vec<Menu>,
}

impl ManifestCandidate {
    /// Check the content. Nothing is corrected.
    ///
    /// # Errors
    ///
    /// Returns [`ExtractError::InvalidInput`] for the first part that does not fit.
    /// A wrong layout of a list can also be [`ExtractError::UnsupportedLayout`] or
    /// [`ExtractError::Source`].
    pub fn validate(self) -> Result<Manifest> {
        self.try_into()
    }
}

impl TryFrom<ManifestCandidate> for Manifest {
    type Error = ExtractError;

    fn try_from(candidate: ManifestCandidate) -> Result<Self> {
        crate::validation::manifest(&candidate)?;
        Ok(Self {
            schema_version: candidate.schema_version,
            generator: candidate.generator,
            model: candidate.model,
            release: candidate.release,
            dimensions: candidate.dimensions,
            source: candidate.source,
            summary: candidate.summary,
            menus: candidate.menus,
        })
    }
}

impl Manifest {
    /// Read the JSON of a manifest and check it. Keys that are not known are
    /// ignored.
    ///
    /// # Errors
    ///
    /// Returns [`ExtractError::Json`] with line and column if the text is not the
    /// JSON of a manifest, and otherwise the errors of
    /// [`ManifestCandidate::validate`].
    pub fn from_json(text: &str) -> Result<Self> {
        let candidate: ManifestCandidate =
            serde_json::from_str(text).map_err(|source| ExtractError::Json {
                operation: "parse",
                source,
            })?;
        candidate.validate()
    }

    /// Return the JSON, indented and with a line break at the end. The same
    /// manifest always gives the same text.
    ///
    /// # Errors
    ///
    /// Returns [`ExtractError::Json`] if the text cannot be made.
    pub fn to_json(&self) -> Result<String> {
        json_text(self)
    }

    /// Return a copy that can be changed.
    #[must_use]
    pub fn to_candidate(&self) -> ManifestCandidate {
        self.clone().into_candidate()
    }

    /// Return the content for changes, without a copy.
    #[must_use]
    pub fn into_candidate(self) -> ManifestCandidate {
        ManifestCandidate {
            schema_version: self.schema_version,
            generator: self.generator,
            model: self.model,
            release: self.release,
            dimensions: self.dimensions,
            source: self.source,
            summary: self.summary,
            menus: self.menus,
        }
    }

    /// Return the version of the JSON format.
    #[must_use]
    pub const fn schema_version(&self) -> u64 {
        self.schema_version
    }

    /// Return the name of the crate that made it.
    #[must_use]
    pub fn generator(&self) -> &str {
        &self.generator
    }

    /// Return the radio.
    #[must_use]
    pub const fn model(&self) -> &ModelInfo {
        &self.model
    }

    /// Return the versions.
    #[must_use]
    pub const fn release(&self) -> &ReleaseInfo {
        &self.release
    }

    /// Return the indices on which addresses depend; none for the TH-D75.
    #[must_use]
    pub fn dimensions(&self) -> &[Dimension] {
        &self.dimensions
    }

    /// Return what was read.
    #[must_use]
    pub const fn source(&self) -> &SourceInfo {
        &self.source
    }

    /// Return the counts.
    #[must_use]
    pub const fn summary(&self) -> &Summary {
        &self.summary
    }

    /// Return the menus, in the order of the [`ModelSpec`](crate::ModelSpec).
    #[must_use]
    pub fn menus(&self) -> &[Menu] {
        &self.menus
    }
}

impl std::str::FromStr for Manifest {
    type Err = ExtractError;
    fn from_str(text: &str) -> Result<Self> {
        Self::from_json(text)
    }
}

/// Return an address as `0x` and at least four upper-case digits.
///
/// ```
/// assert_eq!(mcp_d75_extract::offset_hex(4_096), "0x1000");
/// assert_eq!(mcp_d75_extract::offset_hex(10), "0x000A");
/// ```
#[must_use]
pub fn offset_hex(offset: u64) -> String {
    format!("0x{offset:04X}")
}

/// Write the manifest as indented JSON with a line break at the end.
fn json_text(manifest: &Manifest) -> Result<String> {
    let rendered = serde_json::to_string_pretty(manifest).map_err(|source| ExtractError::Json {
        operation: "serialize",
        source,
    })?;
    Ok(format!("{rendered}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn codec_keys_follow_v3_order() -> TestResult {
        let codec = Codec::FixedString {
            encoding: TextEncoding::Utf8,
            length: 3,
            padding: 0,
            csharp_type: "string".to_owned(),
            value_type: ValueType::String,
        };
        assert_eq!(
            serde_json::to_string(&codec)?,
            r#"{"kind":"fixed_string","encoding":"utf8","length":3,"padding":0,"csharp_type":"string","value_type":"string"}"#
        );
        let constant = Codec::Byte {
            csharp_type: None,
            value_type: ValueType::Constant,
            value_expression: Some("(byte)0".to_owned()),
            enum_type: None,
        };
        assert_eq!(
            serde_json::to_string(&constant)?,
            r#"{"kind":"byte","value_type":"constant","value_expression":"(byte)0"}"#
        );
        Ok(())
    }

    #[test]
    fn operation_serializes_null_name_and_skips_absent_extras() -> TestResult {
        let operation = Operation {
            sequence: 0,
            role: Role::Clear,
            name: None,
            writer_class: "m9".to_owned(),
            offset: 327_680,
            offset_hex: offset_hex(327_680),
            address: Address::absolute(327_680),
            codec: Codec::ClearRange {
                length: 86_400,
                fill: 255,
            },
            domain: None,
            category: None,
            writable: None,
            not_writable_reason: None,
        };
        assert_eq!(
            serde_json::to_string(&operation)?,
            r#"{"sequence":0,"role":"clear","name":null,"writer_class":"m9","offset":327680,"offset_hex":"0x50000","address":{"base":327680,"terms":[]},"codec":{"kind":"clear_range","length":86400,"fill":255}}"#
        );
        Ok(())
    }

    #[test]
    fn ordered_maps_round_trip_in_document_order() -> TestResult {
        let source = SourceInfo {
            kind: SourceKind::IlspyCsharpProject,
            normalized_source_sha256: "00".to_owned(),
            serializer_classes: vec![
                ("radio".to_owned(), "m9".to_owned()),
                ("gps".to_owned(), "m1".to_owned()),
                ("aprs".to_owned(), "l4".to_owned()),
            ],
            writer_class: "m6".to_owned(),
            resource_class: "kb".to_owned(),
            write_methods: Vec::new(),
            detail_classes: Vec::new(),
            language_file: None,
        };
        let text = serde_json::to_string(&source)?;
        assert!(
            text.contains(r#""serializer_classes":{"radio":"m9","gps":"m1","aprs":"l4"}"#),
            "ordered map must keep roster order: {text}"
        );
        let parsed: SourceInfo = serde_json::from_str(&text)?;
        assert_eq!(parsed, source);
        Ok(())
    }

    #[test]
    fn record_entries_deserialize_by_shape() -> TestResult {
        let private = r#"{"name":"private_blob_880","source_class":"m9.a5","call_count":1,"count":1,"offset_layout":{"kind":"fixed","base":880,"terms":[]},"unsupported_public_reason":"private"}"#;
        let entry: RecordEntry = serde_json::from_str(private)?;
        assert!(
            matches!(entry, RecordEntry::Unsupported(_)),
            "expected a private record, got {entry:?}"
        );
        Ok(())
    }

    #[test]
    fn offset_hex_pads_to_four_digits() {
        assert_eq!(offset_hex(4), "0x0004");
        assert_eq!(offset_hex(0x1080), "0x1080");
        assert_eq!(offset_hex(414_080), "0x65180");
    }
}
