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
//! The USB ids do not tell two radios of this kind apart, so the port of
//! another radio would be found while this one is away. [`OtherRadios`] leaves
//! it out. When another radio can have been connected meanwhile, also compare
//! the [serial number](crate::Radio::get_serial_information) after opening the
//! port. [`TmD750`](crate::TmD750) does both and waits for the radio.

use super::SerialCandidate;

/// The ports of other radios that are connected in the same way as this one.
///
/// Make it while this radio is there. While it is away, look for its port only
/// in what [`Self::leave_out`] returns:
///
/// ```
/// use kenwood_tmd750::transport::reenumeration::{OtherRadios, Reenumeration, select_pinned};
/// use kenwood_tmd750::transport::{KENWOOD_VID, SerialCandidate, TMD750_MAIN_PID};
///
/// let port = SerialCandidate {
///     path: "/dev/ttyACM0".to_owned(),
///     vid: Some(KENWOOD_VID),
///     pid: Some(TMD750_MAIN_PID),
/// };
/// let other = SerialCandidate { path: "/dev/ttyACM2".to_owned(), ..port.clone() };
/// let mut others = OtherRadios::beside(&port, &[port.clone(), other.clone()]);
///
/// // The radio starts again.
/// let ports = others.leave_out(vec![other]);
/// assert_eq!(select_pinned(&port, &ports), Reenumeration::Absent);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OtherRadios {
    ports: Vec<SerialCandidate>,
}

impl OtherRadios {
    /// The radios in `candidates` besides the one at `port`: the ports with the
    /// same USB ids and another path.
    #[must_use]
    pub fn beside(port: &SerialCandidate, candidates: &[SerialCandidate]) -> Self {
        let others = candidates
            .iter()
            .filter(|other| are_alike(other, port) && other.path != port.path);
        Self {
            ports: others.cloned().collect(),
        }
    }

    /// The radios in `candidates`, a list from the time while this one is away:
    /// every port of a TM-D750.
    pub(crate) fn while_away(mut candidates: Vec<SerialCandidate>) -> Self {
        candidates.retain(SerialCandidate::is_tmd750);
        Self { ports: candidates }
    }

    /// Look for those [`beside`](Self::beside) the radio again, and keep the ports
    /// with other USB ids that are still in `candidates`.
    pub(crate) fn look_beside(&mut self, port: &SerialCandidate, candidates: &[SerialCandidate]) {
        self.ports
            .retain(|other| candidates.contains(other) && !are_alike(other, port));
        self.ports.extend(Self::beside(port, candidates).ports);
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.ports.is_empty()
    }

    /// The ports of a new list without those of the other radios.
    ///
    /// A port that is not in the list any more is forgotten, because this radio
    /// can come back under its path.
    #[must_use]
    pub fn leave_out(&mut self, mut candidates: Vec<SerialCandidate>) -> Vec<SerialCandidate> {
        self.ports.retain(|port| candidates.contains(port));
        candidates.retain(|port| !self.ports.contains(port));
        candidates
    }
}

/// Whether two ports have the same USB ids.
fn are_alike(one: &SerialCandidate, other: &SerialCandidate) -> bool {
    one.vid == other.vid && one.pid == other.pid
}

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
/// It is the port with the same path and the same USB ids. When there is none,
/// it is the only port with the same USB ids, provided that these are of a
/// TM-D750. Every other port is left out of account, also one that has the old
/// path now.
#[must_use]
pub fn select_pinned(original: &SerialCandidate, candidates: &[SerialCandidate]) -> Reenumeration {
    let same_ids: Vec<&SerialCandidate> = candidates
        .iter()
        .filter(|candidate| are_alike(candidate, original))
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

    /// Both radios start, and get each other's paths.
    #[test]
    fn the_port_of_another_radio_is_left_out_until_it_goes_away() {
        let original = endpoint("/dev/ttyACM0", TMD750_MAIN_PID);
        let other = endpoint("/dev/ttyACM1", TMD750_MAIN_PID);
        let panel = endpoint("/dev/ttyACM2", TMD750_PANEL_PID);
        let all = [original.clone(), other.clone(), panel.clone()];
        let mut others = OtherRadios::beside(&original, &all);
        assert!(!others.is_empty(), "{others:?}");
        assert_eq!(
            others.leave_out(all.to_vec()),
            [original.clone(), panel.clone()]
        );
        assert_eq!(
            others.leave_out(vec![other.clone(), panel.clone()]),
            std::slice::from_ref(&panel)
        );
        assert_eq!(
            others.leave_out(vec![panel.clone()]),
            std::slice::from_ref(&panel)
        );
        let ports = others.leave_out(vec![other.clone(), panel.clone()]);
        assert_eq!(
            select_pinned(&original, &ports),
            Reenumeration::Ready(other)
        );
        assert!(
            OtherRadios::beside(&original, &[original.clone(), panel]).is_empty(),
            "the panel is a part of the same radio, as far as is known"
        );
    }

    #[test]
    fn a_port_that_stays_while_the_radio_is_away_is_left_out() {
        let original = endpoint("/dev/ttyACM0", TMD750_MAIN_PID);
        let panel = endpoint("/dev/ttyACM2", TMD750_PANEL_PID);
        let foreign = endpoint("/dev/ttyACM3", 0x9023);
        let mut others = OtherRadios::while_away(vec![panel.clone(), foreign.clone()]);
        let second = endpoint("/dev/ttyACM1", TMD750_MAIN_PID);
        let mut all = vec![original.clone(), second, panel, foreign.clone()];
        others.look_beside(&original, &all);
        assert_eq!(
            others.leave_out(all.clone()),
            [original.clone(), foreign.clone()],
            "it stays known beside those of the same kind"
        );
        let panel = all.remove(2);
        others.look_beside(&original, &all);
        all.push(panel.clone());
        assert_eq!(
            others.leave_out(all),
            [original, foreign, panel],
            "a port that has gone away can be that of any radio"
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
