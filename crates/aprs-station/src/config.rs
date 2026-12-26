//! How a station works.

use std::num::NonZeroUsize;
use std::time::Duration;

use aprs::{
    AprsFrameHeader, AprsSymbol, Digipeater, MessengerConfig, PositionReportText,
    SmartBeaconingConfig, Tocall, standard_path,
};
use ax25_codec::Ax25Address;
use nmea_codec::Position;

/// How an [`AprsStation`](crate::AprsStation) works.
///
/// ```
/// use aprs_station::StationConfig;
///
/// // Your callsign, and the name of your program. `APZ` is free for experiments.
/// let config = StationConfig {
///     comment: "On the road".parse()?,
///     ..StationConfig::new("N0CALL-9".parse()?, "APZ001".parse()?)
/// };
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// [`StationConfig::default`] is a station that only receives.
#[derive(Debug, Clone)]
pub struct StationConfig {
    /// The address of the station, the name of the program, and the digipeaters
    /// that its packets ask for.
    ///
    /// Without it, the station only receives. It transmits nothing then,
    /// whatever else is set here.
    pub header: Option<AprsFrameHeader>,
    /// The symbol of the station on a map. By default, a car.
    pub symbol: AprsSymbol,
    /// The text behind the position of the station. By default, none.
    pub comment: PositionReportText,
    /// Where the station is. It sends this position to a station that asks for it
    /// with the message `?APRSP`.
    ///
    /// Without it, which is the default, such a message is one as any other.
    /// [`set_query_position`](crate::AprsStation::set_query_position) changes it.
    /// Once it is set, [`update_motion`](crate::AprsStation::update_motion) keeps
    /// it up to date.
    pub query_position: Option<Position>,
    /// When [`update_motion`](crate::AprsStation::update_motion) sends a position.
    pub smart_beaconing: SmartBeaconingConfig,
    /// Whether the station acknowledges the messages that it receives. By
    /// default, it does.
    pub acknowledge: bool,
    /// How often a message is sent until it is acknowledged. By default, five
    /// times with 30 seconds between them.
    pub messages: MessengerConfig,
    /// The digipeater that passes on the packets of other stations. By default,
    /// there is none.
    pub digipeater: Option<Digipeater>,
    /// How many stations the list has room for. One more takes the place of the
    /// one heard longest ago. By default, 500.
    pub max_stations: NonZeroUsize,
    /// How long a station stays in the list after its last packet. By default,
    /// one hour.
    pub station_timeout: Duration,
}

impl StationConfig {
    /// A station with an address, for a program with this name (its tocall).
    ///
    /// Its packets ask for the digipeaters `WIDE1-1,WIDE2-1`. For another path,
    /// set [`header`](Self::header).
    #[must_use]
    pub fn new(address: Ax25Address, tocall: Tocall) -> Self {
        Self {
            header: Some(AprsFrameHeader::new(address, tocall, standard_path())),
            ..Self::default()
        }
    }
}

impl Default for StationConfig {
    fn default() -> Self {
        Self {
            header: None,
            symbol: AprsSymbol::CAR,
            comment: PositionReportText::default(),
            query_position: None,
            smart_beaconing: SmartBeaconingConfig::default(),
            acknowledge: true,
            messages: MessengerConfig::default(),
            digipeater: None,
            max_stations: const { NonZeroUsize::new(500).unwrap() },
            station_timeout: Duration::from_hours(1),
        }
    }
}
