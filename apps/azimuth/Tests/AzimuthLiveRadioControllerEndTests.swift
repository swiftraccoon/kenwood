// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import XCTest
@testable import Azimuth

/// What the controller tells if the connection ends, or fails, while it does
/// something with the radio.
@MainActor
final class AzimuthLiveRadioControllerEndTests: XCTestCase {
    private static let noAnswer = "the radio gave no answer"
    private static let endedBeforeStart =
        "The connection to the radio ended before this began. Nothing was changed. Connect, then try again."
    private static let changeEndedEarly =
        "An iPad stops an app half a minute after you leave it, so Azimuth ended this change early"
    private static let ifDSPValuesAreLeft =
        "The radio does not have all its own settings again after IF-DSP: the radio gave no answer. Look at these on the radio: whether it shows both bands, the frequency, mode, step and squelch of Band B, and Menu 102 (USB output select)."
    private static let kissModeIsLeft =
        "The radio can still be in KISS mode, where it takes no commands. Connect again to end that mode."
    private static let settingsCutOff =
        "Azimuth could not change the settings: the radio gave no answer. Some settings can have new values. Open Change recovery in Radio: restore the state before this change, or keep what is there."

    // MARK: - The user ends the connection

    /// Disconnect while the core does `call`, then let `call` go on. With an
    /// error, it fails.
    private func disconnect(
        _ radio: TestRadio,
        during call: IntegrationTestCore.Call,
        error: AutomationError? = nil
    ) async throws {
        let end = Task { await radio.controller.disconnect() }
        try await waitFor { radio.core.closeCallCount == 1 }
        await settle()
        XCTAssertTrue(
            radio.controller.currentState.connection.isConnected,
            "The radio is still busy"
        )
        radio.core.fail(call, with: error)
        radio.core.letGo(call)
        try await end.value(within: .seconds(5))
        XCTAssertEqual(radio.controller.currentState.connection, .disconnected)
    }

    func testSettingsThatWereWrittenCountAfterADisconnect() async throws {
        let radio = try await TestRadio.connected()
        try await radio.controller.refreshSettings()
        let change = try await radio.begin(.settingChanges) {
            try await radio.controller.applySettings([TestRadio.beepOff]) { _ in }
        }
        try await disconnect(radio, during: .settingChanges)

        let report = try await change.value(within: .seconds(5))
        XCTAssertTrue(report.succeeded)
        XCTAssertTrue(
            radio.controller.currentState.settingValues.isEmpty,
            "No radio is connected, so there are no values to show"
        )
    }

    func testPacketsThatWereSentCountAfterADisconnect() async throws {
        let sends: [@MainActor @Sendable (AzimuthLiveRadioController) async throws -> APRSActivity] = [
            { try await $0.sendAPRSMessage(addressee: "W1AW", text: "Test", messageID: nil) },
            { try await $0.sendAPRSPosition(latitude: 40.5, longitude: -60.25, comment: "") },
        ]
        for send in sends {
            let radio = try await TestRadio.connected()
            try await radio.startAPRS()
            let sending = try await radio.begin(.packet) { try await send(radio.controller) }
            try await disconnect(radio, during: .packet)

            let packet = try await sending.value(within: .seconds(5))
            let aprs = radio.controller.currentAPRSState
            XCTAssertEqual(aprs.activities.last, packet, "The list of packets has it too")
            XCTAssertFalse(aprs.status.phase.ownsSerialLink)
        }
    }

    func testAPacketThatDidNotGoOutIsNotReportedAsSent() async throws {
        let radio = try await TestRadio.connected()
        try await radio.startAPRS()
        let sending = try await radio.begin(.packet) {
            try await radio.controller.sendAPRSMessage(
                addressee: "W1AW", text: "Test", messageID: nil
            )
        }
        try await disconnect(radio, during: .packet, error: .ControllerClosed)

        await assertFails(
            sending,
            "The connection to the radio ended before this packet was sent. Connect, start APRS, then send it again."
        )
    }

    func testMemoriesThatWereWrittenCountAfterADisconnect() async throws {
        let radio = try await TestRadio.connected()
        try await radio.controller.programMemories(nil)
        let review = try XCTUnwrap(radio.controller.currentState.memories).delete(1)
        let change = try await radio.begin(.memories) {
            try await radio.controller.programMemories(review)
        }
        try await disconnect(radio, during: .memories)

        try await change.value(within: .seconds(5))
    }

    /// The core ends a read after the page that runs, if there is another one.
    func testMemoriesThatWereReadAreOfNoUseAfterADisconnect() async throws {
        for error in [nil, AutomationError.EndedEarly(changedPages: [])] {
            let radio = try await TestRadio.connected()
            let read = try await radio.begin(.memories) {
                try await radio.controller.programMemories(nil)
            }
            try await disconnect(radio, during: .memories, error: error)

            await assertFails(
                read,
                "The connection to the radio ended while Azimuth was reading. Nothing was changed. Connect, then read again."
            )
            XCTAssertNil(radio.controller.currentState.memories)
        }
    }

    func testATuningCountsAfterADisconnect() async throws {
        let radio = try await TestRadio.connected()
        try await radio.controller.performVFO(.read)
        let tuning = try await radio.begin(.vfo) {
            try await radio.controller.performVFO(.tune(band: .b, mhz: "145.245"))
        }
        try await disconnect(radio, during: .vfo)

        try await tuning.value(within: .seconds(5))
    }

    func testARecoveryCountsAfterADisconnect() async throws {
        let radio = try TestRadio()
        radio.core.addTuningChange()
        try await radio.controller.connect()
        let change = try XCTUnwrap(radio.controller.currentState.pendingChanges.first)
        let recovery = try await radio.begin(.recovery) {
            try await radio.controller.resolve(change, decision: .restore)
        }
        try await disconnect(radio, during: .recovery)

        let result = try await recovery.value(within: .seconds(5))
        XCTAssertEqual(result, "The radio has its original settings again.")
    }

    /// The core did not send it, because the connection ended first.
    func testAChangeThatDidNotBeginSaysSo() async throws {
        let radio = try await TestRadio.connected()
        try await radio.controller.refreshSettings()
        let change = try await radio.begin(.settingChanges) {
            try await radio.controller.applySettings([TestRadio.beepOff]) { _ in }
        }
        try await disconnect(radio, during: .settingChanges, error: .ControllerClosed)

        await assertFails(change, Self.endedBeforeStart)
    }

    /// The change waits for the picture that Azimuth takes of the screen, so the
    /// core never gets it.
    func testAChangeThatWaitsForAPictureDoesNotBeginAfterADisconnect() async throws {
        let radio = try await TestRadio.connected()
        try await radio.controller.refreshSettings()
        radio.core.hold(.capture)
        try await waitFor { radio.core.isHolding(.capture) }
        let change = Task {
            try await radio.controller.applySettings([TestRadio.beepOff]) { _ in }
        }
        await settle()
        try await disconnect(radio, during: .capture)

        await assertFails(change, Self.endedBeforeStart)
        XCTAssertEqual(radio.core.applyCallCount, 0)
    }

    /// Nobody waits for values, or for a key, of a radio that they have
    /// disconnected.
    func testWhatADisconnectCutsOffWithoutAChangeTellsNothing() async throws {
        let works: [(
            call: IntegrationTestCore.Call,
            errors: [AutomationError?],
            work: @MainActor @Sendable (AzimuthLiveRadioController) async throws -> Void
        )] = [
            (.capture, [nil, .ControllerClosed], { try await $0.refreshScreen() }),
            (
                .settingRead,
                [nil, .ControllerClosed, .EndedEarly(changedPages: [])],
                { try await $0.refreshSettings() }
            ),
            (.vfo, [nil, .ControllerClosed], { try await $0.performVFO(.read) }),
            (.key, [nil, .ControllerClosed], { try await $0.press(.menu) }),
        ]
        for (call, errors, work) in works {
            for error in errors {
                let radio = try await TestRadio.connected()
                let running = try await radio.begin(call) { try await work(radio.controller) }
                try await disconnect(radio, during: call, error: error)
                do {
                    try await running.value(within: .seconds(5))
                } catch {
                    XCTAssertTrue(error is CancellationError, "\(call): \(error)")
                }
            }
        }
    }

    func testAConnectionThatIsCancelledBeforeItBeginsOpensNothing() async throws {
        let radio = try TestRadio()
        let connection = Task { try await radio.controller.connect() }
        connection.cancel()
        do {
            try await connection.value(within: .seconds(5))
            XCTFail("Nobody waits for this connection")
        } catch {
            XCTAssertTrue(error is CancellationError, "\(error)")
        }
        XCTAssertEqual(radio.transport.openCallCount, 0)
        XCTAssertEqual(radio.controller.currentState.connection, .disconnected)
    }

    private var endedDisconnects = 0

    func testASecondDisconnectWaitsForTheFirst() async throws {
        let radio = try await TestRadio.connected()
        let first = try await radio.begin(.close) {
            await radio.controller.disconnect()
            self.endedDisconnects += 1
        }
        let second = Task {
            await radio.controller.disconnect()
            endedDisconnects += 1
        }
        await settle()
        XCTAssertEqual(endedDisconnects, 0)
        radio.core.letGo(.close)
        try await first.value(within: .seconds(5))
        try await second.value(within: .seconds(5))
        XCTAssertEqual(radio.core.closeCallCount, 1)
    }

    func testADisconnectTellsWhatIsLeftInTheRadio() async throws {
        let ends: [(error: AutomationError, connection: RadioConnectionState)] = [
            (.IfDspRestoration(detail: Self.noAnswer), .failed(message: Self.ifDSPValuesAreLeft)),
            (.AprsRestoration(detail: Self.noAnswer), .failed(message: Self.kissModeIsLeft)),
            (.Shutdown(detail: Self.noAnswer), .disconnected),
        ]
        for (error, connection) in ends {
            let radio = try await TestRadio.connected()
            radio.core.fail(.close, with: error)
            await radio.controller.disconnect()
            XCTAssertEqual(radio.controller.currentState.connection, connection)
        }
    }

    // MARK: - The app has no more time

    /// Disconnect while the core does `call`, then tell it that there is no more
    /// time. The core ends `call` after it has changed `pages`.
    private func endEarly(
        _ radio: TestRadio, during call: IntegrationTestCore.Call, after pages: [UInt16]
    ) async throws {
        radio.core.setChangedPages(pages, in: call)
        let end = Task { await radio.controller.disconnect() }
        try await waitFor { radio.core.closeCallCount == 1 }
        XCTAssertTrue(radio.controller.endEarly(), "The radio needs a moment")
        try await end.value(within: .seconds(5))
        XCTAssertEqual(radio.controller.currentState.connection, .disconnected)
        XCTAssertFalse(radio.controller.endEarly(), "No radio is connected any more")
        XCTAssertEqual(radio.core.endEarlyCallCount, 1)
    }

    func testAChangeThatEndsEarlyTellsHowFarItCame() async throws {
        let changes: [(
            call: IntegrationTestCore.Call,
            change: @MainActor @Sendable (AzimuthLiveRadioController) async throws -> Void
        )] = [
            (.memories, {
                try await $0.programMemories(try XCTUnwrap($0.currentState.memories).delete(1))
            }),
            (.recovery, {
                let change = try XCTUnwrap($0.currentState.pendingChanges.first)
                _ = try await $0.resolve(change, decision: .restore)
            }),
            (.vfo, { try await $0.performVFO(.tune(band: .b, mhz: "145.245")) }),
        ]
        let rest = "The radio works, but has only a part of the change. When it is connected again, open Change recovery in Radio: restore the state before the change, or keep what is there."
        let ends: [(pages: [UInt16], message: String)] = [
            ([], Self.endedBeforeStart),
            ([7], "\(Self.changeEndedEarly), after 1 page write. \(rest)"),
            ([0x40, 0x100], "\(Self.changeEndedEarly), after 2 page writes. \(rest)"),
        ]
        for (call, change) in changes {
            for (pages, message) in ends {
                let radio = try TestRadio()
                radio.core.addTuningChange()
                try await radio.controller.connect()
                try await radio.controller.programMemories(nil)
                try await radio.controller.performVFO(.read)
                let running = try await radio.begin(call) { try await change(radio.controller) }
                try await endEarly(radio, during: call, after: pages)

                await assertFails(running, message)
            }
        }
    }

    /// Beep is on page 0x10 of the radio's memory, the band of the TNC on 0x12.
    func testSettingsTellWhichOfThemAnEarlyEndLeftUnchanged() async throws {
        let oldValue = RadioSettingApplyResult.Outcome.failed(
            reason: "\(Self.changeEndedEarly). This setting has its old value. When the radio is connected again, open Change recovery in Radio, then try again."
        )
        let ends: [(pages: [UInt16], outcomes: [RadioSettingApplyResult.Outcome])] = [
            ([0x10], [.applied, oldValue]),
            ([0x12], [oldValue, .applied]),
        ]
        for (pages, outcomes) in ends {
            let (radio, change) = try await changeOfTwoSettings()
            try await endEarly(radio, during: .settingChanges, after: pages)

            let report = try await change.value(within: .seconds(5))
            XCTAssertEqual(report.results.map(\.outcome), outcomes)
        }

        let (radio, change) = try await changeOfTwoSettings()
        try await endEarly(radio, during: .settingChanges, after: [])
        await assertFails(change, Self.endedBeforeStart)
    }

    private func changeOfTwoSettings() async throws -> (
        TestRadio, Task<RadioSettingApplyReport, any Error>
    ) {
        let radio = try await TestRadio.connected()
        try await radio.controller.refreshSettings()
        let band = ValidatedRadioSettingChange(
            settingID: "aprs.TncDataBand",
            previousValue: radio.controller.currentState.settingValues["aprs.TncDataBand"],
            targetValue: .choice(rawValue: 1)
        )
        let change = try await radio.begin(.settingChanges) {
            try await radio.controller.applySettings([TestRadio.beepOff, band]) { _ in }
        }
        return (radio, change)
    }

    // MARK: - The connection fails

    /// The core has written the settings and read them back. Only what comes
    /// after that has failed.
    func testSettingsCountIfOnlyTheReadingAfterTheWriteFailed() async throws {
        let errors: [(error: AutomationError, staysConnected: Bool)] = [
            (Self.settingsError(in: .liveRefresh), true),
            (Self.settingsError(in: .liveDecode), true),
            (.AutomationRestoration(
                operation: "the change of the settings", completed: true, detail: Self.noAnswer
            ), false),
        ]
        for (error, staysConnected) in errors {
            let radio = try await TestRadio.connected()
            try await radio.controller.refreshSettings()
            radio.core.fail(.settingChanges, with: error)
            let report = try await radio.controller.applySettings([TestRadio.beepOff]) { _ in }

            let state = radio.controller.currentState
            XCTAssertTrue(report.succeeded, "\(error)")
            XCTAssertEqual(state.connection.isConnected, staysConnected, "\(error)")
            if staysConnected {
                XCTAssertEqual(state.settingValues["radio.Beep"], .boolean(false), "\(error)")
            } else {
                XCTAssertEqual(
                    state.connection,
                    .failed(message: "The change of the settings succeeded. After that, Azimuth could not check the radio: the radio gave no answer. The connection has ended. Connect again.")
                )
            }
            await radio.controller.disconnect()
        }
    }

    func testSettingsDoNotCountIfTheWriteFailed() async throws {
        let errors: [(error: AutomationError, message: String)] = [
            (
                Self.settingsError(in: .exchange),
                Self.settingsCutOff
            ),
            (
                Self.settingsError(in: .liveVerification),
                "Azimuth could not change the settings: the radio gave no answer. Some settings can have new values. Refresh the settings before you change one again."
            ),
            (
                .AutomationRestoration(
                    operation: "the change of the settings", completed: false, detail: Self.noAnswer
                ),
                "After the change of the settings, Azimuth could not check the radio: the radio gave no answer. The connection has ended. Connect again."
            ),
        ]
        for (error, message) in errors {
            let radio = try await TestRadio.connected()
            try await radio.controller.refreshSettings()
            radio.core.fail(.settingChanges, with: error)
            let change = Task {
                try await radio.controller.applySettings([TestRadio.beepOff]) { _ in }
            }
            await assertFails(change, message)
            await radio.controller.disconnect()
        }
    }

    /// The core keeps the record of a write that was cut off, and refuses the
    /// next one until the user has decided.
    func testACutOffChangeOfSettingsIsDecidedBeforeTheNextOne() async throws {
        let radio = try await TestRadio.connected()
        try await radio.controller.refreshSettings()
        radio.core.fail(.settingChanges, with: Self.settingsError(in: .exchange))
        radio.core.addSettingsChange()
        await assertFails(beepOff(radio), Self.settingsCutOff)
        radio.core.fail(.settingChanges, with: nil)
        let labels = radio.controller.currentState.pendingChanges.map(\.label)
        XCTAssertEqual(labels, ["Settings · 1 guarded page"])

        await assertFails(
            beepOff(radio),
            "An earlier change of settings did not finish. No setting was changed. Open Change recovery in Radio: restore the state before that change, or keep what is there. Then try again."
        )
        XCTAssertEqual(radio.core.applyCallCount, 1, "nothing was sent")

        let change = try XCTUnwrap(radio.controller.currentState.pendingChanges.first)
        let result = try await radio.controller.resolve(change, decision: .restore)
        XCTAssertEqual(result, "The radio has its original settings again.")
        XCTAssertTrue(radio.controller.currentState.pendingChanges.isEmpty)
        try await radio.controller.refreshSettings()
        let report = try await beepOff(radio).value(within: .seconds(5))
        XCTAssertTrue(report.succeeded)
        await radio.controller.disconnect()
    }

    private func beepOff(_ radio: TestRadio) -> Task<RadioSettingApplyReport, any Error> {
        Task { try await radio.controller.applySettings([TestRadio.beepOff]) { _ in } }
    }

    /// The core ends its session then, and tells at its end what is left of
    /// IF-DSP in the radio.
    func testAConnectionThatFailsDuringIFDSPIsShownAsLost() async throws {
        let steps: [(
            call: IntegrationTestCore.Call,
            event: String,
            step: @MainActor @Sendable (AzimuthLiveRadioController) async throws -> Void
        )] = [
            (
                .ifDSPStart,
                "IF-DSP did not start, because the connection to the radio failed.",
                { _ = try await $0.prepareIFDSPMode() }
            ),
            (
                .ifDSPTuning,
                "IF-DSP has ended, because the connection to the radio failed.",
                { _ = try await $0.retuneIFDSP(to: 145_500_000) }
            ),
            (
                .ifDSPEnd,
                "The connection to the radio failed when IF-DSP ended.",
                { try await $0.restoreIFDSPMode() }
            ),
        ]
        for (call, event, step) in steps {
            for isRestored in [true, false] {
                let radio = try await TestRadio.connected()
                if call != .ifDSPStart { _ = try await radio.controller.prepareIFDSPMode() }
                radio.core.fail(call, with: AutomationError.IfDspOperation(detail: Self.noAnswer))
                radio.core.fail(.ifDSPStatus, with: AutomationError.ControllerClosed)
                if !isRestored {
                    radio.core.fail(
                        .close, with: AutomationError.IfDspRestoration(detail: Self.noAnswer)
                    )
                }

                let end = isRestored
                    ? "The radio has its own settings again. Connect again."
                    : Self.ifDSPValuesAreLeft
                await assertFails(Task { try await step(radio.controller) }, "\(event) \(end)")
                XCTAssertEqual(
                    radio.controller.currentState.connection,
                    .failed(message: "\(event) \(end)")
                )
                XCTAssertEqual(radio.controller.ifDSPModeState, .inactive)
                XCTAssertEqual(radio.core.closeCallCount, 1)
            }
        }
    }

    func testAConnectionThatFailsDuringAPacketIsShownAsLost() async throws {
        let radio = try await TestRadio.connected()
        try await radio.startAPRS()
        let sending = try await radio.begin(.packet) {
            try await radio.controller.sendAPRSMessage(
                addressee: "W1AW", text: "Test", messageID: nil
            )
        }
        radio.core.failAprs(Self.noAnswer)
        radio.core.fail(
            .packet, with: AutomationError.AprsTransmissionUncertain(detail: Self.noAnswer)
        )
        radio.core.fail(.close, with: AutomationError.AprsRestoration(detail: Self.noAnswer))
        radio.core.letGo(.packet)

        await assertFails(
            sending,
            "The connection failed while the packet went to the radio: the radio gave no answer. The radio can have transmitted it. Connect again, and look for an answer before you send it once more."
        )
        let lost = RadioConnectionState.failed(
            message: "APRS has ended: the radio gave no answer. \(Self.kissModeIsLeft)"
        )
        try await waitFor { radio.controller.currentState.connection == lost }
    }

    func testAConnectionThatFailsWhileAPRSListensIsShownAsLost() async throws {
        let radio = try await TestRadio.connected()
        try await radio.startAPRS()
        radio.core.failAprs(Self.noAnswer)
        let lost = RadioConnectionState.failed(
            message: "APRS has ended: the radio gave no answer. Connect again."
        )
        try await waitFor { radio.controller.currentState.connection == lost }
        XCTAssertEqual(radio.core.closeCallCount, 1)
    }

    /// After a picture that failed, the controller asks for the state of the
    /// port. The user can connect again before the answer comes.
    func testAFailedPictureSaysNothingAboutTheNextConnection() async throws {
        for answer in [AzimuthRadioTransportState.disconnected, .connected] {
            let radio = try await TestRadio.connected()
            radio.transport.holdNextStateRequest()
            radio.core.fail(.capture, with: AutomationError.ScreenCapture(detail: Self.noAnswer))
            try await waitFor { radio.transport.isHoldingStateRequest }
            radio.core.fail(.capture, with: nil)
            await radio.controller.disconnect()
            try await radio.controller.connect()

            radio.transport.answerStateRequest(answer)
            await settle()
            let state = radio.controller.currentState
            XCTAssertTrue(state.connection.isConnected, "\(answer)")
            XCTAssertNil(state.lastScreenError, "\(answer)")
            XCTAssertEqual(radio.core.closeCallCount, 1, "\(answer)")
            await radio.controller.disconnect()
        }
    }

    // MARK: - Helpers

    private static func settingsError(in phase: SettingApplyPhase) -> AutomationError {
        .SettingsApply(
            phase: phase, possiblyWrittenPages: [0], cleanupDetail: nil, detail: noAnswer
        )
    }

    private func assertFails<Value: Sendable>(
        _ task: Task<Value, any Error>,
        _ message: String,
        file: StaticString = #filePath,
        line: UInt = #line
    ) async {
        do {
            _ = try await task.value(within: .seconds(5))
            XCTFail("Expected this error: \(message)", file: file, line: line)
        } catch {
            XCTAssertEqual(error.localizedDescription, message, file: file, line: line)
        }
    }
}
