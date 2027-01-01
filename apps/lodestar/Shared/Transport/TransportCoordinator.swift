// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import Observation
import OSLog

private let log = Logger(subsystem: "org.swiftraccoon.lodestar", category: "transport")

/// UI-facing state store for the active `RadioTransport`.
///
/// Owns the currently selected device, the transport instance, and the
/// last received CAT response text. SwiftUI views observe this via
/// `@Observable`.
@Observable
@MainActor
public final class TransportCoordinator {
    public private(set) var availableDevices: [BluetoothDevice] = []
    public private(set) var selectedDevice: BluetoothDevice?
    public private(set) var state: RadioTransportState = .disconnected
    public private(set) var lastResponseText: String = ""
    public private(set) var isBusy: Bool = false
    public private(set) var mcpStatus: McpStatus = .idle
    public private(set) var radioMode: RadioMode = .unknown
    public private(set) var isProbingMode: Bool = false

    /// The app quits, and begins nothing new with the radio.
    public private(set) var isLeaving: Bool = false

    /// Why the last mode probe failed (nil after a successful probe).
    /// Surfaced by the diagnostics card: a probe failure must never
    /// hide behind a bare "Mode unknown".
    public private(set) var lastProbeErrorText: String?

    /// When `true`, the app connects the last-used radio (by Bluetooth
    /// address) each time that the user opens it. Persisted.
    public var autoConnectRadio: Bool {
        didSet { UserDefaults.standard.set(autoConnectRadio, forKey: Self.autoConnectKey) }
    }

    /// Bluetooth address of the most recently connected radio. Captured
    /// on every successful `connect()`. Persisted so `tryAutoConnect()`
    /// can find it on the next launch.
    public private(set) var rememberedRadioAddress: String? {
        didSet { UserDefaults.standard.set(rememberedRadioAddress, forKey: Self.rememberedAddressKey) }
    }

    /// Display name of the most recently connected radio (persisted
    /// alongside the address so the UI can render "last used: TH-D75"
    /// without re-scanning when the device isn't paired currently).
    public private(set) var rememberedRadioName: String? {
        didSet { UserDefaults.standard.set(rememberedRadioName, forKey: Self.rememberedNameKey) }
    }

    /// Handle to the underlying transport, exposed only so
    /// `RelayCoordinator` can read and write MMDVM frames alongside the
    /// coordinator's own calls. All I/O still serialises through the
    /// transport actor.
    public var relayTransport: RadioTransport? {
        state == .connected ? transport : nil
    }

    /// Builds the concrete transport for a device. Overridable so tests
    /// can substitute `MockRadioTransport`; defaults to the platform
    /// transport (IOBluetooth on macOS, USB serial on iPad).
    public var transportFactory: @MainActor (BluetoothDevice) -> RadioTransport = { device in
        #if os(macOS)
        IOBluetoothTransport(device: device)
        #else
        USBSerialTransport(device: device, link: IOKitUSBSerialLink())
        #endif
    }

    /// Metadata source for paired-device UI. Internal so tests can supply a
    /// deterministic list without consulting the host's Bluetooth cache.
    var bluetoothPairedDevicesProvider: @MainActor () -> [BluetoothDevice] = {
        IOBluetoothTransport.pairedDevices()
    }

    /// Runs when the app closes the connection, before it does. The
    /// connection is no longer offered to anyone then, but it still takes
    /// writes: `RelayCoordinator` ends the transmission that runs on it.
    var beforeClose: (@MainActor () async -> Void)?

    /// Backoff schedule for post-drop reconnects. Overridable in tests.
    public var reconnectDelaysNs: [UInt64] = [3_000_000_000, 10_000_000_000, 30_000_000_000]

    /// Reboot-to-MMDVM polling interval and bound. Internal tests shorten both;
    /// production follows the hardware-verified three-second/90-second policy.
    var terminalModePollDelayNs: UInt64 = 3_000_000_000
    var terminalModeTransitionWindow: Duration = .seconds(90)

    /// Keeps the app awake while it writes to the radio. Overridable in tests.
    var requestBackgroundTime: @MainActor (
        _ isOver: @escaping @MainActor @Sendable () -> Void
    ) -> @MainActor () -> Void = BackgroundTime.request

    private let notifier: any UserNotifier
    private var transport: RadioTransport?
    private var stateObserver: Task<Void, Never>?
    /// Synchronous fence for state observers. Task cancellation is
    /// cooperative, so a cancelled observer may still have buffered stream
    /// elements ready to consume unless every element also proves it belongs
    /// to the current observation generation.
    private var stateObservationGeneration: UInt64 = 0
    /// Looks for a lost radio. `nil` when it has found it or given up.
    private var radioReconnectTask: Task<Void, Never>?

    /// The set-up of Reflector Terminal Mode, until the radio has answered in
    /// that mode or the set-up has failed.
    private var setUp: Task<Void, Never>?
    /// The part of `setUp` that can have the radio in programming mode.
    /// Nothing may cut it off.
    private var update: RadioUpdate?
    /// The part of `setUp` that waits for the radio after its restart. It
    /// changes nothing in the radio, so it can be cancelled at any time.
    private var restartWait: Task<Void, any Error>?

    /// How many operations use the connection to the radio or close it.
    /// `beginCoordinatorIO` lets one begin only when there is no other. It
    /// decides that without a pause, so a parked read never meets the next
    /// operation, and the set-up meets none.
    private var operationsInFlight = 0
    /// Counts the connections that were begun or closed. An operation that
    /// finds another number after a pause has lost its connection, and changes
    /// nothing here.
    private var transportGeneration: UInt64 = 0

    /// What `handleScenePhaseBackground()` has broken off.
    private enum Unfinished: Equatable {
        case nothing
        /// The radio was connected or being connected, or the app was looking
        /// for it.
        case connection
        /// The radio has its new settings, and was restarting.
        case terminalMode(BluetoothDevice)
    }

    /// `handleScenePhaseActive()` goes on with this.
    private var unfinished: Unfinished = .nothing
    /// The app is in the background, and no link needs the radio.
    private var isResting = false

    private static let autoConnectKey = "lodestar.autoConnectRadio"
    private static let rememberedAddressKey = "lodestar.rememberedRadioAddress"
    private static let rememberedNameKey = "lodestar.rememberedRadioName"

    public convenience init() {
        self.init(notifier: NotificationManager.shared)
    }

    /// Tests pass a stand-in for the notifications.
    init(notifier: any UserNotifier) {
        self.notifier = notifier
        let defaults = UserDefaults.standard
        self.autoConnectRadio = defaults.bool(forKey: Self.autoConnectKey)
        self.rememberedRadioAddress = defaults.string(forKey: Self.rememberedAddressKey)
        self.rememberedRadioName = defaults.string(forKey: Self.rememberedNameKey)
    }

    /// Status of the current/most-recent MCP programming-mode operation.
    public enum McpStatus: Equatable, Sendable {
        case idle
        case running(String)      // human-readable progress message
        case succeeded            // same exact link positively answered MMDVM
        case failed(String)

        /// The radio is being set up. `state` says `.disconnected` for most
        /// of that time.
        var isRunning: Bool {
            if case .running = self { true } else { false }
        }
    }

    public func refreshPairedDevices() {
        #if os(macOS)
        availableDevices = bluetoothPairedDevicesProvider()
        #else
        availableDevices = USBSerialTransport.availableDevices()
        #endif
    }

    public func select(_ device: BluetoothDevice) {
        selectedDevice = device
    }

    /// Invalidate a picker-owned connection attempt before its suspended open
    /// or protocol proof can publish state. A completed connection is not an
    /// attempt and is deliberately left intact when the picker dismisses.
    public func cancelConnectionAttempt() {
        guard state == .connecting, setUp == nil else { return }
        transportGeneration &+= 1
        stopObservingState()
        let openingTransport = transport
        transport = nil
        state = .disconnected
        radioMode = .unknown
        Task {
            await openingTransport?.close()
        }
    }

    /// User-driven connect. Cancels any pending post-drop reconnect (the
    /// user's explicit action takes precedence) then performs the open.
    public func connect() async {
        radioReconnectTask?.cancel()
        radioReconnectTask = nil
        guard beginCoordinatorIO(operation: "connect") else { return }
        defer { endCoordinatorIO() }
        await performConnectOwned()
    }

    /// The actual open/observe/probe sequence, shared by the public
    /// `connect()` and the reconnect task. Kept free of the reconnect
    /// cancel so the reconnect task can call it without cancelling itself.
    private func performConnect() async {
        guard beginCoordinatorIO(operation: "reconnect") else { return }
        defer { endCoordinatorIO() }
        await performConnectOwned()
    }

    private func performConnectOwned() async {
        guard let device = selectedDevice else { return }
        guard transport == nil else {
            log.warning("Connect ignored because a transport already exists")
            return
        }
        transportGeneration &+= 1
        let attemptGeneration = transportGeneration
        isBusy = true
        defer { isBusy = false }
        radioMode = .unknown
        state = .connecting

        let t = transportFactory(device)
        transport = t
        do {
            guard Self.canonicalBluetoothAddress(t.device.address)
                    == Self.canonicalBluetoothAddress(device.address) else {
                throw RadioConnectionQualificationError.transportIdentityMismatch(
                    selected: device.address,
                    opened: t.device.address
                )
            }
            try await t.open()
            guard attemptGeneration == transportGeneration else {
                log.info("Discarding transport opened after background teardown")
                await t.close()
                return
            }
            guard case .connected = await t.state else {
                throw RadioTransportError.openFailed(
                    reason: "The connection to the radio ended at once. Connect again."
                )
            }
            try Task.checkCancellation()
            let provedMode = try await qualifyOpenedRadio(t)
            try Task.checkCancellation()
            guard attemptGeneration == transportGeneration else {
                log.info("Discarding transport qualified after background teardown")
                await t.close()
                return
            }

            // Do not expose the byte stream to the relay or publish connected
            // until either exact CAT identity or a complete MMDVM GetVersion
            // frame has proved the selected endpoint is the radio.
            radioMode = provedMode
            lastProbeErrorText = nil
            // The radio is in Terminal Mode, whatever a set-up has reported.
            if provedMode == .mmdvm, case .failed = mcpStatus { mcpStatus = .idle }
            observeState(of: t)
            state = .connected
            // Remember this radio so `tryAutoConnect()` can find it on
            // the next launch. Captured unconditionally; the user's
            // `autoConnectRadio` toggle controls whether we act on it.
            rememberedRadioAddress = device.address
            rememberedRadioName = device.name
        } catch {
            if attemptGeneration == transportGeneration {
                state = .failed(message: error.displayMessage)
                stopObservingState()
                transport = nil
            } else {
                log.info("Ignoring stale connect failure after background teardown")
            }
            await t.close()
        }
    }

    /// Prove one freshly opened exact endpoint before publishing it.
    ///
    /// A complete MMDVM GetVersion reply positively identifies an already
    /// terminal-mode radio. Every CAT-like result, including silence, must
    /// then return the exact `ID TH-D75` response.
    private func qualifyOpenedRadio(_ openedTransport: RadioTransport) async throws -> RadioMode {
        isProbingMode = true
        defer { isProbingMode = false }
        let mode = try await RadioModeProber(transport: openedTransport).probe()
        switch mode {
        case .mmdvm:
            log.info("Connection qualified by complete MMDVM GetVersion framing")
            return .mmdvm
        case .cat:
            let expectedModel = mcpD75SchemaTarget().model
            let model = try await identifyModel(on: openedTransport)
            guard model == expectedModel else {
                throw RadioConnectionQualificationError.wrongModel(
                    expected: expectedModel,
                    actual: model
                )
            }
            lastResponseText = "Identify: \(model)"
            log.info("Connection qualified by exact CAT ID \(expectedModel, privacy: .public)")
            return .cat
        case .unknown:
            throw RadioConnectionQualificationError.modeNotProved
        case .unrecognized(let firstByte):
            throw RadioConnectionQualificationError.unrecognizedFraming(firstByte: firstByte)
        }
    }

    /// Connect the remembered radio, because the user has opened the app.
    /// Does nothing if the setting is off, if there is a connection, if the
    /// radio is being set up or is no longer paired, or if
    /// `handleScenePhaseActive()` connects it anyway.
    public func tryAutoConnect() async {
        guard autoConnectRadio, transport == nil, setUp == nil, unfinished == .nothing else {
            return
        }
        guard let address = rememberedRadioAddress else { return }
        refreshPairedDevices()
        guard let device = availableDevices.first(where: {
            Self.canonicalBluetoothAddress($0.address)
                == Self.canonicalBluetoothAddress(address)
        }) else {
            log.info("Auto-connect: remembered radio \(address) not in paired list; skipping")
            return
        }
        log.info("Auto-connect: reconnecting to \(device.name) (\(address))")
        select(device)
        await connect()
        if case .failed(let message) = state {
            notifier.autoConnectFailed(what: "Radio", reason: message)
        }
    }

    /// End the connection for the user, also while something else uses it.
    /// Does nothing while the radio is being set up: that ends by itself.
    public func disconnect() async {
        guard setUp == nil else {
            log.warning("Disconnect ignored while the radio is being set up")
            return
        }
        unfinished = .nothing
        await closeRadio()
    }

    /// The app is about to quit: begin nothing new with the radio. Returns
    /// how long the radio needs at most to leave programming mode, or `nil`
    /// if it is not in it.
    func beginToLeave() -> Duration? {
        isLeaving = true
        return update == nil ? nil : McpSession.longestUpdate
    }

    /// Close the radio for good, because the app quits.
    ///
    /// An update of the radio goes on to its end first, or the radio would
    /// stay in programming mode. The app does not wait for the restart that
    /// follows. Returns when nothing uses the radio any more.
    func shutDown() async {
        _ = beginToLeave()
        if let update {
            await update.session.stayOut()
            _ = await update.failure
        }
        restartWait?.cancel()
        await closeRadio()
        // The set-up closes the connections that it has made.
        await setUp?.value
    }

    /// Close the radio, because the app is in the background and no link
    /// needs it. `handleScenePhaseActive()` connects it again.
    ///
    /// The same holds for a radio that is being connected, and for a lost
    /// one that the app still looks for. A radio in programming mode leaves
    /// it first, and the wait for its restart begins again at the return.
    ///
    /// An iPad suspends the app after this. A suspended app gets no
    /// notifications from the driver, and messages between the two can get
    /// lost. A second call before the return changes nothing.
    public func handleScenePhaseBackground() async {
        isResting = true
        _ = await update?.failure
        if isResting, let restartWait {
            restartWait.cancel()
            _ = await restartWait.result
        }
        // The user can be back after each pause.
        guard isResting, transport != nil || radioReconnectTask != nil else { return }
        unfinished = .connection
        await closeRadio()
    }

    /// The user is back. Go on with what the app has broken off in the
    /// background: connect the radio again.
    public func handleScenePhaseActive() async {
        isResting = false
        #if os(iOS)
        // Nobody told the suspended app of a radio that was plugged in.
        refreshPairedDevices()
        #endif
        await resume()
    }

    /// Go on with `unfinished`. If the radio is still in use, this runs again
    /// when that has ended.
    private func resume() async {
        guard !isResting, operationsInFlight == 0 else { return }
        switch unfinished {
        case .nothing:
            break
        case .connection:
            unfinished = .nothing
            await connect()
        case .terminalMode(let device):
            unfinished = .nothing
            guard beginCoordinatorIO(operation: "restart") else { return }
            await runSetUp { await self.confirmTerminalMode(on: device) }
        }
    }

    /// End an update of the radio at once, because the system is about to
    /// stop the app. Blocks the app until the radio has left programming
    /// mode, for at most 4 seconds: the system allows about 5.
    func endUpdateNow() {
        update?.endNow(within: .seconds(4))
    }

    /// Ask the connected radio again in which mode it is. Does nothing
    /// without a radio, or while something else uses the connection.
    public func probeRadioMode() async {
        guard beginCoordinatorIO(operation: "mode probe") else { return }
        defer { endCoordinatorIO() }
        await probeRadioModeOwned()
    }

    private func probeRadioModeOwned() async {
        guard let t = transport else { return }
        let generation = transportGeneration
        isProbingMode = true
        defer { isProbingMode = false }
        let prober = RadioModeProber(transport: t)
        do {
            let mode = try await prober.probe()
            guard generation == transportGeneration else { return }
            radioMode = mode
            lastProbeErrorText = nil
            log.info("radio mode: \(String(describing: self.radioMode))")
        } catch {
            guard generation == transportGeneration else { return }
            log.error("radio mode probe failed: \(error)")
            lastProbeErrorText = error.displayMessage
            radioMode = .unknown
        }
    }

    /// Assemble everything needed to debug the radio link into one
    /// pasteable blob: coordinator state, last errors, and (USB) the
    /// dext's counters + event ring fetched through the user client.
    public func diagnosticsText() async -> String {
        var lines: [String] = []
        lines.append("=== Lodestar radio diagnostics ===")
        lines.append("state=\(state) mode=\(radioMode) busy=\(isBusy) probing=\(isProbingMode)")
        lines.append("device=\(selectedDevice?.name ?? "none") (\(selectedDevice?.address ?? "-"))")
        if let probeError = lastProbeErrorText {
            lines.append("last probe error: \(probeError)")
        }
        if !lastResponseText.isEmpty {
            lines.append("last CAT response: \(lastResponseText)")
        }
        if let usb = transport as? USBSerialTransport {
            lines.append(await usb.diagnosticsReport())
        } else if transport == nil {
            lines.append("no transport (disconnected)")
        }
        return lines.joined(separator: "\n")
    }

    public func sendIdentify() async {
        guard beginCoordinatorIO(operation: "CAT identify") else { return }
        defer { endCoordinatorIO() }
        guard let t = transport else { return }
        let generation = transportGeneration
        isBusy = true
        defer { isBusy = false }
        do {
            let cmd = encodeCat(command: .identify)
            log.info("Send ID: writing \(cmd.count) bytes: \(Self.hexDump(cmd))")
            try await t.write(cmd)
            log.info("Send ID: write complete, waiting for response")

            var buffer: [UInt8] = []
            let totalDeadline = ContinuousClock.now.advanced(by: .seconds(2))
            while !buffer.contains(0x0D), ContinuousClock.now < totalDeadline {
                guard let chunk = try await t.read(maxBytes: 256, until: totalDeadline) else {
                    log.warning("Send ID: read timed out after 2s; buffer=\(Self.hexDump(buffer))")
                    break
                }
                if chunk.isEmpty {
                    log.warning("Send ID: transport returned empty chunk (closed?)")
                    break
                }
                log.info("Send ID: got \(chunk.count) bytes: \(Self.hexDump(chunk))")
                buffer.append(contentsOf: chunk)
            }
            guard generation == transportGeneration else { return }
            let crIndex = buffer.firstIndex(of: 0x0D) ?? buffer.endIndex
            let line = Array(buffer[..<crIndex])
            let response = parseCatLine(line: line)
            log.info("Send ID: parsed response=\(String(describing: response))")
            if buffer.isEmpty {
                lastResponseText = "The radio did not answer within 2 seconds. Check that it is on. "
                    + "While its display shows TERM, it takes no CAT commands on this connection."
            } else {
                lastResponseText = Self.displayText(for: response)
            }
        } catch {
            guard generation == transportGeneration else { return }
            log.error("Send ID failed: \(error)")
            lastResponseText = "Error: \(error.displayMessage)"
        }
    }

    /// Set Menu 985 to the interface of the connection and Menu 650 to
    /// Reflector Terminal Mode, in one stay in programming mode.
    /// Success is published only after the same exact device address reopens
    /// and returns a complete MMDVM GetVersion frame.
    ///
    /// Cancelling the caller does not end this. In the background the radio
    /// still leaves programming mode, and the rest follows at the return.
    public func enableReflectorTerminalMode() async {
        guard setUp == nil, !isLeaving else {
            log.warning("Ignoring overlapping MCP setup request")
            return
        }
        guard let radio = transport, case .connected = state else {
            mcpStatus = .failed(
                "The radio is not connected. Connect it, then choose Enable Terminal Mode again."
            )
            return
        }
        guard beginCoordinatorIO(operation: "set-up") else {
            mcpStatus = .failed(
                "Another exchange with the radio is still in progress. When it has ended, "
                    + "choose Enable Terminal Mode again."
            )
            return
        }
        await runSetUp {
            let endBackgroundTime = self.requestBackgroundTime { self.endUpdateNow() }
            let isDone = await self.setTerminalMode(of: radio)
            endBackgroundTime()
            if isDone { await self.confirmTerminalMode(on: radio.device) }
        }
    }

    /// Run a part of the set-up. The caller has begun the operation with
    /// `beginCoordinatorIO`, and it ends with `steps`.
    private func runSetUp(_ steps: @escaping @MainActor () async -> Void) async {
        isBusy = true
        let task = Task {
            await steps()
            setUp = nil
            isBusy = false
            endCoordinatorIO()
        }
        setUp = task
        await task.value
    }

    /// Set both menus. Returns whether the radio restarts with them. If not,
    /// `mcpStatus` has the reason.
    private func setTerminalMode(of radio: RadioTransport) async -> Bool {
        mcpStatus = .running("Checking that the radio answers.")
        guard await takesCat() else { return false }
        // Quit has found no update that it would have to wait for.
        guard !isLeaving else {
            mcpStatus = .idle
            return false
        }

        // The relay and everyone else keep off the connection from now on.
        // `McpSession` checks model and firmware before it changes anything,
        // and closes the connection at the end. The observer stays, because
        // the stream of states ends with it.
        transport = nil
        state = .disconnected
        radioMode = .unknown
        mcpStatus = .running(
            "Setting \(TerminalModeMenu.dvGateway.name) and \(TerminalModeMenu.dvGatewayMode.name). "
                + "The radio shows PROG MCP meanwhile. Leave it on."
        )
        let update = RadioUpdate(
            session: McpSession(transport: radio), interface: radio.pcOutputInterface
        )
        self.update = update
        let failure = await update.failure
        self.update = nil
        guard let failure else {
            stopObservingState()
            log.info("MCP: both menus are set, and the radio restarts")
            return true
        }

        log.error("MCP: enable Reflector Terminal Mode failed: \(failure)")
        mcpStatus = .failed(failure.displayMessage)
        await keepOrClose(radio, after: update)
        return false
    }

    /// Whether the radio takes CAT commands, so that the set-up can begin.
    /// Asks it if that is not known. If it does not, `mcpStatus` has the
    /// reason.
    ///
    /// In Terminal Mode the relay can be using the connection, so the radio
    /// gets neither a CAT command nor a request for programming mode.
    private func takesCat() async -> Bool {
        switch radioMode {
        case .cat, .mmdvm:
            break
        case .unknown, .unrecognized:
            await probeRadioModeOwned()
        }
        switch radioMode {
        case .cat:
            return true
        case .mmdvm:
            lastResponseText = "The radio is already in Terminal Mode."
            mcpStatus = .idle
        case .unknown, .unrecognized:
            // Quit and the background close the connection also now.
            mcpStatus = transport == nil ? .idle : .failed(
                "The radio did not answer as expected. Nothing in it is changed. Switch it off "
                    + "and on, connect again, and choose Enable Terminal Mode again."
            )
        }
        return false
    }

    /// Keep the connection after a failed update if the radio refused it
    /// before programming mode: the radio takes CAT commands as before.
    /// Otherwise close it.
    private func keepOrClose(_ radio: RadioTransport, after update: RadioUpdate) async {
        let isUsedUp = await update.session.requiresTransportDetach()
        guard !isUsedUp, !isResting, !isLeaving else {
            if !isUsedUp, isResting { unfinished = .connection }
            stopObservingState()
            await radio.close()
            return
        }
        transport = radio
        state = .connected
        radioMode = .cat
        // The radio can be lost since. The observer has left that out.
        applyTransportState(await radio.state)
    }

    /// Connect to the radio again while it restarts with its new settings.
    /// The set-up has succeeded when it answers in Terminal Mode.
    private func confirmTerminalMode(on device: BluetoothDevice) async {
        while !isLeaving {
            guard !isResting else {
                mcpStatus = .running(
                    "The radio has its new settings. Lodestar connects to it when you return."
                )
                unfinished = .terminalMode(device)
                return
            }
            state = .connecting
            mcpStatus = .running(
                "The radio has its new settings and restarts. Lodestar connects to it again. "
                    + "This can take more than a minute."
            )
            let wait = Task { try await awaitTerminalMode(on: device) }
            restartWait = wait
            defer { restartWait = nil }
            do {
                try await wait.value
                mcpStatus = .succeeded
                log.info("MCP: same exact device positively answered MMDVM GetVersion")
                return
            } catch where wait.isCancelled {
                // The app quits or went to the background. The user can be
                // back by now.
                state = .disconnected
            } catch {
                log.error("MCP: no answer in Terminal Mode: \(error)")
                state = .disconnected
                mcpStatus = .failed(error.displayMessage)
                return
            }
        }
    }

    /// Reopen one exact device until the rebooted gateway application proves
    /// complete MMDVM framing. Silence, open failures, malformed 0xE0 prefixes,
    /// and early-boot CAT are all retryable transition observations.
    private func awaitTerminalMode(on device: BluetoothDevice) async throws {
        let deadline = ContinuousClock.now.advanced(by: terminalModeTransitionWindow)
        var lastObservation = "It has not connected"

        while ContinuousClock.now < deadline {
            try Task.checkCancellation()
            if terminalModePollDelayNs > 0 {
                try await Task.sleep(nanoseconds: terminalModePollDelayNs)
            }
            try Task.checkCancellation()
            guard ContinuousClock.now < deadline else { break }

            let candidate = transportFactory(device)
            guard Self.canonicalBluetoothAddress(candidate.device.address)
                    == Self.canonicalBluetoothAddress(device.address) else {
                await candidate.close()
                throw RadioConnectionQualificationError.transportIdentityMismatch(
                    selected: device.address,
                    opened: candidate.device.address
                )
            }

            do {
                try await candidate.open()
                guard case .connected = await candidate.state else {
                    throw RadioTransportError.openFailed(
                        reason: "The connection ended at once"
                    )
                }
                let mode = try await RadioModeProber(transport: candidate).probe()
                guard mode == .mmdvm else {
                    lastObservation = "It has connected, but not in Terminal Mode"
                    log.info("Terminal transition not ready: \(String(describing: mode))")
                    await candidate.close()
                    continue
                }

                // Who cancels this from here on finds the connection in place.
                try Task.checkCancellation()
                transport = candidate
                radioMode = .mmdvm
                lastProbeErrorText = nil
                observeState(of: candidate)
                state = .connected
                rememberedRadioAddress = device.address
                rememberedRadioName = device.name
                return
            } catch is CancellationError {
                await candidate.close()
                throw CancellationError()
            } catch {
                lastObservation = error.displayMessage
                log.info("Terminal transition probe failed: \(lastObservation, privacy: .public)")
                await candidate.close()
            }
        }

        throw RadioConnectionQualificationError.terminalModeNotEngaged(
            window: terminalModeTransitionWindow,
            lastObservation: lastObservation
        )
    }

    public func acknowledgeMcpStatus() {
        mcpStatus = .idle
    }

    /// Close the connection to the radio, and end the search for a lost one.
    ///
    /// This does not wait for an operation that uses the connection. Such a
    /// one finds it closed, and its result no longer counts. The next one
    /// begins when the connection is closed.
    private func closeRadio() async {
        operationsInFlight += 1
        defer { endCoordinatorIO() }
        radioReconnectTask?.cancel()
        radioReconnectTask = nil
        stopObservingState()
        transportGeneration &+= 1
        let closing = transport
        transport = nil
        state = .disconnected
        radioMode = .unknown
        // Everything above happens before the first pause, so that nobody
        // uses this connection any more, or loses a new one to this call.
        await beforeClose?()
        await closing?.close()
    }

    /// Read one typed CAT identity response from an already-open transport.
    private func identifyModel(on transport: RadioTransport) async throws -> String {
        try await transport.write(encodeCat(command: .identify))
        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        var buffer: [UInt8] = []
        while !buffer.contains(0x0D), buffer.count < 256 {
            guard let chunk = try await transport.read(
                maxBytes: 256 - buffer.count, until: deadline
            ) else {
                throw RadioConnectionQualificationError.noCatIdentityResponse
            }
            guard !chunk.isEmpty else {
                throw RadioConnectionQualificationError.transportClosed
            }
            buffer.append(contentsOf: chunk)
        }
        guard let carriageReturn = buffer.firstIndex(of: 0x0D) else {
            throw RadioConnectionQualificationError.invalidCatIdentityResponse
        }
        let response = parseCatLine(line: Array(buffer[..<carriageReturn]))
        guard case .identify(let model) = response else {
            throw RadioConnectionQualificationError.unexpectedCatResponse(
                String(describing: response)
            )
        }
        return model
    }

    private static func canonicalBluetoothAddress(_ address: String) -> String {
        address.lowercased()
    }

    /// Begin an operation on the radio, before the caller's first pause.
    /// Returns `false` if another one runs or if the app quits.
    private func beginCoordinatorIO(operation: String) -> Bool {
        guard !isLeaving, operationsInFlight == 0 else {
            log.warning(
                "\(operation, privacy: .public) ignored while another radio operation is in progress"
            )
            return false
        }
        operationsInFlight += 1
        return true
    }

    private func endCoordinatorIO() {
        operationsInFlight -= 1
        guard operationsInFlight == 0, !isResting, unfinished != .nothing else { return }
        Task { @MainActor [weak self] in
            await self?.resume()
        }
    }

    private static func hexDump(_ bytes: [UInt8]) -> String {
        bytes.map { String(format: "%02x", $0) }.joined(separator: " ")
    }

    private func observeState(of transport: RadioTransport) {
        stopObservingState()
        let observationGeneration = stateObservationGeneration
        let stream = transport.stateStream
        stateObserver = Task { @MainActor [weak self] in
            for await s in stream {
                guard let self,
                      !Task.isCancelled,
                      self.stateObservationGeneration == observationGeneration else { return }
                self.applyTransportState(s)
            }
        }
    }

    /// Invalidate the observer synchronously before detaching or closing its
    /// transport. The generation change is the correctness fence; cancellation
    /// only lets the old task retire promptly.
    private func stopObservingState() {
        stateObservationGeneration &+= 1
        stateObserver?.cancel()
        stateObserver = nil
    }

    /// Apply a state yielded by the transport's own stream. A
    /// `.connected → terminal` transition seen HERE is always unexpected:
    /// user-initiated paths cancel the observer before closing the transport.
    ///
    /// While `McpSession` has the transport, it alone follows the state.
    private func applyTransportState(_ s: RadioTransportState) {
        guard transport != nil else { return }
        let previous = state
        switch s {
        case .failed(let message):
            state = s
            radioMode = .unknown
            guard case .connected = previous else { return }
            handleUnexpectedTransportEnd(
                reason: "Transport failed unexpectedly: \(message)"
            )
        case .disconnected:
            state = s
            guard case .connected = previous else { return }
            handleUnexpectedTransportEnd(reason: "Transport dropped unexpectedly")
        case .connecting:
            // `performConnectOwned()` publishes `.connected` from the
            // transport's post-open snapshot. A buffered pre-open event must
            // never regress that current state after `connect()` returns.
            guard case .connected = previous else {
                state = s
                return
            }
        case .connected:
            state = s
        }
    }

    /// Detach a terminal transport before exposing reconnect affordances. In
    /// particular, the Bluetooth helper reports EOF/write ambiguity as
    /// `.failed`; retaining that poisoned object makes both manual and
    /// automatic reconnect bail out because they require `transport == nil`.
    private func handleUnexpectedTransportEnd(reason: String) {
        log.warning("\(reason)")
        radioMode = .unknown
        transport = nil
        stopObservingState()
        notifier.radioDisconnected()
        scheduleRadioReconnect()
    }

    /// Best-effort reconnect after an unexpected drop. Mirrors the
    /// reflector coordinator's backoff so a BT blip mid-QSO heals
    /// without user action. Cancelled by `disconnect()` and by any
    /// fresh manual `connect()`.
    private func scheduleRadioReconnect() {
        guard selectedDevice != nil else { return }
        radioReconnectTask?.cancel()
        radioReconnectTask = Task { @MainActor [weak self] in
            guard let delays = self?.reconnectDelaysNs else { return }
            for delay in delays {
                try? await Task.sleep(nanoseconds: delay)
                guard let self, !Task.isCancelled else { return }
                // The real serialization point: cancellation is cooperative and an in-flight attempt runs to completion, but a live transport always makes the next attempt bail here.
                guard self.transport == nil else { break }
                await self.performConnect()
                if case .connected = self.state { break }
            }
            // Who cancels this has already cleared or replaced it.
            guard let self, !Task.isCancelled else { return }
            self.radioReconnectTask = nil
        }
    }

    private static func displayText(for resp: CatResponse) -> String {
        switch resp {
        case .identify(let model):
            return "Identify: \(model)"
        case .firmwareVersion(let version):
            return "Firmware: \(version)"
        case .unknown:
            return "? (unknown command)"
        case .notAvailableInMode:
            return "N (not available in current mode)"
        case .raw(let line):
            return "Raw: \(line)"
        }
    }
}

private enum RadioConnectionQualificationError: Error, Sendable {
    case transportIdentityMismatch(selected: String, opened: String)
    case transportClosed
    case noCatIdentityResponse
    case invalidCatIdentityResponse
    case unexpectedCatResponse(String)
    case wrongModel(expected: String, actual: String)
    case modeNotProved
    case unrecognizedFraming(firstByte: UInt8)
    case terminalModeNotEngaged(window: Duration, lastObservation: String)
}

extension RadioConnectionQualificationError: LocalizedError {
    var errorDescription: String? {
        switch self {
        case .transportIdentityMismatch(let selected, let opened):
            return "Lodestar reached the device \(opened) instead of \(selected), and has closed "
                + "the connection."
        case .transportClosed:
            return "The connection ended before the radio had answered. Connect again."
        case .noCatIdentityResponse:
            return "The device did not answer as a TH-D75 does. Check that the radio is on. If its "
                + "display shows PROG MCP, switch it off and on. Then connect again."
        case .invalidCatIdentityResponse:
            return "The device did not name its model, and Lodestar has closed the connection."
        case .unexpectedCatResponse(let response):
            return "The device answered \(response) instead of its model, and Lodestar has closed "
                + "the connection."
        case .wrongModel(let expected, let actual):
            return "The device is a \(actual), not a \(expected). Lodestar has closed the connection."
        case .modeNotProved:
            return "Lodestar could not find out in which mode the radio is. Connect again."
        case .unrecognizedFraming(let firstByte):
            return "The device sent something that a TH-D75 does not send. It began with the byte 0x"
                + String(format: "%02X", firstByte) + ". Lodestar has closed the connection."
        case .terminalModeNotEngaged(let window, let lastObservation):
            let time = window.formatted(.units(allowed: [.seconds], width: .wide))
            return "\(TerminalModeMenu.dvGateway.name) and \(TerminalModeMenu.dvGatewayMode.name) "
                + "are set, but the radio did not answer in Terminal Mode within \(time). "
                + "\(lastObservation.asSentence) When its display shows TERM, connect again."
        }
    }
}
