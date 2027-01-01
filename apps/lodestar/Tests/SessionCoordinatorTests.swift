// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import SwiftUI
import XCTest
@testable import Lodestar

/// When the app closes the radio by itself. Nothing here uses a network, a
/// radio, an audio device or a notification.
@MainActor
final class SessionCoordinatorTests: XCTestCase {
    private var settings = SavedSettings([])
    private let window = UUID()
    /// The radio of `app(of:)`. Its writes wait at `writing`.
    private var radio = SlowRadio()
    private let writing = Gate()
    /// Whether the audio ran each time the app closed the radio.
    private var audioRanAtClose: [Bool] = []

    override func setUp() async throws {
        settings = SavedSettings(Station.settings + [
            "lodestar.autoConnectRadio", "lodestar.rememberedRadioAddress",
            "lodestar.rememberedRadioName", "lodestar.autoConnectReflector",
            "lodestar.persistRecentlyHeard", "lodestar.monitorAudio",
        ])
    }

    override func tearDown() async throws {
        settings.restore()
    }

    /// The app with a radio that is connected, and one window in front of
    /// the user.
    private func app(of station: Station) async -> SessionCoordinator {
        radio = SlowRadio(writing: writing, onClose: {
            self.audioRanAtClose.append(station.audio.isRunning)
        })
        let session = SessionCoordinator(
            transport: await .connected(to: radio), reflector: station.coordinator
        )
        session.window(window, changedTo: .active)
        await settle()
        XCTAssertEqual(session.transport.state, .connected)
        return session
    }

    /// The app as above, whose user leaves while a link is being made.
    private func appWithoutUser(of station: Station) async -> (SessionCoordinator, Task<Void, Never>) {
        let session = await app(of: station)
        station.network.handshake.close()
        let connection = Task { await station.coordinator.connect(to: .first) }
        let hasBegun = await becomesTrue { station.network.attempts == 1 }
        XCTAssertTrue(hasBegun)
        session.window(window, changedTo: .background)
        await settle()
        XCTAssertEqual(session.transport.state, .connected)
        XCTAssertTrue(station.audio.isRunning, "it cannot begin in the background")
        return (session, connection)
    }

    func testALinkThatComesInTheBackgroundHasItsRadio() async {
        let station = Station()
        let (session, connection) = await appWithoutUser(of: station)
        station.network.handshake.open()
        await connection.value
        let isRelayed = await becomesTrue { session.relay.state == .running }
        XCTAssertTrue(isRelayed)
        XCTAssertEqual(session.transport.state, .connected)
        XCTAssertEqual(station.audio.stops, 0)
    }

    func testTheRadioIsClosedWhenTheLinkFailsInTheBackground() async {
        let station = Station()
        station.network.failures = 1
        let (session, connection) = await appWithoutUser(of: station)
        station.network.handshake.open()
        await connection.value
        XCTAssertEqual(session.transport.state, .disconnected)
        XCTAssertEqual(audioRanAtClose, [true], "the app must be awake until then")
        XCTAssertFalse(station.audio.isRunning)
    }

    func testTheLinkAtTheStartDoesNotWaitForTheRadio() async throws {
        let known = try XCTUnwrap(defaultReflectors().first)
        let station = Station()
        await station.coordinator.connect(to: known)
        await station.coordinator.disconnect()
        station.coordinator.autoConnectReflector = true
        let opening = Gate()
        let radio = SlowRadio(opening: opening)
        let transport = await TransportCoordinator.connected(to: radio)
        await transport.disconnect()
        transport.autoConnectRadio = true
        transport.bluetoothPairedDevicesProvider = { [.mockTHD75] }
        await radio.answerOnce()

        opening.close()
        let session = SessionCoordinator(transport: transport, reflector: station.coordinator)
        session.window(window, changedTo: .active)
        let isUp = await becomesTrue { station.coordinator.state == .connected }
        XCTAssertTrue(isUp)
        XCTAssertEqual(transport.state, .connecting)

        // The user leaves, and the radio still comes to the link.
        session.window(window, changedTo: .background)
        await settle()
        opening.open()
        let isRelayed = await becomesTrue { session.relay.state == .running }
        XCTAssertTrue(isRelayed)
    }

    func testAutoConnectRunsAgainWhenTheAppComesFromTheBackground() async throws {
        let known = try XCTUnwrap(defaultReflectors().first)
        let station = Station()
        let session = await app(of: station)
        await station.coordinator.connect(to: known)
        await station.coordinator.disconnect()
        station.coordinator.autoConnectReflector = true
        session.window(window, changedTo: .background)
        let isClosed = await becomesTrue { session.transport.state == .disconnected }
        XCTAssertTrue(isClosed)

        await radio.answerOnce()
        session.window(window, changedTo: .active)
        let isRelayed = await becomesTrue { session.relay.state == .running }
        XCTAssertTrue(isRelayed)
        XCTAssertEqual(station.coordinator.connectedReflector, known)
    }

    /// The app as above with auto-connect on, after it has given up a
    /// link while the window was in this phase.
    private func appThatHasGivenUp(
        of station: Station, in phase: ScenePhase
    ) async throws -> SessionCoordinator {
        let known = try XCTUnwrap(defaultReflectors().first)
        let session = await app(of: station)
        station.coordinator.autoConnectReflector = true
        await station.coordinator.connect(to: known)
        session.window(window, changedTo: phase)
        station.network.failures = 3
        station.network.sessions[0].end(.networkFailed)
        let hasGivenUp = await becomesTrue { !station.audio.isRunning }
        XCTAssertTrue(hasGivenUp)
        XCTAssertEqual(station.network.attempts, 4)
        await settle()
        await radio.answerOnce()
        return session
    }

    func testTheAppLinksAgainWhenItComesFromTheBackground() async throws {
        let station = Station()
        let session = try await appThatHasGivenUp(of: station, in: .background)
        session.window(window, changedTo: .active)
        let isBack = await becomesTrue { session.relay.state == .running }
        XCTAssertTrue(isBack, "the link and the radio must come back")
        XCTAssertEqual(station.network.attempts, 5)
    }

    func testTheAppLinksAgainWhenItHasGivenUpBehindAnInactiveWindow() async throws {
        let station = Station()
        let session = try await appThatHasGivenUp(of: station, in: .inactive)
        XCTAssertEqual(session.transport.state, .connected)
        session.window(window, changedTo: .active)
        let isBack = await becomesTrue { session.relay.state == .running }
        XCTAssertTrue(isBack)
        XCTAssertEqual(station.network.attempts, 5)
    }

    func testTheAppMakesNoLinkAgainThatTheUserHasSeenFail() async throws {
        let station = Station()
        let session = try await appThatHasGivenUp(of: station, in: .active)
        session.window(window, changedTo: .inactive)
        session.window(window, changedTo: .active)
        await settle()
        XCTAssertEqual(station.network.attempts, 4, "the user has seen the reason")

        session.window(window, changedTo: .background)
        let isClosed = await becomesTrue { session.transport.state == .disconnected }
        XCTAssertTrue(isClosed)
        session.window(window, changedTo: .active)
        let isBack = await becomesTrue { station.coordinator.state == .connected }
        XCTAssertTrue(isBack, "the app has been opened again")
    }

    func testALinkThatTheUserEndsIsNotMadeAgainBehindAnInactiveWindow() async throws {
        let known = try XCTUnwrap(defaultReflectors().first)
        let station = Station()
        let session = await app(of: station)
        station.coordinator.autoConnectReflector = true
        await station.coordinator.connect(to: known)
        session.window(window, changedTo: .inactive)
        // The menu bar of a Mac does this.
        await station.coordinator.disconnect()
        session.window(window, changedTo: .active)
        await settle()
        XCTAssertEqual(station.network.attempts, 1)
    }

    /// The app as above with a link and auto-connect for both, behind an
    /// inactive window. It has lost the radio there, and one attempt to
    /// connect it again has failed. The next one is due after `pause`.
    private func appThatHasLostTheRadio(
        of station: Station, nextAttemptAfter pause: UInt64
    ) async throws -> SessionCoordinator {
        let known = try XCTUnwrap(defaultReflectors().first)
        let session = await app(of: station)
        station.coordinator.autoConnectReflector = true
        session.transport.autoConnectRadio = true
        session.transport.bluetoothPairedDevicesProvider = { [.mockTHD75] }
        await station.coordinator.connect(to: known)
        session.window(window, changedTo: .inactive)

        let next = SlowRadio()
        await next.answerOnce()
        var attempts = 0
        session.transport.transportFactory = { _ in
            attempts += 1
            return attempts == 1 ? FailingTransport() : next
        }
        session.transport.reconnectDelaysNs = [1_000_000, pause]
        await radio.line.simulateUnexpectedClose()
        let hasFailed = await becomesTrue {
            if case .failed = session.transport.state { true } else { false }
        }
        XCTAssertTrue(hasFailed)
        return session
    }

    func testALinkThatTheUserEndsStaysEndedAfterTheRadioWasAway() async throws {
        let station = Station()
        let session = try await appThatHasLostTheRadio(of: station, nextAttemptAfter: 50_000_000)
        let isBack = await becomesTrue { session.transport.state == .connected }
        XCTAssertTrue(isBack)
        await station.coordinator.disconnect()
        session.window(window, changedTo: .active)
        await settle()
        XCTAssertEqual(station.network.attempts, 1)
        XCTAssertEqual(station.coordinator.state, .disconnected)
    }

    func testALinkThatTheUserEndsStaysEndedWhileTheRadioIsAway() async throws {
        let station = Station()
        let session = try await appThatHasLostTheRadio(
            of: station, nextAttemptAfter: 60_000_000_000
        )
        await station.coordinator.disconnect()
        session.window(window, changedTo: .active)
        let isBack = await becomesTrue { session.transport.state == .connected }
        XCTAssertTrue(isBack, "the user has not seen that the radio is lost")
        await settle()
        XCTAssertEqual(station.network.attempts, 1)
        XCTAssertEqual(station.coordinator.state, .disconnected)
    }

    func testALinkThatTheUserEndsWithoutAWindowStaysEnded() async throws {
        let known = try XCTUnwrap(defaultReflectors().first)
        let station = Station()
        let session = await app(of: station)
        station.coordinator.autoConnectReflector = true
        await station.coordinator.connect(to: known)
        session.window(window, changedTo: .background)
        await settle()
        // The menu bar of a Mac does this. Nothing needs the radio then.
        await station.coordinator.disconnect()
        XCTAssertEqual(session.transport.state, .disconnected)

        await radio.answerOnce()
        session.window(window, changedTo: .active)
        let isBack = await becomesTrue { session.transport.state == .connected }
        XCTAssertTrue(isBack)
        await settle()
        XCTAssertEqual(station.network.attempts, 1)
        XCTAssertEqual(station.coordinator.state, .disconnected)
    }

    func testTheAppConnectsNoRadioAgainThatTheUserHasSeenFail() async {
        let station = Station()
        let session = await app(of: station)
        session.transport.autoConnectRadio = true
        session.transport.bluetoothPairedDevicesProvider = { [.mockTHD75] }
        session.transport.reconnectDelaysNs = [1_000_000]
        var attempts = 0
        session.transport.transportFactory = { _ in
            attempts += 1
            return FailingTransport()
        }
        await radio.line.simulateUnexpectedClose()
        let hasGivenUp = await becomesTrue { attempts == 1 }
        XCTAssertTrue(hasGivenUp)
        await settle()
        session.window(window, changedTo: .inactive)
        session.window(window, changedTo: .active)
        await settle()
        XCTAssertEqual(attempts, 1)
    }

    func testTheAppConnectsARadioAgainThatItHasGivenUpInTheBackground() async {
        let station = Station()
        let session = await app(of: station)
        session.transport.autoConnectRadio = true
        session.transport.bluetoothPairedDevicesProvider = { [.mockTHD75] }
        await station.coordinator.connect(to: .first)
        session.window(window, changedTo: .background)
        session.transport.reconnectDelaysNs = [1_000_000]
        session.transport.transportFactory = { _ in FailingTransport() }
        await radio.line.simulateUnexpectedClose()
        let hasGivenUp = await becomesTrue {
            guard case .failed = session.transport.state else { return false }
            return true
        }
        XCTAssertTrue(hasGivenUp)
        await settle()

        let next = SlowRadio()
        await next.answerOnce()
        session.transport.transportFactory = { _ in next }
        session.window(window, changedTo: .active)
        let isBack = await becomesTrue { session.relay.state == .running }
        XCTAssertTrue(isBack)
        XCTAssertEqual(station.network.attempts, 1, "the link has held")
    }

    func testTheReturnMakesOneAttemptForTheRadio() async {
        let station = Station()
        let session = await app(of: station)
        session.transport.autoConnectRadio = true
        session.transport.bluetoothPairedDevicesProvider = { [.mockTHD75] }
        session.window(window, changedTo: .background)
        let isClosed = await becomesTrue { session.transport.state == .disconnected }
        XCTAssertTrue(isClosed)

        var attempts = 0
        session.transport.transportFactory = { _ in
            attempts += 1
            return FailingTransport()
        }
        session.window(window, changedTo: .active)
        let hasTried = await becomesTrue { attempts > 0 }
        XCTAssertTrue(hasTried)
        await settle()
        XCTAssertEqual(attempts, 1, "auto-connect and the return are one wish")
    }

    func testTheRadioIsClosedWhenTheLastAttemptFailsInTheBackground() async {
        let station = Station()
        let session = await app(of: station)
        await station.coordinator.connect(to: .first)
        session.window(window, changedTo: .background)
        await settle()
        XCTAssertEqual(session.transport.state, .connected, "the link keeps the app awake")

        station.network.failures = .max
        station.network.sessions[0].end(.networkFailed)
        let isAtRest = await becomesTrue { !station.audio.isRunning }
        XCTAssertTrue(isAtRest)
        XCTAssertEqual(session.transport.state, .disconnected)
        XCTAssertEqual(audioRanAtClose, [true], "the app must be awake until then")
        XCTAssertEqual(station.audio.stops, 1)
    }

    func testTheRadioStaysOpenWhenTheLastAttemptFailsInFrontOfTheUser() async {
        let station = Station()
        let session = await app(of: station)
        await station.coordinator.connect(to: .first)
        station.network.failures = .max
        station.network.sessions[0].end(.networkFailed)
        let isAtRest = await becomesTrue { !station.audio.isRunning }
        XCTAssertTrue(isAtRest)
        await settle()
        XCTAssertEqual(session.transport.state, .connected)
        XCTAssertEqual(audioRanAtClose, [])
    }

    func testWithoutALinkTheRadioIsClosedBehindTheLastWindow() async {
        let station = Station()
        let session = await app(of: station)
        let second = UUID()
        session.window(second, changedTo: .inactive)
        session.window(window, changedTo: .background)
        await settle()
        XCTAssertEqual(session.transport.state, .connected, "there is another window")

        session.window(second, changedTo: .active)
        session.window(second, changedTo: .inactive)
        await settle()
        XCTAssertEqual(session.transport.state, .connected, "a call or the app switcher")

        session.window(second, changedTo: .background)
        let isClosed = await becomesTrue { session.transport.state == .disconnected }
        XCTAssertTrue(isClosed)

        await radio.answerOnce()
        session.window(window, changedTo: .active)
        let isBack = await becomesTrue { session.transport.state == .connected }
        XCTAssertTrue(isBack, "the app connects it again for the user")
    }

    func testARadioThatIsStillConnectingIsClosedInTheBackground() async {
        let station = Station()
        let opening = Gate()
        let radio = SlowRadio(opening: opening)
        let transport = await TransportCoordinator.connected(to: radio)
        let session = SessionCoordinator(transport: transport, reflector: station.coordinator)
        session.window(window, changedTo: .active)
        await transport.disconnect()
        await radio.answerOnce()
        opening.close()
        let connection = Task { await transport.connect() }
        let isConnecting = await becomesTrue { transport.state == .connecting }
        XCTAssertTrue(isConnecting)

        session.window(window, changedTo: .background)
        await settle()
        opening.open()
        await connection.value
        XCTAssertEqual(transport.state, .disconnected)

        session.window(window, changedTo: .active)
        let isBack = await becomesTrue { transport.state == .connected }
        XCTAssertTrue(isBack)
    }

    /// The app as above with a link, while the radio receives a
    /// transmission from it.
    private func appThatRelays(of station: Station) async -> SessionCoordinator {
        let session = await app(of: station)
        await station.coordinator.connect(to: .first)
        let isRelayed = await becomesTrue { session.relay.state == .running }
        XCTAssertTrue(isRelayed)
        station.network.sessions[0].receive(.start(of: 1, from: "N0CALL"))
        let hasBegun = await becomesTrue { session.relay.framesFromReflector == 1 }
        XCTAssertTrue(hasBegun)
        return session
    }

    func testQuitEndsTheLinkAndTheTransmissionToTheRadio() async {
        let station = Station()
        let session = await appThatRelays(of: station)
        await session.prepareToQuit()
        XCTAssertEqual(station.network.sessions[0].calls, [.disconnect])
        let written = await radio.line.writtenBytes()
        XCTAssertEqual(written.last, Array(mmdvmEndFrame()), "the radio must not go on receiving")
        XCTAssertEqual(session.transport.state, .disconnected)
        XCTAssertEqual(audioRanAtClose.count, 1)
    }

    func testASilentReflectorDoesNotHoldTheRadioAtQuit() async {
        let station = Station()
        let session = await appThatRelays(of: station)
        let link = station.network.sessions[0]
        link.unlinking.close()
        let end = Task { await session.prepareToQuit() }
        let isClosed = await becomesTrue { self.audioRanAtClose.count == 1 }
        XCTAssertTrue(isClosed)
        link.unlinking.open()
        await end.value
    }

    func testARadioThatHangsDoesNotHoldTheUnlinkAtQuit() async {
        let station = Station()
        let session = await appThatRelays(of: station)
        let link = station.network.sessions[0]
        writing.close()
        link.receive(.start(of: 2, from: "N0CALL"))
        let hangs = await becomesTrue { session.relay.framesFromReflector == 2 }
        XCTAssertTrue(hangs)
        let end = Task { await session.prepareToQuit() }
        let isUnlinked = await becomesTrue { link.calls == [.disconnect] }
        XCTAssertTrue(isUnlinked)
        writing.open()
        await end.value
    }

    func testQuitWaitsForARadioInProgrammingMode() async {
        let radio = MenuRadio()
        let station = Station()
        let session = SessionCoordinator(
            transport: await .connected(to: radio), reflector: station.coordinator
        )
        await station.coordinator.connect(to: .first)
        await radio.hold(at: 8)
        let button = Call { await session.transport.enableReflectorTerminalMode() }
        let isThere = await becomesTrue { await radio.isHolding }
        XCTAssertTrue(isThere)

        let quit = Call { await session.prepareToQuit() }
        let isUnlinked = await becomesTrue {
            station.network.sessions[0].calls == [.disconnect]
        }
        XCTAssertTrue(isUnlinked, "the reflector does not wait for the radio")
        await settle()
        XCTAssertFalse(quit.hasReturned)
        await radio.goOn()
        let isOver = await becomesTrue { quit.hasReturned && button.hasReturned }
        XCTAssertTrue(isOver)
        let isProgramming = await radio.isProgramming
        XCTAssertFalse(isProgramming)
    }

    func testAWindowThatComesBackKeepsTheRadio() async {
        let station = Station()
        let session = await app(of: station)
        await station.coordinator.connect(to: .first)
        session.window(window, changedTo: .background)
        session.window(window, changedTo: .active)
        await station.coordinator.disconnect()
        await settle()
        XCTAssertEqual(session.transport.state, .connected)
    }
}
