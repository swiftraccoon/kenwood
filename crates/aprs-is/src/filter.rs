//! Filters: what a server sends.

use checked_newtype::{
    checked_string_traits, checked_value_traits, finite_float_traits, forward_formats,
};
use nmea_codec::Position;

use crate::{AprsIsIdentity, QConstruct};

/// What is wrong with a filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FilterError {
    /// The radius is not above 0, or not finite.
    #[error("filter distance must be finite and positive")]
    InvalidDistance,
    /// There is no name, or a name is empty, too long, or has a slash, a space
    /// or a character that is not printable ASCII.
    #[error("filter patterns require nonempty ASCII names without slash or whitespace")]
    InvalidPatterns,
    /// There is no packet type, or a letter is not one of `poimqstunw`.
    #[error("filter types must be selected from poimqstunw")]
    InvalidTypes,
    /// A symbol is a slash, a space or not printable ASCII.
    #[error("symbol selectors must be printable ASCII; encode slash as vertical bar")]
    InvalidSymbols,
    /// An overlay is no digit or capital letter.
    #[error("filter overlays must be ASCII digits or uppercase letters")]
    InvalidOverlays,
    /// The text of a clause is empty, or has a space or a character that is not
    /// printable ASCII.
    #[error("a raw filter extension must be one nonempty ASCII clause")]
    InvalidExtension,
    /// There is no Q-construct.
    #[error("a Q-construct filter must select at least one construct")]
    EmptyQConstructs,
    /// The first corner of an area is south or east of the second one.
    #[error("filter area requires north >= south and west <= east")]
    ReversedArea,
    /// A clause stands behind an `os/` clause.
    #[error("a strict-object filter must be the final clause")]
    StrictObjectOrder,
    /// There are more than nine clauses of one kind: `r/`, `a/` or `f/`.
    #[error("filter expression exceeds a nine-clause spatial limit")]
    SpatialLimit,
    /// The filter is longer than a line can be.
    #[error("filter expression exceeds the APRS-IS line bound")]
    TooLong,
}

/// The radius of a filter in kilometers, above 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterDistance(f64);

impl FilterDistance {
    /// Make a radius of `kilometers`.
    ///
    /// # Errors
    ///
    /// Returns [`FilterError::InvalidDistance`] if it is not above 0, or not
    /// finite.
    pub fn new(kilometers: f64) -> Result<Self, FilterError> {
        if !kilometers.is_finite() || kilometers <= 0.0 {
            return Err(FilterError::InvalidDistance);
        }
        Ok(Self(kilometers))
    }

    /// Return the radius in kilometers.
    #[must_use]
    pub const fn kilometers(self) -> f64 {
        self.0
    }
}

checked_value_traits!(FilterDistance, f64, kilometers, FilterError);
finite_float_traits!(FilterDistance, kilometers);
forward_formats!(FilterDistance, kilometers: Display, LowerExp, UpperExp);

/// One or more names for a filter. An asterisk stands for any characters.
///
/// In the name of an object a slash is written as `|` and an asterisk as `~`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FilterPatterns(Vec<String>);

impl FilterPatterns {
    /// Make a list of names.
    ///
    /// # Errors
    ///
    /// Returns [`FilterError::InvalidPatterns`] for an empty list, and for a
    /// name that is empty, has more than 512 bytes, or has a slash, a space or a
    /// character that is not printable ASCII.
    pub fn new<I, S>(patterns: I) -> Result<Self, FilterError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let patterns: Vec<String> = patterns.into_iter().map(Into::into).collect();
        if patterns.is_empty()
            || patterns.iter().any(|pattern| {
                !(1..=crate::MAX_IS_LINE_BYTES).contains(&pattern.len())
                    || pattern
                        .bytes()
                        .any(|byte| !byte.is_ascii_graphic() || byte == b'/')
            })
        {
            return Err(FilterError::InvalidPatterns);
        }
        Ok(Self(patterns))
    }

    /// Return the names.
    #[must_use]
    pub fn patterns(&self) -> &[String] {
        &self.0
    }

    /// Go through the names.
    pub fn iter(&self) -> std::slice::Iter<'_, String> {
        self.0.iter()
    }
}

impl AsRef<[String]> for FilterPatterns {
    fn as_ref(&self) -> &[String] {
        self.patterns()
    }
}

impl IntoIterator for FilterPatterns {
    type Item = String;
    type IntoIter = std::vec::IntoIter<String>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'patterns> IntoIterator for &'patterns FilterPatterns {
    type Item = &'patterns String;
    type IntoIter = std::slice::Iter<'patterns, String>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl TryFrom<Vec<String>> for FilterPatterns {
    type Error = FilterError;
    fn try_from(value: Vec<String>) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// The packet types of a filter, one or more of the letters `poimqstunw`. The
/// [server](https://www.aprs-is.net/javAPRSFilter.aspx) gives their meaning.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FilterTypes(String);

impl FilterTypes {
    /// Make a list of packet types.
    ///
    /// # Errors
    ///
    /// Returns [`FilterError::InvalidTypes`] for no letter or another one.
    pub fn new(types: &str) -> Result<Self, FilterError> {
        Self::validate(types)?;
        Ok(Self(types.to_owned()))
    }

    fn validate(types: &str) -> Result<(), FilterError> {
        if types.is_empty() || !types.bytes().all(|byte| b"poimqstunw".contains(&byte)) {
            return Err(FilterError::InvalidTypes);
        }
        Ok(())
    }

    /// Return the letters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The symbols of a filter, one character each, or none. A slash is written as
/// `|`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FilterSymbols(String);

impl FilterSymbols {
    /// Make a list of symbols.
    ///
    /// # Errors
    ///
    /// Returns [`FilterError::InvalidSymbols`] for a slash, a space or a
    /// character that is not printable ASCII.
    pub fn new(symbols: &str) -> Result<Self, FilterError> {
        Self::validate(symbols)?;
        Ok(Self(symbols.to_owned()))
    }

    fn validate(symbols: &str) -> Result<(), FilterError> {
        if symbols
            .bytes()
            .any(|byte| !byte.is_ascii_graphic() || byte == b'/')
        {
            return Err(FilterError::InvalidSymbols);
        }
        Ok(())
    }

    /// Return the characters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The symbol overlays of a filter, one digit or capital letter each, or none.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FilterOverlays(String);

impl FilterOverlays {
    /// Make a list of overlays.
    ///
    /// # Errors
    ///
    /// Returns [`FilterError::InvalidOverlays`] for another character.
    pub fn new(overlays: &str) -> Result<Self, FilterError> {
        Self::validate(overlays)?;
        Ok(Self(overlays.to_owned()))
    }

    fn validate(overlays: &str) -> Result<(), FilterError> {
        if overlays
            .bytes()
            .any(|byte| !byte.is_ascii_uppercase() && !byte.is_ascii_digit())
        {
            return Err(FilterError::InvalidOverlays);
        }
        Ok(())
    }

    /// Return the characters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One or more Q-constructs for a filter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FilterQConstructs(Vec<QConstruct>);

impl FilterQConstructs {
    /// Make a list of Q-constructs.
    ///
    /// # Errors
    ///
    /// Returns [`FilterError::EmptyQConstructs`] for none.
    pub fn new(constructs: impl IntoIterator<Item = QConstruct>) -> Result<Self, FilterError> {
        let constructs: Vec<_> = constructs.into_iter().collect();
        if constructs.is_empty() {
            return Err(FilterError::EmptyQConstructs);
        }
        Ok(Self(constructs))
    }

    /// Return the Q-constructs.
    #[must_use]
    pub fn constructs(&self) -> &[QConstruct] {
        &self.0
    }

    /// Go through the Q-constructs.
    pub fn iter(&self) -> std::slice::Iter<'_, QConstruct> {
        self.0.iter()
    }
}

impl AsRef<[QConstruct]> for FilterQConstructs {
    fn as_ref(&self) -> &[QConstruct] {
        self.constructs()
    }
}

impl IntoIterator for FilterQConstructs {
    type Item = QConstruct;
    type IntoIter = std::vec::IntoIter<QConstruct>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'constructs> IntoIterator for &'constructs FilterQConstructs {
    type Item = &'constructs QConstruct;
    type IntoIter = std::slice::Iter<'constructs, QConstruct>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl TryFrom<Vec<QConstruct>> for FilterQConstructs {
    type Error = FilterError;
    fn try_from(value: Vec<QConstruct>) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// The text of one clause. Whether the server understands it is not checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FilterExtension(String);

impl FilterExtension {
    /// Make a clause of text.
    ///
    /// # Errors
    ///
    /// Returns [`FilterError::InvalidExtension`] for an empty text, a space or a
    /// character that is not printable ASCII, and [`FilterError::TooLong`] above
    /// 512 bytes.
    pub fn new(clause: &str) -> Result<Self, FilterError> {
        Self::validate(clause)?;
        Ok(Self(clause.to_owned()))
    }

    fn validate(clause: &str) -> Result<(), FilterError> {
        if clause.is_empty() || clause.bytes().any(|byte| !byte.is_ascii_graphic()) {
            return Err(FilterError::InvalidExtension);
        }
        if clause.len() > crate::MAX_IS_LINE_BYTES {
            return Err(FilterError::TooLong);
        }
        Ok(())
    }

    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(FilterTypes, FilterError);
checked_string_traits!(FilterSymbols, FilterError);
checked_string_traits!(FilterOverlays, FilterError);
checked_string_traits!(FilterExtension, FilterError);

/// An area between two parallels and two meridians. It does not cross the
/// longitude of 180 degrees; use two areas there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilterArea {
    north_west: Position,
    south_east: Position,
}

impl FilterArea {
    /// Make the area between two corners.
    ///
    /// # Errors
    ///
    /// Returns [`FilterError::ReversedArea`] if the first corner is south or
    /// east of the second one.
    pub fn new(north_west: Position, south_east: Position) -> Result<Self, FilterError> {
        if north_west.latitude < south_east.latitude || north_west.longitude > south_east.longitude
        {
            return Err(FilterError::ReversedArea);
        }
        Ok(Self {
            north_west,
            south_east,
        })
    }

    /// Return the north-west corner.
    #[must_use]
    pub const fn north_west(self) -> Position {
        self.north_west
    }

    /// Return the south-east corner.
    #[must_use]
    pub const fn south_east(self) -> Position {
        self.south_east
    }
}

/// Write a place as latitude and longitude in degrees, with a slash between.
fn degrees(position: Position) -> String {
    format!(
        "{}/{}",
        position.latitude.degrees(),
        position.longitude.degrees()
    )
}

/// One clause of a [filter](https://www.aprs-is.net/javAPRSFilter.aspx).
///
/// The server sends the packets that one of the clauses asks for, without those
/// that a [`Self::Negated`] clause leaves out. What it sends of itself, such as
/// messages for the station, does not depend on the filter.
///
/// ```
/// use aprs_is::{AprsIsFilter, FilterDistance, FilterPatterns};
/// use nmea_codec::Position;
///
/// let around = AprsIsFilter::Range {
///     center: Position::new(35.25, -97.75)?,
///     distance_km: FilterDistance::new(100.0)?,
/// };
/// let objects = AprsIsFilter::StrictObject(FilterPatterns::new(["FIRE*", "EMS*"])?);
/// let filter = AprsIsFilter::join([&around, &objects])?;
/// assert_eq!(filter, "r/35.25/-97.75/100 os/FIRE*/EMS*");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// [`AprsIsConfig::with_filter`](crate::AprsIsConfig::with_filter) takes such a
/// list of clauses.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum AprsIsFilter {
    /// `r/lat/lon/km`: positions around a place.
    Range {
        /// The place.
        center: Position,
        /// The radius.
        distance_km: FilterDistance,
    },
    /// `a/north/west/south/east`: positions in an area.
    Area(FilterArea),
    /// `p/...`: packets from callsigns that begin with one of these.
    Prefix(FilterPatterns),
    /// `b/...`: packets from these stations.
    Budlist(FilterPatterns),
    /// `o/...`: objects with these names.
    Object(FilterPatterns),
    /// `os/...`: objects and items with these names. It has to be the last
    /// clause.
    StrictObject(FilterPatterns),
    /// `t/...`: packets of these types.
    Type(FilterTypes),
    /// `t/types/call/km`: packets of these types around a station.
    TypeAround {
        /// The types.
        types: FilterTypes,
        /// The station.
        callsign: AprsIsIdentity,
        /// The radius.
        distance_km: FilterDistance,
    },
    /// `s/primary/alternate/overlays`: packets with these symbols.
    Symbol {
        /// Symbols of the primary table.
        primary: FilterSymbols,
        /// Symbols of the alternate table.
        alternate: FilterSymbols,
        /// Overlays.
        overlay: FilterOverlays,
    },
    /// `d/...`: packets that these digipeaters have repeated.
    Digi(FilterPatterns),
    /// `e/...`: packets with one of these names behind the Q-construct.
    Entry(FilterPatterns),
    /// `q/...`: packets with these Q-constructs.
    QConstruct(FilterQConstructs),
    /// `q//I`: positions of the gateways that `qAr`, `qAo` and `qAR` name.
    IgatePositions,
    /// `m/km`: positions around the last one of this station.
    MyRange {
        /// The radius.
        distance_km: FilterDistance,
    },
    /// `g/...`: messages to these stations or groups.
    Group(FilterPatterns),
    /// `f/call/km`: positions around the last one of another station.
    Friend {
        /// The other station.
        callsign: AprsIsIdentity,
        /// The radius.
        distance_km: FilterDistance,
    },
    /// `u/...`: packets with these destinations.
    Unproto(FilterPatterns),
    /// A clause with `-` in front of it: the server leaves its packets out. Two
    /// of them cancel each other.
    Negated(Box<Self>),
    /// A clause as text.
    Raw(FilterExtension),
}

impl AprsIsFilter {
    /// Make a clause of text, for a form that this type does not have.
    ///
    /// # Errors
    ///
    /// As [`FilterExtension::new`].
    pub fn raw(clause: &str) -> Result<Self, FilterError> {
        Ok(Self::Raw(FilterExtension::new(clause)?))
    }

    /// Make the clause that leaves out what `inner` asks for, or the other way
    /// round.
    #[must_use]
    pub fn negated(inner: Self) -> Self {
        if let Self::Negated(inner) = inner {
            *inner
        } else {
            Self::Negated(Box::new(inner))
        }
    }

    /// Return the text of the clause.
    #[must_use]
    pub fn to_wire(&self) -> String {
        match self {
            Self::Range {
                center,
                distance_km,
            } => format!("r/{}/{distance_km}", degrees(*center)),
            Self::Area(area) => {
                format!(
                    "a/{}/{}",
                    degrees(area.north_west),
                    degrees(area.south_east)
                )
            }
            Self::Prefix(parts) => format!("p/{}", parts.0.join("/")),
            Self::Budlist(parts) => format!("b/{}", parts.0.join("/")),
            Self::Object(parts) => format!("o/{}", parts.0.join("/")),
            Self::StrictObject(parts) => format!("os/{}", parts.0.join("/")),
            Self::Type(types) => format!("t/{}", types.as_str()),
            Self::TypeAround {
                types,
                callsign,
                distance_km,
            } => format!("t/{}/{callsign}/{distance_km}", types.as_str()),
            Self::Symbol {
                primary,
                alternate,
                overlay,
            } => format!(
                "s/{}/{}/{}",
                primary.as_str(),
                alternate.as_str(),
                overlay.as_str()
            ),
            Self::Digi(parts) => format!("d/{}", parts.0.join("/")),
            Self::Entry(parts) => format!("e/{}", parts.0.join("/")),
            Self::QConstruct(constructs) => {
                let letters: String = constructs
                    .0
                    .iter()
                    .filter_map(|construct| construct.as_str().chars().last())
                    .collect();
                format!("q/{letters}")
            }
            Self::IgatePositions => "q//I".to_owned(),
            Self::MyRange { distance_km } => format!("m/{distance_km}"),
            Self::Group(parts) => format!("g/{}", parts.0.join("/")),
            Self::Friend {
                callsign,
                distance_km,
            } => format!("f/{callsign}/{distance_km}"),
            Self::Unproto(parts) => format!("u/{}", parts.0.join("/")),
            Self::Negated(inner) => {
                let wire = inner.to_wire();
                wire.strip_prefix('-')
                    .map_or_else(|| format!("-{wire}"), str::to_owned)
            }
            Self::Raw(extension) => extension.as_str().to_owned(),
        }
    }

    /// Return the text of a filter, the clauses with a space between them.
    ///
    /// # Errors
    ///
    /// Returns [`FilterError::StrictObjectOrder`] for a clause behind
    /// [`Self::StrictObject`], [`FilterError::SpatialLimit`] for more than nine
    /// clauses of one of the kinds `r/`, `a/` and `f/`, and
    /// [`FilterError::TooLong`] above 512 bytes.
    pub fn join<'filters, I>(filters: I) -> Result<String, FilterError>
    where
        I: IntoIterator<Item = &'filters Self>,
    {
        let mut expression = String::new();
        let mut strict_seen = false;
        let mut spatial_counts = [0_u8; 3];
        for filter in filters {
            if strict_seen {
                return Err(FilterError::StrictObjectOrder);
            }
            let wire = filter.to_wire();
            let body = wire.strip_prefix('-').unwrap_or(&wire);
            strict_seen = body.starts_with("os/");
            let counter = match body.split('/').next() {
                Some("r") => spatial_counts.get_mut(0),
                Some("a") => spatial_counts.get_mut(1),
                Some("f") => spatial_counts.get_mut(2),
                _ => None,
            };
            if let Some(counter) = counter {
                *counter += 1;
                if *counter > 9 {
                    return Err(FilterError::SpatialLimit);
                }
            }
            if !expression.is_empty() {
                expression.push(' ');
            }
            if expression.len().saturating_add(wire.len()) > crate::MAX_IS_LINE_BYTES {
                return Err(FilterError::TooLong);
            }
            expression.push_str(&wire);
        }
        Ok(expression)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AprsIsAddressField;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn places_are_sent_in_degrees_and_distances_in_kilometers() -> TestResult {
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -1.0] {
            assert_eq!(
                FilterDistance::new(invalid),
                Err(FilterError::InvalidDistance),
                "{invalid}"
            );
        }
        let range = AprsIsFilter::Range {
            center: Position::new(35.25, -97.75)?,
            distance_km: FilterDistance::new(100.0)?,
        };
        assert_eq!(
            range.to_wire(),
            "r/35.25/-97.75/100",
            "latitude, longitude and kilometers"
        );
        let north_west = Position::new(2.0, -2.5)?;
        let south_east = Position::new(1.0, -1.0)?;
        let area = FilterArea::new(north_west, south_east)?;
        assert_eq!(area.north_west(), north_west, "first corner");
        assert_eq!(area.south_east(), south_east, "second corner");
        assert_eq!(
            AprsIsFilter::Area(area).to_wire(),
            "a/2/-2.5/1/-1",
            "both corners in their order"
        );
        // South of the other corner, and east of it.
        for corner in [Position::new(0.0, -2.5)?, Position::new(2.0, 0.0)?] {
            assert_eq!(
                FilterArea::new(corner, south_east),
                Err(FilterError::ReversedArea),
                "{corner}"
            );
        }
        Ok(())
    }

    #[test]
    fn names_types_and_symbols_are_checked_and_written_as_clauses() -> TestResult {
        let patterns = FilterPatterns::new(["KK", "W1*"])?;
        for (filter, expected) in [
            (AprsIsFilter::Prefix(patterns.clone()), "p/KK/W1*"),
            (AprsIsFilter::Budlist(patterns.clone()), "b/KK/W1*"),
            (AprsIsFilter::Object(patterns.clone()), "o/KK/W1*"),
            (AprsIsFilter::Digi(patterns.clone()), "d/KK/W1*"),
            (AprsIsFilter::Entry(patterns.clone()), "e/KK/W1*"),
            (AprsIsFilter::Group(patterns.clone()), "g/KK/W1*"),
            (AprsIsFilter::Unproto(patterns), "u/KK/W1*"),
        ] {
            assert_eq!(filter.to_wire(), expected);
        }
        assert_eq!(
            AprsIsFilter::Type(FilterTypes::new("poimqstunw")?).to_wire(),
            "t/poimqstunw"
        );
        for invalid in ["", "c", "po/m", "p o", "é"] {
            assert!(FilterTypes::new(invalid).is_err());
        }
        for invalid in ["", "NAME/next", "bad name", "é"] {
            assert!(FilterPatterns::new([invalid]).is_err());
        }
        assert_eq!(
            FilterPatterns::new(["ABCDEFGHI*"])?.patterns(),
            &["ABCDEFGHI*".to_owned()]
        );
        assert!(FilterPatterns::new(["X".repeat(crate::MAX_IS_LINE_BYTES + 1)]).is_err());
        assert!(FilterPatterns::new(std::iter::empty::<String>()).is_err());
        let symbol = AprsIsFilter::Symbol {
            primary: FilterSymbols::new(">|")?,
            alternate: FilterSymbols::default(),
            overlay: FilterOverlays::new("T1")?,
        };
        assert_eq!(symbol.to_wire(), "s/>|//T1");
        assert!(FilterSymbols::new("/").is_err());
        assert!(FilterOverlays::new("a").is_err());
        Ok(())
    }

    #[test]
    fn station_qconstruct_and_extension_forms() -> TestResult {
        let callsign = AprsIsIdentity::new("N0CALL", AprsIsAddressField::Source)?;
        let radius = FilterDistance::new(50.0)?;
        assert_eq!(
            AprsIsFilter::TypeAround {
                types: FilterTypes::new("po")?,
                callsign: callsign.clone(),
                distance_km: radius
            }
            .to_wire(),
            "t/po/N0CALL/50"
        );
        assert_eq!(
            AprsIsFilter::Friend {
                callsign,
                distance_km: radius
            }
            .to_wire(),
            "f/N0CALL/50"
        );
        assert_eq!(
            AprsIsFilter::MyRange {
                distance_km: radius
            }
            .to_wire(),
            "m/50"
        );
        assert_eq!(
            AprsIsFilter::QConstruct(FilterQConstructs::new([QConstruct::QAr, QConstruct::QAR])?)
                .to_wire(),
            "q/rR"
        );
        assert!(FilterQConstructs::new([]).is_err());
        assert_eq!(AprsIsFilter::IgatePositions.to_wire(), "q//I");
        assert_eq!(AprsIsFilter::raw("vendor/one")?.to_wire(), "vendor/one");
        for invalid in ["", "m/1\r\nforged", "m/1 t/p", "m/1\0"] {
            assert!(AprsIsFilter::raw(invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn joining_checks_order_limits_and_nested_negation() -> TestResult {
        let strict = AprsIsFilter::StrictObject(FilterPatterns::new(["FIRE", "EMS"])?);
        let ordinary = AprsIsFilter::Type(FilterTypes::new("p")?);
        assert_eq!(AprsIsFilter::join([&ordinary, &strict])?, "t/p os/FIRE/EMS");
        assert_eq!(
            AprsIsFilter::join([&strict, &ordinary]),
            Err(FilterError::StrictObjectOrder)
        );
        assert_eq!(
            AprsIsFilter::join([&strict, &strict]),
            Err(FilterError::StrictObjectOrder)
        );
        let spatial = AprsIsFilter::raw("r/1/2/3")?;
        assert!(AprsIsFilter::join(std::iter::repeat_n(&spatial, 9)).is_ok());
        assert_eq!(
            AprsIsFilter::join(std::iter::repeat_n(&spatial, 10)),
            Err(FilterError::SpatialLimit)
        );
        let negated = AprsIsFilter::negated(ordinary.clone());
        assert_eq!(negated.to_wire(), "-t/p");
        assert_eq!(AprsIsFilter::negated(negated).to_wire(), ordinary.to_wire());
        assert_eq!(
            AprsIsFilter::Negated(Box::new(AprsIsFilter::Negated(Box::new(ordinary)))).to_wire(),
            "t/p"
        );
        Ok(())
    }
}
