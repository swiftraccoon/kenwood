//! Finding the radio among the paired Bluetooth devices.
//!
//! On macOS, `BluetoothTransport::paired_devices` of `kenwood-transport` lists
//! the paired devices. It needs the feature `native-bluetooth` of that crate.
//! [`select_paired_device`] picks the radio from such a list:
//!
//! ```
//! use kenwood_tmd750::transport::bluetooth::select_paired_device;
//!
//! let paired = [("00:11:22:33:44:55", "TM-D750"), ("66:77:88:99:AA:BB", "Headset")];
//! assert_eq!(select_paired_device(paired), Ok("00:11:22:33:44:55"));
//! ```
//!
//! `BluetoothTransport::open` connects to that address. Let
//! `BluetoothService::SerialPort` look up the channel of the radio, because it
//! is not always the same. Then give the connection to
//! [`Radio::new_bluetooth`](crate::Radio::new_bluetooth), which waits longer
//! for the first answer. Another device can have the same name, so
//! [identify](crate::Radio::identify) the radio first.

use std::fmt;

/// The names under which a computer lists a paired TM-D750.
///
/// With firmware 1.02 the radio calls itself `stm32mp1-ex5240`, the name of its
/// system-on-chip. Some computers show `TM-D750` instead.
pub const BLUETOOTH_NAMES: [&str; 2] = ["TM-D750", "stm32mp1-ex5240"];

/// Return the address of the one device that has one of the
/// [`BLUETOOTH_NAMES`].
///
/// `devices` has the address and the name of each paired device. The name has
/// to be the same to the letter, with its capitals and spaces.
///
/// # Errors
///
/// Returns [`BluetoothSelectionError::NoCandidate`] when no device has such a
/// name, and [`BluetoothSelectionError::Ambiguous`] when several have, or when
/// the address is there twice.
pub fn select_paired_device<A, N>(
    devices: impl IntoIterator<Item = (A, N)>,
) -> Result<A, BluetoothSelectionError>
where
    A: Clone + PartialEq + fmt::Display,
    N: AsRef<str>,
{
    let devices: Vec<(A, N)> = devices.into_iter().collect();
    let listed = |name: &N| BLUETOOTH_NAMES.contains(&name.as_ref());
    let mut matching = devices.iter().filter(|(_, name)| listed(name));
    let Some((address, _)) = matching.next() else {
        return Err(BluetoothSelectionError::NoCandidate);
    };
    let records = devices
        .iter()
        .filter(|(candidate, _)| candidate == address)
        .count();
    if matching.next().is_some() || records != 1 {
        let candidates = devices
            .iter()
            .filter(|(candidate, name)| listed(name) || candidate == address)
            .map(|(candidate, name)| format!("{:?} ({candidate})", name.as_ref()))
            .collect();
        return Err(BluetoothSelectionError::Ambiguous { candidates });
    }
    Ok(address.clone())
}

/// Why [`select_paired_device`] returned no address.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BluetoothSelectionError {
    /// No paired device has one of the [`BLUETOOTH_NAMES`].
    #[error("no paired device is named TM-D750 or stm32mp1-ex5240")]
    NoCandidate,
    /// Several paired devices have such a name, or the address of the one that has
    /// is there twice.
    #[error("paired TM-D750 selection is ambiguous: {}", candidates.join(", "))]
    Ambiguous {
        /// These devices, each as `"name" (address)`.
        candidates: Vec<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn one_exactly_named_record_is_selected() -> TestResult {
        for name in BLUETOOTH_NAMES {
            let selected = select_paired_device([
                ("01:23:45:67:89:AC", "TH-D75"),
                ("01:23:45:67:89:AB", name),
            ])?;
            assert_eq!(selected, "01:23:45:67:89:AB");
        }
        for name in [
            "TH-D75",
            "tm-d750",
            "TM-D750 ",
            "TM-D750-2",
            "",
            "stm32mp1",
            "stm32mp1-ex5241",
            "STM32MP1-EX5240",
            "stm32mp1-ex5240 ",
        ] {
            assert_eq!(
                select_paired_device([("01:23:45:67:89:AB", name)]),
                Err(BluetoothSelectionError::NoCandidate),
                "{name:?}"
            );
        }
        assert_eq!(
            select_paired_device(Vec::<(&str, &str)>::new()),
            Err(BluetoothSelectionError::NoCandidate)
        );
        Ok(())
    }

    #[test]
    fn several_candidates_or_a_repeated_address_are_ambiguous() {
        let first = "01:23:45:67:89:AB";
        let second = "01:23:45:67:89:AC";
        for records in [
            [(first, "stm32mp1-ex5240"), (second, "TM-D750")],
            [(first, "TM-D750"), (first, "TM-D750")],
            [(first, "TM-D750"), (first, "other name")],
        ] {
            let result = select_paired_device(records);
            assert!(
                matches!(&result, Err(BluetoothSelectionError::Ambiguous { candidates })
                    if candidates.len() == 2),
                "{records:?}: {result:?}"
            );
        }
        let message = select_paired_device([(first, "stm32mp1-ex5240"), (second, "TM-D750")])
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        for expected in ["ambiguous", "stm32mp1-ex5240", "TM-D750", first, second] {
            assert!(message.contains(expected), "{message}");
        }
    }
}
