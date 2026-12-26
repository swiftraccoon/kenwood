//! Writes the settings of a manifest as a Rust table.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::address::Address;
use crate::error::{Result, extract_error};
use crate::manifest::{
    Codec, Domain, EnumCatalog, ExpandedField, Manifest, Menu, Operation, RecordEntry, Role,
    StorageTransform,
};

/// Generator name recorded in the `@generated` header.
const GENERATOR: &str = env!("CARGO_PKG_NAME");

/// Per-radio registry names, addressing and documentation.
struct Target {
    radio: &'static str,
    /// Name of the radio.
    name: &'static str,
    prefix: &'static str,
    product: &'static str,
    menus_doc: &'static str,
    /// Whether a field can have a value for each profile.
    profiles: bool,
    /// Whether to emit the `MenuFieldId` enum naming every registry entry.
    catalog: bool,
    module_docs: &'static [&'static str],
    field_docs: &'static [&'static str],
    descriptor_doc: &'static str,
    registry_docs: &'static [&'static str],
}

const THD75_TARGET: Target = Target {
    radio: "thd75",
    name: "TH-D75",
    prefix: "MCP_D75",
    product: "MCP-D75",
    menus_doc: "`radio`, `gps`, `aprs` or `dv`",
    profiles: false,
    catalog: false,
    module_docs: &[],
    field_docs: &["/// A setting: its place in the memory, its format and its choices."],
    descriptor_doc: "Name, address and format.",
    registry_docs: &["/// Every setting that MCP-D75 stores and that a program may change."],
};

const TMD750_TARGET: Target = Target {
    radio: "tmd750",
    name: "TM-D750",
    prefix: "MCP_D750",
    product: "MCP-D750",
    menus_doc: "`radio`, `gps`, `aprs`, `dv`, `ipnet` or `pm`",
    profiles: true,
    catalog: true,
    module_docs: &[
        "//!",
        "//! The table has every setting, also those that a program must not change.",
        "//! [`MenuField::write_policy`] says which ones a",
        "//! [`MenuUpdatePlan`](crate::radio::menu::MenuUpdatePlan) takes.",
    ],
    field_docs: &[
        "/// A setting: its place in the memory, its format and its choices.",
        "///",
        "/// [`MenuField::write_policy`] says whether a",
        "/// [`MenuUpdatePlan`](crate::radio::menu::MenuUpdatePlan) changes it.",
    ],
    descriptor_doc: "Name, address, distance between the profiles, and format.",
    registry_docs: &[
        "/// Every setting that MCP-D750 stores.",
        "///",
        "/// Not all of them are for a program to change, see",
        "/// [`MenuField::write_policy`].",
    ],
};

/// Render a decimal literal, grouping digits with `_` once it has six or
/// more of them (`1929472` becomes `1_929_472`; `86400` stays as it is).
fn rust_decimal(value: u64) -> String {
    let digits = value.to_string();
    if digits.len() < 6 {
        return digits;
    }
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push('_');
        }
        grouped.push(digit);
    }
    grouped
}

/// Encode a string as a deterministic Rust string literal.
pub(crate) fn rust_string(value: &str) -> String {
    let mut escaped = String::from("\"");
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            _ if (character as u32) < 0x20 || (character as u32) == 0x7F => {
                let _infallible = write!(escaped, "\\u{{{:X}}}", character as u32);
            }
            _ => escaped.push(character),
        }
    }
    escaped.push('"');
    escaped
}

/// Render an optional string as a Rust `Option` literal.
pub(crate) fn rust_option_string(value: Option<&str>) -> String {
    value.map_or_else(
        || "None".to_owned(),
        |text| format!("Some({})", rust_string(text)),
    )
}

/// One writable field of either kind.
#[derive(Debug, Clone, Copy)]
enum Field<'a> {
    Direct(&'a str, &'a Operation),
    Expanded(&'a ExpandedField),
}

impl<'a> Field<'a> {
    const fn name(self) -> &'a str {
        match self {
            Self::Direct(name, _) => name,
            Self::Expanded(field) => field.name.as_str(),
        }
    }

    const fn codec(self) -> &'a Codec {
        match self {
            Self::Direct(_, operation) => &operation.codec,
            Self::Expanded(field) => &field.codec,
        }
    }

    const fn domain(self) -> Option<&'a Domain> {
        match self {
            Self::Direct(_, operation) => operation.domain.as_ref(),
            Self::Expanded(field) => field.domain.as_ref(),
        }
    }

    const fn storage_transform(self) -> Option<&'a StorageTransform> {
        match self {
            Self::Direct(..) => None,
            Self::Expanded(field) => field.storage_transform.as_ref(),
        }
    }

    fn is_blob(self) -> bool {
        matches!(self, Self::Direct(_, operation) if operation.category == Some(crate::FieldCategory::Blob))
    }

    const fn address(self) -> &'a Address {
        match self {
            Self::Direct(_, operation) => &operation.address,
            Self::Expanded(field) => &field.address,
        }
    }
}

/// Index enum catalogs by qualified name across all menus.
fn enum_catalogs(manifest: &Manifest) -> Result<HashMap<&str, &EnumCatalog>> {
    let mut catalogs = HashMap::new();
    for menu in &manifest.menus {
        for catalog in &menu.enum_types {
            if catalogs.insert(catalog.name.as_str(), catalog).is_some() {
                return Err(extract_error!(
                    "duplicate qualified enum catalog: {}",
                    catalog.name
                ));
            }
        }
    }
    Ok(catalogs)
}

/// Rust-literal min/max bounds for a little-endian integer width.
fn rust_integer_bounds(width: u64, signed: bool) -> Result<(String, String)> {
    if !(1..=8).contains(&width) {
        return Err(extract_error!(
            "integer field width must be in 1..=8, got {width}"
        ));
    }
    let bits = u32::try_from(width * 8).map_err(|_| extract_error!("width overflow"))?;
    if signed {
        if bits == 64 {
            return Ok(("i64::MIN".to_owned(), "i64::MAX".to_owned()));
        }
        let magnitude: i64 = 1_i64 << (bits - 1);
        return Ok(((-magnitude).to_string(), (magnitude - 1).to_string()));
    }
    if bits == 64 {
        return Ok(("0".to_owned(), "u64::MAX".to_owned()));
    }
    Ok(("0".to_owned(), ((1_i64 << bits) - 1).to_string()))
}

/// Min/max raw enum values, checked against the storage capacity.
fn raw_enum_bounds(
    enum_type: &str,
    catalogs: &HashMap<&str, &EnumCatalog>,
    maximum: i64,
) -> Result<(i64, i64)> {
    let catalog = catalogs
        .get(enum_type)
        .ok_or_else(|| extract_error!("field references missing enum catalog: {enum_type}"))?;
    if catalog.options.is_empty() {
        return Err(extract_error!("enum catalog has no options: {enum_type}"));
    }
    let mut values = Vec::new();
    for option in &catalog.options {
        if (0..=maximum).contains(&option.value) {
            values.push(option.value);
        } else {
            return Err(extract_error!(
                "enum {enum_type} contains a value outside its 0..={maximum} storage domain"
            ));
        }
    }
    let minimum = values.iter().min().copied().unwrap_or_default();
    let maximum = values.iter().max().copied().unwrap_or_default();
    Ok((minimum, maximum))
}

/// Inclusive `(min, max)` of a range or choices domain, if any.
fn domain_bounds(domain: Option<&Domain>) -> Result<Option<(i64, i64)>> {
    match domain {
        None => Ok(None),
        Some(Domain::Range { min, max, .. }) => Ok(Some((*min, *max))),
        Some(Domain::Choices { allowed_values, .. }) => {
            if allowed_values.is_empty() {
                return Err(extract_error!("choice domain has no allowed values"));
            }
            let minimum = allowed_values.iter().min().copied().unwrap_or_default();
            let maximum = allowed_values.iter().max().copied().unwrap_or_default();
            Ok(Some((minimum, maximum)))
        }
    }
}

/// Render a bit-field codec: `BitBool` for boolean values, `BitField` else.
fn bit_field_codec_lines(
    bit: u64,
    width: u64,
    is_bool: bool,
    enum_type: Option<&str>,
    catalogs: &HashMap<&str, &EnumCatalog>,
    domain: Option<&Domain>,
) -> Result<Vec<String>> {
    if width < 1 {
        return Err(extract_error!(
            "invalid bit field coordinates: bit={bit}, width={width}"
        ));
    }
    if bit >= 8 || width > 8 - bit {
        return Err(extract_error!(
            "bit field exceeds one byte: bit={bit}, width={width}"
        ));
    }
    let mask = ((1_u64 << width) - 1) << bit;
    if is_bool {
        if width != 1 {
            return Err(extract_error!(
                "boolean bit field must have width 1, got {width}"
            ));
        }
        return Ok(vec![
            "FieldCodec::constant(CodecSpec::BitBool {".to_owned(),
            format!("    mask: 0x{mask:02X},"),
            "})".to_owned(),
        ]);
    }
    let capacity =
        i64::try_from((1_u64 << width) - 1).map_err(|_| extract_error!("capacity overflow"))?;
    let (minimum, maximum) = match enum_type {
        Some(enum_type) => raw_enum_bounds(enum_type, catalogs, capacity)?,
        None => domain_bounds(domain)?.unwrap_or((0, capacity)),
    };
    if !(0 <= minimum && minimum <= maximum && maximum <= capacity) {
        return Err(extract_error!(
            "bit-field domain {minimum}..={maximum} exceeds capacity {capacity}"
        ));
    }
    Ok(vec![
        "FieldCodec::constant(CodecSpec::BitField {".to_owned(),
        format!("    mask: 0x{mask:02X},"),
        format!("    shift: {bit},"),
        format!("    min: {minimum},"),
        format!("    max: {maximum},"),
        "})".to_owned(),
    ])
}

/// Render a little-endian integer codec, and check that its accepted values fit
/// into its bytes.
fn integer_codec_lines(width: u64, domain: Option<&Domain>, signed: bool) -> Result<Vec<String>> {
    let (default_minimum, default_maximum) = rust_integer_bounds(width, signed)?;
    let bounds = domain_bounds(domain)?;
    let (minimum, maximum) = match bounds {
        Some((minimum, maximum)) => {
            let parsed_minimum: i128 = if default_minimum == "i64::MIN" {
                i128::from(i64::MIN)
            } else {
                default_minimum.parse().unwrap_or_default()
            };
            let parsed_maximum: i128 = match default_maximum.as_str() {
                "i64::MAX" => i128::from(i64::MAX),
                "u64::MAX" => i128::from(u64::MAX),
                text => text.parse().unwrap_or_default(),
            };
            let within = parsed_minimum <= i128::from(minimum)
                && minimum <= maximum
                && i128::from(maximum) <= parsed_maximum;
            if !within {
                return Err(extract_error!(
                    "integer domain {minimum}..={maximum} exceeds {width}-byte storage"
                ));
            }
            (minimum.to_string(), maximum.to_string())
        }
        None => (default_minimum, default_maximum),
    };
    let variant = if signed { "Signed" } else { "Unsigned" };
    Ok(vec![
        format!("FieldCodec::constant(CodecSpec::{variant} {{"),
        format!("    width: {width},"),
        "    endian: Endian::Little,".to_owned(),
        format!("    min: {minimum},"),
        format!("    max: {maximum},"),
        "})".to_owned(),
    ])
}

/// Render one manifest codec for validation in a registry initializer.
fn rust_codec(
    codec: &Codec,
    catalogs: &HashMap<&str, &EnumCatalog>,
    domain: Option<&Domain>,
) -> Result<Vec<String>> {
    match codec {
        Codec::Byte { enum_type, .. } => {
            let (minimum, maximum) = match enum_type.as_deref() {
                Some(enum_type) => raw_enum_bounds(enum_type, catalogs, 255)?,
                None => domain_bounds(domain)?.unwrap_or((0, 255)),
            };
            if !(0 <= minimum && minimum <= maximum && maximum <= 255) {
                return Err(extract_error!(
                    "byte domain {minimum}..={maximum} exceeds storage"
                ));
            }
            Ok(vec![
                "FieldCodec::constant(CodecSpec::Byte {".to_owned(),
                format!("    min: {minimum},"),
                format!("    max: {maximum},"),
                "})".to_owned(),
            ])
        }
        Codec::Bool { .. } => Ok(vec!["FieldCodec::BOOL".to_owned()]),
        Codec::BitField {
            bit,
            width,
            value_type,
            enum_type,
            ..
        } => bit_field_codec_lines(
            *bit,
            *width,
            *value_type == crate::ValueType::Bool,
            enum_type.as_deref(),
            catalogs,
            domain,
        ),
        Codec::FixedString {
            encoding,
            length,
            padding,
            ..
        } => {
            if *length == 0 {
                return Err(extract_error!("fixed string field length must be positive"));
            }
            let padding = u8::try_from(*padding).map_err(|_| {
                extract_error!("fixed string field padding exceeds one byte: {padding}")
            })?;
            let encoding = match encoding {
                crate::TextEncoding::Utf8 => "StringEncoding::Utf8",
                crate::TextEncoding::MemoryMap => "StringEncoding::MemoryMap",
            };
            Ok(vec![
                "FieldCodec::constant(CodecSpec::FixedString {".to_owned(),
                format!("    len: {},", rust_decimal(*length)),
                format!("    encoding: {encoding},"),
                format!("    padding: {padding},"),
                "})".to_owned(),
            ])
        }
        Codec::SignedLe { width, .. } => integer_codec_lines(*width, domain, true),
        Codec::UnsignedLe { width, .. } => integer_codec_lines(*width, domain, false),
        Codec::RawBytes { length, .. } => {
            let length =
                length.ok_or_else(|| extract_error!("raw byte field has no inferred length"))?;
            if length == 0 {
                return Err(extract_error!("raw byte field length must be positive"));
            }
            Ok(vec![
                "FieldCodec::constant(CodecSpec::Bytes {".to_owned(),
                format!("    len: {},", rust_decimal(length)),
                "})".to_owned(),
            ])
        }
        Codec::ClearRange { .. } => Err(extract_error!(
            "cannot render field codec kind: clear_range"
        )),
    }
}

/// Yield writable direct and expanded fields with their containing menu.
fn writable_manifest_fields<'a>(
    manifest: &'a Manifest,
    target: &Target,
) -> Result<Vec<(&'a Menu, Field<'a>)>> {
    let mut fields = Vec::new();
    for menu in &manifest.menus {
        for operation in &menu.operations {
            if let Some(name) = &operation.name
                && operation.role == Role::Field
                && operation.writable.unwrap_or(true)
            {
                fields.push((menu, Field::Direct(name, operation)));
            }
        }
        for entry in &menu.repeated_records {
            let RecordEntry::Extracted(record) = entry else {
                continue;
            };
            for field in &record.expanded_fields {
                if field.writable.unwrap_or(true) {
                    fields.push((menu, Field::Expanded(field)));
                }
            }
        }
    }
    for (menu, field) in &fields {
        if !target.profiles && !field.address().is_absolute() {
            return Err(extract_error!(
                "Rust registry generation for {} requires absolute addresses; {}.{} has dimension terms",
                target.radio,
                menu.menu,
                field.name()
            ));
        }
    }
    Ok(fields)
}

/// Render a field's storage transform as a Rust `Option` literal.
fn rust_storage_transform(transform: Option<&StorageTransform>) -> Result<String> {
    let Some(transform) = transform else {
        return Ok("None".to_owned());
    };
    if transform.input_unit.is_empty()
        || !matches!(u32::try_from(transform.numerator), Ok(1..))
        || !matches!(u32::try_from(transform.denominator), Ok(1..))
    {
        return Err(extract_error!(
            "storage transform needs a unit and positive u32 ratio terms"
        ));
    }
    Ok(format!(
        "StorageTransform::new({}, {}, {})",
        rust_string(&transform.input_unit),
        transform.numerator,
        transform.denominator
    ))
}

/// The constructor of a field's descriptor with its name, its address and, for
/// a field with a value for each profile, the distance between them.
fn descriptor_lines(name: &str, address: &Address) -> Result<Vec<String>> {
    let (constructor, stride) = match address.terms.as_slice() {
        [] => ("new", None),
        [term] if term.dimension == "pm_slot" => ("per_profile", Some(term.stride)),
        _ => {
            return Err(extract_error!(
                "{name} is addressed by something else than the profile"
            ));
        }
    };
    let mut lines = vec![
        format!("        descriptor: FieldDescriptor::{constructor}("),
        format!("            {},", rust_string(name)),
        format!("            0x{:X},", address.base),
    ];
    lines.extend(stride.map(|stride| format!("            {},", rust_decimal(stride))));
    Ok(lines)
}

/// Fixed beginning of the generated file: header comment, version and digest of
/// the manifest, and the type `MenuField`.
fn registry_header_lines(manifest: &Manifest, target: &Target) -> Vec<String> {
    let prefix = target.prefix;
    let mut lines = vec![
        format!("// @generated by {GENERATOR}; do not edit."),
        format!(
            "//! The settings of the {} as Kenwood's program {} stores them.",
            target.name, target.product
        ),
    ];
    lines.extend(target.module_docs.iter().map(ToString::to_string));
    lines.extend([
        String::new(),
        "use kenwood_schema::{CodecSpec, Endian, FieldCodec, MenuOption, StorageTransform, StringEncoding};".to_owned(),
        String::new(),
        "use super::schema::FieldDescriptor;".to_owned(),
        String::new(),
        "/// Version of the format of the manifest behind this table.".to_owned(),
        format!(
            "pub const {prefix}_SCHEMA_VERSION: u32 = {};",
            manifest.schema_version
        ),
        "/// SHA-256 of the decompiled program behind this table.".to_owned(),
        format!("pub const {prefix}_SOURCE_SHA256: &str ="),
        format!(
            "    {};",
            rust_string(&manifest.source.normalized_source_sha256)
        ),
        String::new(),
    ]);
    lines.extend(target.field_docs.iter().map(ToString::to_string));
    lines.extend([
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]".to_owned(),
        "pub struct MenuField {".to_owned(),
        format!("    /// Menu of the program: {}.", target.menus_doc),
        "    pub menu: &'static str,".to_owned(),
        "    /// Name of the enum of the program, if the setting has choices.".to_owned(),
        "    pub enum_type: Option<&'static str>,".to_owned(),
        format!("    /// {}", target.descriptor_doc),
        "    pub descriptor: FieldDescriptor,".to_owned(),
        "    /// The choices. Empty for a number, a text or raw bytes.".to_owned(),
        "    pub options: &'static [MenuOption],".to_owned(),
        "    /// The accepted numbers, if they are neither choices nor a range.".to_owned(),
        "    pub allowed_values: &'static [u64],".to_owned(),
        "    /// Unit and calculation, if the stored number is not the one people read.".to_owned(),
        "    pub storage_transform: Option<StorageTransform>,".to_owned(),
        "    /// `true` for large data, such as a picture.".to_owned(),
        "    pub is_blob: bool,".to_owned(),
        "}".to_owned(),
        String::new(),
        "impl MenuField {".to_owned(),
        "    /// Return the choice with this stored number.".to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn option(&self, raw: u64) -> Option<&'static MenuOption> {".to_owned(),
        "        self.options.iter().find(|option| option.raw == raw)".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
    ]);
    lines
}

/// Render the per-menu enum option constant blocks, filling `option_names`.
fn option_constant_lines(
    manifest: &Manifest,
    option_names: &mut HashMap<String, String>,
) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for menu in &manifest.menus {
        for (index, catalog) in menu.enum_types.iter().enumerate() {
            let constant_name = format!("OPTIONS_{}_{index:03}", menu.menu.to_uppercase());
            drop(option_names.insert(catalog.name.clone(), constant_name.clone()));
            lines.push(format!("static {constant_name}: &[MenuOption] = &["));
            for option in &catalog.options {
                if option.value < 0 {
                    return Err(extract_error!(
                        "enum {} has unsupported raw value {}",
                        catalog.name,
                        option.value
                    ));
                }
                lines.extend([
                    "    MenuOption {".to_owned(),
                    format!("        raw: {},", option.value),
                    format!("        member: {},", rust_string(&option.member)),
                    format!(
                        "        label: {},",
                        rust_option_string(option.label.as_deref())
                    ),
                    format!(
                        "        resource_key: {},",
                        rust_option_string(option.resource_key.as_deref())
                    ),
                    "    },".to_owned(),
                ]);
            }
            lines.extend(["];".to_owned(), String::new()]);
        }
    }
    Ok(lines)
}

/// Render the deduplicated allowed-value constants, filling
/// `choice_value_names` in first-encounter order.
fn choice_domain_lines(
    manifest: &Manifest,
    target: &Target,
    choice_value_names: &mut Vec<(Vec<i64>, String)>,
) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for (_menu, field) in writable_manifest_fields(manifest, target)? {
        let Some(Domain::Choices { allowed_values, .. }) = field.domain() else {
            continue;
        };
        if choice_value_names
            .iter()
            .any(|(known, _)| *known == *allowed_values)
        {
            continue;
        }
        let constant_name = format!("ALLOWED_DOMAIN_{:03}", choice_value_names.len());
        lines.push("#[rustfmt::skip]".to_owned());
        lines.push(format!("static {constant_name}: &[u64] = &["));
        for raw in allowed_values {
            if *raw < 0 {
                return Err(extract_error!(
                    "choice domain has unsupported raw value {raw}"
                ));
            }
            lines.push(format!("    {raw},"));
        }
        lines.extend(["];".to_owned(), String::new()]);
        choice_value_names.push((allowed_values.clone(), constant_name));
    }
    Ok(lines)
}

/// Render one `MenuField` entry of the registry array.
fn menu_field_entry_lines(
    menu: &Menu,
    field: Field<'_>,
    catalogs: &HashMap<&str, &EnumCatalog>,
    option_names: &HashMap<String, String>,
    choice_value_names: &[(Vec<i64>, String)],
) -> Result<Vec<String>> {
    let name = format!("{}.{}", menu.menu, field.name());
    let codec = field.codec();
    let enum_type = codec.enum_type();
    let options = match enum_type {
        None => "&[]".to_owned(),
        Some(enum_type) => option_names
            .get(enum_type)
            .cloned()
            .ok_or_else(|| extract_error!("field {name} references missing option domain"))?,
    };
    let domain = field.domain();
    let allowed_values = if let Some(Domain::Choices { allowed_values, .. }) = domain {
        choice_value_names
            .iter()
            .find(|(known, _)| *known == *allowed_values)
            .map(|(_, constant)| constant.clone())
            .ok_or_else(|| extract_error!("field {name} references missing option domain"))?
    } else {
        "&[]".to_owned()
    };
    let mut lines = vec![
        "    MenuField {".to_owned(),
        format!("        menu: {},", rust_string(&menu.menu)),
        format!("        enum_type: {},", rust_option_string(enum_type)),
    ];
    lines.extend(descriptor_lines(&name, field.address())?);
    for codec_line in rust_codec(codec, catalogs, domain)? {
        lines.push(format!("            {codec_line}"));
    }
    lines.extend([
        "        ),".to_owned(),
        format!("        options: {options},"),
        format!("        allowed_values: {allowed_values},"),
        format!(
            "        storage_transform: {},",
            rust_storage_transform(field.storage_transform())?
        ),
        format!("        is_blob: {},", field.is_blob()),
        "    },".to_owned(),
    ]);
    Ok(lines)
}

/// Return the Rust source of the table with all settings that can be written.
///
/// It is the file `src/memory/menu_fields.rs` of `kenwood-thd75` or
/// `kenwood-tmd750`, and uses the module `schema` beside it and the crate
/// `kenwood-schema`. A setting has one address. If the TM-D750 keeps a value for
/// each profile, the table also has the distance from one profile to the next.
/// The same manifest always gives the same text.
///
/// ```
/// use mcp_d75_extract::{Manifest, rust_text};
///
/// # let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../thd75/data/mcp_d75_menu_schema.json");
/// let manifest = Manifest::from_json(&std::fs::read_to_string(path)?)?;
/// let table = rust_text(&manifest)?;
/// assert!(table.contains("\"radio.BeatShift\""));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
///
/// Returns
/// [`ExtractError::UnsupportedLayout`](crate::ExtractError::UnsupportedLayout)
/// if the table cannot express something in the manifest: an address that
/// depends on something other than the profile, an option or a list of accepted
/// values with a negative number, a yes-or-no field with several bits, or an
/// enum that two menus use.
pub fn rust_text(manifest: &Manifest) -> Result<String> {
    let target = match manifest.model.radio {
        crate::RadioModel::Thd75 => &THD75_TARGET,
        crate::RadioModel::Tmd750 => &TMD750_TARGET,
    };
    let catalogs = enum_catalogs(manifest)?;
    let mut option_names: HashMap<String, String> = HashMap::new();
    let mut choice_value_names: Vec<(Vec<i64>, String)> = Vec::new();
    let mut lines = registry_header_lines(manifest, target);
    lines.extend(option_constant_lines(manifest, &mut option_names)?);
    lines.extend(choice_domain_lines(
        manifest,
        target,
        &mut choice_value_names,
    )?);
    let statics = format!("{}_MENU_FIELDS", target.prefix);
    let entries = format!("{}_MENU_FIELD_ENTRIES", target.prefix);
    let fields = writable_manifest_fields(manifest, target)?;
    if target.catalog {
        lines.extend([
            "#[rustfmt::skip]".to_owned(),
            format!("static {entries}: [MenuField; {}] = [", fields.len()),
        ]);
    } else {
        lines.extend(target.registry_docs.iter().map(ToString::to_string));
        lines.extend([
            "#[rustfmt::skip]".to_owned(),
            format!("pub static {statics}: &[MenuField] = &["),
        ]);
    }
    let mut rendered_fields: u64 = 0;
    let mut keys = Vec::new();
    for (menu, field) in fields {
        rendered_fields += 1;
        keys.push(format!("{}.{}", menu.menu, field.name()));
        lines.extend(menu_field_entry_lines(
            menu,
            field,
            &catalogs,
            &option_names,
            &choice_value_names,
        )?);
    }
    if rendered_fields != manifest.summary.writable_registry_field_count {
        return Err(extract_error!(
            "rendered {rendered_fields} public fields but manifest reports {}",
            manifest.summary.writable_registry_field_count
        ));
    }
    lines.push("];".to_owned());
    if target.catalog {
        lines.push(String::new());
        lines.extend(target.registry_docs.iter().map(ToString::to_string));
        lines.push(format!("pub static {statics}: &[MenuField] = &{entries};"));
    }
    lines.extend([
        String::new(),
        "/// Return the setting with this name, such as `radio.BeatShift`.".to_owned(),
        "///".to_owned(),
        "/// If there is none, upper and lower case make no difference.".to_owned(),
        "#[must_use]".to_owned(),
        "pub fn menu_field(name: &str) -> Option<&'static MenuField> {".to_owned(),
        format!("    {statics}"),
        "        .iter()".to_owned(),
        "        .find(|field| field.descriptor.name == name)".to_owned(),
        "        .or_else(|| {".to_owned(),
        format!("            {statics}"),
        "                .iter()".to_owned(),
        "                .find(|field| field.descriptor.name.eq_ignore_ascii_case(name))"
            .to_owned(),
        "        })".to_owned(),
        "}".to_owned(),
        String::new(),
    ]);
    if target.catalog {
        lines.extend(catalog_lines(&statics, &entries, &keys)?);
    }
    Ok(lines.join("\n"))
}

/// The Rust constant naming `key`: its ASCII letter and digit runs in upper
/// case, with `_` between runs, before an upper-case letter that follows a
/// lower-case letter or digit, and before a digit that follows a letter
/// (`gps.Sentence_Gpgga` becomes `GPS_SENTENCE_GPGGA`, `pm.PmName2` becomes
/// `PM_PM_NAME_2`).
fn constant_name(key: &str) -> String {
    let mut name = String::new();
    for piece in key
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|piece| !piece.is_empty())
    {
        if !name.is_empty() {
            name.push('_');
        }
        let mut previous: Option<char> = None;
        for character in piece.chars() {
            if let Some(before) = previous {
                let hump = character.is_ascii_uppercase()
                    && (before.is_ascii_lowercase() || before.is_ascii_digit());
                let digits = character.is_ascii_digit() && before.is_ascii_alphabetic();
                if hump || digits {
                    name.push('_');
                }
            }
            name.push(character.to_ascii_uppercase());
            previous = Some(character);
        }
    }
    name
}

/// The `MenuFieldId` handle: one associated constant per registry entry, in
/// registry order, each holding a reference into the `entries` array.
fn catalog_lines(statics: &str, entries: &str, keys: &[String]) -> Result<Vec<String>> {
    let mut constants: Vec<String> = Vec::with_capacity(keys.len());
    for key in keys {
        let constant = constant_name(key);
        if !constant.starts_with(|first: char| first.is_ascii_uppercase())
            || constants.contains(&constant)
        {
            return Err(extract_error!(
                "registry key {key} has no unique Rust constant name; {constant} is invalid or taken"
            ));
        }
        constants.push(constant);
    }
    let mut lines = vec![
        format!("/// A setting of [`{statics}`], named by a constant."),
        "#[derive(Clone, Copy)]".to_owned(),
        "pub struct MenuFieldId(&'static MenuField);".to_owned(),
        String::new(),
        "#[rustfmt::skip]".to_owned(),
        "impl MenuFieldId {".to_owned(),
    ];
    for (index, (key, constant)) in keys.iter().zip(&constants).enumerate() {
        lines.push(format!("    /// `{key}`."));
        lines.push(format!(
            "    pub const {constant}: Self = Self(&{entries}[{index}]);"
        ));
    }
    lines.extend([
        String::new(),
        "    /// Every setting, in the order of the table.".to_owned(),
        format!("    pub const ALL: [Self; {}] = [", keys.len()),
    ]);
    lines.extend(
        constants
            .iter()
            .map(|constant| format!("        Self::{constant},")),
    );
    lines.extend([
        "    ];".to_owned(),
        String::new(),
        "    /// Return the entry of the table.".to_owned(),
        "    #[must_use]".to_owned(),
        "    pub const fn field(self) -> &'static MenuField {".to_owned(),
        "        self.0".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// Return the name, such as `radio.BeatShift`.".to_owned(),
        "    #[must_use]".to_owned(),
        "    pub const fn name(self) -> &'static str {".to_owned(),
        "        self.0.descriptor.name".to_owned(),
        "    }".to_owned(),
        String::new(),
        "    /// Return the setting with exactly this name.".to_owned(),
        "    #[must_use]".to_owned(),
        "    pub fn from_name(name: &str) -> Option<Self> {".to_owned(),
        "        Self::ALL.into_iter().find(|id| id.name() == name)".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
        "impl PartialEq for MenuFieldId {".to_owned(),
        "    fn eq(&self, other: &Self) -> bool {".to_owned(),
        "        self.name() == other.name()".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
        "impl Eq for MenuFieldId {}".to_owned(),
        String::new(),
        "impl std::hash::Hash for MenuFieldId {".to_owned(),
        "    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {".to_owned(),
        "        self.name().hash(state);".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
        "impl std::fmt::Debug for MenuFieldId {".to_owned(),
        "    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {"
            .to_owned(),
        "        formatter".to_owned(),
        "            .debug_tuple(\"MenuFieldId\")".to_owned(),
        "            .field(&self.name())".to_owned(),
        "            .finish()".to_owned(),
        "    }".to_owned(),
        "}".to_owned(),
        String::new(),
    ]);
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn bit_field_coordinates_reject_overflow_before_shifting() -> TestResult {
        let catalogs = HashMap::new();
        for (bit, width) in [(u64::MAX, 1), (1, u64::MAX), (u64::MAX, u64::MAX)] {
            let error = bit_field_codec_lines(bit, width, false, None, &catalogs, None)
                .err()
                .ok_or("out-of-byte coordinates were rendered as Rust")?;
            assert_eq!(
                error.to_string(),
                format!("bit field exceeds one byte: bit={bit}, width={width}")
            );
        }
        Ok(())
    }

    #[test]
    fn fixed_string_padding_must_fit_one_byte() -> TestResult {
        let catalogs = HashMap::new();
        for padding in [256, u64::MAX] {
            let codec = Codec::FixedString {
                encoding: crate::TextEncoding::Utf8,
                length: 1,
                padding,
                csharp_type: "string".to_owned(),
                value_type: crate::ValueType::String,
            };
            let error = rust_codec(&codec, &catalogs, None)
                .err()
                .ok_or("out-of-byte padding was rendered as Rust")?;
            assert_eq!(
                error.to_string(),
                format!("fixed string field padding exceeds one byte: {padding}")
            );
        }
        let codec = Codec::FixedString {
            encoding: crate::TextEncoding::Utf8,
            length: 1,
            padding: u64::from(u8::MAX),
            csharp_type: "string".to_owned(),
            value_type: crate::ValueType::String,
        };
        assert!(rust_codec(&codec, &catalogs, None)?.contains(&"    padding: 255,".to_owned()));
        Ok(())
    }

    #[test]
    fn zero_length_storage_is_rejected_before_rust_is_emitted() -> TestResult {
        let catalogs = HashMap::new();
        for (codec, message) in [
            (
                Codec::FixedString {
                    encoding: crate::TextEncoding::Utf8,
                    length: 0,
                    padding: 0,
                    csharp_type: "string".to_owned(),
                    value_type: crate::ValueType::String,
                },
                "fixed string field length must be positive",
            ),
            (
                Codec::RawBytes {
                    csharp_type: Some("byte[]".to_owned()),
                    value_type: crate::ValueType::Bytes,
                    length: Some(0),
                    encoding: None,
                    value_expression: None,
                },
                "raw byte field length must be positive",
            ),
        ] {
            let error = rust_codec(&codec, &catalogs, None)
                .err()
                .ok_or("zero-length storage was rendered as Rust")?;
            assert_eq!(error.to_string(), message);
        }
        Ok(())
    }

    #[test]
    fn a_field_has_one_value_or_one_for_each_profile() -> TestResult {
        let lines = |dimensions: &[&str]| {
            let terms = dimensions
                .iter()
                .map(|dimension| crate::Term {
                    dimension: (*dimension).to_owned(),
                    stride: 8192,
                })
                .collect();
            descriptor_lines("radio.Beep", &Address { base: 0x501, terms })
        };
        let name = "            \"radio.Beep\",";
        assert_eq!(
            lines(&[])?,
            [
                "        descriptor: FieldDescriptor::new(",
                name,
                "            0x501,"
            ]
        );
        assert_eq!(
            lines(&["pm_slot"])?,
            [
                "        descriptor: FieldDescriptor::per_profile(",
                name,
                "            0x501,",
                "            8192,"
            ]
        );
        for refused in [&["channel"][..], &["pm_slot", "pm_slot"]] {
            assert!(lines(refused).is_err(), "{refused:?}");
        }
        Ok(())
    }

    #[test]
    fn constant_names_split_runs_humps_and_digits() {
        for (key, constant) in [
            ("radio.Beep", "RADIO_BEEP"),
            ("gps.Sentence_Gpgga", "GPS_SENTENCE_GPGGA"),
            ("pm.PmName2", "PM_PM_NAME_2"),
            ("radio.TxEqualizerFmNfm", "RADIO_TX_EQUALIZER_FM_NFM"),
            (
                "dv.MyCallsignDvGatewayList[0].MyCallsignDvGateway",
                "DV_MY_CALLSIGN_DV_GATEWAY_LIST_0_MY_CALLSIGN_DV_GATEWAY",
            ),
        ] {
            assert_eq!(constant_name(key), constant);
        }
    }

    #[test]
    fn colliding_or_unnamed_keys_fail_the_catalog() -> TestResult {
        let lines = catalog_lines("FIELDS", "ENTRIES", &["a.B".to_owned(), "a.C".to_owned()])?;
        assert!(lines.contains(&"    pub const A_C: Self = Self(&ENTRIES[1]);".to_owned()));
        for keys in [["a.bC", "a.b_c"], ["a.b", "A.B"]] {
            let keys = keys.map(ToOwned::to_owned);
            assert!(
                catalog_lines("FIELDS", "ENTRIES", &keys).is_err(),
                "{keys:?}"
            );
        }
        assert!(catalog_lines("FIELDS", "ENTRIES", &["0.x".to_owned()]).is_err());
        Ok(())
    }
}
