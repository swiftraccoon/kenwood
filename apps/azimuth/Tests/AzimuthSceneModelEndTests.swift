// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import XCTest
@testable import Azimuth

/// How Azimuth finishes with the radio: at Quit, in the background, at Disconnect
/// and after a lost connection. The model works with the real controller here.
@MainActor
final class AzimuthSceneModelEndTests: XCTestCase {
    private static let noAnswer = "the radio gave no answer"

    // MARK: - Quit

    func testNothingNeedsTimeWithoutAConnection() throws {
        let model = try makeModel(TestRadio())
        XCTAssertFalse(model.needsTimeBeforeQuit)
    }

    func testQuitWaitsUntilASettingIsWritten() async throws {
        let radio = try await TestRadio.connected()
        let model = try makeModel(radio)
        await model.refreshRadioSettings()
        let change = try await radio.begin(.settingChanges) { await self.turnBeepOff(model) }
        XCTAssertTrue(model.needsTimeBeforeQuit)

        let quit = Task { await model.prepareToQuit() }
        try await waitFor { radio.core.closeCallCount == 1 }
        await settle()
        XCTAssertTrue(model.isQuitting, "The setting is not written yet")
        radio.core.letGo(.settingChanges)

        let problem = try await quit.value(within: .seconds(5))
        XCTAssertNil(problem)
        XCTAssertFalse(model.isQuitting)
        XCTAssertFalse(model.needsTimeBeforeQuit)
        XCTAssertNil(model.operationError)
        try await change.value(within: .seconds(5))
        assertApplied(model)
        XCTAssertEqual(radio.core.endEarlyCallCount, 0, "Quit waits for the whole change")
    }

    func testAzimuthStaysOpenIfASettingWasNotWritten() async throws {
        let radio = try await TestRadio.connected()
        let model = try makeModel(radio)
        await model.refreshRadioSettings()
        let change = try await radio.begin(.settingChanges) { await self.turnBeepOff(model) }
        let quit = Task { await model.prepareToQuit() }
        try await waitFor { radio.core.closeCallCount == 1 }
        radio.core.fail(.settingChanges, with: AutomationError.SettingsApply(
            phase: .exchange, possiblyWrittenPages: [0], cleanupDetail: nil, detail: Self.noAnswer
        ))
        radio.core.letGo(.settingChanges)

        let problem = try await quit.value(within: .seconds(5))
        XCTAssertEqual(
            problem,
            "Azimuth could not change the settings: the radio gave no answer. Some settings can have new values. Open Change recovery in Radio: restore the state before this change, or keep what is there."
        )
        XCTAssertEqual(model.operationError, problem, "Every page shows it")
        XCTAssertFalse(model.needsTimeBeforeQuit, "The next Quit ends the app")
        try await change.value(within: .seconds(5))
    }

    func testAzimuthStaysOpenIfIFDSPLeavesItsValuesInTheRadio() async throws {
        let radio = try await TestRadio.connected()
        let model = try makeModel(radio)
        await model.startIFDSP()
        XCTAssertTrue(model.ifDSPState.isStreaming)
        radio.core.fail(.close, with: AutomationError.IfDspRestoration(detail: Self.noAnswer))

        let problem = try await Task { await model.prepareToQuit() }.value(within: .seconds(5))
        XCTAssertEqual(
            problem,
            "The radio does not have all its own settings again after IF-DSP: the radio gave no answer. Look at these on the radio: whether it shows both bands, the frequency, mode, step and squelch of Band B, and Menu 102 (USB output select)."
        )
        XCTAssertEqual(model.operationError, problem, "Every page shows it")
        XCTAssertFalse(model.needsTimeBeforeQuit, "The next Quit ends the app")
    }

    func testQuitStopsAConnectionThatIsBeingMade() async throws {
        let radio = try TestRadio()
        let model = try makeModel(radio)
        radio.transport.blockOpen(call: 1)
        let connection = Task { await model.connectRadio() }
        try await waitFor { radio.transport.hasBlockedOpen }
        XCTAssertTrue(model.needsTimeBeforeQuit)

        let problem = try await Task { await model.prepareToQuit() }.value(within: .seconds(5))
        XCTAssertNil(problem)
        try await connection.value(within: .seconds(5))
        XCTAssertEqual(model.radioState.connection, .disconnected)
        XCTAssertNil(model.operationError)
    }

    /// The connection is closed, but the operation that made it still runs.
    func testQuitWaitsUntilEveryOperationHasEnded() async throws {
        let radio = try TestRadio()
        let endpoints = GatedEndpointSelector()
        let model = try makeModel(radio, endpoints: endpoints)
        endpoints.gate.close()
        let connection = Task { await model.connectRadio() }
        try await waitFor { radio.controller.currentState.connection.isConnected }

        let quit = Task { await model.prepareToQuit() }
        try await waitFor { radio.controller.currentState.connection == .disconnected }
        await settle()
        XCTAssertTrue(model.isQuitting)
        endpoints.gate.open()
        let problem = try await quit.value(within: .seconds(5))
        XCTAssertNil(problem)
        XCTAssertFalse(model.needsTimeBeforeQuit)
        try await connection.value(within: .seconds(5))
    }

    // MARK: - The background of an iPad

    func testTheBackgroundTimeLastsUntilASettingIsWritten() async throws {
        let radio = try await TestRadio.connected()
        let model = try makeModel(radio)
        let time = BackgroundTimeRecord()
        model.requestBackgroundTime = time.request
        await model.refreshRadioSettings()
        let change = try await radio.begin(.settingChanges) { await self.turnBeepOff(model) }

        let background = model.handleScenePhaseBackground()
        try await waitFor { radio.core.closeCallCount == 1 }
        await settle()
        XCTAssertTrue(time.isRunning)
        radio.core.letGo(.settingChanges)
        try await background.value(within: .seconds(5))
        XCTAssertFalse(time.isRunning)
        XCTAssertEqual(time.requests, 1)
        XCTAssertEqual(radio.core.endEarlyCallCount, 0)
        XCTAssertEqual(model.radioState.connection, .disconnected)
        try await change.value(within: .seconds(5))
        assertApplied(model)

        try await model.handleScenePhaseActive().value(within: .seconds(5))
        XCTAssertTrue(model.radioState.connection.isConnected)
        XCTAssertNil(model.operationError)
        await model.disconnectRadio()
    }

    /// A change of many memories can need more time than an iPad gives.
    func testAChangeEndsEarlyWhenTheBackgroundTimeIsOver() async throws {
        let radio = try await TestRadio.connected()
        let model = try makeModel(radio)
        let time = BackgroundTimeRecord()
        model.requestBackgroundTime = time.request
        try await model.programMemories(nil)
        let review = try XCTUnwrap(model.radioState.memories).delete(1)
        radio.core.setChangedPages([0x40, 0x100], in: .memories)
        let change = try await radio.begin(.memories) { try await model.programMemories(review) }

        let background = model.handleScenePhaseBackground()
        try await waitFor { radio.core.closeCallCount == 1 }
        await settle()
        XCTAssertEqual(radio.core.endEarlyCallCount, 0, "There is time left")
        XCTAssertTrue(time.end(), "The radio needs a moment")
        XCTAssertEqual(radio.core.endEarlyCallCount, 1)
        try await background.value(within: .seconds(5))
        XCTAssertFalse(time.isRunning)
        XCTAssertEqual(model.radioState.connection, .disconnected)
        XCTAssertFalse(time.end(), "No radio is connected any more")
        do {
            try await change.value(within: .seconds(5))
            XCTFail("The radio has only a part of the change")
        } catch {
            XCTAssertEqual(
                error.localizedDescription,
                "An iPad stops an app half a minute after you leave it, so Azimuth ended this change early, after 2 page writes. The radio works, but has only a part of the change. When it is connected again, open Change recovery in Radio: restore the state before the change, or keep what is there."
            )
        }
    }

    /// The user has left Azimuth, so IF-DSP did not fail.
    func testLeavingAzimuthWhileIFDSPStartsOrTunesIsNoError() async throws {
        for call in [IntegrationTestCore.Call.ifDSPStart, .ifDSPTuning] {
            let radio = try await TestRadio.connected()
            let model = try makeModel(radio)
            if call == .ifDSPTuning { await model.startIFDSP() }
            let work = try await radio.begin(call) {
                if call == .ifDSPTuning {
                    await model.retuneIFDSP(to: 145_500_000)
                } else {
                    await model.startIFDSP()
                }
            }

            let background = model.handleScenePhaseBackground()
            try await waitFor { radio.core.closeCallCount == 1 }
            radio.core.letGo(call)
            try await background.value(within: .seconds(5))
            try await work.value(within: .seconds(5))
            XCTAssertNil(model.operationError, "\(call)")
            XCTAssertEqual(model.ifDSPModeState, .inactive, "\(call)")
            XCTAssertEqual(model.ifDSPState, .idle, "\(call)")

            try await model.handleScenePhaseActive().value(within: .seconds(5))
            XCTAssertTrue(model.radioState.connection.isConnected, "\(call)")
            XCTAssertNil(model.operationError, "\(call)")
            await model.disconnectRadio()
        }
    }

    /// Nobody waits any more for what Azimuth was reading.
    func testLeavingAzimuthWhileItReadsIsNoError() async throws {
        let reads: [(
            call: IntegrationTestCore.Call,
            read: @MainActor @Sendable (AzimuthSceneModel) async -> Void
        )] = [
            (.capture, { await $0.refreshRadioScreen() }),
            (.settingRead, { await $0.refreshRadioSettings() }),
            (.vfo, { await $0.performVFO(.read) }),
            (.key, { await $0.press(.menu) }),
        ]
        for (call, read) in reads {
            let radio = try await TestRadio.connected()
            let model = try makeModel(radio)
            let reading = try await radio.begin(call) { await read(model) }

            let background = model.handleScenePhaseBackground()
            try await waitFor { radio.core.closeCallCount == 1 }
            radio.core.letGo(call)
            try await background.value(within: .seconds(5))
            try await reading.value(within: .seconds(5))
            XCTAssertNil(model.operationError, "\(call)")
        }
    }

    func testAnErrorThatNobodyHasReadStaysInViewAfterTheBackground() async throws {
        let radio = try await TestRadio.connected()
        let model = try makeModel(radio)
        radio.core.fail(.vfo, with: AutomationError.VfoOperation(detail: "Band B is off."))
        await model.performVFO(.read)
        XCTAssertEqual(model.operationError, "Band B is off.")

        try await model.handleScenePhaseBackground().value(within: .seconds(5))
        try await model.handleScenePhaseActive().value(within: .seconds(5))
        XCTAssertTrue(model.radioState.connection.isConnected)
        XCTAssertEqual(model.operationError, "Band B is off.")
        await model.disconnectRadio()
    }

    /// UIKit calls this from the run loop. A test that is `async` runs in a task,
    /// and no other task would run in a run loop below it.
    func testSwipingAzimuthAwayEndsTheConnectionFirst() throws {
        let radio = try TestRadio()
        let model = try connectInTheRunLoop(radio)
        model.finishNow(within: 5)
        XCTAssertEqual(radio.core.closeCallCount, 1)
        XCTAssertEqual(radio.core.endEarlyCallCount, 0)
        XCTAssertEqual(radio.controller.currentState.connection, .disconnected)
        XCTAssertFalse(model.needsTimeBeforeQuit)
    }

    func testSwipingAzimuthAwayEndsAChangeEarly() throws {
        let radio = try TestRadio()
        let model = try connectInTheRunLoop(radio)
        radio.core.setChangedPages([0x10], in: .settingChanges)
        let begun = expectation(description: "The core changes a setting")
        Task {
            await model.refreshRadioSettings()
            let change = try? await radio.begin(.settingChanges) { await self.turnBeepOff(model) }
            if change != nil { begun.fulfill() }
        }
        wait(for: [begun], timeout: 5)

        model.finishNow(within: 1.5)
        XCTAssertEqual(radio.core.endEarlyCallCount, 1)
        XCTAssertEqual(radio.controller.currentState.connection, .disconnected)
        XCTAssertFalse(model.needsTimeBeforeQuit)
        assertApplied(model)
    }

    func testSwipingAzimuthAwayWaitsNoLongerThanItsLimit() throws {
        let radio = try TestRadio()
        let model = try connectInTheRunLoop(radio)
        radio.core.hold(.close)
        let start = ContinuousClock.now
        model.finishNow(within: 0.1)
        XCTAssertLessThan(ContinuousClock.now - start, .seconds(2))
        XCTAssertTrue(radio.core.isHolding(.close))
        radio.core.letGo(.close)
    }

    // MARK: - Disconnect and lost connections

    func testDisconnectIsOffWhileASettingIsWritten() async throws {
        let radio = try await TestRadio.connected()
        let model = try makeModel(radio)
        await model.refreshRadioSettings()
        XCTAssertTrue(model.canDisconnect)
        let change = try await radio.begin(.settingChanges) { await self.turnBeepOff(model) }
        XCTAssertFalse(model.canDisconnect)
        await model.disconnectRadio()
        XCTAssertEqual(radio.core.closeCallCount, 0)

        radio.core.letGo(.settingChanges)
        try await change.value(within: .seconds(5))
        assertApplied(model)
        XCTAssertTrue(model.canDisconnect)
        await model.disconnectRadio()
        XCTAssertEqual(model.radioState.connection, .disconnected)
    }

    func testASettingIsNotWrittenWhileAzimuthReadsTheScreen() async throws {
        let radio = try await TestRadio.connected()
        let model = try makeModel(radio)
        await model.refreshRadioSettings()
        let read = try await radio.begin(.capture) { await model.refreshRadioScreen() }

        await turnBeepOff(model)
        XCTAssertEqual(
            model.manualSettingApplyState,
            .failed(
                report: nil,
                message: "Azimuth is busy with the radio. No setting was changed. Wait until this has ended, then try again."
            )
        )
        XCTAssertEqual(radio.core.applyCallCount, 0)
        radio.core.letGo(.capture)
        try await read.value(within: .seconds(5))
        await model.disconnectRadio()
    }

    func testAConnectionThatIsLostWithoutAnOperationIsShown() async throws {
        let radio = try await TestRadio.connected()
        let model = try makeModel(radio)
        model.activate()
        radio.core.fail(.capture, with: AutomationError.ControllerClosed)

        try await waitFor { model.operationError != nil }
        let message = "The connection to the radio has ended. Connect again."
        XCTAssertEqual(model.operationError, message)
        XCTAssertEqual(model.radioState.connection, .failed(message: message))
        XCTAssertTrue(model.canConnectSelectedRadioEndpoint)
    }

    /// The setting is written, and the connection is lost after that. The user
    /// has to know both.
    func testAConnectionThatIsLostAfterAWriteIsShown() async throws {
        let radio = try await TestRadio.connected()
        let model = try makeModel(radio)
        await model.refreshRadioSettings()
        radio.core.fail(.settingChanges, with: AutomationError.AutomationRestoration(
            operation: "the change of the settings", completed: true, detail: Self.noAnswer
        ))
        await turnBeepOff(model)

        assertApplied(model)
        XCTAssertEqual(
            model.operationError,
            "The change of the settings succeeded. After that, Azimuth could not check the radio: the radio gave no answer. The connection has ended. Connect again."
        )
        XCTAssertFalse(model.radioState.connection.isConnected)
    }

    // MARK: - Helpers

    private func makeModel(
        _ radio: TestRadio, endpoints: (any RadioEndpointSelecting)? = nil
    ) throws -> AzimuthSceneModel {
        let catalog = try AzimuthCoreCatalogProvider()
        return AzimuthSceneModel(
            radioController: radio.controller,
            catalogProvider: catalog,
            assistantPlanner: OnDeviceAssistantPlanner(),
            aprsController: radio.controller,
            ifDSPStream: TestIFAudio(),
            ifDSPModeController: radio.controller,
            radioEndpointSelector: endpoints,
            initialCatalog: catalog.initialCatalog
        )
    }

    private func connectInTheRunLoop(_ radio: TestRadio) throws -> AzimuthSceneModel {
        let connected = expectation(description: "The radio is connected")
        Task {
            try? await radio.controller.connect()
            connected.fulfill()
        }
        wait(for: [connected], timeout: 5)
        XCTAssertTrue(radio.controller.currentState.connection.isConnected)
        return try makeModel(radio)
    }

    private func turnBeepOff(_ model: AzimuthSceneModel) async {
        await model.applyManualSetting(
            id: TestRadio.beepOff.settingID, targetValue: TestRadio.beepOff.targetValue
        )
    }

    private func assertApplied(
        _ model: AzimuthSceneModel, file: StaticString = #filePath, line: UInt = #line
    ) {
        guard case .applied = model.manualSettingApplyState else {
            return XCTFail(
                "The setting is written, but the page shows \(model.manualSettingApplyState)",
                file: file, line: line
            )
        }
    }
}

/// Time in the background that is over when the test says so. No system is asked.
@MainActor
private final class BackgroundTimeRecord {
    private(set) var requests = 0
    private(set) var isRunning = false
    private var isOver: @MainActor @Sendable () -> Bool = { false }

    func request(
        isOver: @escaping @MainActor @Sendable () -> Bool
    ) -> @MainActor @Sendable () -> Void {
        requests += 1
        isRunning = true
        self.isOver = isOver
        return { self.isRunning = false }
    }

    /// Let the time be over. Returns whether the radio needs a moment.
    func end() -> Bool { isOver() }
}

/// One radio on USB-C. The question which one is selected waits at the gate.
@MainActor
private final class GatedEndpointSelector: RadioEndpointSelecting {
    let gate = Gate()
    let initialEndpoints = [RadioEndpoint.defaultUSBC]

    func refreshEndpoints() async throws -> RadioEndpointDiscoverySnapshot {
        RadioEndpointDiscoverySnapshot(endpoints: initialEndpoints, pairedBluetoothDeviceCount: 0)
    }

    func selectEndpoint(id: String) async throws {}

    func selectedEndpoint() async -> RadioEndpoint? {
        await gate.pass()
        return .defaultUSBC
    }
}

/// Audio of the radio that runs as soon as it is started. No device is opened.
@MainActor
private final class TestIFAudio: IFDSPLiveStreaming {
    private(set) var currentState = IFDSPLiveStreamState.idle
    let configuration = IFDSPConfiguration.standard
    let monitoringState = IFDSPMonitoringState.unavailable(reason: "There is no sound in a test.")
    let updates = AsyncStream<IFDSPLiveStreamState> { $0.finish() }

    func preflight(inputProof: IFDSPUSBInputProof) async -> IFDSPPreparedAudioInput? {
        IFDSPPreparedAudioInput()
    }

    func start(preparedInput: IFDSPPreparedAudioInput) async {
        currentState = .streaming(
            route: IFDSPInputRoute(
                name: "TH-D75 USB Audio", sourceSampleRate: 48_000, sourceChannelCount: 1
            ),
            frame: nil
        )
    }

    func stop() { currentState = .idle }
    func setConfiguration(_ configuration: IFDSPConfiguration) async {}
}
