//! Latitudes, longitudes and positions.

use nmea_codec::{CoordinateError, Latitude, Longitude, Position};
use proptest::prelude::*;
use thiserror as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn degrees_have_limits() -> TestResult {
    for degrees in [-90.0, -0.5, 0.0, 90.0] {
        assert!(Latitude::new(degrees)?.degrees().eq(&degrees), "{degrees}");
        assert!(Longitude::new(degrees)?.degrees().eq(&degrees), "{degrees}");
    }
    for degrees in [-180.0, 180.0] {
        assert!(Longitude::new(degrees)?.degrees().eq(&degrees), "{degrees}");
    }
    for degrees in [
        -90.000_001,
        90.000_001,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        let latitude = Latitude::new(degrees);
        assert!(
            matches!(latitude, Err(CoordinateError::Latitude(_))),
            "{degrees}: {latitude:?}"
        );
        let longitude = Longitude::new(2.0 * degrees);
        assert!(
            matches!(longitude, Err(CoordinateError::Longitude(_))),
            "{degrees}: {longitude:?}"
        );
    }
    Ok(())
}

#[test]
fn a_position_is_shown_in_decimal_degrees() -> TestResult {
    let position = Position::new(-33.856_78, 151.215_296)?;
    assert_eq!(position.to_string(), "-33.856780, 151.215296");
    assert_eq!(
        Position::new(91.0, 0.0)
            .err()
            .ok_or("91 degrees")?
            .to_string(),
        "the latitude 91 is not between -90 and 90 degrees"
    );
    assert_eq!(
        Position::new(0.0, f64::NAN).err().ok_or("NaN")?.to_string(),
        "the longitude NaN is not between -180 and 180 degrees"
    );
    Ok(())
}

fn assert_near(found: f64, expected: f64, tolerance: f64) {
    assert!(
        (found - expected).abs() <= tolerance,
        "{found} instead of {expected}"
    );
}

#[test]
fn distance_and_bearing_match_published_values() -> TestResult {
    // https://rosettacode.org/wiki/Haversine_formula, whose radius is 6,372.8 km.
    let nashville = Position::new(36.12, -86.67)?;
    let los_angeles = Position::new(33.94, -118.40)?;
    let kilometers = 2_887.259_95 * 6_371.008_8 / 6_372.8;
    assert_near(nashville.distance_km(los_angeles), kilometers, 0.001);
    assert_near(los_angeles.distance_km(nashville), kilometers, 0.001);
    // https://www.igismap.com/formula-to-find-bearing-or-heading-angle-between-two-points-latitude-longitude/
    let kansas_city = Position::new(39.099_912, -94.581_213)?;
    let st_louis = Position::new(38.627_089, -90.200_203)?;
    let bearing = kansas_city.bearing_degrees(st_louis).ok_or("a bearing")?;
    assert_near(bearing, 96.51, 0.01);
    Ok(())
}

#[test]
fn a_way_takes_the_short_side_of_the_earth() -> TestResult {
    let here = Position::new(0.0, 179.0)?;
    let one_degree = 6_371.008_8_f64.to_radians();
    for (latitude, longitude, degrees, bearing) in [
        (0.0, -179.0, 2.0, 90.0),
        (0.0, 177.0, 2.0, 270.0),
        (1.0, 179.0, 1.0, 0.0),
        (-1.0, 179.0, 1.0, 180.0),
        (90.0, 12.0, 90.0, 0.0),
        (0.0, -2.0, 179.0, 90.0),
        (0.0, 0.0, 179.0, 270.0),
    ] {
        let there = Position::new(latitude, longitude)?;
        assert_near(here.distance_km(there), degrees * one_degree, 1e-6);
        let found = here.bearing_degrees(there).ok_or("a bearing")?;
        assert_near(found, bearing, 1e-9);
    }
    Ok(())
}

#[test]
fn there_is_no_direction_to_the_same_and_the_opposite_place() -> TestResult {
    let here = Position::new(35.0, 25.0)?;
    let opposite = Position::new(-35.0, -155.0)?;
    assert_eq!(here.bearing_degrees(here), None);
    assert_near(here.distance_km(here), 0.0, 1e-9);
    assert_eq!(here.bearing_degrees(opposite), None);
    assert_near(here.distance_km(opposite), 20_015.114, 0.001);
    let near = Position::new(35.000_001, 25.0)?;
    assert_eq!(here.bearing_degrees(near), Some(0.0));
    Ok(())
}

#[test]
fn a_direction_just_west_of_north_is_no_full_turn() -> TestResult {
    let here = Position::new(0.0, 0.0)?;
    let there = Position::new(1.0, -1e-16)?;
    assert_eq!(here.bearing_degrees(there), Some(0.0));
    Ok(())
}

proptest! {
    #[test]
    fn distances_are_the_same_both_ways_and_bearings_are_one_turn(
        latitudes in (-90.0..=90.0_f64, -90.0..=90.0_f64),
        longitudes in (-180.0..=180.0_f64, -180.0..=180.0_f64),
    ) {
        let position = |latitude, longitude| {
            Position::new(latitude, longitude)
                .map_err(|error| TestCaseError::fail(error.to_string()))
        };
        let one = position(latitudes.0, longitudes.0)?;
        let other = position(latitudes.1, longitudes.1)?;
        let distance = one.distance_km(other);
        prop_assert!((0.0..20_015.2).contains(&distance), "{}", distance);
        prop_assert!((distance - other.distance_km(one)).abs() < 1e-6, "{}", distance);
        if let Some(bearing) = one.bearing_degrees(other) {
            prop_assert!((0.0..360.0).contains(&bearing), "{}", bearing);
        }
    }
}
