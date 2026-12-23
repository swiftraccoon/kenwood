//! Lists of the numbers that a field allows.

use std::borrow::Borrow;

use crate::{FieldValue, ValueKind};

/// Why [`validate_choices`] refused a value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChoiceError {
    /// There is a list, but the value is not an unsigned number.
    #[error("finite choices require unsigned input, received {actual}")]
    TypeMismatch {
        /// Kind of the value.
        actual: ValueKind,
    },
    /// The number is missing in a list.
    #[error("raw value {value} is not an allowed choice")]
    DisallowedValue {
        /// Rejected number.
        value: u64,
    },
}

/// Check a number against two lists of allowed numbers.
///
/// An empty list allows every value. If both have entries, the number must be
/// in both. The order of a list does not matter, and each list is read once at
/// most. This does not check whether the number fits into its field: that does
/// [`FieldCodec::encode`](crate::FieldCodec::encode).
///
/// ```
/// use kenwood_schema::{FieldValue, validate_choices};
///
/// let known = [0, 1, 2, 3];
/// let offered = [1, 3];
/// assert!(validate_choices(FieldValue::Unsigned(3), known, offered).is_ok());
/// assert!(validate_choices(FieldValue::Unsigned(2), known, offered).is_err());
/// ```
///
/// # Errors
///
/// Returns [`ChoiceError::DisallowedValue`] if the number is missing in a list,
/// and [`ChoiceError::TypeMismatch`] for a value that is not an unsigned
/// number.
pub fn validate_choices(
    value: FieldValue<'_>,
    enum_values: impl IntoIterator<Item = u64>,
    allowed_values: impl IntoIterator<Item = impl Borrow<u64>>,
) -> Result<(), ChoiceError> {
    let mut options = enum_values.into_iter().peekable();
    let mut choices = allowed_values.into_iter().peekable();
    let has_options = options.peek().is_some();
    let has_choices = choices.peek().is_some();
    if !has_options && !has_choices {
        return Ok(());
    }
    let FieldValue::Unsigned(raw) = value else {
        return Err(ChoiceError::TypeMismatch {
            actual: value.kind(),
        });
    };
    if (has_options && !options.any(|candidate| candidate == raw))
        || (has_choices && !choices.any(|candidate| *candidate.borrow() == raw))
    {
        return Err(ChoiceError::DisallowedValue { value: raw });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_nonempty_domains_must_admit_the_value() -> Result<(), ChoiceError> {
        let options = [1, 3, 3, 9];
        let choices = [3, 7];
        validate_choices(FieldValue::Unsigned(3), options, choices)?;
        for rejected in [1, 2, 7, 9] {
            assert_eq!(
                validate_choices(FieldValue::Unsigned(rejected), options, choices),
                Err(ChoiceError::DisallowedValue { value: rejected })
            );
        }
        Ok(())
    }

    #[test]
    fn streamed_choices_reject_values_outside_either_domain() -> Result<(), ChoiceError> {
        validate_choices(FieldValue::Unsigned(3), [1, 3], (1..=7).step_by(2))?;
        for rejected in [2, 5] {
            assert_eq!(
                validate_choices(
                    FieldValue::Unsigned(rejected),
                    [1, 2, 3],
                    (1..=7).step_by(2),
                ),
                Err(ChoiceError::DisallowedValue { value: rejected })
            );
        }
        Ok(())
    }

    #[test]
    fn empty_domains_are_unconstrained() -> Result<(), ChoiceError> {
        validate_choices(
            FieldValue::Text("model text"),
            [],
            std::iter::empty::<u64>(),
        )?;
        validate_choices(FieldValue::Unsigned(3), [1, 3], std::iter::empty::<u64>())?;
        validate_choices(FieldValue::Unsigned(3), [], [1, 3])?;
        assert!(validate_choices(FieldValue::Unsigned(2), [], [1, 3]).is_err());
        assert!(
            validate_choices(FieldValue::Unsigned(2), [1, 3], std::iter::empty::<u64>()).is_err()
        );
        Ok(())
    }

    #[test]
    fn constrained_domains_never_accept_another_value_kind() {
        for (options, choices) in [(&[1][..], &[][..]), (&[][..], &[1][..])] {
            assert_eq!(
                validate_choices(FieldValue::Bool(true), options.iter().copied(), choices),
                Err(ChoiceError::TypeMismatch {
                    actual: ValueKind::Boolean
                })
            );
        }
    }
}
