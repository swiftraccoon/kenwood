// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

#if os(macOS)
import AppKit

/// Gives the app a short time to end what it has open before it quits.
@MainActor
final class QuitDelegate: NSObject, NSApplicationDelegate {
    /// Runs when the user quits the app.
    var beforeQuit: @MainActor () async -> Void = {}

    /// Runs before that, and at every other Quit. Returns how long the radio
    /// needs at most to leave programming mode, or `nil` if it is not in it.
    var timeForRadio: @MainActor () -> Duration? = { nil }

    private var isQuitting = false

    /// End the link and the connection to the radio of `session` at Quit.
    func attach(to session: SessionCoordinator) {
        timeForRadio = { session.transport.beginToLeave() }
        beforeQuit = { await session.prepareToQuit() }
    }

    /// Waits for `beforeQuit` for at most 2 seconds, the time that the core
    /// gives a reflector to confirm the end of a link, and `timeForRadio`.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        quit(within: 2) { sender.reply(toApplicationShouldTerminate: true) }
    }

    /// Run `beforeQuit`. `reply` runs once: after that, or after `limit`
    /// seconds and `timeForRadio`.
    ///
    /// A second Quit does not wait, unless the radio is in programming mode:
    /// it would stay there until someone switches it off. The reply to the
    /// first one ends the app then.
    func quit(
        within limit: TimeInterval, reply: @escaping @MainActor @Sendable () -> Void
    ) -> NSApplication.TerminateReply {
        let radioTime = timeForRadio()
        guard !isQuitting else { return radioTime == nil ? .terminateNow : .terminateLater }
        isQuitting = true
        let limit = limit + (radioTime ?? .zero) / .seconds(1)
        // AppKit waits for the reply in the run loop, in the mode of a modal
        // panel. If a task has called Quit, no other task runs there, so a
        // timer keeps the limit.
        let timer = Timer(timeInterval: limit, repeats: false) { _ in
            MainActor.assumeIsolated { reply() }
        }
        for mode in [RunLoop.Mode.modalPanel, .common] {
            RunLoop.main.add(timer, forMode: mode)
        }
        Task {
            await beforeQuit()
            // A timer that has fired is no longer valid.
            guard timer.isValid else { return }
            timer.invalidate()
            reply()
        }
        return .terminateLater
    }
}
#endif
