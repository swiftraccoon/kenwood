//! Which of the two USB ports is the modem and which takes commands, from the
//! list of ports alone.

use kenwood_tmd750::memory::TerminalGatewayRoute;
use kenwood_tmd750::transport::{SerialCandidate, TMD750_MAIN_PID, TMD750_PANEL_PID};

use super::super::{is_only_port, select_endpoint};
use crate::CommandError;

/// The two USB ports of the radio.
///
/// `control` takes commands, `modem` is probed. The list of ports cannot show
/// whether both belong to the same radio.
#[derive(Debug)]
pub(super) struct Endpoints {
    pub(super) control: SerialCandidate,
    pub(super) modem: SerialCandidate,
}

impl Endpoints {
    /// Take both ports from `candidates`.
    ///
    /// Returns `CommandError` unless one path is the main unit of a TM-D750 and the
    /// other the operation panel, no other port has the USB ids of either, and the
    /// modem is the port that `route` (Menu 986) selects. Bluetooth is refused.
    pub(super) fn admit(
        modem: &SerialCandidate,
        control_path: &str,
        route: TerminalGatewayRoute,
        candidates: &[SerialCandidate],
    ) -> Result<Self, CommandError> {
        let control = select_endpoint(control_path, candidates.to_vec())?;
        let selected = select_endpoint(&modem.path, candidates.to_vec())?;
        let route_pid = match route {
            TerminalGatewayRoute::MainUnit => TMD750_MAIN_PID,
            TerminalGatewayRoute::ControlPanel => TMD750_PANEL_PID,
            TerminalGatewayRoute::Bluetooth => {
                return Err(CommandError(
                    "managed diagnostics require a captured USB gateway route; routing is never changed".to_owned(),
                ));
            }
        };
        if selected != *modem
            || selected.path == control.path
            || selected.pid == control.pid
            || selected.pid != Some(route_pid)
            || !is_only_port(&selected, candidates)
            || !is_only_port(&control, candidates)
        {
            return Err(CommandError(
                "managed diagnostics require both USB ports of one TM-D750, with the modem at the port of the captured gateway route; no other port is taken instead".to_owned(),
            ));
        }
        Ok(Self {
            control,
            modem: selected,
        })
    }
}

#[cfg(test)]
mod tests {
    use kenwood_tmd750::transport::KENWOOD_VID;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn candidate(path: &str, pid: u16) -> SerialCandidate {
        SerialCandidate {
            path: path.to_owned(),
            vid: Some(KENWOOD_VID),
            pid: Some(pid),
        }
    }

    #[test]
    fn admission_requires_two_exact_unique_connector_roles() {
        let panel = candidate("/dev/cu.panel", TMD750_PANEL_PID);
        let main = candidate("/dev/cu.main", TMD750_MAIN_PID);
        let route = TerminalGatewayRoute::ControlPanel;
        assert!(
            Endpoints::admit(&panel, &main.path, route, &[panel.clone(), main.clone()]).is_ok()
        );
        assert!(
            Endpoints::admit(&panel, &panel.path, route, std::slice::from_ref(&panel)).is_err()
        );
        assert!(Endpoints::admit(&panel, &main.path, route, std::slice::from_ref(&panel)).is_err());
        assert!(
            Endpoints::admit(
                &panel,
                "/dev/tty.main",
                route,
                &[panel.clone(), main.clone()]
            )
            .is_err()
        );
        let second_main = candidate("/dev/cu.second-main", TMD750_MAIN_PID);
        assert!(
            Endpoints::admit(
                &panel,
                &main.path,
                route,
                &[panel.clone(), main.clone(), second_main]
            )
            .is_err()
        );
        assert!(
            Endpoints::admit(
                &panel,
                &main.path,
                TerminalGatewayRoute::MainUnit,
                &[panel.clone(), main.clone()]
            )
            .is_err()
        );
        assert!(
            Endpoints::admit(
                &panel,
                &main.path,
                TerminalGatewayRoute::Bluetooth,
                &[panel.clone(), main.clone()]
            )
            .is_err()
        );
    }

    #[test]
    fn either_usb_port_can_be_the_modem() -> TestResult {
        let panel = candidate("/dev/cu.panel", TMD750_PANEL_PID);
        let main = candidate("/dev/cu.main", TMD750_MAIN_PID);
        let candidates = [panel.clone(), main.clone()];
        for (modem, control, route) in [
            (&panel, &main, TerminalGatewayRoute::ControlPanel),
            (&main, &panel, TerminalGatewayRoute::MainUnit),
        ] {
            let admitted = Endpoints::admit(modem, &control.path, route, &candidates)?;
            assert_eq!(admitted.modem, *modem);
            assert_eq!(admitted.control, *control);
        }
        Ok(())
    }

    #[test]
    fn repeated_paths_and_ports_with_the_same_usb_ids_are_rejected() {
        let panel = candidate("/dev/cu.panel", TMD750_PANEL_PID);
        let main = candidate("/dev/cu.main", TMD750_MAIN_PID);
        let mut changed_vendor = main.clone();
        changed_vendor.vid = Some(0xFFFF);
        let snapshots = [
            vec![panel.clone(), main.clone(), main.clone()],
            vec![panel.clone(), main.clone(), panel.clone()],
            vec![panel.clone(), main.clone(), changed_vendor],
            vec![
                panel.clone(),
                main.clone(),
                candidate("/dev/cu.other", TMD750_PANEL_PID),
            ],
            vec![
                panel.clone(),
                main.clone(),
                candidate("/dev/cu.other", TMD750_MAIN_PID),
            ],
        ];
        for snapshot in snapshots {
            assert!(
                Endpoints::admit(
                    &panel,
                    &main.path,
                    TerminalGatewayRoute::ControlPanel,
                    &snapshot,
                )
                .is_err(),
                "conflicting enumeration admitted: {snapshot:?}"
            );
        }
    }

    #[test]
    fn stale_modem_metadata_and_unselected_replacement_paths_are_rejected() {
        let panel = candidate("/dev/cu.panel", TMD750_PANEL_PID);
        let main = candidate("/dev/cu.main", TMD750_MAIN_PID);
        for observed in [
            candidate(&panel.path, TMD750_MAIN_PID),
            candidate("/dev/cu.replacement", TMD750_PANEL_PID),
        ] {
            assert!(
                Endpoints::admit(
                    &panel,
                    &main.path,
                    TerminalGatewayRoute::ControlPanel,
                    &[observed, main.clone()],
                )
                .is_err()
            );
        }
    }
}
