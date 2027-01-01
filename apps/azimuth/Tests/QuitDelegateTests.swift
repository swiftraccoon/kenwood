// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import AppKit
import XCTest
@testable import Azimuth

/// How long a Quit waits, and what it answers. No test quits an app.
@MainActor
final class QuitDelegateTests: XCTestCase {
    private let delegate = QuitDelegate()
    /// The work with the radio waits here.
    private let work = Gate()
    private var beginnings = 0
    /// What the user has to read, or `nil` if the app quits.
    private var replies: [String?] = []

    private func quit(
        within limit: TimeInterval = 60, problem: String? = nil
    ) -> NSApplication.TerminateReply {
        delegate.needsTime = { true }
        delegate.finish = { [self] in
            beginnings += 1
            await work.pass()
            return problem
        }
        return delegate.quit(within: limit) { self.replies.append($0) }
    }

    func testTheAppQuitsAtOnceIfThereIsNothingToFinish() {
        delegate.finish = {
            XCTFail("There is nothing to finish")
            return nil
        }
        let reply = delegate.quit(within: 60) { _ in XCTFail("The answer is known already") }
        XCTAssertEqual(reply, .terminateNow)
    }

    func testQuitWaitsUntilTheWorkWithTheRadioHasEnded() async throws {
        work.close()
        XCTAssertEqual(quit(), .terminateLater)
        await settle()
        XCTAssertEqual(replies, [])
        work.open()
        try await waitFor { self.replies == [nil] }
    }

    func testAnotherQuitChangesNothing() async throws {
        work.close()
        XCTAssertEqual(quit(), .terminateLater)
        XCTAssertEqual(quit(), .terminateCancel)
        await settle()
        XCTAssertEqual(quit(), .terminateCancel)
        XCTAssertEqual(replies, [], "The app must not end in the middle of a write")
        work.open()
        try await waitFor { self.replies == [nil] }
        XCTAssertEqual(beginnings, 1)
    }

    func testTheAppStaysOpenIfTheUserHasToReadSomething() async throws {
        let problem = "The radio gave no answer."
        XCTAssertEqual(quit(problem: problem), .terminateLater)
        try await waitFor { self.replies == [problem] }

        XCTAssertEqual(quit(), .terminateLater, "The next Quit works")
        try await waitFor { self.replies == [problem, nil] }
    }

    func testQuitWaitsNoLongerThanItsLimit() async throws {
        work.close()
        XCTAssertEqual(quit(within: 0.02), .terminateLater)
        try await waitFor { self.replies == [nil] }
        work.open()
        await settle()
        XCTAssertEqual(replies, [nil], "AppKit takes one reply")
    }

    func testAQuitThatIsOverGetsNoSecondReply() async throws {
        XCTAssertEqual(quit(within: 0.05), .terminateLater)
        try await waitFor { self.replies == [nil] }
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(replies, [nil], "The limit has passed")
    }

    func testTheLimitHoldsWhereNoTaskRuns() async {
        work.close()
        XCTAssertEqual(quit(within: 0.02), .terminateLater)
        // This task waits in a run loop, as AppKit does. No other one runs.
        waitInTheRunLoop(for: 0.2)
        XCTAssertEqual(replies, [nil])
        work.open()
    }

    private func waitInTheRunLoop(for time: TimeInterval) {
        let end = Date(timeIntervalSinceNow: time)
        while Date.now < end, RunLoop.main.run(mode: .modalPanel, before: end) {}
    }
}
