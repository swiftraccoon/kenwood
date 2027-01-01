// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import OSLog

private let azimuthRadioCoreLog = Logger(
    subsystem: "org.swiftraccoon.azimuth",
    category: "radio-core"
)

private let azimuthPlatformSupportsAutomaticCATRecovery: Bool = {
    #if os(macOS)
    true
    #else
    false
    #endif
}()

private func azimuthRadioErrorIdentity(_ error: Error) -> String {
    let bridged = error as NSError
    return "\(String(reflecting: type(of: error))) domain=\(bridged.domain) code=\(bridged.code)"
}

protocol AzimuthCATRecoveryOperation: AnyObject, Sendable {
    func cancel()
    func run() async throws -> DvGatewayRecoveryOutcome
}

extension DvGatewayRecoveryOperation: AzimuthCATRecoveryOperation {}

protocol AzimuthDvGatewayUsbRoutingOperation: AnyObject, Sendable {
    func cancel()
    func run() async throws -> DvGatewayUsbRoutingOutcome
}

extension DvGatewayUsbRoutingOperation: AzimuthDvGatewayUsbRoutingOperation {}

protocol AzimuthDvGatewayCatDisableOperation: AnyObject, Sendable {
    func cancel()
    func run() async throws -> DvGatewayCatDisableResult
}

protocol AzimuthAPRSCurrentModeRecoveryOperation: AnyObject, Sendable {
    func cancel()
    func run() async throws -> AprsCurrentModeRecoveryResult
}

private final class AzimuthAutomationDVGatewayCatDisableOperation:
    AzimuthDvGatewayCatDisableOperation,
    @unchecked Sendable
{
    private let core: any AutomationControllerProtocol
    private let expectedRadioSerialNumber: String

    init(
        core: any AutomationControllerProtocol,
        expectedRadioSerialNumber: String
    ) {
        self.core = core
        self.expectedRadioSerialNumber = expectedRadioSerialNumber
    }

    func cancel() {
        core.cancelDvGatewayDisable()
    }

    func run() async throws -> DvGatewayCatDisableResult {
        try await core.disableDvGateway(
            expectedRadioSerialNumber: expectedRadioSerialNumber
        )
    }
}

private final class AzimuthAutomationAPRSCurrentModeRecoveryOperation:
    AzimuthAPRSCurrentModeRecoveryOperation,
    @unchecked Sendable
{
    private let core: any AutomationControllerProtocol
    private let expectedRadioSerialNumber: String
    private let expectedKISSInterfaceRawValue: UInt8

    init(
        core: any AutomationControllerProtocol,
        expectedRadioSerialNumber: String,
        expectedKISSInterfaceRawValue: UInt8
    ) {
        self.core = core
        self.expectedRadioSerialNumber = expectedRadioSerialNumber
        self.expectedKISSInterfaceRawValue = expectedKISSInterfaceRawValue
    }

    func cancel() {
        core.cancelAprsCurrentModeRecovery()
    }

    func run() async throws -> AprsCurrentModeRecoveryResult {
        try await core.recoverAprsCurrentMode(
            expectedRadioSerialNumber: expectedRadioSerialNumber,
            expectedKissInterface: AprsKissInterface(rawStorageValue: expectedKISSInterfaceRawValue)
        )
    }
}

private struct ExpectedCATRadioIdentityMismatch: LocalizedError, Sendable {
    let expected: String
    let actual: String

    var errorDescription: String? {
        "Another radio answered: its serial number is \(actual), not \(expected). Azimuth closed the connection. Choose the connection to radio \(expected), then connect again."
    }
}

private struct IFDSPUSBRetryObservation: Error, Sendable {}

private struct IFDSPUSBInputProofUnavailable: LocalizedError, Sendable {
    let expectedRadioSerialNumber: String

    var errorDescription: String? {
        "Radio \(expectedRadioSerialNumber) takes commands over USB-C, but Azimuth did not find the USB audio input that IF-DSP needs, and closed the connection. Disconnect the USB-C cable and connect it again. Then connect to the radio and start IF-DSP."
    }
}

/// Live product controller. It owns one qualified automation core, one optimistic
/// settings snapshot, and one authenticated screen lease at a time.
@MainActor
final class AzimuthLiveRadioController: RadioControlling, APRSControlling, IFDSPModeControlling {
    typealias CoreConnector = @Sendable (ByteTransport) async throws -> any AutomationControllerProtocol
    typealias RadioLinkCheckFactory = @Sendable (ByteTransport) -> any RadioLinkCheckProtocol
    typealias USBMMDVMRecoveryFactory = @Sendable (
        _ expectedRadioSerialNumber: String,
        _ qualifiedBluetoothAddress: String?
    ) throws -> any AzimuthCATRecoveryOperation
    typealias BluetoothMMDVMUSBRoutingFactory = @Sendable (
        _ transport: ByteTransport,
        _ radioSerialNumber: String
    ) throws -> any AzimuthDvGatewayUsbRoutingOperation
    typealias ConnectedCATDVGatewayDisableFactory = @Sendable (
        _ core: any AutomationControllerProtocol,
        _ expectedRadioSerialNumber: String
    ) throws -> any AzimuthDvGatewayCatDisableOperation
    typealias ConnectedCATAPRSCurrentModeRecoveryFactory = @Sendable (
        _ core: any AutomationControllerProtocol,
        _ expectedRadioSerialNumber: String,
        _ expectedKISSInterfaceRawValue: UInt8
    ) throws -> any AzimuthAPRSCurrentModeRecoveryOperation
    typealias BluetoothRecoveryAuthorization = @Sendable () async throws -> Void

    private(set) var currentState: RadioWorkspaceState
    let updates: AsyncStream<RadioWorkspaceState>
    private(set) var currentRadioSerialNumber: String?
    private(set) var currentIFDSPUSBInputProof: IFDSPUSBInputProof?
    private(set) var currentAPRSState: APRSOperationalState
    let aprsUpdates: AsyncStream<APRSOperationalState>
    private(set) var ifDSPModeState: IFDSPRadioModeState = .inactive

    private let transport: any AzimuthRadioTransport
    private let sameRadioBluetoothSelector: (any AzimuthSameRadioBluetoothSelecting)?
    private let sameRadioUSBSelector: (any AzimuthSameRadioUSBRefreshing)?
    private let bluetoothMmdvmUSBSelector: (any AzimuthBluetoothMMDVMUSBSelecting)?
    private let ifDSPUSBSelector: (any AzimuthIFDSPUSBSelecting)?
    private let coreTransport: AzimuthCoreByteTransport
    private let schema: AzimuthCoreSettingSchema
    private let connectCore: CoreConnector
    private let makeDashboard: @Sendable () -> DashboardSession
    private let makeLinkCheck: RadioLinkCheckFactory
    private let authorizeBluetoothRecovery: BluetoothRecoveryAuthorization
    private let makeUSBMMDVMRecovery: USBMMDVMRecoveryFactory
    private let makeBluetoothMMDVMUSBRouting: BluetoothMMDVMUSBRoutingFactory
    private let makeConnectedCATDVGatewayDisable: ConnectedCATDVGatewayDisableFactory
    private let makeConnectedCATAPRSCurrentModeRecovery:
        ConnectedCATAPRSCurrentModeRecoveryFactory
    private let supportsAutomaticCATRecovery: Bool
    private let catRecoveryWindow: Duration
    private let catRecoveryPollInterval: Duration
    private let updateContinuation: AsyncStream<RadioWorkspaceState>.Continuation
    private let aprsUpdateContinuation: AsyncStream<APRSOperationalState>.Continuation

    private var core: (any AutomationControllerProtocol)?
    /// The core of a connection that ends now. A transfer of the radio's memory
    /// can still run in it.
    private var endingCore: (any AutomationControllerProtocol)?
    private var dashboard: DashboardSession?
    private var settingSnapshotID: UInt64?
    private var pollingTask: Task<Void, Never>?
    private var aprsPollingTask: Task<Void, Never>?
    private var captureSlot: CaptureSlot?
    private var nextCaptureID: UInt64 = 0
    private var connectionSlot: ConnectionSlot?
    private var nextConnectionID: UInt64 = 0
    private var linkCheckSlot: LinkCheckSlot?
    private var nextLinkCheckID: UInt64 = 0
    /// Runs while `disconnect()` ends the connection.
    private var disconnection: Task<Void, Never>?
    /// Ends the session of a connection that was lost, and returns the message
    /// for the user.
    private var connectionLoss: Task<String, Never>?
    private var sessionEpoch: UInt64 = 0
    private var screenPauseDepth = 0
    private var exclusiveOperation: Operation? {
        didSet {
            guard exclusiveOperation == nil else { return }
            let waiters = operationEndWaiters
            operationEndWaiters = []
            for waiter in waiters { waiter.resume() }
        }
    }
    private var operationEndWaiters: [CheckedContinuation<Void, Never>] = []
    private var consecutiveScreenFailures = 0
    private var usbMmdvmRecoveryPending = false
    private var usbMmdvmExpectedRadioSerialNumber: String?
    private var usbMmdvmRecoverySlot: USBMMDVMRecoverySlot?
    private var nextUSBMMDVMRecoveryID: UInt64 = 0
    private var bluetoothMmdvmRoutingSlot: BluetoothMMDVMRoutingSlot?
    private var nextBluetoothMMDVMRoutingID: UInt64 = 0
    private var bluetoothMmdvmUSBHandoffPending = false
    private var bluetoothMmdvmUSBHandoffAvailable = false
    /// Serial number that a radio told over each Bluetooth device since the app
    /// started, by `AzimuthRadioDevice.id`. In DV Gateway mode it tells none.
    private var bluetoothRadioSerialNumbers: [String: String] = [:]
    private var connectedCatCoreCloseSlot: ConnectedCATCoreCloseSlot?
    private var nextConnectedCATCoreCloseID: UInt64 = 0
    private var connectedCatDisableSlot: ConnectedCATDisableSlot?
    private var nextConnectedCATDisableID: UInt64 = 0
    private var connectedCatAPRSRecoverySlot: ConnectedCATAPRSRecoverySlot?
    private var nextConnectedCATAPRSRecoveryID: UInt64 = 0
    private var ifDSPUSBHandoffGeneration: UInt64 = 0
    private var aprsRecoveryGeneration: UInt64 = 0
    private var pendingAPRSDVGatewayRecovery: APRSDVGatewayRecoveryProof?

    private var disconnectInProgress: Bool { disconnection != nil }

    var automaticCATRecoveryAvailable: Bool {
        supportsAutomaticCATRecovery && usbMmdvmExpectedRadioSerialNumber != nil
    }

    var bluetoothCATFallbackAvailable: Bool {
        sameRadioBluetoothSelector != nil && usbMmdvmExpectedRadioSerialNumber != nil
    }

    var usbCATFallbackAvailable: Bool {
        bluetoothMmdvmUSBHandoffPending && bluetoothMmdvmUSBHandoffAvailable
    }

    var automaticBluetoothCATRoutingAvailable: Bool {
        bluetoothMmdvmUSBHandoffPending && bluetoothMmdvmUSBHandoffAvailable
    }

    var automaticIFDSPDVGatewayRecoveryAvailable: Bool {
        supportsAutomaticCATRecovery
            && transport.device.connectionKind == .bluetooth
            && currentState.connection.isConnected
            && ifDSPUSBSelector != nil
            && core != nil
            && currentRadioSerialNumber != nil
            && !ifDSPModeState.reservesRadioState
            && !currentAPRSState.status.phase.ownsSerialLink
            && connectedCatCoreCloseSlot == nil
            && connectedCatDisableSlot == nil
            && !disconnectInProgress
    }

    var automaticAPRSDVGatewayRecoveryAvailable: Bool {
        guard let proof = pendingAPRSDVGatewayRecovery else { return false }
        return supportsAutomaticCATRecovery
            && currentState.connection.isConnected
            && core != nil
            && currentRadioSerialNumber == proof.radioSerialNumber
            && sessionEpoch == proof.sessionEpoch
            && transport.device == proof.device
            && !ifDSPModeState.reservesRadioState
            && !currentAPRSState.status.phase.ownsSerialLink
            && connectedCatCoreCloseSlot == nil
            && connectedCatDisableSlot == nil
            && connectedCatAPRSRecoverySlot == nil
            && !disconnectInProgress
            && (proof.device.connectionKind == .usb
                ? sameRadioUSBSelector != nil
                : sameRadioBluetoothSelector != nil)
    }

    private struct CaptureSlot {
        let id: UInt64
        let task: Task<RemoteScreenFrame, Error>
    }

    private struct ConnectionSlot {
        let id: UInt64
        let task: Task<Void, Error>
    }

    private struct LinkCheckSlot {
        let id: UInt64
        let check: any RadioLinkCheckProtocol
        /// Returns when the check has ended.
        let wait: @Sendable () async -> Void
    }

    private struct USBMMDVMRecoverySlot {
        let id: UInt64
        let operation: any AzimuthCATRecoveryOperation
        let task: Task<DvGatewayRecoveryOutcome, Error>
    }

    private struct BluetoothMMDVMRoutingSlot {
        let id: UInt64
        let operation: any AzimuthDvGatewayUsbRoutingOperation
        let task: Task<DvGatewayUsbRoutingOutcome, Error>
    }

    private struct ConnectedCATDisableSlot {
        let id: UInt64
        let operation: any AzimuthDvGatewayCatDisableOperation
        let task: Task<DvGatewayCatDisableResult, Error>
    }

    private struct ConnectedCATAPRSRecoverySlot {
        let id: UInt64
        let operation: any AzimuthAPRSCurrentModeRecoveryOperation
        let task: Task<AprsCurrentModeRecoveryResult, Error>
    }

    private struct ConnectedCATCoreCloseSlot {
        let id: UInt64
        let task: Task<Void, Error>
    }

    private struct APRSDVGatewayRecoveryProof: Equatable, Sendable {
        let configuration: APRSSessionConfiguration
        let kissInterfaceRawValue: UInt8
        let radioSerialNumber: String
        let device: AzimuthRadioDevice
        let sessionEpoch: UInt64
    }

    init(
        transport: any AzimuthRadioTransport,
        records: [SettingRecord]? = nil,
        connectCore: @escaping CoreConnector = { transport in
            let base = try FileManager.default.url(
                for: .applicationSupportDirectory, in: .userDomainMask,
                appropriateFor: nil, create: true
            )
            return try await AutomationController.connect(
                transport: transport,
                recoveryDirectory: base.appendingPathComponent("Azimuth/Recovery", isDirectory: true).path
            )
        },
        makeDashboard: @escaping @Sendable () -> DashboardSession = { DashboardSession() },
        makeLinkCheck: @escaping RadioLinkCheckFactory = { RadioLinkCheck(transport: $0) },
        authorizeBluetoothRecovery: @escaping BluetoothRecoveryAuthorization = {},
        recoverUSBMMDVM: @escaping USBMMDVMRecoveryFactory = {
            expectedRadioSerialNumber,
            qualifiedBluetoothAddress in
            try DvGatewayRecoveryOperation(
                expectedRadioSerialNumber: expectedRadioSerialNumber,
                bluetoothSelector: qualifiedBluetoothAddress.map {
                    .exactAddress(address: $0)
                }
            )
        },
        routeBluetoothMMDVMToUSB: @escaping BluetoothMMDVMUSBRoutingFactory = {
            transport,
            radioSerialNumber in
            try DvGatewayUsbRoutingOperation(
                transport: transport,
                expectedRadioSerialNumber: radioSerialNumber
            )
        },
        disableDVGatewayOverConnectedCAT:
            @escaping ConnectedCATDVGatewayDisableFactory = {
                core,
                expectedRadioSerialNumber in
                AzimuthAutomationDVGatewayCatDisableOperation(
                    core: core,
                    expectedRadioSerialNumber: expectedRadioSerialNumber
                )
            },
        recoverAPRSCurrentModeOverConnectedCAT:
            @escaping ConnectedCATAPRSCurrentModeRecoveryFactory = {
                core,
                expectedRadioSerialNumber,
                expectedKISSInterfaceRawValue in
                AzimuthAutomationAPRSCurrentModeRecoveryOperation(
                    core: core,
                    expectedRadioSerialNumber: expectedRadioSerialNumber,
                    expectedKISSInterfaceRawValue: expectedKISSInterfaceRawValue
                )
            },
        automaticCATRecoveryAvailable: Bool = azimuthPlatformSupportsAutomaticCATRecovery,
        catRecoveryWindow: Duration = .seconds(90),
        catRecoveryPollInterval: Duration = .seconds(3)
    ) throws {
        self.transport = transport
        sameRadioBluetoothSelector =
            transport as? any AzimuthSameRadioBluetoothSelecting
        sameRadioUSBSelector =
            transport as? any AzimuthSameRadioUSBRefreshing
        bluetoothMmdvmUSBSelector =
            transport as? any AzimuthBluetoothMMDVMUSBSelecting
        ifDSPUSBSelector = transport as? any AzimuthIFDSPUSBSelecting
        coreTransport = AzimuthCoreByteTransport(radioTransport: transport)
        schema = try AzimuthCoreSettingSchema(records: records)
        self.connectCore = connectCore
        self.makeDashboard = makeDashboard
        self.makeLinkCheck = makeLinkCheck
        self.authorizeBluetoothRecovery = authorizeBluetoothRecovery
        makeUSBMMDVMRecovery = recoverUSBMMDVM
        makeBluetoothMMDVMUSBRouting = routeBluetoothMMDVMToUSB
        makeConnectedCATDVGatewayDisable = disableDVGatewayOverConnectedCAT
        makeConnectedCATAPRSCurrentModeRecovery =
            recoverAPRSCurrentModeOverConnectedCAT
        supportsAutomaticCATRecovery = automaticCATRecoveryAvailable
        self.catRecoveryWindow = catRecoveryWindow
        self.catRecoveryPollInterval = catRecoveryPollInterval
        currentState = .disconnected
        currentAPRSState = .unavailable(Self.connectBeforeAPRS)
        let pair = AsyncStream<RadioWorkspaceState>.makeStream(
            bufferingPolicy: .bufferingNewest(16)
        )
        updates = pair.stream
        updateContinuation = pair.continuation
        let aprsPair = AsyncStream<APRSOperationalState>.makeStream(
            bufferingPolicy: .bufferingNewest(32)
        )
        aprsUpdates = aprsPair.stream
        aprsUpdateContinuation = aprsPair.continuation
        updateContinuation.yield(currentState)
        aprsUpdateContinuation.yield(currentAPRSState)
    }

    func connect() async throws {
        try await connect(expectedRadioSerialNumber: nil, gently: false)
    }

    /// Open the connection and begin a session.
    ///
    /// `gently` is for a radio that restarts: see `askRadio(gently:)`. The
    /// connection is then opened only once.
    private func connect(
        expectedRadioSerialNumber: String?,
        gently: Bool
    ) async throws {
        guard !disconnectInProgress else {
            throw RadioControllerError.capabilityUnavailable(Self.connectionIsClosing)
        }
        guard !currentState.connection.isConnected else { return }
        guard connectionSlot == nil else {
            throw RadioControllerError.capabilityUnavailable(
                "Wait for the current connection attempt to finish."
            )
        }

        let connectionID = nextConnectionID
        nextConnectionID &+= 1
        let task = Task { @MainActor [weak self] in
            guard let self else { throw CancellationError() }
            try Task.checkCancellation()
            try await self.runConnectionAttempt(
                expectedRadioSerialNumber: expectedRadioSerialNumber,
                gently: gently
            )
        }
        connectionSlot = ConnectionSlot(id: connectionID, task: task)
        defer { clearConnectionSlot(id: connectionID) }

        try await withTaskCancellationHandler {
            try await task.value
        } onCancel: {
            task.cancel()
        }
    }

    /// Find out what answers on the open connection.
    ///
    /// `gently` sends only the question for the model, and never finds the
    /// D-STAR modem. After any answer but `.commands`, close the connection
    /// before the next check.
    private func askRadio(gently: Bool) async throws -> RadioAnswer {
        try await checkLink { check in
            if gently {
                return try await check.takesCommands() ? .commands : .nothing
            }
            return try await check.run()
        }
    }

    /// Let the core ask something on the open connection, one check at a time.
    private func checkLink<Answer: Sendable>(
        _ ask: @escaping @Sendable (any RadioLinkCheckProtocol) async throws -> Answer
    ) async throws -> Answer {
        guard linkCheckSlot == nil else {
            throw RadioControllerError.capabilityUnavailable(
                "Wait for the current check of the connection to finish."
            )
        }

        let checkID = nextLinkCheckID
        nextLinkCheckID &+= 1
        let check = makeLinkCheck(coreTransport)
        let task = Task { try await ask(check) }
        linkCheckSlot = LinkCheckSlot(
            id: checkID,
            check: check,
            wait: { _ = await task.result }
        )
        defer { clearLinkCheckSlot(id: checkID) }

        do {
            // Cancelling a Swift task does not stop the core. Its own `cancel`
            // does, and the check then returns.
            return try await withTaskCancellationHandler {
                try await task.value
            } onCancel: {
                check.cancel()
            }
        } catch RadioLinkCheckError.Cancelled {
            throw CancellationError()
        }
    }

    private func runConnectionAttempt(
        expectedRadioSerialNumber: String?,
        gently: Bool
    ) async throws {
        guard !currentState.connection.isConnected else { return }
        let connectionDescription = transport.device.connection
        let connectionKind = transport.device.connectionKind
        azimuthRadioCoreLog.notice("[Azimuth Radio] Connection started")
        try beginExclusive(.connection)
        usbMmdvmRecoveryPending = false
        usbMmdvmExpectedRadioSerialNumber = nil
        bluetoothMmdvmUSBHandoffPending = false
        bluetoothMmdvmUSBHandoffAvailable = false
        pendingAPRSDVGatewayRecovery = nil
        currentRadioSerialNumber = nil
        currentIFDSPUSBInputProof = nil
        sessionEpoch &+= 1
        let epoch = sessionEpoch
        stopScreenPolling()
        stopAPRSPolling()
        ifDSPModeState = .inactive
        settingSnapshotID = nil
        publishAPRS(
            .unavailable(
                "Azimuth is connecting to the radio over \(connectionDescription)."
            )
        )
        publish(
            RadioWorkspaceState(
                connection: .connecting,
                capabilities: RadioCapabilities(
                    screenStreaming: .preparing,
                    frontPanelControl: .preparing,
                    settingRead: .preparing,
                    settingWrite: .preparing
                ),
                screenFrame: nil,
                telemetry: .unavailable,
                settingValues: [:],
                lastScreenError: nil
            )
        )

        var establishedCore: (any AutomationControllerProtocol)?
        var connectionStage = "\(connectionDescription) transport open"
        defer { endExclusive(.connection) }
        do {
            azimuthRadioCoreLog.info(
                "[Azimuth Radio] \(connectionDescription, privacy: .public) transport open started"
            )
            try await transport.open()
            try requireEpoch(epoch)
            try await requireExpectedRadioIdentity(expectedRadioSerialNumber)
            azimuthRadioCoreLog.notice(
                "[Azimuth Radio] \(connectionDescription, privacy: .public) transport open succeeded"
            )

            connectionStage = "check of what answers"
            var answer = try await askRadio(gently: gently)
            try requireEpoch(epoch)
            if answer == .nothing, !gently {
                connectionStage = "\(connectionDescription) reopen"
                azimuthRadioCoreLog.notice(
                    "[Azimuth Radio] Nothing answered over \(connectionDescription, privacy: .public); reopening once"
                )
                await transport.close()
                try requireEpoch(epoch)
                try await transport.open()
                try requireEpoch(epoch)
                try await requireExpectedRadioIdentity(expectedRadioSerialNumber)
                azimuthRadioCoreLog.notice(
                    "[Azimuth Radio] \(connectionDescription, privacy: .public) reopened; checking again"
                )
                connectionStage = "second check of what answers"
                answer = try await askRadio(gently: gently)
                try requireEpoch(epoch)
            }
            switch answer {
            case .commands:
                break
            case .dstarModem where connectionKind == .usb:
                usbMmdvmExpectedRadioSerialNumber = await transport.hardwareSerialNumber
                throw RadioControllerError.usbMmdvmMode
            case .dstarModem:
                throw RadioControllerError.bluetoothMmdvmMode
            case .nothing:
                throw RadioControllerError.operationFailed(
                    gently
                        ? "\(connectionDescription) opened, but the radio did not take commands yet."
                        : Self.noAnswerDescription(connection: connectionDescription)
                )
            }

            connectionStage = "AutomationController.connect"
            azimuthRadioCoreLog.notice("[Azimuth Core] AutomationController.connect started")
            let connectedCore: any AutomationControllerProtocol
            do {
                connectedCore = try await connectCore(coreTransport)
            } catch {
                azimuthRadioCoreLog.error(
                    "[Azimuth Core] AutomationController.connect failed type=\(azimuthRadioErrorIdentity(error), privacy: .public) detail=\(error.localizedDescription, privacy: .private)"
                )
                throw error
            }
            establishedCore = connectedCore
            try requireEpoch(epoch)
            let abi = connectedCore.abi()
            guard !abi.radioSerialNumber.isEmpty else {
                throw RadioControllerError.operationFailed(
                    "The radio gave no serial number, so Azimuth closed the connection. Switch the radio off and on, then connect again."
                )
            }
            if let expectedRadioSerialNumber,
               abi.radioSerialNumber != expectedRadioSerialNumber {
                throw ExpectedCATRadioIdentityMismatch(
                    expected: expectedRadioSerialNumber,
                    actual: abi.radioSerialNumber
                )
            }
            try requireEpoch(epoch)
            core = connectedCore
            currentRadioSerialNumber = abi.radioSerialNumber
            if connectionKind == .bluetooth {
                bluetoothRadioSerialNumbers[transport.device.id] = abi.radioSerialNumber
            }
            installAPRSSnapshot(
                connectedCore.aprsSnapshot(afterSequence: nil),
                retainingHistory: false
            )
            azimuthRadioCoreLog.notice(
                "[Azimuth Core] AutomationController.connect succeeded (ABI \(abi.version, privacy: .public))"
            )
            var connectedState = currentState
            connectedState.connection = .connected(
                device: transport.device.name,
                transport: transport.device.connection
            )
            connectedState.telemetry.firmware = abi.firmware
            connectedState.telemetry.operatingMode = Self.remoteControlMode
            inspectChanges(connectedCore, state: &connectedState)
            publish(connectedState)

            connectionStage = "initial screen refresh"
            azimuthRadioCoreLog.notice("[Azimuth Core] Initial screen refresh started")
            pauseScreenStream()
            defer { resumeScreenStream() }
            do {
                let frame = try await captureFresh(core: connectedCore, epoch: epoch)
                azimuthRadioCoreLog.notice(
                    "[Azimuth Core] Initial screen refresh succeeded (\(frame.width, privacy: .public)x\(frame.height, privacy: .public), \(frame.rgba8888.count, privacy: .public) RGBA bytes)"
                )
            } catch {
                azimuthRadioCoreLog.error(
                    "[Azimuth Core] Initial screen refresh failed type=\(azimuthRadioErrorIdentity(error), privacy: .public) detail=\(error.localizedDescription, privacy: .private)"
                )
                throw error
            }

            connectionStage = "ready-state publication"
            try requireEpoch(epoch)

            // Bind audio to the currently open USB enumeration while retaining
            // CAT `AE` as the authoritative radio identity.
            await refreshCurrentIFDSPUSBInputProof(
                core: connectedCore,
                epoch: epoch
            )

            var ready = currentState
            ready.capabilities = RadioCapabilities(
                screenStreaming: .available,
                frontPanelControl: .available,
                settingRead: .available,
                settingWrite: .unavailable(reason: Self.readSettingsFirst)
            )
            publish(ready)
            startScreenPolling(epoch: epoch)
            azimuthRadioCoreLog.notice("[Azimuth Radio] Connection ready")
        } catch {
            let detectedUSBMMDVM =
                (error as? RadioControllerError) == .usbMmdvmMode
            let detectedBluetoothMMDVM =
                (error as? RadioControllerError) == .bluetoothMmdvmMode
            azimuthRadioCoreLog.error(
                "[Azimuth Radio] Connection failed during \(connectionStage, privacy: .public) type=\(azimuthRadioErrorIdentity(error), privacy: .public) detail=\(error.localizedDescription, privacy: .private)"
            )
            if let establishedCore,
               epoch == sessionEpoch || core !== establishedCore {
                try? await establishedCore.close()
            }
            guard epoch == sessionEpoch else {
                throw CancellationError()
            }
            await transport.close()
            core = nil
            currentRadioSerialNumber = nil
            currentIFDSPUSBInputProof = nil
            settingSnapshotID = nil
            ifDSPModeState = .inactive
            usbMmdvmRecoveryPending = detectedUSBMMDVM
            if !detectedUSBMMDVM {
                usbMmdvmExpectedRadioSerialNumber = nil
            }
            bluetoothMmdvmUSBHandoffPending = detectedBluetoothMMDVM
            if detectedBluetoothMMDVM {
                bluetoothMmdvmUSBHandoffAvailable =
                    (try? await bluetoothMmdvmUSBSelector?
                        .hasSoleVerifiedUSBEndpoint()) == true
            } else {
                bluetoothMmdvmUSBHandoffAvailable = false
            }
            var failed = RadioWorkspaceState.disconnected
            failed.connection = .failed(message: Self.describe(error))
            publish(failed)
            publishAPRSUnavailable(Self.connectBeforeAPRS)
            if error is CancellationError || detectedUSBMMDVM || detectedBluetoothMMDVM {
                throw error
            }
            if let identityMismatch = error as? ExpectedCATRadioIdentityMismatch {
                throw identityMismatch
            }
            throw RadioControllerError.operationFailed(Self.describe(error))
        }
    }

    /// Switch a Bluetooth MMDVM connection to the sole exact USB-C endpoint.
    ///
    /// This path is non-destructive. It changes only the host-side transport
    /// selection, then runs the ordinary CAT model and serial qualification.
    func connectViaUSBFromBluetoothMMDVM() async throws {
        guard bluetoothMmdvmUSBHandoffPending,
              bluetoothMmdvmUSBHandoffAvailable,
              case .failed = currentState.connection,
              let bluetoothMmdvmUSBSelector else {
            throw RadioControllerError.capabilityUnavailable(
                "USB-C can take over only after the radio's D-STAR modem answered over Bluetooth, and only if exactly one TH-D75 is connected to this Mac by USB-C. Connect again."
            )
        }

        let authorizedEpoch = sessionEpoch
        await transport.close()
        do {
            try requireEpoch(authorizedEpoch)
            try await bluetoothMmdvmUSBSelector.selectSoleUSBForBluetoothMMDVM()
            try requireEpoch(authorizedEpoch)
            bluetoothMmdvmUSBHandoffPending = false
            bluetoothMmdvmUSBHandoffAvailable = false
            try await connect(expectedRadioSerialNumber: nil, gently: false)
        } catch {
            if error is CancellationError || disconnectInProgress {
                throw CancellationError()
            }
            guard sessionEpoch == authorizedEpoch else { throw error }
            bluetoothMmdvmUSBHandoffPending = true
            bluetoothMmdvmUSBHandoffAvailable =
                (try? await bluetoothMmdvmUSBSelector
                    .hasSoleVerifiedUSBEndpoint()) == true
            throw error
        }
    }

    /// Set Menu 985 to USB and Menu 650 to Reflector Terminal on the only
    /// TH-D75 on USB-C, and connect again to the Bluetooth address where the
    /// D-STAR modem answered.
    ///
    /// The modem tells no serial number, so the radio on USB-C can be another
    /// one. It is changed only if a radio with its serial number took commands
    /// at this Bluetooth address since the app started, or if the user has
    /// confirmed the number.
    func routeDVGatewayToUSBCAndReconnectBluetooth(
        confirmedRadioSerialNumber: String?
    ) async throws {
        guard bluetoothMmdvmUSBHandoffPending,
              bluetoothMmdvmUSBHandoffAvailable,
              case .failed = currentState.connection,
              let bluetoothMmdvmUSBSelector else {
            throw RadioControllerError.capabilityUnavailable(
                "Azimuth can route the gateway to USB-C only after the radio's D-STAR modem answered over Bluetooth, and only if exactly one TH-D75 is connected to this Mac by USB-C. Connect again."
            )
        }

        let bluetooth = transport.device
        let operation = Operation.gatewayChange
        try beginExclusive(operation)
        bluetoothMmdvmUSBHandoffPending = false
        bluetoothMmdvmUSBHandoffAvailable = false
        sessionEpoch &+= 1
        let epoch = sessionEpoch
        stopScreenPolling()
        stopAPRSPolling()
        captureSlot?.task.cancel()
        captureSlot = nil
        settingSnapshotID = nil
        core = nil
        currentRadioSerialNumber = nil
        currentIFDSPUSBInputProof = nil
        ifDSPModeState = .inactive
        publish(
            RadioWorkspaceState(
                connection: .connecting,
                capabilities: RadioCapabilities(
                    screenStreaming: .preparing,
                    frontPanelControl: .preparing,
                    settingRead: .preparing,
                    settingWrite: .preparing
                ),
                screenFrame: nil,
                telemetry: .unavailable,
                settingValues: [:],
                lastScreenError: nil
            )
        )
        publishAPRS(
            .unavailable(
                "Azimuth changes Menus 985 (DV Gateway interface) and 650 (DV Gateway) over USB-C, then connects over Bluetooth again."
            )
        )

        let radioSerialNumber: String
        var settingsMayHaveChanged = false
        var change: String?
        do {
            await transport.close()
            try requireEpoch(epoch)
            try await bluetoothMmdvmUSBSelector.selectSoleUSBForBluetoothMMDVM()
            try requireEpoch(epoch)

            try await transport.open()
            try requireEpoch(epoch)
            let answer = try await askRadio(gently: false)
            try requireEpoch(epoch)
            guard answer == .commands else {
                throw RadioControllerError.operationFailed(
                    "The radio takes no commands over USB-C either, so Azimuth changed neither Menu 985 nor Menu 650."
                )
            }
            let identity = try await checkLink { try await $0.identify() }
            try requireEpoch(epoch)
            try requireRadio(
                identity,
                answersOver: bluetooth,
                confirmedSerialNumber: confirmedRadioSerialNumber
            )
            radioSerialNumber = identity.serialNumber

            let outcome: DvGatewayUsbRoutingOutcome
            do {
                outcome = try await runGatewayRouting(onRadio: radioSerialNumber)
            } catch DvGatewayUsbRoutingError.Cancelled {
                throw CancellationError()
            } catch {
                settingsMayHaveChanged = Self.gatewayRoutingMayHaveChangedSettings(error)
                throw RadioControllerError.operationFailed(
                    Self.describeGatewayRouting(error, onRadio: radioSerialNumber)
                )
            }
            settingsMayHaveChanged = true
            change = Self.gatewayRoutingDescription(outcome, onRadio: radioSerialNumber)
            switch outcome {
            case .changedRadioRebooting:
                azimuthRadioCoreLog.notice(
                    "[Azimuth Radio] Menu 985 routed DV Gateway to USB-C; waiting for Bluetooth CAT after restart"
                )
            case .alreadyRouted:
                azimuthRadioCoreLog.notice(
                    "[Azimuth Radio] Menu 985 already routed DV Gateway to USB-C; proving Bluetooth CAT"
                )
            }
            try Task.checkCancellation()
            try requireEpoch(epoch)

            await transport.close()
            try requireEpoch(epoch)
            try await bluetoothMmdvmUSBSelector
                .selectOriginalBluetoothAfterUSBRouting(
                    expectedSerialNumber: radioSerialNumber
                )
            try requireEpoch(epoch)
            try await waitForBluetoothCATRecovery(
                epoch: epoch,
                expectedRadioSerialNumber: radioSerialNumber
            )
        } catch {
            let failure = Self.recoveryFailure(error, after: change)
            if epoch == sessionEpoch {
                await transport.close()
                if !settingsMayHaveChanged {
                    try? await bluetoothMmdvmUSBSelector.restoreOriginalBluetooth()
                    bluetoothMmdvmUSBHandoffPending = true
                    bluetoothMmdvmUSBHandoffAvailable =
                        (try? await bluetoothMmdvmUSBSelector
                            .hasSoleVerifiedUSBEndpoint()) == true
                }
                publishRecoveryFailure(failure)
            }
            endExclusive(operation)
            throw failure
        }

        endExclusive(operation)
        do {
            try await connect(
                expectedRadioSerialNumber: radioSerialNumber,
                gently: false
            )
        } catch {
            throw Self.recoveryFailure(error, after: change)
        }
    }

    /// Throw unless the radio on USB-C is the one whose D-STAR modem answered
    /// over `bluetooth`, as far as anything can tell, and Azimuth works with its
    /// firmware. If nothing tells which radio it is, the user has to confirm its
    /// serial number.
    private func requireRadio(
        _ radioOnUSB: RadioIdentity,
        answersOver bluetooth: AzimuthRadioDevice,
        confirmedSerialNumber: String?
    ) throws {
        let serialNumber = radioOnUSB.serialNumber
        guard radioOnUSB.bluetoothOn else {
            throw RadioControllerError.operationFailed(
                "Bluetooth is off (Menu 930) on the TH-D75 on USB-C, serial number \(serialNumber), so it is not the radio that answered over Bluetooth. Azimuth changed no setting. Connect the right radio by USB-C, then try again."
            )
        }
        let known = bluetoothRadioSerialNumbers[bluetooth.id]
        if let known, known != serialNumber {
            throw RadioControllerError.operationFailed(
                "Two radios are connected: the one on Bluetooth has serial number \(known), the one on USB-C \(serialNumber). Azimuth changed no setting. Connect radio \(known) by USB-C, then try again."
            )
        }
        if let firmware = radioOnUSB.unsupportedFirmware {
            throw RadioControllerError.operationFailed(
                "Radio \(serialNumber) on USB-C has firmware \(firmware.actual), and Azimuth works only with \(firmware.required). Azimuth changed no setting. If another radio answered over Bluetooth, connect that one by USB-C, then try again."
            )
        }
        guard known != nil || confirmedSerialNumber == serialNumber else {
            throw RadioControllerError.gatewayRoutingNeedsConfirmation(
                radioSerialNumber: serialNumber
            )
        }
    }

    /// Let the core change the menus of the radio on the open connection, which
    /// must have this serial number.
    private func runGatewayRouting(
        onRadio radioSerialNumber: String
    ) async throws -> DvGatewayUsbRoutingOutcome {
        let operation = try makeBluetoothMMDVMUSBRouting(
            coreTransport,
            radioSerialNumber
        )
        let routingID = nextBluetoothMMDVMRoutingID
        nextBluetoothMMDVMRoutingID &+= 1
        let task = Task { try await operation.run() }
        bluetoothMmdvmRoutingSlot = BluetoothMMDVMRoutingSlot(
            id: routingID,
            operation: operation,
            task: task
        )
        defer { clearBluetoothMMDVMRoutingSlot(id: routingID) }
        return try await withTaskCancellationHandler {
            try await task.value
        } onCancel: {
            operation.cancel()
        }
    }

    /// Inspect and, if needed, turn Menu 650 off over the currently approved
    /// Bluetooth CAT endpoint, then move control to the retained USB-C endpoint.
    ///
    /// The caller owns the explicit persistent-setting consent. Merely
    /// attempting IF-DSP never enters the persistent mutation lifecycle. A sole
    /// qualified USB endpoint is retained before the existing automation owner
    /// is closed. USB descriptor serials are not identity; the post-reboot CAT
    /// core must prove the same `AE` serial before USB control is published.
    func disableDVGatewayAndReconnectForIFDSP() async throws {
        guard automaticIFDSPDVGatewayRecoveryAvailable,
              let ifDSPUSBSelector,
              let closingCore = core,
              let approvedRadioSerialNumber = currentRadioSerialNumber else {
            throw RadioControllerError.capabilityUnavailable(
                "Azimuth can do this only while it is connected to the radio over Bluetooth, and while neither APRS nor IF-DSP runs. No setting was changed. Connect again, then start IF-DSP."
            )
        }

        try await retainUSBRadioForIFDSP(ifDSPUSBSelector)
        guard automaticIFDSPDVGatewayRecoveryAvailable,
              core === closingCore,
              currentRadioSerialNumber == approvedRadioSerialNumber else {
            await ifDSPUSBSelector.finishRetainedIFDSPUSBHandoff()
            throw CancellationError()
        }

        // Construct the typed actor command before relinquishing the healthy
        // connected state. A factory/validation failure performs no radio I/O,
        // so it must not orphan or tear down the authenticated CAT owner.
        let nativeOperation: any AzimuthDvGatewayCatDisableOperation
        do {
            nativeOperation = try makeConnectedCATDVGatewayDisable(
                closingCore,
                approvedRadioSerialNumber
            )
        } catch {
            await ifDSPUSBSelector.finishRetainedIFDSPUSBHandoff()
            throw RadioControllerError.operationFailed(Self.describe(error))
        }

        let operation = Operation.gatewayChange
        do {
            try beginExclusive(operation)
        } catch {
            await ifDSPUSBSelector.finishRetainedIFDSPUSBHandoff()
            throw error
        }
        ifDSPUSBHandoffGeneration &+= 1
        let handoffGeneration = ifDSPUSBHandoffGeneration
        sessionEpoch &+= 1
        let epoch = sessionEpoch
        stopScreenPolling()
        stopAPRSPolling()
        captureSlot?.task.cancel()
        captureSlot = nil
        settingSnapshotID = nil
        core = nil
        currentRadioSerialNumber = nil
        currentIFDSPUSBInputProof = nil
        ifDSPModeState = .inactive
        publish(
            RadioWorkspaceState(
                connection: .connecting,
                capabilities: RadioCapabilities(
                    screenStreaming: .preparing,
                    frontPanelControl: .preparing,
                    settingRead: .preparing,
                    settingWrite: .preparing
                ),
                screenFrame: nil,
                telemetry: .unavailable,
                settingValues: [:],
                lastScreenError: nil
            )
        )
        publishAPRS(
            .unavailable(Self.gatewayOffProgress)
        )

        var change: String?
        do {
            let disableID = nextConnectedCATDisableID
            nextConnectedCATDisableID &+= 1
            // This uncancelled worker owns both the approved operation and the
            // old actor's terminal shutdown. The operation may consume the
            // actor itself; in that case `close()` returns ControllerClosed,
            // which still proves there is no live receiver left on the byte
            // stream. Pre-dispatch failures instead close and join that actor
            // here before any Swift transport close or state publication.
            let disableTask = Task {
                do {
                    let result = try await nativeOperation.run()
                    _ = try? await closingCore.close()
                    return result
                } catch {
                    _ = try? await closingCore.close()
                    throw error
                }
            }
            connectedCatDisableSlot = ConnectedCATDisableSlot(
                id: disableID,
                operation: nativeOperation,
                task: disableTask
            )
            let result: DvGatewayCatDisableResult
            do {
                result = try await withTaskCancellationHandler {
                    try await disableTask.value
                } onCancel: {
                    nativeOperation.cancel()
                }
            } catch {
                clearConnectedCATDisableSlot(id: disableID)
                if case DvGatewayCatDisableError.Cancelled = error {
                    throw CancellationError()
                }
                throw error
            }
            clearConnectedCATDisableSlot(id: disableID)
            change = Self.gatewayOffDescription(result.outcome)
            try Self.requireSameRadio(
                result.radioSerialNumber,
                asBefore: approvedRadioSerialNumber
            )
            try Task.checkCancellation()
            try requireEpoch(epoch)

            await transport.close()
            try requireEpoch(epoch)
        } catch {
            if let disableSlot = connectedCatDisableSlot {
                disableSlot.operation.cancel()
                _ = try? await disableSlot.task.value
                clearConnectedCATDisableSlot(id: disableSlot.id)
            }
            let failure = Self.recoveryFailure(error, after: change)
            if epoch == sessionEpoch {
                await transport.close()
                publishRecoveryFailure(failure)
            }
            endExclusive(operation)
            await ifDSPUSBSelector.finishRetainedIFDSPUSBHandoff()
            throw failure
        }

        endExclusive(operation)
        do {
            try Task.checkCancellation()
            try await waitForRetainedUSBCAfterDVGatewayDisable(
                selector: ifDSPUSBSelector,
                handoffGeneration: handoffGeneration,
                expectedRadioSerialNumber: approvedRadioSerialNumber
            )
            await ifDSPUSBSelector.finishRetainedIFDSPUSBHandoff()
        } catch {
            if !(error is CancellationError) {
                await ifDSPUSBSelector.finishRetainedIFDSPUSBHandoff()
            }
            throw Self.recoveryFailure(error, after: change)
        }
    }

    func restoreCATFromUSBMMDVM() async throws {
        guard supportsAutomaticCATRecovery else {
            throw RadioControllerError.capabilityUnavailable(
                Self.gatewayOffNeedsMac
            )
        }
        guard usbMmdvmRecoveryPending,
              let expectedRadioSerialNumber = usbMmdvmExpectedRadioSerialNumber,
              case .failed = currentState.connection else {
            throw RadioControllerError.capabilityUnavailable(
                "Azimuth can turn DV Gateway off only after the radio's D-STAR modem answered over USB-C, and only if the USB port gives the radio's serial number. Connect again."
            )
        }

        // Bluetooth privacy consent belongs to Azimuth's foreground process,
        // not the short-lived sandboxed helper which performs the serial-
        // qualified recovery. Keep this before every state mutation so a
        // denial or cancelled prompt leaves the proved USB-MMDVM recovery
        // offer intact and never constructs or launches the helper operation.
        try await authorizeBluetoothRecovery()
        try Task.checkCancellation()
        guard usbMmdvmRecoveryPending,
              usbMmdvmExpectedRadioSerialNumber == expectedRadioSerialNumber,
              case .failed = currentState.connection else {
            throw CancellationError()
        }

        let operation = Operation.gatewayChange
        try beginExclusive(operation)
        usbMmdvmRecoveryPending = false
        usbMmdvmExpectedRadioSerialNumber = nil
        bluetoothMmdvmUSBHandoffPending = false
        bluetoothMmdvmUSBHandoffAvailable = false
        sessionEpoch &+= 1
        let epoch = sessionEpoch
        stopScreenPolling()
        stopAPRSPolling()
        captureSlot?.task.cancel()
        captureSlot = nil
        settingSnapshotID = nil
        core = nil
        currentRadioSerialNumber = nil
        currentIFDSPUSBInputProof = nil
        ifDSPModeState = .inactive
        publish(
            RadioWorkspaceState(
                connection: .connecting,
                capabilities: RadioCapabilities(
                    screenStreaming: .preparing,
                    frontPanelControl: .preparing,
                    settingRead: .preparing,
                    settingWrite: .preparing
                ),
                screenFrame: nil,
                telemetry: .unavailable,
                settingValues: [:],
                lastScreenError: nil
            )
        )
        publishAPRS(.unavailable(Self.gatewayOffProgress))
        var change: String?
        do {
            await transport.close()
            try requireEpoch(epoch)
            try Task.checkCancellation()
            azimuthRadioCoreLog.notice(
                "[Azimuth Radio] Opening alternate Bluetooth link for USB MMDVM recovery"
            )
            let recoveryID = nextUSBMMDVMRecoveryID
            nextUSBMMDVMRecoveryID &+= 1
            let qualifiedBluetoothAddress = try await sameRadioBluetoothSelector?
                .knownQualifiedBluetoothAddress(
                    expectedSerialNumber: expectedRadioSerialNumber
                )
            let recoveryOperation = try makeUSBMMDVMRecovery(
                expectedRadioSerialNumber,
                qualifiedBluetoothAddress
            )
            // The worker itself is never Swift-cancelled. Explicit native
            // cancellation lets Rust finish any in-flight radio operation and
            // cleanup before this task resolves.
            let recoveryTask = Task {
                try await recoveryOperation.run()
            }
            usbMmdvmRecoverySlot = USBMMDVMRecoverySlot(
                id: recoveryID,
                operation: recoveryOperation,
                task: recoveryTask
            )
            let outcome: DvGatewayRecoveryOutcome
            do {
                outcome = try await withTaskCancellationHandler {
                    try await recoveryTask.value
                } onCancel: {
                    recoveryOperation.cancel()
                }
            } catch {
                clearUSBMMDVMRecoverySlot(id: recoveryID)
                if case DvGatewayRecoveryError.Cancelled = error {
                    throw CancellationError()
                }
                if epoch != sessionEpoch,
                   !Self.isPostMutationRecoveryResult(error) {
                    throw CancellationError()
                }
                throw error
            }
            clearUSBMMDVMRecoverySlot(id: recoveryID)
            change = Self.gatewayOffDescription(outcome)
            switch outcome {
            case .changedRadioRebooting:
                azimuthRadioCoreLog.notice(
                    "[Azimuth Radio] Menu 650 changed to Off; waiting for USB CAT after restart"
                )
            case .alreadyOffCatReady:
                azimuthRadioCoreLog.notice(
                    "[Azimuth Radio] Menu 650 was already Off; waiting for USB to leave MMDVM mode"
                )
            }
            try Task.checkCancellation()
            try requireEpoch(epoch)
            try await waitForUSBCATRecovery(
                epoch: epoch,
                expectedRadioSerialNumber: expectedRadioSerialNumber
            )
            try Task.checkCancellation()
            try requireEpoch(epoch)
        } catch {
            let failure = Self.recoveryFailure(error, after: change)
            if epoch == sessionEpoch {
                await transport.close()
                publishRecoveryFailure(failure)
            }
            endExclusive(operation)
            throw failure
        }

        endExclusive(operation)
        do {
            try await connect(
                expectedRadioSerialNumber: expectedRadioSerialNumber,
                gently: false
            )
        } catch {
            throw Self.recoveryFailure(error, after: change)
        }
    }

    func connectViaBluetoothFromUSBMMDVM() async throws {
        guard usbMmdvmRecoveryPending,
              let expectedRadioSerialNumber = usbMmdvmExpectedRadioSerialNumber,
              case .failed = currentState.connection,
              let sameRadioBluetoothSelector else {
            throw RadioControllerError.capabilityUnavailable(
                "Bluetooth can take over only after the radio's D-STAR modem answered over USB-C, and only if the USB port gives the radio's serial number. Connect again."
            )
        }

        let authorizedEpoch = sessionEpoch
        await transport.close()
        do {
            try requireEpoch(authorizedEpoch)
            try await sameRadioBluetoothSelector.selectBluetoothForSameRadio(
                expectedSerialNumber: expectedRadioSerialNumber
            )
            try requireEpoch(authorizedEpoch)
            try await connect(
                expectedRadioSerialNumber: expectedRadioSerialNumber,
                gently: false
            )
        } catch {
            await transport.close()
            if error is CancellationError || disconnectInProgress {
                throw CancellationError()
            }
            let failedConnectionEpoch = authorizedEpoch &+ 1
            guard sessionEpoch == authorizedEpoch
                    || sessionEpoch == failedConnectionEpoch else {
                throw CancellationError()
            }
            try? await sameRadioBluetoothSelector.selectUSBForRecovery(
                expectedSerialNumber: expectedRadioSerialNumber
            )
            guard !disconnectInProgress,
                  sessionEpoch == authorizedEpoch
                    || sessionEpoch == failedConnectionEpoch else {
                throw CancellationError()
            }
            usbMmdvmRecoveryPending = true
            usbMmdvmExpectedRadioSerialNumber = expectedRadioSerialNumber
            throw error
        }
    }

    func disconnect() async {
        if let disconnection { return await disconnection.value }
        let task = Task {
            await endConnection()
            disconnection = nil
        }
        disconnection = task
        await task.value
    }

    @discardableResult
    func endEarly() -> Bool {
        guard let core = core ?? endingCore else { return false }
        azimuthRadioCoreLog.notice("[Azimuth Radio] No more time: transfers end early")
        core.endEarly()
        return true
    }

    private func endConnection() async {
        azimuthRadioCoreLog.notice("[Azimuth Radio] Disconnect started")
        dashboard?.stop()
        if let connectionLoss {
            // The connection is being closed already, and its message stays.
            _ = await connectionLoss.value
            await runningOperationEnds()
            return
        }
        sessionEpoch &+= 1
        ifDSPUSBHandoffGeneration &+= 1
        aprsRecoveryGeneration &+= 1
        pendingAPRSDVGatewayRecovery = nil
        currentRadioSerialNumber = nil
        currentIFDSPUSBInputProof = nil
        stopScreenPolling()
        stopAPRSPolling()
        captureSlot?.task.cancel()
        captureSlot = nil
        if let connectionSlot {
            connectionSlot.task.cancel()
            _ = try? await connectionSlot.task.value
            clearConnectionSlot(id: connectionSlot.id)
        }
        if let linkCheckSlot {
            linkCheckSlot.check.cancel()
            await linkCheckSlot.wait()
            clearLinkCheckSlot(id: linkCheckSlot.id)
        }
        if let closeSlot = connectedCatCoreCloseSlot {
            // The old automation actor remains the transport owner until this
            // uncancelled close completes. Do not publish disconnected or let
            // another owner open the byte stream while it is still closing.
            _ = try? await closeSlot.task.value
            clearConnectedCATCoreCloseSlot(id: closeSlot.id)
        }
        if let recoverySlot = usbMmdvmRecoverySlot {
            // Native cancel is synchronous, while the uncancelled worker owns
            // Rust cleanup. Do not publish disconnected until it returns.
            recoverySlot.operation.cancel()
            _ = try? await recoverySlot.task.value
            clearUSBMMDVMRecoverySlot(id: recoverySlot.id)
        }
        if let routingSlot = bluetoothMmdvmRoutingSlot {
            // As with Menu 650 recovery, native cancellation is synchronous
            // but the Rust worker retains cleanup ownership until completion.
            routingSlot.operation.cancel()
            _ = try? await routingSlot.task.value
            clearBluetoothMMDVMRoutingSlot(id: routingSlot.id)
        }
        if let disableSlot = connectedCatDisableSlot {
            // A late cancellation must not drop the MCP setter after its
            // mutation gate. The native worker retains cleanup ownership and
            // publishes its completed outcome before disconnect continues.
            disableSlot.operation.cancel()
            _ = try? await disableSlot.task.value
            clearConnectedCATDisableSlot(id: disableSlot.id)
        }
        if let recoverySlot = connectedCatAPRSRecoverySlot {
            // The current-actor APRS recovery owns its mutation result and
            // terminal actor shutdown until this uncancelled worker returns.
            recoverySlot.operation.cancel()
            _ = try? await recoverySlot.task.value
            clearConnectedCATAPRSRecoverySlot(id: recoverySlot.id)
        }
        screenPauseDepth = 0
        settingSnapshotID = nil
        consecutiveScreenFailures = 0
        let closingCore = core
        core = nil
        let left = await endSession(of: closingCore)
        await transport.close()
        await ifDSPUSBSelector?.finishRetainedIFDSPUSBHandoff()
        if exclusiveOperation != nil {
            await runningOperationEnds()
            // It can have opened the connection again meanwhile.
            await transport.close()
        }
        usbMmdvmRecoveryPending = false
        usbMmdvmExpectedRadioSerialNumber = nil
        bluetoothMmdvmUSBHandoffPending = false
        bluetoothMmdvmUSBHandoffAvailable = false
        ifDSPModeState = .inactive
        var ended = RadioWorkspaceState.disconnected
        if let left { ended.connection = .failed(message: left) }
        publish(ended)
        publishAPRSUnavailable(Self.connectBeforeAPRS)
        azimuthRadioCoreLog.notice("[Azimuth Radio] Disconnected")
    }

    /// Return when no operation runs.
    private func runningOperationEnds() async {
        while exclusiveOperation != nil {
            await withCheckedContinuation { operationEndWaiters.append($0) }
        }
    }

    /// Close a session of the core. The core finishes a change that has begun, ends
    /// a read of the radio's memory after a page, ends APRS and puts back what
    /// IF-DSP changed.
    ///
    /// Returns what the user has to know if something of this is left in the
    /// radio.
    private func endSession(
        of core: (any AutomationControllerProtocol)?
    ) async -> String? {
        guard let core else { return nil }
        endingCore = core
        defer { endingCore = nil }
        do {
            try await core.close()
            azimuthRadioCoreLog.info("[Azimuth Core] Controller closed")
            return nil
        } catch {
            azimuthRadioCoreLog.error(
                "[Azimuth Core] Close failed type=\(azimuthRadioErrorIdentity(error), privacy: .public) detail=\(error.localizedDescription, privacy: .private)"
            )
            switch error {
            case AutomationError.IfDspRestoration:
                return "\(Self.describe(error)) \(Self.lookAtIFDSPValues)"
            case AutomationError.AprsRestoration:
                return Self.describe(error)
            default:
                return nil
            }
        }
    }

    func refreshScreen() async throws {
        azimuthRadioCoreLog.notice("[Azimuth Core] Screen refresh started")
        let context: ConnectedContext
        do {
            context = try beginConnectedOperation(.screenRefresh)
        } catch {
            azimuthRadioCoreLog.error(
                "[Azimuth Core] Screen refresh failed to start type=\(azimuthRadioErrorIdentity(error), privacy: .public) detail=\(error.localizedDescription, privacy: .private)"
            )
            throw error
        }
        defer { endConnectedOperation(.screenRefresh) }
        await settleCapture()
        do {
            let frame = try await captureFresh(core: context.core, epoch: context.epoch)
            await refreshCurrentIFDSPUSBInputProof(
                core: context.core,
                epoch: context.epoch
            )
            azimuthRadioCoreLog.notice(
                "[Azimuth Core] Screen refresh succeeded (\(frame.width, privacy: .public)x\(frame.height, privacy: .public), \(frame.rgba8888.count, privacy: .public) RGBA bytes)"
            )
        } catch {
            azimuthRadioCoreLog.error(
                "[Azimuth Core] Screen refresh failed type=\(azimuthRadioErrorIdentity(error), privacy: .public) detail=\(error.localizedDescription, privacy: .private)"
            )
            try requireEpoch(context.epoch)
            await handleScreenFailure(error, epoch: context.epoch)
            throw RadioControllerError.operationFailed(Self.describe(error))
        }
    }

    func refreshSettings() async throws {
        azimuthRadioCoreLog.notice("[Azimuth Core] Settings refresh started")
        let context: ConnectedContext
        do {
            context = try beginConnectedOperation(.settingsRefresh)
        } catch {
            azimuthRadioCoreLog.error(
                "[Azimuth Core] Settings refresh failed to start type=\(azimuthRadioErrorIdentity(error), privacy: .public) detail=\(error.localizedDescription, privacy: .private)"
            )
            throw error
        }
        defer { endConnectedOperation(.settingsRefresh) }
        await settleCapture()
        settingSnapshotID = nil
        setSettingCapabilities(.preparing, .preparing)

        do {
            let read = try await context.core.readSettingValues(settingIds: nil)
            try requireEpoch(context.epoch)
            try installSettings(read)
            setSettingCapabilities(.available, .available)
            await recaptureAfterOperation(core: context.core, epoch: context.epoch)
            await refreshCurrentIFDSPUSBInputProof(
                core: context.core,
                epoch: context.epoch
            )
            azimuthRadioCoreLog.notice(
                "[Azimuth Core] Settings refresh succeeded (\(read.values.count, privacy: .public) values)"
            )
        } catch {
            azimuthRadioCoreLog.error(
                "[Azimuth Core] Settings refresh failed type=\(azimuthRadioErrorIdentity(error), privacy: .public) detail=\(error.localizedDescription, privacy: .private)"
            )
            try requireEpoch(context.epoch)
            if transport.device.connectionKind == .usb {
                currentIFDSPUSBInputProof = nil
            }
            setSettingCapabilities(
                .unavailable(reason: Self.describe(error)),
                .unavailable(reason: Self.readSettingsFirst)
            )
            throw await failure(of: error, in: context)
        }
    }

    private func inspectChanges(_ controller: any AutomationControllerProtocol, state: inout RadioWorkspaceState) {
        do {
            state.pendingChanges = try controller.pendingChanges().map(RadioPendingChange.init)
            state.recoveryError = nil
        } catch {
            state.pendingChanges = []
            state.recoveryError = Self.describe(error)
        }
    }

    private func refreshChanges(_ context: ConnectedContext) {
        guard context.epoch == sessionEpoch, currentState.connection.isConnected else { return }
        var state = currentState
        inspectChanges(context.core, state: &state)
        publish(state)
    }

    func resolve(_ change: RadioPendingChange, decision: RadioChangeDecision) async throws -> String {
        let context = try beginConnectedOperation(.changeRecovery)
        defer {
            refreshChanges(context)
            endConnectedOperation(.changeRecovery)
        }
        await settleCapture()
        try requireConnection(context)
        guard change.serial == currentRadioSerialNumber, currentState.pendingChanges.contains(change) else {
            throw RadioControllerError.operationFailed("The recovery record changed. Review it again.")
        }
        if decision == .restore {
            guard change.ready else {
                throw RadioControllerError.capabilityUnavailable("Nothing was written for this change, so there is nothing to restore. Choose Keep current settings to remove the recovery record.")
            }
            if change.kind == .tuning && !change.pages.isEmpty && transport.device.connectionKind != .usb {
                throw RadioControllerError.capabilityUnavailable("Connect over USB to restore Band B at 223 MHz.")
            }
            invalidateSettingsSnapshot()
            currentIFDSPUSBInputProof = nil
        }
        let result: ChangeResult
        do {
            result = try await context.core.resolveChange(
                change: change.ticket, decision: decision == .restore ? .restore : .keep
            )
        } catch {
            throw await failure(of: error, in: context) { state in
                switch change.kind {
                case .memories: state.memories = nil
                case .settings: break
                case .tuning: state.vfo = nil
                }
            }
        }
        // The radio has done it, even if the connection has ended meanwhile.
        if context.epoch == sessionEpoch {
            var state = currentState
            switch (change.kind, decision) {
            case (.memories, .keep):
                state.memories = try? state.memories?.withoutRollback()
            case (.memories, .restore):
                state.memories = nil
            case (.settings, _):
                break
            case (.tuning, _):
                state.vfo = nil
            }
            publish(state)
            if decision == .restore {
                await recaptureAfterOperation(core: context.core, epoch: context.epoch)
                await refreshCurrentIFDSPUSBInputProof(core: context.core, epoch: context.epoch)
            }
        }
        switch result {
        case .kept: return "Kept the current settings and removed the recovery record."
        case .unchanged: return "The original settings were already in place."
        case .restored: return "The radio has its original settings again."
        }
    }

    func programMemories(_ review: RadioMemoryReview?) async throws {
        let context = try beginConnectedOperation(.memoryTransfer)
        defer {
            refreshChanges(context)
            endConnectedOperation(.memoryTransfer)
        }
        await settleCapture()
        try requireConnection(context)
        if let review, currentState.memories?.id != review.snapshotID {
            throw RadioControllerError.capabilityUnavailable("This review does not belong to the memories that Azimuth read last. Nothing was written. Read the memories, then review the changes again.")
        }
        invalidateSettingsSnapshot()
        currentIFDSPUSBInputProof = nil
        let book: MemoryBook
        do {
            book = try await context.core.programMemories(preview: review?.plan)
        } catch AutomationError.EndedEarly where review == nil {
            throw RadioControllerError.operationFailed(Self.endedWhileReading)
        } catch {
            throw await failure(of: error, in: context) { $0.memories = nil }
        }
        guard context.epoch == sessionEpoch else {
            // What was written is in the radio. What was read is of no use.
            guard review != nil else {
                throw RadioControllerError.operationFailed(Self.endedWhileReading)
            }
            return
        }
        let snapshot = Result { try RadioMemorySnapshot(book: book) }
        var state = currentState
        state.memories = try? snapshot.get()
        publish(state)
        await recaptureAfterOperation(core: context.core, epoch: context.epoch)
        await refreshCurrentIFDSPUSBInputProof(core: context.core, epoch: context.epoch)
        if case .failure(let error) = snapshot {
            let reason = Self.sentence(Self.describe(error))
            throw RadioControllerError.operationFailed(
                review == nil
                    ? "Azimuth cannot show the memories: \(reason)"
                    : "The radio has the new memories, but Azimuth cannot show them: \(reason) Read the memories again."
            )
        }
    }

    func monitorDashboard(
        onUpdate: @escaping @MainActor @Sendable (RadioDashboardReading) -> Void
    ) async throws {
        let context = try beginConnectedOperation(.dashboard)
        defer { endConnectedOperation(.dashboard) }
        await settleCapture()
        try requireEpoch(context.epoch)
        try Task.checkCancellation()
        let session = makeDashboard()
        dashboard = session
        // This task only reads the last local snapshot. Rust owns both
        // the pushed observations and the slower CAT status refresh.
        let updates = Task { @MainActor [weak self] in
            var previous: DashboardSnapshot?
            var lastPosition: DashboardPosition?
            while !Task.isCancelled, self?.sessionEpoch == context.epoch {
                let sampled = ContinuousClock.now
                let fix = session.position()
                if let reading = session.snapshot(), reading != previous || lastPosition != fix {
                    previous = reading
                    lastPosition = fix
                    let position = fix.flatMap { RadioPosition($0, sampledAt: sampled) }
                    onUpdate(RadioDashboardReading(reading, position: position))
                }
                do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
            }
        }
        defer {
            updates.cancel()
            if dashboard === session { dashboard = nil }
        }
        // Cancellation requests a stop. Keep the foreign call alive until
        // the actor has restored auto information and qualified automation.
        let worker = Task { try await context.core.monitorDashboard(session: session) }
        do {
            try await withTaskCancellationHandler {
                try await worker.value
            } onCancel: {
                session.stop()
            }
            updates.cancel()
            try requireEpoch(context.epoch)
            if !Task.isCancelled {
                await recaptureAfterOperation(core: context.core, epoch: context.epoch)
            }
        } catch {
            updates.cancel()
            try requireEpoch(context.epoch)
            if case AutomationError.Dashboard = error, Task.isCancelled, session.snapshot() == nil {
                return
            }
            throw await failure(of: error, in: context)
        }
    }

    func performVFO(_ request: RadioVFORequest) async throws {
        let context = try beginConnectedOperation(.vfoRequest)
        defer {
            refreshChanges(context)
            endConnectedOperation(.vfoRequest)
        }
        await settleCapture()
        if request == .read { try requireEpoch(context.epoch) }
        try requireConnection(context)

        if request != .read {
            guard let reading = currentState.vfo else {
                throw RadioControllerError.capabilityUnavailable("Read the VFO before tuning.")
            }
            switch request {
            case .tuneUSB223 where !reading.selected.needsUSB223:
                throw RadioControllerError.capabilityUnavailable("Read Band B at 223 MHz first.")
            case .restoreUSB223 where reading.restore?.needsUSB223 != true || !reading.selected.needsUSB223:
                throw RadioControllerError.capabilityUnavailable("Read the tuned Band B frequency first.")
            case .tune(let band, _) where band != reading.selected.band:
                throw RadioControllerError.capabilityUnavailable("Read the selected band again.")
            case .restore where reading.restore?.band != reading.selected.band:
                throw RadioControllerError.capabilityUnavailable("Read the band with the saved frequency.")
            default:
                break
            }
            if request.requiresProgramming {
                guard transport.device.connectionKind == .usb else {
                    throw RadioControllerError.capabilityUnavailable("Connect over USB to tune Band B at 223 MHz.")
                }
                currentIFDSPUSBInputProof = nil
            }
            invalidateSettingsSnapshot()
        }
        let report: VfoReport
        do {
            report = try await context.core.vfo(action: request.coreAction)
        } catch {
            if request == .read { try requireEpoch(context.epoch) }
            throw await failure(of: error, in: context) { $0.vfo = nil }
        }
        // The radio is tuned, even if the connection has ended meanwhile.
        guard context.epoch == sessionEpoch else { return }
        var state = currentState
        state.vfo = RadioVFOReading(report)
        publish(state)
        await recaptureAfterOperation(core: context.core, epoch: context.epoch)
        if request.requiresProgramming {
            await refreshCurrentIFDSPUSBInputProof(core: context.core, epoch: context.epoch)
        }
    }

    func press(_ key: RadioFrontPanelKey) async throws {
        let context = try beginConnectedOperation(.keyPress)
        defer { endConnectedOperation(.keyPress) }
        await settleCapture()

        do {
            // Always capture after the stream has fully stopped. A previously
            // displayed frame is never trusted as a lease for new input.
            let screen = try await captureFresh(core: context.core, epoch: context.epoch)
            let result = try await context.core.guardedTap(
                leaseId: screen.leaseId,
                key: Self.coreKey(key)
            )
            if context.epoch == sessionEpoch { try installScreen(result.screen) }
            switch result.disposition {
            case .dispatched, .dispatchedAfterDeadline:
                if context.epoch == sessionEpoch { invalidateSettingsSnapshot() }
                return
            case .contextChanged:
                throw RadioControllerError.operationFailed(Self.screenChangedBeforeKey)
            }
        } catch let error as RadioControllerError {
            throw error
        } catch AutomationError.ControllerClosed where context.epoch != sessionEpoch {
            throw CancellationError()
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            await handleScreenFailure(error, epoch: context.epoch)
            throw RadioControllerError.operationFailed(Self.describe(error))
        }
    }

    func applySettings(
        _ changes: [ValidatedRadioSettingChange],
        progress: @escaping @MainActor @Sendable (RadioSettingApplyProgress) -> Void
    ) async throws -> RadioSettingApplyReport {
        guard !changes.isEmpty else {
            throw RadioControllerError.operationFailed("There is no setting to change.")
        }
        let context = try beginConnectedOperation(.settingChanges)
        defer {
            refreshChanges(context)
            endConnectedOperation(.settingChanges)
        }
        await settleCapture()
        try requireConnection(context)

        guard !currentState.pendingChanges.contains(where: { $0.kind == .settings }) else {
            throw RadioControllerError.capabilityUnavailable(Self.settingsChangeUndecided)
        }
        guard let snapshotID = settingSnapshotID else {
            throw RadioControllerError.capabilityUnavailable(Self.settingsOutOfDate)
        }
        guard Set(changes.map(\.settingID)).count == changes.count else {
            throw RadioControllerError.operationFailed(
                "The list of changes names a setting twice. No setting was changed."
            )
        }

        let coreChanges = try changes.map { change -> SettingChange in
            guard let record = schema.recordsByID[change.settingID] else {
                throw RadioControllerError.operationFailed(
                    "Azimuth does not know the setting \(change.settingID). No setting was changed."
                )
            }
            guard let reviewed = change.previousValue,
                  currentState.settingValues[change.settingID] == reviewed else {
                throw RadioControllerError.operationFailed(
                    Self.otherValueThanShown(change.settingID)
                )
            }
            return SettingChange(
                settingId: change.settingID,
                snapshotId: snapshotID,
                expectedValue: try AzimuthCoreSettingValueBridge.coreValue(reviewed, record: record),
                desiredValue: try AzimuthCoreSettingValueBridge.coreValue(change.targetValue, record: record)
            )
        }
        let validation = validateSettingChanges(changes: coreChanges)
        guard validation.accepted else {
            throw RadioControllerError.operationFailed(
                Self.changesNotAllowed(validation.batchError ?? "they do not fit together")
            )
        }

        progress(
            RadioSettingApplyProgress(
                completedCount: 0,
                totalCount: changes.count,
                currentSettingID: changes.first?.settingID
            )
        )
        setSettingCapabilities(.available, .preparing)
        let coreReport: SettingApplyReport?
        do {
            // The core compares all values of the list with the radio before
            // it writes the first one.
            coreReport = try await context.core.applySettingChanges(changes: coreChanges)
        } catch {
            let described = await failure(of: error, in: context)
            await refreshAfterFailedApply(core: context.core, epoch: context.epoch)
            if case AutomationError.EndedEarly(let changedPages) = error, !changedPages.isEmpty {
                return RadioSettingApplyReport(
                    results: settingResults(of: changes, changedPages: changedPages)
                )
            }
            guard Self.settingsWereWritten(error) else { throw described }
            coreReport = nil
        }
        // From here on the radio has the new values, also if the connection has
        // ended meanwhile.
        let results = settingResults(of: changes, in: coreReport)
        progress(
            RadioSettingApplyProgress(
                completedCount: changes.count,
                totalCount: changes.count,
                currentSettingID: nil
            )
        )
        if let coreReport, context.epoch == sessionEpoch {
            do {
                try installSettings(coreReport.refreshedValues)
                setSettingCapabilities(.available, .available)
            } catch {
                settingSnapshotID = nil
                setSettingCapabilities(
                    .unavailable(reason: Self.describe(error)),
                    .unavailable(reason: Self.readSettingsAgain)
                )
            }
            await recaptureAfterOperation(core: context.core, epoch: context.epoch)
            await refreshCurrentIFDSPUSBInputProof(
                core: context.core,
                epoch: context.epoch
            )
        }
        return RadioSettingApplyReport(results: results)
    }

    /// What became of each change. Without a report of the core, all were
    /// written and read back, but not read again.
    private func settingResults(
        of changes: [ValidatedRadioSettingChange],
        in coreReport: SettingApplyReport?
    ) -> [RadioSettingApplyResult] {
        changes.map { change in
            var value: ProposedSettingValue? = change.targetValue
            if let coreReport {
                let reported = coreReport.changes.first { $0.settingId == change.settingID }
                value = nil
                if let reported, let record = schema.recordsByID[change.settingID] {
                    value = try? AzimuthCoreSettingValueBridge.productValue(
                        reported.value,
                        record: record
                    )
                }
            }
            let outcome: RadioSettingApplyResult.Outcome
            if value == change.targetValue {
                outcome = .applied
            } else if value == nil {
                outcome = .failed(reason: Self.settingUnknown)
            } else {
                outcome = .failed(reason: "The radio has another value after the change. Look at the setting, then try again.")
            }
            return Self.result(of: change, outcome)
        }
    }

    /// What became of each change if the core ended early, after it had written
    /// these pages of the radio's memory.
    private func settingResults(
        of changes: [ValidatedRadioSettingChange],
        changedPages: [UInt16]
    ) -> [RadioSettingApplyResult] {
        changes.map { change in
            let pages = Set(schema.recordsByID[change.settingID]?.pages() ?? [])
            let outcome: RadioSettingApplyResult.Outcome
            switch pages.intersection(changedPages).count {
            case 0:
                outcome = .failed(reason: "\(Self.changeEndedEarly). This setting has its old value. When the radio is connected again, open Change recovery in Radio, then try again.")
            case pages.count:
                outcome = .applied
            default:
                outcome = .failed(reason: Self.settingUnknown)
            }
            return Self.result(of: change, outcome)
        }
    }

    private static func result(
        of change: ValidatedRadioSettingChange,
        _ outcome: RadioSettingApplyResult.Outcome
    ) -> RadioSettingApplyResult {
        RadioSettingApplyResult(
            settingID: change.settingID,
            previousValue: change.previousValue,
            targetValue: change.targetValue,
            outcome: outcome
        )
    }

    /// Whether a failed change of settings has written all new values, and only
    /// what comes after it failed.
    private static func settingsWereWritten(_ error: Error) -> Bool {
        switch error {
        case AutomationError.AutomationRestoration(_, let completed, _): completed
        case AutomationError.SettingsApply(let phase, _, _, _):
            phase == .liveRefresh || phase == .liveDecode
        default: false
        }
    }

    // MARK: - USB IF-DSP radio ownership

    /// Retain the sole attached USB-C endpoint and surface the explicit
    /// Menu 650 inspection/change consent while the authenticated Bluetooth
    /// CAT actor and its exact transport remain untouched.
    ///
    /// A Bluetooth-started IF-DSP session must ultimately own USB CAT/audio.
    /// Inspecting Menu 650 requires MCP. Its `E` exit resets CAT and USB and
    /// takes roughly five seconds to reconnect even when no setting write is
    /// needed; a changed value uses the detached reboot path. Therefore the
    /// inspection and transport handoff belong after explicit consent rather
    /// than behind a speculative USB probe.
    private func handoffBluetoothCATToUSBForIFDSPIfNeeded() async throws {
        guard currentState.connection.isConnected,
              transport.device.connectionKind == .bluetooth,
              currentIFDSPUSBInputProof == nil else { return }
        guard supportsAutomaticCATRecovery,
              let ifDSPUSBSelector,
              let approvedCore = core,
              let approvedRadioSerialNumber = currentRadioSerialNumber else {
            throw RadioControllerError.capabilityUnavailable(
                "IF-DSP needs the radio on USB-C. Connect it to this Mac by USB-C, choose that connection, then start IF-DSP again."
            )
        }

        try await retainUSBRadioForIFDSP(ifDSPUSBSelector)
        guard core === approvedCore,
              currentRadioSerialNumber == approvedRadioSerialNumber,
              currentState.connection.isConnected,
              transport.device.connectionKind == .bluetooth else {
            await ifDSPUSBSelector.finishRetainedIFDSPUSBHandoff()
            throw CancellationError()
        }
        throw RadioControllerError.ifDspDVGatewayRecoveryRequired
    }

    /// Remember the one TH-D75 on USB-C, to which IF-DSP moves. Throw if there
    /// is none or more than one.
    private func retainUSBRadioForIFDSP(
        _ selector: any AzimuthIFDSPUSBSelecting
    ) async throws {
        let found: Bool
        do {
            found = try await selector.retainSoleIFDSPUSBEndpoint()
        } catch {
            throw RadioControllerError.operationFailed(
                "Azimuth could not look for the radio on USB-C: \(Self.sentence(Self.describe(error))) No setting was changed. Connect the radio to this Mac by USB-C, then start IF-DSP again."
            )
        }
        do {
            try Task.checkCancellation()
        } catch {
            await selector.finishRetainedIFDSPUSBHandoff()
            throw error
        }
        guard found else {
            throw RadioControllerError.capabilityUnavailable(
                "IF-DSP needs the radio on USB-C, and exactly one TH-D75 there. No setting was changed. Connect only this radio to this Mac by USB-C, then start IF-DSP again."
            )
        }
    }

    @discardableResult
    func prepareIFDSPMode() async throws -> IFDSPRadioModeStatus {
        guard !ifDSPModeState.reservesRadioState else {
            throw RadioControllerError.capabilityUnavailable(Self.ifDSPRuns)
        }
        guard !currentAPRSState.status.phase.ownsSerialLink else {
            throw RadioControllerError.capabilityUnavailable(Self.aprsRuns)
        }
        try await handoffBluetoothCATToUSBForIFDSPIfNeeded()

        let operation = Operation.ifDSPStart
        try beginExclusive(operation)
        guard currentState.connection.isConnected,
              transport.device.connectionKind == .usb,
              currentIFDSPUSBInputProof != nil,
              let core else {
            endExclusive(operation)
            throw RadioControllerError.capabilityUnavailable(
                "IF-DSP needs the radio on USB-C, with its USB audio input. Disconnect the USB-C cable and connect it again. Then connect to the radio over USB-C and start IF-DSP."
            )
        }
        defer { endExclusive(operation) }
        let epoch = sessionEpoch
        stopScreenPolling()
        pauseScreenStream()
        await settleCapture()
        try requireEpoch(epoch)
        settingSnapshotID = nil
        ifDSPModeState = .preparing
        publishCATUnavailable(
            mode: "Starting IF-DSP",
            reason: Self.radioInUse(by: "IF-DSP")
        )

        do {
            let coreStatus = try await core.prepareIfDsp()
            if Task.isCancelled { throw CancellationError() }
            try requireEpoch(epoch)
            let status = try Self.activeIFDSPStatus(coreStatus)
            await refreshCurrentIFDSPUSBInputProof(core: core, epoch: epoch)
            try requireEpoch(epoch)
            ifDSPModeState = .active(status)
            publishCATUnavailable(
                mode: "IF-DSP",
                reason: Self.radioInUse(by: "IF-DSP")
            )
            return status
        } catch {
            throw await endFailedIFDSP(
                after: error,
                lost: "IF-DSP did not start, because the connection to the radio failed.",
                core: core,
                epoch: epoch
            )
        }
    }

    @discardableResult
    func retuneIFDSP(to frequencyHz: UInt32) async throws -> IFDSPRadioModeStatus {
        guard case .active(let previous) = ifDSPModeState else {
            throw RadioControllerError.capabilityUnavailable(Self.ifDSPDoesNotRun)
        }
        let operation = Operation.ifDSPTuning
        try beginExclusive(operation)
        guard currentState.connection.isConnected, let core else {
            endExclusive(operation)
            throw RadioControllerError.capabilityUnavailable(
                "The connection to the radio has ended, so Band B was not tuned. Connect again, then start IF-DSP."
            )
        }
        defer { endExclusive(operation) }
        let epoch = sessionEpoch
        ifDSPModeState = .tuning(
            previous: previous,
            requestedFrequencyHz: frequencyHz
        )

        do {
            let coreStatus = try await core.retuneIfDsp(frequencyHz: frequencyHz)
            if Task.isCancelled { throw CancellationError() }
            try requireEpoch(epoch)
            let status = try Self.activeIFDSPStatus(coreStatus)
            ifDSPModeState = .active(status)
            return status
        } catch {
            throw await endFailedIFDSP(
                after: error,
                lost: "IF-DSP has ended, because the connection to the radio failed.",
                core: core,
                epoch: epoch
            )
        }
    }

    func restoreIFDSPMode() async throws {
        if let connectionLoss {
            // The core puts the settings back while it closes the session.
            throw RadioControllerError.operationFailed(await connectionLoss.value)
        }
        guard ifDSPModeState.reservesRadioState else {
            ifDSPModeState = .inactive
            return
        }
        let operation = Operation.ifDSPEnd
        try beginExclusive(operation)
        guard currentState.connection.isConnected, let core else {
            endExclusive(operation)
            throw RadioControllerError.capabilityUnavailable(Self.notConnected)
        }
        defer { endExclusive(operation) }
        let epoch = sessionEpoch
        ifDSPModeState = .restoring(ifDSPModeState.activeStatus)
        publishCATUnavailable(
            mode: "Ending IF-DSP",
            reason: "IF-DSP is ending, and Azimuth puts the settings of the radio back."
        )

        do {
            let status = try await core.restoreIfDsp()
            guard status.phase == .inactive else {
                throw RadioControllerError.operationFailed(
                    "Azimuth does not know whether the radio has all its settings again."
                )
            }
        } catch {
            try requireEpoch(epoch)
            let outcome = await ifDSPOutcome(core: core, after: error)
            try requireEpoch(epoch)
            switch outcome {
            case .restored:
                break
            case .restorationPending:
                ifDSPModeState = .failed(
                    message: Self.describe(error),
                    restorationPending: true
                )
                if error is CancellationError { throw error }
                throw RadioControllerError.operationFailed(Self.describe(error))
            case .connectionEnded:
                throw RadioControllerError.operationFailed(
                    await transitionToLostConnection(
                        message: "The connection to the radio failed when IF-DSP ended.",
                        ifNothingIsLeft: Self.ifDSPValuesRestored,
                        epoch: epoch
                    )
                )
            }
        }
        try requireEpoch(epoch)
        ifDSPModeState = .inactive
        resumeScreenStream()
        try await restoreCATWorkspace(core: core, epoch: epoch)
    }

    private enum IFDSPOutcome {
        /// The radio has its own settings again.
        case restored
        /// Some are not put back. `restoreIfDsp()` can try again.
        case restorationPending
        /// The core has ended the session. Its `close()` tells what is left.
        case connectionEnded
    }

    /// What is left of IF-DSP in the radio after a call of the core failed.
    ///
    /// The core goes on with a call whose Swift task was cancelled. It answers the
    /// question for the status after that.
    private func ifDSPOutcome(
        core: any AutomationControllerProtocol,
        after error: Error
    ) async -> IFDSPOutcome {
        do {
            var status = try await core.ifDspStatus()
            if error is CancellationError, status.phase != .inactive {
                _ = try? await core.restoreIfDsp()
                status = try await core.ifDspStatus()
            }
            return status.phase == .inactive ? .restored : .restorationPending
        } catch {
            return .connectionEnded
        }
    }

    /// Show what a failed start or a failed tuning has left of IF-DSP, and return
    /// the error for the user. `lost` says what happened if the connection has
    /// ended.
    private func endFailedIFDSP(
        after error: Error,
        lost: String,
        core: any AutomationControllerProtocol,
        epoch: UInt64
    ) async -> Error {
        // Whoever ends the connection tells what became of IF-DSP.
        guard epoch == sessionEpoch else { return CancellationError() }
        let outcome = await ifDSPOutcome(core: core, after: error)
        guard epoch == sessionEpoch else { return CancellationError() }
        let failure = Self.ifDSPPresentationError(error)
        switch outcome {
        case .restored:
            ifDSPModeState = error is CancellationError
                ? .inactive
                : .failed(message: failure.localizedDescription, restorationPending: false)
            try? await restoreCATWorkspace(core: core, epoch: epoch)
            resumeScreenStream()
        case .restorationPending:
            ifDSPModeState = .failed(
                message: failure.localizedDescription,
                restorationPending: true
            )
        case .connectionEnded:
            return RadioControllerError.operationFailed(
                await transitionToLostConnection(
                    message: lost,
                    ifNothingIsLeft: Self.ifDSPValuesRestored,
                    epoch: epoch
                )
            )
        }
        return error is CancellationError ? error : failure
    }

    // MARK: - APRS KISS operations

    func startAPRS(_ configuration: APRSSessionConfiguration) async throws {
        pendingAPRSDVGatewayRecovery = nil
        try await startAPRS(configuration, afterRecovery: nil)
    }

    /// Start APRS with menus that the settings of this session have, or, once,
    /// with menus that a recovery has read. Only the first way offers a
    /// recovery if the radio refuses KISS.
    private func startAPRS(
        _ configuration: APRSSessionConfiguration,
        afterRecovery recovery: (
            proof: APRSDVGatewayRecoveryProof,
            dataBand: TncDataBand
        )?
    ) async throws {
        let context = try beginAPRSOperation(.aprsStart)
        defer { endConnectedOperation(.aprsStart) }
        guard !currentAPRSState.status.phase.ownsSerialLink else {
            throw RadioControllerError.capabilityUnavailable(Self.aprsRuns)
        }

        let kissInterfaceRawValue: UInt8
        let startAuthority: AprsStartAuthority
        if let recovery {
            guard recovery.proof.configuration == configuration,
                  recovery.proof.device == transport.device,
                  currentRadioSerialNumber == recovery.proof.radioSerialNumber,
                  context.core.abi().radioSerialNumber
                    == recovery.proof.radioSerialNumber,
                  recovery.proof.kissInterfaceRawValue
                    == Self.kissInterfaceRawValue(for: transport.device) else {
                throw Self.otherConnectionChosen
            }
            kissInterfaceRawValue = recovery.proof.kissInterfaceRawValue
            startAuthority = .currentModeRecovery(
                expectedRadioSerialNumber: recovery.proof.radioSerialNumber,
                expectedDataBand: recovery.dataBand
            )
        } else {
            let settingsAuthority = try requireAPRSSettingsSnapshotAuthority()
            kissInterfaceRawValue = settingsAuthority.kissInterfaceRawValue
            startAuthority = .settingsSnapshot(
                snapshotId: settingsAuthority.snapshotID,
                expectedKissInterface: try AprsKissInterface(rawStorageValue: settingsAuthority.kissInterfaceRawValue)
            )
        }
        guard let radioSerialNumber = currentRadioSerialNumber,
              !radioSerialNumber.isEmpty,
              context.core.abi().radioSerialNumber == radioSerialNumber else {
            throw RadioControllerError.capabilityUnavailable(
                "Azimuth does not know the serial number of the connected radio. Connect again, then start APRS."
            )
        }
        let candidateRecoveryProof = APRSDVGatewayRecoveryProof(
            configuration: configuration,
            kissInterfaceRawValue: kissInterfaceRawValue,
            radioSerialNumber: radioSerialNumber,
            device: transport.device,
            sessionEpoch: context.epoch
        )

        stopScreenPolling()
        stopAPRSPolling()
        await settleCapture()
        try requireEpoch(context.epoch)
        invalidateSettingsSnapshot()
        var starting = currentAPRSState
        starting.status.phase = .starting
        starting.status.startedAt = Date()
        starting.status.configuration = configuration
        starting.status.lastError = nil
        publishAPRS(starting)
        publishCATUnavailable(
            mode: "Starting APRS",
            reason: Self.radioInUse(by: "APRS")
        )

        do {
            _ = try await context.core.startAprs(
                config: AzimuthCoreAPRSAdapter.coreConfiguration(configuration),
                authority: startAuthority
            )
            try requireEpoch(context.epoch)
            installAPRSSnapshot(
                context.core.aprsSnapshot(
                    afterSequence: currentAPRSState.latestSequence
                ),
                retainingHistory: true
            )
            publishCATUnavailable(
                mode: "APRS",
                reason: Self.radioInUse(by: "APRS")
            )
            pendingAPRSDVGatewayRecovery = nil
            startAPRSPolling(epoch: context.epoch)
        } catch {
            // The app has ended the connection, and with it APRS.
            try requireEpoch(context.epoch)
            let currentModeDetail = Self.aprsCurrentModeDetail(error)
            installAPRSSnapshot(
                context.core.aprsSnapshot(
                    afterSequence: currentAPRSState.latestSequence
                ),
                retainingHistory: true
            )
            let failure = await recoverCATAfterAPRSError(
                core: context.core,
                epoch: context.epoch,
                originalError: error
            )
            if error is CancellationError { throw error }
            if let currentModeDetail {
                azimuthRadioCoreLog.notice(
                    "APRS KISS was refused in the current radio mode after exact CAT restoration: \(currentModeDetail, privacy: .private)"
                )
                let recoveredSameCATOwner = context.epoch == sessionEpoch
                    && currentState.connection.isConnected
                    && core === context.core
                    && currentRadioSerialNumber
                        == candidateRecoveryProof.radioSerialNumber
                    && transport.device == candidateRecoveryProof.device
                    && currentAPRSState.status.phase == .inactive
                if recovery == nil,
                   recoveredSameCATOwner,
                   supportsAutomaticCATRecovery {
                    pendingAPRSDVGatewayRecovery = candidateRecoveryProof
                    throw RadioControllerError.aprsDVGatewayRecoveryRequired
                }
                pendingAPRSDVGatewayRecovery = nil
                guard recoveredSameCATOwner else {
                    throw RadioControllerError.operationFailed(
                        "The radio refused KISS in its present mode, and the connection to it has ended. Connect again, then start APRS."
                    )
                }
                throw RadioControllerError.operationFailed(
                    recovery == nil
                        ? "The radio refused KISS in its present mode. No setting was changed, and Azimuth is still connected. If the radio is in DV Gateway mode, set Menu 650 (DV Gateway) to Off on it, then connect again and start APRS."
                        : "The radio refused KISS again, although Menus 983 (KISS interface) and 506 (TNC data band) fit. Azimuth is still connected. Look at the operating mode on the radio, then start APRS again."
                )
            }
            throw RadioControllerError.operationFailed(failure)
        }
    }

    /// Fail before KISS takes ownership unless one reviewed settings snapshot
    /// contains a valid Menu 506 TNC band and routes Menu 983 packet bytes to
    /// the physical interface this controller currently owns. The Rust actor
    /// independently consumes and validates that same snapshot before `TN`.
    /// Persistent radio settings are never changed implicitly here.
    private func requireAPRSSettingsSnapshotAuthority() throws -> (
        snapshotID: UInt64,
        kissInterfaceRawValue: UInt8
    ) {
        guard let snapshotID = settingSnapshotID, snapshotID != 0 else {
            throw RadioControllerError.capabilityUnavailable(
                "Azimuth has not read the settings of this radio yet. Refresh the settings, then start APRS again."
            )
        }
        let settingID = "radio.KissModeInterface"
        guard let stored = currentState.settingValues[settingID] else {
            throw RadioControllerError.capabilityUnavailable(
                "Azimuth has not read Menu 983 (KISS interface) from this radio. Refresh the settings, then start APRS again."
            )
        }
        guard case .choice(let rawValue) = stored,
              rawValue == 0 || rawValue == 1 else {
            throw RadioControllerError.capabilityUnavailable(
                "Menu 983 (KISS interface) has an unknown value. Set it on the radio, refresh the settings, then start APRS again."
            )
        }

        let dataBandSettingID = "aprs.TncDataBand"
        guard let storedDataBand = currentState.settingValues[dataBandSettingID] else {
            throw RadioControllerError.capabilityUnavailable(
                "Azimuth has not read Menu 506 (TNC data band) from this radio. Refresh the settings, then start APRS again."
            )
        }
        guard case .choice(let rawDataBand) = storedDataBand,
              rawDataBand == 0 || rawDataBand == 1 else {
            throw RadioControllerError.capabilityUnavailable(
                "Menu 506 (TNC data band) has an unknown value. Set it on the radio, refresh the settings, then start APRS again."
            )
        }

        let connection = Self.kissInterfaceRawValue(for: transport.device)
        guard rawValue == Int(connection) else {
            throw RadioControllerError.capabilityUnavailable(
                "\(Self.kissInterfaceMismatch(menu: UInt8(rawValue), connection: connection)) Set Menu 983 to \(Self.kissInterfaceDescription(connection)), refresh the settings, then start APRS again."
            )
        }
        return (snapshotID, UInt8(rawValue))
    }

    private static func kissInterfaceRawValue(
        for device: AzimuthRadioDevice
    ) -> UInt8 {
        device.connectionKind == .usb ? 0 : 1
    }

    private static func aprsCurrentModeDetail(_ error: Error) -> String? {
        if case AutomationError.AprsCurrentModeUnavailable(let detail) = error {
            return detail
        }
        return nil
    }

    func discardAPRSDVGatewayRecovery() {
        pendingAPRSDVGatewayRecovery = nil
    }

    func recoverDVGatewayAndRetryAPRS() async throws {
        guard automaticAPRSDVGatewayRecoveryAvailable,
              let proof = pendingAPRSDVGatewayRecovery,
              let closingCore = core,
              currentRadioSerialNumber == proof.radioSerialNumber else {
            throw RadioControllerError.connectionChangedBeforeAPRS
        }
        pendingAPRSDVGatewayRecovery = nil

        let nativeOperation: any AzimuthAPRSCurrentModeRecoveryOperation
        do {
            nativeOperation = try makeConnectedCATAPRSCurrentModeRecovery(
                closingCore,
                proof.radioSerialNumber,
                proof.kissInterfaceRawValue
            )
        } catch {
            throw RadioControllerError.operationFailed(Self.describe(error))
        }

        let operation = Operation.aprsPreparation
        try beginExclusive(operation)
        aprsRecoveryGeneration &+= 1
        let recoveryGeneration = aprsRecoveryGeneration
        sessionEpoch &+= 1
        stopScreenPolling()
        stopAPRSPolling()
        captureSlot?.task.cancel()
        captureSlot = nil
        settingSnapshotID = nil
        core = nil
        currentRadioSerialNumber = nil
        currentIFDSPUSBInputProof = nil
        ifDSPModeState = .inactive
        publish(
            RadioWorkspaceState(
                connection: .connecting,
                capabilities: RadioCapabilities(
                    screenStreaming: .preparing,
                    frontPanelControl: .preparing,
                    settingRead: .preparing,
                    settingWrite: .preparing
                ),
                screenFrame: nil,
                telemetry: .unavailable,
                settingValues: [:],
                lastScreenError: nil
            )
        )
        publishAPRS(
            .unavailable(
                "Azimuth looks at Menus 983 (KISS interface), 506 (TNC data band) and 650 (DV Gateway), then connects again."
            )
        )

        let dataBand: TncDataBand
        var change: String?
        do {
            let recoveryID = nextConnectedCATAPRSRecoveryID
            nextConnectedCATAPRSRecoveryID &+= 1
            let recoveryTask = Task {
                do {
                    let result = try await nativeOperation.run()
                    _ = try? await closingCore.close()
                    return result
                } catch {
                    _ = try? await closingCore.close()
                    throw error
                }
            }
            connectedCatAPRSRecoverySlot = ConnectedCATAPRSRecoverySlot(
                id: recoveryID,
                operation: nativeOperation,
                task: recoveryTask
            )

            let result: AprsCurrentModeRecoveryResult
            do {
                result = try await withTaskCancellationHandler {
                    try await recoveryTask.value
                } onCancel: {
                    nativeOperation.cancel()
                }
            } catch {
                clearConnectedCATAPRSRecoverySlot(id: recoveryID)
                if case AprsCurrentModeRecoveryError.Cancelled = error {
                    throw CancellationError()
                }
                throw error
            }
            clearConnectedCATAPRSRecoverySlot(id: recoveryID)
            change = Self.gatewayOffDescription(result.outcome)
            dataBand = result.dataBand

            try Self.requireSameRadio(
                result.radioSerialNumber,
                asBefore: proof.radioSerialNumber
            )
            guard result.kissInterfaceRawValue == proof.kissInterfaceRawValue else {
                throw RadioControllerError.operationFailed(
                    "\(Self.kissInterfaceMismatch(menu: result.kissInterfaceRawValue, connection: proof.kissInterfaceRawValue)) Set Menu 983 to \(Self.kissInterfaceDescription(proof.kissInterfaceRawValue)) on the radio, connect again, then start APRS."
                )
            }
            try requireAPRSRecovery(recoveryGeneration)

            await transport.close()
            try requireAPRSRecovery(recoveryGeneration)
            guard transport.device == proof.device else {
                throw Self.otherConnectionChosen
            }
            if proof.device.connectionKind == .bluetooth {
                guard let sameRadioBluetoothSelector else {
                    throw Self.otherConnectionChosen
                }
                try await sameRadioBluetoothSelector
                    .qualifySelectedBluetoothForReconnect(
                        expectedSerialNumber: proof.radioSerialNumber
                    )
                try requireAPRSRecovery(recoveryGeneration)
                guard transport.device == proof.device else {
                    throw Self.otherConnectionChosen
                }
            }
        } catch {
            if let recoverySlot = connectedCatAPRSRecoverySlot {
                recoverySlot.operation.cancel()
                _ = try? await recoverySlot.task.value
                clearConnectedCATAPRSRecoverySlot(id: recoverySlot.id)
            }
            let failure = Self.recoveryFailure(error, after: change)
            if recoveryGeneration == aprsRecoveryGeneration {
                await transport.close()
                publishRecoveryFailure(failure)
            }
            endExclusive(operation)
            throw failure
        }

        endExclusive(operation)
        do {
            try Task.checkCancellation()
            let reconnectedProof = try await waitForSameEndpointAfterAPRSRecovery(
                proof: proof,
                recoveryGeneration: recoveryGeneration
            )
            try await startAPRS(
                reconnectedProof.configuration,
                afterRecovery: (proof: reconnectedProof, dataBand: dataBand)
            )
        } catch {
            throw Self.recoveryFailure(error, after: change)
        }
    }

    func stopAPRS() async throws {
        let context = try beginAPRSOperation(.aprsEnd)
        defer { endConnectedOperation(.aprsEnd) }
        guard currentAPRSState.status.phase == .active else {
            throw RadioControllerError.capabilityUnavailable(Self.aprsDoesNotRun)
        }

        stopAPRSPolling()
        var restoring = currentAPRSState
        restoring.status.phase = .restoring
        publishAPRS(restoring)
        publishCATUnavailable(
            mode: "Ending APRS",
            reason: "APRS is ending. After that, you can use the screen, the keys and the settings again."
        )

        do {
            _ = try await context.core.stopAprs()
        } catch {
            // Whoever ends the connection tells what is left of APRS.
            try requireEpoch(context.epoch)
            installAPRSSnapshot(
                context.core.aprsSnapshot(
                    afterSequence: currentAPRSState.latestSequence
                ),
                retainingHistory: true
            )
            let failure = await recoverCATAfterAPRSError(
                core: context.core,
                epoch: context.epoch,
                originalError: error
            )
            if error is CancellationError { throw error }
            throw RadioControllerError.operationFailed(failure)
        }
        // APRS has ended, even if the connection has ended meanwhile.
        guard context.epoch == sessionEpoch else { return }
        installAPRSSnapshot(
            context.core.aprsSnapshot(
                afterSequence: currentAPRSState.latestSequence
            ),
            retainingHistory: true
        )
        try? await restoreCATWorkspace(core: context.core, epoch: context.epoch)
    }

    func sendAPRSMessage(
        addressee: String,
        text: String,
        messageID: String?
    ) async throws -> APRSActivity {
        let context = try beginAPRSOperation(.aprsMessage)
        defer { endConnectedOperation(.aprsMessage) }
        try requireActiveAPRS()
        return try await send(in: context) {
            try await context.core.sendAprsMessage(
                addressee: addressee,
                text: text,
                messageId: messageID
            )
        }
    }

    func sendAPRSPosition(
        latitude: Double,
        longitude: Double,
        comment: String
    ) async throws -> APRSActivity {
        let context = try beginAPRSOperation(.aprsPosition)
        defer { endConnectedOperation(.aprsPosition) }
        try requireActiveAPRS()
        return try await send(in: context) {
            try await context.core.sendAprsPosition(
                latitude: latitude,
                longitude: longitude,
                comment: comment
            )
        }
    }

    /// Let the core send a packet. Its record counts, even if the connection has
    /// ended meanwhile: the radio has the packet.
    private func send(
        in context: ConnectedContext,
        _ transmit: @MainActor () async throws -> AprsActivityRecord
    ) async throws -> APRSActivity {
        let sent: Result<AprsActivityRecord, Error>
        do { sent = .success(try await transmit()) } catch { sent = .failure(error) }

        let snapshot = context.core.aprsSnapshot(
            afterSequence: currentAPRSState.latestSequence
        )
        if context.epoch == sessionEpoch {
            installAPRSSnapshot(snapshot, retainingHistory: true)
            await loseConnectionIfAPRSFailed(epoch: context.epoch)
        } else {
            // Only the packets: APRS has ended with the connection.
            var state = AzimuthCoreAPRSAdapter.operationalState(
                snapshot,
                retaining: currentAPRSState
            )
            state.status = currentAPRSState.status
            publishAPRS(state)
        }

        do {
            return AzimuthCoreAPRSAdapter.activity(try sent.get())
        } catch AutomationError.ControllerClosed {
            throw RadioControllerError.operationFailed(Self.packetNotSent)
        } catch {
            throw RadioControllerError.operationFailed(Self.describe(error))
        }
    }

    /// End the connection if APRS has failed: the core has ended the session.
    private func loseConnectionIfAPRSFailed(epoch: UInt64) async {
        guard epoch == sessionEpoch, currentAPRSState.status.phase == .failed else { return }
        let reason = currentAPRSState.status.lastError
            ?? "the radio sent no more packets"
        await transitionToLostConnection(
            message: "APRS has ended: \(Self.sentence(reason)) Connect again.",
            epoch: epoch
        )
    }

    // MARK: - Core state installation

    private func installSettings(_ read: SettingReadResult) throws {
        var values: [String: ProposedSettingValue] = [:]
        values.reserveCapacity(read.values.count)
        for item in read.values {
            guard let record = schema.recordsByID[item.settingId] else {
                throw AzimuthCoreIntegrationError.unsupportedSetting(
                    item.settingId,
                    reason: "it is not in the list of settings"
                )
            }
            values[item.settingId] = try AzimuthCoreSettingValueBridge.productValue(
                item.value,
                record: record
            )
        }
        settingSnapshotID = read.snapshotId
        var state = currentState
        state.settingValues = values
        publish(state)
    }

    private func installScreen(_ frame: RemoteScreenFrame) throws {
        guard let width = Int(exactly: frame.width),
              let height = Int(exactly: frame.height),
              let rowBytes = Int(exactly: frame.rowBytes),
              width == 240,
              height == 180,
              rowBytes == width * 4,
              frame.rgba8888.count == rowBytes * height else {
            throw AzimuthCoreIntegrationError.invalidScreen
        }
        let productFrame = RadioScreenFrame(
            width: width,
            height: height,
            rgba8888: frame.rgba8888,
            capturedAt: Date()
        )
        consecutiveScreenFailures = 0
        var state = currentState
        state.screenFrame = productFrame
        state.lastScreenError = nil
        state.capabilities.screenStreaming = .available
        state.capabilities.frontPanelControl = .available
        publish(state)
    }

    private func installAPRSSnapshot(
        _ snapshot: AprsOperationalSnapshot,
        retainingHistory: Bool
    ) {
        publishAPRS(
            AzimuthCoreAPRSAdapter.operationalState(
                snapshot,
                retaining: retainingHistory ? currentAPRSState : nil
            )
        )
    }

    private func publishAPRS(_ state: APRSOperationalState) {
        guard state != currentAPRSState else { return }
        currentAPRSState = state
        aprsUpdateContinuation.yield(state)
    }

    private func publishAPRSUnavailable(_ reason: String) {
        var state = currentAPRSState
        state.status.phase = .unavailable(reason: reason)
        state.status.configuration = nil
        publishAPRS(state)
    }

    /// Show why the screen, the keys and the settings cannot be used while
    /// something else has the radio.
    private func publishCATUnavailable(mode: String, reason: String) {
        var state = currentState
        state.vfo = nil
        let unavailable = RadioCapabilityState.unavailable(reason: reason)
        state.capabilities = RadioCapabilities(
            screenStreaming: unavailable,
            frontPanelControl: unavailable,
            settingRead: unavailable,
            settingWrite: unavailable
        )
        state.telemetry.operatingMode = mode
        publish(state)
    }

    // MARK: - Authenticated capture serialization

    private func captureFresh(
        core: any AutomationControllerProtocol,
        epoch: UInt64
    ) async throws -> RemoteScreenFrame {
        await settleCapture()
        return try await captureShared(core: core, epoch: epoch)
    }

    private func captureShared(
        core: any AutomationControllerProtocol,
        epoch: UInt64
    ) async throws -> RemoteScreenFrame {
        if let captureSlot {
            return try await captureSlot.task.value
        }
        nextCaptureID &+= 1
        let captureID = nextCaptureID
        let task = Task { @MainActor [weak self, core] () throws -> RemoteScreenFrame in
            let frame = try await core.captureScreen()
            guard let self else { throw CancellationError() }
            try self.requireEpoch(epoch)
            try self.installScreen(frame)
            return frame
        }
        captureSlot = CaptureSlot(id: captureID, task: task)
        do {
            let frame = try await task.value
            clearCapture(id: captureID)
            return frame
        } catch {
            clearCapture(id: captureID)
            throw error
        }
    }

    private func settleCapture() async {
        guard let captureSlot else { return }
        _ = try? await captureSlot.task.value
        clearCapture(id: captureSlot.id)
    }

    private func clearCapture(id: UInt64) {
        guard captureSlot?.id == id else { return }
        captureSlot = nil
    }

    private func startScreenPolling(epoch: UInt64) {
        stopScreenPolling()
        pollingTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                do {
                    try await Task.sleep(nanoseconds: 300_000_000)
                } catch {
                    return
                }
                guard let self,
                      epoch == self.sessionEpoch,
                      self.currentState.connection.isConnected,
                      self.exclusiveOperation == nil,
                      self.screenPauseDepth == 0,
                      let core = self.core else { continue }
                do {
                    _ = try await self.captureShared(core: core, epoch: epoch)
                } catch is CancellationError {
                    return
                } catch {
                    azimuthRadioCoreLog.error(
                        "[Azimuth Core] Screen polling capture failed type=\(azimuthRadioErrorIdentity(error), privacy: .public) detail=\(error.localizedDescription, privacy: .private)"
                    )
                    await self.handleScreenFailure(error, epoch: epoch)
                }
            }
        }
    }

    private func stopScreenPolling() {
        pollingTask?.cancel()
        pollingTask = nil
    }

    private func waitForUSBCATRecovery(
        epoch: UInt64,
        expectedRadioSerialNumber: String
    ) async throws {
        let deadline = ContinuousClock.now.advanced(by: catRecoveryWindow)
        var lastObservation = Self.radioNotOnUSBYet

        while ContinuousClock.now < deadline {
            try Task.checkCancellation()
            try requireEpoch(epoch)
            await transport.close()
            do {
                try requireEpoch(epoch)
                if let sameRadioBluetoothSelector {
                    do {
                        try await sameRadioBluetoothSelector.selectUSBForRecovery(
                            expectedSerialNumber: expectedRadioSerialNumber
                        )
                    } catch let error as AzimuthRadioSelectionError {
                        if case .expectedUSBRadioUnavailable = error {
                            lastObservation = Self.radioNotOnUSBYet
                            try await Task.sleep(for: catRecoveryPollInterval)
                            continue
                        }
                        throw RadioControllerError.operationFailed(
                            error.localizedDescription
                        )
                    }
                }
                try await transport.open()
                try requireEpoch(epoch)
                let observedSerialNumber = await transport.hardwareSerialNumber
                try requireEpoch(epoch)
                if let observedSerialNumber,
                   observedSerialNumber != expectedRadioSerialNumber {
                    throw RadioControllerError.operationFailed(
                        "Another radio is on USB-C now: its serial number is \(observedSerialNumber), not \(expectedRadioSerialNumber). Connect radio \(expectedRadioSerialNumber) by USB-C, then connect again."
                    )
                }
                guard observedSerialNumber == expectedRadioSerialNumber else {
                    lastObservation = "The USB-C port gave no serial number."
                    await transport.close()
                    try requireEpoch(epoch)
                    try await Task.sleep(for: catRecoveryPollInterval)
                    try requireEpoch(epoch)
                    continue
                }
                let answer = try await askRadio(gently: true)
                try Task.checkCancellation()
                try requireEpoch(epoch)
                if answer == .commands {
                    azimuthRadioCoreLog.notice(
                        "[Azimuth Radio] The radio takes commands over USB-C again"
                    )
                    await transport.close()
                    try requireEpoch(epoch)
                    return
                }
                lastObservation = "USB-C opened, but the radio did not take commands yet."
            } catch is CancellationError {
                if epoch == sessionEpoch {
                    await transport.close()
                }
                throw CancellationError()
            } catch let error as RadioControllerError {
                if epoch == sessionEpoch {
                    await transport.close()
                }
                throw error
            } catch {
                lastObservation = Self.sentence(Self.describe(error))
            }
            try requireEpoch(epoch)
            await transport.close()
            try requireEpoch(epoch)

            guard ContinuousClock.now < deadline else { break }
            try await Task.sleep(for: catRecoveryPollInterval)
        }

        throw noCommandsAfterRecovery(over: "USB-C", lastAttempt: lastObservation)
    }

    /// The radio took no commands before the time to wait for it was over.
    private func noCommandsAfterRecovery(
        over connection: String,
        lastAttempt: String
    ) -> RadioControllerError {
        let seconds = max(Int64(1), catRecoveryWindow.components.seconds)
        return .operationFailed(
            "The radio took no commands over \(connection) within \(seconds) seconds. Last attempt: \(lastAttempt) Switch the radio off and on, then connect again."
        )
    }

    private func waitForBluetoothCATRecovery(
        epoch: UInt64,
        expectedRadioSerialNumber: String
    ) async throws {
        let deadline = ContinuousClock.now.advanced(by: catRecoveryWindow)
        var lastObservation = "Bluetooth did not open yet."

        while ContinuousClock.now < deadline {
            try Task.checkCancellation()
            try requireEpoch(epoch)
            await transport.close()
            do {
                try requireEpoch(epoch)
                try await transport.open()
                try requireEpoch(epoch)
                try await requireExpectedRadioIdentity(expectedRadioSerialNumber)
                let answer = try await askRadio(gently: true)
                try Task.checkCancellation()
                try requireEpoch(epoch)
                if answer == .commands {
                    azimuthRadioCoreLog.notice(
                        "[Azimuth Radio] The radio takes commands over Bluetooth again"
                    )
                    await transport.close()
                    try requireEpoch(epoch)
                    return
                }
                lastObservation = "Bluetooth opened, but the radio did not take commands yet."
            } catch is CancellationError {
                if epoch == sessionEpoch {
                    await transport.close()
                }
                throw CancellationError()
            } catch let error as RadioControllerError {
                if epoch == sessionEpoch {
                    await transport.close()
                }
                throw error
            } catch {
                lastObservation = Self.sentence(Self.describe(error))
            }
            try requireEpoch(epoch)
            await transport.close()
            try requireEpoch(epoch)

            guard ContinuousClock.now < deadline else { break }
            try await Task.sleep(for: catRecoveryPollInterval)
        }

        let failure = noCommandsAfterRecovery(over: "Bluetooth", lastAttempt: lastObservation)
        guard bluetoothRadioSerialNumbers[transport.device.id] == nil else { throw failure }
        // Only the user said that it is the radio on Bluetooth.
        throw RadioControllerError.operationFailed(
            "\(failure.localizedDescription) If another radio answered over Bluetooth before, set both menus of radio \(expectedRadioSerialNumber) back and connect that other radio by USB-C."
        )
    }

    /// Await an uncancelled core shutdown while exposing ownership to
    /// `disconnect()`. The byte transport cannot be opened by another core until
    /// this slot has completed.
    private func closeConnectedCoreForTransportHandoff(
        _ closingCore: any AutomationControllerProtocol,
        epoch: UInt64
    ) async throws {
        let closeID = nextConnectedCATCoreCloseID
        nextConnectedCATCoreCloseID &+= 1
        let closeTask = Task { try await closingCore.close() }
        connectedCatCoreCloseSlot = ConnectedCATCoreCloseSlot(
            id: closeID,
            task: closeTask
        )
        do {
            try await closeTask.value
        } catch {
            clearConnectedCATCoreCloseSlot(id: closeID)
            throw error
        }
        clearConnectedCATCoreCloseSlot(id: closeID)
        try requireEpoch(epoch)
    }

    private func requireIFDSPUSBHandoff(_ generation: UInt64) throws {
        guard generation == ifDSPUSBHandoffGeneration,
              !disconnectInProgress else {
            throw CancellationError()
        }
        try Task.checkCancellation()
    }

    private func requireAPRSRecovery(_ generation: UInt64) throws {
        guard generation == aprsRecoveryGeneration,
              !disconnectInProgress else {
            throw CancellationError()
        }
        try Task.checkCancellation()
    }

    /// Reopen only the endpoint retained by the refused APRS start. USB refreshes
    /// the selected endpoint through descriptor-neutral physical continuity
    /// hints when its tty path changes; Bluetooth is already rebound to its
    /// exact paired address and expected CAT serial before this loop begins.
    /// Every successful candidate must still prove the approved `AE` identity
    /// in the newly created automation core. Before that, an attempt only asks
    /// the radio for its model, because the radio can still be restarting.
    private func waitForSameEndpointAfterAPRSRecovery(
        proof: APRSDVGatewayRecoveryProof,
        recoveryGeneration: UInt64
    ) async throws -> APRSDVGatewayRecoveryProof {
        let deadline = ContinuousClock.now.advanced(by: catRecoveryWindow)
        var lastObservation = "\(proof.device.connection) did not open yet."

        while ContinuousClock.now < deadline {
            try requireAPRSRecovery(recoveryGeneration)
            guard Self.aprsRecoveryDeviceMatches(
                transport.device,
                retainedDevice: proof.device
            ) else {
                throw Self.otherConnectionChosen
            }
            if proof.device.connectionKind == .usb {
                guard let sameRadioUSBSelector else {
                    throw Self.otherConnectionChosen
                }
                guard try await sameRadioUSBSelector
                    .refreshSelectedUSBForSameRadioRecovery() else {
                    lastObservation = Self.radioNotOnUSBYet
                    try requireAPRSRecovery(recoveryGeneration)
                    try await Task.sleep(for: catRecoveryPollInterval)
                    continue
                }
                try requireAPRSRecovery(recoveryGeneration)
                guard transport.device.connectionKind == .usb else {
                    throw Self.otherConnectionChosen
                }
            }
            do {
                try await connect(
                    expectedRadioSerialNumber: proof.radioSerialNumber,
                    gently: true
                )
                try requireAPRSRecovery(recoveryGeneration)
                guard Self.aprsRecoveryDeviceMatches(
                          transport.device,
                          retainedDevice: proof.device
                      ),
                      currentRadioSerialNumber == proof.radioSerialNumber,
                      core?.abi().radioSerialNumber == proof.radioSerialNumber else {
                    throw Self.otherConnectionChosen
                }
                azimuthRadioCoreLog.notice(
                    "[Azimuth Radio] Same endpoint and CAT radio proved after APRS current-mode recovery"
                )
                return APRSDVGatewayRecoveryProof(
                    configuration: proof.configuration,
                    kissInterfaceRawValue: proof.kissInterfaceRawValue,
                    radioSerialNumber: proof.radioSerialNumber,
                    device: transport.device,
                    sessionEpoch: sessionEpoch
                )
            } catch let identityMismatch as ExpectedCATRadioIdentityMismatch {
                throw identityMismatch
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                lastObservation = Self.sentence(Self.describe(error))
            }

            try requireAPRSRecovery(recoveryGeneration)
            await transport.close()
            try requireAPRSRecovery(recoveryGeneration)
            guard Self.aprsRecoveryDeviceMatches(
                transport.device,
                retainedDevice: proof.device
            ) else {
                throw Self.otherConnectionChosen
            }
            guard ContinuousClock.now < deadline else { break }
            try await Task.sleep(for: catRecoveryPollInterval)
        }

        throw noCommandsAfterRecovery(
            over: proof.device.connection,
            lastAttempt: lastObservation
        )
    }

    private static func aprsRecoveryDeviceMatches(
        _ currentDevice: AzimuthRadioDevice,
        retainedDevice: AzimuthRadioDevice
    ) -> Bool {
        if retainedDevice.connectionKind == .usb {
            return currentDevice.connectionKind == .usb
        }
        return currentDevice == retainedDevice
    }

    /// Release a successfully connected intermediate USB core before restoring
    /// Bluetooth or reporting that a required physical USB proof is unavailable.
    private func releaseCurrentCoreForIFDSPHandoff() async throws {
        stopScreenPolling()
        stopAPRSPolling()
        captureSlot?.task.cancel()
        captureSlot = nil
        let closingCore = core
        core = nil
        currentRadioSerialNumber = nil
        currentIFDSPUSBInputProof = nil
        settingSnapshotID = nil
        ifDSPModeState = .inactive
        sessionEpoch &+= 1
        let epoch = sessionEpoch
        if let closingCore {
            try await closeConnectedCoreForTransportHandoff(
                closingCore,
                epoch: epoch
            )
        }
        await transport.close()
        try requireEpoch(epoch)
        publish(.disconnected)
    }

    /// Poll USB discovery through the full radio reboot/re-enumeration window.
    /// Selection uses only retained physical hints. Success requires the final
    /// USB automation core to prove the approved Bluetooth CAT `AE` serial and
    /// publish a current USB-device/audio ancestor proof.
    private func waitForRetainedUSBCAfterDVGatewayDisable(
        selector: any AzimuthIFDSPUSBSelecting,
        handoffGeneration: UInt64,
        expectedRadioSerialNumber: String
    ) async throws {
        let deadline = ContinuousClock.now.advanced(by: catRecoveryWindow)
        var lastObservation = Self.radioNotOnUSBYet

        while ContinuousClock.now < deadline {
            try requireIFDSPUSBHandoff(handoffGeneration)
            await transport.close()
            do {
                guard try await selector.selectRetainedIFDSPUSBEndpoint() else {
                    lastObservation = Self.radioNotOnUSBYet
                    throw IFDSPUSBRetryObservation()
                }
                try requireIFDSPUSBHandoff(handoffGeneration)
                try await connect(
                    expectedRadioSerialNumber: expectedRadioSerialNumber,
                    gently: true
                )
                try requireIFDSPUSBHandoff(handoffGeneration)
                guard transport.device.connectionKind == .usb,
                      currentRadioSerialNumber == expectedRadioSerialNumber else {
                    throw RadioControllerError.operationFailed(
                        "The connection was changed meanwhile."
                    )
                }
                guard currentIFDSPUSBInputProof?.catSerialNumber
                        == expectedRadioSerialNumber else {
                    try await releaseCurrentCoreForIFDSPHandoff()
                    throw IFDSPUSBInputProofUnavailable(
                        expectedRadioSerialNumber: expectedRadioSerialNumber
                    )
                }
                azimuthRadioCoreLog.notice(
                    "[Azimuth Radio] Same-radio USB CAT proved after Menu 650 recovery"
                )
                return
            } catch is IFDSPUSBRetryObservation {
                // Absence during reboot is expected and remains retryable.
            } catch let identityMismatch as ExpectedCATRadioIdentityMismatch {
                throw identityMismatch
            } catch let proofError as IFDSPUSBInputProofUnavailable {
                throw proofError
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                lastObservation = Self.sentence(Self.describe(error))
            }
            try requireIFDSPUSBHandoff(handoffGeneration)
            await transport.close()
            try requireIFDSPUSBHandoff(handoffGeneration)

            guard ContinuousClock.now < deadline else { break }
            try await Task.sleep(for: catRecoveryPollInterval)
        }

        throw noCommandsAfterRecovery(over: "USB-C", lastAttempt: lastObservation)
    }

    private func requireExpectedRadioIdentity(
        _ expectedSerialNumber: String?
    ) async throws {
        guard let expectedSerialNumber else { return }
        // A TH-D75 USB CDC endpoint may omit iSerial or expose a descriptor
        // value unrelated to CAT `AE`. USB identity is proved only after the
        // automation core reads `AE` from this exact opened byte stream.
        guard transport.device.connectionKind != .usb else { return }
        let actualSerialNumber = await transport.hardwareSerialNumber
        guard actualSerialNumber == expectedSerialNumber else {
            let answer = actualSerialNumber.map {
                "Another radio answered over Bluetooth: its serial number is \($0), not \(expectedSerialNumber)."
            } ?? "The radio on Bluetooth gave no serial number, so Azimuth cannot tell whether it is radio \(expectedSerialNumber)."
            throw RadioControllerError.operationFailed(
                "\(answer) Azimuth closed the connection. Choose the connection to radio \(expectedSerialNumber), then connect again."
            )
        }
    }

    private func startAPRSPolling(epoch: UInt64) {
        stopAPRSPolling()
        aprsPollingTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                do {
                    try await Task.sleep(nanoseconds: 200_000_000)
                } catch {
                    return
                }
                guard let self,
                      epoch == self.sessionEpoch,
                      self.currentState.connection.isConnected,
                      self.currentAPRSState.status.phase == .active,
                      let core = self.core else { continue }

                self.installAPRSSnapshot(
                    core.aprsSnapshot(
                        afterSequence: self.currentAPRSState.latestSequence
                    ),
                    retainingHistory: true
                )
                await self.loseConnectionIfAPRSFailed(epoch: epoch)
            }
        }
    }

    private func stopAPRSPolling() {
        aprsPollingTask?.cancel()
        aprsPollingTask = nil
    }

    private func pauseScreenStream() {
        screenPauseDepth += 1
    }

    private func resumeScreenStream() {
        screenPauseDepth = max(0, screenPauseDepth - 1)
    }

    // MARK: - Failure recovery

    private func restoreCATWorkspace(
        core: any AutomationControllerProtocol,
        epoch: UInt64
    ) async throws {
        try requireEpoch(epoch)
        settingSnapshotID = nil

        var restoring = currentState
        restoring.settingValues = [:]
        restoring.capabilities = RadioCapabilities(
            screenStreaming: .preparing,
            frontPanelControl: .preparing,
            settingRead: .available,
            settingWrite: .unavailable(reason: Self.readSettingsFirst)
        )
        restoring.telemetry.operatingMode = Self.remoteControlMode
        publish(restoring)

        do {
            _ = try await captureFresh(core: core, epoch: epoch)
        } catch {
            await handleScreenFailure(error, epoch: epoch)
        }
        await refreshCurrentIFDSPUSBInputProof(core: core, epoch: epoch)
        if epoch == sessionEpoch, currentState.connection.isConnected {
            startScreenPolling(epoch: epoch)
        }
    }

    /// Go on without APRS after its start or its end failed, or end the connection
    /// if the core has ended the session. Returns what the user reads.
    private func recoverCATAfterAPRSError(
        core: any AutomationControllerProtocol,
        epoch: UInt64,
        originalError: Error
    ) async -> String {
        let message = Self.describe(originalError)
        if Self.aprsCurrentModeDetail(originalError) != nil {
            // The aligned current-mode result is an in-session refusal. The
            // same automation actor and CAT attestation remain valid, so do
            // not delay consent behind another synchronous screen capture.
            // Revoke every stale UI lease,
            // publish guarded CAT availability, and let ordinary polling obtain
            // the next authenticated screen after this operation releases its
            // exclusive owner.
            restoreCATWorkspaceAfterAlignedAPRSRefusal(
                core: core,
                epoch: epoch
            )
            return message
        }
        if Self.sessionHasEnded(originalError) {
            // Reading anything here could only replace the useful failure with
            // a second one that says that the session has ended.
            return await transitionToLostConnection(message: message, epoch: epoch)
        }
        // A typed current-mode refusal retains the already qualified CAT
        // actor. Other failed KISS entries may finish a follow-up CAT
        // qualification before this call returns. In either case, the
        // workspace is republished only through the actor that returned
        // the error and only while its session epoch is still current.
        try? await restoreCATWorkspace(core: core, epoch: epoch)
        if epoch == sessionEpoch, currentAPRSState.status.phase == .failed {
            var recovered = currentAPRSState
            recovered.status.phase = .inactive
            publishAPRS(recovered)
        }
        return message
    }

    private func restoreCATWorkspaceAfterAlignedAPRSRefusal(
        core: any AutomationControllerProtocol,
        epoch: UInt64
    ) {
        guard epoch == sessionEpoch,
              self.core === core,
              currentState.connection.isConnected else { return }
        settingSnapshotID = nil
        var restored = currentState
        restored.screenFrame = nil
        restored.settingValues = [:]
        restored.capabilities = RadioCapabilities(
            screenStreaming: .preparing,
            frontPanelControl: .unavailable(
                reason: "Azimuth waits for a new picture of the screen."
            ),
            settingRead: .available,
            settingWrite: .unavailable(reason: Self.readSettingsFirst)
        )
        restored.telemetry.operatingMode = Self.remoteControlMode
        restored.lastScreenError = nil
        publish(restored)
        startScreenPolling(epoch: epoch)
    }

    /// Whether the core has ended the session, or cannot go on with it.
    private static func sessionHasEnded(_ error: Error) -> Bool {
        switch error {
        case AutomationError.AutomationRestoration, AutomationError.ControllerClosed,
             AutomationError.Internal:
            true
        default:
            false
        }
    }

    /// The error with which an operation ends after a call of the core failed.
    /// If the session has ended, the connection ends too. Otherwise `forget`
    /// removes what Azimuth does not know about the radio any more.
    private func failure(
        of error: Error,
        in context: ConnectedContext,
        forget: (inout RadioWorkspaceState) -> Void = { _ in }
    ) async -> RadioControllerError {
        let message = if case AutomationError.ControllerClosed = error {
            Self.endedBeforeStart
        } else {
            Self.describe(error)
        }
        if context.epoch == sessionEpoch {
            if Self.sessionHasEnded(error) {
                return .operationFailed(
                    await transitionToLostConnection(message: message, epoch: context.epoch)
                )
            }
            var state = currentState
            forget(&state)
            publish(state)
        }
        return .operationFailed(message)
    }

    private func recaptureAfterOperation(
        core: any AutomationControllerProtocol,
        epoch: UInt64
    ) async {
        do {
            _ = try await captureFresh(core: core, epoch: epoch)
        } catch {
            azimuthRadioCoreLog.error(
                "[Azimuth Core] Screen refresh failed type=\(azimuthRadioErrorIdentity(error), privacy: .public) detail=\(error.localizedDescription, privacy: .private)"
            )
            await handleScreenFailure(error, epoch: epoch)
        }
    }

    private func refreshAfterFailedApply(
        core: any AutomationControllerProtocol,
        epoch: UInt64
    ) async {
        guard epoch == sessionEpoch else { return }
        settingSnapshotID = nil
        do {
            let fresh = try await core.readSettingValues(settingIds: nil)
            try requireEpoch(epoch)
            try installSettings(fresh)
            setSettingCapabilities(.available, .available)
        } catch {
            if epoch == sessionEpoch {
                setSettingCapabilities(
                    .unavailable(reason: Self.describe(error)),
                    .unavailable(reason: Self.readSettingsAgain)
                )
            }
        }
        await recaptureAfterOperation(core: core, epoch: epoch)
        await refreshCurrentIFDSPUSBInputProof(core: core, epoch: epoch)
    }

    /// Refresh the CAT-to-USB-audio join after any core operation which may
    /// close/reopen CDC or re-enumerate the radio. Uncertainty clears authority;
    /// it never preserves a registry ID from an earlier USB enumeration.
    private func refreshCurrentIFDSPUSBInputProof(
        core: any AutomationControllerProtocol,
        epoch: UInt64
    ) async {
        guard epoch == sessionEpoch else { return }
        guard transport.device.connectionKind == .usb,
              let currentRadioSerialNumber,
              core.abi().radioSerialNumber == currentRadioSerialNumber else {
            currentIFDSPUSBInputProof = nil
            return
        }
        let registryEntryID = await transport.macOSUSBDeviceRegistryEntryID
        guard epoch == sessionEpoch else { return }
        #if os(macOS)
        guard let registryEntryID, registryEntryID != 0 else {
            currentIFDSPUSBInputProof = nil
            return
        }
        #endif
        currentIFDSPUSBInputProof = try? IFDSPUSBInputProof(
            catSerialNumber: currentRadioSerialNumber,
            macOSUSBDeviceRegistryEntryID: registryEntryID
        )
    }

    private func handleScreenFailure(_ error: Error, epoch: UInt64) async {
        guard epoch == sessionEpoch else { return }
        let transportState = await transport.state
        guard epoch == sessionEpoch else { return }
        let fatalCoreError: Bool
        switch error {
        case AutomationError.ControllerClosed:
            fatalCoreError = true
        default:
            fatalCoreError = false
        }
        switch transportState {
        case .disconnected, .failed:
            await transitionToLostConnection(message: Self.describe(error), epoch: epoch)
            return
        case .connecting, .connected:
            break
        }
        consecutiveScreenFailures += 1
        if fatalCoreError || consecutiveScreenFailures >= 3 {
            await transitionToLostConnection(message: Self.describe(error), epoch: epoch)
            return
        }
        var state = currentState
        state.lastScreenError = Self.describe(error)
        state.capabilities.screenStreaming = .unavailable(reason: Self.describe(error))
        state.capabilities.frontPanelControl = .unavailable(reason: Self.newPictureNeeded)
        publish(state)
    }

    /// End a connection that has failed: close the session, then the connection,
    /// and show why.
    ///
    /// Returns what the user reads: `message`, then what is left of APRS or
    /// IF-DSP in the radio, or else `ending`. The connection stays `.connected`
    /// until the core has put back what it could. If `epoch` is over, this does
    /// nothing and returns `message`.
    @discardableResult
    private func transitionToLostConnection(
        message: String,
        ifNothingIsLeft ending: String? = nil,
        epoch: UInt64
    ) async -> String {
        guard epoch == sessionEpoch else { return message }
        azimuthRadioCoreLog.error(
            "[Azimuth Radio] Connection lost: \(message, privacy: .public)"
        )
        sessionEpoch &+= 1
        aprsRecoveryGeneration &+= 1
        pendingAPRSDVGatewayRecovery = nil
        stopScreenPolling()
        stopAPRSPolling()
        captureSlot?.task.cancel()
        captureSlot = nil
        screenPauseDepth = 0
        let failedCore = core
        core = nil
        currentRadioSerialNumber = nil
        currentIFDSPUSBInputProof = nil
        settingSnapshotID = nil
        ifDSPModeState = .inactive
        publishCATUnavailable(
            mode: "Closing the connection",
            reason: "The connection to the radio failed. Azimuth is closing it."
        )
        let loss = Task {
            let left = await endSession(of: failedCore)
            await transport.close()
            await ifDSPUSBSelector?.finishRetainedIFDSPUSBHandoff()
            // What is left says itself when to connect again.
            let start = left == nil
                ? message
                : message.replacingOccurrences(of: " Connect again.", with: "")
            let whole = [start, left ?? ending].compactMap { $0 }.joined(separator: " ")
            var failed = RadioWorkspaceState.disconnected
            failed.connection = .failed(message: whole)
            publish(failed)
            if currentAPRSState.status.phase != .failed {
                publishAPRSUnavailable(
                    "The connection to the radio has ended. Connect again, then start APRS."
                )
            }
            connectionLoss = nil
            return whole
        }
        connectionLoss = loss
        return await loss.value
    }

    // MARK: - Operation and state helpers

    private struct ConnectedContext {
        let core: any AutomationControllerProtocol
        let epoch: UInt64
    }

    /// What the controller does with the radio, one at a time. The user reads
    /// the raw values.
    private enum Operation: String {
        case connection = "the connection"
        case screenRefresh = "reading the screen"
        case settingsRefresh = "reading the settings"
        case settingChanges = "changing the settings"
        case changeRecovery = "the recovery"
        case memoryTransfer = "the transfer of the memories"
        case dashboard = "the dashboard"
        case vfoRequest = "the VFO request"
        case keyPress = "the key press"
        case ifDSPStart = "the start of IF-DSP"
        case ifDSPTuning = "tuning for IF-DSP"
        case ifDSPEnd = "the end of IF-DSP"
        case aprsStart = "the start of APRS"
        case aprsEnd = "the end of APRS"
        case aprsMessage = "the APRS message"
        case aprsPosition = "the APRS position"
        case gatewayChange = "the change of DV Gateway"
        case aprsPreparation = "the preparation for APRS"
    }

    private func beginConnectedOperation(_ operation: Operation) throws -> ConnectedContext {
        let context = try beginAPRSOperation(operation)
        guard !currentAPRSState.status.phase.ownsSerialLink else {
            endConnectedOperation(operation)
            throw RadioControllerError.capabilityUnavailable(Self.aprsRuns)
        }
        return context
    }

    /// Begin an operation that is allowed while APRS runs.
    private func beginAPRSOperation(_ operation: Operation) throws -> ConnectedContext {
        try beginExclusive(operation)
        guard currentState.connection.isConnected, let core else {
            endExclusive(operation)
            throw RadioControllerError.capabilityUnavailable(Self.notConnected)
        }
        guard !ifDSPModeState.reservesRadioState else {
            endExclusive(operation)
            throw RadioControllerError.capabilityUnavailable(Self.ifDSPRuns)
        }
        pauseScreenStream()
        return ConnectedContext(core: core, epoch: sessionEpoch)
    }

    private func requireActiveAPRS() throws {
        guard currentAPRSState.status.phase == .active else {
            throw RadioControllerError.capabilityUnavailable(Self.aprsDoesNotRun)
        }
        guard currentAPRSState.status.configuration?.isReceiveOnly == false else {
            throw RadioControllerError.capabilityUnavailable(
                "APRS runs without your callsign, so it only receives. Stop APRS, enter your callsign, then start APRS again."
            )
        }
    }

    private func endConnectedOperation(_ operation: Operation) {
        resumeScreenStream()
        endExclusive(operation)
    }

    private func beginExclusive(_ operation: Operation) throws {
        guard disconnection == nil, connectionLoss == nil else {
            throw RadioControllerError.capabilityUnavailable(Self.connectionIsClosing)
        }
        if let exclusiveOperation {
            throw RadioControllerError.capabilityUnavailable(
                "Azimuth is busy with \(exclusiveOperation.rawValue). Wait until this has ended, then try again."
            )
        }
        exclusiveOperation = operation
    }

    private func endExclusive(_ operation: Operation) {
        guard exclusiveOperation == operation else { return }
        exclusiveOperation = nil
    }

    /// Throw if the connection has ended and nothing has to be said about it.
    private func requireEpoch(_ epoch: UInt64) throws {
        guard epoch == sessionEpoch else { throw CancellationError() }
    }

    /// Throw if the connection has ended before a change began.
    private func requireConnection(_ context: ConnectedContext) throws {
        guard context.epoch == sessionEpoch else {
            throw RadioControllerError.operationFailed(Self.endedBeforeStart)
        }
    }

    private func clearConnectionSlot(id: UInt64) {
        guard connectionSlot?.id == id else { return }
        connectionSlot = nil
    }

    private func clearLinkCheckSlot(id: UInt64) {
        guard linkCheckSlot?.id == id else { return }
        linkCheckSlot = nil
    }

    private func clearUSBMMDVMRecoverySlot(id: UInt64) {
        guard usbMmdvmRecoverySlot?.id == id else { return }
        usbMmdvmRecoverySlot = nil
    }

    private func clearBluetoothMMDVMRoutingSlot(id: UInt64) {
        guard bluetoothMmdvmRoutingSlot?.id == id else { return }
        bluetoothMmdvmRoutingSlot = nil
    }

    private func clearConnectedCATDisableSlot(id: UInt64) {
        guard connectedCatDisableSlot?.id == id else { return }
        connectedCatDisableSlot = nil
    }

    private func clearConnectedCATAPRSRecoverySlot(id: UInt64) {
        guard connectedCatAPRSRecoverySlot?.id == id else { return }
        connectedCatAPRSRecoverySlot = nil
    }

    private func clearConnectedCATCoreCloseSlot(id: UInt64) {
        guard connectedCatCoreCloseSlot?.id == id else { return }
        connectedCatCoreCloseSlot = nil
    }

    private func setSettingCapabilities(
        _ read: RadioCapabilityState,
        _ write: RadioCapabilityState
    ) {
        var state = currentState
        if write == .preparing { state.vfo = nil }
        state.capabilities.settingRead = read
        state.capabilities.settingWrite = write
        publish(state)
    }

    private func invalidateSettingsSnapshot() {
        settingSnapshotID = nil
        var state = currentState
        state.vfo = nil
        state.settingValues = [:]
        state.capabilities.settingWrite = .unavailable(reason: Self.readSettingsAgain)
        publish(state)
    }

    private func publish(_ state: RadioWorkspaceState) {
        currentState = state
        updateContinuation.yield(state)
    }

    private static func coreKey(_ key: RadioFrontPanelKey) -> FrontPanelKey {
        switch key {
        case .mode: return .mode
        case .menu: return .menu
        case .ab: return .ab
        case .function: return .function
        case .monitor: return .monitor
        case .up: return .up
        case .down: return .down
        case .left: return .left
        case .right: return .right
        case .enter: return .enter
        case .mark0: return .mark0
        case .vfo1: return .vfo1
        case .mr2: return .mr2
        case .call3: return .call3
        case .msg4: return .msg4
        case .list5: return .list5
        case .beacon6: return .beacon6
        case .reverse7: return .reverse7
        case .tone8: return .tone8
        case .pf1_9: return .pf19
        case .mhzStar: return .mhzStar
        case .pf2Hash: return .pf2Hash
        case .micPf1: return .micPf1
        case .micPf2: return .micPf2
        case .micPf3: return .micPf3
        }
    }

    private static func activeIFDSPStatus(
        _ status: IfDspRadioStatus
    ) throws -> IFDSPRadioModeStatus {
        guard status.phase == .active,
              let frequencyHz = status.bandBFrequencyHz else {
            throw RadioControllerError.operationFailed(
                "Azimuth does not know whether Band B is set up for IF-DSP."
            )
        }
        return IFDSPRadioModeStatus(
            bandBFrequencyHz: frequencyHz,
            ifCenterHz: status.ifCenterHz
        )
    }

    private static func ifDSPPresentationError(_ error: Error) -> RadioControllerError {
        if case AutomationError.IfDspCurrentModeUnavailable(let detail) = error {
            azimuthRadioCoreLog.notice(
                "IF-DSP was refused in the current radio mode after exact rollback: \(detail, privacy: .public)"
            )
            return .ifDspCurrentModeUnavailable
        }
        return .operationFailed(Self.describe(error))
    }

    /// What to do when neither commands nor the D-STAR modem answered.
    private static func noAnswerDescription(connection: String) -> String {
        "The radio did not answer over \(connection). Switch it off and on, then connect again. If it still does not answer, set Menu 650 (DV Gateway) and Menus 405 and 590 (PC output) to Off. DV Gateway and KISS use the interface that is set in Menus 985 and 983; the radio takes commands on the other one."
    }

    /// Return `text` with a period at its end.
    private static func sentence(_ text: String) -> String {
        text.hasSuffix(".") ? text : text + "."
    }

    /// Return `text` with a capital letter at its start.
    private static func withCapital(_ text: String) -> String {
        text.prefix(1).uppercased() + text.dropFirst()
    }

    private static func describe(_ error: Error) -> String {
        switch error {
        case is CancellationError: return "This was stopped before it finished."
        case AutomationError.Journal(let detail): return detail
        case AutomationError.Dashboard(let detail): return detail
        case AutomationError.VfoOperation(let detail): return detail
        case AutomationError.ChannelOperation(let detail): return detail
        case AutomationError.AutomationQualification(let detail):
            return "Azimuth could not connect to the radio: \(sentence(detail)) Connect again. If the radio does not answer, switch it off and on."
        case AutomationError.AutomationRestoration(let operation, let completed, let detail):
            let outcome = completed
                ? "\(withCapital(operation)) succeeded. After that"
                : "After \(operation)"
            return "\(outcome), Azimuth could not check the radio: \(sentence(detail)) The connection has ended. Connect again."
        case AutomationError.ControllerClosed:
            return "The connection to the radio has ended. Connect again."
        case AutomationError.EndedEarly(let changedPages):
            guard !changedPages.isEmpty else { return endedBeforeStart }
            let writes = changedPages.count == 1
                ? "1 page write" : "\(changedPages.count) page writes"
            return "\(changeEndedEarly), after \(writes). The radio works, but has only a part of the change. When it is connected again, open Change recovery in Radio: restore the state before the change, or keep what is there."
        case AutomationError.IdentifierExhausted:
            return "This connection to the radio has lasted too long. Connect again."
        case AutomationError.Internal(let detail):
            return "Something went wrong inside Azimuth: \(sentence(detail)) Connect again."
        case AutomationError.ScreenCapture(let detail):
            return "Azimuth could not read the screen of the radio: \(sentence(detail))"
        case AutomationError.ScreenLeaseUnavailable:
            return newPictureNeeded
        case AutomationError.ScreenLeaseStale:
            return screenChangedBeforeKey
        case AutomationError.GuardedInput(let detail):
            return "Azimuth does not know whether the radio took the key: \(sentence(detail)) Look at the screen before you press it again."
        case AutomationError.PostTapCapture(let disposition, let detail):
            return "\(sentence(withCapital(disposition))) After that, Azimuth could not read the screen: \(sentence(detail)) Refresh the screen."
        case AutomationError.SettingsRead(let detail):
            return "Azimuth could not read the settings: \(sentence(detail)) Refresh them again. If the radio does not answer, switch it off and on."
        case AutomationError.InvalidSettingsPlan(let detail):
            return changesNotAllowed(detail)
        case AutomationError.SettingsSnapshotUnavailable:
            return settingsOutOfDate
        case AutomationError.SettingPreconditionFailed(let settingID, _, _):
            return otherValueThanShown(settingID)
        case AutomationError.SettingsSnapshotStale(let detail):
            return "The radio has other settings than those that Azimuth read: \(sentence(detail)) No setting was changed. Refresh the settings, then look at the changes again."
        case AutomationError.SettingsApply(.liveRefresh, _, _, let detail),
             AutomationError.SettingsApply(.liveDecode, _, _, let detail):
            return "The radio has the new values, but Azimuth could not read its settings again: \(sentence(detail)) Refresh the settings before you change one again."
        case AutomationError.SettingsApply(let phase, let possiblyWrittenPages, let cleanupDetail, let detail):
            let state = if possiblyWrittenPages.isEmpty {
                "No setting was changed."
            } else if phase == .exchange {
                "Some settings can have new values. Open Change recovery in Radio: restore the state before this change, or keep what is there."
            } else {
                "Some settings can have new values. Refresh the settings before you change one again."
            }
            let cleanup = cleanupDetail.map {
                " At the end, something else went wrong: \(sentence($0)) If the radio does not answer, switch it off and on."
            } ?? ""
            return "Azimuth could not change the settings: \(sentence(detail)) \(state)\(cleanup)"
        case AutomationError.AprsModeActive:
            return aprsRuns
        case AutomationError.AprsModeInactive:
            return aprsDoesNotRun
        case AutomationError.InvalidAprsConfiguration(let detail):
            return "APRS cannot start with these values: \(sentence(detail)) Correct them, then start APRS again."
        case AutomationError.AprsStartAuthority(let detail):
            return "APRS was not started, because the radio is not as Azimuth read it: \(sentence(detail)) Refresh the settings, then start APRS again."
        case AutomationError.AprsCurrentModeUnavailable:
            return "The radio refused KISS in its present mode."
        case AutomationError.AprsOperation(let detail):
            return "APRS failed: \(sentence(detail))"
        case AutomationError.AprsTransmissionUncertain(let detail):
            return "The connection failed while the packet went to the radio: \(sentence(detail)) The radio can have transmitted it. Connect again, and look for an answer before you send it once more."
        case AutomationError.AprsRestoration:
            return "The radio can still be in KISS mode, where it takes no commands. Connect again to end that mode."
        case AutomationError.IfDspModeActive:
            return ifDSPRuns
        case AutomationError.IfDspModeInactive:
            return ifDSPDoesNotRun
        case AutomationError.IfDspCurrentModeUnavailable:
            return RadioControllerError.ifDspCurrentModeUnavailable.localizedDescription
        case AutomationError.IfDspOperation(let detail):
            return "IF-DSP failed: \(sentence(detail))"
        case AutomationError.IfDspRestoration(let detail):
            return "The radio does not have all its own settings again after IF-DSP: \(sentence(detail))"
        case AutomationError.Shutdown(let detail):
            return closeFailed(detail)
        case RadioLinkCheckError.ConnectionFailed(let detail):
            return sentence("The connection to the radio failed: \(detail)")
        case AutomationError.UnsupportedFirmware(let firmware):
            return "This radio has firmware \(firmware.actual), and Azimuth works only with \(firmware.required). Connect a radio with firmware \(firmware.required)."
        case DvGatewayRecoveryError.UnsupportedFirmware(let firmware),
             DvGatewayCatDisableError.UnsupportedFirmware(let firmware),
             AprsCurrentModeRecoveryError.UnsupportedFirmware(let firmware),
             DvGatewayUsbRoutingError.UnsupportedFirmware(let firmware),
             RecoveryOperationFailure.unsupportedFirmware(let firmware):
            return "This radio has firmware \(firmware.actual), and Azimuth works only with \(firmware.required). No setting was changed. Connect a radio with firmware \(firmware.required)."
        case RadioLinkCheckError.OtherModel(let model):
            return "The radio is a \(model). Azimuth works with the TH-D75 only."
        case RadioLinkCheckError.IdentityUnavailable(let detail),
             DvGatewayCatDisableError.CatIdentityUnavailable(let detail),
             AprsCurrentModeRecoveryError.CatIdentityUnavailable(let detail),
             RecoveryOperationFailure.catIdentityUnavailable(let detail):
            return "Azimuth could not find out which radio this is: \(sentence(detail)) No setting was changed. Switch the radio off and on, then connect again."
        case DvGatewayRecoveryError.Cancelled,
             DvGatewayCatDisableError.Cancelled,
             AprsCurrentModeRecoveryError.Cancelled,
             DvGatewayUsbRoutingError.Cancelled,
             RecoveryOperationFailure.cancelled:
            return "You stopped before a setting was changed."
        case RadioLinkCheckError.OperationAlreadyRun,
             DvGatewayRecoveryError.OperationAlreadyRun,
             DvGatewayUsbRoutingError.OperationAlreadyRun,
             RecoveryOperationFailure.operationAlreadyRun:
            return "This attempt is over. Connect again."
        case DvGatewayRecoveryError.UnsupportedPlatform,
             RecoveryOperationFailure.unsupportedPlatform:
            return gatewayOffNeedsMac
        case DvGatewayRecoveryError.InvalidBluetoothAddress(let address),
             RecoveryOperationFailure.invalidBluetoothAddress(let address):
            return "\(address) is not a Bluetooth address. No setting was changed. Refresh the connections, then connect again."
        case DvGatewayRecoveryError.InvalidExpectedRadioSerial(let detail),
             DvGatewayCatDisableError.InvalidExpectedRadioSerial(let detail),
             AprsCurrentModeRecoveryError.InvalidExpectedRadioSerial(let detail),
             DvGatewayUsbRoutingError.InvalidExpectedRadioSerial(let detail),
             RecoveryOperationFailure.invalidExpectedRadioSerial(let detail):
            return "The serial number that Azimuth has for the radio is not valid: \(sentence(detail)) No setting was changed. Connect again."
        case DvGatewayRecoveryError.BluetoothUnavailable(let detail),
             RecoveryOperationFailure.bluetoothUnavailable(let detail):
            return "Azimuth could not reach the radio over Bluetooth: \(sentence(detail)) No setting was changed. Switch Bluetooth on at the radio (Menu 930), pair it with this Mac and bring it within range, then connect again. Or set Menu 650 (DV Gateway) to Off on the radio."
        case DvGatewayRecoveryError.BluetoothIdentityUnavailable(let detail):
            return "Azimuth could not find the radio over Bluetooth: \(sentence(detail)) No setting was changed. Switch Bluetooth on at the radio (Menu 930) and pair it with this Mac, then connect again. Or set Menu 650 (DV Gateway) to Off on the radio."
        case DvGatewayRecoveryError.RadioIdentityMismatch(let expected, let actual):
            return "Two radios are connected: the one on Bluetooth has serial number \(actual), the one on USB-C \(expected). No setting was changed. Pair radio \(expected) with this Mac, then connect again."
        case DvGatewayCatDisableError.RadioIdentityMismatch(let expected, let actual),
             AprsCurrentModeRecoveryError.RadioIdentityMismatch(let expected, let actual),
             RecoveryOperationFailure.radioIdentityMismatch(let expected, let actual):
            return "Another radio answers now: its serial number is \(actual), not \(expected). No setting was changed. Connect radio \(expected) again."
        case DvGatewayCatDisableError.ControllerUnavailable(let detail),
             AprsCurrentModeRecoveryError.ControllerUnavailable(let detail),
             RecoveryOperationFailure.controllerUnavailable(let detail):
            return "Azimuth could not do this: \(sentence(detail)) Connect again."
        case DvGatewayCatDisableError.RadioBusy(let detail),
             AprsCurrentModeRecoveryError.RadioBusy(let detail):
            return "Azimuth cannot change Menu 650 (DV Gateway) now, because \(sentence(detail)) No setting was changed. Stop it, then try again."
        case DvGatewayRecoveryError.NoSettingChanged(let detail),
             DvGatewayCatDisableError.NoSettingChanged(let detail),
             AprsCurrentModeRecoveryError.NoSettingChanged(let detail),
             RecoveryOperationFailure.noSettingChanged(let detail):
            return "Azimuth could not set Menu 650 (DV Gateway) to Off: \(sentence(detail)) No setting was changed. Connect again. If the radio does not answer, switch it off and on."
        case DvGatewayRecoveryError.RadioOperation(let detail),
             DvGatewayCatDisableError.RadioOperation(let detail),
             AprsCurrentModeRecoveryError.RadioOperation(let detail),
             RecoveryOperationFailure.radioOperation(let detail):
            return "Azimuth could not set Menu 650 (DV Gateway) to Off: \(sentence(detail)) The menu can have a new value. Look at Menu 650 on the radio, then connect again."
        case DvGatewayRecoveryError.OutcomeUncertain(let detail),
             DvGatewayCatDisableError.OutcomeUncertain(let detail),
             AprsCurrentModeRecoveryError.OutcomeUncertain(let detail),
             RecoveryOperationFailure.outcomeUncertain(let detail):
            return "Azimuth could not set Menu 650 (DV Gateway) to Off: \(sentence(detail)) The menu can have a new value. Switch the radio off and on, look at Menu 650, then connect again."
        case DvGatewayRecoveryError.CompletedButReleaseFailed(let outcome, let detail):
            return "\(gatewayOffDescription(outcome)) \(closeFailed(detail))"
        case DvGatewayCatDisableError.CompletedButReleaseFailed(let result, let detail):
            return "\(gatewayOffDescription(result.outcome)) \(closeFailed(detail))"
        case AprsCurrentModeRecoveryError.CompletedButReleaseFailed(let result, let detail):
            return "\(gatewayOffDescription(result.outcome)) \(closeFailed(detail))"
        case DvGatewayRecoveryError.OperationAndReleaseFailed(let operation, let detail),
             DvGatewayCatDisableError.OperationAndReleaseFailed(let operation, let detail):
            return "\(describe(operation)) \(closeFailed(detail))"
        case AprsCurrentModeRecoveryError.KissInterfaceMismatch(let expected, let actual):
            return "\(kissInterfaceMismatch(menu: actual, connection: expected)) No setting was changed. Set Menu 983 to \(kissInterfaceDescription(expected)) on the radio, connect again, then start APRS."
        case AprsCurrentModeRecoveryError.KissInterfaceMismatchAndCleanupFailed(
            let expected,
            let actual,
            let detail
        ):
            return "\(kissInterfaceMismatch(menu: actual, connection: expected)) No setting was changed, but something went wrong at the end: \(sentence(detail)) Switch the radio off and on, set Menu 983 to \(kissInterfaceDescription(expected)), connect again, then start APRS."
        case AprsCurrentModeRecoveryError.InvalidTncDataBand(let actual):
            return "Menu 506 (TNC data band) has the unknown value \(actual). No setting was changed. Set Menu 506 on the radio, connect again, then start APRS."
        case AprsCurrentModeRecoveryError.InvalidTncDataBandAndCleanupFailed(
            let actual,
            let detail
        ):
            return "Menu 506 (TNC data band) has the unknown value \(actual). No setting was changed, but something went wrong at the end: \(sentence(detail)) Switch the radio off and on, set Menu 506, connect again, then start APRS."
        case let localized as LocalizedError:
            return localized.errorDescription ?? String(describing: error)
        default:
            return String(describing: error)
        }
    }

    private static func isPostMutationRecoveryResult(_ error: Error) -> Bool {
        switch error {
        case DvGatewayRecoveryError.RadioOperation,
             DvGatewayRecoveryError.OutcomeUncertain,
             DvGatewayRecoveryError.CompletedButReleaseFailed:
            true
        case DvGatewayRecoveryError.OperationAndReleaseFailed(let operation, _):
            switch operation {
            case .radioOperation, .outcomeUncertain: true
            default: false
            }
        default:
            false
        }
    }

    private static func gatewayRoutingMayHaveChangedSettings(_ error: Error) -> Bool {
        switch error {
        case DvGatewayUsbRoutingError.RadioOperation,
             DvGatewayUsbRoutingError.OutcomeUncertain,
             DvGatewayUsbRoutingError.CompletedButReleaseFailed:
            true
        case DvGatewayUsbRoutingError.OperationAndReleaseFailed(let operation, _):
            switch operation {
            case .radioOperation, .outcomeUncertain: true
            default: false
            }
        default:
            false
        }
    }

    /// What the change of DV Gateway did on the radio with this serial number,
    /// and what to do now.
    private static func describeGatewayRouting(
        _ error: Error,
        onRadio radioSerialNumber: String
    ) -> String {
        switch error {
        case DvGatewayUsbRoutingError.UsbCatIdentityUnavailable(let detail),
             RecoveryOperationFailure.catIdentityUnavailable(let detail):
            return "Azimuth could not check radio \(radioSerialNumber) again before the change: \(sentence(detail)) No setting was changed. Switch the radio off and on, then try again."
        case DvGatewayUsbRoutingError.RadioIdentityMismatch(let expected, let actual),
             RecoveryOperationFailure.radioIdentityMismatch(let expected, let actual):
            return "Another radio is on USB-C now: its serial number is \(actual), not \(expected). No setting was changed. Connect radio \(expected) by USB-C, then try again."
        case DvGatewayUsbRoutingError.NoSettingChanged(let detail),
             RecoveryOperationFailure.noSettingChanged(let detail):
            return "The change on radio \(radioSerialNumber) failed: \(sentence(detail)) No setting was changed. Try again. If the radio does not answer, switch it off and on."
        case DvGatewayUsbRoutingError.RadioOperation(let detail),
             RecoveryOperationFailure.radioOperation(let detail):
            return "The change on radio \(radioSerialNumber) failed: \(sentence(detail)) Menu 985 (DV Gateway interface) and Menu 650 (DV Gateway) can have new values. Look at both menus on the radio, then connect again."
        case DvGatewayUsbRoutingError.OutcomeUncertain(let detail),
             RecoveryOperationFailure.outcomeUncertain(let detail):
            return "The change on radio \(radioSerialNumber) failed: \(sentence(detail)) Menu 985 (DV Gateway interface) and Menu 650 (DV Gateway) can have new values. Switch the radio off and on, look at both menus, then connect again."
        case DvGatewayUsbRoutingError.CompletedButReleaseFailed(let outcome, let detail):
            return "\(gatewayRoutingDescription(outcome, onRadio: radioSerialNumber)) \(closeFailed(detail))"
        case DvGatewayUsbRoutingError.OperationAndReleaseFailed(let operation, let detail):
            return "\(describeGatewayRouting(operation, onRadio: radioSerialNumber)) \(closeFailed(detail))"
        default:
            return describe(error)
        }
    }

    private static func gatewayRoutingDescription(
        _ outcome: DvGatewayUsbRoutingOutcome,
        onRadio radioSerialNumber: String
    ) -> String {
        switch outcome {
        case .changedRadioRebooting:
            "On radio \(radioSerialNumber), Menu 985 (DV Gateway interface) is now USB and Menu 650 (DV Gateway) is Reflector Terminal."
        case .alreadyRouted:
            "On radio \(radioSerialNumber), Menu 985 (DV Gateway interface) was USB and Menu 650 (DV Gateway) was Reflector Terminal already."
        }
    }

    private static func gatewayOffDescription(
        _ outcome: DvGatewayRecoveryOutcome
    ) -> String {
        switch outcome {
        case .changedRadioRebooting: "Menu 650 (DV Gateway) is now Off."
        case .alreadyOffCatReady: "Menu 650 (DV Gateway) was Off already."
        }
    }

    /// The error with which a recovery ends: what it changed on the radio, if it
    /// came that far, and why it ended.
    private static func recoveryFailure(
        _ error: Error,
        after change: String?
    ) -> Error {
        guard let change else {
            if error is CancellationError { return error }
            if case RadioControllerError.gatewayRoutingNeedsConfirmation = error { return error }
            return RadioControllerError.operationFailed(describe(error))
        }
        let reason = error is CancellationError
            ? "You stopped before this was finished. The radio can still be restarting: wait until it is ready, then connect."
            : sentence(describe(error))
        return RadioControllerError.operationFailed("\(change) \(reason)")
    }

    private func publishRecoveryFailure(_ failure: Error) {
        var failed = RadioWorkspaceState.disconnected
        failed.connection = .failed(message: Self.describe(failure))
        publish(failed)
        publishAPRSUnavailable(Self.connectBeforeAPRS)
    }

    /// Throw if a recovery worked on another radio than the one that Azimuth was
    /// connected to.
    private static func requireSameRadio(
        _ actual: String,
        asBefore expected: String
    ) throws {
        guard actual == expected else {
            throw RadioControllerError.operationFailed(
                "This was radio \(actual), but Azimuth was connected to radio \(expected). Look at Menu 650 of both radios, then connect again."
            )
        }
    }

    /// Why the screen, the keys and the settings cannot be used now.
    private static func radioInUse(by name: String) -> String {
        "\(name) is using the radio. Stop \(name) to use the screen, the keys and the settings again."
    }

    private static func changesNotAllowed(_ reason: String) -> String {
        "The changes are not allowed: \(sentence(reason)) No setting was changed."
    }

    private static func otherValueThanShown(_ settingID: String) -> String {
        "The setting \(settingID) has another value than the one shown. No setting was changed. Refresh the settings, then look at the change again."
    }

    private static func closeFailed(_ detail: String) -> String {
        "The connection could not be closed: \(sentence(detail)) If Azimuth does not connect again, switch the radio off and on."
    }

    private static func kissInterfaceMismatch(menu: UInt8, connection: UInt8) -> String {
        "Menu 983 (KISS interface) is \(kissInterfaceDescription(menu)), but Azimuth is connected over \(kissInterfaceDescription(connection))."
    }

    private static func kissInterfaceDescription(_ rawValue: UInt8) -> String {
        switch rawValue {
        case 0: "USB"
        case 1: "Bluetooth"
        default: "unknown (\(rawValue))"
        }
    }

    private static let remoteControlMode = "Remote control"
    private static let notConnected = "Azimuth is not connected to a radio. Connect first."
    private static let connectionIsClosing =
        "Azimuth is closing the connection to the radio. Wait until this has ended, then connect again."
    private static let endedBeforeStart =
        "The connection to the radio ended before this began. Nothing was changed. Connect, then try again."
    private static let endedWhileReading =
        "The connection to the radio ended while Azimuth was reading. Nothing was changed. Connect, then read again."
    /// Goes on with what the radio has of the change.
    private static let changeEndedEarly =
        "An iPad stops an app half a minute after you leave it, so Azimuth ended this change early"
    private static let settingUnknown =
        "Azimuth does not know whether the radio has the new value. Look at the setting, then try again."
    private static let packetNotSent =
        "The connection to the radio ended before this packet was sent. Connect, start APRS, then send it again."
    private static let ifDSPValuesRestored =
        "The radio has its own settings again. Connect again."
    private static let lookAtIFDSPValues =
        "Look at these on the radio: whether it shows both bands, the frequency, mode, step and squelch of Band B, and Menu 102 (USB output select)."
    private static let connectBeforeAPRS = "Connect to the radio, then start APRS."
    private static let aprsRuns = "APRS is using the radio. Stop APRS first."
    private static let aprsDoesNotRun = "APRS is not running. Start APRS first."
    private static let ifDSPRuns = "IF-DSP has not ended yet. End it on the IF-DSP page first."
    private static let ifDSPDoesNotRun = "IF-DSP is not running. Start IF-DSP first."
    private static let newPictureNeeded =
        "Azimuth needs a new picture of the screen before it presses a key."
    private static let screenChangedBeforeKey =
        "The screen of the radio changed before the key was sent, so Azimuth did not send it. Look at the new screen, then try again."
    private static let readSettingsFirst = "Read the settings of the radio before you change one."
    private static let readSettingsAgain =
        "The settings of the radio can have changed. Read them again before you change one."
    private static let settingsOutOfDate =
        "Azimuth does not have the present settings of the radio. No setting was changed. Refresh the settings, then look at the changes again."
    private static let settingsChangeUndecided =
        "An earlier change of settings did not finish. No setting was changed. Open Change recovery in Radio: restore the state before that change, or keep what is there. Then try again."
    private static let gatewayOffProgress =
        "Azimuth looks at Menu 650 (DV Gateway) over Bluetooth, then connects to the radio over USB-C."
    private static let gatewayOffNeedsMac =
        "Azimuth can turn DV Gateway off only on a Mac, over Bluetooth. No setting was changed. Set Menu 650 (DV Gateway) to Off on the radio, then connect again."
    private static let radioNotOnUSBYet = "The radio was not on USB-C yet."
    /// The connection to use changed while a recovery ran.
    private static let otherConnectionChosen = RadioControllerError.capabilityUnavailable(
        "The connection was changed meanwhile. Choose the connection to the radio, connect, then start APRS."
    )
}

/// The core reports it inside of other errors. `describe` takes both.
extension RecoveryOperationFailure: Error {}
