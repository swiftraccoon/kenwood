//! What the radio is doing and where it is, in one call.

use nmea_codec::Fix;

use super::{Failure, TmD750, TmD750Error};
use crate::error::Error;
use crate::radio::readiness::{ControlHost, ControlStage};
use crate::status::{LiveStatus, Status};
use crate::transport::Interface;

impl<H: ControlHost> TmD750<H> {
    /// Read what the radio is doing now: the frequency, mode, channel and signal of
    /// both bands, and the rest of what [`Status`] holds.
    ///
    /// This uses commands, and the radio stays in operation.
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Band, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let status = TmD750::find()?.read_status().await?;
    /// println!("Band A is on {}", status.band(Band::A).frequency());
    /// println!("{status}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing.
    pub async fn read_status(&mut self) -> Result<Status, TmD750Error> {
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let status = radio.read_status().await;
        let closed = self.close(radio.into_transport()).await;
        let status = status.map_err(Failure::Radio)?;
        closed?;
        Ok(status)
    }

    /// Read what the radio is doing now, and report every change from there.
    ///
    /// This uses commands, and the radio stays in operation. Drop the
    /// [`LiveStatus`] before the next call on this `TmD750`, which has to open a
    /// connection itself.
    ///
    /// Data from D-STAR calls comes in at the port of [`Setting::DvInterface`]
    /// (Menu 985), and in D-STAR data mode the radio transmits what a program sends
    /// to that port, commands too. Set that menu to a port that no program uses for
    /// commands.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut live = TmD750::find()?.watch().await?;
    /// println!("{}", live.status());
    /// while let Some(event) = live.next().await {
    ///     println!("{}", event?);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing.
    ///
    /// [`Setting::DvInterface`]: crate::Setting::DvInterface
    pub async fn watch(&mut self) -> Result<LiveStatus<H::Connection>, TmD750Error> {
        let mut radio = self.connect().await?;
        match radio.read_status().await {
            Ok(status) => Ok(LiveStatus::new(radio, status)),
            Err(error) => {
                let _closed = self.close(radio.into_transport()).await;
                Err(Failure::Radio(error).into())
            }
        }
    }

    /// Read where the radio is, or `None` while its GPS receiver has no fix.
    ///
    /// This uses commands, and the radio stays in operation. For the time of the
    /// call it sends the data of its receiver to the port that Menu 982
    /// ([`Setting::GpsOutputInterface`]) names. This tries the connection in use
    /// first, and then the other USB ports of the radio that are connected. No data
    /// within five seconds means that it is the wrong one. To follow the position,
    /// [`connect`](Self::connect) and use
    /// [`Radio::read_position`](crate::Radio::read_position).
    ///
    /// [D-STAR data mode](Self::run_dstar_data) has to be off: the radio would
    /// transmit the commands for the other port.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// match TmD750::find()?.read_position().await? {
    ///     Some(fix) => println!("{fix}"),
    ///     None => println!("The receiver has no fix yet"),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. Its cause is [`Error::GpsOff`] when the receiver is
    /// off, and [`Error::NoGpsData`] when the menu names a port that this does not
    /// reach. When the connection fails during the call, the radio can go on
    /// sending; [`Setting::GpsPcOutput`] turns that off.
    ///
    /// [`Setting::GpsOutputInterface`]: crate::Setting::GpsOutputInterface
    /// [`Setting::GpsPcOutput`]: crate::Setting::GpsPcOutput
    pub async fn read_position(&mut self) -> Result<Option<Fix>, TmD750Error> {
        let (radio, _identity) = self.open(ControlStage::Commands).await?;
        let (mut radio, mut fix) = self.position_over(radio).await?;
        if matches!(fix, Err(Error::NoGpsData { .. })) {
            let others = self.others_of(&mut radio, Interface::MainUnitUsb).await;
            // Without other ports, the error stays the one that names the menu.
            let mut others = others.unwrap_or_default();
            while let Err(error @ Error::NoGpsData { .. }) = fix {
                self.close(radio.into_transport()).await?;
                let next = self.open_next(&mut others).await?;
                let (_port, other) = next.ok_or(Failure::Radio(error))?;
                (radio, fix) = self.position_over(other).await?;
            }
        }
        let closed = self.close(radio.into_transport()).await;
        let fix = fix.map_err(Failure::Radio)?;
        closed?;
        Ok(fix)
    }
}
