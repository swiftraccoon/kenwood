//! What this crate knows about the programming software of each radio.
//!
//! [`THD75`] and [`TMD750`] have what the source code does not show: the names
//! of the menus and lists, numbers of records, accepted values, and the counts
//! of the known version. The names of obfuscated classes and methods are not
//! here, because the extraction finds them itself. Only the private fields of a
//! position are listed by name ([`SymbolOverride`]).

use crate::manifest::{Domain, Role, StorageTransform};

pub use thd75::THD75;
pub use tmd750::TMD750;

mod thd75;
mod tmd750;

/// A menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuSpec {
    /// Short name of the menu, such as `radio`.
    pub key: &'static str,
    /// Name in the program, such as `RadioMenuData`.
    pub property: &'static str,
}

/// A property through which a class of the program gets the offset of an index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnchorSpec {
    /// Name, such as `OffsetProgrammableMemoryAddress`.
    pub property: &'static str,
    /// Bytes from one index to the next.
    pub stride: u64,
}

/// An index on which addresses depend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DimensionSpec {
    /// Name, such as `pm_slot`.
    pub name: &'static str,
    /// How many indices there are; the first one is 0.
    pub count: u64,
    /// The properties. A class with the settings of one slot must have the first
    /// one.
    pub anchors: &'static [AnchorSpec],
}

/// Start address of a list that another class of the program sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaseOverride {
    /// Property that takes the address, such as `StartAddress`.
    pub property: &'static str,
    /// The address. Another one in the program is an error.
    pub value: u64,
}

/// A list of the same settings, such as the five status texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordSpec {
    /// Short name of the menu, such as `radio`.
    pub menu: &'static str,
    /// Name of the list, such as `MyPositionList`.
    pub list: &'static str,
    /// Number of records. The extraction does not compare it with the program.
    pub count: u64,
    /// Start address, if another class sets it.
    pub base_override: Option<BaseOverride>,
}

/// Data that the program writes without a public name for any part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrivateWriterSpec {
    /// Short name of the menu, such as `radio`.
    pub menu: &'static str,
    /// Name in the manifest, such as `private_pair_848`.
    pub name: &'static str,
    /// Where the data begins, for index 0 of every dimension. Another address in
    /// the program is an error.
    pub base: u64,
    /// Bytes from one record to the next, or `None` for a single block.
    pub stride: Option<u64>,
    /// How often the writer of the menu calls the class. Another number is an
    /// error.
    pub calls: u64,
    /// Number of records. The extraction does not compare it with the program.
    pub count: u64,
    /// Why its parts are not in the manifest.
    pub reason: &'static str,
}

/// Large data, such as a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobSpec {
    /// Name of the setting.
    pub field: &'static str,
    /// Whether a program can write it like a setting.
    pub writable: bool,
    /// Why not.
    pub reason: Option<&'static str>,
}

/// A text in a list whose free space is not filled with zeros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaddingOverride {
    /// Class of the record.
    pub class: &'static str,
    /// Name of the field.
    pub field: &'static str,
    /// Byte that fills the space.
    pub padding: u64,
}

/// A setting that the program converts to bytes before it writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValueHelperSpec {
    /// Name of the setting.
    pub property: &'static str,
    /// Number of bytes.
    pub length: u64,
    /// What the bytes mean.
    pub encoding: crate::RawEncoding,
}

/// Counts of the known version of a program, for
/// [`BuildOptions::with_strict_known_layout`](crate::BuildOptions::with_strict_known_layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReviewedLayout {
    /// Single writes of each menu.
    pub operation_counts: &'static [(&'static str, u64)],
    /// Enums that the lists on the screens of the program show.
    pub combo_enum_types: usize,
    /// Options of these enums.
    pub combo_options: usize,
}

/// A [`StorageTransform`] for a constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageTransformSpec {
    /// Unit of the number that people use.
    pub input_unit: &'static str,
    /// Formula for storing, as text for people.
    pub encode: &'static str,
    /// Formula for reading, as text for people.
    pub decode: &'static str,
    /// Factor.
    pub numerator: i64,
    /// Divisor.
    pub denominator: i64,
}

impl StorageTransformSpec {
    /// Return it as the type of the manifest.
    #[must_use]
    pub fn to_manifest(self) -> StorageTransform {
        StorageTransform {
            kind: crate::TransformKind::ScaledInteger,
            input_unit: self.input_unit.to_owned(),
            encode: self.encode.to_owned(),
            decode: self.decode.to_owned(),
            numerator: self.numerator,
            denominator: self.denominator,
        }
    }
}

/// What a private field means that a record is written from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolOverride {
    /// The field as the program writes it, such as `base.c`.
    pub symbol: &'static str,
    /// Name in the manifest.
    pub name: &'static str,
    /// Type of the field in the program.
    pub csharp_type: &'static str,
    /// What the write is for, if the program does not show it.
    pub role: Option<Role>,
    /// Other public names of the value.
    pub aliases: &'static [&'static str],
    /// Calculation of the stored number, if it is not the number that people use.
    pub storage_transform: Option<StorageTransformSpec>,
    /// Why a program must not write the field, if so.
    pub not_writable_reason: Option<&'static str>,
}

/// Accepted values of single settings, by menu and name (`radio.TimeZone`).
pub type DirectDomains = Vec<(String, Domain)>;

/// Texts of the choices of a setting that the program does not take from its
/// language file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChoiceLabels {
    /// The setting, such as `radio.Language`.
    pub setting: &'static str,
    /// The texts, in the order of the enum.
    pub labels: &'static [&'static str],
}

/// Accepted values of the settings in lists, by class and name.
pub type RecordDomains = Vec<((&'static str, &'static str), Domain)>;

/// What is known about the programming software of one radio.
///
/// [`THD75`] and [`TMD750`] are the only ones.
#[derive(Debug, Clone, Copy)]
pub struct ModelSpec {
    /// The radio.
    pub(crate) id: crate::RadioModel,
    /// Name of the radio.
    pub(crate) product: &'static str,
    /// Name that the program must have (`AssemblyProduct`).
    pub(crate) mcp_product: &'static str,
    /// Size of the memory image in bytes.
    pub(crate) image_length: u64,
    /// Menus, in the order of the manifest.
    pub(crate) menus: &'static [MenuSpec],
    /// Indices on which addresses depend.
    pub(crate) dimensions: &'static [DimensionSpec],
    /// Lists.
    pub(crate) records: &'static [RecordSpec],
    /// Data without public names.
    pub(crate) private_writers: &'static [PrivateWriterSpec],
    /// Large data.
    pub(crate) blobs: &'static [BlobSpec],
    /// Texts whose free space is not filled with zeros.
    pub(crate) padding_overrides: &'static [PaddingOverride],
    /// Settings that the program converts to bytes.
    pub(crate) value_helpers: &'static [ValueHelperSpec],
    /// Counts of the known version.
    pub(crate) reviewed: ReviewedLayout,
    /// Private fields of the records, by class.
    pub(crate) record_symbols: &'static [(&'static str, &'static [SymbolOverride])],
    /// Accepted values of single settings.
    pub(crate) direct_domains: fn() -> DirectDomains,
    /// Accepted values of the settings in lists.
    pub(crate) record_domains: fn() -> RecordDomains,
    /// Texts of choices that are not in the language file.
    pub(crate) choice_labels: &'static [ChoiceLabels],
}

impl ModelSpec {
    /// Return the radio.
    #[must_use]
    pub const fn id(&self) -> crate::RadioModel {
        self.id
    }

    /// Return the name of the radio, such as `TH-D75`.
    #[must_use]
    pub const fn product(&self) -> &'static str {
        self.product
    }

    /// Return the name that the program must have (`AssemblyProduct`).
    #[must_use]
    pub const fn mcp_product(&self) -> &'static str {
        self.mcp_product
    }

    /// Return the size of the memory image in bytes.
    #[must_use]
    pub const fn image_length(&self) -> u64 {
        self.image_length
    }

    /// Return the menu with this short name.
    #[must_use]
    pub fn menu(&self, key: &str) -> Option<&'static MenuSpec> {
        self.menus.iter().find(|menu| menu.key == key)
    }

    /// Return the lists of a menu, in the order of the manifest.
    #[must_use]
    pub fn records_for(&self, menu: &str) -> Vec<&'static RecordSpec> {
        self.records
            .iter()
            .filter(|record| record.menu == menu)
            .collect()
    }

    /// Return the data without public names of a menu, in the order of the
    /// manifest.
    #[must_use]
    pub fn private_writers_for(&self, menu: &str) -> Vec<&'static PrivateWriterSpec> {
        self.private_writers
            .iter()
            .filter(|writer| writer.menu == menu)
            .collect()
    }

    /// Return the large data with this name.
    #[must_use]
    pub fn blob(&self, field: &str) -> Option<&'static BlobSpec> {
        self.blobs.iter().find(|blob| blob.field == field)
    }

    /// Return the byte that fills the space after a text of a record, if it is not
    /// zero.
    #[must_use]
    pub fn padding_override(&self, class: &str, field: &str) -> Option<u64> {
        self.padding_overrides
            .iter()
            .find(|entry| entry.class == class && entry.field == field)
            .map(|entry| entry.padding)
    }

    /// Return how the program converts a setting to bytes, if it does.
    #[must_use]
    pub fn value_helper(&self, property: &str) -> Option<&'static ValueHelperSpec> {
        self.value_helpers
            .iter()
            .find(|helper| helper.property == property)
    }

    /// Return the private fields that are known for a class of records.
    #[must_use]
    pub fn record_symbols(&self, class: &str) -> &'static [SymbolOverride] {
        self.record_symbols
            .iter()
            .find(|(name, _)| *name == class)
            .map_or(&[], |(_, symbols)| symbols)
    }

    /// Return the accepted values of a single setting, such as `radio.TimeZone`, if
    /// they are known.
    #[must_use]
    pub fn direct_domain(&self, key: &str) -> Option<Domain> {
        (self.direct_domains)()
            .into_iter()
            .find(|(name, _)| name == key)
            .map(|(_, domain)| domain)
    }

    /// Return the texts of the choices of a setting, if they are not in the
    /// language file and known.
    #[must_use]
    pub fn choice_labels(&self, setting: &str) -> Option<&'static [&'static str]> {
        self.choice_labels
            .iter()
            .find(|entry| entry.setting == setting)
            .map(|entry| entry.labels)
    }

    /// Return the accepted values of a setting in a list, if they are known.
    #[must_use]
    pub fn record_domain(&self, class: &str, field: &str) -> Option<Domain> {
        (self.record_domains)()
            .into_iter()
            .find(|((owner, name), _)| *owner == class && *name == field)
            .map(|(_, domain)| domain)
    }

    /// Return the index with this name.
    #[must_use]
    pub fn dimension(&self, name: &str) -> Option<&'static DimensionSpec> {
        self.dimensions
            .iter()
            .find(|dimension| dimension.name == name)
    }

    /// Check whether a property is one of the [`AnchorSpec`]s.
    ///
    /// Every class with settings of a slot has such a property, also the classes
    /// without public settings, so the extraction does not count it as a setting.
    #[must_use]
    pub fn is_anchor(&self, property: &str) -> bool {
        self.dimensions
            .iter()
            .flat_map(|dimension| dimension.anchors)
            .any(|anchor| anchor.property == property)
    }
}

/// Create a [`Domain`] with all numbers from `min` to `max`. `Domain` lists the
/// words for `provenance`.
#[must_use]
pub fn range_domain(min: i64, max: i64, provenance: &str) -> Domain {
    Domain::Range {
        min,
        max,
        step: 1,
        provenance: provenance.to_owned(),
    }
}

/// Create a [`Domain`] with these numbers, which must be in rising order.
#[must_use]
pub fn choices_domain(values: Vec<i64>, provenance: &str) -> Domain {
    Domain::Choices {
        allowed_values: values,
        provenance: provenance.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_up_models_by_id() -> Result<(), Box<dyn std::error::Error>> {
        for model in [crate::RadioModel::Thd75, crate::RadioModel::Tmd750] {
            assert_eq!(
                model
                    .as_str()
                    .parse::<crate::RadioModel>()?
                    .specification()
                    .id(),
                model
            );
        }
        assert!("tm-d710".parse::<crate::RadioModel>().is_err());
        Ok(())
    }

    #[test]
    fn callsign_padding_policy_is_radio_specific() {
        assert_eq!(
            THD75.padding_override("MyCallsignDvGatewayData", "MyCallsignDvGateway"),
            Some(32)
        );
        assert_eq!(
            TMD750.padding_override("MyCallsignDvGatewayData", "MyCallsignDvGateway"),
            None
        );
    }

    #[test]
    fn the_manifests_have_the_texts_of_the_specification() -> Result<(), Box<dyn std::error::Error>>
    {
        for (spec, json) in [
            (
                &THD75,
                include_str!("../../../thd75/data/mcp_d75_menu_schema.json"),
            ),
            (
                &TMD750,
                include_str!("../../../tmd750/data/mcp_d750_menu_schema.json"),
            ),
        ] {
            let manifest = crate::Manifest::from_json(json)?;
            for entry in spec.choice_labels {
                let (key, name) = entry.setting.split_once('.').ok_or("no menu")?;
                let menu = manifest.menus().iter().find(|menu| menu.menu == key);
                let menu = menu.ok_or_else(|| format!("no menu for {}", entry.setting))?;
                let choices = menu
                    .operations
                    .iter()
                    .find(|operation| operation.name.as_deref() == Some(name))
                    .and_then(|operation| operation.codec.enum_type());
                let texts: Vec<&str> = menu
                    .enum_types
                    .iter()
                    .filter(|catalog| Some(catalog.name.as_str()) == choices)
                    .flat_map(|catalog| &catalog.options)
                    .filter_map(|option| option.label.as_deref())
                    .collect();
                assert_eq!(texts, entry.labels, "{} {}", spec.product, entry.setting);
            }
        }
        Ok(())
    }

    #[test]
    fn thd75_spec_matches_the_reviewed_layout() {
        assert_eq!(THD75.menus.len(), 4);
        assert_eq!(THD75.dimensions, []);
        assert_eq!(THD75.records.len(), 7);
        assert_eq!(THD75.records_for("aprs").len(), 4);
        assert_eq!(THD75.private_writers_for("radio").len(), 2);
        assert_eq!(
            THD75.reviewed.operation_counts,
            &[("radio", 134), ("gps", 17), ("aprs", 85), ("dv", 31)]
        );
        assert_eq!(
            THD75.padding_override("MyCallsignDvGatewayData", "MyCallsignDvGateway"),
            Some(32)
        );
        assert!(THD75.direct_domain("radio.TimeZone").is_some());
        assert!(THD75.record_domain("ObjectData", "ObjectSymbol").is_some());
        assert_eq!(THD75.record_symbols("MyPositionData").len(), 14);
        assert_eq!(THD75.record_symbols("ObjectData").len(), 12);
        assert_eq!(THD75.record_symbols("StatusTextData"), []);
    }
}
