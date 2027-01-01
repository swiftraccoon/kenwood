// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import XCTest
@testable import Lodestar

/// "Enable Terminal Mode", and what can cut it off: Quit, the background, and
/// the end of the time that an iPad gives an app there. A radio that is left
/// in programming mode looks dead until someone switches it off and on.
///
/// Nothing here opens a port, quits the app or shows a notification.
@MainActor
final class TerminalModeSetUpTests: XCTestCase {
    private var settings = SavedSettings([])
    /// The radio and the call behind the button, of the last `appInSetUp`.
    private var radio = MenuRadio()
    private var button = Call {}

    override func setUp() async throws {
        settings = SavedSettings(Station.settings + [
            "lodestar.autoConnectRadio", "lodestar.rememberedRadioAddress",
            "lodestar.rememberedRadioName",
        ])
    }

    override func tearDown() async throws {
        settings.restore()
    }

    /// The app after "Enable Terminal Mode", at the point where the radio has
    /// got this command of the set-up. It holds its answer until `goOn()`.
    private func appInSetUp(
        at command: Int,
        of radio: MenuRadio = MenuRadio(),
        prepare: @MainActor (TransportCoordinator) -> Void = { _ in }
    ) async -> TransportCoordinator {
        self.radio = radio
        let app = await TransportCoordinator.connected(to: radio)
        XCTAssertEqual(app.radioMode, .cat)
        prepare(app)
        await radio.hold(at: command)
        button = Call { await app.enableReflectorTerminalMode() }
        let isThere = await becomesTrue { await radio.isHolding }
        XCTAssertTrue(isThere, "command \(command)")
        return app
    }

    /// The app after the update, while the radio does not come back.
    private func appThatWaitsForTheRestart() async -> TransportCoordinator {
        let radio = MenuRadio(restartsAtOnce: false)
        self.radio = radio
        let app = await TransportCoordinator.connected(to: radio)
        button = Call { await app.enableReflectorTerminalMode() }
        let looksForIt = await becomesTrue { await radio.connections > 1 }
        XCTAssertTrue(looksForIt)
        return app
    }

    /// What the window shows of `app` without a reflector.
    private func rail(of app: TransportCoordinator) -> RailState {
        let session = SessionCoordinator(transport: app, reflector: Station().coordinator)
        return RailState.derive(RailState.Inputs(of: session, manualChainExpanded: false))
    }

    func testTheSetUpChangesBothMenusAndConnectsAgain() async {
        let app = await appInSetUp(at: MenuRadio.commandsOfASetUp)
        await radio.goOn()
        let isDone = await becomesTrue { app.mcpStatus == .succeeded }
        XCTAssertTrue(isDone, "\(app.mcpStatus)")
        let menus = await radio.menus
        XCTAssertEqual(menus, [1, 1])
        XCTAssertEqual(app.state, .connected)
        XCTAssertEqual(app.radioMode, .mmdvm)
    }

    // MARK: - Quit

    func testQuitWaitsAtEveryPointUntilTheRadioIsWhole() async {
        for command in 1...MenuRadio.commandsOfASetUp {
            let app = await appInSetUp(at: command)
            let quit = Call { await app.shutDown() }
            await settle()
            XCTAssertFalse(quit.hasReturned, "command \(command)")

            await radio.goOn()
            let isOver = await becomesTrue { quit.hasReturned && self.button.hasReturned }
            XCTAssertTrue(isOver, "command \(command)")
            let isProgramming = await radio.isProgramming
            XCTAssertFalse(isProgramming, "command \(command)")
            let hasEntered = command >= MenuRadio.entryCommand
            let entries = await radio.entries
            XCTAssertEqual(entries, hasEntered ? 1 : 0, "command \(command)")
            let menus = await radio.menus
            XCTAssertEqual(menus, hasEntered ? [1, 1] : [0, 0], "command \(command)")
            let connection = await radio.state
            XCTAssertEqual(connection, .disconnected, "command \(command)")
        }
    }

    func testQuitDoesNotWaitForTheRestart() async {
        let app = await appThatWaitsForTheRestart()
        XCTAssertNil(app.beginToLeave(), "the radio has left programming mode")
        let quit = Call { await app.shutDown() }
        let isOver = await becomesTrue { quit.hasReturned && self.button.hasReturned }
        XCTAssertTrue(isOver)
        let connection = await radio.state
        XCTAssertEqual(connection, .disconnected)
    }

    func testARadioThatFallsSilentDoesNotHoldQuit() async {
        // It does not confirm the first page, and has one second for that.
        let app = await appInSetUp(at: 5)
        let quit = Call { await app.shutDown() }
        let hasReturned = await becomesTrue { quit.hasReturned }
        XCTAssertTrue(hasReturned)
        guard case .failed(let text) = app.mcpStatus else {
            return XCTFail("\(app.mcpStatus)")
        }
        XCTAssertTrue(text.contains("PROG MCP"), text)
    }

    func testQuitKnowsHowLongTheRadioNeeds() async {
        let app = await appInSetUp(at: 8)
        XCTAssertEqual(app.beginToLeave(), McpSession.longestUpdate)
        XCTAssertTrue(app.isLeaving)
        await radio.goOn()
        let isFree = await becomesTrue { app.beginToLeave() == nil }
        XCTAssertTrue(isFree)
        let isProgramming = await radio.isProgramming
        XCTAssertFalse(isProgramming)
    }

    func testQuitDuringTheFirstQuestionBeginsNoUpdate() async {
        let mock = MockRadioTransport()
        let app = TransportCoordinator(notifier: FakeNotifier())
        app.transportFactory = { _ in mock }
        app.select(.mockTHD75)
        // The radio takes CAT commands. Later its mode is not known, and the
        // set-up asks once more.
        await mock.scriptSequence(
            responses: [Array("?\r".utf8), [0x42], []], for: SlowRadio.versionQuestion
        )
        await app.connect()
        await app.probeRadioMode()
        XCTAssertEqual(app.radioMode, .unrecognized(firstByte: 0x42))
        let button = Call { await app.enableReflectorTerminalMode() }
        let isAsking = await becomesTrue { app.isProbingMode }
        XCTAssertTrue(isAsking)

        XCTAssertNil(app.beginToLeave())
        await mock.push(Array("?\r".utf8))
        let hasReturned = await becomesTrue { button.hasReturned }
        XCTAssertTrue(hasReturned)
        let written = await mock.writtenBytes()
        XCTAssertFalse(written.contains(Array("0M PROGRAM\r".utf8)), "Quit does not wait for it")
        XCTAssertEqual(app.mcpStatus, .idle)
    }

    // MARK: - The background

    func testTheBackgroundWaitsForTheRadioAndTheReturnEndsTheSetUp() async {
        let app = await appInSetUp(at: 8)
        let background = Call { await app.handleScenePhaseBackground() }
        await settle()
        XCTAssertFalse(background.hasReturned)
        await radio.goOn()
        let isAtRest = await becomesTrue { background.hasReturned }
        XCTAssertTrue(isAtRest)
        let isProgramming = await radio.isProgramming
        XCTAssertFalse(isProgramming)
        await settle()
        let connections = await radio.connections
        XCTAssertEqual(connections, 1, "the system can suspend the app at any time now")
        XCTAssertTrue(app.mcpStatus.isRunning, "\(app.mcpStatus)")

        let back = Call { await app.handleScenePhaseActive() }
        let isDone = await becomesTrue { back.hasReturned }
        XCTAssertTrue(isDone)
        XCTAssertEqual(app.mcpStatus, .succeeded)
        XCTAssertEqual(app.state, .connected)
        XCTAssertEqual(app.radioMode, .mmdvm)
    }

    func testAReturnDuringTheUpdateChangesNothing() async {
        let app = await appInSetUp(at: 8)
        let background = Call { await app.handleScenePhaseBackground() }
        await settle()
        let back = Call { await app.handleScenePhaseActive() }
        await settle()
        XCTAssertTrue(back.hasReturned)
        await radio.goOn()
        let isDone = await becomesTrue { app.mcpStatus == .succeeded && background.hasReturned }
        XCTAssertTrue(isDone, "\(app.mcpStatus)")
        XCTAssertEqual(app.state, .connected)
    }

    func testTheWaitForTheRestartBeginsAgainAtTheReturn() async {
        let app = await appThatWaitsForTheRestart()
        let background = Call { await app.handleScenePhaseBackground() }
        let isAtRest = await becomesTrue { background.hasReturned }
        XCTAssertTrue(isAtRest)
        let connection = await radio.state
        XCTAssertEqual(connection, .disconnected)
        let connections = await radio.connections
        await settle()
        let connectionsAtRest = await radio.connections
        XCTAssertEqual(connectionsAtRest, connections)

        await radio.restart()
        let back = Call { await app.handleScenePhaseActive() }
        let isDone = await becomesTrue { back.hasReturned }
        XCTAssertTrue(isDone)
        XCTAssertEqual(app.mcpStatus, .succeeded)
        XCTAssertEqual(app.state, .connected)
    }

    func testTheAppHasTimeInTheBackgroundUntilTheRadioIsWhole() async {
        var requests = 0
        var ends = 0
        let radio = MenuRadio(restartsAtOnce: false)
        let app = await appInSetUp(at: MenuRadio.commandsOfASetUp, of: radio) { app in
            app.requestBackgroundTime = { _ in
                requests += 1
                return { ends += 1 }
            }
        }
        XCTAssertEqual([requests, ends], [1, 0], "the radio has not confirmed the exit yet")
        await radio.goOn()
        let hasEnded = await becomesTrue { ends == 1 }
        XCTAssertTrue(hasEnded, "the restart needs none")
        await radio.restart()
        let isDone = await becomesTrue { app.mcpStatus == .succeeded }
        XCTAssertTrue(isDone)
        XCTAssertEqual([requests, ends], [1, 1])
    }

    /// The system suspends or ends the app right after this. The radio finishes
    /// a page that is under way and begins no other. What the window says then
    /// is what the radio has.
    func testTheRadioIsWholeWhenTheTimeInTheBackgroundIsOver() async {
        for command in 1...MenuRadio.commandsOfASetUp {
            var timeIsOver: @MainActor () -> Void = {}
            let app = await appInSetUp(at: command) { app in
                app.requestBackgroundTime = { isOver in
                    timeIsOver = isOver
                    return {}
                }
            }
            let radio = self.radio
            Task.detached {
                try? await Task.sleep(for: .milliseconds(50))
                await radio.goOn()
            }
            timeIsOver()
            let isProgramming = await radio.isProgramming
            XCTAssertFalse(isProgramming, "command \(command)")
            let entries = await radio.entries
            XCTAssertEqual(entries, command < MenuRadio.entryCommand ? 0 : 1, "command \(command)")

            let hasReturned = await becomesTrue { self.button.hasReturned }
            XCTAssertTrue(hasReturned, "command \(command)")
            let menus = await radio.menus
            let begun: [UInt8?] = MenuRadio.writeCommands.map { command < $0 ? 0 : 1 }
            XCTAssertEqual(menus, begun, "command \(command)")
            if case .failed(let text) = app.mcpStatus {
                XCTAssertNotEqual(menus, [1, 1], "command \(command)")
                XCTAssertEqual(text.contains("Menu 985 (DV Gateway) is changed."), menus[0] == 1, text)
                XCTAssertEqual(text.contains("are unchanged."), menus == [0, 0], text)
                XCTAssertFalse(text.contains(" may "), text)
            } else {
                XCTAssertEqual(app.mcpStatus, .succeeded, "command \(command)")
                XCTAssertEqual(menus, [1, 1], "command \(command)")
            }
        }
    }

    /// The time in the background can also be over before programming mode. The
    /// radio takes CAT commands then, as before the set-up.
    func testARadioWithoutAnUpdateConnectsAgainAtTheReturn() async {
        let app = await appInSetUp(at: 2)
        let background = Call { await app.handleScenePhaseBackground() }
        await settle()
        let radio = self.radio
        Task.detached {
            try? await Task.sleep(for: .milliseconds(50))
            await radio.goOn()
        }
        app.endUpdateNow()
        let isAtRest = await becomesTrue { background.hasReturned && self.button.hasReturned }
        XCTAssertTrue(isAtRest)
        let connection = await radio.state
        XCTAssertEqual(connection, .disconnected)

        let back = Call { await app.handleScenePhaseActive() }
        let isDone = await becomesTrue { back.hasReturned }
        XCTAssertTrue(isDone)
        XCTAssertEqual(app.state, .connected)
        XCTAssertEqual(app.radioMode, .cat)
    }

    // MARK: - The window

    func testTheWindowShowsTheSetUpWhileTheRadioIsNotConnected() async {
        let app = await appInSetUp(at: 8)
        XCTAssertEqual(app.state, .disconnected)
        XCTAssertTrue(rail(of: app).showsMcpCard)
        XCTAssertEqual(rail(of: app).chain, .expanded)
        let session = SessionCoordinator(transport: app, reflector: Station().coordinator)
        XCTAssertEqual(session.chainSummary, "Radio being set up ↔ no reflector")
        guard case .running(let text) = app.mcpStatus else {
            return XCTFail("\(app.mcpStatus)")
        }
        XCTAssertTrue(text.contains("PROG MCP"), text)
        await radio.goOn()
        let isDone = await becomesTrue { app.mcpStatus == .succeeded }
        XCTAssertTrue(isDone)
    }

    func testTheWindowSaysWhatToDoWhenTheRadioDoesNotConfirmTheExit() async {
        let radio = MenuRadio(confirmsExit: false)
        let app = await appInSetUp(at: MenuRadio.commandsOfASetUp, of: radio)
        await radio.goOn()
        let hasReturned = await becomesTrue { self.button.hasReturned }
        XCTAssertTrue(hasReturned)
        XCTAssertEqual(app.state, .disconnected)
        XCTAssertTrue(rail(of: app).showsMcpCard)
        guard case .failed(let text) = app.mcpStatus else {
            return XCTFail("\(app.mcpStatus)")
        }
        for part in [
            "Menu 985 (DV Gateway) is changed.", "Menu 650 (DV Gateway Mode) is changed.",
            "PROG MCP", "switch it off and on",
        ] {
            XCTAssertTrue(text.contains(part), text)
        }

        app.acknowledgeMcpStatus()
        XCTAssertFalse(rail(of: app).showsMcpCard)
    }

    func testARadioInTerminalModeTakesTheFailureAway() async {
        let app = await appInSetUp(
            at: MenuRadio.commandsOfASetUp, of: MenuRadio(confirmsExit: false)
        )
        await radio.goOn()
        let hasReturned = await becomesTrue { self.button.hasReturned }
        XCTAssertTrue(hasReturned)
        guard case .failed = app.mcpStatus else {
            return XCTFail("\(app.mcpStatus)")
        }

        // The user has switched the radio off and on.
        let restarted = SlowRadio()
        await restarted.answerOnce()
        app.transportFactory = { _ in restarted }
        await app.connect()
        XCTAssertEqual(app.radioMode, .mmdvm)
        XCTAssertEqual(app.mcpStatus, .idle)
    }
}
