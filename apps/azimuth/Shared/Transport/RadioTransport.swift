// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation

public enum AzimuthRadioConnectionKind: String, Sendable, Equatable {
    case usb
    case bluetooth

    var title: String {
        switch self {
        case .usb: return "USB-C"
        case .bluetooth: return "Bluetooth"
        }
    }
}

/// A physical radio endpoint that Azimuth can open.
public struct AzimuthRadioDevice: Identifiable, Sendable, Equatable {
    public let id: String
    public let name: String
    public let connectionKind: AzimuthRadioConnectionKind
    public let connection: String

    public init(
        id: String,
        name: String,
        connectionKind: AzimuthRadioConnectionKind,
        connection: String
    ) {
        self.id = id
        self.name = name
        self.connectionKind = connectionKind
        self.connection = connection
    }

    /// The directly attached TH-D75. The VID/PID are encoded in the ID
    /// so a future multi-radio picker can retain stable identities.
    public static let thD75USBC = AzimuthRadioDevice(
        id: "usb:2166:9023",
        name: "Kenwood TH-D75",
        connectionKind: .usb,
        connection: "USB-C"
    )
}

public enum AzimuthRadioTransportState: Sendable, Equatable {
    case disconnected
    case connecting
    case connected
    case failed(message: String)
}

/// Byte-oriented radio connection used below the CAT/MCP automation layer.
public protocol AzimuthRadioTransport: Sendable {
    var device: AzimuthRadioDevice { get }
    var state: AzimuthRadioTransportState { get async }
    var stateStream: AsyncStream<AzimuthRadioTransportState> { get }
    /// Stable serial identifier for the physical radio, when the selected
    /// connection can prove one for its currently opened endpoint.
    var hardwareSerialNumber: String? { get async }
    /// Current macOS IORegistry ID for the physical USB-device ancestor shared
    /// by the opened CDC and CoreAudio interfaces. Nil on other platforms and
    /// for every non-USB or closed transport.
    var macOSUSBDeviceRegistryEntryID: UInt64? { get async }

    func open() async throws
    func close() async
    /// Synchronous by design: the core programming callback changes line
    /// coding before its async close/reopen sequence continues.
    func setBaudRate(baud: UInt32) throws
    func write(_ bytes: [UInt8]) async throws

    /// Wait for bytes and return at most `maxBytes` of them. `maxBytes` has to
    /// be 1 or more. An empty result means only that the connection has ended.
    /// A `write` can come while a read waits.
    ///
    /// No byte gets lost if the task is cancelled. The read then throws
    /// `CancellationError` and takes no bytes, so that the next one returns
    /// them; or it still returns the bytes that it had taken before.
    func read(maxBytes: Int) async throws -> [UInt8]
}

/// Optional handoff supported by a transport router that can replace a failed
/// USB control session with the paired Bluetooth link for the same radio.
///
/// Selection is non-destructive and does not open the new link. The next
/// ordinary controller connection performs the bounded Bluetooth serial proof.
protocol AzimuthSameRadioBluetoothSelecting: Sendable {
    func selectBluetoothForSameRadio(
        expectedSerialNumber: String
    ) async throws

    /// Exact address already CAT-qualified for this serial, when unique.
    func knownQualifiedBluetoothAddress(
        expectedSerialNumber: String
    ) async throws -> String?

    /// Refresh USB discovery and select the current tty path for this serial.
    func selectUSBForRecovery(
        expectedSerialNumber: String
    ) async throws

    /// Retain the currently selected exact Bluetooth address and require its
    /// next open to prove the supplied CAT serial. This is used after a
    /// consented setting change reboots the same radio.
    func qualifySelectedBluetoothForReconnect(
        expectedSerialNumber: String
    ) async throws
}

/// Host-side continuity for the currently selected USB endpoint after a radio
/// reset. USB descriptor fields and registry IDs are only re-enumeration hints;
/// the controller must still prove the expected radio with CAT `AE` after open.
protocol AzimuthSameRadioUSBRefreshing: Sendable {
    /// Refresh discovery and select the unique candidate which follows the
    /// current USB endpoint. Returns false while that candidate is absent or
    /// ambiguous and never treats a USB descriptor serial as CAT identity.
    func refreshSelectedUSBForSameRadioRecovery() async throws -> Bool
}

/// Changes between the Bluetooth address where the D-STAR modem of a radio
/// answered and the only TH-D75 on USB-C.
///
/// Selecting opens nothing. Which radio is on USB-C, its answer to `AE` tells;
/// the USB descriptor can lack a serial number.
protocol AzimuthBluetoothMMDVMUSBSelecting: Sendable {
    func hasSoleVerifiedUSBEndpoint() async throws -> Bool
    func selectSoleUSBForBluetoothMMDVM() async throws

    /// Select the Bluetooth address again, for the radio with this serial
    /// number: the next open fails if another one is there.
    func selectOriginalBluetoothAfterUSBRouting(
        expectedSerialNumber: String
    ) async throws

    /// Select the Bluetooth address again, for any radio: the D-STAR modem that
    /// answered there tells no serial number.
    func restoreOriginalBluetooth() async throws
}

/// Retained host-side routing context for IF-DSP handoff from one exact
/// Bluetooth endpoint to the sole attached TH-D75 USB CDC endpoint.
///
/// USB descriptor serials are never radio identity. Selection retains physical
/// enumeration hints only so the same candidate can be followed across a radio
/// restart. The controller accepts the handoff only after CAT `AE` from the
/// opened USB transport exactly matches the approved Bluetooth CAT session.
protocol AzimuthIFDSPUSBSelecting: Sendable {
    /// Refresh USB discovery and retain the sole qualified endpoint without
    /// changing or closing the current Bluetooth selection.
    func retainSoleIFDSPUSBEndpoint() async throws -> Bool

    /// Refresh discovery and select the retained USB candidate if it is
    /// currently present. Returns false while it is absent or ambiguous.
    func selectRetainedIFDSPUSBEndpoint() async throws -> Bool

    /// Discard completed or failed handoff authority without changing the
    /// selected endpoint.
    func finishRetainedIFDSPUSBHandoff() async
}

public extension AzimuthRadioTransport {
    var hardwareSerialNumber: String? { get async { nil } }
    var macOSUSBDeviceRegistryEntryID: UInt64? { get async { nil } }
}

public enum AzimuthRadioTransportError: LocalizedError, Sendable, Equatable {
    case notConnected
    case openFailed(reason: String)
    case writeFailed(reason: String)
    case readFailed(reason: String)

    public var errorDescription: String? {
        switch self {
        case .notConnected:
            return "The connection to the radio is not open."
        case .openFailed(let reason), .writeFailed(let reason), .readFailed(let reason):
            return reason
        }
    }
}

/// Say for the user why a connection failed.
///
/// The Bluetooth errors of the core get their sentences here, because their own
/// description is Swift source text.
func azimuthConnectionProblem(_ error: Error) -> String {
    switch error {
    case BluetoothLinkError.UnsupportedPlatform:
        "Bluetooth to the radio works only on a Mac."
    case BluetoothLinkError.InvalidAddress(let address):
        "\(address) is not a Bluetooth address."
    case BluetoothLinkError.InvalidExpectedUsbSerial(let detail):
        "The serial number of the radio is not valid: \(detail)."
    case BluetoothLinkError.BluetoothUnavailable(let detail):
        "\(detail.prefix(1).uppercased())\(detail.dropFirst())."
    case BluetoothLinkError.CatIdentityUnavailable(let detail):
        "Azimuth could not read the serial number of the radio over Bluetooth: \(detail)."
    case BluetoothLinkError.SerialMismatch(let expected, let actual):
        "The radio on Bluetooth has serial number \(actual), not \(expected)."
    case BluetoothLinkError.NotOpen:
        "The Bluetooth connection is not open."
    case BluetoothLinkError.ReadInterrupted, BluetoothLinkError.OpenInterrupted:
        "The Bluetooth connection was stopped."
    case BluetoothLinkError.InvalidTransferLength(let requested, _):
        "\(requested) bytes cannot be sent or read over Bluetooth at once."
    case BluetoothLinkError.StateUnavailable(let detail):
        "The Bluetooth connection cannot be used any more: \(detail). Connect again."
    default:
        (error as? LocalizedError)?.errorDescription ?? String(describing: error)
    }
}

/// Deterministic Simulator link. It prevents the iOS simulator from looking
/// like a physical iPad whose approved driver simply has not started.
public final class AzimuthUnavailableUSBSerialLink: AzimuthUSBSerialLink, @unchecked Sendable {
    private let reason: String

    public init(reason: String) {
        self.reason = reason
    }

    public func servicePresent() -> Bool { false }
    public func open() throws { throw AzimuthUSBLinkError.unsupportedEnvironment(reason) }
    public func close() {}
    public func setBaudRate(baud: UInt32) throws {
        _ = baud
        throw AzimuthUSBLinkError.unsupportedEnvironment(reason)
    }
    public func write(_ bytes: [UInt8]) throws {
        _ = bytes
        throw AzimuthUSBLinkError.unsupportedEnvironment(reason)
    }
    public func drain(maxBytes: Int) throws -> [UInt8] {
        _ = maxBytes
        throw AzimuthUSBLinkError.unsupportedEnvironment(reason)
    }
    public func armDoorbell(onFire: @escaping @Sendable (Bool) -> Void) throws {
        _ = onFire
        throw AzimuthUSBLinkError.unsupportedEnvironment(reason)
    }
}
