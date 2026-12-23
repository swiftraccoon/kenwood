// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import XCTest
@testable import Lodestar

@MainActor
final class ReflectorCoordinatorTests: XCTestCase {
    private var settings = SavedSettings([])

    override func setUp() async throws {
        settings = SavedSettings(Station.settings + [
            "lodestar.recentlyHeardArchive", "lodestar.persistRecentlyHeard",
        ])
    }

    override func tearDown() async throws {
        settings.restore()
    }

    func testEventsApplyInArrivalOrder() async throws {
        // setUp cleared the persisted keys, so `recentlyHeard` starts
        // empty regardless of prior app runs: hermetic like CI.
        let station = Station()
        let coordinator = station.coordinator
        await coordinator.connect(to: .first)
        let observer = station.network.sessions[0].observer
        var seen: [String] = []
        coordinator.relayHook = { event in
            switch event {
            case .voiceStart: seen.append("start")
            case .voiceFrame: seen.append("frame")
            case .voiceEnd: seen.append("end")
            default: break
            }
        }
        // Fire a start + 20 frames + end from off the main actor, the
        // way the tokio callback does.
        await Task.detached {
            observer.onEvent(event: .start(of: 1, from: "W1AW"))
            for seq in UInt8(0)..<20 {
                observer.onEvent(event: .frame(of: 1, seq))
            }
            observer.onEvent(event: .end(of: 1))
        }.value
        // Poll until all 22 events pump through the serial mailbox, with a
        // 2 s deadline. A fixed sleep is flaky on a loaded machine; polling
        // is deterministic once ordering is guaranteed.
        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        while seen.count < 22, ContinuousClock.now < deadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }

        XCTAssertEqual(seen.first, "start", "header must be applied before any frame")
        XCTAssertEqual(seen.last, "end")
        XCTAssertEqual(seen.count, 22)
        XCTAssertEqual(coordinator.recentlyHeard.count, 1,
                       "in-order delivery must produce exactly one heard entry")
    }

    func testHeardEntryIdentitySurvivesPersistenceRoundTrip() throws {
        // setUp cleared the archive, so both coordinators below see
        // only what this test writes.
        let coordinator = Station().coordinator
        coordinator.persistRecentlyHeard = true
        coordinator.logLocalTransmission(
            mycall: "W1AW", suffix: "", urcall: "CQCQCQ",
            startedAt: .now, frames: 10, text: nil
        )
        let originalId = try XCTUnwrap(coordinator.recentlyHeard.first?.id)

        let reloaded = Station().coordinator
        XCTAssertEqual(reloaded.recentlyHeard.first?.id, originalId,
                       "list identity must survive a relaunch")
    }
}
