// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import Observation

enum AzimuthRoute: String, CaseIterable, Identifiable, Hashable, Sendable {
    case radio
    case aprs
    case ifDSP = "if-dsp"
    case settings
    case assistant
    case learn

    var id: String { rawValue }

    var title: String {
        switch self {
        case .radio: return "Radio"
        case .aprs: return "APRS"
        case .ifDSP: return "IF-DSP"
        case .settings: return "Settings"
        case .assistant: return "Assistant"
        case .learn: return "Learn"
        }
    }

    var symbol: String {
        switch self {
        case .radio: return "radio"
        case .aprs: return "point.3.connected.trianglepath.dotted"
        case .ifDSP: return "waveform.path.ecg.rectangle"
        case .settings: return "slider.horizontal.3"
        case .assistant: return "apple.intelligence"
        case .learn: return "book.pages"
        }
    }
}

enum CatalogLoadState: Equatable, Sendable {
    case loading
    case ready
    case failed(String)
}

enum AssistantWorkflowState: Equatable, Sendable {
    case idle
    case proposing(request: String)
    case review(AssistantPlan)
    case applying(plan: AssistantPlan, progress: RadioSettingApplyProgress)
    case applied(plan: AssistantPlan, report: RadioSettingApplyReport)
    case failed(plan: AssistantPlan?, report: RadioSettingApplyReport?, message: String)
}

enum ManualSettingApplyState: Equatable, Sendable {
    case idle
    case applying(progress: RadioSettingApplyProgress)
    case applied(RadioSettingApplyReport)
    case failed(report: RadioSettingApplyReport?, message: String)
}

enum RadioConnectionActivity: Equatable, Sendable {
    /// Ordinary connection to the endpoint selected in the picker.
    case connection
    /// Non-destructive same-radio USB-to-Bluetooth CAT handoff.
    case bluetoothHandoff
    /// Non-destructive Bluetooth-MMDVM to USB-C CAT handoff.
    case usbHandoff
    /// Explicitly approved Menu 650 change followed by USB CAT recovery.
    case menu650Recovery
    /// Explicitly approved Menu 985 route to USB-C followed by Bluetooth CAT recovery.
    case gatewayRoutingRecovery
    /// Explicitly approved Menu 650 inspection followed by exact USB-C recovery for IF-DSP.
    case ifDSPGatewayRecovery
    /// Explicitly approved APRS Menu 983/Menu 506/Menu 650 inspection followed by exact-endpoint recovery.
    case aprsGatewayRecovery

    var mayChangePersistentRadioConfiguration: Bool {
        switch self {
        case .menu650Recovery, .gatewayRoutingRecovery, .ifDSPGatewayRecovery,
             .aprsGatewayRecovery:
            true
        case .connection, .bluetoothHandoff, .usbHandoff:
            false
        }
    }
}

/// The single observable model consumed by the independent SwiftUI shell.
/// Generated bindings and transport implementations are injected exclusively
/// through the domain protocols below.
@Observable
@MainActor
final class AzimuthSceneModel {
    var route: AzimuthRoute = .radio {
        didSet { if route != .radio { stopDashboard() } }
    }
    private(set) var radioState: RadioWorkspaceState {
        didSet {
            if !radioState.connection.isConnected { radioTrack = RadioTrack() }
        }
    }
    private(set) var radioTrack = RadioTrack()
    private(set) var radioEndpoints: [RadioEndpoint]
    private(set) var selectedRadioEndpointID: String?
    private(set) var radioEndpointRefreshState: RadioEndpointRefreshState
    private(set) var radioEndpointDiscoveryWarning: String?
    private(set) var pairedBluetoothDeviceCount: UInt32?
    private(set) var catalog: RadioSettingCatalog
    private(set) var catalogLoadState: CatalogLoadState
    private(set) var isRadioOperationInFlight = false
    private(set) var dashboardPhase: RadioDashboardPhase = .inactive
    private(set) var dashboardReading: RadioDashboardReading?
    private(set) var radioConnectionActivity: RadioConnectionActivity?
    private(set) var assistantWorkflow: AssistantWorkflowState = .idle
    private(set) var manualSettingApplyState: ManualSettingApplyState = .idle
    private(set) var aprsState: APRSOperationalState
    private(set) var isAPRSOperationInFlight = false
    private(set) var ifDSPState: IFDSPLiveStreamState
    private(set) var ifDSPConfiguration: IFDSPConfiguration
    private(set) var ifDSPMonitoringState: IFDSPMonitoringState
    private(set) var ifDSPModeState: IFDSPRadioModeState
    private(set) var isIFDSPOperationInFlight = false
    /// Whether Azimuth ends the connection by itself: before it quits, or in the
    /// background.
    private(set) var isEndingConnection = false
    /// Whether Azimuth quits as soon as it has finished with the radio.
    private(set) var isQuitting = false
    private(set) var operationError: String?
    private(set) var catRecoveryAlert: RadioCATRecoveryAlert?
    private(set) var ifDSPDVGatewayRecoveryAlert: IFDSPDVGatewayRecoveryAlert?
    private(set) var aprsDVGatewayRecoveryAlert: APRSDVGatewayRecoveryAlert?

    @ObservationIgnored private let radioController: any RadioControlling
    @ObservationIgnored private let radioEndpointSelector: any RadioEndpointSelecting
    @ObservationIgnored private let catalogProvider: any RadioSettingCatalogProviding
    @ObservationIgnored private let assistantPlanner: any AssistantPlanning
    @ObservationIgnored private let aprsController: any APRSControlling
    @ObservationIgnored private let ifDSPStream: any IFDSPLiveStreaming
    @ObservationIgnored private let ifDSPModeController: any IFDSPModeControlling
    @ObservationIgnored private var radioUpdatesTask: Task<Void, Never>?
    @ObservationIgnored private var dashboardTask: Task<Void, Never>?
    @ObservationIgnored private var radioEndpointRefreshTask: Task<Void, Never>?
    @ObservationIgnored private var radioEndpointRefreshSequence: UInt64 = 0
    @ObservationIgnored private var userSelectedRadioEndpointID: String?
    @ObservationIgnored private var aprsUpdatesTask: Task<Void, Never>?
    @ObservationIgnored private var ifDSPUpdatesTask: Task<Void, Never>?
    @ObservationIgnored private var catalogTask: Task<Void, Never>?
    @ObservationIgnored private var radioConnectionTask: Task<Void, Error>?
    @ObservationIgnored private var radioConnectionCancellationGeneration: UInt64 = 0
    @ObservationIgnored private var sceneLifecycleTask: Task<Void, Never>?
    @ObservationIgnored private var sceneLifecycleSequence: UInt64 = 0
    @ObservationIgnored private var sceneIsBackgrounded = false
    @ObservationIgnored private var reconnectRadioAfterBackground = false
    /// Asks the system for time in the background. The argument runs when this time
    /// is over, and returns whether the radio needs a moment. The result gives the
    /// time back.
    @ObservationIgnored var requestBackgroundTime: @MainActor (
        _ isOver: @escaping @MainActor @Sendable () -> Bool
    ) -> @MainActor @Sendable () -> Void = BackgroundTime.request
    /// Grows each time that Azimuth ends the connection by itself. A start or an
    /// end of IF-DSP that this cuts off has nothing to tell the user.
    @ObservationIgnored private var connectionEndings: UInt64 = 0
    /// Why the last change of the radio failed. The user has to read it before
    /// Azimuth quits.
    @ObservationIgnored private var failedChange: String?

    /// Root integration point. Supply adapters that conform to the domain
    /// protocols; no UI file needs to import AzimuthCore or USB types.
    init(
        radioController: any RadioControlling,
        catalogProvider: any RadioSettingCatalogProviding,
        assistantPlanner: any AssistantPlanning,
        aprsController: (any APRSControlling)? = nil,
        ifDSPStream: (any IFDSPLiveStreaming)? = nil,
        ifDSPModeController: (any IFDSPModeControlling)? = nil,
        radioEndpointSelector: (any RadioEndpointSelecting)? = nil,
        initialCatalog: RadioSettingCatalog? = nil
    ) {
        let resolvedAPRSController = aprsController ?? UnavailableAPRSController()
        let resolvedIFDSPStream = ifDSPStream ?? UnavailableIFDSPLiveStream()
        let resolvedIFDSPModeController = ifDSPModeController ?? UnavailableIFDSPModeController()
        let resolvedEndpointSelector = radioEndpointSelector ?? FixedUSBRadioEndpointSelector()
        let initialEndpoints = Self.validInitialEndpoints(
            resolvedEndpointSelector.initialEndpoints
        )
        self.radioController = radioController
        self.radioEndpointSelector = resolvedEndpointSelector
        self.catalogProvider = catalogProvider
        self.assistantPlanner = assistantPlanner
        self.aprsController = resolvedAPRSController
        self.ifDSPStream = resolvedIFDSPStream
        self.ifDSPModeController = resolvedIFDSPModeController
        radioState = radioController.currentState
        radioEndpoints = initialEndpoints
        selectedRadioEndpointID = Self.automaticRadioEndpointID(
            in: initialEndpoints
        )
        radioEndpointRefreshState = initialEndpoints.isEmpty ? .idle : .ready
        radioEndpointDiscoveryWarning = nil
        pairedBluetoothDeviceCount = resolvedEndpointSelector
            .initialPairedBluetoothDeviceCount
        aprsState = resolvedAPRSController.currentAPRSState
        ifDSPState = resolvedIFDSPStream.currentState
        ifDSPConfiguration = resolvedIFDSPStream.configuration
        ifDSPMonitoringState = resolvedIFDSPStream.monitoringState
        ifDSPModeState = resolvedIFDSPModeController.ifDSPModeState
        catalog = initialCatalog ?? .designPreview
        catalogLoadState = initialCatalog == nil ? .loading : .ready
    }

    convenience init() {
        self.init(
            radioController: DisconnectedRadioController(),
            catalogProvider: PreviewRadioSettingCatalogProvider(),
            assistantPlanner: OnDeviceAssistantPlanner()
        )
    }

    deinit { dashboardTask?.cancel() }

    var assistantAvailability: AssistantAvailability {
        assistantPlanner.availability
    }

    private var hasFreshPairedBluetoothDevice: Bool {
        radioEndpointRefreshState == .ready
            && (pairedBluetoothDeviceCount ?? 0) > 0
    }

    private var hasFreshUSBEndpoint: Bool {
        radioEndpointRefreshState == .ready
            && radioEndpoints.contains { $0.transport == .usb }
    }

    var assistantCanAccept: Bool {
        guard case .review(let plan) = assistantWorkflow else { return false }
        return !plan.needsClarification
            && plan.isFullyValidated
            && radioState.connection.isConnected
            && radioState.capabilities.settingWrite.isAvailable
            && !isBusyWithRadio
    }

    /// Whether something runs that no other use of the radio may interrupt.
    var isBusyWithRadio: Bool {
        isRadioOperationInFlight || isAPRSOperationInFlight || isIFDSPOperationInFlight
            || isEndingConnection
    }

    func activate() {
        guard radioUpdatesTask == nil else { return }
        radioState = radioController.currentState
        radioUpdatesTask = Task { @MainActor [weak self, radioController] in
            for await update in radioController.updates {
                guard !Task.isCancelled else { return }
                // A buffered stream value can arrive after an awaited command
                // has already advanced the controller. Never let that stale
                // value roll the observable workspace backward.
                guard update == radioController.currentState else { continue }
                guard let self else { return }
                let wasConnected = self.radioState.connection.isConnected
                self.radioState = update
                self.ifDSPModeState = self.ifDSPModeController.ifDSPModeState
                // An operation that runs tells the user itself.
                if wasConnected, !self.isBusyWithRadio { self.showConnectionProblem() }
            }
        }
        aprsState = aprsController.currentAPRSState
        aprsUpdatesTask = Task { @MainActor [weak self, aprsController] in
            for await update in aprsController.aprsUpdates {
                guard !Task.isCancelled else { return }
                self?.aprsState = update
            }
        }
        ifDSPState = ifDSPStream.currentState
        ifDSPConfiguration = ifDSPStream.configuration
        ifDSPMonitoringState = ifDSPStream.monitoringState
        ifDSPModeState = ifDSPModeController.ifDSPModeState
        ifDSPUpdatesTask = Task { @MainActor [weak self, ifDSPStream] in
            for await update in ifDSPStream.updates {
                guard !Task.isCancelled else { return }
                guard let self else { return }
                // Permission and route setup can publish several states while
                // the command is suspended. Ignore buffered values which no
                // longer describe the stream at the time they are observed.
                guard update == ifDSPStream.currentState else { continue }
                self.ifDSPState = update
                self.ifDSPConfiguration = ifDSPStream.configuration
                self.ifDSPMonitoringState = ifDSPStream.monitoringState
                if self.shouldRestoreIFDSP(after: update) {
                    await self.restoreIFDSPAfterUnexpectedStreamEnd(update)
                }
            }
        }
        refreshRadioEndpoints()
        reloadCatalog()
    }

    /// Finish with the radio and end the connection, because an iPad soon
    /// suspends an app that is in the background. A change of the radio's memory
    /// that needs more time than the iPad gives ends early.
    ///
    /// The shell calls this for `.background` on iOS; `.inactive` deliberately
    /// does not tear down a radio for brief system UI.
    @discardableResult
    func handleScenePhaseBackground() -> Task<Void, Never> {
        let endBackgroundTime = requestBackgroundTime { [radioController] in
            radioController.endEarly()
        }
        let suspension = enqueueSceneLifecycle { model in
            await model.suspendRadioForBackground()
        }
        return Task {
            await suspension.value
            endBackgroundTime()
        }
    }

    /// Connect again after the background if there was a connection before it,
    /// and if its end left nothing that the user has to look at first.
    @discardableResult
    func handleScenePhaseActive() -> Task<Void, Never> {
        activate()
        return enqueueSceneLifecycle { model in
            await model.restoreRadioAfterBackground()
        }
    }

    func reloadCatalog() {
        catalogTask?.cancel()
        catalogLoadState = .loading
        catalogTask = Task { @MainActor [weak self, catalogProvider] in
            do {
                let loaded = try await catalogProvider.catalog()
                guard !Task.isCancelled else { return }
                self?.catalog = loaded
                self?.catalogLoadState = .ready
            } catch is CancellationError {
                return
            } catch {
                self?.catalogLoadState = .failed(error.localizedDescription)
            }
        }
    }

    var selectedRadioEndpoint: RadioEndpoint? {
        guard let selectedRadioEndpointID else { return nil }
        return radioEndpoints.first { $0.id == selectedRadioEndpointID }
    }

    var canSelectRadioEndpoint: Bool {
        guard !isRadioOperationInFlight else {
            return false
        }
        switch radioState.connection {
        case .disconnected, .failed:
            if radioEndpointRefreshState.isRefreshing {
                return radioEndpoints.contains { $0.transport == .usb }
            }
            return true
        case .connecting, .connected:
            return false
        }
    }

    /// During optional Bluetooth inventory, already validated USB rows remain
    /// safe to select. Bluetooth rows wait for the fresh paired snapshot so a
    /// stale address cannot race helper discovery.
    func canSelectRadioEndpoint(id: String) -> Bool {
        guard canSelectRadioEndpoint,
              let endpoint = radioEndpoints.first(where: { $0.id == id }) else {
            return false
        }
        return !radioEndpointRefreshState.isRefreshing
            || endpoint.transport == .usb
    }

    /// A previously validated exact endpoint remains connectable while an
    /// optional discovery refresh is still inventorying Bluetooth devices.
    /// Discovery may enrich the picker later, but never delays USB control.
    var canConnectSelectedRadioEndpoint: Bool {
        guard !isRadioOperationInFlight,
              !isEndingConnection,
              let selectedRadioEndpointID,
              let endpoint = radioEndpoints.first(
                where: { $0.id == selectedRadioEndpointID }
              ) else {
            return false
        }
        if radioEndpointRefreshState.isRefreshing,
           endpoint.transport == .bluetooth {
            return false
        }
        switch radioState.connection {
        case .disconnected, .failed:
            return true
        case .connecting, .connected:
            return false
        }
    }

    var radioEndpointRefreshError: String? {
        guard case .failed(let message) = radioEndpointRefreshState else { return nil }
        return message
    }

    func selectRadioEndpoint(id: String) {
        guard canSelectRadioEndpoint(id: id) else {
            return
        }
        userSelectedRadioEndpointID = id
        selectedRadioEndpointID = id
    }

    /// Replace the endpoint list from one complete platform snapshot.
    ///
    /// A refresh preserves the current stable identifier when it remains
    /// available. Failed or malformed snapshots leave the last usable list
    /// and selection intact.
    @discardableResult
    func refreshRadioEndpoints() -> Task<Void, Never> {
        guard !isRadioOperationInFlight else { return Task {} }
        switch radioState.connection {
        case .disconnected, .failed:
            break
        case .connecting, .connected:
            return Task {}
        }

        radioEndpointRefreshTask?.cancel()
        radioEndpointRefreshSequence &+= 1
        let sequence = radioEndpointRefreshSequence
        radioEndpointRefreshState = .refreshing
        let task = Task { @MainActor [weak self, radioEndpointSelector] in
            do {
                let snapshot = try await radioEndpointSelector.refreshEndpoints()
                try Task.checkCancellation()
                guard let self, self.radioEndpointRefreshSequence == sequence else { return }
                let validated = try Self.validateRadioEndpoints(snapshot.endpoints)
                let retainedUserSelection = self.userSelectedRadioEndpointID.flatMap { selected in
                    validated.contains(where: { $0.id == selected }) ? selected : nil
                }
                self.userSelectedRadioEndpointID = retainedUserSelection
                self.radioEndpoints = validated
                self.selectedRadioEndpointID = retainedUserSelection
                    ?? Self.automaticRadioEndpointID(in: validated)
                self.radioEndpointRefreshState = .ready
                self.radioEndpointDiscoveryWarning = snapshot.warning
                self.pairedBluetoothDeviceCount = snapshot.pairedBluetoothDeviceCount
                self.refreshCATRecoveryOfferAvailability()
                self.refreshIFDSPDVGatewayRecoveryOfferAvailability()
                self.radioEndpointRefreshTask = nil
            } catch is CancellationError {
                guard let self, self.radioEndpointRefreshSequence == sequence else { return }
                self.radioEndpointRefreshState = self.radioEndpoints.isEmpty ? .idle : .ready
                self.radioEndpointRefreshTask = nil
                return
            } catch {
                guard let self, self.radioEndpointRefreshSequence == sequence else { return }
                self.radioEndpointRefreshState = .failed(message: error.localizedDescription)
                self.radioEndpointDiscoveryWarning = nil
                self.pairedBluetoothDeviceCount = nil
                self.radioEndpointRefreshTask = nil
            }
        }
        radioEndpointRefreshTask = task
        return task
    }

    /// Connect to the selected radio. `keepsMessage` leaves an error in view that
    /// the user has not read yet.
    func connectRadio(keepsMessage: Bool = false) async {
        guard !isRadioOperationInFlight, !isEndingConnection else { return }
        isRadioOperationInFlight = true
        if !keepsMessage { operationError = nil }
        catRecoveryAlert = nil
        ifDSPDVGatewayRecoveryAlert = nil
        aprsDVGatewayRecoveryAlert = nil
        aprsController.discardAPRSDVGatewayRecovery()
        radioConnectionActivity = .connection
        let connectionTask = Task { @MainActor [weak self] in
            guard let self else { throw CancellationError() }
            guard let selectedRadioEndpointID = self.selectedRadioEndpointID else {
                throw self.radioEndpoints.isEmpty
                    ? RadioEndpointSelectionError.noEndpoints
                    : RadioEndpointSelectionError.noSelection
            }
            guard let endpoint = self.radioEndpoints.first(
                where: { $0.id == selectedRadioEndpointID }
            ) else {
                throw RadioEndpointSelectionError.invalidEndpoint(
                    id: selectedRadioEndpointID
                )
            }
            if self.radioEndpointRefreshState.isRefreshing,
               endpoint.transport == .bluetooth {
                throw RadioEndpointSelectionError.refreshInProgress
            }
            try await self.radioEndpointSelector.selectEndpoint(
                id: selectedRadioEndpointID
            )
            try Task.checkCancellation()
            try await self.radioController.connect()
        }
        radioConnectionTask = connectionTask
        defer {
            radioConnectionTask = nil
            radioConnectionActivity = nil
            isRadioOperationInFlight = false
        }
        do {
            try await withTaskCancellationHandler {
                try await connectionTask.value
            } onCancel: {
                connectionTask.cancel()
            }
            await synchronizeSelectedRadioEndpoint()
            radioState = radioController.currentState
            reloadCatalog()
        } catch RadioControllerError.usbMmdvmMode {
            radioState = radioController.currentState
            catRecoveryAlert = .usbMmdvmMode(
                automaticRecoveryAvailable:
                    radioController.automaticCATRecoveryAvailable
                    && hasFreshPairedBluetoothDevice,
                bluetoothFallbackAvailable:
                    radioController.bluetoothCATFallbackAvailable
                    && hasFreshPairedBluetoothDevice
            )
        } catch RadioControllerError.bluetoothMmdvmMode {
            radioState = radioController.currentState
            catRecoveryAlert = .bluetoothMmdvmMode(
                usbFallbackAvailable:
                    radioController.usbCATFallbackAvailable
                    && hasFreshUSBEndpoint,
                automaticBluetoothCATRoutingAvailable:
                    radioController.automaticBluetoothCATRoutingAvailable
                    && hasFreshUSBEndpoint
            )
        } catch is CancellationError {
            catRecoveryAlert = nil
            radioState = radioController.currentState
        } catch {
            show(error)
        }
    }

    /// Runs the explicitly approved Menu 650 inspection, changes it only when
    /// needed, proves the same radio over USB-C, and resumes the interrupted
    /// IF-DSP start exactly once.
    func inspectDVGatewayAndStartIFDSP() async {
        guard !isRadioOperationInFlight, !isIFDSPOperationInFlight else { return }
        guard radioController.automaticIFDSPDVGatewayRecoveryAvailable else {
            ifDSPDVGatewayRecoveryAlert = .failed(
                message: Self.connectionsChanged
            )
            return
        }

        ifDSPDVGatewayRecoveryAlert = nil
        operationError = nil
        isRadioOperationInFlight = true
        radioConnectionActivity = .ifDSPGatewayRecovery
        let cancellationGeneration = radioConnectionCancellationGeneration
        let recoveryTask = Task { @MainActor [radioController] in
            try await radioController.disableDVGatewayAndReconnectForIFDSP()
        }
        radioConnectionTask = recoveryTask

        do {
            try await withTaskCancellationHandler {
                try await recoveryTask.value
            } onCancel: {
                recoveryTask.cancel()
            }
            await synchronizeSelectedRadioEndpoint()
            radioState = radioController.currentState
            reloadCatalog()
            radioConnectionTask = nil
            radioConnectionActivity = nil
            isRadioOperationInFlight = false
            // It can have been stopped after its last step.
            guard radioConnectionCancellationGeneration == cancellationGeneration else { return }
            await startIFDSP()
        } catch is CancellationError {
            radioConnectionTask = nil
            radioConnectionActivity = nil
            isRadioOperationInFlight = false
            ifDSPDVGatewayRecoveryAlert = nil
            radioState = radioController.currentState
        } catch {
            radioConnectionTask = nil
            radioConnectionActivity = nil
            isRadioOperationInFlight = false
            radioState = radioController.currentState
            if radioConnectionCancellationGeneration == cancellationGeneration {
                ifDSPDVGatewayRecoveryAlert = .failed(
                    message: error.localizedDescription
                )
            }
        }
    }

    /// Why a button of an alert does nothing any more.
    private static let connectionsChanged =
        "The connections have changed, so Azimuth cannot do this any more. No setting was changed. Connect again."

    private static func validInitialEndpoints(
        _ endpoints: [RadioEndpoint]
    ) -> [RadioEndpoint] {
        (try? validateRadioEndpoints(endpoints)) ?? []
    }

    /// Choose a useful endpoint only when the user has not made a valid
    /// selection. USB remains the first automatic choice when attached. On a
    /// Bluetooth-only Mac, prefer the radio's stock paired name instead of an
    /// unrelated device which happens to sort first. This is presentation
    /// policy only; connection-time CAT qualification still proves TH-D75
    /// identity before the endpoint is accepted.
    private static func automaticRadioEndpointID(
        in endpoints: [RadioEndpoint]
    ) -> String? {
        if let usb = endpoints.first(where: { $0.transport == .usb }) {
            return usb.id
        }
        if let stockNamedBluetooth = endpoints.first(where: {
            $0.transport == .bluetooth
                && $0.name.caseInsensitiveCompare("TH-D75") == .orderedSame
        }) {
            return stockNamedBluetooth.id
        }
        return endpoints.first?.id
    }

    private static func validateRadioEndpoints(
        _ endpoints: [RadioEndpoint]
    ) throws -> [RadioEndpoint] {
        var identifiers: Set<String> = []
        for endpoint in endpoints {
            guard !endpoint.id.isEmpty, !endpoint.name.isEmpty else {
                throw RadioEndpointSelectionError.malformedEndpoint
            }
            guard identifiers.insert(endpoint.id).inserted else {
                throw RadioEndpointSelectionError.duplicateEndpoint(id: endpoint.id)
            }
        }
        return endpoints
    }

    func restoreCATFromUSBMMDVM() async {
        guard !isRadioOperationInFlight else { return }
        guard radioController.automaticCATRecoveryAvailable,
              hasFreshPairedBluetoothDevice else {
            catRecoveryAlert = .recoveryFailed(
                message: Self.connectionsChanged
            )
            return
        }

        catRecoveryAlert = nil
        operationError = nil
        isRadioOperationInFlight = true
        radioConnectionActivity = .menu650Recovery
        let cancellationGeneration = radioConnectionCancellationGeneration
        let recoveryTask = Task { @MainActor [radioController] in
            try await radioController.restoreCATFromUSBMMDVM()
        }
        radioConnectionTask = recoveryTask
        defer {
            radioConnectionTask = nil
            radioConnectionActivity = nil
            isRadioOperationInFlight = false
        }
        do {
            try await withTaskCancellationHandler {
                try await recoveryTask.value
            } onCancel: {
                recoveryTask.cancel()
            }
            await synchronizeSelectedRadioEndpoint()
            radioState = radioController.currentState
            reloadCatalog()
        } catch is CancellationError {
            catRecoveryAlert = radioConnectionCancellationGeneration
                == cancellationGeneration
                ? pendingUSBMMDVMRecoveryOffer()
                : nil
            radioState = radioController.currentState
        } catch {
            catRecoveryAlert = usbMMDVMRecoveryFailureAlert(error: error)
            if error is AzimuthBluetoothAuthorizationError {
                radioEndpointDiscoveryWarning = error.localizedDescription
            }
            radioState = radioController.currentState
        }
    }

    func connectViaBluetoothFromUSBMMDVM() async {
        guard !isRadioOperationInFlight else { return }
        guard radioController.bluetoothCATFallbackAvailable,
              hasFreshPairedBluetoothDevice else {
            catRecoveryAlert = .recoveryFailed(
                message: Self.connectionsChanged
            )
            return
        }

        catRecoveryAlert = nil
        operationError = nil
        isRadioOperationInFlight = true
        radioConnectionActivity = .bluetoothHandoff
        let cancellationGeneration = radioConnectionCancellationGeneration
        let recoveryTask = Task { @MainActor [radioController] in
            try await radioController.connectViaBluetoothFromUSBMMDVM()
        }
        radioConnectionTask = recoveryTask
        defer {
            radioConnectionTask = nil
            radioConnectionActivity = nil
            isRadioOperationInFlight = false
        }
        do {
            try await withTaskCancellationHandler {
                try await recoveryTask.value
            } onCancel: {
                recoveryTask.cancel()
            }
            await synchronizeSelectedRadioEndpoint()
            radioState = radioController.currentState
            reloadCatalog()
        } catch is CancellationError {
            catRecoveryAlert = radioConnectionCancellationGeneration
                == cancellationGeneration
                ? pendingUSBMMDVMRecoveryOffer()
                : nil
            radioState = radioController.currentState
        } catch {
            catRecoveryAlert = usbMMDVMRecoveryFailureAlert(error: error)
            if error is AzimuthBluetoothAuthorizationError {
                radioEndpointDiscoveryWarning = error.localizedDescription
            }
            radioState = radioController.currentState
        }
    }

    func connectViaUSBFromBluetoothMMDVM() async {
        guard !isRadioOperationInFlight else { return }
        guard radioController.usbCATFallbackAvailable,
              hasFreshUSBEndpoint else {
            catRecoveryAlert = .recoveryFailed(
                message: Self.connectionsChanged
            )
            return
        }

        catRecoveryAlert = nil
        operationError = nil
        isRadioOperationInFlight = true
        radioConnectionActivity = .usbHandoff
        let cancellationGeneration = radioConnectionCancellationGeneration
        let handoffTask = Task { @MainActor [radioController] in
            try await radioController.connectViaUSBFromBluetoothMMDVM()
        }
        radioConnectionTask = handoffTask
        defer {
            radioConnectionTask = nil
            radioConnectionActivity = nil
            isRadioOperationInFlight = false
        }
        do {
            try await withTaskCancellationHandler {
                try await handoffTask.value
            } onCancel: {
                handoffTask.cancel()
            }
            await synchronizeSelectedRadioEndpoint()
            radioState = radioController.currentState
            reloadCatalog()
        } catch is CancellationError {
            catRecoveryAlert = radioConnectionCancellationGeneration
                == cancellationGeneration
                ? pendingBluetoothMMDVMRecoveryOffer()
                : nil
            radioState = radioController.currentState
        } catch {
            catRecoveryAlert = bluetoothMMDVMRecoveryFailureAlert(error: error)
            radioState = radioController.currentState
        }
    }

    /// Let DV Gateway mode use USB-C on the TH-D75 there, so that the radio
    /// takes commands over Bluetooth again.
    ///
    /// If nothing tells that it is the radio that answered over Bluetooth, an
    /// alert asks the user. The answer is a second call with the serial number
    /// from that alert.
    func routeDVGatewayToUSBCAndReconnectBluetooth(
        confirmedRadioSerialNumber: String? = nil
    ) async {
        guard !isRadioOperationInFlight else { return }
        guard radioController.automaticBluetoothCATRoutingAvailable,
              hasFreshUSBEndpoint else {
            catRecoveryAlert = .recoveryFailed(
                message: Self.connectionsChanged
            )
            return
        }

        catRecoveryAlert = nil
        operationError = nil
        isRadioOperationInFlight = true
        radioConnectionActivity = .gatewayRoutingRecovery
        let cancellationGeneration = radioConnectionCancellationGeneration
        let routingTask = Task { @MainActor [radioController] in
            try await radioController.routeDVGatewayToUSBCAndReconnectBluetooth(
                confirmedRadioSerialNumber: confirmedRadioSerialNumber
            )
        }
        radioConnectionTask = routingTask
        defer {
            radioConnectionTask = nil
            radioConnectionActivity = nil
            isRadioOperationInFlight = false
        }
        do {
            try await withTaskCancellationHandler {
                try await routingTask.value
            } onCancel: {
                routingTask.cancel()
            }
            await synchronizeSelectedRadioEndpoint()
            radioState = radioController.currentState
            reloadCatalog()
        } catch RadioControllerError.gatewayRoutingNeedsConfirmation(
            let radioSerialNumber
        ) {
            catRecoveryAlert = radioConnectionCancellationGeneration
                == cancellationGeneration
                ? .confirmGatewayRouting(
                    radioSerialNumber: radioSerialNumber,
                    bluetoothConnection: selectedRadioEndpoint?.displayName ?? "TH-D75"
                )
                : nil
            radioState = radioController.currentState
        } catch is CancellationError {
            catRecoveryAlert = radioConnectionCancellationGeneration
                == cancellationGeneration
                ? pendingBluetoothMMDVMRecoveryOffer()
                : nil
            radioState = radioController.currentState
        } catch {
            catRecoveryAlert = bluetoothMMDVMRecoveryFailureAlert(error: error)
            radioState = radioController.currentState
        }
    }

    /// Stop the current connection, handoff, or approved recovery and wait
    /// until its transport/native cleanup has finished before publishing the
    /// disconnected state.
    func cancelRadioConnection() async {
        guard let activity = radioConnectionActivity else { return }
        radioConnectionCancellationGeneration &+= 1
        let connectionTask = radioConnectionTask
        connectionTask?.cancel()
        await radioController.disconnect()
        do {
            try await connectionTask?.value
            catRecoveryAlert = nil
            aprsDVGatewayRecoveryAlert = nil
        } catch is CancellationError,
                RadioControllerError.gatewayRoutingNeedsConfirmation {
            catRecoveryAlert = nil
            aprsDVGatewayRecoveryAlert = nil
        } catch {
            if activity == .ifDSPGatewayRecovery {
                ifDSPDVGatewayRecoveryAlert = .failed(
                    message: error.localizedDescription
                )
            } else if activity == .aprsGatewayRecovery {
                aprsDVGatewayRecoveryAlert = .failed(
                    message: error.localizedDescription
                )
            } else if activity.mayChangePersistentRadioConfiguration {
                // A late cancellation can finish an approved Menu 650 or
                // Menu 985 operation before it stops reconnect. Preserve that
                // truthful outcome.
                catRecoveryAlert = .recoveryFailed(message: error.localizedDescription)
            }
            if activity.mayChangePersistentRadioConfiguration {
                failedChange = error.localizedDescription
            }
        }
        operationError = nil
        synchronizeIFDSPModeState()
        showConnectionProblem()
    }

    func dismissCATRecoveryAlert() {
        catRecoveryAlert = nil
    }

    func dismissIFDSPDVGatewayRecoveryAlert() {
        ifDSPDVGatewayRecoveryAlert = nil
    }

    private func refreshCATRecoveryOfferAvailability() {
        let automatic = radioController.automaticCATRecoveryAvailable
            && hasFreshPairedBluetoothDevice
        let bluetooth = radioController.bluetoothCATFallbackAvailable
            && hasFreshPairedBluetoothDevice
        let usb = radioController.usbCATFallbackAvailable
            && hasFreshUSBEndpoint
        let bluetoothRouting = radioController.automaticBluetoothCATRoutingAvailable
            && hasFreshUSBEndpoint
        switch catRecoveryAlert {
        case .usbMmdvmMode:
            catRecoveryAlert = .usbMmdvmMode(
                automaticRecoveryAvailable: automatic,
                bluetoothFallbackAvailable: bluetooth
            )
        case .bluetoothMmdvmMode:
            catRecoveryAlert = .bluetoothMmdvmMode(
                usbFallbackAvailable: usb,
                automaticBluetoothCATRoutingAvailable: bluetoothRouting
            )
        case .recoveryFailed(let message, _, _, _, _):
            catRecoveryAlert = .recoveryFailed(
                message: message,
                automaticRecoveryAvailable: automatic,
                bluetoothFallbackAvailable: bluetooth,
                usbFallbackAvailable: usb,
                automaticBluetoothCATRoutingAvailable: bluetoothRouting
            )
        case .confirmGatewayRouting, nil:
            break
        }
    }

    private func refreshIFDSPDVGatewayRecoveryOfferAvailability() {
        guard case .offer = ifDSPDVGatewayRecoveryAlert else { return }
        ifDSPDVGatewayRecoveryAlert = .offer(
            automaticRecoveryAvailable:
                radioController.automaticIFDSPDVGatewayRecoveryAvailable
        )
    }

    private func pendingBluetoothMMDVMRecoveryOffer() -> RadioCATRecoveryAlert? {
        let usb = radioController.usbCATFallbackAvailable
            && hasFreshUSBEndpoint
        let routing = radioController.automaticBluetoothCATRoutingAvailable
            && hasFreshUSBEndpoint
        guard usb || routing else { return nil }
        return .bluetoothMmdvmMode(
            usbFallbackAvailable: usb,
            automaticBluetoothCATRoutingAvailable: routing
        )
    }

    private func pendingUSBMMDVMRecoveryOffer() -> RadioCATRecoveryAlert? {
        let automatic = radioController.automaticCATRecoveryAvailable
            && hasFreshPairedBluetoothDevice
        let bluetooth = radioController.bluetoothCATFallbackAvailable
            && hasFreshPairedBluetoothDevice
        guard automatic || bluetooth else { return nil }
        return .usbMmdvmMode(
            automaticRecoveryAvailable: automatic,
            bluetoothFallbackAvailable: bluetooth
        )
    }

    private func usbMMDVMRecoveryFailureAlert(
        error: Error
    ) -> RadioCATRecoveryAlert {
        let automatic = radioController.automaticCATRecoveryAvailable
            && hasFreshPairedBluetoothDevice
        let bluetooth = radioController.bluetoothCATFallbackAvailable
            && hasFreshPairedBluetoothDevice
        return .recoveryFailed(
            message: error.localizedDescription,
            automaticRecoveryAvailable: automatic,
            bluetoothFallbackAvailable: bluetooth
        )
    }

    private func bluetoothMMDVMRecoveryFailureAlert(
        error: Error
    ) -> RadioCATRecoveryAlert {
        let usb = radioController.usbCATFallbackAvailable
            && hasFreshUSBEndpoint
        let routing = radioController.automaticBluetoothCATRoutingAvailable
            && hasFreshUSBEndpoint
        return .recoveryFailed(
            message: error.localizedDescription,
            usbFallbackAvailable: usb,
            automaticBluetoothCATRoutingAvailable: routing
        )
    }

    /// Whether Disconnect does something now. It does not cut off a change of the
    /// radio; the dashboard ends for it.
    var canDisconnect: Bool {
        !isIFDSPOperationInFlight && !isEndingConnection
            && (!isRadioOperationInFlight || dashboardPhase != .inactive)
    }

    func disconnectRadio() async {
        guard canDisconnect else { return }
        stopDashboard()
        await dashboardTask?.value
        guard !isRadioOperationInFlight, !isIFDSPOperationInFlight else { return }
        catRecoveryAlert = nil
        ifDSPDVGatewayRecoveryAlert = nil
        aprsDVGatewayRecoveryAlert = nil
        aprsController.discardAPRSDVGatewayRecovery()
        isRadioOperationInFlight = true
        defer { isRadioOperationInFlight = false }
        let ending = connectionEndings
        if let problem = await stopIFDSPStreamAndRestoreRadio().problem,
           ending == connectionEndings {
            operationError = problem
            if ifDSPModeState.reservesRadioState { return }
        }
        await endConnection()
        synchronizeIFDSPModeState()
        showConnectionProblem()
    }

    /// End the connection, if there is one. If it has failed, its message stays.
    private func endConnection() async {
        switch radioController.currentState.connection {
        case .connecting, .connected: await radioController.disconnect()
        case .disconnected, .failed: break
        }
    }

    /// Show why the connection has failed, or what its end has left in the
    /// radio. Returns whether there is something.
    ///
    /// An operation can succeed and lose the connection after that. Its own
    /// error, if it has one, names the lost connection too.
    @discardableResult
    private func showConnectionProblem() -> Bool {
        radioState = radioController.currentState
        guard case .failed(let message) = radioState.connection else { return false }
        operationError = message
        return true
    }

    private func synchronizeSelectedRadioEndpoint() async {
        guard let endpoint = await radioEndpointSelector.selectedEndpoint(),
              !endpoint.id.isEmpty,
              !endpoint.name.isEmpty else {
            return
        }
        let synchronizedUserSelection = userSelectedRadioEndpointID
            == selectedRadioEndpointID
        if let index = radioEndpoints.firstIndex(where: { $0.id == endpoint.id }) {
            var synchronized = radioEndpoints
            synchronized[index] = endpoint
            guard let validated = try? Self.validateRadioEndpoints(synchronized) else {
                return
            }
            radioEndpoints = validated
            selectedRadioEndpointID = endpoint.id
            if synchronizedUserSelection {
                userSelectedRadioEndpointID = endpoint.id
            }
            return
        }
        guard let validated = try? Self.validateRadioEndpoints(
            radioEndpoints + [endpoint]
        ) else {
            return
        }
        radioEndpoints = validated
        selectedRadioEndpointID = endpoint.id
        if synchronizedUserSelection {
            userSelectedRadioEndpointID = endpoint.id
        }
    }

    func startAPRS(_ configuration: APRSSessionConfiguration) async {
        guard !isAPRSOperationInFlight, !isRadioOperationInFlight else { return }
        isAPRSOperationInFlight = true
        operationError = nil
        aprsDVGatewayRecoveryAlert = nil
        defer { isAPRSOperationInFlight = false }
        do {
            try await aprsController.startAPRS(configuration)
            aprsState = aprsController.currentAPRSState
            radioState = radioController.currentState
        } catch RadioControllerError.aprsDVGatewayRecoveryRequired {
            operationError = nil
            aprsState = aprsController.currentAPRSState
            radioState = radioController.currentState
            aprsDVGatewayRecoveryAlert = .offer(
                connectionName: aprsControlConnectionName,
                automaticRecoveryAvailable:
                    aprsController.automaticAPRSDVGatewayRecoveryAvailable
            )
        } catch {
            aprsState = aprsController.currentAPRSState
            show(error)
        }
    }

    /// Runs the one approved, AE-bound recovery on the current CAT actor,
    /// reconnects the exact selected endpoint, and retries the retained APRS
    /// configuration once. A second current-mode refusal becomes a dismiss-only
    /// failure and cannot recreate the consent offer.
    func inspectDVGatewayAndRetryAPRS() async {
        guard !isRadioOperationInFlight, !isAPRSOperationInFlight else { return }
        guard aprsController.automaticAPRSDVGatewayRecoveryAvailable else {
            aprsDVGatewayRecoveryAlert = .failed(
                message: RadioControllerError.connectionChangedBeforeAPRS.localizedDescription
            )
            return
        }

        aprsDVGatewayRecoveryAlert = nil
        operationError = nil
        isRadioOperationInFlight = true
        isAPRSOperationInFlight = true
        radioConnectionActivity = .aprsGatewayRecovery
        let cancellationGeneration = radioConnectionCancellationGeneration
        let recoveryTask = Task { @MainActor [aprsController] in
            try await aprsController.recoverDVGatewayAndRetryAPRS()
        }
        radioConnectionTask = recoveryTask
        defer {
            radioConnectionTask = nil
            radioConnectionActivity = nil
            isRadioOperationInFlight = false
            isAPRSOperationInFlight = false
        }

        do {
            try await withTaskCancellationHandler {
                try await recoveryTask.value
            } onCancel: {
                recoveryTask.cancel()
            }
            await synchronizeSelectedRadioEndpoint()
            aprsState = aprsController.currentAPRSState
            radioState = radioController.currentState
            reloadCatalog()
        } catch is CancellationError {
            aprsDVGatewayRecoveryAlert = nil
            aprsState = aprsController.currentAPRSState
            radioState = radioController.currentState
        } catch {
            aprsState = aprsController.currentAPRSState
            radioState = radioController.currentState
            if radioConnectionCancellationGeneration == cancellationGeneration {
                aprsDVGatewayRecoveryAlert = .failed(
                    message: error.localizedDescription
                )
            }
        }
    }

    func dismissAPRSDVGatewayRecoveryAlert() {
        aprsController.discardAPRSDVGatewayRecovery()
        aprsDVGatewayRecoveryAlert = nil
    }

    /// SwiftUI closes an alert after either button action. Hiding that
    /// presentation must not discard the one-use proof before an approved
    /// recovery task gets scheduled; only the explicit cancel action discards
    /// the proof.
    func hideAPRSDVGatewayRecoveryAlertPresentation() {
        aprsDVGatewayRecoveryAlert = nil
    }

    private var aprsControlConnectionName: String {
        if case .connected(_, let transport) = radioState.connection {
            return transport
        }
        return selectedRadioEndpoint?.transport.title ?? "radio"
    }

    func stopAPRS() async {
        guard !isAPRSOperationInFlight else { return }
        isAPRSOperationInFlight = true
        operationError = nil
        defer { isAPRSOperationInFlight = false }
        do {
            try await aprsController.stopAPRS()
            aprsState = aprsController.currentAPRSState
            showConnectionProblem()
        } catch {
            aprsState = aprsController.currentAPRSState
            show(error)
        }
    }

    func sendAPRSMessage(
        addressee: String,
        text: String,
        messageID: String?
    ) async throws -> APRSActivity {
        try await transmit {
            try await aprsController.sendAPRSMessage(
                addressee: addressee,
                text: text,
                messageID: messageID
            )
        }
    }

    func sendAPRSPosition(
        latitude: Double,
        longitude: Double,
        comment: String
    ) async throws -> APRSActivity {
        try await transmit {
            try await aprsController.sendAPRSPosition(
                latitude: latitude,
                longitude: longitude,
                comment: comment
            )
        }
    }

    /// Send one packet. Whoever asked for it shows the error.
    private func transmit(
        _ send: @MainActor () async throws -> APRSActivity
    ) async throws -> APRSActivity {
        guard !isAPRSOperationInFlight else {
            throw RadioControllerError.operationFailed(
                "Azimuth is still busy with APRS. This packet was not sent. Wait until this has ended, then send it again."
            )
        }
        isAPRSOperationInFlight = true
        operationError = nil
        defer {
            aprsState = aprsController.currentAPRSState
            radioState = radioController.currentState
            isAPRSOperationInFlight = false
        }
        do {
            return try await send()
        } catch {
            failedChange = error.localizedDescription
            throw error
        }
    }

    /// Start IF-DSP: find the USB audio input of the connected radio, set up
    /// Band B, then take samples from this input only. If the audio does not
    /// start, the radio gets its own settings back.
    func startIFDSP() async {
        guard !isIFDSPOperationInFlight, !isRadioOperationInFlight else { return }
        guard radioState.connection.isConnected else {
            operationError = "Connect to the radio over Bluetooth or USB-C, then start IF-DSP."
            return
        }
        guard !ifDSPModeState.reservesRadioState else {
            operationError = "IF-DSP has not ended yet. End it, then start it again."
            return
        }
        isIFDSPOperationInFlight = true
        operationError = nil
        defer {
            isIFDSPOperationInFlight = false
            radioState = radioController.currentState
        }
        // Azimuth itself can end the connection during every step.
        let ending = connectionEndings
        func requireSameConnection() throws {
            try Task.checkCancellation()
            guard ending == connectionEndings else { throw CancellationError() }
        }

        var audioPreflightCompleted = false
        do {
            let preparedAudioInput: IFDSPPreparedAudioInput
            if let inputProof = radioController.currentIFDSPUSBInputProof {
                guard let prepared = await ifDSPStream.preflight(
                    inputProof: inputProof
                ) else {
                    synchronizeIFDSPStreamState()
                    let audioFailure = ifDSPStartFailureDescription(ifDSPState)
                    ifDSPStream.stop()
                    synchronizeIFDSPStreamState()
                    guard !Task.isCancelled, ending == connectionEndings else { return }
                    operationError = audioFailure
                    return
                }
                preparedAudioInput = prepared
                audioPreflightCompleted = true
                synchronizeIFDSPStreamState()
                guard !Task.isCancelled, ending == connectionEndings else {
                    ifDSPStream.stop()
                    synchronizeIFDSPStreamState()
                    return
                }
            } else {
                // Without USB-C there is no USB audio input to look for. Here
                // the controller throws the offer to turn DV Gateway off
                // before it changes anything. It does not return.
                _ = try await ifDSPModeController.prepareIFDSPMode()
                synchronizeIFDSPModeState()
                show(
                    await restoreRadioAfterIFDSP(),
                    after: "IF-DSP did not start, because Azimuth did not find the USB audio input of the connected radio.",
                    since: ending
                )
                return
            }

            _ = try await ifDSPModeController.prepareIFDSPMode()
            synchronizeIFDSPModeState()
            try requireSameConnection()

            await ifDSPStream.start(preparedInput: preparedAudioInput)
            synchronizeIFDSPStreamState()
            try requireSameConnection()
            guard ifDSPState.isStreaming else {
                let audioFailure = ifDSPStartFailureDescription(ifDSPState)
                ifDSPStream.stop()
                synchronizeIFDSPStreamState()
                show(await restoreRadioAfterIFDSP(), after: audioFailure, since: ending)
                return
            }
        } catch RadioControllerError.ifDspDVGatewayRecoveryRequired {
            if audioPreflightCompleted {
                ifDSPStream.stop()
                synchronizeIFDSPStreamState()
            }
            synchronizeIFDSPModeState()
            operationError = nil
            ifDSPDVGatewayRecoveryAlert = .offer(
                automaticRecoveryAvailable:
                    radioController.automaticIFDSPDVGatewayRecoveryAvailable
            )
        } catch {
            ifDSPStream.stop()
            synchronizeIFDSPStreamState()
            synchronizeIFDSPModeState()
            guard ending == connectionEndings else { return }
            // If the start left settings changed, its error says so. That is
            // out of date once the radio has them back, so it is not shown.
            let failure = ifDSPModeState.reservesRadioState
                ? "IF-DSP did not start."
                : Self.describe(error)
            let end = await restoreRadioAfterIFDSP()
            guard ending == connectionEndings else { return }
            operationError = end.description(after: failure)
            if case .restored = end {
                operationError?.append(
                    " Show both bands in VFO mode on the radio, then start IF-DSP again."
                )
            }
        }
    }

    /// Stop the audio, then put the settings of the radio back.
    func stopIFDSP() async {
        guard !isIFDSPOperationInFlight else { return }
        isIFDSPOperationInFlight = true
        operationError = nil
        defer {
            isIFDSPOperationInFlight = false
            radioState = radioController.currentState
        }
        let ending = connectionEndings
        if let problem = await stopIFDSPStreamAndRestoreRadio().problem,
           ending == connectionEndings {
            operationError = problem
        }
    }

    func retuneIFDSP(to frequencyHz: UInt32) async {
        guard !isIFDSPOperationInFlight else { return }
        guard case .active = ifDSPModeState else {
            operationError = "IF-DSP is not running. Start it before you tune Band B."
            return
        }

        isIFDSPOperationInFlight = true
        operationError = nil
        defer {
            isIFDSPOperationInFlight = false
            radioState = radioController.currentState
        }
        let ending = connectionEndings
        do {
            _ = try await ifDSPModeController.retuneIFDSP(to: frequencyHz)
            synchronizeIFDSPModeState()
            synchronizeIFDSPStreamState()
            if !ifDSPState.isStreaming, ending == connectionEndings {
                let interruption = ifDSPStreamInterruptionDescription(ifDSPState)
                show(await stopIFDSPStreamAndRestoreRadio(), after: interruption, since: ending)
            }
        } catch {
            synchronizeIFDSPModeState()
            guard ending == connectionEndings else { return }
            // As after a failed start: the error can be out of date.
            let failure = ifDSPModeState.reservesRadioState
                ? "Band B was not tuned, and IF-DSP has ended."
                : Self.describe(error)
            show(await stopIFDSPStreamAndRestoreRadio(), after: failure, since: ending)
        }
    }

    func configureIFDSP(_ configuration: IFDSPConfiguration) async {
        operationError = nil
        await ifDSPStream.setConfiguration(configuration)
        ifDSPState = ifDSPStream.currentState
        ifDSPConfiguration = ifDSPStream.configuration
        ifDSPMonitoringState = ifDSPStream.monitoringState
    }

    func refreshRadioScreen() async {
        guard !isRadioOperationInFlight else { return }
        isRadioOperationInFlight = true
        operationError = nil
        defer { isRadioOperationInFlight = false }
        do {
            try await radioController.refreshScreen()
            radioState = radioController.currentState
        } catch {
            show(error)
        }
    }

    func refreshRadioSettings() async {
        guard !isRadioOperationInFlight else { return }
        isRadioOperationInFlight = true
        operationError = nil
        defer { isRadioOperationInFlight = false }
        do {
            try await radioController.refreshSettings()
            showConnectionProblem()
        } catch {
            show(error)
        }
    }

    var canOperateRadioTools: Bool {
        !sceneIsBackgrounded && radioState.connection.isConnected && radioState.capabilities.frontPanelControl.isAvailable
            && !isBusyWithRadio
            && !ifDSPModeState.reservesRadioState && !aprsState.status.phase.ownsSerialLink
    }

    func startDashboard() {
        guard route == .radio, canOperateRadioTools, dashboardPhase == .inactive else { return }
        isRadioOperationInFlight = true
        operationError = nil
        dashboardPhase = .starting
        radioTrack.observe(nil)
        dashboardTask = Task { @MainActor [weak self, radioController] in
            defer { self?.finishDashboard() }
            guard !Task.isCancelled else { return }
            do {
                try await radioController.monitorDashboard { [weak self] reading in
                    guard let self, dashboardPhase == .starting || dashboardPhase == .monitoring else { return }
                    dashboardReading = reading
                    radioTrack.observe(reading.position)
                    dashboardPhase = .monitoring
                }
                self?.showConnectionProblem()
            } catch {
                self?.show(error)
            }
        }
    }

    private func finishDashboard() {
        dashboardTask = nil
        dashboardReading = nil
        dashboardPhase = .inactive
        radioState = radioController.currentState
        isRadioOperationInFlight = false
    }

    func clearRadioTrack() {
        radioTrack = RadioTrack()
    }

    func stopDashboard() {
        guard dashboardPhase == .starting || dashboardPhase == .monitoring else { return }
        dashboardPhase = .restoring
        dashboardTask?.cancel()
    }

    func programMemories(_ review: RadioMemoryReview?) async throws {
        guard canOperateRadioTools else {
            throw RadioControllerError.capabilityUnavailable("Wait for radio control to become available.")
        }
        isRadioOperationInFlight = true
        defer {
            radioState = radioController.currentState
            isRadioOperationInFlight = false
        }
        do {
            try await radioController.programMemories(review)
            showConnectionProblem()
        } catch {
            if review != nil { failedChange = error.localizedDescription }
            throw error
        }
    }

    func resolve(_ change: RadioPendingChange, decision: RadioChangeDecision) async throws -> String {
        guard canOperateRadioTools else {
            throw RadioControllerError.capabilityUnavailable("Wait for radio control to become available.")
        }
        isRadioOperationInFlight = true
        defer {
            radioState = radioController.currentState
            isRadioOperationInFlight = false
        }
        do {
            let result = try await radioController.resolve(change, decision: decision)
            showConnectionProblem()
            return result
        } catch {
            failedChange = error.localizedDescription
            throw error
        }
    }

    func performVFO(_ request: RadioVFORequest) async {
        guard canOperateRadioTools else { return }
        isRadioOperationInFlight = true
        operationError = nil
        defer {
            radioState = radioController.currentState
            isRadioOperationInFlight = false
        }
        do {
            try await radioController.performVFO(request)
            showConnectionProblem()
        } catch {
            if request != .read { failedChange = error.localizedDescription }
            show(error)
        }
    }

    func press(_ key: RadioFrontPanelKey) async {
        guard !isRadioOperationInFlight else { return }
        isRadioOperationInFlight = true
        operationError = nil
        defer { isRadioOperationInFlight = false }
        do {
            try await radioController.press(key)
            showConnectionProblem()
        } catch {
            show(error)
        }
    }

    /// Show why an operation failed. One that was ended on purpose has nothing to
    /// tell.
    private func show(_ error: Error) {
        radioState = radioController.currentState
        if !(error is CancellationError) { operationError = error.localizedDescription }
    }

    func proposeAssistantPlan(request: String) async {
        let trimmed = request.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        assistantWorkflow = .proposing(request: trimmed)
        do {
            let plan = try await assistantPlanner.propose(
                request: trimmed,
                catalog: catalog,
                currentValues: radioState.settingValues
            )
            assistantWorkflow = .review(plan)
        } catch is CancellationError {
            assistantWorkflow = .idle
        } catch {
            assistantWorkflow = .failed(plan: nil, report: nil, message: error.localizedDescription)
        }
    }

    func acceptAssistantPlan() async {
        guard case .review(let plan) = assistantWorkflow else { return }
        guard !plan.needsClarification, plan.isFullyValidated else {
            assistantWorkflow = .failed(
                plan: plan,
                report: nil,
                message: "Some changes of this proposal are not allowed. No setting was changed. Ask for a new proposal."
            )
            return
        }
        guard radioState.connection.isConnected else {
            assistantWorkflow = .failed(
                plan: plan,
                report: nil,
                message: "Azimuth is not connected to a radio. No setting was changed. Connect, then ask for a new proposal."
            )
            return
        }
        guard radioState.capabilities.settingWrite.isAvailable else {
            let reason: String
            if case .unavailable(let detail) = radioState.capabilities.settingWrite {
                reason = detail
            } else {
                reason = "The radio is not ready yet. No setting was changed. Wait a moment, then try again."
            }
            assistantWorkflow = .failed(plan: plan, report: nil, message: reason)
            return
        }

        let changes = plan.changes.compactMap { change -> ValidatedRadioSettingChange? in
            guard change.validation == .validated,
                  let definition = change.definition,
                  let target = change.proposedValue else { return nil }
            return ValidatedRadioSettingChange(
                settingID: definition.id,
                previousValue: change.previousValue,
                targetValue: target
            )
        }
        let latestState = radioController.currentState
        radioState = latestState
        if let stale = changes.first(where: { change in
            guard let expected = change.previousValue else { return false }
            return latestState.settingValues[change.settingID] != expected
        }) {
            assistantWorkflow = .failed(
                plan: plan,
                report: nil,
                message: "The setting \(stale.settingID) has another value than in this proposal. No setting was changed. Ask for a new proposal."
            )
            return
        }
        let initialProgress = RadioSettingApplyProgress(
            completedCount: 0,
            totalCount: changes.count,
            currentSettingID: changes.first?.settingID
        )
        assistantWorkflow = .applying(plan: plan, progress: initialProgress)

        do {
            let report = try await apply(changes) { [weak self] progress in
                self?.assistantWorkflow = .applying(plan: plan, progress: progress)
            }
            if report.succeeded {
                assistantWorkflow = .applied(plan: plan, report: report)
            } else {
                assistantWorkflow = .failed(
                    plan: plan,
                    report: report,
                    message: "\(report.appliedCount) of \(report.results.count) settings have their new value. Look at the others below."
                )
            }
        } catch {
            assistantWorkflow = .failed(
                plan: plan,
                report: nil,
                message: error.localizedDescription
            )
        }
    }

    /// Change settings of the radio. Nothing else may use it meanwhile, and
    /// Disconnect waits.
    private func apply(
        _ changes: [ValidatedRadioSettingChange],
        progress: @escaping @MainActor @Sendable (RadioSettingApplyProgress) -> Void
    ) async throws -> RadioSettingApplyReport {
        guard !isBusyWithRadio else {
            throw RadioControllerError.operationFailed(
                "Azimuth is busy with the radio. No setting was changed. Wait until this has ended, then try again."
            )
        }
        isRadioOperationInFlight = true
        defer {
            radioState = radioController.currentState
            isRadioOperationInFlight = false
        }
        do {
            let report = try await radioController.applySettings(changes, progress: progress)
            if !report.succeeded { failedChange = report.firstFailureReason }
            showConnectionProblem()
            reloadCatalog()
            return report
        } catch {
            failedChange = error.localizedDescription
            throw error
        }
    }

    func declineAssistantPlan() {
        guard case .applying = assistantWorkflow else {
            assistantWorkflow = .idle
            return
        }
    }

    func resetAssistantWorkflow() {
        guard case .applying = assistantWorkflow else {
            assistantWorkflow = .idle
            return
        }
    }

    func applyManualSetting(id: String, targetValue: ProposedSettingValue) async {
        guard let definition = catalog.definition(id: id) else {
            manualSettingApplyState = .failed(
                report: nil,
                message: "Azimuth does not know this setting."
            )
            return
        }
        guard !definition.isSpecializedEditor, definition.domain.accepts(targetValue) else {
            manualSettingApplyState = .failed(
                report: nil,
                message: "The new value is not allowed. This setting takes: \(definition.domain.summary)."
            )
            return
        }
        guard radioState.connection.isConnected,
              radioState.capabilities.settingWrite.isAvailable else {
            manualSettingApplyState = .failed(
                report: nil,
                message: "Connect to the radio and read its settings before you change this one."
            )
            return
        }
        guard let previous = radioState.settingValues[id] else {
            manualSettingApplyState = .failed(
                report: nil,
                message: "Azimuth has not read this setting from the radio. Refresh the settings first."
            )
            return
        }
        guard previous != targetValue else {
            manualSettingApplyState = .failed(
                report: nil,
                message: "The radio has this value already."
            )
            return
        }

        let change = ValidatedRadioSettingChange(
            settingID: id,
            previousValue: previous,
            targetValue: targetValue
        )
        manualSettingApplyState = .applying(
            progress: RadioSettingApplyProgress(
                completedCount: 0,
                totalCount: 1,
                currentSettingID: id
            )
        )
        do {
            let report = try await apply([change]) { [weak self] progress in
                self?.manualSettingApplyState = .applying(progress: progress)
            }
            manualSettingApplyState = report.succeeded
                ? .applied(report)
                : .failed(
                    report: report,
                    message: report.firstFailureReason
                        ?? "Azimuth does not know whether the radio has the new value. Refresh the settings to see it."
                )
        } catch {
            manualSettingApplyState = .failed(report: nil, message: error.localizedDescription)
        }
    }

    func resetManualSettingApplyState() {
        guard case .applying = manualSettingApplyState else {
            manualSettingApplyState = .idle
            return
        }
    }

    func dismissOperationError() {
        operationError = nil
    }

    private func synchronizeIFDSPStreamState() {
        ifDSPState = ifDSPStream.currentState
        ifDSPConfiguration = ifDSPStream.configuration
        ifDSPMonitoringState = ifDSPStream.monitoringState
    }

    private func synchronizeIFDSPModeState() {
        ifDSPModeState = ifDSPModeController.ifDSPModeState
        radioState = radioController.currentState
    }

    /// What became of the settings of the radio at the end of IF-DSP.
    private enum IFDSPEnd {
        /// There was nothing to put back.
        case unchanged
        case restored
        /// `problem` says what is wrong and what the user can do.
        case failed(problem: String)

        var problem: String? {
            if case .failed(let problem) = self { problem } else { nil }
        }

        /// Say after `event` what became of the settings.
        func description(after event: String) -> String {
            switch self {
            case .unchanged: event
            case .restored: "\(event) The radio has its own settings again."
            case .failed(let problem): "\(event) \(problem)"
            }
        }
    }

    /// Stop the audio before the radio leaves the settings of IF-DSP, then put
    /// its own settings back.
    private func stopIFDSPStreamAndRestoreRadio() async -> IFDSPEnd {
        ifDSPStream.stop()
        synchronizeIFDSPStreamState()
        synchronizeIFDSPModeState()
        guard ifDSPModeState.reservesRadioState else { return .unchanged }
        return await restoreRadioAfterIFDSP()
    }

    private func restoreRadioAfterIFDSP() async -> IFDSPEnd {
        let settingsAreChanged = ifDSPModeState.reservesRadioState
        do {
            try await ifDSPModeController.restoreIFDSPMode()
            synchronizeIFDSPModeState()
            guard settingsAreChanged else { return .unchanged }
            // The connection can still fail after that.
            if case .failed(let message) = radioState.connection {
                return .failed(problem: "The radio has its own settings again. \(message)")
            }
            return .restored
        } catch {
            synchronizeIFDSPModeState()
            let problem = Self.describe(error)
            // Without a connection, that says already what is left in the radio.
            guard radioState.connection.isConnected else { return .failed(problem: problem) }
            return .failed(
                problem: "\(problem) Show both bands in VFO mode on the radio, then choose Retry Restore."
            )
        }
    }

    /// Show how IF-DSP ended after `event`. If Azimuth has ended the connection
    /// itself since `ending`, that has told what is left in the radio.
    private func show(_ end: IFDSPEnd, after event: String, since ending: UInt64) {
        guard ending == connectionEndings else { return }
        operationError = end.description(after: event)
    }

    /// Return the text of `error`. A stopped operation has none for a user.
    private static func describe(_ error: Error) -> String {
        error is CancellationError
            ? "This was stopped before it finished."
            : error.localizedDescription
    }

    private func shouldRestoreIFDSP(after state: IFDSPLiveStreamState) -> Bool {
        guard !isIFDSPOperationInFlight,
              !sceneIsBackgrounded,
              !isEndingConnection,
              ifDSPModeState.reservesRadioState else { return false }
        switch state {
        case .paused, .failed:
            return true
        case .idle, .requestingPermission, .waitingForUSBAudio, .starting, .streaming:
            return false
        }
    }

    private func restoreIFDSPAfterUnexpectedStreamEnd(
        _ state: IFDSPLiveStreamState
    ) async {
        guard shouldRestoreIFDSP(after: state) else { return }
        isIFDSPOperationInFlight = true
        defer { isIFDSPOperationInFlight = false }
        let ending = connectionEndings

        let streamFailure: String
        switch state {
        case .paused(let reason, _):
            streamFailure = reason
        case .failed(let message, _):
            streamFailure = message
        default:
            return
        }
        show(await stopIFDSPStreamAndRestoreRadio(), after: streamFailure, since: ending)
    }

    private func ifDSPStartFailureDescription(
        _ state: IFDSPLiveStreamState
    ) -> String {
        switch state {
        case .waitingForUSBAudio(let inputs):
            let found = inputs.isEmpty
                ? "It found no audio input."
                : "It found: \(inputs.joined(separator: ", "))."
            return "IF-DSP did not start, because Azimuth did not find the USB audio input of the radio. \(found) Disconnect the USB-C cable and connect it again, then start IF-DSP."
        case .paused(let reason, _):
            return "IF-DSP did not start, because the audio of the radio stopped: \(reason)"
        case .failed(let message, _):
            return "IF-DSP did not start: \(message)"
        case .idle:
            return "IF-DSP did not start, because the radio sent no audio."
        case .requestingPermission:
            return "IF-DSP did not start, because Azimuth is not allowed to use audio inputs yet. Allow it when the system asks, then start IF-DSP again."
        case .starting(let routeName):
            return "IF-DSP did not start, because the audio input \(routeName) did not start."
        case .streaming:
            return ""
        }
    }

    private func ifDSPStreamInterruptionDescription(
        _ state: IFDSPLiveStreamState
    ) -> String {
        switch state {
        case .paused(let reason, _):
            return reason
        case .failed(let message, _):
            return message
        case .waitingForUSBAudio:
            return "IF-DSP has ended, because the USB audio input of the radio is gone."
        case .idle, .requestingPermission, .starting:
            return "IF-DSP has ended, because the audio of the radio stopped while Band B was tuned."
        case .streaming:
            return ""
        }
    }

    private func enqueueSceneLifecycle(
        _ operation: @escaping @MainActor (AzimuthSceneModel) async -> Void
    ) -> Task<Void, Never> {
        let predecessor = sceneLifecycleTask
        sceneLifecycleSequence &+= 1
        let sequence = sceneLifecycleSequence
        let task = Task { @MainActor [weak self] in
            await predecessor?.value
            guard let self else { return }
            await operation(self)
            if self.sceneLifecycleSequence == sequence {
                self.sceneLifecycleTask = nil
            }
        }
        sceneLifecycleTask = task
        return task
    }

    private func suspendRadioForBackground() async {
        guard !sceneIsBackgrounded else { return }
        sceneIsBackgrounded = true
        let wasConnected = radioController.currentState.connection.isConnected
        let hasProblem = await finishWithRadio()
        reconnectRadioAfterBackground = wasConnected && !hasProblem
    }

    private func restoreRadioAfterBackground() async {
        guard sceneIsBackgrounded else { return }
        sceneIsBackgrounded = false
        guard reconnectRadioAfterBackground else { return }
        reconnectRadioAfterBackground = false
        guard !radioController.currentState.connection.isConnected else { return }
        await connectRadio(keepsMessage: true)
    }

    /// Whether the radio needs time before Azimuth may quit.
    var needsTimeBeforeQuit: Bool {
        switch radioController.currentState.connection {
        case .connecting, .connected: true
        case .disconnected, .failed: isRadioOperationInFlight || isAPRSOperationInFlight
        }
    }

    /// Finish with the radio before Azimuth quits. Returns what the user has to
    /// read first, or `nil`. The windows show it too.
    func prepareToQuit() async -> String? {
        isQuitting = true
        defer { isQuitting = false }
        failedChange = nil
        let hasProblem = await finishWithRadio()
        guard let failedChange else { return hasProblem ? operationError : nil }
        // The page that shows it can be hidden.
        let isShown = operationError != nil || catRecoveryAlert != nil
            || ifDSPDVGatewayRecoveryAlert != nil || aprsDVGatewayRecoveryAlert != nil
        if !isShown { operationError = failedChange }
        return failedChange
    }

    /// Finish with the radio before an iPad ends the app, because the user has
    /// swiped it away. Returns when that is done, or after `limit` seconds: the
    /// system waits for about five. In the last second, a change of the radio's
    /// memory ends early.
    func finishNow(within limit: TimeInterval) {
        let end = Date(timeIntervalSinceNow: limit)
        handleScenePhaseBackground()
        runLoop(until: end.addingTimeInterval(-1))
        radioController.endEarly()
        runLoop(until: end)
    }

    /// Let the tasks go on in the run loop until Azimuth has finished with the
    /// radio, or until `end`.
    private func runLoop(until end: Date) {
        while needsTimeBeforeQuit, Date() < end {
            RunLoop.main.run(mode: .default, before: end)
        }
    }

    /// Finish with the radio and end the connection, before the app quits or is
    /// suspended.
    ///
    /// A change of the radio that has begun runs to its end. APRS ends, and the
    /// radio gets back what IF-DSP has changed. Returns whether the user has to
    /// read what went wrong with this.
    private func finishWithRadio() async -> Bool {
        connectionEndings &+= 1
        isEndingConnection = true
        defer { isEndingConnection = false }
        let connectionBefore = radioController.currentState.connection
        stopDashboard()
        await dashboardTask?.value
        ifDSPStream.stop()
        synchronizeIFDSPStreamState()
        if radioConnectionActivity == nil {
            await endConnection()
        } else {
            await cancelRadioConnection()
        }
        await radioOperationsEnd()
        synchronizeIFDSPModeState()
        return radioState.connection != connectionBefore && showConnectionProblem()
    }

    /// Return when no operation uses the radio any more. IF-DSP does not count:
    /// its start can wait until the user allows audio inputs.
    private func radioOperationsEnd() async {
        while isRadioOperationInFlight || isAPRSOperationInFlight {
            await withCheckedContinuation { continuation in
                withObservationTracking {
                    _ = isRadioOperationInFlight
                    _ = isAPRSOperationInFlight
                } onChange: {
                    continuation.resume()
                }
            }
        }
    }
}
