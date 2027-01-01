// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import AppKit
import XCTest
@testable import Lodestar

/// How long a Quit waits. No test quits an app.
@MainActor
final class QuitDelegateTests: XCTestCase {
    private let delegate = QuitDelegate()
    /// What the app ends before it quits waits here.
    private let ending = Gate()
    private var replies = 0

    private func quit(within limit: TimeInterval) -> NSApplication.TerminateReply {
        delegate.beforeQuit = { [ending] in await ending.pass() }
        return delegate.quit(within: limit) { self.replies += 1 }
    }

    func testQuitWaitsUntilEverythingHasEnded() async {
        ending.close()
        XCTAssertEqual(quit(within: 60), .terminateLater)
        await settle()
        XCTAssertEqual(replies, 0)
        ending.open()
        let hasReplied = await becomesTrue { self.replies == 1 }
        XCTAssertTrue(hasReplied)
    }

    func testQuitWaitsNoLongerThanItsLimit() async {
        ending.close()
        XCTAssertEqual(quit(within: 0.02), .terminateLater)
        let hasReplied = await becomesTrue { self.replies == 1 }
        XCTAssertTrue(hasReplied)
        ending.open()
        await settle()
        XCTAssertEqual(replies, 1, "AppKit takes one reply")
    }

    func testAQuitThatIsOverGetsNoSecondReply() async {
        XCTAssertEqual(quit(within: 0.05), .terminateLater)
        let hasReplied = await becomesTrue { self.replies == 1 }
        XCTAssertTrue(hasReplied)
        try? await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(replies, 1, "the limit has passed")
    }

    func testTheLimitHoldsWhereNoTaskRuns() async {
        XCTAssertEqual(quit(within: 0.02), .terminateLater)
        // This task waits in a run loop, as AppKit does. No other one runs.
        waitInTheRunLoop(for: 0.2)
        XCTAssertEqual(replies, 1)
    }

    func testASecondQuitDoesNotWait() async {
        ending.close()
        XCTAssertEqual(quit(within: 60), .terminateLater)
        XCTAssertEqual(quit(within: 60), .terminateNow)
        ending.open()
        let hasReplied = await becomesTrue { self.replies == 1 }
        XCTAssertTrue(hasReplied)
    }

    /// From Quit to the radio: neither the limit nor a second Quit leaves it
    /// in programming mode.
    func testNothingCutsOffARadioInProgrammingMode() async {
        let settings = SavedSettings(Station.settings + [
            "lodestar.autoConnectRadio", "lodestar.rememberedRadioAddress",
            "lodestar.rememberedRadioName",
        ])
        defer { settings.restore() }
        let radio = MenuRadio()
        let session = SessionCoordinator(
            transport: await .connected(to: radio), reflector: Station().coordinator
        )
        await radio.hold(at: 8)
        let button = Call { await session.transport.enableReflectorTerminalMode() }
        let isThere = await becomesTrue { await radio.isHolding }
        XCTAssertTrue(isThere)

        delegate.attach(to: session)
        let quit = { self.delegate.quit(within: 0.02) { self.replies += 1 } }
        XCTAssertEqual(quit(), .terminateLater)
        try? await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(replies, 0, "the limit without the radio has passed")
        XCTAssertEqual(quit(), .terminateLater)

        await radio.goOn()
        let hasReplied = await becomesTrue { self.replies == 1 && button.hasReturned }
        XCTAssertTrue(hasReplied)
        let isProgramming = await radio.isProgramming
        XCTAssertFalse(isProgramming)
        await settle()
        XCTAssertEqual(replies, 1, "AppKit takes one reply")
    }

    private func waitInTheRunLoop(for time: TimeInterval) {
        RunLoop.main.run(until: Date(timeIntervalSinceNow: time))
    }
}
