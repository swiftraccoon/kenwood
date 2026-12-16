//! USB CDC ACM and Bluetooth SPP serial endpoints for the TH-D75.
//!
//! [`SerialTransport::open`] selects 115200 baud without flow control for a
//! USB endpoint. [`SerialTransport::open_with_baud`] accepts a caller-selected
//! nonzero USB rate. Classified Bluetooth SPP endpoints always use 9600 baud
//! with RTS/CTS; opaque port names use [`SerialTransport::open_bluetooth`].
//! Path classification and USB metadata select candidates; verify the radio's
//! identity through [`crate::Radio::identify`] before control.
//!
//! Byte I/O and descriptor ownership belong to `kenwood-transport`. This
//! wrapper retains the selected path, line preset and USB identity. On Linux
//! a direct `/dev/ttyACM*` endpoint without a USB serial number follows its
//! canonical USB interface in sysfs across tty renumbering. A different
//! radio can occupy the same socket. Read [`crate::Radio::get_serial_information`]
//! before a reconnect to check the radio's serial and model code on return.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kenwood_transport::serial::{
    CloseMode, FlowControl, LineState, SerialOptions, SerialTransport as SerialEndpoint,
};
use kenwood_transport::{Transport, TransportError};

/// Baud rate for Bluetooth SPP connections.
const BT_BAUD: NonZeroU32 = NonZeroU32::new(9600).unwrap();

/// Serial port transport for USB CDC ACM and Bluetooth SPP connections.
///
/// On Linux a newly authorized TH-D75 USB CDC interface can lose the
/// first identity query on firmware `1.03.AZM`. If the first write on
/// a newly opened USB endpoint with a unique reopen identity is `ID\r`,
/// the transport waits 200 ms, closes for 500 ms and reopens the same
/// USB interface before sending the query once. Include these delays in
/// the write timeout. This preparation applies only before the first I/O. An
/// explicit reopen uses the caller's existing recovery procedure.
/// A shared serial number keeps the selected descriptor open for the
/// first query and prevents later identity-based reopens.
///
/// Port naming by platform:
/// - Linux: `/dev/ttyACM*` (USB), `/dev/rfcomm*` (BT)
/// - macOS: `/dev/cu.usbmodem*` (USB). Use native `BluetoothTransport` for SPP.
/// - Windows: `COM*` for both
#[derive(Debug)]
pub struct SerialTransport {
    /// Model-neutral descriptor owner; closing releases it before reopening.
    endpoint: SerialEndpoint,
    /// Bluetooth SPP classification, inferred from the initial path or
    /// selected explicitly. BT ports must not be shut down explicitly.
    is_bluetooth: bool,
    /// The caller-selected path, retained as the anchor for identity-aware
    /// USB selection or the fixed Bluetooth endpoint.
    path: String,
    /// Last successfully applied host baud. A USB reopen preserves it;
    /// Bluetooth reopens reapply the fixed Bluetooth profile.
    baud: NonZeroU32,
    /// Stable USB identity captured from enumeration. Reopen uses this
    /// instead of selecting the first radio with the same VID/PID.
    usb_identity: Option<UsbReopenIdentity>,
    /// Linux USB startup applies only before a fresh connection carries data.
    first_usb_write: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum UsbReopenIdentity {
    SerialNumber {
        number: String,
        unique_at_open: bool,
    },
    StablePath(String),
    Node(UsbNode),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum UsbNode {
    Alias(String),
    Interface(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct UsbCandidate {
    path: String,
    serial_number: Option<String>,
    node: Option<UsbNode>,
}

/// The tty index can change on USB reset or be reused by another radio.
/// If sysfs cannot identify an ACM interface, keep the candidate available
/// only for selection by serial number or an explicit stable path.
fn usb_node(path: &str, tty_class: Option<&Path>) -> Option<UsbNode> {
    let device = Path::new(path);
    if let Some(root) = tty_class
        && device.parent() == Some(Path::new("/dev"))
        && let Some(name) = device.file_name()?.to_str()
        && name.starts_with("ttyACM")
    {
        return root
            .join(name)
            .join("device")
            .canonicalize()
            .ok()
            .map(UsbNode::Interface);
    }
    Some(UsbNode::Alias(usb_alias_key(path)))
}

fn usb_candidates(discovered: &[tokio_serial::SerialPortInfo]) -> Vec<UsbCandidate> {
    let tty_class = cfg!(target_os = "linux").then_some(Path::new("/sys/class/tty"));
    discovered
        .iter()
        .filter_map(|port| {
            if let tokio_serial::SerialPortType::UsbPort(info) = &port.port_type {
                Some(UsbCandidate {
                    node: usb_node(&port.port_name, tty_class),
                    path: port.port_name.clone(),
                    serial_number: info
                        .serial_number
                        .clone()
                        .filter(|number| !number.is_empty()),
                })
            } else {
                None
            }
        })
        .collect()
}

fn usb_alias_key(path: &str) -> String {
    path.strip_prefix("/dev/cu.")
        .or_else(|| path.strip_prefix("/dev/tty."))
        .unwrap_or(path)
        .to_owned()
}

fn physical_usb_key(candidate: &UsbCandidate) -> (Option<&str>, String) {
    (
        candidate.serial_number.as_deref(),
        usb_alias_key(&candidate.path),
    )
}

fn capture_usb_identity(
    candidates: &[UsbCandidate],
    selected_path: &str,
) -> Option<UsbReopenIdentity> {
    let selected = candidates
        .iter()
        .find(|candidate| candidate.path == selected_path)
        .or_else(|| {
            candidates
                .iter()
                .find(|candidate| same_serial_endpoint(&candidate.path, selected_path))
        })?;
    if let Some(number) = &selected.serial_number {
        let key = physical_usb_key(selected);
        let unique_at_open = candidates
            .iter()
            .filter(|candidate| candidate.serial_number == selected.serial_number)
            .all(|candidate| physical_usb_key(candidate) == key);
        return Some(UsbReopenIdentity::SerialNumber {
            number: number.clone(),
            unique_at_open,
        });
    }
    if selected.path != selected_path {
        return Some(UsbReopenIdentity::StablePath(selected_path.to_owned()));
    }
    let node = selected.node.as_ref()?;
    if matches!(node, UsbNode::Interface(_))
        && candidates.iter().any(|candidate| {
            candidate.node.as_ref() == Some(node) && candidate.path != selected.path
        })
    {
        return None;
    }
    Some(UsbReopenIdentity::Node(node.clone()))
}

impl UsbReopenIdentity {
    /// A serial shared by different devices at the initial open cannot
    /// select the original radio, even if only one device remains later.
    const fn can_reopen(&self) -> bool {
        match self {
            Self::SerialNumber { unique_at_open, .. } => *unique_at_open,
            Self::StablePath(_) | Self::Node(_) => true,
        }
    }

    /// Discovery and opening are separate operations. Verify the identity
    /// captured by the new handle before replacing the original anchor.
    fn matches_opened(&self, path: &str, fresh: Option<&Self>) -> bool {
        match self {
            Self::StablePath(alias) => same_serial_endpoint(path, alias),
            Self::SerialNumber { .. } | Self::Node(_) => fresh == Some(self),
        }
    }
}

/// Compare an enumerated device node with the path the caller opened.
///
/// Linux commonly supplies stable `/dev/serial/by-id/...` symlinks while the
/// serial enumerator reports `/dev/ttyACM*`. Capturing identity through that
/// alias is required for an identity-preserving reopen after USB re-enumerates.
fn same_serial_endpoint(enumerated_path: &str, selected_path: &str) -> bool {
    enumerated_path == selected_path
        || std::fs::canonicalize(enumerated_path)
            .ok()
            .zip(std::fs::canonicalize(selected_path).ok())
            .is_some_and(|(enumerated, selected)| enumerated == selected)
}

fn choose_preferred_alias(candidates: &[&UsbCandidate], stored_path: &str) -> Option<String> {
    let callout_required = stored_path.starts_with("/dev/cu.");
    if callout_required {
        return candidates
            .iter()
            .filter(|candidate| candidate.path.starts_with("/dev/cu."))
            .min_by(|left, right| left.path.cmp(&right.path))
            .map(|candidate| candidate.path.clone());
    }
    candidates
        .iter()
        .find(|candidate| candidate.path == stored_path)
        .or_else(|| {
            candidates
                .iter()
                .find(|candidate| candidate.path.starts_with("/dev/cu."))
        })
        .or_else(|| {
            candidates
                .iter()
                .min_by(|left, right| left.path.cmp(&right.path))
        })
        .map(|candidate| candidate.path.clone())
}

fn select_usb_reopen_path(
    candidates: &[UsbCandidate],
    identity: &UsbReopenIdentity,
    stored_path: &str,
) -> Result<String, String> {
    if !identity.can_reopen() {
        return Err("the selected USB serial number is shared by multiple devices".to_string());
    }

    let matching = candidates
        .iter()
        .filter(|candidate| match identity {
            UsbReopenIdentity::SerialNumber { number, .. } => {
                candidate.serial_number.as_ref() == Some(number)
            }
            UsbReopenIdentity::StablePath(alias) => same_serial_endpoint(&candidate.path, alias),
            UsbReopenIdentity::Node(node) => {
                candidate.serial_number.is_none() && candidate.node.as_ref() == Some(node)
            }
        })
        .collect::<Vec<_>>();

    if matches!(identity, UsbReopenIdentity::Node(UsbNode::Interface(_))) && matching.len() > 1 {
        return Err("multiple tty nodes reported the selected radio's USB interface".to_owned());
    }

    if matches!(identity, UsbReopenIdentity::SerialNumber { .. }) {
        let mut matching_keys = matching
            .iter()
            .map(|candidate| physical_usb_key(candidate))
            .collect::<Vec<_>>();
        matching_keys.sort_unstable();
        matching_keys.dedup();
        let matching_physical_count = matching_keys.len();
        if matching_physical_count > 1 {
            return Err(
                "multiple USB devices reported the selected radio's serial number".to_string(),
            );
        }
    }

    if let Some(path) = choose_preferred_alias(&matching, stored_path) {
        return Ok(path);
    }

    Err("the selected USB radio could not be identified after re-enumeration".to_string())
}

/// Preserve the original classification when opening a replacement handle.
/// An opaque `COM` path cannot reconstruct explicit Bluetooth selection.
fn open_replacement<T>(
    path: &str,
    baud: NonZeroU32,
    is_bluetooth: bool,
    open: impl FnOnce(&str, NonZeroU32, bool) -> Result<T, TransportError>,
) -> Result<T, TransportError> {
    open(path, baud, is_bluetooth)
}

impl SerialTransport {
    /// Default baud rate for USB CDC ACM.
    pub const DEFAULT_BAUD: NonZeroU32 = NonZeroU32::new(115_200).unwrap();

    /// USB Vendor ID (VID) for JVCKENWOOD Corporation.
    pub const USB_VID: u16 = 0x2166;

    /// USB Product ID (PID) for the TH-D75 transceiver.
    pub const USB_PID: u16 = 0x9023;

    /// Returns `true` if the port path looks like a Bluetooth SPP device.
    #[must_use]
    pub fn is_bluetooth_port(path: &str) -> bool {
        let lower = path.to_lowercase();
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        name.starts_with("cu.th-d75")
            || name.starts_with("tty.th-d75")
            || lower.contains("rfcomm")
            || (lower.contains("bluetooth") && !lower.contains("incoming"))
    }

    const fn serial_options(requested_baud: NonZeroU32, is_bluetooth: bool) -> SerialOptions {
        let baud = if is_bluetooth {
            BT_BAUD
        } else {
            requested_baud
        };
        SerialOptions {
            baud,
            flow_control: if is_bluetooth {
                FlowControl::Hardware
            } else {
                FlowControl::None
            },
            dtr: LineState::Preserve,
            rts: LineState::Preserve,
            close_mode: if is_bluetooth {
                CloseMode::Drop
            } else {
                CloseMode::Shutdown
            },
        }
    }

    /// Open a serial port by path.
    ///
    /// Names matching [`Self::is_bluetooth_port`] use 9600 baud and RTS/CTS
    /// flow control. Other paths use [`Self::DEFAULT_BAUD`] without flow
    /// control. Use [`Self::open_bluetooth`] for Bluetooth COM ports.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] if the port cannot be opened, or if
    /// no tokio runtime is active on the calling thread (the opened stream
    /// must register with a tokio reactor).
    pub fn open(path: &str) -> Result<Self, TransportError> {
        Self::open_with_baud(path, Self::DEFAULT_BAUD)
    }

    /// Open a serial port with an explicit USB baud rate.
    ///
    /// Names matching [`Self::is_bluetooth_port`] use 9600 baud with RTS/CTS.
    /// All other paths use `baud`. Use [`Self::open_bluetooth`] for Bluetooth
    /// ports with opaque names such as `COM7`.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] if the port cannot be opened or no
    /// Tokio runtime is active. Opening requires an I/O-enabled Tokio reactor.
    ///
    /// ```compile_fail
    /// use kenwood_thd75::SerialTransport;
    /// let invalid = SerialTransport::open_with_baud("/dev/unused", 0);
    /// ```
    pub fn open_with_baud(path: &str, baud: NonZeroU32) -> Result<Self, TransportError> {
        Self::open_classified(path, baud, Self::is_bluetooth_port(path))
    }

    /// Open a serial endpoint explicitly known to be Bluetooth SPP.
    ///
    /// This is required on platforms such as Windows where USB and Bluetooth
    /// endpoints both use opaque `COM` names. It applies the fixed Bluetooth
    /// rate and RTS/CTS without guessing from the path.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] if the endpoint cannot be opened or
    /// no Tokio runtime is active.
    pub fn open_bluetooth(path: &str) -> Result<Self, TransportError> {
        Self::open_classified(path, Self::DEFAULT_BAUD, true)
    }

    pub(super) fn open_classified(
        path: &str,
        requested_baud: NonZeroU32,
        is_bluetooth: bool,
    ) -> Result<Self, TransportError> {
        let options = Self::serial_options(requested_baud, is_bluetooth);
        tracing::debug!(
            path,
            bluetooth = is_bluetooth,
            "selected TH-D75 serial policy"
        );
        let endpoint = SerialEndpoint::open(path, options)?;
        let usb_identity = if is_bluetooth {
            None
        } else {
            Self::discover_usb()
                .ok()
                .and_then(|ports| capture_usb_identity(&usb_candidates(&ports), path))
        };
        Ok(Self {
            endpoint,
            is_bluetooth,
            path: path.to_owned(),
            baud: options.baud,
            first_usb_write: cfg!(target_os = "linux")
                && usb_identity
                    .as_ref()
                    .is_some_and(UsbReopenIdentity::can_reopen),
            usb_identity,
        })
    }

    /// Discover candidate TH-D75 USB endpoints.
    ///
    /// Filters available serial ports by VID:PID `2166:9023`. The firmware
    /// loader can enumerate with this ID. Verify CAT before control.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] if port enumeration fails.
    pub fn discover_usb() -> Result<Vec<tokio_serial::SerialPortInfo>, TransportError> {
        tracing::debug!(
            vid = %format_args!("0x{:04X}", Self::USB_VID),
            pid = %format_args!("0x{:04X}", Self::USB_PID),
            "scanning for TH-D75 USB devices"
        );
        let ports = tokio_serial::available_ports().map_err(|e| TransportError::Open {
            path: "<enumeration>".to_owned(),
            source: e.into(),
        })?;

        let matching: Vec<_> = ports
            .into_iter()
            .filter(|p| {
                matches!(
                    &p.port_type,
                    tokio_serial::SerialPortType::UsbPort(info)
                        if info.vid == Self::USB_VID && info.pid == Self::USB_PID
                )
            })
            .collect();

        tracing::info!(count = matching.len(), "discovered TH-D75 USB devices");
        Ok(matching)
    }

    /// Discover candidate Bluetooth serial endpoints, including other models.
    ///
    /// Looks for serial ports matching known BT naming patterns.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Open`] if port enumeration fails.
    pub fn discover_bluetooth() -> Result<Vec<tokio_serial::SerialPortInfo>, TransportError> {
        tracing::debug!("scanning for TH-D75 Bluetooth SPP devices");
        let ports = tokio_serial::available_ports().map_err(|e| TransportError::Open {
            path: "<enumeration>".to_owned(),
            source: e.into(),
        })?;

        let matching: Vec<_> = ports
            .into_iter()
            .filter(|p| {
                matches!(&p.port_type, tokio_serial::SerialPortType::BluetoothPort)
                    || Self::is_bluetooth_port(&p.port_name)
            })
            .collect();

        tracing::info!(
            count = matching.len(),
            "discovered TH-D75 Bluetooth devices"
        );
        Ok(matching)
    }
}

/// Prepare the first descriptor without sending CAT bytes. Consuming
/// the flag before the wait keeps cancellation from repeating the cycle.
async fn prepare_identity<T: Transport>(
    transport: &mut T,
    first_usb_write: bool,
    data: &[u8],
) -> Result<(), TransportError> {
    if first_usb_write && data == b"ID\r" {
        tokio::time::sleep(Duration::from_millis(200)).await;
        transport.close().await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        transport.reopen().await?;
    }
    Ok(())
}

impl Transport for SerialTransport {
    fn uses_bluetooth(&self) -> bool {
        self.is_bluetooth
    }

    fn uses_usb_serial(&self) -> bool {
        self.usb_identity.is_some()
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        self.endpoint.set_baud_rate(baud)?;
        self.baud = baud;
        Ok(())
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        let first = std::mem::take(&mut self.first_usb_write);
        prepare_identity(self, first, data).await?;
        self.endpoint.write(data).await
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        let read = self.endpoint.read(buf).await?;
        self.first_usb_write = false;
        Ok(read)
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.first_usb_write = false;
        self.endpoint.close().await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        tracing::info!(path = %self.path, baud = self.baud, "reopening serial transport");
        let original_identity = self.usb_identity.clone();
        let reopen_anchor = self.path.clone();
        // Best-effort close: a re-enumerated or unplugged port may
        // already be gone, and BT SPP ports skip shutdown by design.
        drop(self.close().await);
        let path = if self.is_bluetooth {
            // RFCOMM/SPP device nodes are stable across drops and are
            // not USB devices, so discovery by VID/PID cannot find them.
            self.path.clone()
        } else if let Some(identity) = &self.usb_identity {
            let discovered = Self::discover_usb()?;
            select_usb_reopen_path(&usb_candidates(&discovered), identity, &self.path).map_err(
                |detail| TransportError::Open {
                    path: self.path.clone(),
                    source: std::io::Error::new(std::io::ErrorKind::NotFound, detail),
                },
            )?
        } else {
            return Err(TransportError::Open {
                path: self.path.clone(),
                source: std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "serial endpoint has no captured TH-D75 USB identity; refusing an \
                     identity-less reopen",
                ),
            });
        };
        // Bluetooth SPP paths are stable device nodes. USB paths were
        // selected above against the identity captured at the initial open;
        // an unqualified non-Bluetooth endpoint is deliberately not reopened.
        let mut fresh =
            open_replacement(&path, self.baud, self.is_bluetooth, Self::open_classified)?;
        if let Some(identity) = original_identity {
            if !identity.matches_opened(&path, fresh.usb_identity.as_ref()) {
                return Err(TransportError::Open {
                    path,
                    source: std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "USB identity changed between discovery and reopen",
                    ),
                });
            }
            fresh.usb_identity = Some(identity);
        }
        // Keep the caller-selected stable alias (for example
        // /dev/serial/by-id/...) as the anchor for every later reopen even
        // though this attempt opened the enumerator's current tty node.
        fresh.path = reopen_anchor;
        fresh.first_usb_write = false;
        *self = fresh;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;
    use tokio::time::Instant;

    #[derive(Debug, PartialEq, Eq)]
    enum DescriptorEvent {
        Close(Instant),
        Reopen(Instant),
    }

    #[derive(Default)]
    struct TimedUsb {
        script: MockTransport,
        events: Vec<DescriptorEvent>,
        fail_close: bool,
    }

    impl Transport for TimedUsb {
        async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
            self.script.write(data).await
        }

        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
            self.script.read(buf).await
        }

        async fn close(&mut self) -> Result<(), TransportError> {
            self.events.push(DescriptorEvent::Close(Instant::now()));
            if self.fail_close {
                return Err(TransportError::Disconnected(std::io::Error::other(
                    "interface disappeared",
                )));
            }
            self.script.close().await
        }

        async fn reopen(&mut self) -> Result<(), TransportError> {
            self.events.push(DescriptorEvent::Reopen(Instant::now()));
            self.script.reopen().await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_first_usb_identity_prepares_a_second_descriptor()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mock = TimedUsb::default();
        mock.script.expect_reopen(Ok(()));
        let start = Instant::now();
        prepare_identity(&mut mock, false, b"ID\r").await?;
        prepare_identity(&mut mock, true, b"FV\r").await?;
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(mock.events.is_empty(), "unexpected descriptor change");
        prepare_identity(&mut mock, true, b"ID\r").await?;
        assert_eq!(start.elapsed(), Duration::from_millis(700));
        assert_eq!(
            mock.events,
            [
                DescriptorEvent::Close(start + Duration::from_millis(200)),
                DescriptorEvent::Reopen(start + Duration::from_millis(700)),
            ]
        );
        assert!(
            mock.script.writes().is_empty(),
            "preparation sent radio bytes"
        );
        mock.script.assert_reopen_script_complete();
        mock.script.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_usb_close_stops_before_reopen() {
        let mut mock = TimedUsb {
            fail_close: true,
            ..TimedUsb::default()
        };
        let start = Instant::now();
        let result = prepare_identity(&mut mock, true, b"ID\r").await;
        assert!(
            matches!(result, Err(TransportError::Disconnected(_))),
            "{result:?}"
        );
        assert_eq!(start.elapsed(), Duration::from_millis(200));
        assert_eq!(mock.events, [DescriptorEvent::Close(Instant::now())]);
        assert!(
            mock.script.writes().is_empty(),
            "failed close sent radio bytes"
        );
        mock.script.assert_reopen_script_complete();
        mock.script.assert_complete();
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_usb_reopen_propagates_before_identity() {
        let mut mock = MockTransport::new();
        mock.expect_reopen(Err(TransportError::Disconnected(std::io::Error::other(
            "interface changed",
        ))));
        let result = prepare_identity(&mut mock, true, b"ID\r").await;
        assert!(
            matches!(result, Err(TransportError::Disconnected(_))),
            "{result:?}"
        );
        assert!(mock.writes().is_empty(), "failed reopen sent radio bytes");
        mock.assert_reopen_script_complete();
        mock.assert_complete();
    }

    #[test]
    fn constants_match_the_model_presets() {
        assert_eq!(SerialTransport::USB_VID, 0x2166);
        assert_eq!(SerialTransport::USB_PID, 0x9023);
        assert_eq!(SerialTransport::DEFAULT_BAUD.get(), 115_200);
    }

    #[test]
    fn open_outside_tokio_runtime_is_a_typed_error() -> Result<(), Box<dyn std::error::Error>> {
        // tokio-serial's SerialStream::open panics (not Err) when no tokio
        // reactor is active; the transport must refuse before reaching it.
        let result = SerialTransport::open("/dev/cu.usbmodem-thd75-test");
        let Err(TransportError::Open { source, .. }) = result else {
            return Err(format!("expected a typed Open error, got {result:?}").into());
        };
        assert!(
            source.to_string().contains("tokio runtime"),
            "the error must name the missing tokio runtime: {source}"
        );
        Ok(())
    }

    #[test]
    fn bluetooth_port_detection() {
        assert!(SerialTransport::is_bluetooth_port("/dev/cu.TH-D75"));
        assert!(SerialTransport::is_bluetooth_port("/dev/tty.TH-D75"));
        assert!(SerialTransport::is_bluetooth_port("/dev/rfcomm0"));
        assert!(!SerialTransport::is_bluetooth_port("/dev/cu.usbmodem1101"));
        assert!(!SerialTransport::is_bluetooth_port(
            "/dev/cu.Bluetooth-Incoming-Port"
        ));
        assert!(!SerialTransport::is_bluetooth_port("COM3"));
        assert!(!SerialTransport::is_bluetooth_port(
            "/dev/serial/by-id/usb-JVCKENWOOD_TH-D75_1234"
        ));
    }

    #[test]
    fn serial_open_constructors_have_typed_signatures() {
        fn require_open_signatures(
            _: fn(&str) -> Result<SerialTransport, TransportError>,
            _: fn(&str, NonZeroU32) -> Result<SerialTransport, TransportError>,
            _: fn(&str) -> Result<SerialTransport, TransportError>,
        ) {
        }

        require_open_signatures(
            SerialTransport::open,
            SerialTransport::open_with_baud,
            SerialTransport::open_bluetooth,
        );
    }

    #[test]
    fn explicit_usb_baud_is_preserved_without_flow_control()
    -> Result<(), Box<dyn std::error::Error>> {
        let options =
            SerialTransport::serial_options(NonZeroU32::new(57_600).ok_or("nonzero baud")?, false);
        assert_eq!(options.baud.get(), 57_600);
        assert_eq!(options.flow_control, FlowControl::None);
        assert_eq!(options.dtr, LineState::Preserve);
        assert_eq!(options.rts, LineState::Preserve);
        assert_eq!(options.close_mode, CloseMode::Shutdown);
        Ok(())
    }

    #[test]
    fn bluetooth_overrides_requested_baud_and_enables_hardware_flow_control()
    -> Result<(), Box<dyn std::error::Error>> {
        for requested_baud in [1, 230_400] {
            let options = SerialTransport::serial_options(
                NonZeroU32::new(requested_baud).ok_or("nonzero baud")?,
                true,
            );
            assert_eq!(options.baud, BT_BAUD);
            assert_eq!(options.flow_control, FlowControl::Hardware);
            assert_eq!(options.dtr, LineState::Preserve);
            assert_eq!(options.rts, LineState::Preserve);
            assert_eq!(options.close_mode, CloseMode::Drop);
        }
        Ok(())
    }

    #[test]
    fn opaque_bluetooth_reopen_keeps_explicit_classification()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(!SerialTransport::is_bluetooth_port("COM3"));
        let options = open_replacement(
            "COM3",
            NonZeroU32::new(230_400).ok_or("nonzero baud")?,
            true,
            |path, baud, bluetooth| {
                assert_eq!(path, "COM3");
                assert_eq!(baud.get(), 230_400);
                assert!(
                    bluetooth,
                    "reopen discarded explicit Bluetooth classification"
                );
                Ok(SerialTransport::serial_options(baud, bluetooth))
            },
        )?;
        assert_eq!(options.baud, BT_BAUD);
        assert_eq!(options.flow_control, FlowControl::Hardware);
        assert_eq!(options.close_mode, CloseMode::Drop);
        Ok(())
    }

    fn usb_candidate(path: &str, serial_number: Option<&str>) -> UsbCandidate {
        UsbCandidate {
            node: usb_node(path, None),
            path: path.to_owned(),
            serial_number: serial_number.map(str::to_owned),
        }
    }

    #[test]
    fn linux_reopen_follows_the_usb_interface_across_acm_renumbering()
    -> Result<(), Box<dyn std::error::Error>> {
        let on_port = |path: &str, interface: &str| UsbCandidate {
            path: path.to_owned(),
            serial_number: None,
            node: Some(UsbNode::Interface(PathBuf::from(interface))),
        };
        let original = on_port("/dev/ttyACM0", "/sys/devices/usb1/1-1/1-1:1.0");
        let moved = on_port("/dev/ttyACM1", "/sys/devices/usb1/1-1/1-1:1.0");
        let reused = on_port("/dev/ttyACM0", "/sys/devices/usb1/1-2/1-2:1.0");
        let sibling = on_port("/dev/ttyACM0", "/sys/devices/usb1/1-1/1-1:1.1");
        let missing = UsbCandidate {
            node: None,
            ..original.clone()
        };
        let identity = capture_usb_identity(std::slice::from_ref(&original), &original.path)
            .ok_or("missing original USB interface")?;
        let candidates = [reused.clone(), moved.clone()];
        let selected = select_usb_reopen_path(&candidates, &identity, &original.path)?;
        assert_eq!(selected, moved.path);
        let fresh = capture_usb_identity(&candidates, &selected);
        assert!(
            identity.matches_opened(&selected, fresh.as_ref()),
            "renumbered interface"
        );
        for candidate in [reused, sibling, missing] {
            let found = std::slice::from_ref(&candidate);
            assert!(
                select_usb_reopen_path(found, &identity, &original.path).is_err(),
                "a reused node must not substitute for its original interface"
            );
            let changed = capture_usb_identity(found, &candidate.path);
            assert!(
                !identity.matches_opened(&candidate.path, changed.as_ref()),
                "interface changed or disappeared during open"
            );
        }
        let ambiguous = [original, moved];
        assert!(
            select_usb_reopen_path(&ambiguous, &identity, &selected).is_err(),
            "duplicate interface"
        );
        assert!(
            capture_usb_identity(&ambiguous, &selected).is_none(),
            "ambiguous after open"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn linux_acm_key_resolves_the_sysfs_device_symlink() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("kenwood-thd75-tty-{}-{unique}", std::process::id()));
        let interface = root.join("usb1/1-1/1-1:1.0");
        std::fs::create_dir_all(&interface)?;
        let expected = UsbNode::Interface(interface.canonicalize()?);
        let first = root.join("ttyACM0");
        let second = root.join("ttyACM1");
        std::fs::create_dir(&first)?;
        std::fs::create_dir(&second)?;
        symlink(&interface, first.join("device"))?;
        symlink("../usb1/1-1/1-1:1.0", second.join("device"))?;
        let initial = usb_node("/dev/ttyACM0", Some(&root));
        let replacement = usb_node("/dev/ttyACM1", Some(&root));
        std::fs::remove_file(second.join("device"))?;
        let missing = usb_node("/dev/ttyACM1", Some(&root));
        std::fs::remove_dir_all(&root)?;
        assert_eq!(initial, Some(expected));
        assert_eq!(replacement, initial);
        assert_eq!(missing, None);
        Ok(())
    }

    #[test]
    fn macos_callout_and_dialin_aliases_count_as_one_device() {
        let [callout, dialin] = [
            usb_candidate("/dev/cu.usbmodem101", Some("radio-a")),
            usb_candidate("/dev/tty.usbmodem101", Some("radio-a")),
        ];
        assert_eq!(physical_usb_key(&callout), physical_usb_key(&dialin));
    }

    #[test]
    fn reopen_follows_selected_serial_and_prefers_callout_alias() {
        let opened = vec![usb_candidate("/dev/cu.usbmodem101", Some("radio-a"))];
        let identity = capture_usb_identity(&opened, "/dev/cu.usbmodem101");
        assert!(identity.is_some(), "selected USB identity was not captured");
        let Some(identity) = identity else {
            return;
        };
        let reenumerated = vec![
            usb_candidate("/dev/cu.usbmodem202", Some("radio-b")),
            usb_candidate("/dev/tty.usbmodem303", Some("radio-a")),
            usb_candidate("/dev/cu.usbmodem303", Some("radio-a")),
        ];
        assert_eq!(
            select_usb_reopen_path(&reenumerated, &identity, "/dev/cu.usbmodem101"),
            Ok("/dev/cu.usbmodem303".to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn no_serial_by_id_alias_remains_the_reopen_anchor() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::symlink;

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "kenwood-thd75-serial-alias-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&directory)?;
        let first_node = directory.join("ttyACM0");
        let second_node = directory.join("ttyACM1");
        let wrong_node = directory.join("ttyACM-other");
        let stable_alias = directory.join("radio-by-id");
        drop(std::fs::File::create(&first_node)?);
        drop(std::fs::File::create(&second_node)?);
        drop(std::fs::File::create(&wrong_node)?);
        symlink(&first_node, &stable_alias)?;

        let first_node = first_node.to_string_lossy().into_owned();
        let second_node = second_node.to_string_lossy().into_owned();
        let stable_alias = stable_alias.to_string_lossy().into_owned();
        let opened = vec![usb_candidate(&first_node, None)];
        let identity = capture_usb_identity(&opened, &stable_alias)
            .ok_or("stable serial alias did not capture USB identity")?;
        assert_eq!(
            identity,
            UsbReopenIdentity::StablePath(stable_alias.clone())
        );

        std::fs::remove_file(&stable_alias)?;
        symlink(&second_node, &stable_alias)?;
        let reenumerated = vec![usb_candidate(&second_node, None)];
        let first_reopen = select_usb_reopen_path(&reenumerated, &identity, &stable_alias);
        let second_reopen = select_usb_reopen_path(&reenumerated, &identity, &stable_alias);

        std::fs::remove_file(&stable_alias)?;
        let dangling_alias = select_usb_reopen_path(&reenumerated, &identity, &stable_alias);
        symlink(&wrong_node, &stable_alias)?;
        let wrong_alias = select_usb_reopen_path(&reenumerated, &identity, &stable_alias);

        std::fs::remove_file(&stable_alias)?;
        std::fs::remove_file(&first_node)?;
        std::fs::remove_file(&second_node)?;
        std::fs::remove_file(&wrong_node)?;
        std::fs::remove_dir(&directory)?;

        assert_eq!(first_reopen, Ok(second_node.clone()));
        assert_eq!(second_reopen, Ok(second_node));
        assert!(
            dangling_alias.is_err(),
            "a dangling stable alias reopened by node name"
        );
        assert!(
            wrong_alias.is_err(),
            "a repointed alias selected the wrong endpoint"
        );
        Ok(())
    }

    #[test]
    fn reopen_refuses_a_different_radio_when_selected_target_is_missing() {
        let opened = vec![
            usb_candidate("/dev/cu.usbmodem101", Some("radio-a")),
            usb_candidate("/dev/cu.usbmodem202", Some("radio-b")),
        ];
        let identity = capture_usb_identity(&opened, "/dev/cu.usbmodem101");
        assert!(identity.is_some(), "selected USB identity was not captured");
        let Some(identity) = identity else {
            return;
        };
        let only_other = vec![usb_candidate("/dev/cu.usbmodem202", Some("radio-b"))];
        assert!(
            select_usb_reopen_path(&only_other, &identity, "/dev/cu.usbmodem101").is_err(),
            "reopen selected a different physical radio"
        );
    }

    #[test]
    fn sole_serialized_radio_does_not_fall_back_to_a_different_sole_radio() {
        let opened = vec![usb_candidate("/dev/cu.usbmodem101", Some("radio-a"))];
        let identity = capture_usb_identity(&opened, "/dev/cu.usbmodem101");
        assert!(identity.is_some(), "selected USB identity was not captured");
        let Some(identity) = identity else {
            return;
        };
        let replacement = vec![usb_candidate("/dev/cu.usbmodem202", Some("radio-b"))];
        assert!(
            select_usb_reopen_path(&replacement, &identity, "/dev/cu.usbmodem101").is_err(),
            "unique-at-open fallback selected a different serialized radio"
        );
    }

    #[test]
    fn no_serial_reopen_keeps_the_selected_node_among_multiple_radios() {
        let opened = vec![
            usb_candidate("/dev/cu.usbmodem101", None),
            usb_candidate("/dev/cu.usbmodem202", None),
        ];
        let identity = capture_usb_identity(&opened, "/dev/cu.usbmodem101");
        assert!(identity.is_some(), "selected USB identity was not captured");
        let Some(identity) = identity else {
            return;
        };
        let reenumerated = vec![
            usb_candidate("/dev/cu.usbmodem101", None),
            usb_candidate("/dev/cu.usbmodem202", None),
        ];
        assert_eq!(
            select_usb_reopen_path(&reenumerated, &identity, "/dev/cu.usbmodem101"),
            Ok("/dev/cu.usbmodem101".to_string())
        );
    }

    #[test]
    fn no_serial_radio_refuses_a_renamed_node() {
        let opened = vec![usb_candidate("/dev/cu.usbmodem101", None)];
        let identity = capture_usb_identity(&opened, "/dev/cu.usbmodem101");
        assert!(identity.is_some(), "selected USB identity was not captured");
        let Some(identity) = identity else {
            return;
        };
        let reenumerated = vec![usb_candidate("/dev/cu.usbmodem303", None)];
        assert!(
            select_usb_reopen_path(&reenumerated, &identity, "/dev/cu.usbmodem101").is_err(),
            "a sole no-serial replacement was mistaken for the opened radio"
        );
    }

    #[test]
    fn no_serial_radio_reopens_only_on_the_same_node_identity() {
        let opened = vec![usb_candidate("/dev/cu.usbmodem101", None)];
        let identity = capture_usb_identity(&opened, "/dev/cu.usbmodem101");
        assert!(identity.is_some(), "selected USB identity was not captured");
        let Some(identity) = identity else {
            return;
        };
        let reenumerated = vec![
            usb_candidate("/dev/tty.usbmodem101", None),
            usb_candidate("/dev/cu.usbmodem101", None),
            usb_candidate("/dev/cu.usbmodem303", None),
        ];
        assert_eq!(
            select_usb_reopen_path(&reenumerated, &identity, "/dev/cu.usbmodem101"),
            Ok("/dev/cu.usbmodem101".to_string())
        );
    }

    #[test]
    fn callout_reopen_refuses_a_dialin_only_alias() {
        let opened = vec![usb_candidate("/dev/cu.usbmodem101", Some("radio-a"))];
        let identity = capture_usb_identity(&opened, "/dev/cu.usbmodem101");
        assert!(identity.is_some(), "selected USB identity was not captured");
        let Some(identity) = identity else {
            return;
        };
        let dialin_only = vec![usb_candidate("/dev/tty.usbmodem303", Some("radio-a"))];
        assert!(
            select_usb_reopen_path(&dialin_only, &identity, "/dev/cu.usbmodem101").is_err(),
            "a dial-in alias replaced the required callout endpoint"
        );
    }

    #[test]
    fn duplicate_serial_numbers_are_ambiguous() {
        let opened = vec![
            usb_candidate("/dev/cu.usbmodem101", Some("duplicate")),
            usb_candidate("/dev/cu.usbmodem202", Some("duplicate")),
        ];
        let identity = capture_usb_identity(&opened, "/dev/cu.usbmodem101");
        assert!(identity.is_some(), "selected USB identity was not captured");
        let Some(identity) = identity else {
            return;
        };
        assert!(
            matches!(
                identity,
                UsbReopenIdentity::SerialNumber {
                    unique_at_open: false,
                    ..
                }
            ),
            "duplicate serial was incorrectly qualified at initial open"
        );
        assert!(
            !identity.can_reopen(),
            "first ID must keep the explicitly selected port open"
        );
        let duplicates = vec![
            usb_candidate("/dev/cu.usbmodem202", Some("duplicate")),
            usb_candidate("/dev/cu.usbmodem303", Some("duplicate")),
        ];
        assert!(
            select_usb_reopen_path(&duplicates, &identity, "/dev/cu.usbmodem101").is_err(),
            "duplicate serial numbers were treated as a stable identity"
        );
    }
}
