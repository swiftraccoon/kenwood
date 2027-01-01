//! What the radio sends by itself: GPS data, received packets, waypoints, and
//! the data of D-STAR calls.
//!
//! Everything else that the radio sends is the reply to a command. These lines
//! come without one, on the port that the radio's menu names. It calls them PC
//! Output.

use std::fmt;

use ax25_codec::{Ax25Address, Ax25Packet};
use nmea_codec::Sentence;

/// Something that the radio sent by itself.
///
/// [`Radio::next_output`](crate::Radio::next_output) waits for it, and while a
/// radio is [watched](crate::TmD750::watch) it is a
/// [`StatusEvent::Output`](crate::StatusEvent::Output). The radio sends:
///
/// | What | When | To the port of |
/// |---|---|---|
/// | the data of its GPS receiver | [`Setting::GpsPcOutput`] is on (Menu 403, or [`Radio::set_gps_settings`]) | [`Setting::GpsOutputInterface`] (Menu 982) |
/// | the packets that its TNC receives in APRS mode | [`Setting::AprsPcOutput`] is "Raw Packets" (Menu 590) | [`Setting::AprsOutputInterface`] (Menu 983) |
/// | a waypoint for each position in such a packet | [`Setting::AprsPcOutput`] is "Waypoint" | the same |
/// | the data in received D-STAR calls | as [`Setting::DvDataFrameOutput`] says (Menu 618), which is "All" at first | [`Setting::DvInterface`] (Menu 985) |
///
/// The user manual names times without the first three: while the radio is in
/// KISS mode, or in DV or DR mode, and on the port that DV Gateway Mode uses.
///
/// [`Radio::set_gps_sentences`] (Menu 405) chooses the sentences of the
/// receiver. They have the talker `GP` when [`Setting::GpsSatelliteInfoOutput`]
/// (Menu 404) is "GPS", and otherwise the receiver's own, `GN` for example.
/// [`Radio::read_position`](crate::Radio::read_position) makes a position of
/// them, and so does a [`FixReader`](nmea_codec::FixReader).
///
/// # D-STAR data
///
/// Other stations decide what is in the data of a D-STAR call. A GPS sentence
/// in it looks like one of the radio's own receiver, and a line in it that
/// looks like the reply to a command is taken for one. So set Menu 985 to a
/// port that no program uses for commands. When both bands are in DV or DR and
/// the display shows them, only the data of the control band comes. This was
/// tried with firmware 1.02 and 1.03 in an emulator, not on a radio.
///
/// [`TmD750::run_dstar_data`](crate::TmD750::run_dstar_data) gives a program
/// this data at a port of its own, and sends some, too.
///
/// [`Radio::set_gps_sentences`]: crate::Radio::set_gps_sentences
/// [`Radio::set_gps_settings`]: crate::Radio::set_gps_settings
/// [`Setting::GpsPcOutput`]: crate::Setting::GpsPcOutput
/// [`Setting::GpsSatelliteInfoOutput`]: crate::Setting::GpsSatelliteInfoOutput
/// [`Setting::GpsOutputInterface`]: crate::Setting::GpsOutputInterface
/// [`Setting::AprsPcOutput`]: crate::Setting::AprsPcOutput
/// [`Setting::AprsOutputInterface`]: crate::Setting::AprsOutputInterface
/// [`Setting::DvDataFrameOutput`]: crate::Setting::DvDataFrameOutput
/// [`Setting::DvInterface`]: crate::Setting::DvInterface
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PcOutput {
    /// A sentence of the GPS receiver, or a [`Waypoint`](nmea_codec::Waypoint).
    Sentence(Sentence),
    /// A packet that the TNC received.
    ///
    /// The radio passes on the addresses and the information of a packet and not
    /// what kind of frame it was, so this is always an unnumbered information frame
    /// without layer 3. One without information can have been a frame of a
    /// connection between two stations. KISS mode tells them apart.
    Packet(Ax25Packet),
    /// Data from a D-STAR call, as it came: everything that is neither one of the
    /// others nor the reply to a command.
    ///
    /// It ends where a line does. Data without line ends comes in pieces. The first
    /// one on a new connection can also be the rest of a line that began before.
    DvData(Vec<u8>),
    /// A sentence or a packet that cannot be read, as it came.
    Other(Vec<u8>),
}

impl PcOutput {
    /// What the radio sent by itself with `line`, or `None` when it did not.
    ///
    /// The reply to a command never looks like it: that is one character, or has a
    /// space after two letters.
    ///
    /// This does not recognize every [`Self::DvData`]. A line that this returns
    /// `None` for is one when it is no reply either.
    pub(crate) fn from_line(line: &[u8]) -> Option<Self> {
        let known = if line.starts_with(b"$$") {
            // The position in a D-STAR call: `$$CRC`, a checksum and a packet.
            Some(Self::DvData(line.to_vec()))
        } else if line.starts_with(b"$") {
            Sentence::parse(line).ok().map(Self::Sentence)
        } else if has_source(line) {
            Ax25Packet::from_text(line).ok().map(Self::Packet)
        } else {
            return None;
        };
        Some(known.unwrap_or_else(|| Self::Other(line.to_vec())))
    }
}

impl fmt::Display for PcOutput {
    /// One line of text. Bytes that are no text are escaped.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sentence(sentence) => sentence.fmt(formatter),
            Self::Packet(packet) => packet.fmt(formatter),
            Self::DvData(line) | Self::Other(line) => line.escape_ascii().fmt(formatter),
        }
    }
}

/// Whether `line` begins as a packet does, with the address of a station and
/// `>`.
fn has_source(line: &[u8]) -> bool {
    line.iter()
        .position(|byte| *byte == b'>')
        .and_then(|end| str::from_utf8(line.get(..end)?).ok())
        .is_some_and(|source| source.parse::<Ax25Address>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn received(line: &[u8]) -> Result<Ax25Packet, Box<dyn std::error::Error>> {
        match PcOutput::from_line(line) {
            Some(PcOutput::Packet(packet)) => Ok(packet),
            other => Err(format!("no packet: {other:?}").into()),
        }
    }

    #[test]
    fn a_packet_line_is_a_ui_frame_with_the_used_part_of_its_path() -> TestResult {
        let packet = received(b"N0CALL-7>APRS,W1ABC-1,WIDE1*,WIDE2-1:!3903.50N/07201.75W-Test: a")?;
        assert_eq!(
            packet.to_string(),
            "N0CALL-7>APRS,W1ABC-1*,WIDE1*,WIDE2-1:!3903.50N/07201.75W-Test: a"
        );
        assert!(packet.is_ui_without_layer_3(), "{packet:?}");
        Ok(())
    }

    #[test]
    fn information_keeps_every_byte() -> TestResult {
        let mut line = b"N0CALL-7>S32U6T:".to_vec();
        let information: Vec<u8> = (0..=u8::MAX).filter(|byte| *byte != b'\r').collect();
        line.extend(&information);
        assert_eq!(received(&line)?.information(), information);
        Ok(())
    }

    #[test]
    fn sentences_are_read() {
        let gps = b"$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";
        assert!(matches!(
            PcOutput::from_line(gps),
            Some(PcOutput::Sentence(Sentence::Gga(_)))
        ));
        let waypoint = b"$GPWPL,3903.50,N,07201.75,W,CALL-7*4B";
        assert!(matches!(
            PcOutput::from_line(waypoint),
            Some(PcOutput::Sentence(Sentence::Waypoint(_)))
        ));
    }

    #[test]
    fn what_cannot_be_read_is_kept_as_it_came() {
        for line in [
            b"$GPGGA,123519,4807.038,N,01131.000,E,1,08*47".as_slice(),
            b"$",
            b"$\xFF",
            b"N0CALL>",
            b"N0CALL>APRS",
            b"N0CALL>aprs:text",
            b"N0CALL>APRS,:text",
            b"N0CALL>APRS,WIDE1-16:text",
            b"N0CALL>APRS,\xFF:text",
            b"N0CALL>APRS,A,B,C,D,E,F,G,H,I:nine digipeaters",
        ] {
            assert_eq!(
                PcOutput::from_line(line),
                Some(PcOutput::Other(line.to_vec())),
                "{}",
                line.escape_ascii()
            );
        }
        for shown in [PcOutput::Other, PcOutput::DvData] {
            assert_eq!(shown(b"$\x1b[2J\xFF".to_vec()).to_string(), r"$\x1b[2J\xff");
        }
    }

    /// No sentence begins with two dollar signs.
    #[test]
    fn the_position_of_a_d_star_call_is_no_sentence() {
        let line = b"$$CRC6F42,N0CALL>API51,DSTAR*:!4807.03N/01131.00E-Test";
        assert_eq!(
            PcOutput::from_line(line),
            Some(PcOutput::DvData(line.to_vec()))
        );
    }

    #[test]
    fn a_reply_is_no_output() {
        for line in [
            b"?".as_slice(),
            b"N",
            b"",
            b"ID TM-D750",
            b"FQ 0,0145190000",
            b"DC 1,N0CALL,A>B:C",
            b"0M",
            b">APRS:text",
            b"n0call>APRS:text",
            b"\xFF>APRS:text",
        ] {
            assert_eq!(PcOutput::from_line(line), None, "{}", line.escape_ascii());
        }
    }
}
