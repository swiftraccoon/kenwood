// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import Observation
import OSLog
import SwiftUI

private let log = Logger(subsystem: "org.swiftraccoon.lodestar", category: "session")

/// Orchestrates the full "radio ↔ reflector ↔ audio" chain so the UI
/// doesn't have to. Specifically: **auto-starts the relay** whenever
/// the radio is in MMDVM mode AND a reflector session is live, and
/// auto-stops it when either precondition drops.
///
/// Users never toggle relay: they just connect a radio and pick a
/// reflector, and audio flows.
///
/// Runs auto-connect each time that the user opens the app. Closes the
/// radio when the app is in the background and no link keeps it awake.
@Observable
@MainActor
public final class SessionCoordinator {
    public let transport: TransportCoordinator
    public let reflector: ReflectorCoordinator
    public let relay: RelayCoordinator

    /// The last phase of each window.
    private var windows: [UUID: ScenePhase] = [:]

    /// The phase of the app is that of its most active window. `nil`
    /// before there is a window.
    private var appPhase: ScenePhase? { windows.values.max() }

    /// Whether auto-connect runs with the next active window. The radio and
    /// the link each have their own, so that neither brings the other back.
    private struct AutoConnect {
        /// The user opens the app with that window.
        var isOpening = true
        /// It has failed since a window was active.
        private var hasFailedUnseen = false
        private var hadFailed = false

        /// The state has changed. The user sees it if a window is active.
        mutating func follow(hasFailed: Bool, isSeen: Bool) {
            if hasFailed, !hadFailed { hasFailedUnseen = !isSeen }
            hadFailed = hasFailed
        }

        /// A window is active. Returns whether to connect. A failure counts
        /// only if nothing has come after it: the app can have connected
        /// again by itself, and the user can have disconnected.
        mutating func take(hasFailed: Bool) -> Bool {
            defer { (isOpening, hasFailedUnseen) = (false, false) }
            return isOpening || (hasFailedUnseen && hasFailed)
        }
    }

    private var radioAutoConnect = AutoConnect()
    private var linkAutoConnect = AutoConnect()

    public init(
        transport: TransportCoordinator,
        reflector: ReflectorCoordinator
    ) {
        self.transport = transport
        self.reflector = reflector
        self.relay = RelayCoordinator(transport: transport, reflector: reflector)
        reflector.beforeRest = { [weak self] in
            // Without a window, the user ends a link in the menu bar.
            await self?.closeRadioIfIdle(userEndedLink: self?.reflector.state == .disconnected)
        }
        followFailures()
        Task { [weak self] in await self?.followChanges() }
    }

    /// A window has changed its phase.
    public func window(_ id: UUID, changedTo phase: ScenePhase) {
        windows[id] = phase
        switch phase {
        case .active:
            autoConnect()
            Task { await transport.handleScenePhaseActive() }
        case .background:
            Task { await closeRadioIfIdle() }
        default:
            // An inactive window is still in the foreground: Notification
            // Center, a call, the app switcher.
            break
        }
    }

    /// Connect the radio and the reflector that are set to connect by
    /// themselves, each if the user opens the app now or has not seen that
    /// it failed. Does nothing more until one of the two is so again.
    public func autoConnect() {
        // The link does not wait for the radio, which can take 20 seconds.
        if radioAutoConnect.take(hasFailed: transport.state.hasFailed) {
            Task { await transport.tryAutoConnect() }
        }
        if linkAutoConnect.take(hasFailed: reflector.state.hasFailed) {
            Task { await reflector.tryAutoConnect() }
        }
    }

    /// Close the radio if the app is in the background and no link is
    /// wanted. The return opens the app again, but does not make a link that
    /// the user has ended meanwhile.
    private func closeRadioIfIdle(userEndedLink: Bool = false) async {
        guard appPhase == .background, !reflector.wantsLink else { return }
        radioAutoConnect.isOpening = true
        if !userEndedLink { linkAutoConnect.isOpening = true }
        await transport.handleScenePhaseBackground()
    }

    /// End the link and the connection to the radio, because the app
    /// quits. A transmission that runs gets its end first, on both sides,
    /// and a radio in programming mode leaves it.
    ///
    /// Neither side waits for the other. Returns when the reflector has
    /// confirmed the end or had its time for that, and the radio is closed.
    func prepareToQuit() async {
        async let link: Void = reflector.disconnect()
        async let radio: Void = transport.shutDown()
        _ = await (link, radio)
    }

    /// `true` iff the radio is in MMDVM mode and the reflector session
    /// is live, regardless of the relay's own state. Used purely as
    /// the "should this be running?" input to reconcile.
    public var wantsRelay: Bool {
        transport.radioMode == .mmdvm && reflector.state == .connected
    }

    /// Convenience for UI: describes the chain in one sentence.
    public var chainSummary: String {
        let radioPart: String
        switch transport.state {
        case _ where transport.mcpStatus.isRunning: radioPart = "Radio being set up"
        case .disconnected:  radioPart = "No radio"
        case .connecting:    radioPart = "Radio connecting"
        case .failed:        radioPart = "Radio failed"
        case .connected:
            switch transport.radioMode {
            case .mmdvm:        radioPart = "TH-D75 · MMDVM"
            case .cat:          radioPart = "TH-D75 · CAT (not ready)"
            case .unknown:      radioPart = "TH-D75 · probing"
            case .unrecognized: radioPart = "TH-D75 · unknown mode"
            }
        }

        let refPart: String
        switch reflector.state {
        case .disconnected:   refPart = "no reflector"
        case .connecting:     refPart = "reflector connecting"
        case .waiting(let next): refPart = "\(next.reflector) again at \(next.time)"
        case .failed:         refPart = "reflector failed"
        case .connected:
            if let r = reflector.connectedReflector {
                refPart = "\(r.name)\(reflector.reflectorModule)"
            } else {
                refPart = "linked"
            }
        }

        return "\(radioPart) ↔ \(refPart)"
    }

    // MARK: - Private

    /// Follow the radio, the link and the relay for as long as the app
    /// runs. A registration tells of one change only, so each change makes
    /// the next one.
    private func followChanges() async {
        await reconcileRelay()
        withObservationTracking {
            _ = transport.radioMode
            _ = transport.state
            _ = reflector.state
            _ = relay.state
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in await self?.followChanges() }
        }
    }

    /// Follow the failures of the radio and of the link, for as long as the
    /// app runs. The relay can take its time, so this does not wait for it.
    private func followFailures() {
        let (radio, link) = withObservationTracking {
            (transport.state.hasFailed, reflector.state.hasFailed)
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in self?.followFailures() }
        }
        let isSeen = appPhase == .active
        radioAutoConnect.follow(hasFailed: radio, isSeen: isSeen)
        linkAutoConnect.follow(hasFailed: link, isSeen: isSeen)
    }

    /// Compare preconditions (`wantsRelay`) against the relay's
    /// current state and start/stop as needed. Idempotent; safe to
    /// call on every tick.
    ///
    /// Nothing watches the preconditions while the relay starts or
    /// stops, so this compares again when they have changed meanwhile.
    private func reconcileRelay() async {
        var want: Bool
        repeat {
            want = wantsRelay
            let running = relay.state == .running || relay.state == .starting
            if want && !running {
                log.info("SessionCoordinator: auto-starting relay")
                await relay.start()
            } else if !want && running {
                log.info("SessionCoordinator: auto-stopping relay (preconditions lost)")
                await relay.stop()
            }
        } while want != wantsRelay
    }
}

private extension RadioTransportState {
    /// The radio could not be connected, or not connected again.
    var hasFailed: Bool {
        if case .failed = self { true } else { false }
    }
}

private extension ReflectorCoordinator.State {
    /// The link could not be made, or not made again.
    var hasFailed: Bool {
        if case .failed = self { true } else { false }
    }
}
