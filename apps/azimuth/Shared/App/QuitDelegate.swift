// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

#if os(macOS)
import AppKit

/// Keeps the app open until it has finished with the radio.
@MainActor
final class QuitDelegate: NSObject, NSApplicationDelegate {
    /// How long a Quit waits at most. Nothing takes longer than a change of all
    /// memories over Bluetooth: about three and a half minutes. This is
    /// calculated, not measured.
    static let limit: TimeInterval = 300

    /// Whether the radio needs time before the app may quit.
    var needsTime: @MainActor () -> Bool = { false }

    /// Finishes with the radio. Returns what the user has to read before the app
    /// quits, or `nil`. The windows of the app show it too.
    var finish: @MainActor () async -> String? = { nil }

    private var isWaiting = false

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        quit(within: Self.limit) { problem in
            sender.reply(toApplicationShouldTerminate: problem == nil)
            let hasWindow = sender.windows.contains { $0.isVisible && $0.canBecomeMain }
            if let problem, !hasWindow { Self.show(problem) }
        }
    }

    /// Tell why the app is still open.
    private static func show(_ problem: String) {
        // A task would let no other one run until the alert is closed.
        RunLoop.main.perform {
            MainActor.assumeIsolated {
                let alert = NSAlert()
                alert.messageText = "Radio Problem"
                alert.informativeText = problem
                NSApp.activate()
                alert.runModal()
            }
        }
    }

    /// Run `finish`, if the radio needs time. `reply` runs once: after that, or
    /// after `limit` seconds. The app quits unless there is something to read.
    ///
    /// Another Quit in this time changes nothing. The app would end in the middle
    /// of a change of the radio.
    func quit(
        within limit: TimeInterval, reply: @escaping @MainActor @Sendable (String?) -> Void
    ) -> NSApplication.TerminateReply {
        guard !isWaiting else { return .terminateCancel }
        guard needsTime() else { return .terminateNow }
        isWaiting = true
        // AppKit waits for the reply in the run loop, in the mode of a modal
        // panel. If a task has called Quit, no other task runs there, so a
        // timer keeps the limit.
        let timer = Timer(timeInterval: limit, repeats: false) { _ in
            MainActor.assumeIsolated { reply(nil) }
        }
        for mode in [RunLoop.Mode.modalPanel, .common] {
            RunLoop.main.add(timer, forMode: mode)
        }
        Task {
            let problem = await finish()
            // A timer that has fired is no longer valid.
            guard timer.isValid else { return }
            timer.invalidate()
            isWaiting = false
            reply(problem)
        }
        return .terminateLater
    }
}
#endif
