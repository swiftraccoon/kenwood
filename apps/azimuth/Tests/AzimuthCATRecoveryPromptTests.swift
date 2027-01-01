// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import XCTest
@testable import Azimuth

@MainActor
final class AzimuthCATRecoveryPromptTests: XCTestCase {
    func testBluetoothMMDVMOffersUSBHandoffAndRoutingWithoutActingBeforeConsent() async {
        let controller = CATRecoveryTestController(
            connectionError: .bluetoothMmdvmMode,
            usbFallbackAvailable: true,
            automaticBluetoothCATRoutingAvailable: true
        )
        let model = makeModel(controller: controller)
        model.selectRadioEndpoint(id: RadioEndpoint.catRecoveryBluetooth.id)

        await model.connectRadio()

        XCTAssertEqual(
            model.catRecoveryAlert,
            .bluetoothMmdvmMode(
                usbFallbackAvailable: true,
                automaticBluetoothCATRoutingAvailable: true
            )
        )
        XCTAssertEqual(controller.usbFallbackCallCount, 0)
        XCTAssertEqual(controller.bluetoothRoutingCallCount, 0)
        let message = model.catRecoveryAlert?.message ?? ""
        XCTAssertTrue(message.contains("no commands over Bluetooth"))
        XCTAssertTrue(message.contains("If it is the same radio, use USB-C to control it"))
        XCTAssertTrue(message.contains("sets Menu 985 to USB and Menu 650 to Reflector Terminal"))
        XCTAssertTrue(message.contains("The radio restarts"))
        XCTAssertTrue(message.contains("it asks you before it changes anything"))

        await model.connectViaUSBFromBluetoothMMDVM()

        XCTAssertEqual(controller.usbFallbackCallCount, 1)
        XCTAssertEqual(controller.bluetoothRoutingCallCount, 0)
        XCTAssertNil(model.catRecoveryAlert)
        XCTAssertEqual(
            model.radioState.connection,
            .connected(device: "Kenwood TH-D75", transport: "USB-C")
        )
    }

    func testApprovedGatewayRoutingUsesUSBControlAndReconnectsBluetooth() async {
        let controller = CATRecoveryTestController(
            connectionError: .bluetoothMmdvmMode,
            usbFallbackAvailable: true,
            automaticBluetoothCATRoutingAvailable: true
        )
        let model = makeModel(controller: controller)
        model.selectRadioEndpoint(id: RadioEndpoint.catRecoveryBluetooth.id)
        await model.connectRadio()

        await model.routeDVGatewayToUSBCAndReconnectBluetooth()

        XCTAssertEqual(controller.bluetoothRoutingCallCount, 1)
        XCTAssertEqual(controller.usbFallbackCallCount, 0)
        XCTAssertNil(model.catRecoveryAlert)
        XCTAssertNil(model.operationError)
        XCTAssertEqual(
            model.radioState.connection,
            .connected(device: "Kenwood TH-D75", transport: "Bluetooth")
        )
    }

    func testGatewayRoutingAsksTheUserForTheRadioWithItsSerialNumber() async throws {
        let controller = CATRecoveryTestController(
            connectionError: .bluetoothMmdvmMode,
            usbFallbackAvailable: true,
            automaticBluetoothCATRoutingAvailable: true,
            serialNumberToConfirm: "SYN00001"
        )
        let model = makeModel(controller: controller)
        model.selectRadioEndpoint(id: RadioEndpoint.catRecoveryBluetooth.id)
        await model.connectRadio()

        await model.routeDVGatewayToUSBCAndReconnectBluetooth()

        let bluetoothName = RadioEndpoint.catRecoveryBluetooth.displayName
        let alert = try XCTUnwrap(model.catRecoveryAlert)
        XCTAssertEqual(
            alert,
            .confirmGatewayRouting(
                radioSerialNumber: "SYN00001",
                bluetoothConnection: bluetoothName
            )
        )
        XCTAssertEqual(alert.title, "Is This the Same Radio?")
        for text in [
            "The TH-D75 on USB-C has serial number SYN00001",
            "the radio that answered as \(bluetoothName)?",
            "Menu 985 (DV Gateway interface) to USB",
            "Menu 650 (DV Gateway) to Reflector Terminal on radio SYN00001",
            "The radio restarts for that",
            "If it is another radio, leave it unchanged",
        ] {
            XCTAssertTrue(alert.message.contains(text), "\(text) is missing in: \(alert.message)")
        }
        // The alert offers this change and nothing else.
        XCTAssertTrue(alert.isRecoveryOffer)
        XCTAssertFalse(alert.usbFallbackAvailable)
        XCTAssertFalse(alert.automaticBluetoothCATRoutingAvailable)
        XCTAssertFalse(alert.bluetoothFallbackAvailable)
        XCTAssertFalse(alert.automaticRecoveryAvailable)
        XCTAssertNil(model.operationError)
        XCTAssertFalse(model.radioState.connection.isConnected)

        model.dismissCATRecoveryAlert()
        await model.routeDVGatewayToUSBCAndReconnectBluetooth(
            confirmedRadioSerialNumber: alert.radioSerialNumberToConfirm
        )

        XCTAssertEqual(controller.confirmedSerialNumbers, [nil, "SYN00001"])
        XCTAssertNil(model.catRecoveryAlert)
        XCTAssertEqual(
            model.radioState.connection,
            .connected(device: "Kenwood TH-D75", transport: "Bluetooth")
        )
    }

    func testGatewayRoutingThatTheUserStopsAsksForNoRadio() async {
        let controller = CATRecoveryTestController(
            blockRouting: true,
            connectionError: .bluetoothMmdvmMode,
            usbFallbackAvailable: true,
            automaticBluetoothCATRoutingAvailable: true,
            serialNumberToConfirm: "SYN00001"
        )
        let model = makeModel(controller: controller)
        model.selectRadioEndpoint(id: RadioEndpoint.catRecoveryBluetooth.id)
        await model.connectRadio()

        let routingTask = Task { @MainActor in
            await model.routeDVGatewayToUSBCAndReconnectBluetooth()
        }
        for _ in 0..<1_000 where !controller.bluetoothRoutingStarted {
            await Task.yield()
        }
        await model.cancelRadioConnection()
        await routingTask.value

        XCTAssertEqual(controller.confirmedSerialNumbers, [nil])
        XCTAssertNil(model.catRecoveryAlert)
        XCTAssertEqual(model.radioState.connection, .disconnected)
    }

    func testBluetoothMMDVMWithoutUSBExplainsCableMustBeOnThisMac() async {
        let controller = CATRecoveryTestController(
            connectionError: .bluetoothMmdvmMode,
            usbFallbackAvailable: true,
            automaticBluetoothCATRoutingAvailable: true
        )
        let model = makeModel(
            controller: controller,
            includeUSBEndpoint: false
        )
        model.selectRadioEndpoint(id: RadioEndpoint.catRecoveryBluetooth.id)

        await model.connectRadio()

        XCTAssertEqual(
            model.catRecoveryAlert,
            .bluetoothMmdvmMode(
                usbFallbackAvailable: false,
                automaticBluetoothCATRoutingAvailable: false
            )
        )
        let message = model.catRecoveryAlert?.message ?? ""
        XCTAssertTrue(message.contains("connect it to this Mac, as the only TH-D75"))
        XCTAssertTrue(message.contains("your iPad"))
        XCTAssertTrue(message.contains("Azimuth changed no setting"))
        XCTAssertFalse(
            model.catRecoveryAlert?.automaticBluetoothCATRoutingAvailable == true
        )
        XCTAssertFalse(model.catRecoveryAlert?.isRecoveryOffer == true)
    }

    func testDVGatewayAlertsNameTheMenuAndEveryChangeThatTheyOffer() {
        for changesTheRadio in [false, true] {
            for otherConnection in [false, true] {
                let usb = RadioCATRecoveryAlert.usbMmdvmMode(
                    automaticRecoveryAvailable: changesTheRadio,
                    bluetoothFallbackAvailable: otherConnection
                )
                let bluetooth = RadioCATRecoveryAlert.bluetoothMmdvmMode(
                    usbFallbackAvailable: otherConnection,
                    automaticBluetoothCATRoutingAvailable: changesTheRadio
                )
                XCTAssertEqual(usb.title, "DV Gateway Mode Uses USB-C")
                XCTAssertEqual(bluetooth.title, "DV Gateway Mode Uses Bluetooth")
                XCTAssertTrue(usb.message.contains("no commands over USB-C"), usb.message)
                XCTAssertTrue(
                    bluetooth.message.contains("no commands over Bluetooth"),
                    bluetooth.message
                )
                for message in [usb.message, bluetooth.message] {
                    XCTAssertTrue(message.contains("DV Gateway mode (Menu 650)"), message)
                    XCTAssertEqual(
                        message.contains("The radio restarts for that"),
                        changesTheRadio,
                        message
                    )
                }
                XCTAssertEqual(
                    bluetooth.message.contains("Reflector Terminal"),
                    changesTheRadio,
                    bluetooth.message
                )
            }
        }

        let usbError = RadioControllerError.usbMmdvmMode.localizedDescription
        XCTAssertTrue(usbError.contains("no commands over USB-C"), usbError)
        XCTAssertTrue(usbError.contains("Set Menu 650 to Off"), usbError)
        let bluetoothError = RadioControllerError.bluetoothMmdvmMode.localizedDescription
        XCTAssertTrue(bluetoothError.contains("no commands over Bluetooth"), bluetoothError)
        XCTAssertTrue(bluetoothError.contains("Set Menu 650 to Off"), bluetoothError)
    }

    func testGatewayRoutingWithoutVerifiedUSBExplainsEndpointRequirement() async {
        let controller = CATRecoveryTestController(
            connectionError: .bluetoothMmdvmMode,
            automaticBluetoothCATRoutingAvailable: true
        )
        let model = makeModel(
            controller: controller,
            includeUSBEndpoint: false
        )
        model.selectRadioEndpoint(id: RadioEndpoint.catRecoveryBluetooth.id)
        await model.connectRadio()

        await model.routeDVGatewayToUSBCAndReconnectBluetooth()

        XCTAssertEqual(controller.bluetoothRoutingCallCount, 0)
        XCTAssertEqual(
            model.catRecoveryAlert,
            .recoveryFailed(
                message: "The connections have changed, so Azimuth cannot do this any more. No setting was changed. Connect again."
            )
        )
    }

    func testGatewayRoutingFailureKeepsBothBluetoothRecoveryActionsRetryable() async {
        let controller = CATRecoveryTestController(
            routingFailure: "The USB-C radio did not finish the verified Menu 985 update.",
            connectionError: .bluetoothMmdvmMode,
            usbFallbackAvailable: true,
            automaticBluetoothCATRoutingAvailable: true
        )
        let model = makeModel(controller: controller)
        model.selectRadioEndpoint(id: RadioEndpoint.catRecoveryBluetooth.id)
        await model.connectRadio()

        await model.routeDVGatewayToUSBCAndReconnectBluetooth()

        XCTAssertEqual(
            model.catRecoveryAlert,
            .recoveryFailed(
                message: "The USB-C radio did not finish the verified Menu 985 update.",
                usbFallbackAvailable: true,
                automaticBluetoothCATRoutingAvailable: true
            )
        )
        await model.routeDVGatewayToUSBCAndReconnectBluetooth()
        XCTAssertEqual(controller.bluetoothRoutingCallCount, 2)
    }

    func testUserCanCancelGatewayRoutingAndWaitForSafeDisconnect() async {
        let controller = CATRecoveryTestController(
            blockRouting: true,
            connectionError: .bluetoothMmdvmMode,
            usbFallbackAvailable: true,
            automaticBluetoothCATRoutingAvailable: true
        )
        let model = makeModel(controller: controller)
        model.selectRadioEndpoint(id: RadioEndpoint.catRecoveryBluetooth.id)
        await model.connectRadio()

        let routingTask = Task { @MainActor in
            await model.routeDVGatewayToUSBCAndReconnectBluetooth()
        }
        for _ in 0..<1_000 where !controller.bluetoothRoutingStarted {
            await Task.yield()
        }
        XCTAssertTrue(controller.bluetoothRoutingStarted)
        XCTAssertEqual(model.radioConnectionActivity, .gatewayRoutingRecovery)

        await model.cancelRadioConnection()
        await routingTask.value

        XCTAssertEqual(controller.disconnectCallCount, 1)
        XCTAssertTrue(controller.bluetoothRoutingCancellationObserved)
        XCTAssertEqual(model.radioState.connection, .disconnected)
        XCTAssertNil(model.radioConnectionActivity)
        XCTAssertNil(model.catRecoveryAlert)
    }

    func testMMDVMDetectionOffersRecoveryWithoutWritingBeforeConsent() async {
        let controller = CATRecoveryTestController()
        let model = makeModel(controller: controller)

        await model.connectRadio()

        XCTAssertEqual(controller.connectCallCount, 1)
        XCTAssertEqual(controller.recoveryCallCount, 0)
        XCTAssertNil(model.operationError)
        XCTAssertEqual(
            model.catRecoveryAlert,
            .usbMmdvmMode(
                automaticRecoveryAvailable: true,
                bluetoothFallbackAvailable: false
            )
        )
        XCTAssertTrue(model.catRecoveryAlert?.message.contains("radio restarts") == true)
        XCTAssertTrue(model.catRecoveryAlert?.message.contains("set Menu 650 to Off") == true)

        model.dismissCATRecoveryAlert()

        XCTAssertNil(model.catRecoveryAlert)
        XCTAssertEqual(controller.recoveryCallCount, 0)
    }

    func testUseBluetoothInvokesOnlyTheNonDestructiveFallback() async {
        let controller = CATRecoveryTestController(
            bluetoothFallbackAvailable: true
        )
        let model = makeModel(controller: controller)
        await model.connectRadio()

        XCTAssertEqual(
            model.catRecoveryAlert,
            .usbMmdvmMode(
                automaticRecoveryAvailable: true,
                bluetoothFallbackAvailable: true
            )
        )

        await model.connectViaBluetoothFromUSBMMDVM()

        XCTAssertEqual(controller.bluetoothFallbackCallCount, 1)
        XCTAssertEqual(controller.recoveryCallCount, 0)
        XCTAssertNil(model.catRecoveryAlert)
        XCTAssertNil(model.operationError)
        XCTAssertEqual(
            model.radioState.connection,
            .connected(device: "Kenwood TH-D75", transport: "Bluetooth")
        )
    }

    func testApprovedRecoveryRunsOnceAndEndsConnected() async {
        let controller = CATRecoveryTestController(
            bluetoothFallbackAvailable: true
        )
        let model = makeModel(controller: controller)
        await model.connectRadio()

        await model.restoreCATFromUSBMMDVM()

        XCTAssertEqual(controller.recoveryCallCount, 1)
        XCTAssertEqual(controller.bluetoothFallbackCallCount, 0)
        XCTAssertNil(model.catRecoveryAlert)
        XCTAssertNil(model.operationError)
        XCTAssertTrue(model.radioState.connection.isConnected)
    }

    func testUnavailableBluetoothFallbackDoesNotOfferUseBluetooth() async {
        let controller = CATRecoveryTestController(
            bluetoothFallbackAvailable: false
        )
        let model = makeModel(controller: controller)

        await model.connectRadio()

        XCTAssertEqual(
            model.catRecoveryAlert,
            .usbMmdvmMode(
                automaticRecoveryAvailable: true,
                bluetoothFallbackAvailable: false
            )
        )
        XCTAssertFalse(model.catRecoveryAlert?.bluetoothFallbackAvailable == true)
        XCTAssertEqual(controller.bluetoothFallbackCallCount, 0)
    }

    func testRecoveryFailureStaysFailedAndBecomesActionableError() async {
        let controller = CATRecoveryTestController(
            recoveryFailure: "The paired Bluetooth link could not be opened."
        )
        let model = makeModel(controller: controller)
        await model.connectRadio()

        await model.restoreCATFromUSBMMDVM()

        XCTAssertEqual(controller.recoveryCallCount, 1)
        XCTAssertEqual(
            model.catRecoveryAlert,
            .recoveryFailed(
                message: "The paired Bluetooth link could not be opened.",
                automaticRecoveryAvailable: true,
                bluetoothFallbackAvailable: false
            )
        )
        XCTAssertTrue(model.catRecoveryAlert?.automaticRecoveryAvailable == true)
        XCTAssertNil(model.operationError)
        XCTAssertFalse(model.radioState.connection.isConnected)
    }

    func testLifecycleCancellationDoesNotBecomeARecoveryFailureAlert() async {
        let controller = CATRecoveryTestController(cancelRecovery: true)
        let model = makeModel(controller: controller)
        await model.connectRadio()

        await model.restoreCATFromUSBMMDVM()

        XCTAssertEqual(controller.recoveryCallCount, 1)
        XCTAssertEqual(
            model.catRecoveryAlert,
            .usbMmdvmMode(
                automaticRecoveryAvailable: true,
                bluetoothFallbackAvailable: false
            )
        )
        XCTAssertNil(model.operationError)
        XCTAssertFalse(model.radioState.connection.isConnected)
    }

    func testUserCanCancelRecoveryAndWaitForSafeDisconnect() async {
        let controller = CATRecoveryTestController(blockRecovery: true)
        let model = makeModel(controller: controller)
        await model.connectRadio()

        let recoveryTask = Task { @MainActor in
            await model.restoreCATFromUSBMMDVM()
        }
        for _ in 0..<1_000 where !controller.recoveryStarted {
            await Task.yield()
        }
        XCTAssertTrue(controller.recoveryStarted)
        XCTAssertEqual(model.radioConnectionActivity, .menu650Recovery)
        XCTAssertTrue(model.isRadioOperationInFlight)

        await model.cancelRadioConnection()
        await recoveryTask.value

        XCTAssertEqual(controller.disconnectCallCount, 1)
        XCTAssertTrue(controller.recoveryCancellationObserved)
        XCTAssertEqual(model.radioState.connection, .disconnected)
        XCTAssertNil(model.radioConnectionActivity)
        XCTAssertFalse(model.isRadioOperationInFlight)
        XCTAssertNil(model.catRecoveryAlert)
        XCTAssertNil(model.operationError)
    }

    func testLateCancellationPreservesCompletedRadioOutcome() async {
        let completedMessage =
            "Menu 650 was changed to Off and the radio is rebooting. The USB-C CAT reconnect was stopped."
        let controller = CATRecoveryTestController(
            blockRecovery: true,
            lateCancellationFailure: completedMessage
        )
        let model = makeModel(controller: controller)
        await model.connectRadio()

        let recoveryTask = Task { @MainActor in
            await model.restoreCATFromUSBMMDVM()
        }
        for _ in 0..<1_000 where !controller.recoveryStarted {
            await Task.yield()
        }
        await model.cancelRadioConnection()
        await recoveryTask.value

        XCTAssertEqual(
            model.catRecoveryAlert,
            .recoveryFailed(message: completedMessage)
        )
        XCTAssertEqual(model.radioState.connection, .disconnected)
    }

    /// The radio has changed already when the user quits.
    func testQuitStopsARecoveryAndTellsWhatItHasDone() async throws {
        let completedMessage =
            "Menu 650 was changed to Off and the radio is rebooting. The USB-C CAT reconnect was stopped."
        let controller = CATRecoveryTestController(
            blockRecovery: true,
            lateCancellationFailure: completedMessage
        )
        let model = makeModel(controller: controller)
        await model.connectRadio()
        let recovery = Task { await model.restoreCATFromUSBMMDVM() }
        try await waitFor { controller.recoveryStarted }
        XCTAssertTrue(model.needsTimeBeforeQuit)

        let problem = try await Task { await model.prepareToQuit() }.value(within: .seconds(5))
        XCTAssertEqual(problem, completedMessage, "Azimuth stays open")
        XCTAssertEqual(model.catRecoveryAlert, .recoveryFailed(message: completedMessage))
        XCTAssertNil(model.operationError, "One alert is enough")
        try await recovery.value(within: .seconds(5))
        XCTAssertFalse(model.needsTimeBeforeQuit, "The next Quit ends the app")
    }

    func testBluetoothHandoffHasDistinctNonDestructiveProgressAndStop() async {
        let controller = CATRecoveryTestController(
            blockBluetoothFallback: true,
            bluetoothFallbackAvailable: true
        )
        let model = makeModel(controller: controller)
        await model.connectRadio()

        let handoffTask = Task { @MainActor in
            await model.connectViaBluetoothFromUSBMMDVM()
        }
        for _ in 0..<1_000 where !controller.bluetoothFallbackStarted {
            await Task.yield()
        }

        XCTAssertTrue(controller.bluetoothFallbackStarted)
        XCTAssertEqual(model.radioConnectionActivity, .bluetoothHandoff)

        await model.cancelRadioConnection()
        await handoffTask.value

        XCTAssertTrue(controller.bluetoothFallbackCancellationObserved)
        XCTAssertEqual(model.radioState.connection, .disconnected)
        XCTAssertNil(model.radioConnectionActivity)
        XCTAssertNil(model.catRecoveryAlert)
    }

    func testBluetoothHandoffFailureKeepsBothRecoveryChoicesRetryable() async {
        let controller = CATRecoveryTestController(
            bluetoothFallbackFailure: "The paired radio did not answer.",
            bluetoothFallbackAvailable: true
        )
        let model = makeModel(controller: controller)
        await model.connectRadio()

        await model.connectViaBluetoothFromUSBMMDVM()

        XCTAssertEqual(
            model.catRecoveryAlert,
            .recoveryFailed(
                message: "The paired radio did not answer.",
                automaticRecoveryAvailable: true,
                bluetoothFallbackAvailable: true
            )
        )
        await model.connectViaBluetoothFromUSBMMDVM()
        XCTAssertEqual(
            controller.bluetoothFallbackCallCount,
            2,
            "A transient handoff failure must not require a USB reconnect before retry."
        )
    }

    func testBluetoothAuthorizationDenialKeepsRecoveryActionsRetryable() async {
        let controller = CATRecoveryTestController(
            denyBluetoothAuthorization: true,
            bluetoothFallbackAvailable: true
        )
        let model = makeModel(controller: controller)
        await model.connectRadio()

        await model.restoreCATFromUSBMMDVM()

        XCTAssertEqual(controller.recoveryCallCount, 1)
        XCTAssertEqual(
            model.catRecoveryAlert,
            .recoveryFailed(
                message: AzimuthBluetoothAuthorizationError.denied.localizedDescription,
                automaticRecoveryAvailable: true,
                bluetoothFallbackAvailable: true
            )
        )
        XCTAssertTrue(
            model.radioEndpointDiscoveryWarning?.contains("System Settings") == true
        )

        await model.restoreCATFromUSBMMDVM()
        XCTAssertEqual(
            controller.recoveryCallCount,
            2,
            "Authorization failure must not require reconnecting USB before retry."
        )
    }

    func testUnavailableAutomaticRecoveryLeavesTheRadioUntouched() async {
        let controller = CATRecoveryTestController(
            automaticRecoveryAvailable: false
        )
        let model = makeModel(controller: controller)

        await model.connectRadio()

        XCTAssertEqual(
            model.catRecoveryAlert,
            .usbMmdvmMode(
                automaticRecoveryAvailable: false,
                bluetoothFallbackAvailable: false
            )
        )
        XCTAssertTrue(model.catRecoveryAlert?.message.contains("set Menu 650") == true)

        await model.restoreCATFromUSBMMDVM()

        XCTAssertEqual(controller.recoveryCallCount, 0)
        XCTAssertEqual(
            model.catRecoveryAlert,
            .recoveryFailed(
                message: "The connections have changed, so Azimuth cannot do this any more. No setting was changed. Connect again."
            )
        )
        XCTAssertNil(model.operationError)
    }

    func testCapabilitiesDoNotOfferBluetoothWhenFreshInventoryHasZeroDevices() async {
        let controller = CATRecoveryTestController(
            automaticRecoveryAvailable: true,
            bluetoothFallbackAvailable: true
        )
        let model = makeModel(
            controller: controller,
            includePairedBluetoothDevice: false,
            totalPairedBluetoothDevices: 0
        )

        await model.connectRadio()

        XCTAssertEqual(
            model.catRecoveryAlert,
            .usbMmdvmMode(
                automaticRecoveryAvailable: false,
                bluetoothFallbackAvailable: false
            )
        )
        XCTAssertTrue(
            model.catRecoveryAlert?.message.contains("pair it with this Mac") == true
        )
    }

    func testEveryPairedDeviceOffersHonestSerialQualifiedTry() async {
        let controller = CATRecoveryTestController(
            automaticRecoveryAvailable: true,
            bluetoothFallbackAvailable: true
        )
        let model = makeModel(
            controller: controller,
            bluetoothEndpoint: .catRecoveryBluetooth,
            totalPairedBluetoothDevices: 1
        )

        await model.connectRadio()

        XCTAssertEqual(model.radioEndpoints, [.defaultUSBC, .catRecoveryBluetooth])
        XCTAssertEqual(model.pairedBluetoothDeviceCount, 1)
        XCTAssertEqual(
            model.catRecoveryAlert,
            .usbMmdvmMode(
                automaticRecoveryAvailable: true,
                bluetoothFallbackAvailable: true
            )
        )
        XCTAssertTrue(
            model.catRecoveryAlert?.message.contains("looks for it among the paired devices") == true
        )
    }

    private func makeModel(
        controller: CATRecoveryTestController,
        includeUSBEndpoint: Bool = true,
        includePairedBluetoothDevice: Bool = true,
        bluetoothEndpoint: RadioEndpoint = .catRecoveryBluetooth,
        totalPairedBluetoothDevices: UInt32 = 1
    ) -> AzimuthSceneModel {
        var endpoints: [RadioEndpoint] = []
        if includeUSBEndpoint {
            endpoints.append(.defaultUSBC)
        }
        if includePairedBluetoothDevice {
            endpoints.append(bluetoothEndpoint)
        }
        return AzimuthSceneModel(
            radioController: controller,
            catalogProvider: PreviewRadioSettingCatalogProvider(),
            assistantPlanner: OnDeviceAssistantPlanner(),
            radioEndpointSelector: CATRecoveryEndpointSelector(
                endpoints: endpoints,
                totalPairedBluetoothDevices: totalPairedBluetoothDevices
            ),
            initialCatalog: .designPreview
        )
    }
}

private extension RadioEndpoint {
    static let catRecoveryBluetooth = RadioEndpoint(
        id: "bluetooth:00:11:22:33:44:55",
        name: "Kenwood TH-D75",
        transport: .bluetooth,
        detail: "00-11-22-33-44-55"
    )
}

@MainActor
private final class CATRecoveryEndpointSelector: RadioEndpointSelecting {
    let initialEndpoints: [RadioEndpoint]
    let initialPairedBluetoothDeviceCount: UInt32?

    init(
        endpoints: [RadioEndpoint],
        totalPairedBluetoothDevices: UInt32
    ) {
        initialEndpoints = endpoints
        initialPairedBluetoothDeviceCount = totalPairedBluetoothDevices
    }

    func refreshEndpoints() async throws -> RadioEndpointDiscoverySnapshot {
        RadioEndpointDiscoverySnapshot(
            endpoints: initialEndpoints,
            pairedBluetoothDeviceCount: initialPairedBluetoothDeviceCount
        )
    }

    func selectEndpoint(id: String) async throws {
        guard initialEndpoints.contains(where: { $0.id == id }) else {
            throw RadioEndpointSelectionError.invalidEndpoint(id: id)
        }
    }
}

@MainActor
private final class CATRecoveryTestController: RadioControlling {
    private(set) var currentState = RadioWorkspaceState.disconnected
    private(set) var automaticCATRecoveryAvailable: Bool
    private(set) var bluetoothCATFallbackAvailable: Bool
    private(set) var connectCallCount = 0
    private(set) var recoveryCallCount = 0
    private(set) var bluetoothFallbackCallCount = 0
    private(set) var usbFallbackCallCount = 0
    private(set) var bluetoothRoutingCallCount = 0
    private(set) var disconnectCallCount = 0
    private(set) var recoveryStarted = false
    private(set) var recoveryCancellationObserved = false
    private(set) var bluetoothFallbackStarted = false
    private(set) var bluetoothFallbackCancellationObserved = false
    private(set) var bluetoothRoutingStarted = false
    private(set) var bluetoothRoutingCancellationObserved = false
    private(set) var confirmedSerialNumbers: [String?] = []
    private let recoveryFailure: String?
    private let denyBluetoothAuthorization: Bool
    private let cancelRecovery: Bool
    private let blockRecovery: Bool
    private let blockBluetoothFallback: Bool
    private let blockRouting: Bool
    private let bluetoothFallbackFailure: String?
    private let routingFailure: String?
    private let lateCancellationFailure: String?
    private let connectionError: RadioControllerError
    /// The routing asks for the radio with this serial number.
    private let serialNumberToConfirm: String?
    private(set) var usbCATFallbackAvailable: Bool
    private(set) var automaticBluetoothCATRoutingAvailable: Bool

    init(
        recoveryFailure: String? = nil,
        denyBluetoothAuthorization: Bool = false,
        cancelRecovery: Bool = false,
        blockRecovery: Bool = false,
        blockBluetoothFallback: Bool = false,
        blockRouting: Bool = false,
        bluetoothFallbackFailure: String? = nil,
        routingFailure: String? = nil,
        lateCancellationFailure: String? = nil,
        connectionError: RadioControllerError = .usbMmdvmMode,
        automaticRecoveryAvailable: Bool = true,
        bluetoothFallbackAvailable: Bool = false,
        usbFallbackAvailable: Bool = false,
        automaticBluetoothCATRoutingAvailable: Bool = false,
        serialNumberToConfirm: String? = nil
    ) {
        self.recoveryFailure = recoveryFailure
        self.denyBluetoothAuthorization = denyBluetoothAuthorization
        self.cancelRecovery = cancelRecovery
        self.blockRecovery = blockRecovery
        self.blockBluetoothFallback = blockBluetoothFallback
        self.blockRouting = blockRouting
        self.bluetoothFallbackFailure = bluetoothFallbackFailure
        self.routingFailure = routingFailure
        self.lateCancellationFailure = lateCancellationFailure
        self.connectionError = connectionError
        self.serialNumberToConfirm = serialNumberToConfirm
        automaticCATRecoveryAvailable = automaticRecoveryAvailable
        bluetoothCATFallbackAvailable = bluetoothFallbackAvailable
        usbCATFallbackAvailable = usbFallbackAvailable
        self.automaticBluetoothCATRoutingAvailable =
            automaticBluetoothCATRoutingAvailable
    }

    var updates: AsyncStream<RadioWorkspaceState> {
        let state = currentState
        return AsyncStream { continuation in
            continuation.yield(state)
            continuation.finish()
        }
    }

    func connect() async throws {
        connectCallCount += 1
        var failed = RadioWorkspaceState.disconnected
        failed.connection = .failed(
            message: "The TH-D75 is using USB-C for DV Gateway/MMDVM data."
        )
        currentState = failed
        throw connectionError
    }

    func restoreCATFromUSBMMDVM() async throws {
        recoveryCallCount += 1
        if denyBluetoothAuthorization {
            throw AzimuthBluetoothAuthorizationError.denied
        }
        recoveryStarted = true
        if cancelRecovery { throw CancellationError() }
        if blockRecovery {
            do {
                try await Task.sleep(for: .seconds(60))
            } catch is CancellationError {
                recoveryCancellationObserved = true
                if let lateCancellationFailure {
                    automaticCATRecoveryAvailable = false
                    bluetoothCATFallbackAvailable = false
                    throw RadioControllerError.operationFailed(lateCancellationFailure)
                }
                throw CancellationError()
            }
        }
        if let recoveryFailure {
            throw RadioControllerError.operationFailed(recoveryFailure)
        }
        currentState = RadioWorkspaceState(
            connection: .connected(device: "Kenwood TH-D75", transport: "USB-C"),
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

    func connectViaBluetoothFromUSBMMDVM() async throws {
        bluetoothFallbackCallCount += 1
        bluetoothFallbackStarted = true
        if blockBluetoothFallback {
            do {
                try await Task.sleep(for: .seconds(60))
            } catch is CancellationError {
                bluetoothFallbackCancellationObserved = true
                throw CancellationError()
            }
        }
        if let bluetoothFallbackFailure {
            throw RadioControllerError.operationFailed(bluetoothFallbackFailure)
        }
        currentState = RadioWorkspaceState(
            connection: .connected(device: "Kenwood TH-D75", transport: "Bluetooth"),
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

    func connectViaUSBFromBluetoothMMDVM() async throws {
        usbFallbackCallCount += 1
        currentState = RadioWorkspaceState(
            connection: .connected(device: "Kenwood TH-D75", transport: "USB-C"),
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

    func routeDVGatewayToUSBCAndReconnectBluetooth(
        confirmedRadioSerialNumber: String?
    ) async throws {
        bluetoothRoutingCallCount += 1
        bluetoothRoutingStarted = true
        confirmedSerialNumbers.append(confirmedRadioSerialNumber)
        if blockRouting {
            do {
                try await Task.sleep(for: .seconds(60))
            } catch is CancellationError {
                bluetoothRoutingCancellationObserved = true
                if serialNumberToConfirm == nil { throw CancellationError() }
            }
        }
        if let serialNumberToConfirm, serialNumberToConfirm != confirmedRadioSerialNumber {
            throw RadioControllerError.gatewayRoutingNeedsConfirmation(
                radioSerialNumber: serialNumberToConfirm
            )
        }
        if let routingFailure {
            throw RadioControllerError.operationFailed(routingFailure)
        }
        currentState = RadioWorkspaceState(
            connection: .connected(device: "Kenwood TH-D75", transport: "Bluetooth"),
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

    func disconnect() async {
        disconnectCallCount += 1
        currentState = .disconnected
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
}
