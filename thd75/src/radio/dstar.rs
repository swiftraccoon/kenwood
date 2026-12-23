//! The six own callsigns for D-STAR, and the DV Gateway mode.
//!
//! In DV and DR mode the radio transmits one of six own callsigns (Menu 610).
//! Each has a memo of up to four characters. `DC` reads and writes one of them,
//! `DS` chooses the one that the radio transmits.
//!
//! ```rust,no_run
//! use kenwood_thd75::Radio;
//! use kenwood_thd75::types::{DstarCallsign, DstarCallsignEntry, DstarMemo, DstarSlot};
//! use kenwood_transport::Transport;
//!
//! # async fn example<T: Transport>(radio: &mut Radio<T>) -> Result<(), Box<dyn std::error::Error>> {
//! let slot = DstarSlot::new(2)?;
//! let entry = DstarCallsignEntry::new(DstarCallsign::new("N0CALL")?, DstarMemo::new("D75A")?);
//! radio.set_dstar_callsign(slot, &entry).await?;
//! radio.set_dstar_slot(slot).await?;
//!
//! // MY2 N0CALL (D75A)
//! println!("{slot} {}", radio.get_dstar_callsign(slot).await?);
//! # Ok(())
//! # }
//! ```
//!
//! # The destination
//!
//! No command sets the destination of a band (URCALL). The user chooses it at
//! the radio, and [`Radio::get_frequency_full`] reads it as
//! [`ur_call`](crate::types::CatChannelRecord::ur_call).
//!
//! A program can use another destination with a memory channel: write a channel
//! that has it with a
//! [`ChannelPlan`](crate::memory::channel_plan::ChannelPlan), and recall the
//! channel with [`Radio::tune_channel`]. A gateway takes some destinations as a
//! command and carries it out when the station transmits:
//!
//! | Destination | Effect |
//! |---|---|
//! | `CQCQCQ` | a call to everyone |
//! | `W1AW` | a call to this station, wherever a repeater heard it last |
//! | `REF030CL` | links the repeater with module C of reflector REF030 |
//! | seven spaces and `U` | ends the link |
//! | seven spaces and `I` | says with which reflector the repeater is linked |
//! | seven spaces and `E` | sends the transmission back |
//!
//! A call reaches the gateway only if RPT2 names it, such as `W1AW   G`.
//!
//! No command sends the text message of Menu 611 either.

use crate::error::{Error, ProtocolError};
use crate::protocol::{Command, Response};
use crate::types::{DstarCallsignEntry, DstarSlot, DvGatewayMode};
use kenwood_transport::Transport;

use super::Radio;

impl<T: Transport> Radio<T> {
    /// Reads one of the six own callsigns for D-STAR, with its memo (`DC`).
    ///
    /// These are the callsigns for DV and DR mode (Menu 610). The DV Gateway mode
    /// has six others (Menu 651), which no command reads;
    /// [`DstarAccess`](crate::memory::DstarAccess) finds them in a copy of the
    /// memory.
    ///
    /// # Errors
    ///
    /// [`Error::Transport`], [`Error::Timeout`] and
    /// [`Error::CommandRejected`], as for every command.
    pub async fn get_dstar_callsign(
        &mut self,
        slot: DstarSlot,
    ) -> Result<DstarCallsignEntry, Error> {
        tracing::debug!(?slot, "reading D-STAR callsign");
        let response = self.execute(Command::GetDstarCallsign { slot }).await?;
        match response {
            Response::DstarCallsign {
                slot: response_slot,
                callsign,
                memo,
            } if response_slot == slot => Ok(DstarCallsignEntry::new(callsign, memo)),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: format!("DstarCallsign {{ slot: {slot:?} }}"),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Stores one of the six own callsigns for D-STAR, with its memo (`DC`).
    ///
    /// The one that the slot had before is gone. [`Self::set_dstar_slot`] chooses
    /// the one that the radio transmits.
    ///
    /// # Errors
    ///
    /// [`Error::Transport`] and [`Error::CommandRejected`], as for every command.
    /// [`Error::Timeout`] also when the radio repeats another slot, callsign or
    /// memo than those that were sent.
    pub async fn set_dstar_callsign(
        &mut self,
        slot: DstarSlot,
        entry: &DstarCallsignEntry,
    ) -> Result<(), Error> {
        tracing::info!(?slot, %entry, "setting D-STAR callsign");
        let response = self
            .execute(Command::SetDstarCallsign {
                slot,
                callsign: entry.callsign.clone(),
                memo: entry.memo.clone(),
            })
            .await?;
        match response {
            Response::DstarCallsign { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "DstarCallsign".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Erases one of the six own callsigns for D-STAR and its memo (`DC` with
    /// spaces in both fields).
    ///
    /// # Errors
    ///
    /// Those of [`Self::set_dstar_callsign`].
    pub async fn clear_dstar_callsign(&mut self, slot: DstarSlot) -> Result<(), Error> {
        self.set_dstar_callsign(slot, &DstarCallsignEntry::default())
            .await
    }

    /// Reads which of the six own callsigns the radio transmits (`DS`).
    ///
    /// # Errors
    ///
    /// [`Error::Transport`], [`Error::Timeout`] and
    /// [`Error::CommandRejected`], as for every command.
    pub async fn get_dstar_slot(&mut self) -> Result<DstarSlot, Error> {
        tracing::debug!("reading D-STAR callsign slot");
        let response = self.execute(Command::GetDstarSlot).await?;
        match response {
            Response::DstarSlot { slot } => Ok(slot),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "DstarSlot".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Chooses the own callsign that the radio transmits (`DS`).
    ///
    /// # Errors
    ///
    /// [`Error::Transport`], [`Error::Timeout`] and
    /// [`Error::CommandRejected`], as for every command.
    pub async fn set_dstar_slot(&mut self, slot: DstarSlot) -> Result<(), Error> {
        tracing::info!(?slot, "setting D-STAR callsign slot");
        let response = self.execute(Command::SetDstarSlot { slot }).await?;
        match response {
            Response::DstarSlot { .. } => Ok(()),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "DstarSlot".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }

    /// Reads the DV Gateway mode, Menu 650 (`GW`).
    ///
    /// If the firmware version is not known yet, this method reads it first.
    ///
    /// # Errors
    ///
    /// [`Error::CommandUnavailableOnFirmware`] if the firmware is none of
    /// [`STANDARD_CAT_FIRMWARE_IDENTITIES`](super::STANDARD_CAT_FIRMWARE_IDENTITIES);
    /// then `GW` is not sent. Otherwise [`Error::Transport`], [`Error::Timeout`]
    /// and [`Error::CommandRejected`], as for every command.
    pub async fn read_gateway(&mut self) -> Result<DvGatewayMode, Error> {
        self.require_firmware_command("GW", super::FirmwareProfile::supports_bare_gateway)
            .await?;
        tracing::debug!("reading D-STAR gateway");
        let response = self.execute(Command::GetGateway).await?;
        match response {
            Response::Gateway { value } => Ok(value),
            other => Err(Error::Protocol(ProtocolError::UnexpectedResponse {
                expected: "Gateway".into(),
                actual: format!("{other:?}").into_bytes(),
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DstarCallsign, DstarMemo};
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[tokio::test]
    async fn a_slot_has_a_callsign_and_a_memo_or_nothing() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"DC 1\r", b"DC 1,N0CALL  ,D75A\r");
        mock.expect(b"DC 6\r", b"DC 6,,\r");

        let mut radio = Radio::new(mock);
        let first = radio.get_dstar_callsign(DstarSlot::new(1)?).await?;
        assert_eq!(first.callsign.as_str(), "N0CALL", "callsign of slot 1");
        assert_eq!(first.memo.as_str(), "D75A", "memo of slot 1");

        let last = radio.get_dstar_callsign(DstarSlot::new(6)?).await?;
        assert_eq!(last, DstarCallsignEntry::default(), "slot 6 is empty");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn storing_and_clearing_send_the_whole_width_of_both_fields() -> TestResult {
        let slot = DstarSlot::new(6)?;
        let entry = DstarCallsignEntry::new(DstarCallsign::new("N0CALL")?, DstarMemo::new("D75A")?);
        for echo in [&b"DC 6,        ,    \r"[..], &b"DC 6,,\r"[..]] {
            let mut mock = MockTransport::new();
            mock.expect(b"DC 6,N0CALL  ,D75A\r", b"DC 6,N0CALL  ,D75A\r");
            mock.expect(b"DC 6,        ,    \r", echo);

            let mut radio = Radio::new(mock);
            radio.set_dstar_callsign(slot, &entry).await?;
            radio.clear_dstar_callsign(slot).await?;
            radio.transport.assert_complete();
        }
        Ok(())
    }

    #[tokio::test]
    async fn the_slot_in_use_is_read_and_chosen() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"DS\r", b"DS 1\r");
        mock.expect(b"DS 2\r", b"DS 2\r");

        let mut radio = Radio::new(mock);
        let slot = radio.get_dstar_slot().await?;
        assert_eq!(slot, DstarSlot::new(1)?, "the slot in use");
        radio.set_dstar_slot(DstarSlot::new(2)?).await?;
        radio.transport.assert_complete();
        Ok(())
    }
}
