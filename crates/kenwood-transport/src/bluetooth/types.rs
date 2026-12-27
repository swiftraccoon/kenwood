//! Addresses, names, channels and the list of paired devices. Nothing here uses
//! Bluetooth.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use checked_newtype::{
    checked_integer_traits, checked_string_traits, checked_text_traits, forward_formats,
};

use crate::TransportError;
use crate::error::BluetoothParameterKind;

/// Stops an opening, or a list of devices, from another thread.
///
/// Clones share one flag. Once it is set it stays set, so create a new one for
/// the next attempt. It does not close a connection that is already open.
#[derive(Debug, Clone, Default)]
pub struct BluetoothOpenCancellation {
    requested: Arc<AtomicBool>,
}

impl BluetoothOpenCancellation {
    /// Create a flag that is not set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the flag. This can also be done before the operation starts.
    ///
    /// The operation then returns [`TransportError::BluetoothOpenInterrupted`]. If
    /// it was already complete, it still returns its connection, which you have to
    /// close.
    pub fn cancel(&self) {
        self.requested.store(true, Ordering::Release);
    }

    /// Return whether the flag is set.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    #[cfg(all(feature = "native-bluetooth", target_os = "macos"))]
    pub(super) fn check(&self) -> Result<(), TransportError> {
        if self.is_cancelled() {
            Err(TransportError::BluetoothOpenInterrupted)
        } else {
            Ok(())
        }
    }
}

/// The address of a Bluetooth device.
///
/// It is six hexadecimal numbers of two digits, with colons or with hyphens
/// between them. Upper and lower case are the same.
///
/// ```
/// use kenwood_transport::bluetooth::BluetoothAddress;
///
/// let address: BluetoothAddress = "00:11:22:aa:bb:cc".parse()?;
/// assert_eq!(address.as_str(), "00-11-22-AA-BB-CC");
/// assert!("00:11-22-AA-BB-CC".parse::<BluetoothAddress>().is_err());
/// # Ok::<(), kenwood_transport::TransportError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BluetoothAddress(String);

impl BluetoothAddress {
    /// Accept an address.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::BluetoothParameter`] for any other text, also one
    /// with both separators or with blanks around it.
    pub fn new(value: &str) -> Result<Self, TransportError> {
        let separator = value.as_bytes().get(2).copied();
        if value.len() != 17
            || !matches!(separator, Some(b':' | b'-'))
            || !value.bytes().enumerate().all(|(index, byte)| {
                if index % 3 == 2 {
                    Some(byte) == separator
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
        {
            return Err(invalid(BluetoothParameterKind::Address, value));
        }
        Ok(Self(
            value
                .chars()
                .map(|character| match character {
                    ':' => '-',
                    other => other.to_ascii_uppercase(),
                })
                .collect(),
        ))
    }

    /// Return the address in upper case, with hyphens.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_text_traits!(BluetoothAddress, TransportError);

impl From<BluetoothAddress> for String {
    fn from(value: BluetoothAddress) -> Self {
        value.0
    }
}

/// The name of a paired Bluetooth device, as the computer shows it.
///
/// Upper and lower case and blanks count.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BluetoothDeviceName(String);

impl BluetoothDeviceName {
    /// Accept a name of 1 to 1,024 bytes of UTF-8.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::BluetoothParameter`] for another length, for a
    /// control character and for a [`BluetoothAddress`]. Select a device by its
    /// address with [`BluetoothDeviceSelector::Address`].
    pub fn new(value: &str) -> Result<Self, TransportError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), TransportError> {
        if value.is_empty()
            || value.len() > 1024
            || value.chars().any(char::is_control)
            || value.parse::<BluetoothAddress>().is_ok()
        {
            Err(invalid(BluetoothParameterKind::DisplayName, value))
        } else {
            Ok(())
        }
    }

    /// Return the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(BluetoothDeviceName, TransportError);

/// Which paired device to connect to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BluetoothDeviceSelector {
    /// The device with this address.
    Address(BluetoothAddress),
    /// The device with this name. No other paired device may have the same.
    Name(BluetoothDeviceName),
}

impl BluetoothDeviceSelector {
    /// Return the address or the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Address(value) => value.as_str(),
            Self::Name(value) => value.as_str(),
        }
    }
}

impl AsRef<str> for BluetoothDeviceSelector {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// The number of an RFCOMM channel, from 1 to 30.
///
/// A device offers each of its services on a channel of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RfcommChannel(u8);

impl RfcommChannel {
    /// Accept a number from 1 to 30.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::BluetoothParameter`] for another number.
    pub fn new(value: u8) -> Result<Self, TransportError> {
        if (1..=30).contains(&value) {
            Ok(Self(value))
        } else {
            Err(invalid(
                BluetoothParameterKind::RfcommChannel,
                value.to_string(),
            ))
        }
    }

    /// Return the number.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(RfcommChannel, u8, get, TransportError);
forward_formats!(RfcommChannel, get: Display);

/// Which channel of a device to open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BluetoothService {
    /// This channel, for example the one that an earlier connection has reported.
    /// The services of the device are asked for only to wake its connection, and
    /// the answer is not used.
    FixedChannel(RfcommChannel),
    /// The channel of its service Serial Port (UUID 0x1101), which the device is
    /// asked for each time. The device must have exactly one such service.
    SerialPort,
}

/// A device from the list of paired devices. It can be switched off or far
/// away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedBluetoothDevice {
    pub(super) address: BluetoothAddress,
    pub(super) display_name: String,
}

impl PairedBluetoothDevice {
    /// Return the address.
    #[must_use]
    pub const fn address(&self) -> &BluetoothAddress {
        &self.address
    }

    /// Return the name that the computer has for the device, or its address if
    /// there is none. Select a device by its address, because this need not be a
    /// valid [`BluetoothDeviceName`].
    #[must_use]
    pub fn display_name(&self) -> &str {
        &self.display_name
    }
}

fn invalid(parameter: BluetoothParameterKind, value: impl Into<String>) -> TransportError {
    TransportError::BluetoothParameter {
        parameter,
        value: value.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn exact_addresses_normalize_only_valid_complete_hexadecimal_octets() -> TestResult {
        let expected: BluetoothAddress = "AA-BB-CC-DD-EE-FF".parse()?;
        for value in ["aa:bb:cc:dd:ee:ff", "AA-BB-CC-DD-EE-FF"] {
            assert_eq!(value.parse::<BluetoothAddress>()?, expected);
        }
        for value in [
            "",
            "TH-D75",
            "AA-BB-CC-DD-EE",
            "AA:BB-CC-DD-EE-FF",
            "GG-BB-CC-DD-EE-FF",
            " AA-BB-CC-DD-EE-FF",
        ] {
            assert!(matches!(
                value.parse::<BluetoothAddress>(),
                Err(TransportError::BluetoothParameter {
                    parameter: BluetoothParameterKind::Address,
                    ..
                })
            ));
        }
        assert_eq!(expected.to_string(), "AA-BB-CC-DD-EE-FF");
        assert_eq!(AsRef::<str>::as_ref(&expected), expected.as_str());
        Ok(())
    }

    #[test]
    fn channels_cover_the_entire_byte_domain_and_names_cannot_hide_addresses() -> TestResult {
        for value in u8::MIN..=u8::MAX {
            let channel = RfcommChannel::try_from(value);
            if (1..=30).contains(&value) {
                let channel = channel?;
                assert_eq!(u8::from(channel), value);
            } else {
                assert!(matches!(
                    channel,
                    Err(TransportError::BluetoothParameter {
                        parameter: BluetoothParameterKind::RfcommChannel,
                        ..
                    })
                ));
            }
        }
        for value in ["", "AA-BB-CC-DD-EE-FF", "Radio\0name", "Radio\nname"] {
            assert!(BluetoothDeviceName::new(value).is_err());
        }
        assert!(BluetoothDeviceName::new(&"a".repeat(1025)).is_err());
        assert_eq!(
            BluetoothDeviceName::new("Field 日本")?.as_str(),
            "Field 日本"
        );
        let name: BluetoothDeviceName = "Field 日本".parse()?;
        assert_eq!(name.as_ref(), "Field 日本");
        assert_eq!(name.to_string(), "Field 日本");
        Ok(())
    }

    #[test]
    fn cancellation_is_sticky_and_shared_by_clones() {
        let signal = BluetoothOpenCancellation::default();
        let other = signal.clone();
        assert!(!other.is_cancelled());
        signal.cancel();
        other.cancel();
        assert!(signal.is_cancelled());
        assert!(other.is_cancelled());
    }
}
