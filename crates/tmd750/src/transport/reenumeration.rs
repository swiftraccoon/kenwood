//! Finding a port again after the radio was gone from USB.
//!
//! The radio disconnects from USB when it leaves programming mode and when it
//! is reset, and comes back seconds later. Linux gives a port that comes back
//! the lowest free number, so `/dev/ttyACM1` can return as `/dev/ttyACM0`.
//! [`select_pinned`] looks for the port that was there before in a new list:
//!
//! ```
//! use kenwood_tmd750::transport::reenumeration::{Reenumeration, select_pinned};
//! use kenwood_tmd750::transport::{KENWOOD_VID, SerialCandidate, TMD750_MAIN_PID};
//!
//! let port = SerialCandidate {
//!     path: "/dev/ttyACM1".to_owned(),
//!     vid: Some(KENWOOD_VID),
//!     pid: Some(TMD750_MAIN_PID),
//! };
//! let moved = SerialCandidate { path: "/dev/ttyACM0".to_owned(), ..port.clone() };
//! assert_eq!(select_pinned(&port, &[]), Reenumeration::Absent);
//! assert_eq!(select_pinned(&port, &[moved.clone()]), Reenumeration::Ready(moved));
//! ```
//!
//! The USB ids do not tell two radios of this kind apart. When several are
//! connected, leave the ports of the others out of the list, and
//! [identify](crate::Radio::identify) the radio after opening the port.
//! [`UsbRadio`](crate::UsbRadio) does both and waits for the radio.

use super::SerialCandidate;

/// What a new list of ports says about the port that was there before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reenumeration {
    /// The port is there. Its path can be another one than before.
    Ready(SerialCandidate),
    /// No port has its USB ids. It can still come back.
    Absent,
    /// Its path is gone, and several ports have its USB ids, because several radios
    /// of this kind are connected. It can still come back with its old path.
    Ambiguous {
        /// The paths of these ports.
        paths: Vec<String>,
    },
}

/// Look for `original`, the port from before, in a new list that has each port
/// once.
///
/// It is the port with the same path and the same USB ids. When there is none, it
/// is the only port with the same USB ids, provided that these are of a TM-D750.
/// Every other port is left out of account, also one that has the old path now.
#[must_use]
pub fn select_pinned(original: &SerialCandidate, candidates: &[SerialCandidate]) -> Reenumeration {
    let same_ids: Vec<&SerialCandidate> = candidates
        .iter()
        .filter(|candidate| candidate.vid == original.vid && candidate.pid == original.pid)
        .collect();
    if let Some(port) = same_ids.iter().find(|port| port.path == original.path) {
        return Reenumeration::Ready((*port).clone());
    }
    match same_ids.as_slice() {
        [port] if original.is_tmd750() => Reenumeration::Ready((*port).clone()),
        [_, _, ..] if original.is_tmd750() => Reenumeration::Ambiguous {
            paths: same_ids.iter().map(|port| port.path.clone()).collect(),
        },
        _ => Reenumeration::Absent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{KENWOOD_VID, TMD750_MAIN_PID, TMD750_PANEL_PID};

    fn endpoint(path: &str, pid: u16) -> SerialCandidate {
        SerialCandidate {
            path: path.to_owned(),
            vid: Some(KENWOOD_VID),
            pid: Some(pid),
        }
    }

    #[test]
    fn a_port_with_its_old_path_is_found_beside_every_other_port() {
        for (selected, other) in [
            (TMD750_MAIN_PID, TMD750_PANEL_PID),
            (TMD750_PANEL_PID, TMD750_MAIN_PID),
        ] {
            let original = endpoint("/dev/ttyACM1", selected);
            let candidates = [
                endpoint("/dev/ttyACM0", other),
                endpoint("/dev/ttyACM2", selected),
                SerialCandidate {
                    path: "/dev/ttyS0".to_owned(),
                    vid: None,
                    pid: None,
                },
                original.clone(),
            ];
            assert_eq!(
                select_pinned(&original, &candidates),
                Reenumeration::Ready(original)
            );
        }
    }

    #[test]
    fn a_port_that_comes_back_under_another_path_is_found_by_its_usb_ids() {
        let original = endpoint("/dev/ttyACM1", TMD750_PANEL_PID);
        let moved = endpoint("/dev/ttyACM0", TMD750_PANEL_PID);
        // The other port of the radio has the old path now.
        let other = endpoint("/dev/ttyACM1", TMD750_MAIN_PID);
        for candidates in [vec![moved.clone()], vec![other, moved.clone()]] {
            assert_eq!(
                select_pinned(&original, &candidates),
                Reenumeration::Ready(moved.clone())
            );
        }
    }

    #[test]
    fn a_port_whose_usb_ids_are_missing_is_waited_for() {
        let original = endpoint("/dev/ttyACM0", TMD750_MAIN_PID);
        let mut foreign = original.clone();
        foreign.vid = Some(0x1234);
        for candidates in [
            vec![],
            vec![endpoint("/dev/ttyACM0", TMD750_PANEL_PID)],
            vec![foreign],
        ] {
            assert_eq!(select_pinned(&original, &candidates), Reenumeration::Absent);
        }
    }

    #[test]
    fn two_other_radios_leave_it_open_which_port_it_is() {
        let original = endpoint("/dev/ttyACM0", TMD750_MAIN_PID);
        let mut candidates = vec![
            endpoint("/dev/ttyACM1", TMD750_MAIN_PID),
            endpoint("/dev/ttyACM2", TMD750_MAIN_PID),
        ];
        assert_eq!(
            select_pinned(&original, &candidates),
            Reenumeration::Ambiguous {
                paths: vec!["/dev/ttyACM1".to_owned(), "/dev/ttyACM2".to_owned()],
            }
        );
        candidates.push(original.clone());
        assert_eq!(
            select_pinned(&original, &candidates),
            Reenumeration::Ready(original)
        );
    }

    #[test]
    fn a_port_without_the_ids_of_the_radio_is_only_found_under_its_path() {
        for (vid, pid) in [(None, None), (Some(0x0403), Some(0x6001))] {
            let original = SerialCandidate {
                path: "/dev/ttyUSB0".to_owned(),
                vid,
                pid,
            };
            let other = SerialCandidate {
                path: "/dev/ttyUSB1".to_owned(),
                ..original.clone()
            };
            assert_eq!(
                select_pinned(&original, std::slice::from_ref(&other)),
                Reenumeration::Absent
            );
            assert_eq!(
                select_pinned(&original, &[other, original.clone()]),
                Reenumeration::Ready(original)
            );
        }
    }
}
