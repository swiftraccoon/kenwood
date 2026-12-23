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
@Observable
@MainActor
public final class SessionCoordinator {
    public let transport: TransportCoordinator
    public let reflector: ReflectorCoordinator
    public let relay: RelayCoordinator

    /// `true` between `activate()` and `deactivate()`; gates the
    /// observation re-arm loop below.
    private var preconditionsActive = false

    public init(
        transport: TransportCoordinator,
        reflector: ReflectorCoordinator
    ) {
        self.transport = transport
        self.reflector = reflector
        self.relay = RelayCoordinator(transport: transport, reflector: reflector)
    }

    /// Start watching for precondition changes. Idempotent.
    ///
    /// Also kicks off per-coordinator auto-connect attempts. Both are
    /// guarded internally: `tryAutoConnect()` no-ops when its toggle
    /// is off, when a session is already live, or when the remembered
    /// identifier isn't available on the device.
    public func activate() {
        guard !preconditionsActive else { return }
        preconditionsActive = true
        // Kick off auto-connect in the background; it guards on its
        // own preconditions, so this is safe to call unconditionally
        // every time the view reappears.
        let transport = self.transport
        let reflector = self.reflector
        Task { @MainActor in
            await transport.tryAutoConnect()
            await reflector.tryAutoConnect()
        }

        // Reconcile once for the current state, then react to changes
        // via observation tracking instead of a polling loop.
        Task { @MainActor [weak self] in
            await self?.reconcileRelay()
        }
        observePreconditions()
    }

    /// Stop watching. Idempotent.
    public func deactivate() {
        preconditionsActive = false
    }

    /// Graceful shutdown: send the reflector unlink packet and close
    /// the radio transport so the reflector clears the session
    /// immediately instead of waiting ~30–60 s for keepalive timeout.
    /// Called when the app goes to the background and wants no link, so
    /// the next launch's auto-connect lands cleanly.
    public func shutdown() async {
        deactivate()
        await relay.stop()
        if reflector.state == .connected {
            await reflector.disconnect()
        }
        if case .connected = transport.state {
            await transport.disconnect()
        }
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

    /// Re-arm `withObservationTracking` around the relay's inputs.
    /// Each change runs one reconcile and re-arms; `reconcileRelay`
    /// is idempotent so redundant wakeups are harmless. Observation
    /// fires once per registration, hence the explicit re-arm after
    /// every change.
    private func observePreconditions() {
        guard preconditionsActive else { return }
        withObservationTracking {
            _ = transport.radioMode
            _ = transport.state
            _ = reflector.state
            _ = relay.state
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in
                guard let self, self.preconditionsActive else { return }
                await self.reconcileRelay()
                self.observePreconditions()
            }
        }
    }

    /// Compare preconditions (`wantsRelay`) against the relay's
    /// current state and start/stop as needed. Idempotent; safe to
    /// call on every tick.
    ///
    /// Nothing watches the preconditions while the relay starts or
    /// stops, so this compares again when they have changed meanwhile.
    func reconcileRelay() async {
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
