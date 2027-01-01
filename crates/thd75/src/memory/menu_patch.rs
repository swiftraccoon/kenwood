//! Reading and changing a setting from the list of menu settings.

use super::{MenuField, PatchPlanner, SchemaError};
use kenwood_schema::{DecodedFieldValue, FieldValue, validate_choices};

impl MenuField {
    /// Checks a value against the choices of the menu.
    pub(super) fn validate_patch_value(&self, value: FieldValue<'_>) -> Result<(), SchemaError> {
        validate_choices(
            value,
            self.options.iter().map(|option| option.raw),
            self.allowed_values,
        )
        .map_err(|source| SchemaError::Choice {
            field: self.descriptor.name,
            source,
        })
    }

    /// Reads the setting from the bytes of a [`MemoryImage`](super::MemoryImage).
    ///
    /// # Errors
    ///
    /// As for [`FieldDescriptor::read`](super::FieldDescriptor::read).
    pub fn read(&self, image: &[u8]) -> Result<DecodedFieldValue, SchemaError> {
        self.descriptor.read(image)
    }

    /// Reads the setting, also a number that the menu does not offer.
    ///
    /// # Errors
    ///
    /// As for
    /// [`FieldDescriptor::read_stored`](super::FieldDescriptor::read_stored).
    pub fn read_stored(&self, image: &[u8]) -> Result<DecodedFieldValue, SchemaError> {
        self.descriptor.read_stored(image)
    }

    /// Checks that the setting can store a value, even if the menu does not offer
    /// it.
    ///
    /// # Errors
    ///
    /// As for
    /// [`FieldDescriptor::validate_stored_value`](super::FieldDescriptor::validate_stored_value).
    pub fn validate_stored_value(&self, value: FieldValue<'_>) -> Result<(), SchemaError> {
        self.descriptor.validate_stored_value(value)
    }

    /// Adds a new value of the setting to a plan. A setting with choices takes the
    /// stored number of one, [`FieldValue::Unsigned`].
    ///
    /// # Errors
    ///
    /// As for [`PatchPlanner::set`].
    pub fn plan_value(
        &self,
        planner: &mut PatchPlanner,
        value: FieldValue<'_>,
    ) -> Result<(), SchemaError> {
        self.validate_patch_value(value)?;
        let _planner = planner.set(&self.descriptor, value)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use kenwood_schema::{ChoiceError, CodecSpec, FieldCodec, ValueKind};

    use super::*;
    use crate::memory::menu_field;

    fn gapped_field() -> Result<&'static MenuField, &'static str> {
        menu_field("radio.AutoWeatherScan").ok_or("generated test field missing")
    }

    const fn not_offered(field: &'static str, value: u64) -> SchemaError {
        SchemaError::Choice {
            field,
            source: ChoiceError::DisallowedValue { value },
        }
    }

    #[test]
    fn gapped_enum_rejects_value_between_min_and_max() -> Result<(), &'static str> {
        let field = gapped_field()?;
        let mut planner = PatchPlanner::new();
        let error = not_offered("radio.AutoWeatherScan", 3);
        assert_eq!(
            error.to_string(),
            "setting radio.AutoWeatherScan: raw value 3 is not an allowed choice",
            "the message names the field and the value"
        );
        assert_eq!(
            field.plan_value(&mut planner, FieldValue::Unsigned(3)),
            Err(error),
            "a value in a gap of the enum is not writable"
        );
        Ok(())
    }

    #[test]
    fn gapped_enum_rejects_invalid_stored_value() -> Result<(), &'static str> {
        let field = gapped_field()?;
        let mut image = vec![0; field.descriptor.offset + 1];
        let stored = image
            .get_mut(field.descriptor.offset)
            .ok_or("generated field offset missing")?;
        *stored = 3;

        let error = not_offered("radio.AutoWeatherScan", 3);
        assert_eq!(
            field.read(&image),
            Err(error.clone()),
            "a stored value in a gap of the enum is reported"
        );
        assert_eq!(
            field.descriptor.read(&image),
            Err(error),
            "reading through the descriptor applies the same domain"
        );
        assert_eq!(
            field.read_stored(&image),
            Ok(DecodedFieldValue::Unsigned(3)),
            "stored-value decoding must preserve an encodable choice gap"
        );
        Ok(())
    }

    #[test]
    fn off_menu_pf_assignment_is_lossless_but_not_writable()
    -> Result<(), Box<dyn std::error::Error>> {
        let field = menu_field("radio.Pf1PfKey").ok_or("generated PF1 field missing")?;
        let mut image = vec![0; field.descriptor.offset + 1];
        let stored = image
            .get_mut(field.descriptor.offset)
            .ok_or("generated PF1 field offset missing")?;
        *stored = 31;

        assert_eq!(
            field.read_stored(&image),
            Ok(DecodedFieldValue::Unsigned(31)),
            "the radio's Screen Capture assignment must survive a snapshot"
        );
        assert!(
            matches!(
                field.read(&image),
                Err(SchemaError::Codec {
                    field: "radio.Pf1PfKey",
                    source: kenwood_schema::CodecError::UnsignedOutOfRange {
                        value: 31,
                        max: 30,
                        ..
                    },
                })
            ),
            "strict setting reads must continue to enforce the writable domain"
        );
        field.validate_stored_value(FieldValue::Unsigned(31))?;

        let mut planner = PatchPlanner::new();
        assert_eq!(
            field.plan_value(&mut planner, FieldValue::Unsigned(31)),
            Err(not_offered("radio.Pf1PfKey", 31)),
            "the off-menu assignment must never become writable"
        );
        assert!(
            matches!(
                field.validate_stored_value(FieldValue::Unsigned(256)),
                Err(SchemaError::Codec {
                    field: "radio.Pf1PfKey",
                    source: kenwood_schema::CodecError::UnsignedOutOfRange {
                        value: 256,
                        min: 0,
                        max: 255,
                    },
                })
            ),
            "expected values still have to fit the physical storage byte"
        );
        Ok(())
    }

    #[test]
    fn low_level_planner_cannot_bypass_gapped_enum_domain() -> Result<(), &'static str> {
        let field = gapped_field()?;
        let mut planner = PatchPlanner::new();
        assert_eq!(
            planner
                .set(&field.descriptor, FieldValue::Unsigned(3))
                .err(),
            Some(not_offered("radio.AutoWeatherScan", 3)),
            "the descriptor-level API must enforce generated enum membership"
        );
        assert!(
            planner
                .finish()
                .map_err(|_| "empty plan did not finish")?
                .is_empty(),
            "a rejected value must not leave a partial patch"
        );
        Ok(())
    }

    #[test]
    fn declared_enum_member_is_planned() -> Result<(), Box<dyn std::error::Error>> {
        let field = gapped_field()?;
        let mut planner = PatchPlanner::new();
        field.plan_value(&mut planner, FieldValue::Unsigned(2))?;
        let patches = planner.finish()?;
        assert_eq!(patches.pages().count(), 1);
        Ok(())
    }

    #[test]
    fn finite_domain_fields_reject_non_unsigned_values() -> Result<(), &'static str> {
        let field = gapped_field()?;
        let mut planner = PatchPlanner::new();
        let result = field.plan_value(&mut planner, FieldValue::Bool(true));
        assert!(
            matches!(
                result,
                Err(SchemaError::Choice {
                    source: ChoiceError::TypeMismatch {
                        actual: ValueKind::Boolean
                    },
                    ..
                })
            ),
            "finite-domain fields must only accept unsigned raw values: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn non_contiguous_ui_choices_reject_gaps() -> Result<(), Box<dyn std::error::Error>> {
        let field = menu_field("radio.GroupLink0").ok_or("generated choice field missing")?;
        let mut invalid = PatchPlanner::new();
        assert_eq!(
            field.plan_value(&mut invalid, FieldValue::Unsigned(30)),
            Err(not_offered("radio.GroupLink0", 30)),
            "30 lies between the groups 0 to 29 and 255 for not linked"
        );

        let mut valid = PatchPlanner::new();
        field.plan_value(&mut valid, FieldValue::Unsigned(255))?;
        assert_eq!(valid.finish()?.pages().count(), 1);

        let mut low_level = PatchPlanner::new();
        assert_eq!(
            low_level
                .set(&field.descriptor, FieldValue::Unsigned(30))
                .err(),
            Some(not_offered("radio.GroupLink0", 30)),
            "the descriptor-level API must enforce generated finite choices"
        );
        Ok(())
    }

    #[test]
    fn catalog_name_with_mismatched_descriptor_is_rejected()
    -> Result<(), Box<dyn std::error::Error>> {
        let field = gapped_field()?;
        let stale_offset = super::super::FieldDescriptor::new(
            field.descriptor.name,
            field.descriptor.offset + 1,
            field.descriptor.codec,
        );
        let stale_codec = super::super::FieldDescriptor::new(
            field.descriptor.name,
            field.descriptor.offset,
            FieldCodec::new(CodecSpec::Byte {
                min: 0,
                max: u8::MAX,
            })?,
        );
        for stale in [stale_offset, stale_codec] {
            let mut planner = PatchPlanner::new();
            assert!(
                matches!(
                    planner.set(&stale, FieldValue::Unsigned(2)),
                    Err(SchemaError::CatalogDescriptorMismatch {
                        field: "radio.AutoWeatherScan",
                        offset,
                        expected_offset,
                    }) if offset == stale.offset && expected_offset == field.descriptor.offset
                ),
                "a catalog name with stale descriptor metadata must fail closed"
            );
        }
        Ok(())
    }
}
