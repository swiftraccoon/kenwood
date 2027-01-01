// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import XCTest
@testable import Lodestar

/// Notification Center, and the user whom it asks. Shows nothing.
@MainActor
private final class StandInCenter {
    private struct Refused: Error {}

    /// The user answers here whether notifications may appear.
    let answer = Gate()
    private(set) var questions = 0
    private(set) var shown: [NotificationManager.Message] = []
    /// It takes no message with this ID.
    var refused: String?

    func makeManager() -> NotificationManager {
        NotificationManager(
            ask: { await self.ask() },
            add: { try await self.show($0) }
        )
    }

    private func ask() async {
        questions += 1
        await answer.pass()
    }

    private func show(_ message: NotificationManager.Message) async throws {
        guard message.id != refused else { throw Refused() }
        shown.append(message)
    }
}

/// What reaches Notification Center, and when.
@MainActor
final class NotificationManagerTests: XCTestCase {
    func testTheFirstMessagesWaitForTheAnswerOfTheUser() async {
        let center = StandInCenter()
        center.answer.close()
        let manager = center.makeManager()
        manager.radioDisconnected()
        manager.reflectorReconnected(name: "REF900")
        let isAsked = await becomesTrue { center.questions == 1 }
        XCTAssertTrue(isAsked)
        await settle()
        XCTAssertEqual(center.shown, [], "the system drops what comes before the answer")

        center.answer.open()
        let areShown = await becomesTrue { center.shown.count == 2 }
        XCTAssertTrue(areShown)
        manager.reflectorDisconnected(reason: "network failed")
        let isShown = await becomesTrue { center.shown.count == 3 }
        XCTAssertTrue(isShown)
        XCTAssertEqual(center.shown.map(\.title), [
            "Radio disconnected", "Reconnected to REF900", "Reflector disconnected",
        ])
        XCTAssertEqual(center.questions, 1)
    }

    func testAMessageThatIsRefusedDoesNotHoldTheNext() async {
        let center = StandInCenter()
        center.refused = "radio-disconnected"
        let manager = center.makeManager()
        manager.radioDisconnected()
        manager.reflectorReconnected(name: "REF900")
        let isShown = await becomesTrue { center.shown.count == 1 }
        XCTAssertTrue(isShown)
    }

    /// An iPad has the radio at a cable, and a link needs no radio.
    func testTheTextsHoldForEveryConnection() async {
        let center = StandInCenter()
        let manager = center.makeManager()
        manager.radioDisconnected()
        manager.reflectorReconnected(name: "REF900")
        let areShown = await becomesTrue { center.shown.count == 2 }
        XCTAssertTrue(areShown)
        for word in ["Bluetooth", "USB", "relay"] {
            XCTAssertFalse(center.shown.contains { $0.body.contains(word) }, word)
        }
    }
}
