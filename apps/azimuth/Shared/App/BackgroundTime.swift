// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

#if os(iOS)
import UIKit
#endif

/// Time that an iPad gives the app after the user has left it. A Mac does not
/// suspend an app, so there is nothing to ask for.
@MainActor
enum BackgroundTime {
    /// Keep the app awake until the returned closure runs.
    ///
    /// An iPad does that for about 30 seconds. Then `isOver` runs. If it returns
    /// `true`, the radio needs a moment, and gets it before the system suspends
    /// the app. What runs then goes on when the user comes back.
    static func request(
        isOver: @escaping @MainActor @Sendable () -> Bool
    ) -> @MainActor @Sendable () -> Void {
        #if os(iOS)
        let task = BackgroundTask(isOver: isOver)
        return { task.end() }
        #else
        return {}
        #endif
    }
}

#if os(iOS)
/// One request to the system. It must be ended also after its time is over, or
/// the system ends the app.
@MainActor
private final class BackgroundTask {
    /// How long the radio gets when the time is over, in seconds. A page of its
    /// memory and the end of programming mode take a fraction of one. The system
    /// ends an app that takes much longer.
    private static let lastMoment: TimeInterval = 2

    private var identifier: UIBackgroundTaskIdentifier = .invalid

    init(isOver: @escaping @MainActor @Sendable () -> Bool) {
        identifier = UIApplication.shared.beginBackgroundTask(withName: "Radio connection") {
            // The system suspends the app after this. The core and the port do
            // not need this thread, so it can wait for them.
            if isOver() { Thread.sleep(forTimeInterval: Self.lastMoment) }
            self.end()
        }
    }

    func end() {
        guard identifier != .invalid else { return }
        UIApplication.shared.endBackgroundTask(identifier)
        identifier = .invalid
    }
}
#endif
