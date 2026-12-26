//! Finding a port again after the radio was gone from USB.
//!
//! The radio disconnects from USB when it leaves programming mode and when it
//! is reset, and comes back seconds later. [`select_pinned`] looks for the port
//! that was there before in a new list:
//!
//! ```
//! use kenwood_tmd750::transport::reenumeration::{Reenumeration, select_pinned};
//! use kenwood_tmd750::transport::{KENWOOD_VID, SerialCandidate, TMD750_MAIN_PID};
//!
//! let port = SerialCandidate {
//!     path: "/dev/cu.usbmodem101".to_owned(),
//!     vid: Some(KENWOOD_VID),
//!     pid: Some(TMD750_MAIN_PID),
//! };
//! assert_eq!(select_pinned(&port, &[]), Reenumeration::Absent);
//! assert_eq!(select_pinned(&port, &[port.clone()]), Reenumeration::Ready(port.clone()));
//! ```
//!
//! It is the same port when the path and the USB ids are the same. Another
//! radio can have both, so [identify](crate::Radio::identify) the radio after
//! opening the port. [`readiness`](crate::radio::readiness) does all of this
//! and waits for the radio.
//!
//! macOS has two names for each port, `/dev/cu.` and `/dev/tty.` with the same
//! ending.

use std::collections::BTreeMap;

use super::SerialCandidate;

/// What a new list of ports says about the port that was there before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reenumeration {
    /// The port is there, with the same path and the same USB ids.
    Ready(SerialCandidate),
    /// No port has its USB ids. It can still come back.
    Absent,
    /// The list does not tell which port it is. Looking again does not help.
    Rejected(ReenumerationRejection),
}

/// Why a list of ports does not tell which one was there before.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReenumerationRejection {
    /// The port from before has no path, or not the USB ids of a TM-D750.
    #[error("the pinned endpoint is not a recognized TM-D750 USB endpoint")]
    UnrecognizedOriginal,
    /// The same port is in the list with different USB ids.
    #[error("USB metadata conflicts for serial service {path}")]
    ConflictingMetadata {
        /// A path of this port.
        path: String,
    },
    /// The port at this path has other USB ids now.
    #[error("USB metadata changed for the pinned serial service {path}")]
    SelectedEndpointChanged {
        /// The path, or the other macOS name of the port.
        path: String,
    },
    /// Several ports have the USB ids, for example because two radios are
    /// connected.
    #[error("multiple serial services carry the original USB vendor/product ids: {paths:?}")]
    AmbiguousEndpoints {
        /// The paths of these ports, sorted.
        paths: Vec<String>,
    },
    /// The only port with the USB ids has another path. It can belong to another
    /// radio.
    #[error("the pinned path is absent; its USB vendor/product ids are present at {path}")]
    DifferentPath {
        /// The path of this port.
        path: String,
    },
}

/// Look for `original`, the port from before, in a new list.
///
/// After [`Reenumeration::Absent`] it makes sense to list the ports again
/// later. Two entries with the two macOS names of a port count as one port, but
/// `original` is only found under the name that it has itself. Entries with
/// other USB ids do not matter, unless they are for the same port.
#[must_use]
pub fn select_pinned(original: &SerialCandidate, candidates: &[SerialCandidate]) -> Reenumeration {
    if original.path.is_empty() || !original.is_tmd750() {
        return Reenumeration::Rejected(ReenumerationRejection::UnrecognizedOriginal);
    }
    if let Some(path) = conflicting_metadata(original, candidates) {
        return Reenumeration::Rejected(ReenumerationRejection::ConflictingMetadata {
            path: path.to_owned(),
        });
    }
    let selected_service = service_name(&original.path);
    if let Some(observed) = candidates.iter().find(|candidate| {
        service_name(&candidate.path) == selected_service && !same_usb_ids(original, candidate)
    }) {
        return Reenumeration::Rejected(ReenumerationRejection::SelectedEndpointChanged {
            path: observed.path.clone(),
        });
    }
    let selected = candidates
        .iter()
        .find(|candidate| candidate.path == original.path);
    let matching = deduplicate_aliases(
        candidates
            .iter()
            .filter(|candidate| same_usb_ids(original, candidate))
            .cloned(),
    );
    match matching.as_slice() {
        [] => Reenumeration::Absent,
        [candidate] => selected.map_or_else(
            || {
                Reenumeration::Rejected(ReenumerationRejection::DifferentPath {
                    path: candidate.path.clone(),
                })
            },
            |selected| Reenumeration::Ready(selected.clone()),
        ),
        multiple => {
            let mut paths = multiple
                .iter()
                .map(|candidate| candidate.path.clone())
                .collect::<Vec<_>>();
            paths.sort_unstable();
            Reenumeration::Rejected(ReenumerationRejection::AmbiguousEndpoints { paths })
        }
    }
}

/// Whether [`select_pinned`] finds `endpoint` in the list.
#[must_use]
pub fn is_unambiguous(endpoint: &SerialCandidate, candidates: &[SerialCandidate]) -> bool {
    matches!(select_pinned(endpoint, candidates), Reenumeration::Ready(selected) if selected == *endpoint)
}

/// What the two macOS names of a port have in common: the part after `/dev/cu.`
/// or `/dev/tty.`. It is `None` for any other path.
#[must_use]
pub fn macos_service_name(path: &str) -> Option<&str> {
    path.strip_prefix("/dev/cu.")
        .or_else(|| path.strip_prefix("/dev/tty."))
}

/// Whether two entries are for the same port: they have the same path, or they
/// are its two macOS names and have the same USB ids.
#[must_use]
pub fn are_aliases(first: &SerialCandidate, second: &SerialCandidate) -> bool {
    if first.path == second.path {
        return true;
    }
    same_usb_ids(first, second)
        && macos_service_name(&first.path)
            .zip(macos_service_name(&second.path))
            .is_some_and(|(first_service, second_service)| first_service == second_service)
}

/// Keep one entry for each port, in the same order. Of the two macOS names it
/// keeps `/dev/cu.`, and otherwise the entry that comes first.
#[must_use]
pub fn deduplicate_aliases(
    candidates: impl IntoIterator<Item = SerialCandidate>,
) -> Vec<SerialCandidate> {
    let mut unique: Vec<SerialCandidate> = Vec::new();
    for candidate in candidates {
        if let Some(existing) = unique
            .iter_mut()
            .find(|existing| are_aliases(existing, &candidate))
        {
            if candidate.path.starts_with("/dev/cu.") && !existing.path.starts_with("/dev/cu.") {
                *existing = candidate;
            }
        } else {
            unique.push(candidate);
        }
    }
    unique
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ServiceName<'a> {
    MacOs(&'a str),
    Other(&'a str),
}

/// One port in a list: its first entry, and the path of an entry that has other
/// USB ids than that.
struct ObservedService<'a> {
    first: &'a SerialCandidate,
    conflicting_path: Option<&'a str>,
    contains_original_ids: bool,
}

fn conflicting_metadata<'a>(
    original: &SerialCandidate,
    candidates: &'a [SerialCandidate],
) -> Option<&'a str> {
    let selected_service = service_name(&original.path);
    let mut services = BTreeMap::new();
    for candidate in candidates {
        let observed = services
            .entry(service_name(&candidate.path))
            .or_insert(ObservedService {
                first: candidate,
                conflicting_path: None,
                contains_original_ids: false,
            });
        observed.contains_original_ids |= same_usb_ids(original, candidate);
        if !same_usb_ids(observed.first, candidate) {
            observed.conflicting_path = Some(&candidate.path);
        }
    }
    services.into_iter().find_map(|(name, observed)| {
        if name == selected_service || observed.contains_original_ids {
            observed.conflicting_path
        } else {
            None
        }
    })
}

fn service_name(path: &str) -> ServiceName<'_> {
    macos_service_name(path).map_or(ServiceName::Other(path), ServiceName::MacOs)
}

fn same_usb_ids(first: &SerialCandidate, second: &SerialCandidate) -> bool {
    first.vid == second.vid && first.pid == second.pid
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
    fn exact_pinned_endpoint_is_ready_without_consuming_snapshots() {
        let original = endpoint("/dev/cu.usbmodem101", TMD750_MAIN_PID);
        let candidates = vec![original.clone()];
        assert_eq!(
            select_pinned(&original, &candidates),
            Reenumeration::Ready(original.clone())
        );
        assert!(is_unambiguous(&original, &candidates));
        assert_eq!(candidates, [original]);
    }

    #[test]
    fn missing_target_waits_without_selecting_another_usb_role() {
        let original = endpoint("/dev/cu.usbmodem101", TMD750_MAIN_PID);
        let panel = endpoint("/dev/cu.usbmodem201", TMD750_PANEL_PID);
        let mut foreign = endpoint("/dev/cu.foreign", TMD750_MAIN_PID);
        foreign.vid = Some(0x1234);
        for candidates in [vec![], vec![panel], vec![foreign]] {
            assert_eq!(select_pinned(&original, &candidates), Reenumeration::Absent);
        }
    }

    #[test]
    fn ready_selection_ignores_other_roles_and_unrelated_ports() {
        for (selected_role, other_role) in [
            (TMD750_MAIN_PID, TMD750_PANEL_PID),
            (TMD750_PANEL_PID, TMD750_MAIN_PID),
        ] {
            let original = endpoint("/dev/cu.selected", selected_role);
            let candidates = [
                endpoint("/dev/cu.other-role", other_role),
                SerialCandidate {
                    path: "unrelated".to_owned(),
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
    fn replacement_path_and_alias_only_presence_are_rejected() {
        for (selected, replacement) in [
            ("/dev/cu.usbmodem101", "/dev/cu.usbmodem102"),
            ("/dev/cu.usbmodem101", "/dev/tty.usbmodem101"),
            ("/dev/tty.usbmodem101", "/dev/cu.usbmodem101"),
            ("COM7", "COM8"),
            ("COM7", "com7"),
        ] {
            let original = endpoint(selected, TMD750_MAIN_PID);
            let candidates = [endpoint(replacement, TMD750_MAIN_PID)];
            assert_eq!(
                select_pinned(&original, &candidates),
                Reenumeration::Rejected(ReenumerationRejection::DifferentPath {
                    path: replacement.to_owned(),
                })
            );
            assert!(!is_unambiguous(&original, &candidates));
        }
    }

    #[test]
    fn matching_aliases_and_identical_duplicates_preserve_the_exact_selection() {
        let callout = endpoint("/dev/cu.usbmodem101", TMD750_MAIN_PID);
        let dialin = endpoint("/dev/tty.usbmodem101", TMD750_MAIN_PID);
        for original in [&callout, &dialin] {
            for candidates in [
                vec![dialin.clone(), callout.clone(), dialin.clone()],
                vec![callout.clone(), callout.clone(), dialin.clone()],
            ] {
                assert_eq!(
                    select_pinned(original, &candidates),
                    Reenumeration::Ready(original.clone())
                );
            }
        }
    }

    #[test]
    fn multiple_same_role_services_are_rejected_after_alias_deduplication() {
        let original = endpoint("/dev/cu.usbmodem101", TMD750_MAIN_PID);
        let mut candidates = vec![
            endpoint("/dev/tty.usbmodem202", TMD750_MAIN_PID),
            original.clone(),
            endpoint("/dev/cu.usbmodem202", TMD750_MAIN_PID),
            endpoint("/dev/tty.usbmodem101", TMD750_MAIN_PID),
        ];
        let expected = Reenumeration::Rejected(ReenumerationRejection::AmbiguousEndpoints {
            paths: vec![
                "/dev/cu.usbmodem101".to_owned(),
                "/dev/cu.usbmodem202".to_owned(),
            ],
        });
        assert_eq!(select_pinned(&original, &candidates), expected);
        candidates.reverse();
        assert_eq!(select_pinned(&original, &candidates), expected);
        let absent_original = endpoint("/dev/cu.absent", TMD750_MAIN_PID);
        assert_eq!(select_pinned(&absent_original, &candidates), expected);
    }

    #[test]
    fn changed_or_missing_selected_usb_metadata_is_rejected() {
        let original = endpoint("/dev/cu.usbmodem101", TMD750_MAIN_PID);
        for (vid, pid) in [
            (Some(KENWOOD_VID), Some(TMD750_PANEL_PID)),
            (Some(0x1234), Some(TMD750_MAIN_PID)),
            (None, Some(TMD750_MAIN_PID)),
            (Some(KENWOOD_VID), None),
            (None, None),
        ] {
            let observed = SerialCandidate {
                path: original.path.clone(),
                vid,
                pid,
            };
            assert_eq!(
                select_pinned(&original, &[observed]),
                Reenumeration::Rejected(ReenumerationRejection::SelectedEndpointChanged {
                    path: original.path.clone(),
                })
            );
        }
    }

    #[test]
    fn changed_metadata_on_an_alias_is_not_treated_as_temporary_absence() {
        for (selected, alias) in [
            ("/dev/cu.usbmodem101", "/dev/tty.usbmodem101"),
            ("/dev/tty.usbmodem101", "/dev/cu.usbmodem101"),
        ] {
            let original = endpoint(selected, TMD750_MAIN_PID);
            for (vid, pid) in [
                (Some(KENWOOD_VID), Some(TMD750_PANEL_PID)),
                (Some(0x1234), Some(TMD750_MAIN_PID)),
                (None, Some(TMD750_MAIN_PID)),
                (Some(KENWOOD_VID), None),
                (None, None),
            ] {
                let observed = SerialCandidate {
                    path: alias.to_owned(),
                    vid,
                    pid,
                };
                assert_eq!(
                    select_pinned(&original, &[observed]),
                    Reenumeration::Rejected(ReenumerationRejection::SelectedEndpointChanged {
                        path: alias.to_owned(),
                    })
                );
            }
        }
    }

    #[test]
    fn duplicate_paths_and_aliases_cannot_hide_conflicting_metadata() {
        let original = endpoint("/dev/cu.usbmodem101", TMD750_MAIN_PID);
        for path in [original.path.as_str(), "/dev/tty.usbmodem101"] {
            for (vid, pid) in [
                (Some(KENWOOD_VID), Some(TMD750_PANEL_PID)),
                (None, Some(TMD750_MAIN_PID)),
                (Some(KENWOOD_VID), None),
            ] {
                let conflicting = SerialCandidate {
                    path: path.to_owned(),
                    vid,
                    pid,
                };
                let mut candidates = [original.clone(), conflicting];
                assert!(matches!(
                    select_pinned(&original, &candidates),
                    Reenumeration::Rejected(ReenumerationRejection::ConflictingMetadata { .. })
                ));
                candidates.reverse();
                assert!(matches!(
                    select_pinned(&original, &candidates),
                    Reenumeration::Rejected(ReenumerationRejection::ConflictingMetadata { .. })
                ));
            }
        }
    }

    #[test]
    fn unrelated_inconsistent_services_do_not_block_the_pinned_endpoint() {
        let original = endpoint("/dev/cu.selected", TMD750_MAIN_PID);
        let panel = endpoint("/dev/cu.other-role", TMD750_PANEL_PID);
        let unknown_alias = SerialCandidate {
            path: "/dev/tty.other-role".to_owned(),
            vid: None,
            pid: None,
        };
        let mut candidates = vec![panel, unknown_alias];
        assert_eq!(select_pinned(&original, &candidates), Reenumeration::Absent);
        candidates.push(original.clone());
        assert_eq!(
            select_pinned(&original, &candidates),
            Reenumeration::Ready(original)
        );
    }

    #[test]
    fn contradictions_on_another_same_role_service_are_not_ignored() {
        let original = endpoint("/dev/cu.selected", TMD750_MAIN_PID);
        let other = endpoint("/dev/cu.other-main", TMD750_MAIN_PID);
        let unknown_alias = SerialCandidate {
            path: "/dev/tty.other-main".to_owned(),
            vid: None,
            pid: None,
        };
        let mut candidates = vec![unknown_alias, other.clone(), other];
        for selected_present in [false, true] {
            if selected_present {
                candidates.push(original.clone());
            }
            for _ in 0..2 {
                assert!(matches!(
                    select_pinned(&original, &candidates),
                    Reenumeration::Rejected(ReenumerationRejection::ConflictingMetadata { .. })
                ));
                candidates.reverse();
            }
        }
    }

    #[test]
    fn unrecognized_original_snapshots_are_rejected() {
        for original in [
            endpoint("", TMD750_MAIN_PID),
            endpoint("/dev/cu.other-radio", 0x9023),
            SerialCandidate {
                path: "/dev/cu.unknown".to_owned(),
                vid: None,
                pid: None,
            },
        ] {
            assert_eq!(
                select_pinned(&original, std::slice::from_ref(&original)),
                Reenumeration::Rejected(ReenumerationRejection::UnrecognizedOriginal)
            );
        }
    }

    #[test]
    fn alias_deduplication_prefers_the_callout_path_and_keeps_input_order() {
        let dialin = endpoint("/dev/tty.usbmodem101", TMD750_MAIN_PID);
        let callout = endpoint("/dev/cu.usbmodem101", TMD750_MAIN_PID);
        let panel = endpoint("/dev/cu.usbmodem201", TMD750_PANEL_PID);
        let unique = deduplicate_aliases(vec![dialin.clone(), panel.clone(), callout.clone()]);
        assert_eq!(unique, [callout.clone(), panel]);
        assert!(are_aliases(&dialin, &callout));
        assert!(!are_aliases(
            &dialin,
            &endpoint("/dev/cu.usbmodem101", TMD750_PANEL_PID)
        ));
        assert_eq!(
            macos_service_name("/dev/tty.usbmodem101"),
            Some("usbmodem101")
        );
        assert_eq!(macos_service_name("COM7"), None);
    }
}
