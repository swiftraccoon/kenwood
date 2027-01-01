//! Why no radio was found.

use kenwood_transport::TransportError;

use crate::error::debug_is_message;
use crate::transport::UsbRole;
use crate::transport::bluetooth::BLUETOOTH_NAMES;

debug_is_message!(FindError);

/// Why no radio was selected.
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum FindError {
    /// No USB port of a TM-D750 is there.
    #[error(
        "no TM-D750 was found on USB: connect the main unit or the panel without a hub, and turn \
         the radio on; with Mass Storage in Menu 980 it has no port for commands"
    )]
    NoRadio,
    /// More than one TM-D750 is connected.
    #[error("more than one TM-D750 was found, at {}; name one with TmD750::at", ports.join(", "))]
    Several {
        /// The names of the ports.
        ports: Vec<String>,
    },
    /// No TM-D750 is connected by this port.
    #[error("{}", not_connected(*role))]
    NoPort {
        /// The port that was asked for.
        role: UsbRole,
    },
    /// The port is not there or belongs to something else.
    #[error("{port} is no port of a TM-D750{}", found_at(ports))]
    NotTmD750 {
        /// The name of the port.
        port: String,
        /// The names of the USB ports that are one.
        ports: Vec<String>,
    },
    /// No paired device has a [name of the radio](BLUETOOTH_NAMES).
    #[error("{}", not_paired(paired))]
    NotPaired {
        /// The devices that are paired, each as `"name" (address)`.
        paired: Vec<String>,
    },
    /// Several paired devices have a [name of the radio](BLUETOOTH_NAMES).
    #[error(
        "more than one paired device has the name of a TM-D750: {}; give the address of one to \
         TmD750::bluetooth_at",
        radios.join(", ")
    )]
    SeveralPaired {
        /// These devices, each as `"name" (address)`.
        radios: Vec<String>,
    },
    /// On Linux this library does not know which devices are paired.
    #[error(
        "this library does not list the paired devices on Linux: look up the address of the radio \
         with `bluetoothctl devices Paired`, and give it to TmD750::bluetooth_at"
    )]
    NoPairedList,
    /// On this system the library connects over Bluetooth only by a serial port,
    /// such as the one that Windows gives a paired radio.
    #[error(
        "this library connects to a paired radio only on macOS and Linux; on Windows the radio has \
         a COM port: look up the outgoing one in the Bluetooth settings, and give its name to \
         TmD750::at"
    )]
    NoBluetooth,
    /// The ports of the computer, or its paired devices, could not be listed.
    #[error(transparent)]
    Ports(#[from] TransportError),
}

/// The end of a message about a wrong port: which ones are right.
fn found_at(ports: &[String]) -> String {
    match ports {
        [] => ", and no TM-D750 was found on USB".to_owned(),
        ports => format!("; one is at {}", ports.join(" and ")),
    }
}

/// Why there is no port of this kind.
const fn not_connected(role: UsbRole) -> &'static str {
    match role {
        UsbRole::MainUnit => {
            "no TM-D750 was found at the USB port of its main unit: connect it and turn the radio on"
        }
        UsbRole::OperationPanel => {
            "no TM-D750 was found at the USB port of its operation panel: connect it and turn the \
             radio on"
        }
        UsbRole::MassStorage => {
            "a TM-D750 that is a drive has no port for commands: set Menu 980 to COM+AF In/Out"
        }
    }
}

/// What to do when none of these devices is the radio.
fn not_paired(paired: &[String]) -> String {
    let names = BLUETOOTH_NAMES.join(" or ");
    let others = match paired {
        [] => ", and no other one either".to_owned(),
        paired => format!(
            ", but {}; if one of them is the radio, give its address to TmD750::bluetooth_at",
            paired.join(", ")
        ),
    };
    format!(
        "no device named {names} is paired with this computer{others}; to pair the radio, turn \
         Bluetooth on in its Menu 930, open its Menu 934 (Pairing Mode), and add it on the computer"
    )
}
