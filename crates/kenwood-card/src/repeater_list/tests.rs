use proptest::prelude::*;

use super::*;
use crate::field::{FieldValue, Unrecognized};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const HEADER: &str = "Wn\tWorld Region\tCn\tCountry\tGn\tGroup\tCallsign\tGateway\tLockout\t\
    Name\tSub Name\tFrequency\tShift\tOffset\tMode\tUplink Tone\tDownlink Tone\tPosition\t\
    Lat DD\tLat MM.mm\tN/S\tLon DDD\tLon MM.mm\tE/W\tTime Zone\tTH-D74A\tTH-D74E\tTH-D74\t\
    Aux 1\tAux 2\tAux 3";
const REPEATER: &str = "4\tNorth America\t1\tUnited States\t7\tConnecticut\tN0CALL B\tN0CALL G\t\
    Off\tHilltop\tNewington\t441.7\t+\t5\tDigital\tOff\tOff\tExact\t41\t30\tN\t72\t15.5\tW\t\
    -05:00\tOn\tOff\tOff\tUSA\tCT\t";
const SIMPLEX: &str = "1\tAsia\t1\tJapan\t11\tSimplex\tDIRECT\tDIRECT\tOff\t145.300MHz\tDV\t\
    145.3\tOff\t0\tDigital\tOff\tOff\tInvalid\t0\t0\tN\t0\t0\tE\t+09:00\tOff\tOff\tOn\tJPN\t\
    SMP\treserved";

/// A file with this header and these rows.
fn file(header: &str, rows: &[&str]) -> String {
    [&[header], rows, &[""]].concat().join("\r\n")
}

#[test]
fn a_row_has_the_values_of_its_cells() -> TestResult {
    let file = file(HEADER, &[SIMPLEX, REPEATER]);
    let list = RepeaterList::parse(file.as_bytes())?;
    list.check()?;
    let [simplex, row] = list.rows() else {
        return Err("two rows".into());
    };

    let repeater = &simplex.repeater;
    assert_eq!(repeater.callsign.text(), "DIRECT", "no repeater");
    assert_eq!(repeater.shift.value(), Some(Shift::Off), "and no shift");
    let accuracy = repeater.position.accuracy.value();
    assert_eq!(accuracy, Some(PositionAccuracy::Invalid), "no position");
    assert_eq!(simplex.aux_3, "reserved", "the last column");

    let place = |place: &Place| {
        (
            place.number.value().map(PlaceNumber::get),
            place.name.to_string(),
        )
    };
    assert_eq!(
        place(&row.world_region),
        (Some(4), "North America".into()),
        "region"
    );
    assert_eq!(
        place(&row.country),
        (Some(1), "United States".into()),
        "country"
    );
    assert_eq!(place(&row.group), (Some(7), "Connecticut".into()), "group");
    let repeater = &row.repeater;
    assert_eq!(
        repeater.callsign.value(),
        Some("N0CALL B".parse()?),
        "callsign"
    );
    let gateway = repeater.gateway.value().and_then(Gateway::callsign);
    assert_eq!(gateway, Some("N0CALL G".parse()?), "gateway");
    assert_eq!(repeater.lockout.value(), Some(Switch::Off), "lockout");
    assert_eq!(repeater.name, "Hilltop", "name");
    assert_eq!(repeater.sub_name, "Newington", "second name");
    assert_eq!(
        repeater.frequency.value().map(Frequency::hertz),
        Some(441_700_000),
        "frequency"
    );
    assert_eq!(repeater.shift.value(), Some(Shift::Plus), "shift");
    assert_eq!(
        repeater.offset.value().map(Offset::hertz),
        Some(5_000_000),
        "offset"
    );
    assert_eq!(repeater.mode.value(), Some(RepeaterMode::Digital), "mode");
    let position = &repeater.position;
    assert_eq!(
        position.accuracy.value(),
        Some(PositionAccuracy::Exact),
        "accuracy"
    );
    assert_eq!(position.latitude.in_degrees(), Some(41.5), "latitude");
    let longitude = &position.longitude;
    assert_eq!(
        longitude.degrees.value().map(Degrees::get),
        Some(72),
        "whole degrees"
    );
    let minutes = longitude.minutes.value().map(Minutes::ten_thousandths);
    assert_eq!(minutes, Some(155_000), "minutes");
    assert_eq!(
        longitude.hemisphere.value(),
        Some(EastWest::West),
        "side of the earth"
    );
    assert_eq!(
        repeater.time_zone.value().map(UtcOffset::minutes),
        Some(-300),
        "time zone"
    );
    assert!(row.models.include(Market::Americas), "for the Americas");
    assert!(!row.models.include(Market::Europe), "not for Europe");
    assert_eq!(
        (row.aux_1.as_str(), row.aux_2.as_str()),
        ("USA", "CT"),
        "voice codes"
    );
    Ok(())
}

/// The cells that `list` reports, by column.
fn reported<R: crate::Row>(list: &Table<R>) -> Vec<Unrecognized> {
    list.unrecognized().collect()
}

#[test]
fn an_unknown_value_costs_no_row() -> TestResult {
    let columns: Vec<&str> = HEADER.split('\t').collect();
    for (column, unknown, known) in [
        ("Wn", &["0", "", "one", "65536"][..], &["6", "65535"][..]),
        ("Cn", &["0", "-1"], &["001"]),
        ("Gn", &["0", "1.0"], &["300"]),
        ("Callsign", &["", "N0CALL BC"], &["DIRECT", "CQCQCQ"]),
        ("Gateway", &["   ", "N0CALL GG"], &["", "N0CALL G"]),
        ("Lockout", &["", "off", "1"], &["On"]),
        (
            "Frequency",
            &["", "0", "4.3432e2", "434.32MHz", "4294.967296"],
            &["1291.69", "29.50"],
        ),
        ("Shift", &["", "DUP+", "0"], &["Off", "-"]),
        ("Offset", &["", "-0.6"], &["0", "0.6", "20"]),
        ("Mode", &["", "DV", "Analog", "FMN"], &["FM", "FM-N"]),
        (
            "Position",
            &["", "Approx", "Approximate"],
            &["Approx.", "Invalid"],
        ),
        ("Lat DD", &["", "91", "-1", "4.5"], &["0", "89"]),
        ("Lat MM.mm", &["", "60", "1.23456"], &["59.9999", "0"]),
        ("N/S", &["", "n", "E"], &["S"]),
        ("Lon DDD", &["", "181", "256"], &["0", "179"]),
        ("Lon MM.mm", &["60", "7,5"], &["07.5"]),
        ("E/W", &["", "N"], &["E"]),
        (
            "Time Zone",
            &["", "9", "+9:00", "+09:60", "+14:01", "09:00"],
            &["-14:00", "+05:45"],
        ),
        ("TH-D74A", &["", "Yes"], &["Off"]),
        ("TH-D74E", &["", "Yes"], &["On"]),
        ("TH-D74", &["", "Yes"], &["On"]),
        ("Uplink Tone", &[], &["", "Off", "88.5"]),
        ("Aux 3", &[], &["", "anything"]),
    ] {
        let place = columns.iter().position(|name| *name == column);
        let place = place.ok_or("a column of the header")?;
        for (text, is_known) in [(unknown, false), (known, true)]
            .into_iter()
            .flat_map(|(texts, is_known)| texts.iter().map(move |text| (*text, is_known)))
        {
            let cells = REPEATER.split('\t').enumerate();
            let cells: Vec<&str> = cells
                .map(|(index, cell)| if index == place { text } else { cell })
                .collect();
            let file = file(HEADER, &[SIMPLEX, &cells.join("\t")]);
            let list = RepeaterList::parse(file.as_bytes())?;
            assert_eq!(
                list.to_bytes()?,
                file.as_bytes(),
                "{column} {text:?} is kept"
            );
            let found: Vec<_> = reported(&list)
                .into_iter()
                .map(|cell| (cell.line, cell.column, cell.text))
                .collect();
            let expected = if is_known {
                vec![]
            } else {
                vec![(3, column, text.to_owned())]
            };
            assert_eq!(found, expected, "{column} {text:?}");
            assert_eq!(
                list.check().is_ok(),
                is_known,
                "{column} {text:?} for a strict program"
            );
        }
    }
    Ok(())
}

#[test]
fn a_position_beyond_a_pole_or_the_date_line_is_none() -> TestResult {
    let read = |[degrees, minutes, side]: [&str; 3], [column, cells]: [&str; 2]| {
        let row = REPEATER.replacen(cells, &[degrees, minutes, side].join("\t"), 1);
        let list = RepeaterList::parse(file(HEADER, &[&row]).as_bytes())?;
        let row = list.rows().first().ok_or("one row")?;
        let position = &row.repeater.position;
        let angle = if column.starts_with("Lat") {
            position.latitude.in_degrees()
        } else {
            position.longitude.in_degrees()
        };
        let cells: Vec<_> = reported(&list)
            .into_iter()
            .map(|cell| cell.column)
            .collect();
        Ok::<_, Box<dyn std::error::Error>>((angle, cells))
    };
    let (latitude, longitude) = (["Lat", "41\t30\tN"], ["Lon", "72\t15.5\tW"]);
    for (cells, columns, angle, reported) in [
        (["12", "15", "S"], latitude, Some(-12.25), vec![]),
        (["90", "0", "S"], latitude, Some(-90.0), vec![]),
        (["90", "0.01", "N"], latitude, None, vec!["Lat MM.mm"]),
        (["91", "0", "N"], latitude, None, vec!["Lat DD"]),
        (["90", "60", "N"], latitude, None, vec!["Lat MM.mm"]),
        (["7", "30", "E"], longitude, Some(7.5), vec![]),
        (["180", "0", "W"], longitude, Some(-180.0), vec![]),
        (["180", "0.0001", "E"], longitude, None, vec!["Lon MM.mm"]),
        (["181", "0", "E"], longitude, None, vec!["Lon DDD"]),
        (["7", "30", "?"], longitude, None, vec!["E/W"]),
    ] {
        assert_eq!(read(cells, columns)?, (angle, reported), "{cells:?}");
    }
    Ok(())
}

#[test]
fn a_row_without_a_position_can_leave_its_cells_empty() -> TestResult {
    let place = "Exact\t41\t30\tN\t72\t15.5\tW";
    for (cells, wrong) in [
        ("Invalid\t\t\t\t\t\t", vec![]),
        ("Invalid\t0\t0\tN\t0\t0\tE", vec![]),
        ("Invalid\t\t61\tN\t\t0\teast", vec!["Lat MM.mm", "E/W"]),
        ("Exact\t\t30\tN\t72\t\tW", vec!["Lat DD", "Lon MM.mm"]),
        ("Maybe\t\t30\tN\t72\t15.5\tW", vec!["Position", "Lat DD"]),
    ] {
        let file = file(HEADER, &[&REPEATER.replacen(place, cells, 1)]);
        let list = RepeaterList::parse(file.as_bytes())?;
        let columns: Vec<_> = list.unrecognized().map(|cell| cell.column).collect();
        assert_eq!(columns, wrong, "{cells:?}");
        assert_eq!(list.to_bytes()?, file.as_bytes(), "{cells:?} are kept");
    }
    let mut list = RepeaterList::parse(file(HEADER, &[REPEATER]).as_bytes())?;
    for row in list.rows_mut() {
        row.repeater.position = Position::none();
    }
    let without = REPEATER.replacen(place, "Invalid\t\t\t\t\t\t", 1);
    assert_eq!(list.to_bytes()?, file(HEADER, &[&without]).as_bytes());
    Ok(())
}

#[test]
fn a_selection_has_the_rows_for_its_market_and_area() -> TestResult {
    let list = RepeaterList::parse(file(HEADER, &[SIMPLEX, REPEATER]).as_bytes())?;
    let number = PlaceNumber::new;
    let selected = |market, area| -> Result<Vec<String>, Error> {
        let list = list.select(market, area)?;
        Ok(list
            .rows()
            .iter()
            .map(|row| row.repeater.name.to_string())
            .collect())
    };
    let group = |world_region, country, group| {
        Ok::<_, crate::ValueError>(ImportArea::Group {
            world_region: number(world_region)?,
            country: number(country)?,
            group: number(group)?,
        })
    };
    let hilltop = vec!["Hilltop".to_owned()];
    let simplex = vec!["145.300MHz".to_owned()];
    let none: Vec<String> = Vec::new();
    for (market, area, expected) in [
        (Market::Americas, ImportArea::World, &hilltop),
        (Market::Europe, ImportArea::World, &none),
        (Market::Other, ImportArea::World, &simplex),
        (
            Market::Americas,
            ImportArea::Region {
                world_region: number(4)?,
            },
            &hilltop,
        ),
        (
            Market::Americas,
            ImportArea::Region {
                world_region: number(1)?,
            },
            &none,
        ),
        (
            Market::Other,
            ImportArea::Country {
                world_region: number(1)?,
                country: number(1)?,
            },
            &simplex,
        ),
        (
            Market::Other,
            ImportArea::Country {
                world_region: number(4)?,
                country: number(1)?,
            },
            &none,
        ),
        (Market::Other, group(1, 1, 11)?, &simplex),
        (Market::Other, group(1, 1, 7)?, &none),
        (Market::Americas, group(4, 1, 7)?, &hilltop),
        (Market::Americas, group(4, 2, 7)?, &none),
    ] {
        assert_eq!(&selected(market, area)?, expected, "{market:?} in {area:?}");
    }
    Ok(())
}

#[test]
fn only_the_part_that_a_radio_imports_has_to_fit_into_it() -> TestResult {
    let list = |count: usize| RepeaterList::parse(file(HEADER, &vec![REPEATER; count]).as_bytes());
    let world = list(2_466)?;
    assert_eq!(world.rows().len(), 2_466, "Kenwood's list has more rows");
    assert_eq!(
        world.select(Market::Americas, ImportArea::World),
        Err(Error::TooManyRows {
            file: "repeater list",
            rows: 2_466,
            capacity: 1_500
        }),
        "a radio has no room for all of them"
    );
    let none = world.select(Market::Europe, ImportArea::World)?;
    assert_eq!(
        none.rows().len(),
        0,
        "there is room for those of one market"
    );
    let full = list(1_500)?;
    let all = full.select(Market::Americas, ImportArea::World)?;
    assert_eq!(all, full, "a full list fits");
    Ok(())
}

#[test]
fn a_new_list_has_the_form_of_the_radios() -> TestResult {
    let row = |name: &str| {
        Ok::<_, Box<dyn std::error::Error>>(HotspotRow {
            repeater: Repeater {
                callsign: "N0CALL B".parse::<Callsign>()?.into(),
                gateway: Gateway::NONE.into(),
                lockout: Switch::Off.into(),
                name: name.parse()?,
                sub_name: CardText::default(),
                frequency: Frequency::from_hertz(438_012_500)?.into(),
                shift: Shift::Off.into(),
                offset: Offset::default().into(),
                mode: RepeaterMode::Digital.into(),
                uplink_tone: "Off".parse()?,
                downlink_tone: "Off".parse()?,
                position: Position {
                    accuracy: PositionAccuracy::Approximate.into(),
                    latitude: Angle {
                        degrees: Degrees::new(3)?.into(),
                        minutes: Minutes::from_ten_thousandths(41_900)?.into(),
                        hemisphere: NorthSouth::South.into(),
                    },
                    longitude: Angle {
                        degrees: Degrees::new(120)?.into(),
                        minutes: Minutes::default().into(),
                        hemisphere: EastWest::East.into(),
                    },
                },
                time_zone: UtcOffset::from_minutes(480)?.into(),
            },
            aux_1: CardText::default(),
            aux_2: CardText::default(),
            aux_3: CardText::default(),
        })
    };
    let hotspots = HotspotList::new(vec![row("Home")?])?;
    let header = "Callsign\tGateway\tLockout\tName\tSub Name\tFrequency\tShift\tOffset\tMode\t\
        Uplink Tone\tDownlink Tone\tPosition\tLat DD\tLat MM.mm\tN/S\tLon DDD\tLon MM.mm\tE/W\t\
        Time Zone\tAux 1\tAux 2\tAux 3";
    let cells = "N0CALL B\t\tOff\tHome\t\t438.0125\tOff\t0\tDigital\tOff\tOff\tApprox.\t3\t4.19\t\
        S\t120\t0\tE\t+08:00\t\t\t";
    let utf_16 = |text: &str| -> Vec<u8> {
        let units = text.encode_utf16().flat_map(u16::to_le_bytes);
        [0xFF, 0xFE].into_iter().chain(units).collect()
    };
    let expected = file(header, &[cells]);
    assert_eq!(hotspots.to_bytes()?, utf_16(&expected), "one hotspot");
    hotspots.check()?;

    let empty = HotspotList::new(Vec::new())?.to_bytes()?;
    assert_eq!(empty, utf_16(&file(header, &[])), "the header alone");
    assert_eq!(empty.len(), 350, "as the TM-D750 exports an empty list");
    let empty = RepeaterList::new(Vec::new()).to_bytes()?;
    assert_eq!(empty, utf_16(&file(HEADER, &[])), "the header alone");

    let many = vec![row("Home")?; 31];
    assert_eq!(
        HotspotList::new(many),
        Err(Error::TooManyRows {
            file: "hotspot list",
            rows: 31,
            capacity: 30
        }),
        "a radio keeps 30"
    );
    Ok(())
}

#[test]
fn a_list_can_be_in_shift_jis() -> TestResult {
    let text = file(HEADER, &[&SIMPLEX.replacen("Japan", "\u{65E5}\u{672C}", 1)]);
    let mut list = RepeaterList::parse(text.as_bytes())?;
    list.set_encoding(Encoding::ShiftJis);
    let japanese = list.to_bytes()?;
    assert!(
        japanese
            .windows(4)
            .any(|bytes| bytes == b"\x93\xFA\x96\x7B"),
        "each character has two bytes"
    );
    let read = RepeaterList::parse(&japanese)?;
    let country = read.rows().first().map(|row| row.country.name.to_string());
    assert_eq!(
        country.as_deref(),
        Some("\u{65E5}\u{672C}"),
        "the name of Japan"
    );
    assert_eq!(
        read.to_bytes()?,
        japanese,
        "the file is written as it was read"
    );
    Ok(())
}

/// Whether the text of `value` stands for it.
fn is_read_again<T: FieldValue + PartialEq>(value: T) -> bool {
    Field::from(value).value() == Some(value)
        && value.to_string().parse().is_ok_and(|read: T| read == value)
}

proptest! {
    #[test]
    fn a_value_is_read_as_it_is_written(
        hertz in 1_u32..,
        place in 1_u16..,
        degrees in 0_u8..=180,
        minutes in 0_u32..600_000,
        offset in -840_i16..=840,
    ) {
        let error = |error: crate::ValueError| TestCaseError::fail(error.to_string());
        prop_assert!(is_read_again(Frequency::from_hertz(hertz).map_err(error)?), "{hertz}");
        prop_assert!(is_read_again(Offset::from_hertz(hertz)), "{hertz}");
        prop_assert!(is_read_again(PlaceNumber::new(place).map_err(error)?), "{place}");
        prop_assert!(is_read_again(Degrees::new(degrees).map_err(error)?), "{degrees}");
        let minutes = Minutes::from_ten_thousandths(minutes).map_err(error)?;
        prop_assert!(is_read_again(minutes), "{minutes}");
        let offset = UtcOffset::from_minutes(offset).map_err(error)?;
        prop_assert!(is_read_again(offset), "{offset}");
    }
}

#[test]
fn a_value_outside_its_range_is_refused() {
    assert!(Frequency::from_hertz(0).is_err(), "no frequency");
    assert!(PlaceNumber::new(0).is_err(), "places are counted from 1");
    assert!(Degrees::new(181).is_err(), "more than half a turn");
    assert!(
        Minutes::from_ten_thousandths(600_000).is_err(),
        "a whole degree"
    );
    for minutes in [-841, 841, i16::MIN, i16::MAX] {
        assert!(
            UtcOffset::from_minutes(minutes).is_err(),
            "{minutes} minutes"
        );
    }
}
