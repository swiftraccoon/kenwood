// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation

enum RadioConnectionState: Equatable, Sendable {
    case disconnected
    case connecting
    case connected(device: String, transport: String)
    case failed(message: String)

    var isConnected: Bool {
        if case .connected = self { return true }
        return false
    }
}

/// One user-selectable host endpoint.
///
/// The identifier is opaque to the UI. A platform selector can use a stable
/// USB registry identity or an exact Bluetooth address without exposing either
/// as connection policy in the scene model. A paired Bluetooth endpoint is not
/// accepted as a TH-D75 until connection-time CAT model and serial proof.
struct RadioEndpoint: Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    let transport: AzimuthRadioConnectionKind
    let detail: String?

    init(
        id: String,
        name: String,
        transport: AzimuthRadioConnectionKind,
        detail: String? = nil
    ) {
        self.id = id
        self.name = name
        self.transport = transport
        self.detail = detail
    }

    static let defaultUSBC = RadioEndpoint(
        id: "usb:2166:9023",
        name: "Kenwood TH-D75",
        transport: .usb
    )

    var displayName: String {
        if let detail, !detail.isEmpty {
            return "\(name) (\(transport.title), \(detail))"
        }
        return "\(name) (\(transport.title))"
    }
}

enum RadioEndpointRefreshState: Equatable, Sendable {
    case idle
    case refreshing
    case ready
    case failed(message: String)

    var isRefreshing: Bool { self == .refreshing }
}

struct RadioEndpointDiscoverySnapshot: Equatable, Sendable {
    let endpoints: [RadioEndpoint]
    let warning: String?
    /// Total paired macOS Bluetooth devices observed by the same fresh native
    /// inventory.
    /// `nil` means Bluetooth discovery was unavailable, not that the count was
    /// known to be zero.
    let pairedBluetoothDeviceCount: UInt32?

    init(
        endpoints: [RadioEndpoint],
        warning: String? = nil,
        pairedBluetoothDeviceCount: UInt32? = nil
    ) {
        self.endpoints = endpoints
        self.warning = warning
        self.pairedBluetoothDeviceCount = pairedBluetoothDeviceCount
    }
}

enum RadioEndpointSelectionError: LocalizedError, Equatable, Sendable {
    case noEndpoints
    case noSelection
    case refreshInProgress
    case malformedEndpoint
    case invalidEndpoint(id: String)
    case duplicateEndpoint(id: String)

    var errorDescription: String? {
        switch self {
        case .noEndpoints:
            return "No TH-D75 USB or Bluetooth connection is currently available."
        case .noSelection:
            return "Choose a TH-D75 USB or Bluetooth connection before connecting."
        case .refreshInProgress:
            return "Wait for the USB and Bluetooth connection refresh to finish before connecting."
        case .malformedEndpoint:
            return "Radio discovery returned a connection without a stable identifier or display name. No selection was changed."
        case .invalidEndpoint(let id):
            return "The selected radio connection \(id) is no longer available. Refresh the connection list and choose again."
        case .duplicateEndpoint(let id):
            return "Radio discovery returned the connection identifier \(id) more than once. No selection was changed."
        }
    }
}

/// Platform-owned discovery and routing for the endpoint used by the radio
/// controller's next connection attempt.
///
/// Selection does not open the radio. A later concrete selector can swap the
/// controller's transport factory only after this method succeeds, while the
/// scene model continues to serialize the actual connection through
/// [`RadioControlling.connect()`].
@MainActor
protocol RadioEndpointSelecting: AnyObject {
    /// Immediately available endpoints shown before the first refresh.
    var initialEndpoints: [RadioEndpoint] { get }

    /// Paired-device count belonging to `initialEndpoints`, when the selector
    /// already owns a complete Bluetooth inventory.
    var initialPairedBluetoothDeviceCount: UInt32? { get }

    /// Return a fresh, complete endpoint snapshot.
    func refreshEndpoints() async throws -> RadioEndpointDiscoverySnapshot

    /// Prepare one listed endpoint for the next controller connection.
    func selectEndpoint(id: String) async throws

    /// Stable endpoint actually retained by the platform router, when known.
    ///
    /// A same-radio serial-qualified Bluetooth handoff can resolve to an exact
    /// paired address only after open, so this may differ from the endpoint
    /// selected before the connection attempt.
    func selectedEndpoint() async -> RadioEndpoint?
}

extension RadioEndpointSelecting {
    var initialPairedBluetoothDeviceCount: UInt32? { nil }
    func selectedEndpoint() async -> RadioEndpoint? { nil }
}

/// Existing product behavior until a platform-specific endpoint selector is
/// injected: one fixed USB-C endpoint and a no-op routing step.
@MainActor
final class FixedUSBRadioEndpointSelector: RadioEndpointSelecting {
    let initialEndpoints = [RadioEndpoint.defaultUSBC]
    let initialPairedBluetoothDeviceCount: UInt32? = 0

    func refreshEndpoints() async throws -> RadioEndpointDiscoverySnapshot {
        RadioEndpointDiscoverySnapshot(
            endpoints: initialEndpoints,
            pairedBluetoothDeviceCount: 0
        )
    }

    func selectEndpoint(id: String) async throws {
        guard id == RadioEndpoint.defaultUSBC.id else {
            throw RadioEndpointSelectionError.invalidEndpoint(id: id)
        }
    }

    func selectedEndpoint() async -> RadioEndpoint? {
        .defaultUSBC
    }
}

enum RadioCapabilityState: Equatable, Sendable {
    case available
    case unavailable(reason: String)
    case preparing

    var isAvailable: Bool { self == .available }
}

struct RadioCapabilities: Equatable, Sendable {
    var screenStreaming: RadioCapabilityState
    var frontPanelControl: RadioCapabilityState
    var settingRead: RadioCapabilityState
    var settingWrite: RadioCapabilityState

    static let disconnected = RadioCapabilities(
        screenStreaming: .unavailable(reason: "Connect a radio to start screen capture."),
        frontPanelControl: .unavailable(reason: "Connect a radio to enable controls."),
        settingRead: .unavailable(reason: "Connect a radio to read its settings."),
        settingWrite: .unavailable(reason: "Connect and read the radio before writing."),
    )
}

/// A platform-neutral RGBA8888 frame supplied by the radio adapter.
/// The UI never fabricates pixels: when this value is nil it renders an
/// explicit no-live-frame state.
struct RadioScreenFrame: Equatable, Sendable {
    let width: Int
    let height: Int
    let rgba8888: Data
    let capturedAt: Date

    var isValid: Bool {
        width > 0 && height > 0 && rgba8888.count == width * height * 4
    }
}

struct RadioTelemetry: Equatable, Sendable {
    var firmware: String?
    var operatingMode: String?

    static let unavailable = RadioTelemetry()
}

struct RadioWorkspaceState: Equatable, Sendable {
    var connection: RadioConnectionState
    var capabilities: RadioCapabilities
    var screenFrame: RadioScreenFrame?
    var telemetry: RadioTelemetry
    var settingValues: [String: ProposedSettingValue]
    var lastScreenError: String?
    var vfo: RadioVFOReading?
    var pendingChanges: [RadioPendingChange] = []
    var recoveryError: String?
    var memories: RadioMemorySnapshot?

    static let disconnected = RadioWorkspaceState(
        connection: .disconnected,
        capabilities: .disconnected,
        screenFrame: nil,
        telemetry: .unavailable,
        settingValues: [:],
        lastScreenError: nil,
    )
}

enum RadioFrontPanelKey: String, CaseIterable, Hashable, Sendable {
    case mode
    case menu
    case ab
    case function
    case monitor
    case up
    case down
    case left
    case right
    case enter
    case mark0
    case vfo1
    case mr2
    case call3
    case msg4
    case list5
    case beacon6
    case reverse7
    case tone8
    case pf1_9
    case mhzStar
    case pf2Hash
    case micPf1
    case micPf2
    case micPf3
}

enum RadioControllerError: LocalizedError, Equatable, Sendable {
    case adapterUnavailable
    case capabilityUnavailable(String)
    case usbMmdvmMode
    case bluetoothMmdvmMode
    /// The TH-D75 on USB-C can be another radio than the one that answered over
    /// Bluetooth. Only the user can tell.
    case gatewayRoutingNeedsConfirmation(radioSerialNumber: String)
    case aprsDVGatewayRecoveryRequired
    case ifDspDVGatewayRecoveryRequired
    case ifDspCurrentModeUnavailable
    case operationFailed(String)

    var errorDescription: String? {
        switch self {
        case .adapterUnavailable:
            return "This copy of Azimuth cannot connect to a radio."
        case .usbMmdvmMode:
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over USB-C. Set Menu 650 to Off on the radio, or, on a Mac, connect over Bluetooth."
        case .bluetoothMmdvmMode:
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over Bluetooth. Set Menu 650 to Off on the radio, or connect over USB-C."
        case .gatewayRoutingNeedsConfirmation(let radioSerialNumber):
            return "The TH-D75 on USB-C has serial number \(radioSerialNumber). Azimuth cannot tell whether it is the radio that answered over Bluetooth, and changed no setting."
        case .aprsDVGatewayRecoveryRequired:
            return "The radio refused KISS in its present mode. No setting was changed. It can be in DV Gateway mode: set Menu 650 (DV Gateway) to Off, then start APRS again."
        case .ifDspDVGatewayRecoveryRequired:
            return "IF-DSP needs the radio on USB-C. No setting was changed. Set Menu 650 (DV Gateway) to Off, connect over USB-C, then start IF-DSP again."
        case .ifDspCurrentModeUnavailable:
            return "IF-DSP did not start, because the radio does not let Azimuth control Band B in its present mode. The radio has its own settings again. Show both bands in VFO mode, end DV Gateway (Menu 650) and every other special mode, then start IF-DSP again."
        case .capabilityUnavailable(let reason), .operationFailed(let reason):
            return reason
        }
    }

    /// The radio refused KISS on another connection than the present one.
    static let connectionChangedBeforeAPRS = capabilityUnavailable(
        "The connection to the radio has changed since it refused KISS. No setting was changed. Start APRS again."
    )
}

enum APRSDVGatewayRecoveryAlert: Equatable, Sendable {
    case offer(connectionName: String, automaticRecoveryAvailable: Bool)
    case failed(message: String)

    var title: String {
        switch self {
        case .offer:
            "Turn DV Gateway Off?"
        case .failed:
            "APRS Did Not Start"
        }
    }

    var message: String {
        switch self {
        case .offer(let connectionName, true):
            "The radio refused KISS in its present mode. It can be in DV Gateway mode. Azimuth can look at Menus 650 (DV Gateway), 983 (KISS interface) and 506 (TNC data band), set Menu 650 to Off if it is on, connect over \(connectionName) again and start APRS once more. The radio restarts for that, which can take more than a minute. If Menu 983 or 506 does not fit, Azimuth stops and changes nothing."
        case .offer(let connectionName, false):
            "The radio refused KISS in its present mode. It can be in DV Gateway mode, but Azimuth cannot change that over \(connectionName). No setting was changed. Set Menu 650 (DV Gateway) to Off on the radio, connect again, then start APRS."
        case .failed(let message):
            message
        }
    }

    var automaticRecoveryAvailable: Bool {
        switch self {
        case .offer(_, let available): available
        case .failed: false
        }
    }

    var dismissalButtonTitle: String {
        switch self {
        case .offer:
            "Leave Radio Unchanged"
        case .failed:
            "Dismiss"
        }
    }
}

enum IFDSPDVGatewayRecoveryAlert: Equatable, Sendable {
    case offer(automaticRecoveryAvailable: Bool)
    case failed(message: String)

    var title: String {
        switch self {
        case .offer:
            "Turn DV Gateway Off?"
        case .failed:
            "IF-DSP Did Not Start"
        }
    }

    var message: String {
        switch self {
        case .offer(true):
            "IF-DSP needs the radio on USB-C. Azimuth can look at Menu 650 (DV Gateway) over Bluetooth, set it to Off if it is on, connect to the same radio over USB-C and start IF-DSP. The radio restarts for that, which can take more than a minute."
        case .offer(false):
            "IF-DSP needs the radio on USB-C, and Azimuth cannot look at Menu 650 (DV Gateway) over this connection. No setting was changed. Set Menu 650 to Off on the radio, connect over USB-C, then start IF-DSP."
        case .failed(let message):
            message
        }
    }

    var automaticRecoveryAvailable: Bool {
        switch self {
        case .offer(let available): available
        case .failed: false
        }
    }

    var dismissalButtonTitle: String {
        switch self {
        case .offer:
            "Leave Radio Unchanged"
        case .failed:
            "Dismiss"
        }
    }
}

enum RadioCATRecoveryAlert: Equatable, Sendable {
    case usbMmdvmMode(
        automaticRecoveryAvailable: Bool,
        bluetoothFallbackAvailable: Bool
    )
    case bluetoothMmdvmMode(
        usbFallbackAvailable: Bool,
        automaticBluetoothCATRoutingAvailable: Bool
    )
    /// Ask whether the TH-D75 on USB-C is the radio that answered over
    /// Bluetooth, before Menus 985 and 650 change on it.
    case confirmGatewayRouting(
        radioSerialNumber: String,
        bluetoothConnection: String
    )
    case recoveryFailed(
        message: String,
        automaticRecoveryAvailable: Bool = false,
        bluetoothFallbackAvailable: Bool = false,
        usbFallbackAvailable: Bool = false,
        automaticBluetoothCATRoutingAvailable: Bool = false
    )

    var title: String {
        switch self {
        case .usbMmdvmMode:
            return "DV Gateway Mode Uses USB-C"
        case .bluetoothMmdvmMode:
            return "DV Gateway Mode Uses Bluetooth"
        case .confirmGatewayRouting:
            return "Is This the Same Radio?"
        case .recoveryFailed:
            return "Radio Not Connected"
        }
    }

    var message: String {
        switch self {
        case .usbMmdvmMode(true, true):
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over USB-C. Use Bluetooth to control it: Azimuth looks for it among the paired devices and changes nothing on it. Or turn the mode off: Azimuth sets Menu 650 to Off over Bluetooth and connects over USB-C again. The radio restarts for that, which can take more than a minute."
        case .usbMmdvmMode(false, true):
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over USB-C. Use Bluetooth to control it: Azimuth looks for it among the paired devices and changes nothing on it. USB-C stays free for the gateway."
        case .usbMmdvmMode(true, false):
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over USB-C. Azimuth can look for it among the paired Bluetooth devices, set Menu 650 to Off there and connect over USB-C again. The radio restarts for that, which can take more than a minute."
        case .usbMmdvmMode(false, false):
            #if os(iOS)
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over USB-C. If a program uses the gateway, end it first. Then set Menu 650 to Off on the radio, or Menu 985 to Bluetooth, switch the radio off and on, and connect again."
            #else
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over USB-C. It takes them over Bluetooth: pair it with this Mac, refresh the connections and connect again. Or, if no program uses the gateway, set Menu 650 to Off on the radio, switch it off and on, and connect again."
            #endif
        case .bluetoothMmdvmMode(true, true):
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over Bluetooth. A TH-D75 is also connected to this Mac by USB-C. If it is the same radio, use USB-C to control it and change nothing on it. Or route the gateway to USB-C: Azimuth sets Menu 985 to USB and Menu 650 to Reflector Terminal, and connects over Bluetooth again. The radio restarts for that, which can take more than a minute. If Azimuth cannot tell that it is the same radio, it asks you before it changes anything."
        case .bluetoothMmdvmMode(true, false):
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over Bluetooth. A TH-D75 is also connected to this Mac by USB-C. If it is the same radio, use USB-C to control it. This changes nothing on it."
        case .bluetoothMmdvmMode(false, true):
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over Bluetooth. A TH-D75 is also connected to this Mac by USB-C. If it is the same radio, Azimuth can set its Menu 985 to USB and its Menu 650 to Reflector Terminal, and connect over Bluetooth again. The radio restarts for that, which can take more than a minute. If Azimuth cannot tell that it is the same radio, it asks you before it changes anything."
        case .bluetoothMmdvmMode(false, false):
            return "The radio is in DV Gateway mode (Menu 650) and takes no commands over Bluetooth. It takes them over USB-C: connect it to this Mac, as the only TH-D75, refresh the connections and connect again. A cable to your iPad does not help. Or set Menu 650 to Off on the radio. Azimuth changed no setting."
        case .confirmGatewayRouting(let radioSerialNumber, let bluetoothConnection):
            return """
                The TH-D75 on USB-C has serial number \(radioSerialNumber). Is it the radio that answered as \(bluetoothConnection)? Azimuth cannot tell, because a radio in DV Gateway mode gives no serial number over Bluetooth. If you have only one TH-D75, it is.

                If it is the same, Azimuth sets Menu 985 (DV Gateway interface) to USB and Menu 650 (DV Gateway) to Reflector Terminal on radio \(radioSerialNumber), and connects over Bluetooth again. The radio restarts for that, which can take more than a minute.

                If it is another radio, leave it unchanged, connect the right one by USB-C and try again. Azimuth has changed no setting so far.
                """
        case .recoveryFailed(let message, _, _, _, _):
            return message
        }
    }

    var automaticRecoveryAvailable: Bool {
        switch self {
        case .usbMmdvmMode(let available, _): return available
        case .bluetoothMmdvmMode, .confirmGatewayRouting: return false
        case .recoveryFailed(_, let available, _, _, _): return available
        }
    }

    var bluetoothFallbackAvailable: Bool {
        switch self {
        case .usbMmdvmMode(_, let available): return available
        case .bluetoothMmdvmMode, .confirmGatewayRouting: return false
        case .recoveryFailed(_, _, let available, _, _): return available
        }
    }

    var usbFallbackAvailable: Bool {
        switch self {
        case .bluetoothMmdvmMode(let available, _): return available
        case .recoveryFailed(_, _, _, let available, _): return available
        case .usbMmdvmMode, .confirmGatewayRouting: return false
        }
    }

    var automaticBluetoothCATRoutingAvailable: Bool {
        switch self {
        case .bluetoothMmdvmMode(_, let available): return available
        case .recoveryFailed(_, _, _, _, let available): return available
        case .usbMmdvmMode, .confirmGatewayRouting: return false
        }
    }

    /// Serial number of the radio on USB-C that the user is asked about.
    var radioSerialNumberToConfirm: String? {
        guard case .confirmGatewayRouting(let radioSerialNumber, _) = self else {
            return nil
        }
        return radioSerialNumber
    }

    var isRecoveryOffer: Bool {
        switch self {
        case .usbMmdvmMode, .confirmGatewayRouting:
            true
        case .bluetoothMmdvmMode(let usb, let routing):
            usb || routing
        case .recoveryFailed(_, let automatic, let bluetooth, let usb, let routing):
            automatic || bluetooth || usb || routing
        }
    }
}

struct ValidatedRadioSettingChange: Identifiable, Equatable, Sendable {
    let settingID: String
    let previousValue: ProposedSettingValue?
    let targetValue: ProposedSettingValue

    var id: String { settingID }
}

struct RadioSettingApplyProgress: Equatable, Sendable {
    let completedCount: Int
    let totalCount: Int
    let currentSettingID: String?

    var fractionCompleted: Double {
        guard totalCount > 0 else { return 0 }
        return Double(completedCount) / Double(totalCount)
    }
}

struct RadioSettingApplyResult: Identifiable, Equatable, Sendable {
    let settingID: String
    let previousValue: ProposedSettingValue?
    let targetValue: ProposedSettingValue
    let outcome: Outcome

    var id: String { settingID }

    enum Outcome: Equatable, Sendable {
        case applied
        case failed(reason: String)
    }
}

struct RadioSettingApplyReport: Equatable, Sendable {
    let results: [RadioSettingApplyResult]

    var appliedCount: Int {
        results.filter { $0.outcome == .applied }.count
    }

    var failedCount: Int { results.count - appliedCount }
    var succeeded: Bool { !results.isEmpty && failedCount == 0 }

    /// Why the first setting without its new value does not have it.
    var firstFailureReason: String? {
        results.lazy.compactMap { result in
            if case .failed(let reason) = result.outcome { reason } else { nil }
        }.first
    }
}

/// Integration boundary between the independent SwiftUI product and the
/// generated Azimuth core / USB transport adapter.
///
/// An adapter should turn the core's 240×180 RGBA8888 screen frame into
/// `RadioScreenFrame`, map all 25 core front-panel keys, and publish each
/// state transition through `updates`. UI code never imports generated bindings.
@MainActor
protocol RadioControlling: AnyObject {
    var currentState: RadioWorkspaceState { get }
    var updates: AsyncStream<RadioWorkspaceState> { get }
    var automaticCATRecoveryAvailable: Bool { get }
    var bluetoothCATFallbackAvailable: Bool { get }
    var usbCATFallbackAvailable: Bool { get }
    var automaticBluetoothCATRoutingAvailable: Bool { get }
    var automaticIFDSPDVGatewayRecoveryAvailable: Bool { get }
    var currentRadioSerialNumber: String? { get }
    var currentIFDSPUSBInputProof: IFDSPUSBInputProof? { get }

    func connect() async throws
    func restoreCATFromUSBMMDVM() async throws
    func connectViaBluetoothFromUSBMMDVM() async throws
    func connectViaUSBFromBluetoothMMDVM() async throws
    /// Set Menu 985 to USB and Menu 650 to Reflector Terminal on the TH-D75 on
    /// USB-C, and connect over Bluetooth again.
    ///
    /// Throws `RadioControllerError.gatewayRoutingNeedsConfirmation`, before
    /// anything changes, if nothing tells that it is the radio that answered
    /// over Bluetooth. Call it again with that serial number if the user says
    /// so.
    func routeDVGatewayToUSBCAndReconnectBluetooth(
        confirmedRadioSerialNumber: String?
    ) async throws
    func disableDVGatewayAndReconnectForIFDSP() async throws
    /// End the connection. A change that the radio has begun runs to its end
    /// first; reading its memory ends after a page. Then the radio leaves APRS and
    /// gets back what IF-DSP has changed.
    ///
    /// When this returns, no operation uses the radio, and the state is
    /// `.disconnected`. It is `.failed` if something is left in the radio, or if
    /// the connection was lost already; the message says what to do. A second
    /// call waits for the first one.
    func disconnect() async
    /// Let a change of the radio's memory end after a page too, because the app
    /// has to stop now. The change then tells how far it came.
    ///
    /// Returns at once: whether a connection is open, so that the radio needs a
    /// moment to leave programming mode. `disconnect()` still has to end it.
    @discardableResult
    func endEarly() -> Bool
    func refreshScreen() async throws
    func refreshSettings() async throws
    /// Cancel the task to request a stop. Await it before resuming control.
    func monitorDashboard(
        onUpdate: @escaping @MainActor @Sendable (RadioDashboardReading) -> Void
    ) async throws
    func performVFO(_ request: RadioVFORequest) async throws
    func resolve(_ change: RadioPendingChange, decision: RadioChangeDecision) async throws -> String
    func programMemories(_ review: RadioMemoryReview?) async throws
    func press(_ key: RadioFrontPanelKey) async throws
    func applySettings(
        _ changes: [ValidatedRadioSettingChange],
        progress: @escaping @MainActor @Sendable (RadioSettingApplyProgress) -> Void
    ) async throws -> RadioSettingApplyReport
}

extension RadioControlling {
    var automaticCATRecoveryAvailable: Bool { false }
    var bluetoothCATFallbackAvailable: Bool { false }
    var usbCATFallbackAvailable: Bool { false }
    var automaticBluetoothCATRoutingAvailable: Bool { false }
    var automaticIFDSPDVGatewayRecoveryAvailable: Bool { false }
    var currentRadioSerialNumber: String? { nil }
    var currentIFDSPUSBInputProof: IFDSPUSBInputProof? { nil }

    @discardableResult
    func endEarly() -> Bool { false }

    func monitorDashboard(
        onUpdate: @escaping @MainActor @Sendable (RadioDashboardReading) -> Void
    ) async throws {
        throw RadioControllerError.capabilityUnavailable("The dashboard requires a live TH-D75.")
    }

    func performVFO(_ request: RadioVFORequest) async throws {
        throw RadioControllerError.capabilityUnavailable("VFO control requires a live TH-D75.")
    }

    func resolve(_ change: RadioPendingChange, decision: RadioChangeDecision) async throws -> String {
        throw RadioControllerError.capabilityUnavailable("Recovery requires the matching TH-D75.")
    }

    func programMemories(_ review: RadioMemoryReview?) async throws {
        throw RadioControllerError.capabilityUnavailable("Memory programming requires a live TH-D75.")
    }

    func restoreCATFromUSBMMDVM() async throws {
        throw RadioControllerError.capabilityUnavailable(
            "This build of Azimuth cannot turn DV Gateway (Menu 650) off."
        )
    }

    func connectViaBluetoothFromUSBMMDVM() async throws {
        throw RadioControllerError.capabilityUnavailable(
            "This build of Azimuth cannot switch from USB-C to Bluetooth."
        )
    }

    func connectViaUSBFromBluetoothMMDVM() async throws {
        throw RadioControllerError.capabilityUnavailable(
            "This build of Azimuth cannot switch from Bluetooth to USB-C."
        )
    }

    func routeDVGatewayToUSBCAndReconnectBluetooth(
        confirmedRadioSerialNumber: String?
    ) async throws {
        throw RadioControllerError.capabilityUnavailable(
            "This build of Azimuth cannot change Menus 985 (DV Gateway interface) and 650 (DV Gateway)."
        )
    }

    func disableDVGatewayAndReconnectForIFDSP() async throws {
        throw RadioControllerError.capabilityUnavailable(
            "This build of Azimuth cannot turn DV Gateway (Menu 650) off for IF-DSP."
        )
    }
}

/// Honest standalone default. It makes the complete UI previewable without
/// implying a USB device or live radio exists.
@MainActor
final class DisconnectedRadioController: RadioControlling {
    let currentState = RadioWorkspaceState.disconnected

    var updates: AsyncStream<RadioWorkspaceState> {
        let state = currentState
        return AsyncStream { continuation in
            continuation.yield(state)
            continuation.finish()
        }
    }

    func connect() async throws {
        throw RadioControllerError.adapterUnavailable
    }

    func disconnect() async {}

    func refreshScreen() async throws {
        throw RadioControllerError.adapterUnavailable
    }

    func refreshSettings() async throws {
        throw RadioControllerError.adapterUnavailable
    }

    func press(_ key: RadioFrontPanelKey) async throws {
        throw RadioControllerError.adapterUnavailable
    }

    func applySettings(
        _ changes: [ValidatedRadioSettingChange],
        progress: @escaping @MainActor @Sendable (RadioSettingApplyProgress) -> Void
    ) async throws -> RadioSettingApplyReport {
        throw RadioControllerError.adapterUnavailable
    }
}
