// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import OSLog
import UserNotifications

private let log = Logger(subsystem: "org.swiftraccoon.lodestar", category: "notifications")

/// What the coordinators tell the user outside of the window. Tests put a
/// stand-in here, so that nothing appears on the screen.
@MainActor
protocol UserNotifier {
    func reflectorDisconnected(reason: String)
    func reflectorReconnected(name: String)
    func reflectorGivenUp(name: String, reason: String)
    func radioDisconnected()
    func autoConnectFailed(what: String, reason: String)
}

extension NotificationManager: UserNotifier {}

/// Thin wrapper around `UNUserNotificationCenter` for the passive
/// signals the app surfaces when its window isn't front-most: the link to
/// the reflector or to the radio is lost, or is not made again.
///
/// Per Apple HIG: notifications should be infrequent, actionable,
/// and mirror something the user could already see in the window
/// they're not looking at. It does **not** notify on every heard
/// station: that would become spam for any active reflector.
@MainActor
public final class NotificationManager {
    public static let shared = NotificationManager(
        ask: { await NotificationManager.askUser() },
        add: { try await NotificationManager.addToCenter($0) }
    )

    /// One notification.
    struct Message: Equatable, Sendable {
        /// The kind of the message. One that comes later takes the place of
        /// an earlier one of its kind in Notification Center.
        let id: String
        let title: String
        let body: String
        var hasSound = false
    }

    private let ask: @Sendable () async -> Void
    private let add: @Sendable (Message) async throws -> Void

    /// Posts the newest message, after all those before it.
    private var newest: Task<Void, Never>?

    /// `ask` returns when the user has answered whether notifications may
    /// appear, and `add` shows one. Tests pass stand-ins for both.
    init(
        ask: @escaping @Sendable () async -> Void,
        add: @escaping @Sendable (Message) async throws -> Void
    ) {
        self.ask = ask
        self.add = add
    }

    /// Reflector link dropped unexpectedly.
    public func reflectorDisconnected(reason: String) {
        post(Message(
            id: "reflector-disconnected",
            title: "Reflector disconnected",
            body: reason,
            hasSound: true
        ))
    }

    /// Auto-reconnect succeeded after a prior failure.
    public func reflectorReconnected(name: String) {
        post(Message(
            id: "reflector-reconnected",
            title: "Reconnected to \(name)",
            body: "The link is up again."
        ))
    }

    /// The last attempt to make a broken link again has failed.
    public func reflectorGivenUp(name: String, reason: String) {
        post(Message(
            id: "reflector-given-up",
            title: "No link to \(name)",
            body: "Lodestar has given up. The last attempt failed: \(reason)",
            hasSound: true
        ))
    }

    /// The Bluetooth or USB connection to the radio ended by itself.
    public func radioDisconnected() {
        post(Message(
            id: "radio-disconnected",
            title: "Radio disconnected",
            body: "The connection to the TH-D75 was lost. Lodestar tries to connect again.",
            hasSound: true
        ))
    }

    /// The last attempt of auto-connect has failed.
    public func autoConnectFailed(what: String, reason: String) {
        post(Message(
            id: "autoconnect-failed-\(what)",
            title: "\(what) auto-connect failed",
            body: reason
        ))
    }

    // MARK: - Private

    /// Show the message after those before it. The first one asks the user,
    /// and waits for the answer: the system drops what comes before that.
    private func post(_ message: Message) {
        let before = newest
        newest = Task { [ask, add] in
            if let before { await before.value } else { await ask() }
            do {
                try await add(message)
            } catch {
                log.error("Failed to post notification \(message.id): \(error)")
            }
        }
    }

    private nonisolated static func askUser() async {
        do {
            let isAllowed = try await UNUserNotificationCenter.current()
                .requestAuthorization(options: [.alert, .sound])
            log.info("Notification auth granted: \(isAllowed)")
        } catch {
            log.error("Notification auth failed: \(error)")
        }
    }

    private nonisolated static func addToCenter(_ message: Message) async throws {
        let content = UNMutableNotificationContent()
        content.title = message.title
        content.body = message.body
        if message.hasSound { content.sound = .defaultCritical }
        try await UNUserNotificationCenter.current().add(
            UNNotificationRequest(identifier: message.id, content: content, trigger: nil)
        )
    }
}
