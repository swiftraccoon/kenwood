// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import XCTest
@testable import Lodestar

/// How `ReflectorCoordinator` makes, keeps and ends links. Nothing here
/// uses a network, an audio device or a notification.
@MainActor
final class ReflectorLinkTests: XCTestCase {
    private var settings = SavedSettings([])

    override func setUp() async throws {
        settings = SavedSettings(Station.settings + [
            "lodestar.autoConnectReflector", "lodestar.persistRecentlyHeard",
        ])
    }

    override func tearDown() async throws {
        settings.restore()
    }

    // MARK: - A link that breaks

    func testABrokenLinkIsTriedThreeTimesAndTheAudioRunsUntilThen() async {
        let station = Station()
        await station.coordinator.connect(to: .first)
        XCTAssertEqual(station.coordinator.state, .connected)

        var audioRan: [Bool] = []
        station.network.onAttempt = { audioRan.append(station.audio.isRunning) }
        station.network.failures = .max
        station.network.sessions[0].end(.networkFailed)

        let gaveUp = await becomesTrue { !station.coordinator.wantsLink }
        XCTAssertTrue(gaveUp, "the attempts must come to an end")
        XCTAssertEqual(station.pauses.asked, [.seconds(5), .seconds(15), .seconds(45)])
        XCTAssertEqual(audioRan, [true, true, true], "the audio keeps the app awake")
        XCTAssertFalse(station.audio.isRunning, "without a link the app can suspend")
        XCTAssertEqual(station.audio.stops, 1)
        XCTAssertEqual(station.coordinator.state, .failed("no answer"))
        XCTAssertEqual(station.notifier.told, ["disconnected: network failed"])
    }

    func testABrokenLinkComesBackWithTheThirdAttempt() async {
        let station = Station()
        await station.coordinator.connect(to: .first)
        station.network.failures = 2
        station.network.sessions[0].end(.keepaliveTimeout)

        let isBack = await becomesTrue { station.notifier.told.count == 2 }
        XCTAssertTrue(isBack, "the user must hear of both changes")
        XCTAssertEqual(
            station.notifier.told, ["disconnected: keepalive timeout", "reconnected: REF900"]
        )
        XCTAssertEqual(station.coordinator.state, .connected)
        XCTAssertEqual(station.coordinator.connectedReflector, .first)
        XCTAssertTrue(station.coordinator.activeSession === station.network.sessions.last)
        XCTAssertNil(station.coordinator.lastError)
        XCTAssertEqual(station.audio.stops, 0, "the audio must not stop in between")

        await settle()
        XCTAssertEqual(station.network.attempts, 4, "a link that is up ends the attempts")
    }

    func testALinkThatBreaksBeforeItIsReportedIsMadeAgain() async {
        let station = Station()
        station.network.handshake.close()
        let connection = Task { await station.coordinator.connect(to: .first) }
        let isAccepted = await becomesTrue { station.network.sessions.count == 1 }
        XCTAssertTrue(isAccepted)

        station.pauses.end.close()
        station.network.sessions[0].end(.networkFailed)
        let isBroken = await becomesTrue { station.coordinator.state == .disconnected }
        XCTAssertTrue(isBroken)
        station.network.handshake.open()
        await connection.value
        XCTAssertEqual(
            station.coordinator.state, .disconnected,
            "the end of the link counts, not the late answer"
        )
        XCTAssertTrue(station.audio.isRunning)
        station.pauses.end.open()

        let isBack = await becomesTrue { station.coordinator.state == .connected }
        XCTAssertTrue(isBack)
        XCTAssertEqual(station.network.sessions.count, 2)
        XCTAssertTrue(station.coordinator.activeSession === station.network.sessions[1])
        XCTAssertTrue(station.audio.isRunning)
    }

    // MARK: - What the user wants comes first

    func testAfterTheUserEndsTheLinkThereIsNoAttempt() async {
        let station = Station()
        await station.coordinator.connect(to: .first)
        await station.coordinator.disconnect()
        await settle()

        XCTAssertEqual(station.network.attempts, 1)
        XCTAssertEqual(station.coordinator.state, .disconnected)
        XCTAssertNil(station.coordinator.lastError, "the user wanted this")
        XCTAssertEqual(station.notifier.told, [])
        XCTAssertFalse(station.audio.isRunning)

        // The next link is made again when it breaks.
        await station.coordinator.connect(to: .first)
        station.network.sessions[1].end(.networkFailed)
        let isBack = await becomesTrue { station.network.sessions.count == 3 }
        XCTAssertTrue(isBack, "an earlier end by the user must not count for this link")
    }

    /// A station whose link has broken, in the pause before the first
    /// attempt to make it again.
    private func stationInAPause(_ reflector: Reflector = .first) async -> Station {
        let station = Station()
        station.pauses.end.close()
        await station.coordinator.connect(to: reflector)
        station.network.sessions[0].end(.networkFailed)
        let isPausing = await becomesTrue { station.pauses.asked.count == 1 }
        XCTAssertTrue(isPausing)
        XCTAssertEqual(station.coordinator.state, .disconnected)
        XCTAssertTrue(station.coordinator.wantsLink)
        XCTAssertTrue(station.audio.isRunning)
        return station
    }

    func testTheUserEndsTheAttempts() async {
        let station = await stationInAPause()
        await station.coordinator.disconnect()
        XCTAssertFalse(station.coordinator.wantsLink)
        XCTAssertFalse(station.audio.isRunning)

        station.pauses.end.open()
        await settle()
        XCTAssertEqual(station.network.attempts, 1)
        XCTAssertEqual(station.coordinator.state, .disconnected)
    }

    func testAnotherReflectorEndsTheAttempts() async {
        let station = await stationInAPause()
        await station.coordinator.connect(to: .second)
        station.pauses.end.open()
        await settle()
        XCTAssertEqual(station.network.attempts, 2)
        XCTAssertEqual(station.coordinator.state, .connected)
        XCTAssertEqual(station.coordinator.connectedReflector, .second)
        XCTAssertEqual(station.audio.stops, 0)
    }

    func testAFailedChoiceEndsTheAttemptsToo() async {
        let station = await stationInAPause()
        station.network.failures = 1
        await station.coordinator.connect(to: .second)
        XCTAssertFalse(station.audio.isRunning, "nothing is left that needs it")

        station.pauses.end.open()
        await settle()
        XCTAssertEqual(station.network.attempts, 2)
        XCTAssertEqual(station.coordinator.state, .failed("no answer"))
    }

    func testALinkThatComesAfterTheUserHasGivenUpIsEnded() async {
        let station = Station()
        station.network.handshake.close()
        let connection = Task { await station.coordinator.connect(to: .first) }
        let isAccepted = await becomesTrue { station.network.sessions.count == 1 }
        XCTAssertTrue(isAccepted)

        await station.coordinator.disconnect()
        station.network.handshake.open()
        await connection.value
        XCTAssertEqual(station.network.sessions[0].calls, [.disconnect])
        XCTAssertEqual(station.coordinator.state, .disconnected)
        XCTAssertNil(station.coordinator.activeSession)

        await settle()
        XCTAssertEqual(station.network.attempts, 1)
        XCTAssertFalse(station.audio.isRunning)
    }

    func testTheLastChoiceCounts() async {
        let station = Station()
        station.network.handshake.close()
        let earlier = Task { await station.coordinator.connect(to: .first) }
        let isAccepted = await becomesTrue { station.network.sessions.count == 1 }
        XCTAssertTrue(isAccepted)
        let later = Task { await station.coordinator.connect(to: .second) }
        let areBoth = await becomesTrue { station.network.sessions.count == 2 }
        XCTAssertTrue(areBoth)

        station.network.handshake.open()
        await earlier.value
        await later.value
        XCTAssertEqual(station.network.sessions[0].calls, [.disconnect])
        XCTAssertEqual(station.coordinator.state, .connected)
        XCTAssertEqual(station.coordinator.connectedReflector, .second)
        XCTAssertTrue(station.coordinator.activeSession === station.network.sessions[1])
    }

    func testWithoutACallsignThereIsNoAttempt() async {
        let station = Station()
        await station.coordinator.connect(to: .first)
        station.coordinator.callsign = ""
        await station.coordinator.connect(to: .second)
        XCTAssertEqual(station.coordinator.state, .connected, "the present link stays")
        XCTAssertEqual(station.coordinator.connectedReflector, .first)
        XCTAssertNotNil(station.coordinator.lastError)

        await station.coordinator.disconnect()
        await station.coordinator.connect(to: .second)
        XCTAssertEqual(
            station.coordinator.state, .failed("Enter your operator callsign first.")
        )
        XCTAssertEqual(station.network.attempts, 1)
    }

    // MARK: - Links one after the other

    func testANewLinkWaitsForTheEndOfTheOldOne() async {
        let station = Station()
        await station.coordinator.connect(to: .first)
        let former = station.network.sessions[0]
        former.unlinking.close()

        let change = Task { await station.coordinator.connect(to: .second) }
        let isEnding = await becomesTrue { former.calls == [.disconnect] }
        XCTAssertTrue(isEnding)
        await settle()
        XCTAssertTrue(station.coordinator.isBusy)
        XCTAssertEqual(station.network.attempts, 1, "the reflector has yet to confirm the end")

        former.unlinking.open()
        await change.value
        XCTAssertEqual(station.network.attempts, 2)
        XCTAssertEqual(station.coordinator.state, .connected)
        XCTAssertFalse(station.coordinator.isBusy)
    }

    func testLateEventsOfAnEarlierLinkLeaveTheNewOneAlone() async {
        let station = Station()
        var relayed: [ReflectorEvent] = []
        station.coordinator.relayHook = { relayed.append($0) }
        await station.coordinator.connect(to: .first)
        let former = station.network.sessions[0]
        former.reportsLate = true
        former.receive(.start(of: 1, from: "W1AW"), .frame(of: 1))
        let isHeard = await becomesTrue { station.coordinator.currentStream?.framesReceived == 1 }
        XCTAssertTrue(isHeard)

        await station.coordinator.connect(to: .second)
        let present = station.network.sessions[1]
        present.receive(.start(of: 2, from: "N0CALL"))
        former.receive(.frame(of: 1, 1))
        former.end(.networkFailed)
        present.receive(.frame(of: 2))
        let isDone = await becomesTrue { station.coordinator.currentStream?.framesReceived == 1 }
        XCTAssertTrue(isDone, "the transmission of the new link goes on")

        XCTAssertEqual(station.coordinator.currentStream?.mycall, "N0CALL")
        XCTAssertEqual(station.coordinator.state, .connected)
        XCTAssertEqual(station.coordinator.connectedReflector, .second)
        XCTAssertTrue(station.coordinator.activeSession === present)
        XCTAssertNil(station.coordinator.lastError)
        XCTAssertEqual(station.notifier.told, [])
        XCTAssertEqual(station.audio.stops, 0)
        XCTAssertEqual(station.network.attempts, 2)

        // The transmission of the earlier link comes to its own end, once.
        XCTAssertEqual(station.coordinator.recentlyHeard.map(\.mycall), ["W1AW"])
        XCTAssertEqual(station.coordinator.recentlyHeard.first?.frames, 2)
        XCTAssertEqual(
            station.coordinator.recentlyHeard.first?.endReason, "interrupted: network failed"
        )

        // The radio hears only the present link.
        XCTAssertEqual(relayed, [
            .connected, .start(of: 1, from: "W1AW"), .frame(of: 1),
            .connected, .start(of: 2, from: "N0CALL"), .frame(of: 2),
        ])
    }

    func testLateVoiceDoesNotStartTheAudioAgain() async {
        let station = Station()
        await station.coordinator.connect(to: .first)
        let former = station.network.sessions[0]
        former.reportsLate = true
        former.receive(.start(of: 1, from: "W1AW"))
        await station.coordinator.disconnect()
        XCTAssertFalse(station.audio.isRunning)

        for seq in UInt8(0)...20 { former.receive(.frame(of: 1, seq)) }
        former.receive(.end(of: 1))
        let isHeard = await becomesTrue { station.coordinator.recentlyHeard.count == 1 }
        XCTAssertTrue(isHeard)
        XCTAssertEqual(station.audio.samples, 0)
        XCTAssertFalse(station.audio.isRunning)
    }

    // MARK: - The start of the app

    func testTheStartOfTheAppTriesTheLastReflectorFourTimes() async throws {
        let known = try XCTUnwrap(defaultReflectors().first)
        let station = Station()
        station.coordinator.autoConnectReflector = true
        await station.coordinator.connect(to: known)
        await station.coordinator.disconnect()

        station.network.failures = .max
        await station.coordinator.tryAutoConnect()
        XCTAssertEqual(station.network.attempts, 5)
        XCTAssertEqual(station.pauses.asked, [.zero, .seconds(3), .seconds(10), .seconds(20)])
        XCTAssertEqual(station.notifier.told, ["Reflector failed: no answer"])
        XCTAssertFalse(station.audio.isRunning)
    }

    func testAReturnToTheAppLeavesTheAttemptsAlone() async throws {
        let known = try XCTUnwrap(defaultReflectors().first)
        let station = await stationInAPause(known)
        station.coordinator.autoConnectReflector = true
        let start = Task { await station.coordinator.tryAutoConnect() }
        await settle()
        XCTAssertEqual(station.pauses.asked, [.seconds(5)], "no second series beside the first")
        XCTAssertTrue(station.coordinator.wantsLink)
        station.pauses.end.open()
        await start.value
    }

    func testAChoiceOfTheUserEndsTheAttemptsOfTheStart() async throws {
        let known = try XCTUnwrap(defaultReflectors().first)
        let station = Station()
        station.coordinator.autoConnectReflector = true
        await station.coordinator.connect(to: known)
        await station.coordinator.disconnect()

        station.pauses.end.close()
        let start = Task { await station.coordinator.tryAutoConnect() }
        let isPausing = await becomesTrue { station.pauses.asked.count == 1 }
        XCTAssertTrue(isPausing)
        await station.coordinator.connect(to: .second)
        station.pauses.end.open()
        await start.value
        XCTAssertEqual(station.network.attempts, 2)
        XCTAssertEqual(station.coordinator.connectedReflector, .second)
        XCTAssertEqual(station.notifier.told, [])
    }
}
