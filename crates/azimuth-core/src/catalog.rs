//! The settings that the radio keeps in its memory, and changes of them.
//!
//! Nothing here asks the radio.

use std::collections::BTreeSet;
use std::sync::Arc;

use kenwood_schema::{CodecSpec, FieldValue, StringEncoding};
use kenwood_thd75::memory::{MCP_D75_MENU_FIELDS, MenuField, PatchPlanner, PatchSet, menu_field};

use crate::SettingSnapshotId;

/// Group of a setting, the part of its identifier before the first dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingMenu {
    /// `radio`: general settings.
    Radio,
    /// `gps`: GPS receiver, positions and track log.
    Gps,
    /// `aprs`: APRS and packet radio.
    Aprs,
    /// `dv`: D-STAR.
    Dv,
}

impl SettingMenu {
    fn from_schema(value: &str) -> Option<Self> {
        match value {
            "radio" => Some(Self::Radio),
            "gps" => Some(Self::Gps),
            "aprs" => Some(Self::Aprs),
            "dv" => Some(Self::Dv),
            _ => None,
        }
    }
}

/// Which [`SettingValue`] a setting has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingValueKind {
    /// [`SettingValue::Boolean`].
    Boolean,
    /// [`SettingValue::Unsigned`], one of [`SettingRecord::options`] or
    /// [`SettingRecord::allowed_values`].
    Choice,
    /// [`SettingValue::Unsigned`] in a range.
    UnsignedInteger,
    /// [`SettingValue::Signed`] in a range.
    SignedInteger,
    /// [`SettingValue::Text`] of at most [`SettingRecord::byte_length`] bytes.
    Text,
    /// [`SettingValue::Bytes`] of exactly [`SettingRecord::byte_length`] bytes.
    Bytes,
}

/// Which characters a text setting takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingTextEncoding {
    /// All, in UTF-8.
    Utf8,
    /// ASCII only.
    MemoryMapAscii,
}

/// How to show the value of a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingPresentation {
    /// As it is stored.
    Direct,
    /// Converted by [`decode_setting_display_value`] and
    /// [`encode_setting_display_value`].
    ScaledInteger,
    /// As a picture: the one that the radio shows when it starts.
    Blob,
}

/// Whether
/// [`AutomationController::apply_setting_changes`](crate::AutomationController::apply_setting_changes)
/// writes a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingWritePolicy {
    /// It does.
    Generic,
    /// It refuses to, because the change would cut the connection.
    DedicatedLifecycle,
}

/// A choice of a setting.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Object)]
pub struct SettingOption {
    raw_value: u64,
    label: Option<String>,
    member: String,
}

#[uniffi::export]
impl SettingOption {
    /// Return the number that the radio stores.
    #[must_use]
    pub const fn raw_value(&self) -> u64 {
        self.raw_value
    }
    /// Return its English text, if there is one.
    #[must_use]
    pub fn label(&self) -> Option<String> {
        self.label.clone()
    }
    /// Return its name for programs, to show if there is no [`Self::label`].
    #[must_use]
    pub fn member(&self) -> String {
        self.member.clone()
    }
}

/// Conversion between the number that a user sees and the stored one:
///
/// `stored = round(shown * numerator / denominator)`
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Object)]
pub struct SettingStorageTransform {
    input_unit: String,
    numerator: i64,
    denominator: i64,
    display_decimal_places: u8,
}

#[uniffi::export]
impl SettingStorageTransform {
    /// Return the unit of the shown number.
    #[must_use]
    pub fn input_unit(&self) -> String {
        self.input_unit.clone()
    }
    /// Return the numerator, a positive number.
    #[must_use]
    pub const fn numerator(&self) -> i64 {
        self.numerator
    }
    /// Return the denominator, a positive number.
    #[must_use]
    pub const fn denominator(&self) -> i64 {
        self.denominator
    }
    /// Return how many decimal places to show.
    #[must_use]
    pub const fn display_decimal_places(&self) -> u8 {
        self.display_decimal_places
    }
}

/// A setting: its name, its values and where the radio stores it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Object)]
pub struct SettingRecord {
    id: String,
    display_name: String,
    menu: SettingMenu,
    menu_number: Option<String>,
    value_kind: SettingValueKind,
    text_encoding: Option<SettingTextEncoding>,
    presentation: SettingPresentation,
    offset: u64,
    byte_length: u64,
    bit_mask: Option<u8>,
    bit_shift: Option<u8>,
    unsigned_min: Option<u64>,
    unsigned_max: Option<u64>,
    signed_min: Option<i64>,
    signed_max: Option<i64>,
    enum_type: Option<String>,
    options: Vec<Arc<SettingOption>>,
    allowed_values: Vec<u64>,
    storage_transform: Option<Arc<SettingStorageTransform>>,
    is_blob: bool,
    write_policy: SettingWritePolicy,
    requires_restart: bool,
    requires_reconnect: bool,
    write_restriction: Option<String>,
}

#[uniffi::export]
impl SettingRecord {
    /// Return the identifier, such as `radio.Beep`.
    #[must_use]
    pub fn id(&self) -> String {
        self.id.clone()
    }
    /// Return a name for a user, made from the identifier.
    #[must_use]
    pub fn display_name(&self) -> String {
        self.display_name.clone()
    }
    /// Return the group.
    #[must_use]
    pub const fn menu(&self) -> SettingMenu {
        self.menu
    }
    /// Return the number of the menu in which the radio shows the setting, such
    /// as `506` or `91A`, or `None` for the few settings that are in no menu.
    #[must_use]
    pub fn menu_number(&self) -> Option<String> {
        self.menu_number.clone()
    }
    /// Return which kind of value it has.
    #[must_use]
    pub const fn value_kind(&self) -> SettingValueKind {
        self.value_kind
    }
    /// Return which characters a text can have, `None` for other values.
    #[must_use]
    pub const fn text_encoding(&self) -> Option<SettingTextEncoding> {
        self.text_encoding
    }
    /// Return how to show the value.
    #[must_use]
    pub const fn presentation(&self) -> SettingPresentation {
        self.presentation
    }
    /// Return the offset in a memory image, in bytes.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        self.offset
    }
    /// Return the size in bytes.
    #[must_use]
    pub const fn byte_length(&self) -> u64 {
        self.byte_length
    }
    /// Return the bits of the byte that belong to the setting, if not all do.
    #[must_use]
    pub const fn bit_mask(&self) -> Option<u8> {
        self.bit_mask
    }
    /// Return the number of the lowest bit of a number that has a
    /// [`Self::bit_mask`].
    #[must_use]
    pub const fn bit_shift(&self) -> Option<u8> {
        self.bit_shift
    }
    /// Return the smallest number, for settings without a sign.
    #[must_use]
    pub const fn unsigned_min(&self) -> Option<u64> {
        self.unsigned_min
    }
    /// Return the largest number, for settings without a sign.
    #[must_use]
    pub const fn unsigned_max(&self) -> Option<u64> {
        self.unsigned_max
    }
    /// Return the smallest number, for settings with a sign.
    #[must_use]
    pub const fn signed_min(&self) -> Option<i64> {
        self.signed_min
    }
    /// Return the largest number, for settings with a sign.
    #[must_use]
    pub const fn signed_max(&self) -> Option<i64> {
        self.signed_max
    }
    /// Return the name of the list of choices that the setting shares with others.
    #[must_use]
    pub fn enum_type(&self) -> Option<String> {
        self.enum_type.clone()
    }
    /// Return the choices.
    #[must_use]
    pub fn options(&self) -> Vec<Arc<SettingOption>> {
        self.options.clone()
    }
    /// Return the choices that have neither text nor name.
    #[must_use]
    pub fn allowed_values(&self) -> Vec<u64> {
        self.allowed_values.clone()
    }
    /// Return the conversion for [`SettingPresentation::ScaledInteger`].
    #[must_use]
    pub fn storage_transform(&self) -> Option<Arc<SettingStorageTransform>> {
        self.storage_transform.clone()
    }
    /// Return whether the value is a picture ([`SettingPresentation::Blob`]).
    #[must_use]
    pub const fn is_blob(&self) -> bool {
        self.is_blob
    }
    /// Return whether the setting can be written.
    #[must_use]
    pub const fn write_policy(&self) -> SettingWritePolicy {
        self.write_policy
    }
    /// Return whether a change restarts the radio. Known only for settings that
    /// cannot be written.
    #[must_use]
    pub const fn requires_restart(&self) -> bool {
        self.requires_restart
    }
    /// Return whether a change cuts the connection. Known only for settings that
    /// cannot be written.
    #[must_use]
    pub const fn requires_reconnect(&self) -> bool {
        self.requires_reconnect
    }
    /// Return why the setting cannot be written, as a text for a user.
    #[must_use]
    pub fn write_restriction(&self) -> Option<String> {
        self.write_restriction.clone()
    }
}

/// Why [`setting_catalog`] failed: the list in `kenwood-thd75` has an entry
/// that this crate cannot show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum SettingCatalogError {
    /// The group is not in [`SettingMenu`].
    #[error("setting {setting_id} has unknown menu group {menu}")]
    UnknownMenu {
        /// Identifier of the setting.
        setting_id: String,
        /// Name of the group.
        menu: String,
    },
    /// The offset or the size is too large.
    #[error("setting {setting_id} has an unrepresentable image layout")]
    UnrepresentableLayout {
        /// Identifier of the setting.
        setting_id: String,
    },
}

const DV_GATEWAY_MODE_SETTING_ID: &str = "dv.DvGatewayModeDvGateway";
const USB_FUNCTION_SETTING_ID: &str = "radio.UsbFunction";

#[derive(Debug, Clone, Copy)]
struct SettingLifecycle {
    write_policy: SettingWritePolicy,
    requires_restart: bool,
    requires_reconnect: bool,
    write_restriction: Option<&'static str>,
}

impl SettingLifecycle {
    const GENERIC: Self = Self {
        write_policy: SettingWritePolicy::Generic,
        requires_restart: false,
        requires_reconnect: false,
        write_restriction: None,
    };
}

/// Why a value could not be converted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum SettingConversionError {
    /// There is no setting with this identifier.
    #[error("unknown setting identifier {setting_id}")]
    UnknownSetting {
        /// Identifier that was given.
        setting_id: String,
    },
    /// The setting is shown as it is stored.
    #[error("setting {setting_id} does not use a scaled display value")]
    NoTransform {
        /// Identifier of the setting.
        setting_id: String,
    },
    /// The number is not finite, is negative or is too large.
    #[error("invalid display value for {setting_id}: {detail}")]
    InvalidDisplayValue {
        /// Identifier of the setting.
        setting_id: String,
        /// What is wrong.
        detail: String,
    },
    /// The setting does not take the converted number.
    #[error("the value for {setting_id} is not allowed: {detail}")]
    OutOfRange {
        /// Identifier of the setting.
        setting_id: String,
        /// What the setting takes.
        detail: String,
    },
}

/// Value of a setting as the radio stores it.
///
/// [`SettingRecord::value_kind`] tells which kind a setting has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SettingValue {
    /// On or off.
    Boolean {
        /// The value.
        value: bool,
    },
    /// A number without a sign, also for a choice.
    Unsigned {
        /// The value.
        value: u64,
    },
    /// A number with a sign.
    Signed {
        /// The value.
        value: i64,
    },
    /// A text.
    Text {
        /// The value.
        value: String,
    },
    /// Bytes.
    Bytes {
        /// The value.
        value: Vec<u8>,
    },
}

impl SettingValue {
    pub(crate) fn as_field_value(&self) -> FieldValue<'_> {
        match self {
            Self::Boolean { value } => FieldValue::Bool(*value),
            Self::Unsigned { value } => FieldValue::Unsigned(*value),
            Self::Signed { value } => FieldValue::Signed(*value),
            Self::Text { value } => FieldValue::Text(value),
            Self::Bytes { value } => FieldValue::Bytes(value),
        }
    }
}

/// A change of a setting.
///
/// `snapshot_id` and `expected_value` come from the same
/// [`SettingReadResult`](crate::SettingReadResult). If the radio has another
/// value by then, nothing is written.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingChange {
    /// Identifier of the setting.
    pub setting_id: String,
    /// Number of the set of values that was read.
    pub snapshot_id: SettingSnapshotId,
    /// Value in that set, as the user saw it.
    pub expected_value: SettingValue,
    /// Value to write.
    pub desired_value: SettingValue,
}

/// Result of the check of one change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingChangeValidation {
    /// Identifier of the setting.
    pub setting_id: String,
    /// Whether the setting takes the value.
    pub accepted: bool,
    /// Why not.
    pub detail: Option<String>,
}

/// Result of the check of several changes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingPlanValidation {
    /// Whether they can be written.
    pub accepted: bool,
    /// One result for each change, in the order of the call.
    pub changes: Vec<SettingChangeValidation>,
    /// Why not, if [`Self::accepted`] is false.
    pub batch_error: Option<String>,
}

/// Return all 400 settings.
///
/// Two of them cannot be written ([`SettingWritePolicy::DedicatedLifecycle`]):
/// `dv.DvGatewayModeDvGateway` (Menu 650) and `radio.UsbFunction` (Menu 980).
///
/// # Errors
///
/// Returns [`SettingCatalogError`] if an entry of the list in `kenwood-thd75`
/// cannot be shown.
///
/// # Examples
///
/// ```
/// use azimuth_core::{SettingValueKind, setting_catalog};
///
/// let settings = setting_catalog()?;
/// let beep = settings.iter().find(|setting| setting.id() == "radio.Beep").ok_or("no beep")?;
/// assert_eq!(beep.value_kind(), SettingValueKind::Boolean);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[uniffi::export]
pub fn setting_catalog() -> Result<Vec<Arc<SettingRecord>>, SettingCatalogError> {
    MCP_D75_MENU_FIELDS.iter().map(setting_record).collect()
}

/// Convert a stored number to the one that a user sees.
///
/// Only the GPS coordinates need it: seconds with one decimal place.
///
/// # Errors
///
/// Returns [`SettingConversionError`] if the setting is unknown or is shown as
/// it is stored.
#[uniffi::export]
pub fn decode_setting_display_value(
    setting_id: String,
    raw_value: u64,
) -> Result<f64, SettingConversionError> {
    let field = transformed_field(&setting_id)?;
    let transform = field
        .storage_transform
        .ok_or_else(|| SettingConversionError::NoTransform {
            setting_id: setting_id.clone(),
        })?;
    transform
        .decode_display(raw_value)
        .ok_or_else(|| SettingConversionError::InvalidDisplayValue {
            setting_id,
            detail: "the stored number has no value on the display".to_owned(),
        })
}

/// Convert the number that a user enters to the stored one.
///
/// # Errors
///
/// Returns [`SettingConversionError`] if the setting is unknown or is shown as
/// it is stored, or if it does not take the number.
#[uniffi::export]
pub fn encode_setting_display_value(
    setting_id: String,
    display_value: f64,
) -> Result<u64, SettingConversionError> {
    let field = transformed_field(&setting_id)?;
    let transform = field
        .storage_transform
        .ok_or_else(|| SettingConversionError::NoTransform {
            setting_id: setting_id.clone(),
        })?;
    let raw = transform.encode_display(display_value).ok_or_else(|| {
        SettingConversionError::InvalidDisplayValue {
            setting_id: setting_id.clone(),
            detail: "display value is not representable through the storage transform (it must \
                     be finite and scale to a nonnegative exact integer)"
                .to_owned(),
        }
    })?;
    validate_value(field, &SettingValue::Unsigned { value: raw })
        .map_err(|detail| SettingConversionError::OutOfRange { setting_id, detail })?;
    Ok(raw)
}

/// Check changes without the radio.
///
/// There must be at least one change. All name the same set of values, each
/// names another setting, and each setting takes its new value.
/// [`AutomationController::apply_setting_changes`](crate::AutomationController::apply_setting_changes)
/// checks the same.
#[must_use]
#[uniffi::export]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI sequence arguments cross the Swift boundary as owned vectors"
)]
pub fn validate_setting_changes(changes: Vec<SettingChange>) -> SettingPlanValidation {
    validate_changes(&changes)
}

pub(crate) fn validate_changes(changes: &[SettingChange]) -> SettingPlanValidation {
    let validations: Vec<SettingChangeValidation> = changes
        .iter()
        .map(|change| match validate_change(change) {
            Ok(()) => SettingChangeValidation {
                setting_id: change.setting_id.clone(),
                accepted: true,
                detail: None,
            },
            Err(detail) => SettingChangeValidation {
                setting_id: change.setting_id.clone(),
                accepted: false,
                detail: Some(detail),
            },
        })
        .collect();

    let batch_error = if changes.is_empty() {
        Some("there is no change".to_owned())
    } else if validations.iter().any(|result| !result.accepted) {
        Some("at least one change is not valid".to_owned())
    } else {
        validate_batch(changes).err()
    };

    SettingPlanValidation {
        accepted: batch_error.is_none(),
        changes: validations,
        batch_error,
    }
}

pub(crate) fn build_patch_plan(
    changes: &[SettingChange],
) -> Result<(PatchSet, Vec<&'static MenuField>), String> {
    let report = validate_changes(changes);
    if let Some(error) = report.batch_error {
        return Err(error);
    }

    let mut planner = PatchPlanner::new();
    let mut fields = Vec::with_capacity(changes.len());
    for change in changes {
        let field = menu_field(&change.setting_id)
            .ok_or_else(|| format!("unknown setting identifier {}", change.setting_id))?;
        field
            .plan_value(&mut planner, change.desired_value.as_field_value())
            .map_err(|error| error.to_string())?;
        fields.push(field);
    }
    let patches = planner.finish().map_err(|error| error.to_string())?;
    Ok((patches, fields))
}

fn validate_change(change: &SettingChange) -> Result<(), String> {
    let field = menu_field(&change.setting_id)
        .ok_or_else(|| format!("unknown setting identifier {}", change.setting_id))?;
    validate_write_policy(field)?;
    field
        .validate_stored_value(change.expected_value.as_field_value())
        .map_err(|error| format!("invalid expected value: {error}"))?;
    validate_value(field, &change.desired_value)
        .map_err(|error| format!("invalid desired value: {error}"))
}

fn transformed_field(setting_id: &str) -> Result<&'static MenuField, SettingConversionError> {
    let field = menu_field(setting_id).ok_or_else(|| SettingConversionError::UnknownSetting {
        setting_id: setting_id.to_owned(),
    })?;
    if field.storage_transform.is_none() {
        return Err(SettingConversionError::NoTransform {
            setting_id: setting_id.to_owned(),
        });
    }
    Ok(field)
}

fn validate_value(field: &MenuField, value: &SettingValue) -> Result<(), String> {
    let mut planner = PatchPlanner::new();
    field
        .plan_value(&mut planner, value.as_field_value())
        .map_err(|error| error.to_string())?;
    let _patches = planner.finish().map_err(|error| error.to_string())?;
    Ok(())
}

fn validate_write_policy(field: &MenuField) -> Result<(), String> {
    let lifecycle = setting_lifecycle(field.descriptor.name);
    if lifecycle.write_policy == SettingWritePolicy::Generic {
        return Ok(());
    }
    Err(lifecycle.write_restriction.map_or_else(
        || "this setting cannot be changed with the others".to_owned(),
        str::to_owned,
    ))
}

fn validate_batch(changes: &[SettingChange]) -> Result<(), String> {
    let snapshot = changes
        .first()
        .map(|change| change.snapshot_id)
        .ok_or_else(|| "there is no change".to_owned())?;
    if changes.iter().any(|change| change.snapshot_id != snapshot) {
        return Err("the changes name different sets of values".to_owned());
    }

    let mut identifiers = BTreeSet::new();
    for change in changes {
        if !identifiers.insert(change.setting_id.as_str()) {
            return Err(format!(
                "setting {} is changed more than once",
                change.setting_id
            ));
        }
    }

    let mut planner = PatchPlanner::new();
    for change in changes {
        let field = menu_field(&change.setting_id)
            .ok_or_else(|| format!("unknown setting identifier {}", change.setting_id))?;
        field
            .plan_value(&mut planner, change.desired_value.as_field_value())
            .map_err(|error| error.to_string())?;
    }
    let _patches = planner.finish().map_err(|error| error.to_string())?;
    Ok(())
}

fn setting_record(field: &MenuField) -> Result<Arc<SettingRecord>, SettingCatalogError> {
    let codec = field.descriptor.codec;
    let lifecycle = setting_lifecycle(field.descriptor.name);
    let (bit_mask, bit_shift) = match codec.spec() {
        CodecSpec::BitBool { mask } => (Some(mask), None),
        CodecSpec::BitField { mask, shift, .. } => (Some(mask), Some(shift)),
        _ => (None, None),
    };
    let (unsigned_min, unsigned_max) = match codec.spec() {
        CodecSpec::Byte { min, max } | CodecSpec::BitField { min, max, .. } => {
            (Some(u64::from(min)), Some(u64::from(max)))
        }
        CodecSpec::Unsigned { min, max, .. } => (Some(min), Some(max)),
        _ => (None, None),
    };
    let (signed_min, signed_max) = match codec.spec() {
        CodecSpec::Signed { min, max, .. } => (Some(min), Some(max)),
        _ => (None, None),
    };

    let menu =
        SettingMenu::from_schema(field.menu).ok_or_else(|| SettingCatalogError::UnknownMenu {
            setting_id: field.descriptor.name.to_owned(),
            menu: field.menu.to_owned(),
        })?;
    let offset = u64::try_from(field.descriptor.offset).map_err(|_error| {
        SettingCatalogError::UnrepresentableLayout {
            setting_id: field.descriptor.name.to_owned(),
        }
    })?;
    let byte_length = u64::try_from(codec.encoded_len()).map_err(|_error| {
        SettingCatalogError::UnrepresentableLayout {
            setting_id: field.descriptor.name.to_owned(),
        }
    })?;

    Ok(Arc::new(SettingRecord {
        id: field.descriptor.name.to_owned(),
        display_name: humanize_identifier(field.descriptor.name),
        menu,
        menu_number: field.menu_number().map(|number| number.to_string()),
        value_kind: value_kind(field),
        text_encoding: match codec.spec() {
            CodecSpec::FixedString {
                encoding: StringEncoding::Utf8,
                ..
            } => Some(SettingTextEncoding::Utf8),
            CodecSpec::FixedString {
                encoding: StringEncoding::MemoryMap,
                ..
            } => Some(SettingTextEncoding::MemoryMapAscii),
            _ => None,
        },
        presentation: if field.is_blob {
            SettingPresentation::Blob
        } else if field.storage_transform.is_some() {
            SettingPresentation::ScaledInteger
        } else {
            SettingPresentation::Direct
        },
        offset,
        byte_length,
        bit_mask,
        bit_shift,
        unsigned_min,
        unsigned_max,
        signed_min,
        signed_max,
        enum_type: field.enum_type.map(str::to_owned),
        options: field
            .options
            .iter()
            .map(|option| {
                Arc::new(SettingOption {
                    raw_value: option.raw,
                    label: option.label.map(str::to_owned),
                    member: option.member.to_owned(),
                })
            })
            .collect(),
        allowed_values: field.allowed_values.to_vec(),
        storage_transform: field.storage_transform.map(|transform| {
            Arc::new(SettingStorageTransform {
                input_unit: transform.input_unit().to_owned(),
                numerator: i64::from(transform.numerator()),
                denominator: i64::from(transform.denominator()),
                display_decimal_places: 1,
            })
        }),
        is_blob: field.is_blob,
        write_policy: lifecycle.write_policy,
        requires_restart: lifecycle.requires_restart,
        requires_reconnect: lifecycle.requires_reconnect,
        write_restriction: lifecycle.write_restriction.map(str::to_owned),
    }))
}

fn setting_lifecycle(identifier: &str) -> SettingLifecycle {
    match identifier {
        DV_GATEWAY_MODE_SETTING_ID => SettingLifecycle {
            write_policy: SettingWritePolicy::DedicatedLifecycle,
            requires_restart: true,
            requires_reconnect: true,
            write_restriction: Some(
                "Menu 650 (DV Gateway) restarts the radio and changes what it speaks on the connection. Use the controls for DV Gateway instead.",
            ),
        },
        USB_FUNCTION_SETTING_ID => SettingLifecycle {
            write_policy: SettingWritePolicy::DedicatedLifecycle,
            requires_restart: true,
            requires_reconnect: true,
            write_restriction: Some(
                "Menu 980 (USB function) can end the USB connection. Change it on the radio.",
            ),
        },
        _ => SettingLifecycle::GENERIC,
    }
}

const fn value_kind(field: &MenuField) -> SettingValueKind {
    if !field.options.is_empty() || !field.allowed_values.is_empty() {
        return SettingValueKind::Choice;
    }
    match field.descriptor.codec.spec() {
        CodecSpec::Bool | CodecSpec::BitBool { .. } => SettingValueKind::Boolean,
        CodecSpec::Byte { .. } | CodecSpec::BitField { .. } | CodecSpec::Unsigned { .. } => {
            SettingValueKind::UnsignedInteger
        }
        CodecSpec::Signed { .. } => SettingValueKind::SignedInteger,
        CodecSpec::FixedString { .. } => SettingValueKind::Text,
        CodecSpec::Bytes { .. } => SettingValueKind::Bytes,
    }
}

fn humanize_identifier(identifier: &str) -> String {
    let local = identifier
        .split_once('.')
        .map_or(identifier, |(_, remainder)| remainder);
    let mut output = String::with_capacity(local.len().saturating_add(8));
    let mut previous: Option<char> = None;
    for character in local.chars() {
        match character {
            '.' | '[' => {
                if !output.ends_with(' ') {
                    output.push(' ');
                }
            }
            ']' => {}
            _ => {
                if character.is_ascii_uppercase()
                    && previous
                        .is_some_and(|value| value.is_ascii_lowercase() || value.is_ascii_digit())
                    && !output.ends_with(' ')
                {
                    output.push(' ');
                }
                output.push(character);
            }
        }
        previous = Some(character);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_catalog_has_every_setting_once() -> TestResult {
        let catalog = setting_catalog()?;
        let identifiers: BTreeSet<&str> = catalog.iter().map(|record| record.id.as_str()).collect();

        assert_eq!(catalog.len(), 400, "catalog must expose all stored fields");
        assert_eq!(
            identifiers.len(),
            catalog.len(),
            "setting identifiers must be unique"
        );
        assert_eq!(catalog.len(), MCP_D75_MENU_FIELDS.len());
        Ok(())
    }

    #[test]
    fn a_record_has_length_values_and_encoding_of_its_field() -> TestResult {
        let catalog = setting_catalog()?;
        for (record, field) in catalog.iter().zip(MCP_D75_MENU_FIELDS) {
            assert_eq!(record.id, field.descriptor.name);
            assert_eq!(
                record.byte_length,
                u64::try_from(field.descriptor.codec.encoded_len())?
            );
            assert_eq!(record.options.len(), field.options.len());
            assert_eq!(record.allowed_values, field.allowed_values);
            let expected_text_encoding = match field.descriptor.codec.spec() {
                CodecSpec::FixedString {
                    encoding: StringEncoding::Utf8,
                    ..
                } => Some(SettingTextEncoding::Utf8),
                CodecSpec::FixedString {
                    encoding: StringEncoding::MemoryMap,
                    ..
                } => Some(SettingTextEncoding::MemoryMapAscii),
                _ => None,
            };
            assert_eq!(record.text_encoding, expected_text_encoding);
        }
        Ok(())
    }

    #[test]
    fn a_record_has_the_number_of_its_menu() -> TestResult {
        let catalog = setting_catalog()?;
        for (identifier, number) in [
            ("aprs.TncDataBand", Some("506")),
            ("radio.UsbAudioOutLevel", Some("91A")),
            ("radio.PoweronBitmap", None),
        ] {
            let record = catalog
                .iter()
                .find(|record| record.id == identifier)
                .ok_or(identifier)?;
            assert_eq!(record.menu_number().as_deref(), number, "{identifier}");
        }
        Ok(())
    }

    #[test]
    fn texts_name_their_encoding() -> TestResult {
        let catalog = setting_catalog()?;
        let power_on = catalog
            .iter()
            .find(|record| record.id == "radio.PowerOnMessage")
            .and_then(|record| record.text_encoding);
        let bluetooth_name = catalog
            .iter()
            .find(|record| record.id == "radio.BluetoothDeviceName")
            .and_then(|record| record.text_encoding);

        assert_eq!(power_on, Some(SettingTextEncoding::MemoryMapAscii));
        assert_eq!(bluetooth_name, Some(SettingTextEncoding::Utf8));
        Ok(())
    }

    #[test]
    fn two_settings_need_their_own_operation() -> TestResult {
        let catalog = setting_catalog()?;
        let dedicated: Vec<&Arc<SettingRecord>> = catalog
            .iter()
            .filter(|record| record.write_policy == SettingWritePolicy::DedicatedLifecycle)
            .collect();

        assert_eq!(
            dedicated
                .iter()
                .map(|record| record.id.as_str())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([DV_GATEWAY_MODE_SETTING_ID, USB_FUNCTION_SETTING_ID])
        );
        for record in dedicated {
            assert!(record.requires_restart, "{} must report restart", record.id);
            assert!(
                record.requires_reconnect,
                "{} must report a new connection",
                record.id
            );
            assert!(
                record
                    .write_restriction
                    .as_deref()
                    .is_some_and(|detail| detail.starts_with("Menu ")),
                "{} must say what to do instead",
                record.id
            );
        }
        Ok(())
    }

    #[test]
    fn unknown_settings_and_wrong_values_are_refused() -> TestResult {
        let invalid = vec![
            SettingChange {
                setting_id: "radio.AutoWeatherScan".to_owned(),
                snapshot_id: SettingSnapshotId::new(7)?,
                expected_value: SettingValue::Unsigned { value: 0 },
                desired_value: SettingValue::Unsigned { value: 3 },
            },
            SettingChange {
                setting_id: "radio.DoesNotExist".to_owned(),
                snapshot_id: SettingSnapshotId::new(7)?,
                expected_value: SettingValue::Boolean { value: false },
                desired_value: SettingValue::Boolean { value: true },
            },
        ];
        let report = validate_setting_changes(invalid);

        assert!(!report.accepted, "malformed model plan must be rejected");
        assert_eq!(report.changes.len(), 2);
        assert!(
            report.changes.iter().all(|change| !change.accepted),
            "each malformed change needs a clear rejection"
        );
        Ok(())
    }

    #[test]
    fn two_changes_in_one_byte_make_one_patch() -> TestResult {
        let changes = vec![
            SettingChange {
                setting_id: "radio.TxEqualizerFmNfm".to_owned(),
                snapshot_id: SettingSnapshotId::new(11)?,
                expected_value: SettingValue::Boolean { value: false },
                desired_value: SettingValue::Boolean { value: true },
            },
            SettingChange {
                setting_id: "radio.TxEqualizerDv".to_owned(),
                snapshot_id: SettingSnapshotId::new(11)?,
                expected_value: SettingValue::Boolean { value: false },
                desired_value: SettingValue::Boolean { value: true },
            },
        ];
        let report = validate_setting_changes(changes.clone());
        let (patches, fields) = build_patch_plan(&changes).map_err(std::io::Error::other)?;

        assert!(report.accepted, "valid batch must pass: {report:?}");
        assert_eq!(fields.len(), 2);
        assert_eq!(patches.len(), 1, "shared-byte changes must coalesce");
        Ok(())
    }

    #[test]
    fn a_batch_with_a_setting_that_needs_its_own_operation_is_refused() -> TestResult {
        let ordinary = SettingChange {
            setting_id: "radio.Beep".to_owned(),
            snapshot_id: SettingSnapshotId::new(11)?,
            expected_value: SettingValue::Boolean { value: false },
            desired_value: SettingValue::Boolean { value: true },
        };
        let gateway = SettingChange {
            setting_id: DV_GATEWAY_MODE_SETTING_ID.to_owned(),
            snapshot_id: SettingSnapshotId::new(11)?,
            expected_value: SettingValue::Unsigned { value: 0 },
            desired_value: SettingValue::Unsigned { value: 1 },
        };
        let usb = SettingChange {
            setting_id: USB_FUNCTION_SETTING_ID.to_owned(),
            snapshot_id: SettingSnapshotId::new(11)?,
            expected_value: SettingValue::Unsigned { value: 0 },
            desired_value: SettingValue::Unsigned { value: 1 },
        };

        for disruptive in [&gateway, &usb] {
            let report = validate_setting_changes(vec![disruptive.clone()]);
            assert!(
                !report.accepted,
                "{} must be rejected",
                disruptive.setting_id
            );
            assert!(
                report
                    .changes
                    .first()
                    .and_then(|change| change.detail.as_deref())
                    .is_some_and(|detail| detail.starts_with("Menu ")),
                "{} must say what to do instead: {report:?}",
                disruptive.setting_id
            );
        }

        let mixed = validate_setting_changes(vec![ordinary, gateway]);
        assert!(!mixed.accepted, "a mixed batch must fail as a whole");
        assert!(mixed.changes.first().is_some_and(|change| change.accepted));
        assert!(
            mixed.changes.get(1).is_some_and(|change| !change.accepted),
            "the disruptive member must carry the rejection: {mixed:?}"
        );
        Ok(())
    }

    #[test]
    fn a_value_that_the_menu_does_not_offer_can_only_be_replaced() -> TestResult {
        let replace = SettingChange {
            setting_id: "radio.Pf1PfKey".to_owned(),
            snapshot_id: SettingSnapshotId::new(12)?,
            expected_value: SettingValue::Unsigned { value: 31 },
            desired_value: SettingValue::Unsigned { value: 30 },
        };
        let report = validate_setting_changes(vec![replace.clone()]);
        let (patches, fields) = build_patch_plan(&[replace]).map_err(std::io::Error::other)?;

        assert!(
            report.accepted,
            "an exact off-menu expected value must remain usable for concurrency control: {report:?}"
        );
        assert_eq!(fields.len(), 1);
        assert_eq!(patches.len(), 1);

        let preserve = SettingChange {
            setting_id: "radio.Pf1PfKey".to_owned(),
            snapshot_id: SettingSnapshotId::new(12)?,
            expected_value: SettingValue::Unsigned { value: 30 },
            desired_value: SettingValue::Unsigned { value: 31 },
        };
        let rejected = validate_setting_changes(vec![preserve]);
        assert!(
            !rejected.accepted,
            "off-menu desired values must stay rejected"
        );
        let rejection_detail = rejected
            .changes
            .first()
            .and_then(|change| change.detail.as_deref());
        assert!(
            rejection_detail.is_some_and(|detail| detail.contains("invalid desired value")),
            "the rejection must identify the unsafe side of the change: {rejected:?}"
        );
        Ok(())
    }

    #[test]
    fn a_stored_coordinate_converts_to_seconds_and_back() -> TestResult {
        let identifier = "gps.MyPositionList[0].LatitudeSecondEncoded".to_owned();
        let raw = encode_setting_display_value(identifier.clone(), 30.0)?;
        let seconds = decode_setting_display_value(identifier, raw)?;

        assert_eq!(raw, 5_000);
        assert!((seconds - 30.0).abs() < f64::EPSILON);
        Ok(())
    }

    #[test]
    fn coordinates_and_the_picture_have_a_presentation_of_their_own() -> TestResult {
        let catalog = setting_catalog()?;
        let scaled = catalog
            .iter()
            .filter(|record| record.presentation == SettingPresentation::ScaledInteger)
            .count();
        let blobs = catalog
            .iter()
            .filter(|record| record.presentation == SettingPresentation::Blob)
            .count();

        assert_eq!(scaled, 16, "all coordinate components need scaling");
        assert_eq!(blobs, 1, "the power-on bitmap needs a specialized editor");
        Ok(())
    }

    #[test]
    fn a_field_of_an_unknown_menu_is_an_error() -> TestResult {
        let mut field = *MCP_D75_MENU_FIELDS.first().ok_or("missing schema field")?;
        field.menu = "unknown";
        let result = setting_record(&field);
        assert!(
            matches!(result, Err(SettingCatalogError::UnknownMenu { ref setting_id, ref menu }) if setting_id == field.descriptor.name && menu == "unknown"),
            "{result:?}"
        );
        assert_eq!(SettingMenu::from_schema("radio"), Some(SettingMenu::Radio));
        Ok(())
    }
}
