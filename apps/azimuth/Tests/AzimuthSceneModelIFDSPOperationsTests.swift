// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import XCTest
@testable import Azimuth

@MainActor
final class AzimuthSceneModelIFDSPOperationsTests: XCTestCase {
    func testNoUSBInputProofAfterPreparationRestoresWithoutStartingAudio() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events, transport: "Bluetooth")
        radio.currentIFDSPUSBInputProof = nil
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)

        await model.startIFDSP()

        XCTAssertEqual(events.values, ["radio.prepare", "radio.restore"])
        XCTAssertEqual(
            model.operationError,
            "IF-DSP did not start, because Azimuth did not find the USB audio input of the connected radio. "
                + "The radio has its own settings again."
        )
        XCTAssertNil(stream.lastInputProof)
        XCTAssertEqual(model.ifDSPModeState, .inactive)
    }

    func testBluetoothUSBMMDVMBlockOffersMenu650InspectionBeforeMutationOrAudio() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events, transport: "Bluetooth")
        radio.automaticIFDSPDVGatewayRecoveryAvailable = true
        radio.currentIFDSPUSBInputProof = nil
        let mode = IFDSPTestModeController(events: events)
        mode.prepareError = RadioControllerError.ifDspDVGatewayRecoveryRequired
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)

        await model.startIFDSP()

        XCTAssertEqual(events.values, ["radio.prepare"])
        XCTAssertEqual(
            model.ifDSPDVGatewayRecoveryAlert,
            .offer(automaticRecoveryAvailable: true)
        )
        XCTAssertNil(model.operationError)
        XCTAssertEqual(radio.disableDVGatewayCallCount, 0)
        XCTAssertNil(stream.lastInputProof)
        let message = model.ifDSPDVGatewayRecoveryAlert?.message ?? ""
        XCTAssertTrue(message.contains("IF-DSP needs the radio on USB-C"), message)
        XCTAssertTrue(message.contains("Menu 650 (DV Gateway)"), message)
        XCTAssertTrue(message.contains("set it to Off if it is on"), message)
        XCTAssertFalse(message.contains("Menu 650 is set"), message)
        XCTAssertTrue(message.contains("The radio restarts for that"), message)
    }

    func testProvedUSBAudioPreflightRunsBeforeRadioPreparation() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events, transport: "USB-C")
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)

        await model.startIFDSP()

        XCTAssertEqual(
            events.values,
            ["audio.preflight", "radio.prepare", "audio.start"]
        )
        XCTAssertEqual(stream.lastInputProof, .testProof)
        XCTAssertTrue(model.ifDSPState.isStreaming)
        XCTAssertNil(model.ifDSPDVGatewayRecoveryAlert)
        guard case .connected(_, let transport) = model.radioState.connection else {
            return XCTFail("IF-DSP should remain connected through proved USB-C CAT")
        }
        XCTAssertEqual(transport, "USB-C")
    }

    func testApprovedDVGatewayRecoveryReconnectsBeforeResumingIFDSPOnce() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events, transport: "Bluetooth")
        radio.automaticIFDSPDVGatewayRecoveryAvailable = true
        radio.currentIFDSPUSBInputProof = nil
        radio.inputProofAfterDVGatewayRecovery = .testProof
        let mode = IFDSPTestModeController(events: events)
        mode.prepareError = RadioControllerError.ifDspDVGatewayRecoveryRequired
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()
        mode.prepareError = nil
        events.values.removeAll()

        await model.inspectDVGatewayAndStartIFDSP()

        XCTAssertEqual(
            events.values,
            [
                "radio.disable-dv-gateway",
                "audio.preflight",
                "radio.prepare",
                "audio.start",
            ]
        )
        XCTAssertEqual(radio.disableDVGatewayCallCount, 1)
        XCTAssertNil(model.ifDSPDVGatewayRecoveryAlert)
        XCTAssertTrue(model.ifDSPState.isStreaming)
        XCTAssertEqual(stream.lastInputProof, .testProof)
        guard case .connected(_, let transport) = model.radioState.connection else {
            return XCTFail("Approved recovery should leave CAT on the proved USB-C endpoint")
        }
        XCTAssertEqual(transport, "USB-C")
    }

    func testDecliningDVGatewayRecoveryLeavesRadioAndAudioUntouched() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events, transport: "Bluetooth")
        radio.automaticIFDSPDVGatewayRecoveryAvailable = true
        radio.currentIFDSPUSBInputProof = nil
        let mode = IFDSPTestModeController(events: events)
        mode.prepareError = RadioControllerError.ifDspDVGatewayRecoveryRequired
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()
        events.values.removeAll()

        model.dismissIFDSPDVGatewayRecoveryAlert()

        XCTAssertEqual(events.values, [])
        XCTAssertEqual(radio.disableDVGatewayCallCount, 0)
        XCTAssertEqual(model.ifDSPState, .idle)
    }

    func testRejectedDVGatewayRecoveryDoesNotOfferTheSameActionAgain() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events, transport: "Bluetooth")
        radio.automaticIFDSPDVGatewayRecoveryAvailable = true
        radio.currentIFDSPUSBInputProof = nil
        radio.disableDVGatewayError = RadioControllerError.capabilityUnavailable(
            "The attached USB-C endpoint could not be proved. No radio setting was changed."
        )
        let mode = IFDSPTestModeController(events: events)
        mode.prepareError = RadioControllerError.ifDspDVGatewayRecoveryRequired
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()
        events.values.removeAll()

        await model.inspectDVGatewayAndStartIFDSP()

        XCTAssertEqual(events.values, ["radio.disable-dv-gateway"])
        XCTAssertEqual(radio.disableDVGatewayCallCount, 1)
        XCTAssertEqual(
            model.ifDSPDVGatewayRecoveryAlert,
            .failed(
                message: "The attached USB-C endpoint could not be proved. No radio setting was changed."
            )
        )
        XCTAssertFalse(
            model.ifDSPDVGatewayRecoveryAlert?.automaticRecoveryAvailable == true
        )
        XCTAssertEqual(
            model.ifDSPDVGatewayRecoveryAlert?.dismissalButtonTitle,
            "Dismiss"
        )
    }

    func testCancelledDVGatewayInspectionDoesNotRelaunchOffer() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events, transport: "Bluetooth")
        radio.automaticIFDSPDVGatewayRecoveryAvailable = true
        radio.currentIFDSPUSBInputProof = nil
        radio.waitForDVGatewayRecoveryCancellation = true
        let mode = IFDSPTestModeController(events: events)
        mode.prepareError = RadioControllerError.ifDspDVGatewayRecoveryRequired
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()

        let recovery = Task { await model.inspectDVGatewayAndStartIFDSP() }
        await assertEventually {
            radio.disableDVGatewayCallCount == 1
        }
        recovery.cancel()
        await recovery.value

        XCTAssertNil(model.ifDSPDVGatewayRecoveryAlert)
        XCTAssertEqual(radio.disableDVGatewayCallCount, 1)
        XCTAssertNil(stream.lastInputProof)

        await model.startIFDSP()

        XCTAssertEqual(
            model.ifDSPDVGatewayRecoveryAlert,
            .offer(automaticRecoveryAvailable: true)
        )
        XCTAssertEqual(radio.disableDVGatewayCallCount, 1)
    }

    /// Stop came too late for the change of the menu, but not for IF-DSP.
    func testIFDSPDoesNotStartAfterAStoppedChangeOfTheMenu() async throws {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events, transport: "Bluetooth")
        radio.automaticIFDSPDVGatewayRecoveryAvailable = true
        radio.waitForDVGatewayRecoveryCancellation = true
        radio.inputProofAfterDVGatewayRecovery = .testProof
        radio.cancellationComesTooLate = true
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)

        let recovery = Task { await model.inspectDVGatewayAndStartIFDSP() }
        try await waitFor { radio.disableDVGatewayCallCount == 1 }
        await model.cancelRadioConnection()
        try await recovery.value(within: .seconds(5))

        XCTAssertEqual(events.values, ["radio.disable-dv-gateway", "connection.disconnect"])
        XCTAssertFalse(model.isRadioOperationInFlight)
    }

    func testPostAttemptFailureRequiresAFreshIFDSPPreflightBeforeAnotherApproval() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events, transport: "Bluetooth")
        radio.automaticIFDSPDVGatewayRecoveryAvailable = true
        radio.currentIFDSPUSBInputProof = nil
        radio.disableDVGatewayError = RadioControllerError.operationFailed(
            "The radio restarted, but its Bluetooth CAT connection did not return."
        )
        let mode = IFDSPTestModeController(events: events)
        mode.prepareError = RadioControllerError.ifDspDVGatewayRecoveryRequired
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()

        await model.inspectDVGatewayAndStartIFDSP()

        XCTAssertEqual(
            model.ifDSPDVGatewayRecoveryAlert,
            .failed(
                message: "The radio restarted, but its Bluetooth CAT connection did not return."
            )
        )
        XCTAssertFalse(
            model.ifDSPDVGatewayRecoveryAlert?.automaticRecoveryAvailable == true
        )

        model.dismissIFDSPDVGatewayRecoveryAlert()
        await model.startIFDSP()

        XCTAssertEqual(
            model.ifDSPDVGatewayRecoveryAlert,
            .offer(automaticRecoveryAvailable: true)
        )
        XCTAssertEqual(radio.disableDVGatewayCallCount, 1)
    }

    func testStartPreflightsPhysicalAudioBeforePreparingRadio() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)

        await model.startIFDSP()

        XCTAssertEqual(
            events.values,
            ["audio.preflight", "radio.prepare", "audio.start"]
        )
        XCTAssertEqual(stream.lastInputProof, .testProof)
        XCTAssertEqual(model.ifDSPModeState, .active(.testStatus))
        XCTAssertTrue(model.ifDSPState.isStreaming)
        XCTAssertNil(model.operationError)
    }

    func testMissingUSBAudioDoesNotPrepareOrRestoreTheRadio() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(
            events: events,
            startResult: .testStreaming,
            preflightFailure: .waitingForUSBAudio(
                availableInputs: ["iPad Microphone"]
            )
        )
        let model = makeModel(radio: radio, mode: mode, stream: stream)

        await model.startIFDSP()

        XCTAssertEqual(
            events.values,
            ["audio.preflight", "audio.stop"]
        )
        XCTAssertEqual(model.ifDSPModeState, .inactive)
        XCTAssertEqual(model.ifDSPState, .idle)
        XCTAssertEqual(
            model.operationError,
            "IF-DSP did not start, because Azimuth did not find the USB audio input of the radio. "
                + "It found: iPad Microphone. "
                + "Disconnect the USB-C cable and connect it again, then start IF-DSP."
        )
    }

    func testCancellationAfterAudioPreflightCannotPrepareTheRadio() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        stream.waitForPreflightCancellation = true
        let model = makeModel(radio: radio, mode: mode, stream: stream)

        let start = Task { await model.startIFDSP() }
        await assertEventually {
            events.values.contains("audio.preflight")
        }
        start.cancel()
        await start.value

        XCTAssertEqual(events.values, ["audio.preflight", "audio.stop"])
        XCTAssertFalse(events.values.contains("radio.prepare"))
        XCTAssertEqual(model.ifDSPModeState, .inactive)
        XCTAssertNil(model.operationError)
    }

    func testCancellationAfterRadioPreparationRestoresBeforeAudioStart() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        mode.prepareAction = {
            withUnsafeCurrentTask { task in
                task?.cancel()
            }
        }
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)

        await model.startIFDSP()

        XCTAssertEqual(
            events.values,
            ["audio.preflight", "radio.prepare", "audio.stop", "radio.restore"]
        )
        XCTAssertFalse(events.values.contains("audio.start"))
        XCTAssertEqual(model.ifDSPModeState, .inactive)
    }

    func testCancellationAfterAudioStartStopsCaptureAndRestoresRadio() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        stream.cancelDuringStart = true
        let model = makeModel(radio: radio, mode: mode, stream: stream)

        await model.startIFDSP()

        XCTAssertEqual(
            events.values,
            [
                "audio.preflight",
                "radio.prepare",
                "audio.start",
                "audio.stop",
                "radio.restore",
            ]
        )
        XCTAssertEqual(model.ifDSPState, .idle)
        XCTAssertEqual(model.ifDSPModeState, .inactive)
    }

    func testUserStopEndsAudioBeforeRestoringEveryRadioField() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()
        events.values.removeAll()

        await model.stopIFDSP()

        XCTAssertEqual(events.values, ["audio.stop", "radio.restore"])
        XCTAssertEqual(model.ifDSPModeState, .inactive)
        XCTAssertEqual(model.ifDSPState, .idle)
    }

    func testUnexpectedAudioRouteLossAutomaticallyRestoresRadio() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        model.activate()
        await model.startIFDSP()
        events.values.removeAll()

        stream.publish(
            .paused(reason: "The TH-D75 USB audio input disconnected.", lastFrame: nil)
        )

        await assertEventually {
            model.ifDSPModeState == .inactive && model.ifDSPState == .idle
        }
        XCTAssertEqual(events.values, ["audio.stop", "radio.restore"])
        XCTAssertEqual(
            model.operationError,
            "The TH-D75 USB audio input disconnected. The radio has its own settings again."
        )
    }

    func testRetuneFailureStopsAudioAndRestoresSavedRadioState() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()
        mode.retuneError = .retuneRejected
        events.values.removeAll()

        await model.retuneIFDSP(to: 433_925_000)

        XCTAssertEqual(
            events.values,
            ["radio.retune.433925000", "audio.stop"]
        )
        XCTAssertEqual(model.ifDSPModeState, .inactive)
        XCTAssertEqual(model.ifDSPState, .idle)
        XCTAssertEqual(model.operationError, "The retune was rejected.")
    }

    func testRetuneFailureWithDegradedReservationRetriesRestoration() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()
        mode.retuneError = .retuneRejected
        mode.retuneRestorationPending = true
        events.values.removeAll()

        await model.retuneIFDSP(to: 433_925_000)

        XCTAssertEqual(
            events.values,
            ["radio.retune.433925000", "audio.stop", "radio.restore"]
        )
        XCTAssertEqual(model.ifDSPModeState, .inactive)
        XCTAssertEqual(model.ifDSPState, .idle)
        XCTAssertEqual(
            model.operationError,
            "Band B was not tuned, and IF-DSP has ended. The radio has its own settings again."
        )
    }

    func testRouteLossDuringSuccessfulRetuneStopsIFAndRestoresRadio() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        model.activate()
        await model.startIFDSP()
        mode.retuneDelayNanoseconds = 75_000_000
        events.values.removeAll()

        let retune = Task { await model.retuneIFDSP(to: 433_925_000) }
        await assertEventually {
            events.values.contains("radio.retune.433925000")
        }
        stream.publish(
            .paused(reason: "The TH-D75 USB audio input disconnected.", lastFrame: nil)
        )
        await retune.value

        XCTAssertEqual(
            events.values,
            ["radio.retune.433925000", "audio.stop", "radio.restore"]
        )
        XCTAssertEqual(model.ifDSPModeState, .inactive)
        XCTAssertEqual(model.ifDSPState, .idle)
        XCTAssertEqual(
            model.operationError,
            "The TH-D75 USB audio input disconnected. The radio has its own settings again."
        )
    }

    func testFailedRestorationStaysReservedUntilExplicitRetrySucceeds() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()
        mode.restoreError = .restoreRejected
        events.values.removeAll()

        await model.stopIFDSP()

        XCTAssertEqual(events.values, ["audio.stop", "radio.restore"])
        XCTAssertTrue(model.ifDSPModeState.reservesRadioState)
        XCTAssertEqual(
            model.operationError,
            "The settings of the radio were not put back. "
                + "Show both bands in VFO mode on the radio, then choose Retry Restore."
        )

        mode.restoreError = nil
        events.values.removeAll()
        await model.stopIFDSP()

        XCTAssertEqual(events.values, ["audio.stop", "radio.restore"])
        XCTAssertEqual(model.ifDSPModeState, .inactive)
    }

    func testPrepareFailureWithFailedRestorationReportsOneOutcomeAndKeepsRetryState() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        mode.prepareError = IFDSPTestError.prepareRejected
        mode.prepareRestorationPending = true
        mode.restoreError = .restoreRejected

        await model.startIFDSP()

        XCTAssertEqual(
            events.values,
            ["audio.preflight", "radio.prepare", "audio.stop", "radio.restore"]
        )
        XCTAssertEqual(model.ifDSPState, .idle)
        guard case .failed(_, let restorationPending) = model.ifDSPModeState else {
            return XCTFail("A failed restore must keep the IF-DSP radio state reserved")
        }
        XCTAssertTrue(restorationPending, "The workspace must continue to offer Retry Restore")
        XCTAssertTrue(model.ifDSPModeState.reservesRadioState)

        XCTAssertEqual(
            model.operationError,
            "IF-DSP did not start. The settings of the radio were not put back. "
                + "Show both bands in VFO mode on the radio, then choose Retry Restore."
        )
    }

    func testPrepareFailureWithSuccessfulRestorationReportsTheCompletedOutcome() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        mode.prepareError = IFDSPTestError.prepareRejected
        mode.prepareRestorationPending = true

        await model.startIFDSP()

        XCTAssertEqual(
            events.values,
            ["audio.preflight", "radio.prepare", "audio.stop", "radio.restore"]
        )
        XCTAssertEqual(model.ifDSPModeState, .inactive)
        XCTAssertFalse(model.ifDSPModeState.reservesRadioState)
        XCTAssertEqual(
            model.operationError,
            "IF-DSP did not start. The radio has its own settings again. "
                + "Show both bands in VFO mode on the radio, then start IF-DSP again."
        )
    }

    func testPrepareFailureThenLostConnectionDoesNotOfferRetryRestore() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        mode.prepareError = IFDSPTestError.prepareRejected
        mode.prepareRestorationPending = true
        mode.restoreAction = { radio.loseConnection("The connection ended. Connect again.") }

        await model.startIFDSP()

        XCTAssertEqual(
            events.values,
            ["audio.preflight", "radio.prepare", "audio.stop", "radio.restore"]
        )
        XCTAssertEqual(model.ifDSPModeState, .inactive)
        XCTAssertFalse(model.ifDSPModeState.reservesRadioState)
        XCTAssertEqual(
            model.operationError,
            "IF-DSP did not start. The radio has its own settings again. "
                + "The connection ended. Connect again."
        )
    }

    /// The end of the connection puts the settings of the radio back.
    func testBackgroundStopsAudioThenDisconnectsAndDoesNotRestartIFMode() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        model.activate()
        await model.startIFDSP()
        events.values.removeAll()

        await model.handleScenePhaseBackground().value

        XCTAssertEqual(events.values, ["audio.stop", "connection.disconnect"])
        XCTAssertEqual(model.ifDSPModeState, .inactive)
        XCTAssertNil(model.operationError)

        await model.handleScenePhaseActive().value

        XCTAssertEqual(events.values.last, "connection.connect")
        XCTAssertEqual(events.values.filter { $0 == "radio.prepare" }.count, 0)
        XCTAssertTrue(model.radioState.connection.isConnected)
        XCTAssertEqual(model.ifDSPState, .idle)
    }

    func testBackgroundRestoreFailureDisconnectsButDoesNotReconnectOrHideWarning() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        model.activate()
        await model.startIFDSP()
        let warning = "The radio does not have all its own settings again after IF-DSP."
        radio.leftAfterDisconnect = warning
        events.values.removeAll()

        await model.handleScenePhaseBackground().value

        XCTAssertEqual(events.values, ["audio.stop", "connection.disconnect"])
        XCTAssertEqual(model.operationError, warning)

        await model.handleScenePhaseActive().value

        XCTAssertFalse(events.values.contains("connection.connect"))
        XCTAssertEqual(model.radioState.connection, .failed(message: warning))
        XCTAssertEqual(model.operationError, warning)
    }

    func testExplicitDisconnectAbortsWhenRadioRestorationIsStillPending() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()
        mode.restoreError = .restoreRejected
        events.values.removeAll()

        await model.disconnectRadio()

        XCTAssertEqual(events.values, ["audio.stop", "radio.restore"])
        XCTAssertTrue(model.radioState.connection.isConnected)
        XCTAssertTrue(model.ifDSPModeState.reservesRadioState)
        XCTAssertEqual(
            model.operationError,
            "The settings of the radio were not put back. "
                + "Show both bands in VFO mode on the radio, then choose Retry Restore."
        )
    }

    func testRestoredRadioThenLostConnectionTellsBoth() async {
        let events = IFDSPTestEvents()
        let radio = IFDSPTestRadioController(events: events)
        let mode = IFDSPTestModeController(events: events)
        let stream = IFDSPTestStream(events: events, startResult: .testStreaming)
        let model = makeModel(radio: radio, mode: mode, stream: stream)
        await model.startIFDSP()
        mode.restoreAction = { radio.loseConnection("The connection ended. Connect again.") }
        events.values.removeAll()

        await model.stopIFDSP()

        XCTAssertEqual(events.values, ["audio.stop", "radio.restore"])
        XCTAssertEqual(model.ifDSPModeState, .inactive)
        XCTAssertEqual(
            model.operationError,
            "The radio has its own settings again. The connection ended. Connect again."
        )
    }

    private func makeModel(
        radio: IFDSPTestRadioController,
        mode: IFDSPTestModeController,
        stream: IFDSPTestStream
    ) -> AzimuthSceneModel {
        radio.onDisconnect = { mode.connectionEnded() }
        return AzimuthSceneModel(
            radioController: radio,
            catalogProvider: PreviewRadioSettingCatalogProvider(),
            assistantPlanner: IFDSPTestPlanner(),
            ifDSPStream: stream,
            ifDSPModeController: mode,
            initialCatalog: .designPreview
        )
    }

    private func assertEventually(
        timeout: TimeInterval = 1,
        condition: @escaping @MainActor () -> Bool,
        file: StaticString = #filePath,
        line: UInt = #line
    ) async {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition(), Date() < deadline {
            try? await Task.sleep(nanoseconds: 5_000_000)
        }
        XCTAssertTrue(condition(), "Timed out waiting for IF-DSP cleanup", file: file, line: line)
    }
}

@MainActor
private final class IFDSPTestEvents {
    var values: [String] = []
}

@MainActor
private final class IFDSPTestModeController: IFDSPModeControlling {
    private(set) var ifDSPModeState: IFDSPRadioModeState = .inactive
    private let events: IFDSPTestEvents
    var prepareError: (any Error)?
    var prepareAction: (() -> Void)?
    var prepareRestorationPending = false
    var retuneError: IFDSPTestError?
    var retuneRestorationPending = false
    var retuneDelayNanoseconds: UInt64 = 0
    var restoreError: IFDSPTestError?
    /// What else happens when the settings are put back.
    var restoreAction: (() -> Void)?

    init(events: IFDSPTestEvents) {
        self.events = events
    }

    /// The end of the connection ends IF-DSP too.
    func connectionEnded() { ifDSPModeState = .inactive }

    func prepareIFDSPMode() async throws -> IFDSPRadioModeStatus {
        prepareAction?()
        events.values.append("radio.prepare")
        if let prepareError {
            ifDSPModeState = .failed(
                message: prepareError.localizedDescription,
                restorationPending: prepareRestorationPending
            )
            throw prepareError
        }
        ifDSPModeState = .active(.testStatus)
        return .testStatus
    }

    func retuneIFDSP(to frequencyHz: UInt32) async throws -> IFDSPRadioModeStatus {
        events.values.append("radio.retune.\(frequencyHz)")
        if retuneDelayNanoseconds > 0 {
            try await Task.sleep(nanoseconds: retuneDelayNanoseconds)
        }
        if let retuneError {
            ifDSPModeState = retuneRestorationPending
                ? .failed(message: retuneError.localizedDescription, restorationPending: true)
                : .inactive
            throw retuneError
        }
        let status = IFDSPRadioModeStatus(
            bandBFrequencyHz: frequencyHz,
            ifCenterHz: 12_000
        )
        ifDSPModeState = .active(status)
        return status
    }

    func restoreIFDSPMode() async throws {
        events.values.append("radio.restore")
        if let restoreError {
            ifDSPModeState = .failed(
                message: restoreError.localizedDescription, restorationPending: true
            )
            throw restoreError
        }
        ifDSPModeState = .inactive
        restoreAction?()
    }
}

@MainActor
private final class IFDSPTestStream: IFDSPLiveStreaming {
    private(set) var currentState: IFDSPLiveStreamState = .idle
    private(set) var configuration: IFDSPConfiguration = .standard
    let monitoringState = IFDSPMonitoringState.unavailable(reason: "Test monitoring is off.")
    let updates: AsyncStream<IFDSPLiveStreamState>

    private let continuation: AsyncStream<IFDSPLiveStreamState>.Continuation
    private let events: IFDSPTestEvents
    private let startResult: IFDSPLiveStreamState
    private let preflightFailure: IFDSPLiveStreamState?
    private var preparedInput: IFDSPPreparedAudioInput?
    private(set) var lastInputProof: IFDSPUSBInputProof?
    var waitForPreflightCancellation = false
    var cancelDuringStart = false

    init(
        events: IFDSPTestEvents,
        startResult: IFDSPLiveStreamState,
        preflightFailure: IFDSPLiveStreamState? = nil
    ) {
        self.events = events
        self.startResult = startResult
        self.preflightFailure = preflightFailure
        let stream = AsyncStream.makeStream(
            of: IFDSPLiveStreamState.self,
            bufferingPolicy: .bufferingNewest(16)
        )
        updates = stream.stream
        continuation = stream.continuation
        continuation.yield(currentState)
    }

    func preflight(
        inputProof: IFDSPUSBInputProof
    ) async -> IFDSPPreparedAudioInput? {
        lastInputProof = inputProof
        events.values.append("audio.preflight")
        if waitForPreflightCancellation {
            do {
                try await Task.sleep(for: .seconds(60))
            } catch is CancellationError {
                return nil
            } catch {
                return nil
            }
        }
        if let preflightFailure {
            publish(preflightFailure)
            return nil
        }
        let preparedInput = IFDSPPreparedAudioInput()
        self.preparedInput = preparedInput
        publish(.starting(routeName: "TH-D75 USB Audio"))
        return preparedInput
    }

    func start(preparedInput: IFDSPPreparedAudioInput) async {
        guard self.preparedInput == preparedInput else {
            publish(
                .failed(
                    message: "The prepared test audio input expired.",
                    lastFrame: nil
                )
            )
            return
        }
        self.preparedInput = nil
        events.values.append("audio.start")
        publish(startResult)
        if cancelDuringStart {
            withUnsafeCurrentTask { task in
                task?.cancel()
            }
        }
    }

    func stop() {
        preparedInput = nil
        events.values.append("audio.stop")
        publish(.idle)
    }

    func setConfiguration(_ configuration: IFDSPConfiguration) async {
        self.configuration = configuration
    }

    func publish(_ state: IFDSPLiveStreamState) {
        currentState = state
        continuation.yield(state)
    }
}

@MainActor
private final class IFDSPTestRadioController: RadioControlling {
    private(set) var currentState: RadioWorkspaceState
    let updates: AsyncStream<RadioWorkspaceState>

    private let continuation: AsyncStream<RadioWorkspaceState>.Continuation
    private let events: IFDSPTestEvents
    var automaticIFDSPDVGatewayRecoveryAvailable = false
    var currentIFDSPUSBInputProof: IFDSPUSBInputProof? = .testProof
    var inputProofAfterDVGatewayRecovery: IFDSPUSBInputProof?
    var disableDVGatewayError: (any Error)?
    var waitForDVGatewayRecoveryCancellation = false
    /// Whether a cancelled recovery has done everything already.
    var cancellationComesTooLate = false
    private(set) var disableDVGatewayCallCount = 0
    var onDisconnect: (() -> Void)?
    /// What the user has to know about the radio after a disconnect.
    var leftAfterDisconnect: String?

    init(events: IFDSPTestEvents, transport: String = "USB-C") {
        self.events = events
        currentState = Self.connectedState(transport: transport)
        let stream = AsyncStream.makeStream(
            of: RadioWorkspaceState.self,
            bufferingPolicy: .bufferingNewest(8)
        )
        updates = stream.stream
        continuation = stream.continuation
        continuation.yield(currentState)
    }

    func connect() async throws {
        events.values.append("connection.connect")
        currentState = Self.connectedState(transport: "USB-C")
        continuation.yield(currentState)
    }

    func disconnect() async {
        events.values.append("connection.disconnect")
        onDisconnect?()
        if let leftAfterDisconnect { return loseConnection(leftAfterDisconnect) }
        currentState = .disconnected
        continuation.yield(currentState)
    }

    func loseConnection(_ message: String) {
        currentState = .disconnected
        currentState.connection = .failed(message: message)
        continuation.yield(currentState)
    }

    func publishConnected(transport: String) {
        currentState = Self.connectedState(transport: transport)
        continuation.yield(currentState)
    }

    func disableDVGatewayAndReconnectForIFDSP() async throws {
        disableDVGatewayCallCount += 1
        events.values.append("radio.disable-dv-gateway")
        if waitForDVGatewayRecoveryCancellation {
            do {
                try await Task.sleep(for: .seconds(60))
            } catch {
                if !cancellationComesTooLate { throw CancellationError() }
            }
        }
        if let disableDVGatewayError { throw disableDVGatewayError }
        if let inputProofAfterDVGatewayRecovery {
            currentIFDSPUSBInputProof = inputProofAfterDVGatewayRecovery
            publishConnected(transport: "USB-C")
        }
    }

    func refreshScreen() async throws {}
    func refreshSettings() async throws {}
    func press(_ key: RadioFrontPanelKey) async throws {}

    func applySettings(
        _ changes: [ValidatedRadioSettingChange],
        progress: @escaping @MainActor @Sendable (RadioSettingApplyProgress) -> Void
    ) async throws -> RadioSettingApplyReport {
        RadioSettingApplyReport(results: [])
    }

    private static func connectedState(transport: String) -> RadioWorkspaceState {
        RadioWorkspaceState(
            connection: .connected(device: "TH-D75", transport: transport),
            capabilities: RadioCapabilities(
                screenStreaming: .available,
                frontPanelControl: .available,
                settingRead: .available,
                settingWrite: .available
            ),
            screenFrame: nil,
            telemetry: .unavailable,
            settingValues: [:],
            lastScreenError: nil
        )
    }
}

@MainActor
private final class IFDSPTestPlanner: AssistantPlanning {
    let availability = AssistantAvailability.unavailable(reason: "Not used by IF-DSP tests.")

    func propose(
        request: String,
        catalog: RadioSettingCatalog,
        currentValues: [String: ProposedSettingValue]
    ) async throws -> AssistantPlan {
        throw IFDSPTestError.unexpectedAssistant
    }
}

private enum IFDSPTestError: LocalizedError {
    case prepareRejected
    case retuneRejected
    case restoreRejected
    case unexpectedAssistant

    var errorDescription: String? {
        switch self {
        case .prepareRejected:
            "The IF tap could not be prepared."
        case .retuneRejected:
            "The retune was rejected."
        case .restoreRejected:
            "The settings of the radio were not put back."
        case .unexpectedAssistant:
            "The IF-DSP test invoked the Assistant unexpectedly."
        }
    }
}

private extension IFDSPRadioModeStatus {
    static let testStatus = IFDSPRadioModeStatus(
        bandBFrequencyHz: 145_500_000,
        ifCenterHz: 12_000
    )
}

private extension IFDSPUSBInputProof {
    static let testProof = try! IFDSPUSBInputProof(
        catSerialNumber: "SYN00001",
        macOSUSBDeviceRegistryEntryID: nil
    )
}

private extension IFDSPLiveStreamState {
    static let testStreaming = IFDSPLiveStreamState.streaming(
        route: IFDSPInputRoute(
            name: "TH-D75 USB Audio",
            sourceSampleRate: 48_000,
            sourceChannelCount: 1
        ),
        frame: nil
    )
}
