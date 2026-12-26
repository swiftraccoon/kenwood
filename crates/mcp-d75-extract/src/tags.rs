//! The words of a manifest that come from a fixed list.

use serde::{Deserialize, Serialize};

/// A radio whose programming software this crate can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, clap::ValueEnum)]
pub enum RadioModel {
    /// Kenwood TH-D75.
    #[serde(rename = "thd75")]
    #[value(name = "thd75")]
    Thd75,
    /// Kenwood TM-D750.
    #[serde(rename = "tmd750")]
    #[value(name = "tmd750")]
    Tmd750,
}

impl RadioModel {
    /// Return the name in the JSON and on the command line, `thd75` or `tmd750`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Thd75 => "thd75",
            Self::Tmd750 => "tmd750",
        }
    }

    /// Return what is known about its programming software.
    #[must_use]
    pub const fn specification(self) -> &'static crate::ModelSpec {
        match self {
            Self::Thd75 => &crate::THD75,
            Self::Tmd750 => &crate::TMD750,
        }
    }
}

impl std::fmt::Display for RadioModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl AsRef<str> for RadioModel {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::str::FromStr for RadioModel {
    type Err = crate::ExtractError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "thd75" => Ok(Self::Thd75),
            "tmd750" => Ok(Self::Tmd750),
            _ => Err(crate::ExtractError::InvalidInput {
                message: format!("unsupported radio model {value:?}"),
            }),
        }
    }
}

/// Kind of a value in the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
    /// Yes or no.
    Bool,
    /// A number in one byte.
    Byte,
    /// A sequence of bytes.
    Bytes,
    /// A text.
    String,
    /// An integer with a sign.
    Int,
    /// An integer without a sign.
    Uint,
    /// One of the options of an [`EnumCatalog`](crate::EnumCatalog).
    Enum,
    /// A fixed value.
    Constant,
    /// Not known. A [`Manifest`](crate::Manifest) never has it.
    Unknown,
}

impl ValueType {
    /// Return the name in the JSON.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Byte => "byte",
            Self::Bytes => "bytes",
            Self::String => "string",
            Self::Int => "int",
            Self::Uint => "uint",
            Self::Enum => "enum",
            Self::Constant => "constant",
            Self::Unknown => "unknown",
        }
    }
}

impl AsRef<str> for ValueType {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Character set of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextEncoding {
    /// The character set that the program uses for most texts. The Rust table
    /// accepts printable ASCII for it.
    MemoryMap,
    /// UTF-8.
    #[serde(rename = "utf8")]
    Utf8,
}

impl TextEncoding {
    /// Return the name in the JSON.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MemoryMap => "memory_map",
            Self::Utf8 => "utf8",
        }
    }
}

impl std::fmt::Display for TextEncoding {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl AsRef<str> for TextEncoding {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// What the bytes of a field mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RawEncoding {
    /// The four numbers of an IPv4 address.
    #[serde(rename = "ipv4_dotted_quad")]
    Ipv4DottedQuad,
}

/// Kind of a [`StorageTransform`](crate::StorageTransform).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformKind {
    /// Multiply, divide and round to an integer.
    ScaledInteger,
}

/// Parts of an [`OffsetLayout`](crate::OffsetLayout) that are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordLayout {
    /// Only `base`: there is one record.
    Fixed,
    /// `base` and `stride`.
    Linear,
    /// `base`, `stride` and `overrides`.
    LinearWithOverride,
}

impl RecordLayout {
    /// Return the name in the JSON.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::Linear => "linear",
            Self::LinearWithOverride => "linear_with_override",
        }
    }
}

impl std::fmt::Display for RecordLayout {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl AsRef<str> for RecordLayout {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Kind of a field that is not a usual setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldCategory {
    /// Large data, such as a picture.
    Blob,
}

/// What was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SourceKind {
    /// A C# project that `ILSpy` wrote.
    #[serde(rename = "ILSpy C# project")]
    IlspyCsharpProject,
}

/// Character set of a language file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LanguageEncoding {
    /// UTF-16. The first two bytes of the file give the byte order.
    #[serde(rename = "UTF-16")]
    Utf16,
}
