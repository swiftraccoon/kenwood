//! The APRS icons the radio offers by name.

use super::typed::squeeze;
use crate::memory::position::PositionSymbol;

/// An APRS icon: the name the radio shows and the two characters sent for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icon {
    name: &'static str,
    code: &'static str,
}

impl Icon {
    /// The 68 icons of the radio's menu, in its order.
    pub const ALL: &'static [Self] = &[
        Self::new("Person", "/["),
        Self::new("Bicycle", "/b"),
        Self::new("Motorcycle", "/<"),
        Self::new("Car", "/>"),
        Self::new("Bus", "/U"),
        Self::new("Railroad Engine", "/="),
        Self::new("Home", "/-"),
        Self::new("Yagi@QTH", "/y"),
        Self::new("KENWOOD", "\\K"),
        Self::new("Radio", "\\Y"),
        Self::new("RV", "/R"),
        Self::new("Van", "/v"),
        Self::new("Jeep", "/j"),
        Self::new("Truck", "/k"),
        Self::new("Truck (18-wheeler)", "/u"),
        Self::new("Police", "/P"),
        Self::new("Ambulance", "/a"),
        Self::new("Fire Truck", "/f"),
        Self::new("Canoe", "/C"),
        Self::new("Boat", "/s"),
        Self::new("Sailboat", "/Y"),
        Self::new("Balloon", "/O"),
        Self::new("Glider", "/g"),
        Self::new("Helicopter", "/X"),
        Self::new("Aircraft", "/'"),
        Self::new("Large Aircraft", "/^"),
        Self::new("Shuttle", "/S"),
        Self::new("Satellite", "\\S"),
        Self::new("Rover", "/p"),
        Self::new("Eyeball", "/E"),
        Self::new("Portable (Tent)", "/;"),
        Self::new("HAM Store", "\\h"),
        Self::new("School", "/K"),
        Self::new("Hospital", "/h"),
        Self::new("Red Cross", "/+"),
        Self::new("Lighthouse", "\\L"),
        Self::new("Speed Signpost", "\\m"),
        Self::new("WorkZone", "\\j"),
        Self::new("Wreck/Obstruction", "\\x"),
        Self::new("Sheriff", "/!"),
        Self::new("Fire", "/:"),
        Self::new("Sunny", "\\U"),
        Self::new("Gale Flags", "\\g"),
        Self::new("Tornado", "\\t"),
        Self::new("National WX Service Site", "/W"),
        Self::new("WX", "/_"),
        Self::new("Digipeater", "/#"),
        Self::new("Mic-E Repeater", "/m"),
        Self::new("QSO Repeater", "/r"),
        Self::new("Circle", "\\0"),
        Self::new("IRLP", "I0"),
        Self::new("EchoLink", "E0"),
        Self::new("Node", "/n"),
        Self::new("GATEway", "/&"),
        Self::new("DF station", "/\\"),
        Self::new("Dish Antenna", "/`"),
        Self::new("PC user", "/L"),
        Self::new("SSTV", "/T"),
        Self::new("ATV", "/V"),
        Self::new("BBS", "/B"),
        Self::new("APRStt", "\\A"),
        Self::new("RACES", "\\c"),
        Self::new("ARRL", "\\a"),
        Self::new("X", "/."),
        Self::new("Triangle", "\\n"),
        Self::new("Small Circle", "\\o"),
        Self::new("Red Dot", "//"),
        Self::new("Big Question Mark", "\\."),
    ];

    const fn new(name: &'static str, code: &'static str) -> Self {
        Self { name, code }
    }

    /// The name the radio shows, such as `Car`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// The table character and the symbol character, such as `/>`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        self.code
    }
}

/// The table and the symbol character of an icon, as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Code {
    pub(super) table: u8,
    pub(super) symbol: u8,
}

impl Code {
    /// The name and the two characters, or the characters alone for an icon
    /// the radio has no name for; `None` when they are not printable.
    pub(super) fn show(self) -> Option<String> {
        let code = PositionSymbol::new(self.table, self.symbol)
            .ok()?
            .to_string();
        let named = Icon::ALL.iter().find(|icon| icon.code == code);
        Some(named.map_or_else(|| code.clone(), |icon| format!("{} ({code})", icon.name)))
    }

    /// Read a name, the two characters, or both as [`Self::show`] writes them.
    pub(super) fn parse(typed: &str) -> Option<Self> {
        let typed = typed.trim();
        let name = squeeze(typed);
        let named = Icon::ALL.iter().find(|icon| {
            squeeze(icon.name) == name || format!("{} ({})", icon.name, icon.code) == typed
        });
        let [table, symbol] = *named.map_or(typed, |icon| icon.code).as_bytes() else {
            return None;
        };
        let known_table =
            matches!(table, b'/' | b'\\') || table.is_ascii_digit() || table.is_ascii_uppercase();
        (known_table && symbol.is_ascii_graphic()).then_some(Self { table, symbol })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_icon_is_found_by_name_and_by_its_characters() {
        assert_eq!(Icon::ALL.len(), 68);
        let names: HashSet<String> = Icon::ALL.iter().map(|icon| squeeze(icon.name)).collect();
        let codes: HashSet<&str> = Icon::ALL.iter().map(|icon| icon.code).collect();
        assert_eq!((names.len(), codes.len()), (68, 68), "no two icons agree");
        for icon in Icon::ALL {
            let code = Code::parse(icon.code());
            assert_eq!(Code::parse(icon.name()), code, "{icon:?}");
            assert_eq!(
                code.and_then(Code::show),
                Some(format!("{} ({})", icon.name(), icon.code())),
                "{icon:?}"
            );
            assert_eq!(
                code.and_then(Code::show)
                    .and_then(|shown| Code::parse(&shown)),
                code,
                "{icon:?}"
            );
        }
    }

    #[test]
    fn an_icon_without_a_name_is_its_two_characters() {
        let overlay = Code {
            table: b'3',
            symbol: b'#',
        };
        assert_eq!(Code::parse("3#"), Some(overlay));
        assert_eq!(overlay.show().as_deref(), Some("3#"));
        assert_eq!(Code::parse("truck (18-WHEELER)"), Code::parse("/u"));
        assert_eq!(Code::parse(" /> "), Code::parse("Car"));
        for refused in [
            "",
            "/",
            "Spaceship",
            "a#",
            "/\u{7f}",
            "/ ",
            "Car (/k)",
            "/>>",
        ] {
            assert_eq!(Code::parse(refused), None, "{refused:?}");
        }
    }
}
