//! Which radio answers, and whether Azimuth works with its firmware.

use kenwood_thd75::Radio;
use kenwood_thd75::radio::AZIMUTH_AUTOMATION_FIRMWARE;
use kenwood_thd75::types::{FirmwareIdentity, SerialNumber};
use kenwood_transport::Transport;

/// The firmware of a radio, if Azimuth does not work with it.
///
/// Azimuth works only with firmware `1.03.AZM`, because the screen and the keys
/// need the automation in it. A session with another firmware does not begin,
/// and no call changes a menu of such a radio.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Record)]
#[error("the radio has firmware {actual}, and Azimuth works only with {required}")]
pub struct UnsupportedFirmware {
    /// Version of the radio (CAT `FV`), such as `1.03`.
    pub actual: String,
    /// The version that Azimuth works with.
    pub required: String,
}

/// Return an error unless Azimuth works with this firmware.
pub(crate) fn require_firmware(firmware: &FirmwareIdentity) -> Result<(), UnsupportedFirmware> {
    if firmware.as_str() == AZIMUTH_AUTOMATION_FIRMWARE {
        return Ok(());
    }
    Err(UnsupportedFirmware {
        actual: firmware.as_str().to_owned(),
        required: AZIMUTH_AUTOMATION_FIRMWARE.to_owned(),
    })
}

/// Ask a TH-D75 for its firmware version and its serial number (`ID`, `FV`,
/// `AE`).
///
/// Return a text that names the missing answer if one is missing or if it is
/// another model.
pub(crate) async fn read_identity<T: Transport>(
    radio: &mut Radio<T>,
) -> Result<(SerialNumber, FirmwareIdentity), String> {
    let _model = radio
        .identify()
        .await
        .map_err(|error| format!("could not read the model: {error}"))?;
    let firmware = radio
        .get_firmware_version()
        .await
        .map_err(|error| format!("could not read the firmware version: {error}"))?;
    let (serial_number, _model_code) = radio
        .get_serial_information()
        .await
        .map_err(|error| format!("could not read the serial number: {error}"))?
        .into_parts();
    Ok((serial_number, firmware))
}

#[cfg(test)]
mod tests {
    use kenwood_transport::MockTransport;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn azimuth_works_with_one_firmware() -> TestResult {
        assert_eq!(
            require_firmware(&FirmwareIdentity::new("1.03.AZM")?),
            Ok(()),
            "the firmware with the automation"
        );
        for version in ["1.03", "1.03.000", "1.03.AZN", "1.04", "1.04.AZM"] {
            let refusal = UnsupportedFirmware {
                actual: version.to_owned(),
                required: "1.03.AZM".to_owned(),
            };
            assert_eq!(
                require_firmware(&FirmwareIdentity::new(version)?),
                Err(refusal),
                "firmware {version}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_answer_is_named() -> TestResult {
        const MODEL: (&[u8], &[u8]) = (b"ID\r", b"ID TH-D75\r");
        const FIRMWARE: (&[u8], &[u8]) = (b"FV\r", b"FV 1.03.AZM\r");
        const SERIAL_NUMBER: (&[u8], &[u8]) = (b"AE\r", b"AE SYN00001,K01\r");

        let read = async |answers: &[(&[u8], &[u8])]| {
            let mut mock = MockTransport::new();
            for (question, answer) in answers {
                mock.expect(*question, *answer);
            }
            read_identity(&mut Radio::new(mock)).await
        };

        let (serial_number, firmware) = read(&[MODEL, FIRMWARE, SERIAL_NUMBER]).await?;
        assert_eq!(serial_number.as_str(), "SYN00001", "the serial number");
        assert_eq!(firmware.as_str(), "1.03.AZM", "the firmware");

        for (answers, missing) in [
            ([(MODEL.0, b"ID TM-D750\r".as_slice())].as_slice(), "model"),
            (&[MODEL, (FIRMWARE.0, b"?\r")], "firmware version"),
            (
                &[MODEL, FIRMWARE, (SERIAL_NUMBER.0, b"AE NOT-A-SERIAL,K01\r")],
                "serial number",
            ),
        ] {
            let result = read(answers).await;
            // The text of the library can name the missing answer too.
            let start = format!("could not read the {missing}: ");
            assert!(
                matches!(&result, Err(detail) if detail.starts_with(&start)),
                "without the {missing}: {result:?}"
            );
        }
        Ok(())
    }
}
