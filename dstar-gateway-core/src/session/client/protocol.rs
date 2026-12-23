//! The protocols as types.

use crate::types::ProtocolKind;

/// A protocol as a type: [`DPlus`], [`DExtra`] or [`Dcs`].
///
/// It is the first parameter of [`Session`](super::Session). No other type can
/// implement it.
pub trait Protocol: sealed::Sealed + Copy + Send + Sync + 'static {
    /// The protocol as a value.
    const KIND: ProtocolKind;
}

mod sealed {
    pub trait Sealed {}
}

/// [`ProtocolKind::DPlus`] as a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DPlus;

/// [`ProtocolKind::DExtra`] as a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DExtra;

/// [`ProtocolKind::Dcs`] as a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Dcs;

impl sealed::Sealed for DPlus {}
impl Protocol for DPlus {
    const KIND: ProtocolKind = ProtocolKind::DPlus;
}

impl sealed::Sealed for DExtra {}
impl Protocol for DExtra {
    const KIND: ProtocolKind = ProtocolKind::DExtra;
}

impl sealed::Sealed for Dcs {}
impl Protocol for Dcs {
    const KIND: ProtocolKind = ProtocolKind::Dcs;
}

/// A protocol without a login: [`DExtra`] or [`Dcs`].
///
/// A [`Session`](super::Session) for `DPlus` has to take the answer of the
/// login server before it can ask for the link.
pub trait NoAuthRequired: Protocol {}
impl NoAuthRequired for DExtra {}
impl NoAuthRequired for Dcs {}

#[cfg(test)]
mod tests {
    use super::*;

    // Reading `KIND` through a function makes the comparison a runtime check;
    // clippy rejects an assertion on two constants.
    const fn kind_of<P: Protocol>() -> ProtocolKind {
        P::KIND
    }

    #[test]
    fn every_marker_names_its_protocol() {
        assert_eq!(kind_of::<DPlus>(), ProtocolKind::DPlus);
        assert_eq!(kind_of::<DExtra>(), ProtocolKind::DExtra);
        assert_eq!(kind_of::<Dcs>(), ProtocolKind::Dcs);
    }
}
