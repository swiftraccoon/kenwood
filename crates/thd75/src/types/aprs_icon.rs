//! Icon of a station on an APRS map (Menu 501).

use std::fmt;

use crate::error::ValidationError;

/// Icon of a station on the map (Menu 501, default `Person`).
///
/// APRS names an icon by two characters: a table and a symbol in it. The menu
/// has 68 icons with names, [`MENU`](Self::MENU).
///
/// The memory holds the two characters as `aprs.IconTableOverlay` and
/// `aprs.IconSymbol`, and those of the three objects (Menu 516) as
/// `aprs.ObjectList[0].ObjectTable` and `aprs.ObjectList[0].ObjectSymbol` with
/// `0` to `2`. These settings refuse the table `\`; how the radio stores an
/// icon of it is unverified.
///
/// ```
/// use kenwood_thd75::types::AprsIcon;
///
/// let icon = AprsIcon::from_chars('/', '>')?;
/// assert_eq!(icon.name(), Some("Car"));
/// assert_eq!(icon.to_string(), "Car (/>)");
/// // A digit or letter stands on an icon of the other table.
/// assert_eq!(AprsIcon::from_chars('3', '#')?.to_string(), "3#");
/// # Ok::<(), kenwood_thd75::error::ValidationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AprsIcon {
    table: AprsSymbolTable,
    code: AprsSymbolCode,
}

impl AprsIcon {
    /// The icons of the menu with their names, in its order.
    ///
    /// The two characters of each icon are those of the same menu of the
    /// TM-D750, and unverified on a TH-D75.
    pub const MENU: [(&'static str, Self); 68] = [
        ("Person", Self::icon('/', '[')),
        ("Bicycle", Self::icon('/', 'b')),
        ("Motorcycle", Self::icon('/', '<')),
        ("Car", Self::icon('/', '>')),
        ("Bus", Self::icon('/', 'U')),
        ("Railroad Engine", Self::icon('/', '=')),
        ("Home", Self::icon('/', '-')),
        ("Yagi@QTH", Self::icon('/', 'y')),
        ("KENWOOD", Self::icon('\\', 'K')),
        ("Radio", Self::icon('\\', 'Y')),
        ("RV", Self::icon('/', 'R')),
        ("Van", Self::icon('/', 'v')),
        ("Jeep", Self::icon('/', 'j')),
        ("Truck", Self::icon('/', 'k')),
        ("Truck(18-wheeler)", Self::icon('/', 'u')),
        ("Police", Self::icon('/', 'P')),
        ("Ambulance", Self::icon('/', 'a')),
        ("Fire Truck", Self::icon('/', 'f')),
        ("Canoe", Self::icon('/', 'C')),
        ("Boat", Self::icon('/', 's')),
        ("Sailboat", Self::icon('/', 'Y')),
        ("Balloon", Self::icon('/', 'O')),
        ("Glider", Self::icon('/', 'g')),
        ("Helicopter", Self::icon('/', 'X')),
        ("Aircraft", Self::icon('/', '\'')),
        ("Large Aircraft", Self::icon('/', '^')),
        ("Shuttle", Self::icon('/', 'S')),
        ("Satellite", Self::icon('\\', 'S')),
        ("Rover", Self::icon('/', 'p')),
        ("Eyeball", Self::icon('/', 'E')),
        ("Portable (Tent)", Self::icon('/', ';')),
        ("HAM Store", Self::icon('\\', 'h')),
        ("School", Self::icon('/', 'K')),
        ("Hospital", Self::icon('/', 'h')),
        ("Red Cross", Self::icon('/', '+')),
        ("Lighthouse", Self::icon('\\', 'L')),
        ("Speed Signpost", Self::icon('\\', 'm')),
        ("WorkZone", Self::icon('\\', 'j')),
        ("Wreck/Obstruction", Self::icon('\\', 'x')),
        ("Sheriff", Self::icon('/', '!')),
        ("Fire", Self::icon('/', ':')),
        ("Sunny", Self::icon('\\', 'U')),
        ("Gale Flags", Self::icon('\\', 'g')),
        ("Tornado", Self::icon('\\', 't')),
        ("National WX Service", Self::icon('/', 'W')),
        ("WX(Weather station)", Self::icon('/', '_')),
        ("Digipeater", Self::icon('/', '#')),
        ("Mic-E Repeater", Self::icon('/', 'm')),
        ("QSO Repeater", Self::icon('/', 'r')),
        ("Circle", Self::icon('\\', '0')),
        ("IRLP", Self::icon('I', '0')),
        ("EchoLink", Self::icon('E', '0')),
        ("Node", Self::icon('/', 'n')),
        ("GATEway", Self::icon('/', '&')),
        ("DF station", Self::icon('/', '\\')),
        ("Dish Antenna", Self::icon('/', '`')),
        ("PC user", Self::icon('/', 'L')),
        ("SSTV", Self::icon('/', 'T')),
        ("ATV", Self::icon('/', 'V')),
        ("BBS", Self::icon('/', 'B')),
        ("APRStt", Self::icon('\\', 'A')),
        ("RACES", Self::icon('\\', 'c')),
        ("ARRL", Self::icon('\\', 'a')),
        ("X", Self::icon('/', '.')),
        ("Triangle", Self::icon('\\', 'n')),
        ("Small Circle", Self::icon('\\', 'o')),
        ("Red Dot", Self::icon('/', '/')),
        ("Big Question Mark", Self::icon('\\', '.')),
    ];

    /// One row of [`MENU`](Self::MENU). The tests check its characters.
    const fn icon(table: char, code: char) -> Self {
        Self {
            table: AprsSymbolTable(table),
            code: AprsSymbolCode(code),
        }
    }

    /// The icon with this symbol in this table.
    #[must_use]
    pub const fn new(table: AprsSymbolTable, code: AprsSymbolCode) -> Self {
        Self { table, code }
    }

    /// The icon with these two characters.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidCharacter`] for a table or symbol that
    /// [`AprsSymbolTable`] or [`AprsSymbolCode`] refuses.
    pub fn from_chars(table: char, code: char) -> Result<Self, ValidationError> {
        Ok(Self::new(
            AprsSymbolTable::new(table)?,
            AprsSymbolCode::new(code)?,
        ))
    }

    /// The table.
    #[must_use]
    pub const fn table(self) -> AprsSymbolTable {
        self.table
    }

    /// The symbol in the table.
    #[must_use]
    pub const fn code(self) -> AprsSymbolCode {
        self.code
    }

    /// The name in the menu, `None` for an icon that the menu does not have.
    #[must_use]
    pub fn name(self) -> Option<&'static str> {
        Self::MENU
            .iter()
            .find(|(_, icon)| *icon == self)
            .map(|(name, _)| *name)
    }
}

impl fmt::Display for AprsIcon {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (table, code) = (self.table.as_char(), self.code.as_char());
        match self.name() {
            Some(name) => write!(formatter, "{name} ({table}{code})"),
            None => write!(formatter, "{table}{code}"),
        }
    }
}

/// Table of an icon: `/`, `\`, or a digit or capital letter that is drawn over
/// an icon of the table `\`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AprsSymbolTable(char);

impl AprsSymbolTable {
    /// Checks a character.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidCharacter`] unless it is `/`, `\`, `0`-`9` or
    /// `A`-`Z`.
    pub const fn new(value: char) -> Result<Self, ValidationError> {
        if matches!(value, '/' | '\\' | '0'..='9' | 'A'..='Z') {
            Ok(Self(value))
        } else {
            Err(ValidationError::InvalidCharacter {
                name: "APRS symbol table",
                value,
                detail: "must be '/', '\\', 0-9, or A-Z",
            })
        }
    }

    /// The character.
    #[must_use]
    pub const fn as_char(self) -> char {
        self.0
    }
}

/// Symbol of an icon in its table: a visible ASCII character, `!` to `~`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AprsSymbolCode(char);

impl AprsSymbolCode {
    /// Checks a character.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidCharacter`] unless it is `!` to `~`.
    pub const fn new(value: char) -> Result<Self, ValidationError> {
        if value.is_ascii_graphic() {
            Ok(Self(value))
        } else {
            Err(ValidationError::InvalidCharacter {
                name: "APRS symbol code",
                value,
                detail: "must be printable ASCII from '!' through '~'",
            })
        }
    }

    /// The character.
    #[must_use]
    pub const fn as_char(self) -> char {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use kenwood_schema::FieldValue;

    use super::*;
    use crate::memory::{PatchPlanner, menu_field};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn every_icon_of_the_menu_has_a_name_and_two_characters_of_its_own() -> TestResult {
        let names: HashSet<_> = AprsIcon::MENU.iter().map(|(name, _)| *name).collect();
        let icons: HashSet<_> = AprsIcon::MENU.iter().map(|(_, icon)| *icon).collect();
        assert_eq!((names.len(), icons.len()), (68, 68), "no two rows agree");
        for (name, icon) in AprsIcon::MENU {
            let (table, code) = (icon.table().as_char(), icon.code().as_char());
            assert_eq!(AprsIcon::from_chars(table, code)?, icon, "{name}");
            assert_eq!(icon.name(), Some(name), "{table}{code}");
        }
        Ok(())
    }

    #[test]
    fn an_icon_is_refused_only_for_characters_that_aprs_does_not_have() -> TestResult {
        for (table, code) in [('/', '&'), ('\\', 'K'), ('A', '!'), ('9', '~')] {
            let icon = AprsIcon::from_chars(table, code)?;
            assert_eq!(icon.table().as_char(), table, "{icon}");
            assert_eq!(icon.code().as_char(), code, "{icon}");
        }
        for (table, code) in [
            ('a', '!'),
            ('!', '!'),
            ('/', ' '),
            ('/', 'é'),
            ('/', '\x7f'),
        ] {
            let refused = AprsIcon::from_chars(table, code);
            assert!(
                matches!(refused, Err(ValidationError::InvalidCharacter { .. })),
                "{table}{code}: {refused:?}"
            );
        }
        Ok(())
    }

    /// The two types take each character that the settings of the memory take.
    #[test]
    fn the_types_take_what_the_settings_take() -> TestResult {
        let table = menu_field("aprs.IconTableOverlay").ok_or("no table setting")?;
        let symbol = menu_field("aprs.IconSymbol").ok_or("no symbol setting")?;
        for byte in 0..=u8::MAX {
            let stored = FieldValue::Unsigned(u64::from(byte));
            let character = char::from(byte);
            if table.plan_value(&mut PatchPlanner::new(), stored).is_ok() {
                let _table = AprsSymbolTable::new(character)?;
            }
            assert_eq!(
                symbol.plan_value(&mut PatchPlanner::new(), stored).is_ok(),
                AprsSymbolCode::new(character).is_ok(),
                "symbol {byte}"
            );
        }
        Ok(())
    }
}
