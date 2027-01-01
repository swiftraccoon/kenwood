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
    /// An iPad does that for about 30 seconds. Then `isOver` runs, and has a
    /// few seconds before the system suspends the app.
    static func request(
        isOver: @escaping @MainActor @Sendable () -> Void
    ) -> @MainActor () -> Void {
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
    private var identifier: UIBackgroundTaskIdentifier = .invalid

    init(isOver: @escaping @MainActor @Sendable () -> Void) {
        identifier = UIApplication.shared.beginBackgroundTask(withName: "Radio set-up") {
            isOver()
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
