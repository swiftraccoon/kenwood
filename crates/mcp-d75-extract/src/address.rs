//! Addresses in the memory image, and the sums from which the program gets
//! them.
//!
//! The decompiled program has three forms of an address: a number (`4242`), a
//! number and the offset of a slot (`329828 + r`) and, in the writer of a list,
//! the start of the record and a number (`num + 12`). It calculates the start
//! of a record from the index (`329232 + av + 32 * A_1`).

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::csharp::compact_expression;
use crate::error::{Result, extract_error};

/// The part of an address that depends on an index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Term {
    /// Name of the index, such as `pm_slot`.
    pub dimension: String,
    /// Bytes from one index to the next.
    pub stride: u64,
}

/// An address in the memory image: `base`, plus `stride * index` for each term.
///
/// ```
/// use mcp_d75_extract::{Address, Term};
///
/// let slots = Term { dimension: "pm_slot".to_owned(), stride: 8_192 };
/// let address = Address { base: 329_825, terms: vec![slots] };
/// assert_eq!(address.offset(&[("pm_slot", 2)])?, 329_825 + 2 * 8_192);
/// # Ok::<(), mcp_d75_extract::ExtractError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    /// Address for index 0 of every dimension.
    pub base: u64,
    /// One term for each index; none for an address that is always the same.
    pub terms: Vec<Term>,
}

impl Address {
    /// Create an address that depends on no index.
    #[must_use]
    pub const fn absolute(base: u64) -> Self {
        Self {
            base,
            terms: Vec::new(),
        }
    }

    /// Check whether the address depends on no index.
    #[must_use]
    pub const fn is_absolute(&self) -> bool {
        self.terms.is_empty()
    }

    /// Return the address for these indices, each with the name of its dimension.
    ///
    /// Other names are ignored. An index is not compared with the number of slots.
    ///
    /// # Errors
    ///
    /// Returns
    /// [`ExtractError::UnsupportedLayout`](crate::ExtractError::UnsupportedLayout)
    /// if an index is missing or the sum exceeds `u64`.
    pub fn offset(&self, indices: &[(&str, u64)]) -> Result<u64> {
        let mut offset = self.base;
        for term in &self.terms {
            let index = indices
                .iter()
                .find(|(name, _)| *name == term.dimension)
                .map(|(_, index)| *index)
                .ok_or_else(|| {
                    extract_error!("no index supplied for dimension {}", term.dimension)
                })?;
            offset = term
                .stride
                .checked_mul(index)
                .and_then(|scaled| offset.checked_add(scaled))
                .ok_or_else(|| {
                    extract_error!("address overflow in dimension {}", term.dimension)
                })?;
        }
        Ok(offset)
    }
}

/// An address as the program writes it: a sum of numbers, names and the index
/// of a record, which it calls `A_1`.
///
/// Blanks and parentheses are ignored. A number is decimal or has the prefix
/// `0x`, and `A_1` can have a number before it, as in `32 * A_1`. Everything
/// else is an error, a difference too.
///
/// ```
/// use mcp_d75_extract::Affine;
///
/// let sum: Affine = "329232 + this.av + 32 * A_1".parse()?;
/// assert_eq!(sum.constant, 329_232);
/// assert_eq!(sum.symbols, ["av"]);
/// assert_eq!(sum.index_stride, Some(32));
/// # Ok::<(), mcp_d75_extract::ExtractError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Affine {
    /// Sum of the numbers.
    pub constant: i64,
    /// Factor of `A_1`, or `None` without an `A_1`.
    pub index_stride: Option<i64>,
    /// The names in their order, without `this.`.
    pub symbols: Vec<String>,
}

impl std::str::FromStr for Affine {
    type Err = crate::ExtractError;

    fn from_str(expression: &str) -> Result<Self> {
        parse_affine(expression)
    }
}

fn parse_literal(text: &str) -> Option<i64> {
    let (negative, digits) = text
        .strip_prefix('-')
        .map_or((false, text), |rest| (true, rest));
    let magnitude = if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        i64::from_str_radix(hex, 16).ok()?
    } else {
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        digits.parse::<i64>().ok()?
    };
    Some(if negative { -magnitude } else { magnitude })
}

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|first| first == '@' || first == '_' || first.is_ascii_alphabetic())
        && chars.all(|character| {
            character == '@'
                || character == '_'
                || character == '.'
                || character.is_ascii_alphanumeric()
        })
}

/// Parse a sum; [`Affine`] has the rules. A name can have dots, such as
/// `oc.bb`.
pub(crate) fn parse_affine(expression: &str) -> Result<Affine> {
    let compact = compact_expression(expression);
    if compact.is_empty() {
        return Err(extract_error!("empty offset expression"));
    }
    if compact.contains('-') {
        return Err(extract_error!(
            "unsupported subtraction in offset expression: {expression}"
        ));
    }
    let mut affine = Affine::default();
    for term in compact.split('+') {
        if term == "A_1" {
            affine.index_stride = Some(
                affine
                    .index_stride
                    .unwrap_or(0)
                    .checked_add(1)
                    .ok_or_else(|| extract_error!("stride expression overflows: {expression}"))?,
            );
        } else if let Some(coefficient) = term.strip_suffix("*A_1") {
            let stride = parse_literal(coefficient).ok_or_else(|| {
                extract_error!("unparsable stride in offset expression: {expression}")
            })?;
            affine.index_stride = Some(
                affine
                    .index_stride
                    .unwrap_or(0)
                    .checked_add(stride)
                    .ok_or_else(|| extract_error!("stride expression overflows: {expression}"))?,
            );
        } else if let Some(literal) = parse_literal(term) {
            affine.constant = affine
                .constant
                .checked_add(literal)
                .ok_or_else(|| extract_error!("offset expression overflows: {expression}"))?;
        } else {
            let symbol = term.strip_prefix("this.").unwrap_or(term);
            if !is_identifier(symbol) {
                return Err(extract_error!(
                    "unsupported offset term {term:?} in {expression}"
                ));
            }
            affine.symbols.push(symbol.to_owned());
        }
    }
    Ok(affine)
}

/// A private field of the program that has the offset of a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotSymbol {
    /// Name of the field, without `this.`.
    pub symbol: String,
    /// Property that sets the field, such as `OffsetProgrammableMemoryAddress`.
    pub anchor: String,
    /// Name of the index, such as `pm_slot`.
    pub dimension: String,
    /// Bytes from one index to the next.
    pub stride: u64,
}

/// What the names in an address stand for. They are looked up in `slots` first,
/// then in `overrides` and then in `constants`.
#[derive(Debug, Clone, Copy)]
pub struct SymbolScope<'a> {
    /// Fixed numbers of the program, by `Class.name`.
    pub constants: &'a HashMap<String, i64>,
    /// Fields that have the offset of a slot.
    pub slots: &'a [SlotSymbol],
    /// Fields with a known start address.
    pub overrides: &'a [(String, u64)],
}

impl SymbolScope<'_> {
    fn resolve_symbol(&self, symbol: &str, address: &mut Address, expression: &str) -> Result<()> {
        if let Some(slot) = self.slots.iter().find(|slot| slot.symbol == symbol) {
            if address
                .terms
                .iter()
                .any(|term| term.dimension == slot.dimension)
            {
                return Err(extract_error!(
                    "offset expression uses dimension {} twice: {expression}",
                    slot.dimension
                ));
            }
            address.terms.push(Term {
                dimension: slot.dimension.clone(),
                stride: slot.stride,
            });
            return Ok(());
        }
        if let Some((_, value)) = self.overrides.iter().find(|(name, _)| name == symbol) {
            address.base = address
                .base
                .checked_add(*value)
                .ok_or_else(|| extract_error!("offset expression overflows: {expression}"))?;
            return Ok(());
        }
        if let Some(value) = self.constants.get(symbol) {
            let value = u64::try_from(*value).map_err(|_| {
                extract_error!("negative constant {symbol} in offset expression: {expression}")
            })?;
            address.base = address
                .base
                .checked_add(value)
                .ok_or_else(|| extract_error!("offset expression overflows: {expression}"))?;
            return Ok(());
        }
        Err(extract_error!(
            "unresolved symbol {symbol:?} in offset expression: {expression}"
        ))
    }
}

/// Calculate the address of a single write from its text in the program.
///
/// ```
/// use std::collections::HashMap;
/// use mcp_d75_extract::{SlotSymbol, SymbolScope, resolve_offset};
///
/// let slots = [SlotSymbol {
///     symbol: "r".to_owned(),
///     anchor: "OffsetProgrammableMemoryAddress".to_owned(),
///     dimension: "pm_slot".to_owned(),
///     stride: 8_192,
/// }];
/// let scope = SymbolScope { constants: &HashMap::new(), slots: &slots, overrides: &[] };
/// let address = resolve_offset("329825 + r", &scope)?;
/// assert_eq!(address.offset(&[("pm_slot", 1)])?, 338_017);
/// # Ok::<(), mcp_d75_extract::ExtractError>(())
/// ```
///
/// # Errors
///
/// Returns
/// [`ExtractError::UnsupportedLayout`](crate::ExtractError::UnsupportedLayout)
/// if the text is not an [`Affine`], has `A_1` or an unknown name, uses a
/// dimension twice, or has a number below 0 or above `u64`.
pub fn resolve_offset(expression: &str, scope: &SymbolScope<'_>) -> Result<Address> {
    let affine = parse_affine(expression)?;
    if affine.index_stride.is_some() {
        return Err(extract_error!(
            "record index A_1 is not allowed in a direct write offset: {expression}"
        ));
    }
    let base = u64::try_from(affine.constant)
        .map_err(|_| extract_error!("negative offset expression: {expression}"))?;
    let mut address = Address::absolute(base);
    for symbol in &affine.symbols {
        scope.resolve_symbol(symbol, &mut address, expression)?;
    }
    Ok(address)
}

/// Where the records of a list begin.
///
/// Record `n` begins at `base + n * stride`, or at the address that `overrides`
/// has for `n`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordBase {
    /// Address of record 0, for index 0 of every dimension.
    pub base: u64,
    /// Bytes from one record to the next.
    pub stride: u64,
    /// Records that begin somewhere else: index and address.
    pub overrides: Vec<(u64, u64)>,
    /// The dimensions that move the whole list.
    pub terms: Vec<Term>,
}

impl RecordBase {
    /// Return the address of each of the first `count` records, for index 0 of
    /// every dimension.
    ///
    /// # Errors
    ///
    /// Returns
    /// [`ExtractError::UnsupportedLayout`](crate::ExtractError::UnsupportedLayout)
    /// if `overrides` has an index twice or one that is not below `count`, or if an
    /// address exceeds `u64`, and another [`ExtractError`](crate::ExtractError) if
    /// there is not enough memory.
    pub fn bases(&self, count: u64) -> Result<Vec<u64>> {
        let mut bases = Vec::new();
        let length = usize::try_from(count)
            .map_err(|_| extract_error!("record count exceeds the platform allocation range"))?;
        let mut seen = BTreeSet::new();
        for (index, _) in &self.overrides {
            if *index >= count || !seen.insert(*index) {
                return Err(extract_error!(
                    "record base override index {index} is duplicate or outside count {count}"
                ));
            }
        }
        if count != 0 {
            let _last = self
                .stride
                .checked_mul(count - 1)
                .and_then(|scaled| self.base.checked_add(scaled))
                .ok_or_else(|| extract_error!("last record base overflows for count {count}"))?;
        }
        bases
            .try_reserve_exact(length)
            .map_err(|error| crate::ExtractError::source("reserve record base addresses", error))?;
        for index in 0..count {
            let base = self
                .stride
                .checked_mul(index)
                .and_then(|scaled| self.base.checked_add(scaled))
                .ok_or_else(|| extract_error!("record base overflows at index {index}"))?;
            bases.push(base);
        }
        for (index, base) in &self.overrides {
            let slot = usize::try_from(*index)
                .ok()
                .and_then(|index| bases.get_mut(index))
                .ok_or_else(|| {
                    extract_error!("record base override index {index} is outside count {count}")
                })?;
            *slot = *base;
        }
        Ok(bases)
    }
}

fn resolve_linear(
    affine: &Affine,
    scope: &SymbolScope<'_>,
    expression: &str,
) -> Result<(Address, u64)> {
    let stride = affine
        .index_stride
        .ok_or_else(|| extract_error!("record base formula has no A_1 stride: {expression}"))?;
    let stride = u64::try_from(stride)
        .map_err(|_| extract_error!("negative record stride: {expression}"))?;
    let base = u64::try_from(affine.constant)
        .map_err(|_| extract_error!("negative record base: {expression}"))?;
    let mut address = Address::absolute(base);
    for symbol in &affine.symbols {
        scope.resolve_symbol(symbol, &mut address, expression)?;
    }
    Ok((address, stride))
}

/// Split `A_1==k?<address>:<sum>` into the exception for record `k` and the sum
/// for the others.
fn split_piecewise(compact: &str, expression: &str) -> Result<(Option<(i64, String)>, String)> {
    let Some((condition, rest)) = compact.split_once('?') else {
        return Ok((None, compact.to_owned()));
    };
    let index = condition
        .strip_prefix("A_1==")
        .and_then(parse_literal)
        .ok_or_else(|| extract_error!("unsupported record base condition: {expression}"))?;
    let (override_expression, linear_expression) = rest
        .split_once(':')
        .ok_or_else(|| extract_error!("piecewise record base has no ':' branch: {expression}"))?;
    Ok((
        Some((index, override_expression.to_owned())),
        linear_expression.to_owned(),
    ))
}

/// Calculate where the records of a list begin from the text in the program.
///
/// The text is a sum with `A_1`, or such a sum with an exception for one
/// record:
///
/// ```
/// use std::collections::HashMap;
/// use mcp_d75_extract::{SymbolScope, resolve_record_base};
///
/// let scope = SymbolScope { constants: &HashMap::new(), slots: &[], overrides: &[] };
/// let records = resolve_record_base("(A_1 == 4) ? 4864 : (4656 + 48 * A_1)", &scope)?;
/// assert_eq!(records.bases(5)?, [4_656, 4_704, 4_752, 4_800, 4_864]);
/// # Ok::<(), mcp_d75_extract::ExtractError>(())
/// ```
///
/// # Errors
///
/// Returns
/// [`ExtractError::UnsupportedLayout`](crate::ExtractError::UnsupportedLayout)
/// for any other form, for an unknown name, and if the exception depends on
/// other dimensions than the sum.
pub fn resolve_record_base(expression: &str, scope: &SymbolScope<'_>) -> Result<RecordBase> {
    let compact = compact_expression(expression);
    let (override_part, linear_part) = split_piecewise(&compact, expression)?;
    let linear = parse_affine(&linear_part)?;
    let (address, stride) = resolve_linear(&linear, scope, expression)?;
    let mut overrides = Vec::new();
    if let Some((index, override_expression)) = override_part {
        let index = u64::try_from(index)
            .map_err(|_| extract_error!("negative record override index: {expression}"))?;
        let override_affine = parse_affine(&override_expression)?;
        if override_affine.index_stride.is_some() {
            return Err(extract_error!(
                "record override branch mentions A_1: {expression}"
            ));
        }
        let override_address = resolve_offset(&override_expression, scope)?;
        if override_address.terms != address.terms {
            return Err(extract_error!(
                "record override branch resolves to different dimension terms: {expression}"
            ));
        }
        overrides.push((index, override_address.base));
    }
    Ok(RecordBase {
        base: address.base,
        stride,
        overrides,
        terms: address.terms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn slot(symbol: &str, stride: u64) -> SlotSymbol {
        SlotSymbol {
            symbol: symbol.to_owned(),
            anchor: "OffsetProgrammableMemoryAddress".to_owned(),
            dimension: "pm_slot".to_owned(),
            stride,
        }
    }

    #[test]
    fn parses_literal_and_slot_forms() -> TestResult {
        assert_eq!(
            parse_affine("4242")?,
            Affine {
                constant: 4242,
                index_stride: None,
                symbols: Vec::new()
            }
        );
        assert_eq!(
            parse_affine("329828 + r")?,
            Affine {
                constant: 329_828,
                index_stride: None,
                symbols: vec!["r".to_owned()]
            }
        );
        assert!(
            parse_affine("(A_1 == 4) ? 1 : 2").is_err(),
            "the '?' operator must be rejected by parse_affine"
        );
        assert_eq!(
            parse_affine("this.m_b + this.m_a + 96 * A_1")?,
            Affine {
                constant: 0,
                index_stride: Some(96),
                symbols: vec!["m_b".to_owned(), "m_a".to_owned()]
            }
        );
        Ok(())
    }

    #[test]
    fn affine_stride_accumulation_rejects_both_overflow_forms() -> TestResult {
        assert_eq!(
            parse_affine("9223372036854775806*A_1+A_1")?.index_stride,
            Some(i64::MAX),
        );
        for expression in [
            "9223372036854775807*A_1+A_1",
            "9223372036854775807*A_1+2*A_1",
        ] {
            assert!(
                parse_affine(expression).is_err(),
                "accepted overflowing stride {expression}",
            );
        }
        Ok(())
    }

    #[test]
    fn resolves_direct_offsets_through_scope() -> TestResult {
        let constants = HashMap::from([("oc.bb".to_owned(), 12_i64)]);
        let slots = [slot("r", 8192), slot("g", 256_000)];
        let scope = SymbolScope {
            constants: &constants,
            slots: &slots,
            overrides: &[],
        };
        assert_eq!(resolve_offset("4242", &scope)?, Address::absolute(4242));
        assert_eq!(
            resolve_offset("329828 + r", &scope)?,
            Address {
                base: 329_828,
                terms: vec![Term {
                    dimension: "pm_slot".to_owned(),
                    stride: 8192
                }]
            }
        );
        assert_eq!(
            resolve_offset("393216 + g", &scope)?,
            Address {
                base: 393_216,
                terms: vec![Term {
                    dimension: "pm_slot".to_owned(),
                    stride: 256_000
                }]
            }
        );
        assert_eq!(resolve_offset("10 + oc.bb", &scope)?, Address::absolute(22));
        let unresolved = resolve_offset("10 + zz", &scope);
        assert!(
            unresolved.is_err(),
            "unknown symbols must fail: {unresolved:?}"
        );
        let doubled = resolve_offset("10 + r + g", &scope);
        assert!(doubled.is_err(), "two slot terms must fail: {doubled:?}");
        Ok(())
    }

    #[test]
    fn resolves_record_bases_with_slot_and_override() -> TestResult {
        let constants = HashMap::new();
        let slots = [slot("av", 8192)];
        let overrides = [("m_start".to_owned(), 334_081_u64)];
        let scope = SymbolScope {
            constants: &constants,
            slots: &slots,
            overrides: &overrides,
        };
        let linear = resolve_record_base("329232 + av + 32 * A_1", &scope)?;
        assert_eq!(linear.base, 329_232);
        assert_eq!(linear.stride, 32);
        assert_eq!(linear.terms.len(), 1);
        assert_eq!(
            linear.bases(5)?,
            vec![329_232, 329_264, 329_296, 329_328, 329_360]
        );
        let piecewise = resolve_record_base("((A_1 == 4) ? 4864 : (4656 + 48 * A_1))", &scope)?;
        assert_eq!(piecewise.overrides, vec![(4, 4864)]);
        assert_eq!(piecewise.bases(5)?, vec![4656, 4704, 4752, 4800, 4864]);
        let folded = resolve_record_base("m_start + av + 96 * A_1", &scope)?;
        assert_eq!(folded.base, 334_081);
        assert_eq!(folded.stride, 96);
        assert_eq!(folded.terms.len(), 1);
        Ok(())
    }

    #[test]
    fn record_bases_reject_ambiguous_overrides_and_impossible_allocations() -> TestResult {
        let mut base = RecordBase {
            base: 0,
            stride: 0,
            overrides: Vec::new(),
            terms: Vec::new(),
        };
        assert!(base.bases(u64::MAX).is_err());
        base.overrides = vec![(0, 1), (0, 2)];
        assert!(base.bases(1).is_err());
        base.overrides = vec![(1, 2)];
        assert!(base.bases(1).is_err());
        base.overrides.clear();
        base.base = u64::MAX;
        base.stride = 1;
        assert!(base.bases(2).is_err());
        assert_eq!(base.bases(1)?, [u64::MAX]);
        assert_eq!(base.bases(0)?, Vec::<u64>::new());
        Ok(())
    }

    #[test]
    fn concrete_offsets_apply_every_term() -> TestResult {
        let address = Address {
            base: 100,
            terms: vec![Term {
                dimension: "pm_slot".to_owned(),
                stride: 8192,
            }],
        };
        assert_eq!(address.offset(&[("pm_slot", 3)])?, 100 + 3 * 8192);
        assert!(address.offset(&[]).is_err(), "missing index must fail");
        Ok(())
    }
}
