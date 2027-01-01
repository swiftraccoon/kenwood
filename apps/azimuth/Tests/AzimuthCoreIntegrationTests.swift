// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import Security
import XCTest
@testable import Azimuth

final class AzimuthCoreCatalogTests: XCTestCase {
    func testGeneratedCatalogProjectsAllFourHundredAuthoritativeSettings() async throws {
        let catalog = try await AzimuthCoreCatalogProvider().catalog()

        XCTAssertEqual(catalog.definitions.count, 400)
        XCTAssertFalse(catalog.definitions.contains { $0.id.hasPrefix("preview.") })
        XCTAssertEqual(Set(catalog.definitions.map(\.id)).count, 400)
        XCTAssertNotNil(catalog.definition(id: "radio.Beep"))
        XCTAssertNotNil(catalog.definition(id: "gps.BuiltInGps"))
        XCTAssertNotNil(catalog.definition(id: "aprs.MessageGroup"))
        XCTAssertEqual(catalog.source, .builtIn)
    }

    func testDisruptiveCorePoliciesKeepMenus650And980ReadOnly() async throws {
        let catalog = try await AzimuthCoreCatalogProvider().catalog()
        let disruptiveIDs: Set<String> = [
            "dv.DvGatewayModeDvGateway",
            "radio.UsbFunction",
        ]
        let records = try settingCatalog().filter { $0.writePolicy() == .dedicatedLifecycle }

        XCTAssertEqual(Set(records.map { $0.id() }), disruptiveIDs)
        for record in records {
            let identifier = record.id()
            XCTAssertTrue(record.requiresRestart(), identifier)
            XCTAssertTrue(record.requiresReconnect(), identifier)
            XCTAssertNotNil(record.writeRestriction(), identifier)

            let definition = try XCTUnwrap(catalog.definition(id: identifier))
            XCTAssertTrue(definition.isSpecializedEditor, identifier)
            XCTAssertTrue(definition.requiresRestart, identifier)
            XCTAssertTrue(definition.requiresReconnect, identifier)
            XCTAssertEqual(definition.summary, record.writeRestriction(), identifier)

            let plan = AssistantPlanValidator.validate(
                request: "Change \(definition.title)",
                draft: AssistantPlanDraft(
                    summary: "Change a disruptive setting.",
                    needsClarification: false,
                    changes: [
                        .init(
                            settingID: identifier,
                            proposedValue: "1",
                            rationale: "Requested change"
                        ),
                    ]
                ),
                catalog: catalog,
                currentValues: [identifier: .choice(rawValue: 0)]
            )
            XCTAssertEqual(plan.changes.first?.validation, .specializedEditorRequired, identifier)
            XCTAssertFalse(plan.isFullyValidated, identifier)
        }
    }

    func testSettingsShowAndFindTheMenuNumberFromTheCore() async throws {
        let catalog = try await AzimuthCoreCatalogProvider().catalog()

        XCTAssertEqual(catalog.definition(id: "radio.Beep")?.menuNumberLabel, "Menu 914")
        XCTAssertEqual(
            catalog.definition(id: "radio.UsbAudioOutLevel")?.menuNumberLabel,
            "Menu 91A"
        )
        let withoutMenu = try XCTUnwrap(catalog.definition(id: "radio.PoweronBitmap"))
        XCTAssertNil(withoutMenu.menuNumber)
        XCTAssertNil(withoutMenu.menuNumberLabel)
        for record in try settingCatalog() {
            XCTAssertEqual(
                catalog.definition(id: record.id())?.menuNumber,
                record.menuNumber(),
                record.id()
            )
        }
        XCTAssertTrue(
            catalog.filtered(query: "980", group: nil).contains { $0.id == "radio.UsbFunction" }
        )
    }

    func testGeneratedTextEncodingsMatchAuthoritativeRadioConstraints() async throws {
        let catalog = try await AzimuthCoreCatalogProvider().catalog()
        let ascii = try XCTUnwrap(catalog.definition(id: "radio.PowerOnMessage"))
        let utf8 = try XCTUnwrap(catalog.definition(id: "radio.BluetoothDeviceName"))

        guard case .text(let asciiLength, let asciiEncoding) = ascii.domain,
              case .text(let utf8Length, let utf8Encoding) = utf8.domain else {
            return XCTFail("Expected generated text domains")
        }
        XCTAssertEqual(asciiLength, 16)
        XCTAssertEqual(asciiEncoding, .ascii)
        XCTAssertFalse(ascii.domain.accepts(.text("café")))
        XCTAssertEqual(utf8Length, 19)
        XCTAssertEqual(utf8Encoding, .utf8)
        XCTAssertTrue(utf8.domain.accepts(.text("café")))
    }

    func testAssistantRejectsMemoryMapTextBeforeAcceptAndPreservesWhitespace() async throws {
        let catalog = try await AzimuthCoreCatalogProvider().catalog()
        let id = "radio.PowerOnMessage"
        let invalid = AssistantPlanValidator.validate(
            request: "Set the power-on message",
            draft: AssistantPlanDraft(
                summary: "Set the message.",
                needsClarification: false,
                changes: [
                    .init(settingID: id, proposedValue: "café", rationale: "Requested text"),
                ]
            ),
            catalog: catalog,
            currentValues: [id: .text("HELLO")]
        )
        let exact = AssistantPlanValidator.validate(
            request: "Pad the power-on message",
            draft: AssistantPlanDraft(
                summary: "Pad the message.",
                needsClarification: false,
                changes: [
                    .init(settingID: id, proposedValue: "  CQ  ", rationale: "Exact text"),
                ]
            ),
            catalog: catalog,
            currentValues: [id: .text("HELLO")]
        )

        guard case .invalidValue = invalid.changes.first?.validation else {
            return XCTFail("Non-ASCII memory-map text must fail before review")
        }
        XCTAssertFalse(invalid.isFullyValidated)
        XCTAssertEqual(exact.changes.first?.proposedValue, .text("  CQ  "))
        XCTAssertEqual(exact.changes.first?.proposedValueText, "  CQ  ")
        XCTAssertEqual(exact.changes.first?.validation, .validated)
    }

    func testAllScaledFieldsUseEditableDisplayUnitDomainsWhileBlobStaysSpecialized() async throws {
        let catalog = try await AzimuthCoreCatalogProvider().catalog()
        let records = try settingCatalog()
        let scaledRecords = records.filter { $0.presentation() == .scaledInteger }
        let blobRecords = records.filter { $0.presentation() == .blob }

        XCTAssertEqual(scaledRecords.count, 16)
        for record in scaledRecords {
            let identifier = record.id()
            let definition = try XCTUnwrap(catalog.definition(id: identifier))
            XCTAssertFalse(definition.isSpecializedEditor, identifier)
            guard case .scaledInteger(let scale) = definition.domain else {
                return XCTFail("\(identifier) did not receive a scaled integer domain")
            }
            let transform = record.storageTransform()
            XCTAssertEqual(scale.inputUnit, transform?.inputUnit())
            XCTAssertEqual(scale.numerator, transform?.numerator())
            XCTAssertEqual(scale.denominator, transform?.denominator())
            XCTAssertEqual(
                scale.displayDecimalPlaces,
                transform.map { Int($0.displayDecimalPlaces()) }
            )
        }

        XCTAssertEqual(blobRecords.map { $0.id() }, ["radio.PoweronBitmap"])
        for record in blobRecords {
            XCTAssertEqual(catalog.definition(id: record.id())?.isSpecializedEditor, true, record.id())
        }
    }

    func testScaledCoordinateRoundTripsDisplaySecondsToExactRawStorage() async throws {
        let catalog = try await AzimuthCoreCatalogProvider().catalog()
        let id = "gps.MyPositionList[0].LatitudeSecondEncoded"
        let definition = try XCTUnwrap(catalog.definition(id: id))
        guard case .scaledInteger(let scale) = definition.domain else {
            return XCTFail("Expected an editable scaled coordinate")
        }

        XCTAssertEqual(scale.summary, "0.0–59.9 seconds, precision 0.1 seconds")
        XCTAssertEqual(scale.rawValue(displayText: "30.0"), 5_000)
        XCTAssertEqual(scale.rawValue(displayText: "30 seconds"), 5_000)
        XCTAssertEqual(scale.displayText(rawValue: 5_000), "30.0 seconds")
        XCTAssertNil(scale.rawValue(displayText: "30.01 seconds"))
        XCTAssertNil(scale.rawValue(displayText: "60.0 seconds"))

        // The radio stores seconds as parts of 10,000 of a minute.
        for tenth in 0...599 {
            let displayText = "\(tenth / 10).\(tenth % 10)"
            let raw = Int((Double(tenth) / 600 * 10_000).rounded())
            XCTAssertEqual(scale.rawValue(displayText: displayText), raw, displayText)
            XCTAssertEqual(scale.displayText(rawValue: raw), "\(displayText) seconds")
        }
    }

    func testAssistantConvertsScaledDisplayValueIntoValidatedRawChange() async throws {
        let catalog = try await AzimuthCoreCatalogProvider().catalog()
        let id = "gps.MyPositionList[0].LatitudeSecondEncoded"
        let draft = AssistantPlanDraft(
            summary: "Set the latitude seconds.",
            needsClarification: false,
            changes: [
                .init(
                    settingID: id,
                    proposedValue: "30.0 seconds",
                    rationale: "Use the requested coordinate"
                ),
            ]
        )

        let plan = AssistantPlanValidator.validate(
            request: "Set latitude seconds to 30",
            draft: draft,
            catalog: catalog,
            currentValues: [id: .integer(0)]
        )

        XCTAssertEqual(plan.changes.first?.previousValue, .integer(0))
        XCTAssertEqual(plan.changes.first?.proposedValue, .integer(5_000))
        XCTAssertEqual(plan.changes.first?.validation, .validated)
        XCTAssertTrue(plan.isFullyValidated)
    }

    func testAssistantRejectsScaledValuesOutsideDeclaredDisplayPrecision() async throws {
        let catalog = try await AzimuthCoreCatalogProvider().catalog()
        let id = "gps.MyPositionList[0].LatitudeSecondEncoded"
        let draft = AssistantPlanDraft(
            summary: "Set an over-precise coordinate.",
            needsClarification: false,
            changes: [
                .init(settingID: id, proposedValue: "30.01", rationale: "Coordinate"),
            ]
        )

        let plan = AssistantPlanValidator.validate(
            request: "Set latitude seconds",
            draft: draft,
            catalog: catalog,
            currentValues: [id: .integer(0)]
        )

        guard case .invalidValue = plan.changes.first?.validation else {
            return XCTFail("Over-precise display values must not produce a raw write")
        }
        XCTAssertNil(plan.changes.first?.proposedValue)
        XCTAssertFalse(plan.isFullyValidated)
    }
}

#if os(macOS)
final class AzimuthBluetoothHelperPackagingTests: XCTestCase {
    func testBundledRecoveryHelperHasOnlySandboxInheritanceEntitlements() async throws {
        let helper = try XCTUnwrap(
            Bundle.main.url(forAuxiliaryExecutable: "AzimuthBluetoothHelper")
        )
        let entitlements = try signedEntitlements(for: helper)

        XCTAssertEqual(
            Set(entitlements.keys),
            ["com.apple.security.app-sandbox", "com.apple.security.inherit"]
        )
        XCTAssertEqual(entitlements["com.apple.security.app-sandbox"] as? Bool, true)
        XCTAssertEqual(entitlements["com.apple.security.inherit"] as? Bool, true)

        let host = try XCTUnwrap(Bundle.main.executableURL)
        let hostEntitlements = try signedEntitlements(for: host)
        XCTAssertEqual(hostEntitlements["com.apple.security.app-sandbox"] as? Bool, true)
        XCTAssertNotEqual(hostEntitlements["com.apple.security.inherit"] as? Bool, true)
    }

    func testBundledRecoveryHelperLaunchesInsideAppSandbox() async throws {
        try await validateBluetoothRecoveryHelper()
    }

    private func signedEntitlements(for executable: URL) throws -> [String: Any] {
        var staticCode: SecStaticCode?
        XCTAssertEqual(
            SecStaticCodeCreateWithPath(executable as CFURL, [], &staticCode),
            errSecSuccess
        )
        let code = try XCTUnwrap(staticCode)
        XCTAssertEqual(
            SecStaticCodeCheckValidity(code, SecCSFlags(rawValue: kSecCSStrictValidate), nil),
            errSecSuccess
        )
        var information: CFDictionary?
        XCTAssertEqual(
            SecCodeCopySigningInformation(
                code, SecCSFlags(rawValue: kSecCSSigningInformation), &information
            ),
            errSecSuccess
        )
        let signing = try XCTUnwrap(information as? [String: Any])
        return try XCTUnwrap(signing[kSecCodeInfoEntitlementsDict as String] as? [String: Any])
    }
}
#endif

@MainActor
final class AzimuthLiveRadioControllerTests: XCTestCase {
    func testRepeaterPlacementUsesFileOrderAndSkipsExistingMemories() throws {
        let book = IntegrationTestMemoryBook(noHandle: .init())
        let snapshot = try RadioMemorySnapshot(book: book)
        let csv = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: csv) }
        try Data("FM rows".utf8).write(to: csv)
        let source = try RadioRepeaterImport(url: csv, snapshot: snapshot)
        XCTAssertEqual(try source.destinations(for: [9, 3], startingAt: 0), [3: 0, 9: 2])
        XCTAssertEqual(try source.destinations(for: [9, 3], startingAt: 1), [3: 2, 9: 3])
        XCTAssertThrowsError(try source.destinations(for: [9, 3], startingAt: 999))
        XCTAssertEqual(source.differences.first?.choices, [.skip, .input, .tone, .both])
        let _ = try source.reviewImport([9, 3], startingAt: 0)
        let _ = try source.reviewCorrections([1: .input, 2: .skip])
        XCTAssertEqual(book.source.assigned, [
            DirectoryPlacement(line: 3, number: 0), DirectoryPlacement(line: 9, number: 2)
        ])
        XCTAssertEqual(book.source.correctionsSent, [DirectoryCorrection(number: 1, fields: .input)])
        try Data([0xFF, 0xC0]).write(to: csv)
        XCTAssertThrowsError(try RadioRepeaterImport(url: csv, snapshot: snapshot))
    }

    func testTuningGuidanceUsesBandAndExclusiveUpperBounds() {
        let vhf = RadioVFOPoint(band: .b, frequencyHz: 145_100_000).tuningHint
        XCTAssertTrue(vhf.contains("FM RX 5, 10 or 20 kHz"))
        XCTAssertTrue(vhf.contains("DV RX 5 or 10 kHz"))
        XCTAssertTrue(RadioVFOPoint(band: .b, frequencyHz: 174_000_000).tuningHint.contains("25 or 50"))
        XCTAssertFalse(RadioVFOPoint(band: .b, frequencyHz: 216_000_000).tuningHint.contains("25 or 50"))
        XCTAssertTrue(RadioVFOPoint(band: .b, frequencyHz: 180_750_000).tuningHint.contains("50 kHz"))
        XCTAssertTrue(RadioVFOPoint(band: .a, frequencyHz: 445_012_500).tuningHint.contains("12.5"))
        XCTAssertFalse(RadioVFOPoint(band: .b, frequencyHz: 445_012_500).tuningHint.contains("12.5"))
        XCTAssertTrue(RadioVFOPoint(band: .a, frequencyHz: 223_900_000).tuningHint.contains("20 kHz"))
        XCTAssertFalse(RadioVFOPoint(band: .a, frequencyHz: 223_920_000).tuningHint.contains("20 kHz"))
        XCTAssertFalse(RadioVFOPoint(band: .b, frequencyHz: 223_900_000).tuningHint.contains("20 kHz"))
        XCTAssertTrue(RadioVFOPoint(band: .b, frequencyHz: 223_060_000).needsUSB223)
        XCTAssertFalse(RadioVFOPoint(band: .b, frequencyHz: 223_060_001).needsUSB223)
        XCTAssertFalse(RadioVFOPoint(band: .a, frequencyHz: 223_000_000).needsUSB223)
        XCTAssertEqual(RadioVFORequest.tuneUSB223(mhz: "223.04").coreAction, .tuneUsb223(mhz: "223.04"))
        XCTAssertEqual(RadioVFORequest.restoreUSB223.coreAction, .restoreUsb223)
    }

    func testMemoryBatchPreservesMovesLabelsAndSelectedFields() throws {
        let book = IntegrationTestMemoryBook(noHandle: .init())
        let snapshot = try RadioMemorySnapshot(book: book)
        XCTAssertThrowsError(try snapshot.batch(.move, slots: [1], destinations: [1: "1000"]))
        XCTAssertThrowsError(try snapshot.batch(.duplicates, slots: [1], keeper: 2))
        XCTAssertThrowsError(try snapshot.batch(.edit, slots: [1, 2]))
        XCTAssertNil(book.lastBatch)
        let swap = try snapshot.batch(.move, slots: [16, 1], destinations: [1: "16", 16: "1"])
        XCTAssertEqual(swap.snapshotID, snapshot.id)
        XCTAssertEqual(book.lastBatch, .move(moves: [
            MemoryMove(source: 1, destination: 16), MemoryMove(source: 16, destination: 1)
        ]))
        _ = try snapshot.batch(.duplicates, slots: [16, 12, 5], keeper: 12)
        XCTAssertEqual(book.lastBatch, .resolveDuplicates(keep: 12, remove: [5, 16]))
        _ = try snapshot.batch(.rename, slots: [], labels: [0: "Local", 1: "Hills"])
        XCTAssertEqual(book.lastBatch, .renameGroups(labels: [GroupLabel(group: 1, name: "Hills")]))
        var setting = try XCTUnwrap(snapshot.channels.first?.settings.first)
        setting.value = 1
        _ = try snapshot.batch(.edit, slots: [1], settings: [setting])
        var expected = IntegrationTestMemoryBook.row
        expected.selections = [MemorySelection(field: .mode, value: 1)]
        XCTAssertEqual(book.lastBatch, .edit(entries: [expected]))
    }

    func testReconnectLoadsJournalAndRejectsAnEarlierReview() async throws {
        let core = IntegrationTestCore()
        core.addTuningChange()
        let controller = try makeController(transport: IntegrationTestTransport(), core: core)
        try await controller.connect()
        let stale = try XCTUnwrap(controller.currentState.pendingChanges.first)
        XCTAssertEqual(stale.pages, [7])
        XCTAssertTrue(stale.ready)
        XCTAssertTrue(stale.label.contains("223.060000"))
        await controller.disconnect()
        try await controller.connect()
        do {
            _ = try await controller.resolve(stale, decision: .restore)
            XCTFail("The previous connection's reviewed ticket must expire")
        } catch {
            XCTAssertEqual(try core.pendingChanges().count, 1)
        }
        let current = try XCTUnwrap(controller.currentState.pendingChanges.first)
        _ = try await controller.resolve(current, decision: .keep)
        XCTAssertTrue(controller.currentState.pendingChanges.isEmpty)
        XCTAssertEqual(core.decisions, [.keep])
        await controller.disconnect()
    }

    func testSavedModeRecoveryRequiresUSBAndAReviewedTicket() async throws {
        let core = IntegrationTestCore()
        core.addTuningChange()
        let bluetooth = try makeController(transport: IntegrationTestTransport(connectionKind: .bluetooth), core: core)
        try await bluetooth.connect()
        let pending = try XCTUnwrap(bluetooth.currentState.pendingChanges.first)
        do {
            _ = try await bluetooth.resolve(pending, decision: .restore)
            XCTFail("Saved-mode recovery needs the USB programming connection")
        } catch {
            XCTAssertTrue(core.decisions.isEmpty)
        }
        await bluetooth.disconnect()

        let usb = try makeController(transport: IntegrationTestTransport(connectionKind: .usb), core: core)
        try await usb.connect()
        let reviewed = try XCTUnwrap(usb.currentState.pendingChanges.first)
        _ = try await usb.resolve(reviewed, decision: .restore)
        XCTAssertEqual(core.decisions, [.restore])
        XCTAssertNil(usb.currentState.vfo)
        XCTAssertTrue(usb.currentState.pendingChanges.isEmpty)
        await usb.disconnect()
    }

    func testDashboardUsesGateForSignalAndKeepsUnavailableValuesDistinct() {
        var value = DashboardBand(
            frequencyHz: nil, mode: nil, squelch: nil, busy: nil, meter: "S5"
        )
        XCTAssertEqual(RadioDashboardBand(value).gate, .unknown)
        XCTAssertNil(RadioDashboardBand(value).gate.signal)
        XCTAssertEqual(RadioDashboardBand(value).frequency, "Unavailable")
        value.frequencyHz = 445_012_500
        value.busy = false
        XCTAssertEqual(RadioDashboardBand(value).gate.signal, "S0")
        XCTAssertEqual(RadioDashboardBand(value).frequency, "445.012500 MHz")
        value.busy = true
        XCTAssertEqual(RadioDashboardBand(value).gate.signal, "S5")
        value.meter = nil
        XCTAssertEqual(RadioDashboardBand(value).gate, .open(meter: nil))
        XCTAssertNil(RadioDashboardBand(value).gate.signal)
    }

    func testDashboardRetainsControlUntilRouteChangeFinishesRestoration() async throws {
        let core = IntegrationTestCore()
        let session = IntegrationTestDashboard(noHandle: .init())
        let controller = try AzimuthLiveRadioController(
            transport: IntegrationTestTransport(),
            connectCore: { _ in core },
            makeDashboard: { session },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) }
        )
        try await controller.connect()
        let model = AzimuthSceneModel(
            radioController: controller,
            catalogProvider: PreviewRadioSettingCatalogProvider(),
            assistantPlanner: OnDeviceAssistantPlanner()
        )
        model.startDashboard()
        try await waitUntil { core.dashboardIsRunning && model.dashboardPhase == .monitoring }
        XCTAssertEqual(model.dashboardReading?.bandA.frequencyHz, 146_900_000)
        XCTAssertEqual(model.dashboardReading?.bandB.gate.signal, "S7")
        XCTAssertEqual(model.dashboardReading?.selected, .b)
        XCTAssertEqual(model.dashboardReading?.gpsOutput, true)
        XCTAssertEqual(model.dashboardReading?.gpsReports, 5)
        XCTAssertEqual(model.radioTrack.candidate?.longitude, -71.0589)
        XCTAssertNil(model.dashboardReading?.battery)
        XCTAssertEqual(model.dashboardReading?.missedNotifications, 2)
        XCTAssertEqual(model.dashboardReading?.maxLatencyUS, 450)
        XCTAssertFalse(session.stopRequested)
        XCTAssertFalse(model.canOperateRadioTools)
        do {
            try await controller.performVFO(.read)
            XCTFail("Dashboard released the CAT link before stopping")
        } catch {
            XCTAssertTrue(core.vfoActions.isEmpty)
        }
        model.route = .settings
        XCTAssertEqual(model.dashboardPhase, .restoring)
        XCTAssertTrue(model.isRadioOperationInFlight)
        try await waitUntil { session.stopRequested }
        core.completeDashboard()
        try await waitUntil { model.dashboardPhase == .inactive }
        XCTAssertNil(model.operationError)
        XCTAssertNil(model.dashboardReading)
        XCTAssertEqual(model.radioTrack.history.last?.latitude, 42.3601)
        model.clearRadioTrack()
        XCTAssertNil(model.radioTrack.candidate)
        XCTAssertTrue(model.radioTrack.history.isEmpty)
        try await controller.performVFO(.read)
        XCTAssertEqual(core.vfoActions, [.read])
        await controller.disconnect()
    }

    func testDashboardBackgroundWaitsForRestorationBeforeClosingTransport() async throws {
        let core = IntegrationTestCore()
        let controller = try makeController(transport: IntegrationTestTransport(), core: core)
        try await controller.connect()
        let model = AzimuthSceneModel(
            radioController: controller,
            catalogProvider: PreviewRadioSettingCatalogProvider(),
            assistantPlanner: OnDeviceAssistantPlanner()
        )
        model.startDashboard()
        try await waitUntil { core.dashboardIsRunning }
        let background = model.handleScenePhaseBackground()
        try await waitUntil { model.dashboardPhase == .restoring }
        XCTAssertEqual(core.closeCallCount, 0)
        core.completeDashboard()
        await background.value
        XCTAssertEqual(core.closeCallCount, 1)
        XCTAssertEqual(model.dashboardPhase, .inactive)
        XCTAssertEqual(model.radioState.connection, .disconnected)
    }

    func testDashboardRestorationFailureIsVisibleEvenAfterStop() async throws {
        let core = IntegrationTestCore()
        let controller = try makeController(transport: IntegrationTestTransport(), core: core)
        try await controller.connect()
        let model = AzimuthSceneModel(
            radioController: controller,
            catalogProvider: PreviewRadioSettingCatalogProvider(),
            assistantPlanner: OnDeviceAssistantPlanner()
        )
        model.startDashboard()
        try await waitUntil { core.dashboardIsRunning }
        model.stopDashboard()
        core.completeDashboard(error: AutomationError.AutomationRestoration(
            operation: "the dashboard", completed: false, detail: "the radio gave no answer"
        ))
        try await waitUntil { model.dashboardPhase == .inactive }
        XCTAssertFalse(model.radioState.connection.isConnected)
        XCTAssertEqual(
            model.operationError,
            "After the dashboard, Azimuth could not check the radio: the radio gave no answer. The connection has ended. Connect again."
        )
        XCTAssertEqual(core.closeCallCount, 1)
    }

    func testMemoryReadRetiresSettingsAndRejectsReviewAfterReread() async throws {
        let core = IntegrationTestCore()
        let controller = try makeController(transport: IntegrationTestTransport(), core: core)
        try await controller.connect()
        try await controller.refreshSettings()
        try await controller.performVFO(.read)
        try await controller.programMemories(nil)
        let state = controller.currentState
        XCTAssertNil(state.vfo)
        XCTAssertFalse(state.capabilities.settingWrite.isAvailable)
        XCTAssertTrue(state.settingValues.isEmpty)
        let snapshot = try XCTUnwrap(state.memories)
        XCTAssertEqual(snapshot.channels.map(\.id), [1])
        XCTAssertFalse(snapshot.vacant.contains(1))
        let review = try snapshot.delete(1)
        XCTAssertEqual(review.changes.first?.action, "Delete")
        XCTAssertEqual(review.writeCount, 3)
        XCTAssertEqual(core.memoryCallCount, 1)
        try await controller.programMemories(nil)
        do {
            try await controller.programMemories(review)
            XCTFail("The old review must expire when a new snapshot arrives")
        } catch RadioControllerError.capabilityUnavailable {}
        XCTAssertEqual(core.memoryCallCount, 2)
        let refreshed = try XCTUnwrap(controller.currentState.memories)
        try await controller.programMemories(refreshed.delete(1))
        XCTAssertEqual(core.memoryCallCount, 3)
        await controller.disconnect()
        XCTAssertNil(controller.currentState.memories)
    }

    func testVFORequiresReadAndRetiresSettingsBeforeTune() async throws {
        let transport = IntegrationTestTransport(connectionKind: .bluetooth)
        XCTAssertEqual(AzimuthCoreByteTransport(radioTransport: transport).connection(), .bluetooth)
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()
        do {
            try await controller.performVFO(.tune(band: .b, mhz: "145.245"))
            XCTFail("Tuning needs a reading on this connection")
        } catch RadioControllerError.capabilityUnavailable {}
        XCTAssertTrue(core.vfoActions.isEmpty)

        try await controller.performVFO(.read)
        XCTAssertEqual(controller.currentState.vfo?.selected.frequencyHz, 145_240_000)
        XCTAssertEqual(controller.currentState.vfo?.battery, "Full")
        XCTAssertEqual(controller.currentState.vfo?.missedNotifications, 4)
        XCTAssertEqual(controller.currentState.vfo?.lastLatencyUS, 100)
        XCTAssertEqual(controller.currentState.vfo?.maxLatencyUS, 250)
        XCTAssertTrue(controller.currentState.capabilities.settingWrite.isAvailable)
        do {
            try await controller.performVFO(.tune(band: .a, mhz: "146.905"))
            XCTFail("The selected band changed")
        } catch RadioControllerError.capabilityUnavailable {}
        try await controller.performVFO(.tune(band: .b, mhz: "145.245"))
        let tuned = try XCTUnwrap(controller.currentState.vfo)
        XCTAssertEqual(tuned.selected.label, "B · 145.245000 MHz")
        XCTAssertEqual(tuned.restore?.frequencyHz, 145_240_000)
        XCTAssertEqual(tuned.exchanges, 73)
        XCTAssertEqual(tuned.timeouts, 1)
        XCTAssertFalse(controller.currentState.capabilities.settingWrite.isAvailable)
        XCTAssertTrue(controller.currentState.settingValues.isEmpty)
        try await controller.performVFO(.restore)
        XCTAssertEqual(controller.currentState.vfo?.selected.frequencyHz, 145_240_000)
        XCTAssertNil(controller.currentState.vfo?.restore)
        XCTAssertEqual(core.vfoActions, [.read, .tune(band: .b, mhz: "145.245"), .restore])
        XCTAssertEqual(core.settingReadCallCount, 1)
        await controller.disconnect()
        XCTAssertNil(controller.currentState.vfo)
    }

    func testVFOLosesConnectionWhenAutomationCannotResume() async throws {
        let transport = IntegrationTestTransport()
        XCTAssertEqual(AzimuthCoreByteTransport(radioTransport: transport).connection(), .usb)
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.performVFO(.read)
        core.fail(.vfo, with: AutomationError.AutomationRestoration(
            operation: "the VFO request", completed: false, detail: "lost"
        ))
        do {
            try await controller.performVFO(.tune(band: .b, mhz: "145.245"))
            XCTFail("Lost automation must close the connection")
        } catch RadioControllerError.operationFailed(let message) {
            XCTAssertEqual(
                message,
                "After the VFO request, Azimuth could not check the radio: lost. The connection has ended. Connect again."
            )
        }
        XCTAssertFalse(controller.currentState.connection.isConnected)
        XCTAssertNil(controller.currentState.vfo)
        XCTAssertEqual(core.closeCallCount, 1)
    }

    func testConnectDoesNotReadSettingsOrEnableWritesWithoutLiveSnapshot() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)

        try await controller.connect()

        XCTAssertEqual(core.settingReadCallCount, 0)
        XCTAssertTrue(controller.currentState.settingValues.isEmpty)
        XCTAssertTrue(controller.currentState.capabilities.settingRead.isAvailable)
        XCTAssertFalse(controller.currentState.capabilities.settingWrite.isAvailable)
        XCTAssertEqual(
            controller.currentState.capabilities.settingWrite,
            .unavailable(reason: "Read the settings of the radio before you change one.")
        )
        await controller.disconnect()
    }

    func testExplicitSettingsRefreshReadsOnceAndEnablesWrites() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        XCTAssertEqual(core.settingReadCallCount, 0)

        try await controller.refreshSettings()

        XCTAssertEqual(core.settingReadCallCount, 1)
        XCTAssertEqual(controller.currentState.settingValues["radio.Beep"], .boolean(true))
        XCTAssertTrue(controller.currentState.capabilities.settingRead.isAvailable)
        XCTAssertTrue(controller.currentState.capabilities.settingWrite.isAvailable)
        await controller.disconnect()
    }

    func testExplicitSettingsRefreshReplacesUSBInputRegistryProof() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        transport.setMacOSUSBDeviceRegistryEntryID(0x2002, onAccess: 2)
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)

        try await controller.connect()
        XCTAssertEqual(
            controller.currentIFDSPUSBInputProof?.macOSUSBDeviceRegistryEntryID,
            0x1001
        )

        try await controller.refreshSettings()

        XCTAssertEqual(core.settingReadCallCount, 1)
        XCTAssertEqual(
            controller.currentIFDSPUSBInputProof,
            try IFDSPUSBInputProof(
                catSerialNumber: "SYN00001",
                macOSUSBDeviceRegistryEntryID: 0x2002
            )
        )
        await controller.disconnect()
    }

    func testApprovedListExecutesAsOneCoreBatchAndPublishesVerifiedValues() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()

        XCTAssertEqual(controller.currentState.telemetry.firmware, "1.03.TST")
        XCTAssertEqual(controller.currentState.telemetry.operatingMode, "Remote control")
        XCTAssertEqual(controller.currentRadioSerialNumber, "SYN00001")

        let report = try await controller.applySettings(
            [
                ValidatedRadioSettingChange(
                    settingID: "radio.Beep",
                    previousValue: .boolean(true),
                    targetValue: .boolean(false)
                ),
            ],
            progress: { _ in }
        )

        XCTAssertEqual(core.applyCallCount, 1)
        XCTAssertTrue(report.succeeded)
        XCTAssertEqual(controller.currentState.settingValues["radio.Beep"], .boolean(false))
        await controller.disconnect()
        XCTAssertNil(controller.currentRadioSerialNumber)
    }

    func testKeyAlwaysUsesFreshestLeaseAfterContinuousCapture() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await Task.sleep(nanoseconds: 380_000_000)

        try await controller.press(.menu)

        XCTAssertEqual(core.guardedTapCallCount, 1)
        XCTAssertEqual(core.lastGuardedLease, core.lastLeasePresentedToTap)
        await controller.disconnect()
    }

    func testDispatchedKeyRevokesReviewedAPRSSettingsAuthority() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()

        try await controller.press(.menu)

        XCTAssertTrue(controller.currentState.settingValues.isEmpty)
        XCTAssertFalse(controller.currentState.capabilities.settingWrite.isAvailable)
        do {
            try await controller.startAPRS(.receiveOnly)
            XCTFail("A dispatched front-panel key must revoke APRS settings authority")
        } catch let error as RadioControllerError {
            guard case .capabilityUnavailable(let reason) = error else {
                return XCTFail("Expected a refresh requirement, got \(error)")
            }
            XCTAssertTrue(reason.contains("Refresh"))
        }
        XCTAssertEqual(core.startAprsCallCount, 0)
        await controller.disconnect()
    }

    func testBluetoothRadioThatTakesCommandsConnectsAndPublishesItsTransport() async throws {
        let transport = IntegrationTestTransport(connectionKind: .bluetooth)
        let core = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(core: core)
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) }
        )

        try await controller.connect()

        XCTAssertEqual(transport.openCallCount, 1)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertEqual(
            controller.currentState.connection,
            .connected(device: "Kenwood TH-D75", transport: "Bluetooth")
        )
        await controller.disconnect()
    }

    func testConnectingToAnotherFirmwareNamesBothVersions() async throws {
        let transport = IntegrationTestTransport()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { _ in
                throw AutomationError.UnsupportedFirmware(
                    firmware: UnsupportedFirmware(actual: "1.03", required: "1.03.AZM")
                )
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) }
        )

        do {
            try await controller.connect()
            XCTFail("Azimuth does not work with this firmware")
        } catch {
            XCTAssertEqual(
                error.localizedDescription,
                "This radio has firmware 1.03, and Azimuth works only with 1.03.AZM. Connect a radio with firmware 1.03.AZM."
            )
        }

        XCTAssertFalse(controller.currentState.connection.isConnected)
        XCTAssertEqual(transport.closeCallCount, 1)
    }

    func testConnectionRejectsAutomationCoreWithoutCATSerialIdentity() async throws {
        let transport = IntegrationTestTransport(connectionKind: .bluetooth)
        let core = IntegrationTestCore(radioSerialNumber: "")
        let connector = IntegrationTestCoreConnector(core: core)
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) }
        )

        do {
            try await controller.connect()
            XCTFail("A connected core without its qualified CAT AE identity must be rejected")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected an identity failure, got \(error)")
            }
            XCTAssertTrue(detail.contains("The radio gave no serial number"), detail)
        }

        XCTAssertEqual(connector.callCount, 1)
        XCTAssertEqual(core.closeCallCount, 1)
        XCTAssertNil(controller.currentRadioSerialNumber)
        XCTAssertFalse(controller.automaticIFDSPDVGatewayRecoveryAvailable)
        await controller.disconnect()
    }

    func testIFDSPBluetoothStartOffersRecoveryWithoutClosingAuthenticatedCAT() async throws {
        let transport = IntegrationIFDSPGatewayRecoveryTransport(
            ifDSPUSBSerialNumber: nil
        )
        let bluetoothCore = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(core: bluetoothCore)
        let answers = IntegrationTestRadioAnswers([.commands])
        let mutationFactoryCalls = IntegrationTestCallCounter()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            disableDVGatewayOverConnectedCAT: { _, _ in
                mutationFactoryCalls.record()
                throw DvGatewayCatDisableError.ControllerUnavailable(
                    detail: "unexpected test factory invocation"
                )
            },
            automaticCATRecoveryAvailable: true
        )
        try await controller.connect()

        do {
            try await controller.prepareIFDSPMode()
            XCTFail("USB MMDVM must offer the explicit Menu 650 recovery")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .ifDspDVGatewayRecoveryRequired)
        }

        XCTAssertEqual(mutationFactoryCalls.callCount, 0)
        XCTAssertEqual(bluetoothCore.closeCallCount, 0)
        XCTAssertEqual(bluetoothCore.screenCaptureCallCount, 1)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertEqual(answers.forms, [.everything])
        XCTAssertEqual(transport.usbSelectionCount, 0)
        XCTAssertNil(transport.lastReconnectSerialNumber)
        XCTAssertEqual(transport.device.connectionKind, .bluetooth)
        XCTAssertTrue(controller.currentState.connection.isConnected)
        XCTAssertEqual(controller.currentRadioSerialNumber, "SYN00001")
        XCTAssertNil(controller.currentIFDSPUSBInputProof)
        XCTAssertTrue(transport.retainedIFDSPHandoff)
        XCTAssertTrue(controller.automaticIFDSPDVGatewayRecoveryAvailable)
        await controller.disconnect()
    }

    func testCancelledIFDSPConsentOfferClearsRetainedUSBAndKeepsBluetoothCoreOpen() async throws {
        let transport = IntegrationIFDSPGatewayRecoveryTransport()
        transport.blockNextIFDSPRetainCall()
        let core = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(core: core)
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            automaticCATRecoveryAvailable: true
        )
        try await controller.connect()

        let prepareTask = Task { try await controller.prepareIFDSPMode() }
        try await waitUntil { transport.hasBlockedIFDSPRetain }
        prepareTask.cancel()
        transport.releaseBlockedIFDSPRetainCall()

        do {
            _ = try await prepareTask.value
            XCTFail("Cancelled consent preparation unexpectedly completed")
        } catch is CancellationError {}

        XCTAssertFalse(transport.retainedIFDSPHandoff)
        XCTAssertEqual(core.closeCallCount, 0)
        XCTAssertTrue(controller.currentState.connection.isConnected)
        XCTAssertEqual(controller.currentRadioSerialNumber, "SYN00001")
        await controller.disconnect()
    }

    func testCancelledApprovedIFDSPRecoveryClearsRetainedUSBAndKeepsBluetoothCoreOpen() async throws {
        let transport = IntegrationIFDSPGatewayRecoveryTransport()
        transport.blockNextIFDSPRetainCall()
        let core = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(core: core)
        let factoryCalls = IntegrationTestCallCounter()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            disableDVGatewayOverConnectedCAT: { _, _ in
                factoryCalls.record()
                throw DvGatewayCatDisableError.ControllerUnavailable(
                    detail: "unexpected operation construction"
                )
            },
            automaticCATRecoveryAvailable: true
        )
        try await controller.connect()

        let recoveryTask = Task {
            try await controller.disableDVGatewayAndReconnectForIFDSP()
        }
        try await waitUntil { transport.hasBlockedIFDSPRetain }
        recoveryTask.cancel()
        transport.releaseBlockedIFDSPRetainCall()

        do {
            try await recoveryTask.value
            XCTFail("Cancelled approved recovery unexpectedly completed")
        } catch is CancellationError {}

        XCTAssertEqual(factoryCalls.callCount, 0)
        XCTAssertFalse(transport.retainedIFDSPHandoff)
        XCTAssertEqual(core.closeCallCount, 0)
        XCTAssertTrue(controller.currentState.connection.isConnected)
        XCTAssertEqual(controller.currentRadioSerialNumber, "SYN00001")
        await controller.disconnect()
    }

    func testApprovedIFDSPGatewayRecoveryAcceptsNilUSBDescriptorAndEndsOnSameRadioUSB() async throws {
        let transport = IntegrationIFDSPGatewayRecoveryTransport(
            ifDSPUSBSerialNumber: nil
        )
        let bluetoothCore = IntegrationTestCore()
        let usbCore = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(cores: [bluetoothCore, usbCore])
        let answers = IntegrationTestRadioAnswers([.commands, .commands])
        let disable = IntegrationTestCatDisableOperation {
            return DvGatewayCatDisableResult(
                outcome: .changedRadioRebooting,
                radioSerialNumber: "SYN00001"
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            disableDVGatewayOverConnectedCAT: {
                transport,
                expectedRadioSerialNumber in
                disable.operation(
                    core: transport,
                    expectedRadioSerialNumber: expectedRadioSerialNumber
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .seconds(30)
        )
        try await controller.connect()

        XCTAssertTrue(controller.automaticIFDSPDVGatewayRecoveryAvailable)
        XCTAssertEqual(controller.currentRadioSerialNumber, "SYN00001")
        XCTAssertEqual(disable.callCount, 0)

        do {
            _ = try await controller.prepareIFDSPMode()
            XCTFail("Bluetooth IF-DSP start must request explicit MCP consent")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .ifDspDVGatewayRecoveryRequired)
        }

        XCTAssertEqual(bluetoothCore.closeCallCount, 0)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertEqual(answers.forms, [.everything])
        XCTAssertEqual(transport.usbSelectionCount, 0)

        let recoveryTask = Task {
            try await controller.disableDVGatewayAndReconnectForIFDSP()
        }
        defer { recoveryTask.cancel() }
        try await waitUntil { transport.usbSelectionCount == 1 }
        try await recoveryTask.value

        XCTAssertEqual(disable.callCount, 1)
        XCTAssertEqual(disable.lastExpectedRadioSerialNumber, "SYN00001")
        XCTAssertEqual(transport.usbAvailabilityCheckCount, 2)
        XCTAssertEqual(transport.usbSelectionCount, 1)
        XCTAssertNil(transport.lastReconnectSerialNumber)
        XCTAssertEqual(bluetoothCore.closeCallCount, 1)
        XCTAssertEqual(connector.callCount, 2)
        XCTAssertEqual(answers.forms, [.everything, .onlyTheModel])
        XCTAssertEqual(
            controller.currentState.connection,
            .connected(device: "Kenwood TH-D75", transport: "USB-C")
        )
        XCTAssertEqual(transport.device.connectionKind, .usb)
        XCTAssertEqual(controller.currentRadioSerialNumber, "SYN00001")
        XCTAssertEqual(
            controller.currentIFDSPUSBInputProof,
            try IFDSPUSBInputProof(
                catSerialNumber: "SYN00001",
                macOSUSBDeviceRegistryEntryID: 0x2002
            )
        )
        XCTAssertEqual(usbCore.prepareIfDspCallCount, 0)
        XCTAssertFalse(transport.retainedIFDSPHandoff)
        await controller.disconnect()
    }

    func testIFDSPGatewayRecoveryWithoutSoleUSBDoesNotCloseCoreOrStartMutation() async throws {
        let transport = IntegrationIFDSPGatewayRecoveryTransport(
            soleUSBAvailable: false
        )
        let core = IntegrationTestCore(dvGatewayModeRawValue: 1)
        let connector = IntegrationTestCoreConnector(core: core)
        let disable = IntegrationTestCatDisableOperation {
            XCTFail("Menu 650 operation must not run without a sole USB endpoint")
            return DvGatewayCatDisableResult(
                outcome: .changedRadioRebooting,
                radioSerialNumber: "SYN00001"
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            disableDVGatewayOverConnectedCAT: {
                transport,
                expectedRadioSerialNumber in
                disable.operation(
                    core: transport,
                    expectedRadioSerialNumber: expectedRadioSerialNumber
                )
            },
            automaticCATRecoveryAvailable: true
        )
        try await controller.connect()

        do {
            try await controller.disableDVGatewayAndReconnectForIFDSP()
            XCTFail("A missing sole USB endpoint must stop before mutation")
        } catch let error as RadioControllerError {
            guard case .capabilityUnavailable(let detail) = error else {
                return XCTFail("Expected USB capability failure, got \(error)")
            }
            XCTAssertTrue(detail.contains("exactly one TH-D75 there"), detail)
            XCTAssertTrue(detail.contains("No setting was changed"), detail)
        }

        XCTAssertEqual(disable.callCount, 0)
        XCTAssertNil(disable.lastExpectedRadioSerialNumber)
        XCTAssertEqual(core.closeCallCount, 0)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertTrue(controller.currentState.connection.isConnected)
        XCTAssertEqual(controller.currentRadioSerialNumber, "SYN00001")
        await controller.disconnect()
    }

    func testIFDSPGatewayRecoveryReleasesRetainedUSBWhenAnotherOperationIsExclusive() async throws {
        let transport = IntegrationIFDSPGatewayRecoveryTransport()
        let core = IntegrationTestCore()
        core.hold(.settingRead)
        let connector = IntegrationTestCoreConnector(core: core)
        let disable = IntegrationTestCatDisableOperation {
            XCTFail("An overlapping operation must stop before the actor command runs")
            return DvGatewayCatDisableResult(
                outcome: .changedRadioRebooting,
                radioSerialNumber: "SYN00001"
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            disableDVGatewayOverConnectedCAT: {
                core,
                expectedRadioSerialNumber in
                disable.operation(
                    core: core,
                    expectedRadioSerialNumber: expectedRadioSerialNumber
                )
            },
            automaticCATRecoveryAvailable: true
        )
        try await controller.connect()

        let refreshTask = Task { try await controller.refreshSettings() }
        try await waitUntil { core.isHolding(.settingRead) }

        do {
            try await controller.disableDVGatewayAndReconnectForIFDSP()
            XCTFail("An overlapping settings read must retain exclusive ownership")
        } catch let error as RadioControllerError {
            guard case .capabilityUnavailable(let detail) = error else {
                return XCTFail("Expected overlapping-operation refusal, got \(error)")
            }
            XCTAssertEqual(
                detail,
                "Azimuth is busy with reading the settings. Wait until this has ended, then try again."
            )
        }

        XCTAssertEqual(transport.usbAvailabilityCheckCount, 1)
        XCTAssertFalse(transport.retainedIFDSPHandoff)
        XCTAssertEqual(disable.callCount, 0)
        XCTAssertEqual(core.closeCallCount, 0)
        XCTAssertTrue(controller.currentState.connection.isConnected)
        XCTAssertEqual(controller.currentRadioSerialNumber, "SYN00001")

        core.letGo(.settingRead)
        try await refreshTask.value
        await controller.disconnect()
    }

    func testIFDSPGatewayRecoveryRejectsWrongUSBCATAfterMutation() async throws {
        let transport = IntegrationIFDSPGatewayRecoveryTransport(
            ifDSPUSBSerialNumber: nil
        )
        let bluetoothCore = IntegrationTestCore(radioSerialNumber: "SYN00001")
        let wrongUSBcore = IntegrationTestCore(radioSerialNumber: "SYN00002")
        let connector = IntegrationTestCoreConnector(
            cores: [bluetoothCore, wrongUSBcore]
        )
        let answers = IntegrationTestRadioAnswers([.commands, .commands])
        let disable = IntegrationTestCatDisableOperation {
            DvGatewayCatDisableResult(
                outcome: .changedRadioRebooting,
                radioSerialNumber: "SYN00001"
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            disableDVGatewayOverConnectedCAT: {
                transport,
                expectedRadioSerialNumber in
                disable.operation(
                    core: transport,
                    expectedRadioSerialNumber: expectedRadioSerialNumber
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        try await controller.connect()

        do {
            try await controller.disableDVGatewayAndReconnectForIFDSP()
            XCTFail("A different USB CAT AE must be rejected after the approved mutation")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected a same-radio USB failure, got \(error)")
            }
            XCTAssertTrue(detail.contains("Menu 650 (DV Gateway) is now Off"), detail)
            XCTAssertTrue(
                detail.contains("its serial number is SYN00002, not SYN00001"),
                detail
            )
        }

        XCTAssertEqual(transport.usbAvailabilityCheckCount, 1)
        XCTAssertEqual(transport.usbSelectionCount, 1)
        XCTAssertEqual(disable.callCount, 1)
        XCTAssertEqual(disable.lastExpectedRadioSerialNumber, "SYN00001")
        XCTAssertEqual(bluetoothCore.closeCallCount, 1)
        XCTAssertEqual(wrongUSBcore.closeCallCount, 1)
        XCTAssertEqual(connector.callCount, 2)
        XCTAssertEqual(answers.forms, [.everything, .onlyTheModel])
        XCTAssertEqual(transport.device.connectionKind, .usb)
        XCTAssertNil(controller.currentRadioSerialNumber)
        XCTAssertNil(controller.currentIFDSPUSBInputProof)
        XCTAssertFalse(transport.retainedIFDSPHandoff)
        await controller.disconnect()
    }

    func testIFDSPGatewayRecoveryBindsApprovedCATSerialBeforeMutation() async throws {
        let transport = IntegrationIFDSPGatewayRecoveryTransport()
        let core = IntegrationTestCore(dvGatewayModeRawValue: 1)
        let connector = IntegrationTestCoreConnector(core: core)
        let answers = IntegrationTestRadioAnswers([.commands])
        let disable = IntegrationTestCatDisableOperation {
            throw DvGatewayCatDisableError.RadioIdentityMismatch(
                expected: "SYN00001",
                actual: "SYN00002"
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            disableDVGatewayOverConnectedCAT: {
                transport,
                expectedRadioSerialNumber in
                disable.operation(
                    core: transport,
                    expectedRadioSerialNumber: expectedRadioSerialNumber
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        try await controller.connect()
        try await controller.refreshSettings()

        do {
            try await controller.disableDVGatewayAndReconnectForIFDSP()
            XCTFail("A CAT AE mismatch must stop before the Menu 650 mutation gate")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected an identity-qualified operation failure, got \(error)")
            }
            XCTAssertTrue(
                detail.contains("its serial number is SYN00002, not SYN00001"),
                detail
            )
            XCTAssertTrue(detail.contains("No setting was changed"), detail)
        }

        XCTAssertEqual(disable.callCount, 1)
        XCTAssertEqual(disable.lastExpectedRadioSerialNumber, "SYN00001")
        XCTAssertEqual(core.dvGatewayModeRawValueSnapshot, 1)
        XCTAssertEqual(core.closeCallCount, 1)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertNil(transport.lastReconnectSerialNumber)
        XCTAssertNil(controller.currentRadioSerialNumber)
        XCTAssertFalse(transport.retainedIFDSPHandoff)
        await controller.disconnect()
    }

    func testIFDSPGatewayRecoveryRejectsInvalidApprovedSerialBeforeMutation() async throws {
        let transport = IntegrationIFDSPGatewayRecoveryTransport(
            ifDSPUSBSerialNumber: "invalid"
        )
        let core = IntegrationTestCore(
            dvGatewayModeRawValue: 1,
            radioSerialNumber: "invalid"
        )
        let connector = IntegrationTestCoreConnector(core: core)
        let answers = IntegrationTestRadioAnswers([.commands])
        let factoryCalls = IntegrationTestCallCounter()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            disableDVGatewayOverConnectedCAT: {
                _,
                expectedRadioSerialNumber in
                factoryCalls.record()
                throw DvGatewayCatDisableError.InvalidExpectedRadioSerial(
                    detail: "\(expectedRadioSerialNumber) is not an exact CAT AE serial"
                )
            },
            automaticCATRecoveryAvailable: true
        )
        try await controller.connect()
        try await controller.refreshSettings()

        do {
            try await controller.disableDVGatewayAndReconnectForIFDSP()
            XCTFail("An invalid approved serial must stop before operation construction")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected an invalid-identity failure, got \(error)")
            }
            XCTAssertTrue(detail.contains("is not valid"), detail)
            XCTAssertTrue(detail.contains("No setting was changed"), detail)
        }

        XCTAssertEqual(factoryCalls.callCount, 1)
        XCTAssertEqual(core.dvGatewayModeRawValueSnapshot, 1)
        XCTAssertEqual(core.closeCallCount, 0)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertNil(transport.lastReconnectSerialNumber)
        XCTAssertEqual(controller.currentRadioSerialNumber, "invalid")
        XCTAssertTrue(controller.currentState.connection.isConnected)
        XCTAssertFalse(transport.retainedIFDSPHandoff)
        await controller.disconnect()
    }

    func testDisconnectCancelsAndAwaitsActorOwnedCATDisableWithTruthfulLateOutcome() async throws {
        let transport = IntegrationIFDSPGatewayRecoveryTransport()
        let core = IntegrationTestCore(dvGatewayModeRawValue: 1)
        let connector = IntegrationTestCoreConnector(core: core)
        let answers = IntegrationTestRadioAnswers([.commands])
        let disable = IntegrationTestBlockingCatDisableOperation()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            disableDVGatewayOverConnectedCAT: {
                transport,
                expectedRadioSerialNumber in
                disable.operation(
                    core: transport,
                    expectedRadioSerialNumber: expectedRadioSerialNumber
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        try await controller.connect()
        try await controller.refreshSettings()

        let recoveryTask = Task {
            try await controller.disableDVGatewayAndReconnectForIFDSP()
        }
        try await waitUntil { disable.hasStarted }
        XCTAssertNil(controller.currentRadioSerialNumber)
        let disconnectTask = Task { await controller.disconnect() }
        try await waitUntil { disable.cancellationObserved }

        XCTAssertNotEqual(controller.currentState.connection, .disconnected)
        core.setDVGatewayModeRawValue(0)
        disable.complete()
        await disconnectTask.value

        do {
            try await recoveryTask.value
            XCTFail("A completed Menu 650 result must remain visible after disconnect")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected truthful completed outcome, got \(error)")
            }
            XCTAssertTrue(detail.contains("Menu 650 (DV Gateway) is now Off"), detail)
            XCTAssertTrue(detail.contains("You stopped before this was finished"), detail)
        }
        XCTAssertTrue(disable.hasFinished)
        XCTAssertEqual(disable.lastExpectedRadioSerialNumber, "SYN00001")
        XCTAssertEqual(core.closeCallCount, 1)
        XCTAssertEqual(controller.currentState.connection, .disconnected)
    }

    func testBluetoothMMDVMIsTypedWithoutAuthorizingMenu650Recovery() async throws {
        let transport = IntegrationTestTransport(connectionKind: .bluetooth)
        let connector = IntegrationTestCoreConnector(core: IntegrationTestCore())
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.dstarModem) },
            recoverUSBMMDVM: { serialNumber, _ in recovery.operation(serialNumber) },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("Bluetooth MMDVM mode must not enter CAT automation")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .bluetoothMmdvmMode)
        }

        XCTAssertEqual(transport.openCallCount, 1)
        XCTAssertEqual(transport.closeCallCount, 1)
        XCTAssertEqual(connector.callCount, 0)
        XCTAssertFalse(controller.automaticCATRecoveryAvailable)
        XCTAssertFalse(controller.usbCATFallbackAvailable)
        XCTAssertNil(recovery.lastExpectedSerialNumber)

        do {
            try await controller.restoreCATFromUSBMMDVM()
            XCTFail("Bluetooth MMDVM must never authorize the USB Menu 650 recovery path")
        } catch let error as RadioControllerError {
            guard case .capabilityUnavailable(let reason) = error else {
                return XCTFail("Expected unavailable USB recovery, got \(error)")
            }
            XCTAssertTrue(reason.contains("only after the radio's D-STAR modem answered over USB-C"))
        }
        XCTAssertEqual(recovery.callCount, 0)
    }

    func testBluetoothMMDVMOffersAndRunsConsentedExactUSBHandoff() async throws {
        let transport = IntegrationBluetoothMMDVMUSBTransport()
        let connector = IntegrationTestCoreConnector(core: IntegrationTestCore())
        let answers = IntegrationTestRadioAnswers([.dstarModem, .commands])
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            recoverUSBMMDVM: { serialNumber, _ in recovery.operation(serialNumber) },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("Bluetooth MMDVM mode must wait for handoff consent")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .bluetoothMmdvmMode)
        }

        XCTAssertTrue(controller.usbCATFallbackAvailable)
        XCTAssertEqual(transport.usbSelectionCount, 0)
        XCTAssertEqual(connector.callCount, 0)
        XCTAssertEqual(recovery.callCount, 0)

        try await controller.connectViaUSBFromBluetoothMMDVM()

        XCTAssertEqual(transport.usbSelectionCount, 1)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertEqual(recovery.callCount, 0)
        XCTAssertFalse(controller.usbCATFallbackAvailable)
        XCTAssertEqual(
            controller.currentState.connection,
            .connected(device: "Kenwood TH-D75", transport: "USB-C")
        )
        await controller.disconnect()
    }

    func testBluetoothMMDVMRoutesGatewayOverExactUSBThenRequalifiesBluetooth() async throws {
        let transport = IntegrationBluetoothMMDVMUSBTransport()
        let connector = IntegrationTestCoreConnector(core: IntegrationTestCore())
        let answers = IntegrationTestRadioAnswers(
            [.dstarModem, .commands, .nothing, .commands, .commands]
        )
        let menu650Recovery = IntegrationTestCATRecovery()
        let usbRouting = IntegrationTestDvGatewayUsbRouting()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            recoverUSBMMDVM: { serialNumber, _ in
                menu650Recovery.operation(serialNumber)
            },
            routeBluetoothMMDVMToUSB: {
                usbRouting.operation(transport: $0, radioSerialNumber: $1)
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        await connectAndFindTheModem(controller)

        XCTAssertTrue(controller.automaticBluetoothCATRoutingAvailable)
        XCTAssertEqual(transport.usbSelectionCount, 0)
        XCTAssertEqual(transport.bluetoothRestoreCount, 0)
        XCTAssertTrue(usbRouting.radios.isEmpty)
        XCTAssertEqual(menu650Recovery.callCount, 0)

        try await controller.routeDVGatewayToUSBCAndReconnectBluetooth(
            confirmedRadioSerialNumber: "SYN00001"
        )

        XCTAssertEqual(transport.usbSelectionCount, 1)
        XCTAssertEqual(transport.bluetoothRestoreCount, 1)
        XCTAssertEqual(transport.lastBluetoothExpectedSerial, "SYN00001")
        XCTAssertEqual(usbRouting.radios, ["SYN00001"])
        XCTAssertEqual(menu650Recovery.callCount, 0)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertEqual(
            answers.forms,
            [
                .everything, .everything, .whichRadio, .onlyTheModel, .onlyTheModel,
                .everything,
            ],
            "A radio that restarts gets only the question for its model"
        )
        XCTAssertFalse(controller.automaticBluetoothCATRoutingAvailable)
        XCTAssertEqual(
            controller.currentState.connection,
            .connected(device: "Kenwood TH-D75", transport: "Bluetooth")
        )
        await controller.disconnect()
    }

    func testGatewayRoutingChangesNothingUntilTheUserConfirmsTheRadio() async throws {
        let transport = IntegrationBluetoothMMDVMUSBTransport()
        let usbRouting = IntegrationTestDvGatewayUsbRouting()
        let controller = try makeGatewayRoutingController(
            transport: transport,
            answers: IntegrationTestRadioAnswers(
                [.dstarModem, .commands, .commands, .commands, .commands, .commands]
            ),
            usbRouting: usbRouting
        )
        await connectAndFindTheModem(controller)

        // No answer yet, then a yes for a radio that is no longer on USB-C.
        for confirmed in [nil, "SYN00002"] {
            do {
                try await controller.routeDVGatewayToUSBCAndReconnectBluetooth(
                    confirmedRadioSerialNumber: confirmed
                )
                XCTFail("Nothing tells that this is the radio on Bluetooth")
            } catch {
                XCTAssertEqual(
                    error as? RadioControllerError,
                    .gatewayRoutingNeedsConfirmation(radioSerialNumber: "SYN00001")
                )
            }
            XCTAssertTrue(usbRouting.radios.isEmpty)
            XCTAssertEqual(transport.device.connectionKind, .bluetooth)
            let state = await transport.state
            XCTAssertEqual(state, .disconnected)
            XCTAssertTrue(controller.automaticBluetoothCATRoutingAvailable)
            XCTAssertTrue(controller.usbCATFallbackAvailable)
        }

        try await controller.routeDVGatewayToUSBCAndReconnectBluetooth(
            confirmedRadioSerialNumber: "SYN00001"
        )
        XCTAssertEqual(usbRouting.radios, ["SYN00001"])
        XCTAssertTrue(controller.currentState.connection.isConnected)
        await controller.disconnect()
    }

    func testGatewayRoutingAsksNothingAboutARadioItKnows() async throws {
        let usbRouting = IntegrationTestDvGatewayUsbRouting()
        let controller = try makeGatewayRoutingController(
            answers: IntegrationTestRadioAnswers(
                [.commands, .dstarModem, .commands, .commands, .commands]
            ),
            usbRouting: usbRouting
        )
        // Here the radio tells its serial number over Bluetooth.
        try await controller.connect()
        await controller.disconnect()
        await connectAndFindTheModem(controller)

        try await controller.routeDVGatewayToUSBCAndReconnectBluetooth(
            confirmedRadioSerialNumber: nil
        )

        XCTAssertEqual(usbRouting.radios, ["SYN00001"])
        XCTAssertTrue(controller.currentState.connection.isConnected)
        await controller.disconnect()
    }

    func testGatewayRoutingRefusesARadioThatCannotBeTheOneOnBluetooth() async throws {
        let cases: [(knowsTheRadio: Bool, onUSB: RadioIdentity, texts: [String])] = [
            (
                true,
                radioIdentity("SYN00002"),
                ["on Bluetooth has serial number SYN00001", "on USB-C SYN00002"]
            ),
            (
                false,
                radioIdentity("SYN00002", bluetoothOn: false),
                ["Bluetooth is off (Menu 930)", "serial number SYN00002"]
            ),
            (
                false,
                radioIdentity("SYN00002", firmware: "1.03"),
                ["Radio SYN00002 on USB-C has firmware 1.03", "works only with 1.03.AZM"]
            ),
            (
                true,
                radioIdentity("SYN00001", firmware: "1.03"),
                ["Radio SYN00001 on USB-C has firmware 1.03", "works only with 1.03.AZM"]
            ),
            // The user needs the other radio, not another firmware for this one.
            (
                true,
                radioIdentity("SYN00002", firmware: "1.03"),
                ["on Bluetooth has serial number SYN00001", "on USB-C SYN00002"]
            ),
        ]
        for (knowsTheRadio, onUSB, texts) in cases {
            let transport = IntegrationBluetoothMMDVMUSBTransport()
            let usbRouting = IntegrationTestDvGatewayUsbRouting()
            let controller = try makeGatewayRoutingController(
                transport: transport,
                answers: IntegrationTestRadioAnswers(
                    (knowsTheRadio ? [.commands] : []) + [.dstarModem, .commands],
                    identity: onUSB
                ),
                usbRouting: usbRouting
            )
            if knowsTheRadio {
                try await controller.connect()
                await controller.disconnect()
            }
            await connectAndFindTheModem(controller)

            do {
                try await controller.routeDVGatewayToUSBCAndReconnectBluetooth(
                    confirmedRadioSerialNumber: onUSB.serialNumber
                )
                XCTFail("This radio must not change, whatever the user says")
            } catch {
                for text in texts + ["Azimuth changed no setting"] {
                    XCTAssertTrue(
                        error.localizedDescription.contains(text),
                        "\(text) is missing in: \(error.localizedDescription)"
                    )
                }
            }
            XCTAssertTrue(usbRouting.radios.isEmpty)
            XCTAssertEqual(transport.device.connectionKind, .bluetooth)
            XCTAssertTrue(controller.automaticBluetoothCATRoutingAvailable)
        }
    }

    func testGatewayRoutingFailureNamesTheRadioAndKeepsTheOfferIfNothingChanged() async throws {
        let cases: [(error: DvGatewayUsbRoutingError, texts: [String], offerStays: Bool)] = [
            (
                .UsbCatIdentityUnavailable(detail: "no answer"),
                ["radio SYN00001", "no answer. No setting was changed."],
                true
            ),
            (
                .RadioIdentityMismatch(expected: "SYN00001", actual: "SYN00002"),
                ["SYN00002, not SYN00001", "No setting was changed"],
                true
            ),
            (
                .UnsupportedFirmware(
                    firmware: UnsupportedFirmware(actual: "1.04", required: "1.03.AZM")
                ),
                ["firmware 1.04", "works only with 1.03.AZM. No setting was changed."],
                true
            ),
            (
                .NoSettingChanged(detail: "no answer"),
                ["radio SYN00001", "no answer. No setting was changed."],
                true
            ),
            (
                .RadioOperation(detail: "a write failed"),
                [
                    "radio SYN00001", "Menu 985 (DV Gateway interface)", "Menu 650 (DV Gateway)",
                    "can have new values", "Look at both menus",
                ],
                false
            ),
            (
                .OutcomeUncertain(detail: "a write failed"),
                ["radio SYN00001", "can have new values", "Switch the radio off and on"],
                false
            ),
            (
                .CompletedButReleaseFailed(outcome: .changedRadioRebooting, detail: "busy"),
                ["On radio SYN00001", "is now USB", "could not be closed: busy."],
                false
            ),
            (
                .OperationAndReleaseFailed(
                    operation: .radioIdentityMismatch(expected: "SYN00001", actual: "SYN00002"),
                    releaseDetail: "busy"
                ),
                ["SYN00002", "No setting was changed", "could not be closed: busy."],
                true
            ),
            (
                .OperationAndReleaseFailed(
                    operation: .noSettingChanged(detail: "no answer"),
                    releaseDetail: "busy"
                ),
                ["radio SYN00001", "No setting was changed", "could not be closed: busy."],
                true
            ),
            (
                .OperationAndReleaseFailed(
                    operation: .outcomeUncertain(detail: "a write failed"),
                    releaseDetail: "busy"
                ),
                ["radio SYN00001", "can have new values", "could not be closed: busy."],
                false
            ),
        ]
        for (failure, texts, offerStays) in cases {
            let controller = try makeGatewayRoutingController(
                answers: IntegrationTestRadioAnswers([.dstarModem, .commands]),
                usbRouting: IntegrationTestDvGatewayUsbRouting(.failure(failure))
            )
            await connectAndFindTheModem(controller)

            do {
                try await controller.routeDVGatewayToUSBCAndReconnectBluetooth(
                    confirmedRadioSerialNumber: "SYN00001"
                )
                XCTFail("The operation failed: \(failure)")
            } catch {
                for text in texts {
                    XCTAssertTrue(
                        error.localizedDescription.contains(text),
                        "\(text) is missing in: \(error.localizedDescription)"
                    )
                }
            }
            XCTAssertEqual(
                controller.automaticBluetoothCATRoutingAvailable,
                offerStays,
                "\(failure)"
            )
        }
    }

    func testGatewayRoutingSaysWhatChangedIfBluetoothStaysSilent() async throws {
        let controller = try makeGatewayRoutingController(
            answers: IntegrationTestRadioAnswers([.dstarModem, .commands]),
            usbRouting: IntegrationTestDvGatewayUsbRouting(),
            catRecoveryWindow: .milliseconds(20)
        )
        await connectAndFindTheModem(controller)

        do {
            try await controller.routeDVGatewayToUSBCAndReconnectBluetooth(
                confirmedRadioSerialNumber: "SYN00001"
            )
            XCTFail("Nothing answers over Bluetooth")
        } catch {
            for text in [
                "On radio SYN00001, Menu 985 (DV Gateway interface) is now USB",
                "Menu 650 (DV Gateway) is Reflector Terminal",
                "took no commands over Bluetooth",
                "set both menus of radio SYN00001 back",
            ] {
                XCTAssertTrue(
                    error.localizedDescription.contains(text),
                    "\(text) is missing in: \(error.localizedDescription)"
                )
            }
        }
        XCTAssertFalse(controller.automaticBluetoothCATRoutingAvailable)
    }

    func testGatewayRoutingSaysWhatChangedIfTheNewSessionFails() async throws {
        let controller = try makeGatewayRoutingController(
            answers: IntegrationTestRadioAnswers(
                [.dstarModem, .commands, .commands, .nothing, .nothing]
            ),
            usbRouting: IntegrationTestDvGatewayUsbRouting()
        )
        await connectAndFindTheModem(controller)

        do {
            try await controller.routeDVGatewayToUSBCAndReconnectBluetooth(
                confirmedRadioSerialNumber: "SYN00001"
            )
            XCTFail("The radio does not answer any more")
        } catch {
            for text in [
                "On radio SYN00001, Menu 985 (DV Gateway interface) is now USB",
                "did not answer over Bluetooth",
            ] {
                XCTAssertTrue(
                    error.localizedDescription.contains(text),
                    "\(text) is missing in: \(error.localizedDescription)"
                )
            }
        }
    }

    func testStoppingGatewayRoutingAfterTheChangeTellsTheChange() async throws {
        // The third connection waits for the radio, the fourth one is the
        // session with it.
        for openCall in [3, 4] {
            let transport = IntegrationBluetoothMMDVMUSBTransport()
            transport.blockOpen(call: openCall)
            let controller = try makeGatewayRoutingController(
                transport: transport,
                answers: IntegrationTestRadioAnswers([.dstarModem, .commands, .commands]),
                usbRouting: IntegrationTestDvGatewayUsbRouting(),
                catRecoveryWindow: .seconds(60)
            )
            await connectAndFindTheModem(controller)

            let routing = Task {
                try await controller.routeDVGatewayToUSBCAndReconnectBluetooth(
                    confirmedRadioSerialNumber: "SYN00001"
                )
            }
            try await waitUntil { transport.hasBlockedOpen }
            routing.cancel()
            await controller.disconnect()

            do {
                try await routing.value
                XCTFail("The user stopped it")
            } catch {
                for text in [
                    "On radio SYN00001, Menu 985 (DV Gateway interface) is now USB",
                    "You stopped before this was finished",
                ] {
                    XCTAssertTrue(
                        error.localizedDescription.contains(text),
                        "\(text) is missing in: \(error.localizedDescription)"
                    )
                }
            }
            XCTAssertEqual(controller.currentState.connection, .disconnected)
        }
    }

    private func makeGatewayRoutingController(
        transport: IntegrationBluetoothMMDVMUSBTransport = .init(),
        answers: IntegrationTestRadioAnswers,
        usbRouting: IntegrationTestDvGatewayUsbRouting,
        catRecoveryWindow: Duration = .seconds(1)
    ) throws -> AzimuthLiveRadioController {
        let connector = IntegrationTestCoreConnector(
            cores: [IntegrationTestCore(), IntegrationTestCore()]
        )
        return try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            routeBluetoothMMDVMToUSB: {
                usbRouting.operation(transport: $0, radioSerialNumber: $1)
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: catRecoveryWindow,
            catRecoveryPollInterval: .milliseconds(1)
        )
    }

    /// Connect to a radio whose D-STAR modem answers over Bluetooth.
    private func connectAndFindTheModem(_ controller: AzimuthLiveRadioController) async {
        do {
            try await controller.connect()
            XCTFail("The D-STAR modem takes no commands")
        } catch {
            XCTAssertEqual(error as? RadioControllerError, .bluetoothMmdvmMode)
        }
    }

    func testTwoUnresponsiveBluetoothSessionsReopenOnceAndReportBluetoothFailure() async throws {
        let transport = IntegrationTestTransport(connectionKind: .bluetooth)
        let connector = IntegrationTestCoreConnector(core: IntegrationTestCore())
        let answers = IntegrationTestRadioAnswers([.nothing, .nothing])
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() }
        )

        do {
            try await controller.connect()
            XCTFail("Two silent Bluetooth sessions must not enter CAT automation")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let reason) = error else {
                return XCTFail("Expected a Bluetooth operation error, got \(error)")
            }
            XCTAssertTrue(reason.contains("did not answer over Bluetooth"))
            XCTAssertTrue(reason.contains("Switch it off and on"))
            XCTAssertTrue(reason.contains("Menu 650"))
            XCTAssertFalse(reason.contains("USB-C"))
        }

        XCTAssertEqual(answers.forms, [.everything, .everything])
        XCTAssertEqual(transport.openCallCount, 2)
        XCTAssertEqual(transport.closeCallCount, 2)
        XCTAssertEqual(connector.callCount, 0)
        XCTAssertFalse(controller.automaticCATRecoveryAvailable)
    }

    func testDSTARModemStopsBeforeCoreAndPreservesTypedRecoveryCondition() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(core: core)
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.dstarModem) },
            recoverUSBMMDVM: { serialNumber, _ in recovery.operation(serialNumber) },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("MMDVM mode must not enter the strict automation core")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }

        XCTAssertEqual(connector.callCount, 0)
        XCTAssertEqual(recovery.callCount, 0)
        XCTAssertEqual(transport.closeCallCount, 1)
        guard case .failed(let message) = controller.currentState.connection else {
            return XCTFail("The workspace should publish an actionable connection failure")
        }
        XCTAssertTrue(message.contains("DV Gateway mode (Menu 650)"))
        XCTAssertTrue(message.contains("no commands over USB-C"))
    }

    func testDeniedBluetoothAuthorizationDoesNotConsumeMMDVMRecoveryOrLaunchHelper() async throws {
        let transport = IntegrationTestTransport()
        let authorization = IntegrationTestBluetoothRecoveryAuthorization(.denied)
        let recoveryFactoryCalls = IntegrationTestCallCounter()
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.dstarModem) },
            authorizeBluetoothRecovery: {
                try await authorization.authorize()
            },
            recoverUSBMMDVM: { serialNumber, _ in
                recoveryFactoryCalls.record()
                return recovery.operation(serialNumber)
            },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("MMDVM mode must stop ordinary CAT connection")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }
        let failedState = controller.currentState

        do {
            try await controller.restoreCATFromUSBMMDVM()
            XCTFail("Denied foreground Bluetooth authorization must fail closed")
        } catch let error as AzimuthBluetoothAuthorizationError {
            XCTAssertEqual(error, .denied)
        }

        XCTAssertEqual(authorization.callCount, 1)
        XCTAssertEqual(recoveryFactoryCalls.callCount, 0)
        XCTAssertEqual(recovery.callCount, 0)
        XCTAssertTrue(controller.automaticCATRecoveryAvailable)
        XCTAssertEqual(controller.currentState, failedState)
    }

    func testCancelledBluetoothAuthorizationDoesNotConsumeMMDVMRecoveryOrLaunchHelper() async throws {
        let transport = IntegrationTestTransport()
        let authorization = IntegrationTestBluetoothRecoveryAuthorization(.blocked)
        let recoveryFactoryCalls = IntegrationTestCallCounter()
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.dstarModem) },
            authorizeBluetoothRecovery: {
                try await authorization.authorize()
            },
            recoverUSBMMDVM: { serialNumber, _ in
                recoveryFactoryCalls.record()
                return recovery.operation(serialNumber)
            },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("MMDVM mode must stop ordinary CAT connection")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }
        var authorizationStarted = authorization.started.makeAsyncIterator()
        let restore = Task { try await controller.restoreCATFromUSBMMDVM() }
        let didStart: Void? = await authorizationStarted.next()
        XCTAssertNotNil(didStart)
        restore.cancel()

        do {
            try await restore.value
            XCTFail("Cancelled foreground authorization must stop recovery")
        } catch is CancellationError {
            // Expected.
        }
        XCTAssertEqual(recoveryFactoryCalls.callCount, 0)
        XCTAssertEqual(recovery.callCount, 0)
        XCTAssertTrue(controller.automaticCATRecoveryAvailable)
        guard case .failed = controller.currentState.connection else {
            return XCTFail("Cancellation before recovery must preserve the MMDVM failure state")
        }
    }

    func testApprovedMMDVMRecoveryUsesBluetoothThenProvesUSBAndConnectsCore() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(core: core)
        // While the radio restarts, its port can be there without an answer,
        // or go away during the question.
        let answers = IntegrationTestRadioAnswers(
            [.dstarModem, .nothing, nil, .commands, .commands]
        )
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            recoverUSBMMDVM: { serialNumber, _ in recovery.operation(serialNumber) },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )

        do {
            try await controller.connect()
            XCTFail("The first MMDVM observation must require user consent")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }
        XCTAssertEqual(recovery.callCount, 0)

        try await controller.restoreCATFromUSBMMDVM()

        XCTAssertEqual(recovery.callCount, 1)
        XCTAssertEqual(recovery.lastExpectedSerialNumber, "SYN00001")
        XCTAssertEqual(
            answers.forms,
            [.everything, .onlyTheModel, .onlyTheModel, .onlyTheModel, .everything],
            "A radio that restarts gets only the question for its model"
        )
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertTrue(controller.currentState.connection.isConnected)
        await controller.disconnect()
    }

    func testRecoveryReleaseFailuresPreserveTheRadioOutcomeAndStopReconnect() async throws {
        let cases: [(DvGatewayRecoveryError, String)] = [
            (
                .CompletedButReleaseFailed(
                    outcome: .changedRadioRebooting,
                    detail: "helper release refused"
                ),
                "Menu 650 (DV Gateway) is now Off"
            ),
            (
                .OperationAndReleaseFailed(
                    operation: .radioIdentityMismatch(expected: "SYN00001", actual: "SYN00002"),
                    releaseDetail: "helper release refused"
                ),
                "No setting was changed"
            ),
        ]
        for (failure, expectedMessage) in cases {
            let transport = IntegrationTestTransport()
            let connector = IntegrationTestCoreConnector(core: IntegrationTestCore())
            let answers = IntegrationTestRadioAnswers([.dstarModem])
            let controller = try AzimuthLiveRadioController(
                transport: transport,
                connectCore: { transport in try await connector.connect(transport: transport) },
                makeLinkCheck: { _ in answers.check() },
                recoverUSBMMDVM: { _, _ in
                    IntegrationTestImmediateCATRecoveryOperation { throw failure }
                },
                automaticCATRecoveryAvailable: true
            )
            do {
                try await controller.connect()
                XCTFail("MMDVM mode must stop ordinary CAT connection")
            } catch let error as RadioControllerError {
                XCTAssertEqual(error, .usbMmdvmMode)
            }
            do {
                try await controller.restoreCATFromUSBMMDVM()
                XCTFail("An unreleased Bluetooth connection must stop reconnection")
            } catch let error as RadioControllerError {
                guard case .operationFailed(let detail) = error else {
                    return XCTFail("Expected recovery and release details, got \(error)")
                }
                XCTAssertTrue(detail.contains(expectedMessage), detail)
                XCTAssertTrue(detail.contains("helper release refused"), detail)
                XCTAssertTrue(detail.contains("The connection could not be closed"), detail)
            }
            XCTAssertEqual(connector.callCount, 0)
            XCTAssertEqual(answers.forms, [.everything])
            XCTAssertFalse(controller.automaticCATRecoveryAvailable)
            await controller.disconnect()
        }
    }

    func testMMDVMRecoveryPassesKnownQualifiedBluetoothAddress() async throws {
        let baseTransport = IntegrationTestTransport()
        let transport = IntegrationSameRadioTransport(
            base: baseTransport,
            knownQualifiedAddress: "AA:BB:CC:DD:EE:FF"
        )
        let core = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(core: core)
        let answers = IntegrationTestRadioAnswers([.dstarModem, .commands, .commands])
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            recoverUSBMMDVM: { serialNumber, qualifiedAddress in
                recovery.operation(
                    serialNumber,
                    qualifiedBluetoothAddress: qualifiedAddress
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        do {
            try await controller.connect()
            XCTFail("Initial USB MMDVM detection must require consent")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }

        try await controller.restoreCATFromUSBMMDVM()

        XCTAssertEqual(recovery.lastExpectedSerialNumber, "SYN00001")
        XCTAssertEqual(
            recovery.lastQualifiedBluetoothAddress,
            "AA:BB:CC:DD:EE:FF"
        )
        XCTAssertEqual(transport.knownAddressRequestCount, 1)
        XCTAssertGreaterThanOrEqual(transport.usbRecoverySelectionCount, 1)
        XCTAssertEqual(connector.callCount, 1)
        await controller.disconnect()
    }

    func testDisconnectBeforeBluetoothRecoveryStartsPreventsMutation() async throws {
        let transport = IntegrationTestTransport()
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.dstarModem) },
            recoverUSBMMDVM: { serialNumber, _ in recovery.operation(serialNumber) },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("MMDVM mode must stop ordinary CAT connection")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }

        let closesBefore = transport.closeCallCount
        transport.blockNextClose()
        let restoreTask = Task {
            try await controller.restoreCATFromUSBMMDVM()
        }
        try await waitUntil { transport.hasBlockedClose }

        let disconnectTask = Task { await controller.disconnect() }
        try await waitUntil { transport.closeCallCount == closesBefore + 2 }
        XCTAssertNotEqual(
            controller.currentState.connection,
            .disconnected,
            "The recovery still uses the connection"
        )
        do {
            try await controller.refreshScreen()
            XCTFail("Nothing may begin while the connection ends")
        } catch let error as RadioControllerError {
            XCTAssertEqual(
                error,
                .capabilityUnavailable(
                    "Azimuth is closing the connection to the radio. Wait until this has ended, then connect again."
                )
            )
        }
        transport.releaseBlockedClose()
        try await disconnectTask.value(within: .seconds(5))

        XCTAssertEqual(recovery.callCount, 0)
        XCTAssertEqual(controller.currentState.connection, .disconnected)
        do {
            try await restoreTask.value
            XCTFail("Recovery invalidated before Bluetooth starts must be cancelled")
        } catch {
            XCTAssertTrue(error is CancellationError)
        }
        XCTAssertEqual(recovery.callCount, 0)
    }

    func testDisconnectDuringBluetoothHandoffDoesNotReauthorizeRecovery() async throws {
        let baseTransport = IntegrationTestTransport()
        let transport = IntegrationSameRadioTransport(
            base: baseTransport,
            knownQualifiedAddress: nil
        )
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.dstarModem) },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("MMDVM mode must stop ordinary CAT connection")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }
        XCTAssertTrue(controller.automaticCATRecoveryAvailable)
        XCTAssertTrue(controller.bluetoothCATFallbackAvailable)

        baseTransport.blockOpen(call: 2)
        let handoff = Task {
            try await controller.connectViaBluetoothFromUSBMMDVM()
        }
        try await waitUntil { baseTransport.hasBlockedOpen }

        await controller.disconnect()

        do {
            try await handoff.value
            XCTFail("Disconnect must cancel the Bluetooth handoff")
        } catch {
            XCTAssertTrue(error is CancellationError)
        }
        XCTAssertEqual(controller.currentState.connection, .disconnected)
        XCTAssertFalse(controller.automaticCATRecoveryAvailable)
        XCTAssertFalse(controller.bluetoothCATFallbackAvailable)
    }

    func testDisconnectCancelsAndWaitsForInFlightBluetoothRecovery() async throws {
        let transport = IntegrationTestTransport()
        let recovery = IntegrationTestBlockingCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.dstarModem) },
            recoverUSBMMDVM: { serialNumber, _ in recovery.operation(serialNumber) },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("MMDVM mode must stop ordinary CAT connection")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }

        let restoreTask = Task {
            try await controller.restoreCATFromUSBMMDVM()
        }
        try await waitUntil { recovery.hasStarted }
        let disconnectTask = Task {
            await controller.disconnect()
        }
        try await waitUntil { recovery.cancellationObserved }

        XCTAssertNotEqual(controller.currentState.connection, .disconnected)
        recovery.complete()
        await disconnectTask.value
        do {
            try await restoreTask.value
            XCTFail("A completed Menu 650 result must remain visible after disconnect")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected a truthful completed-operation error, got \(error)")
            }
            XCTAssertTrue(detail.contains("Menu 650 (DV Gateway) is now Off"), detail)
            XCTAssertTrue(detail.contains("You stopped before this was finished"), detail)
        }
        XCTAssertEqual(controller.currentState.connection, .disconnected)
        XCTAssertTrue(recovery.cancellationObserved)
    }

    func testSwiftTaskCancellationSignalsNativeOperationAndAwaitsItsFinish() async throws {
        let transport = IntegrationTestTransport()
        let recovery = IntegrationTestBlockingCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.dstarModem) },
            recoverUSBMMDVM: { serialNumber, _ in recovery.operation(serialNumber) },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("MMDVM mode must stop ordinary CAT connection")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }

        let restoreTask = Task {
            try await controller.restoreCATFromUSBMMDVM()
        }
        try await waitUntil { recovery.hasStarted }
        restoreTask.cancel()
        try await waitUntil { recovery.cancellationObserved }

        XCTAssertFalse(recovery.hasFinished)
        recovery.complete()
        do {
            try await restoreTask.value
            XCTFail("A completed Menu 650 result must remain visible after late cancellation")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected a truthful completed-operation error, got \(error)")
            }
            XCTAssertTrue(detail.contains("Menu 650 (DV Gateway) is now Off"), detail)
            XCTAssertTrue(detail.contains("You stopped before this was finished"), detail)
        }
        XCTAssertTrue(recovery.hasFinished)
        await controller.disconnect()
    }

    func testStoppingAfterMenu650ChangedTellsTheChange() async throws {
        // The second connection waits for the radio, the third one is the
        // session with it.
        for openCall in [2, 3] {
            let transport = IntegrationTestTransport()
            transport.blockOpen(call: openCall)
            let answers = IntegrationTestRadioAnswers([.dstarModem, .commands])
            let controller = try AzimuthLiveRadioController(
                transport: transport,
                makeLinkCheck: { _ in answers.check() },
                recoverUSBMMDVM: { _, _ in
                    IntegrationTestImmediateCATRecoveryOperation {
                        .changedRadioRebooting
                    }
                },
                automaticCATRecoveryAvailable: true,
                catRecoveryWindow: .seconds(60),
                catRecoveryPollInterval: .milliseconds(1)
            )

            do {
                try await controller.connect()
                XCTFail("The D-STAR modem takes no commands")
            } catch {
                XCTAssertEqual(error as? RadioControllerError, .usbMmdvmMode)
            }

            let restoreTask = Task {
                try await controller.restoreCATFromUSBMMDVM()
            }
            try await waitUntil { transport.hasBlockedOpen }
            restoreTask.cancel()
            await controller.disconnect()

            do {
                try await restoreTask.value
                XCTFail("The user stopped it")
            } catch {
                for text in [
                    "Menu 650 (DV Gateway) is now Off",
                    "You stopped before this was finished",
                ] {
                    XCTAssertTrue(
                        error.localizedDescription.contains(text),
                        "\(text) is missing in: \(error.localizedDescription)"
                    )
                }
            }
            XCTAssertEqual(transport.openCallCount, openCall)
            XCTAssertEqual(controller.currentState.connection, .disconnected)
        }
    }

    /// After each failure the user knows what state Menu 650 is in.
    func testMenu650RecoveryFailureSaysWhatStateTheRadioIsIn() async throws {
        let unchanged = "No setting was changed."
        let cases: [(error: DvGatewayRecoveryError, texts: [String])] = [
            (.InvalidBluetoothAddress(address: "x"), ["x is not a Bluetooth address", unchanged]),
            (.UnsupportedPlatform, ["only on a Mac", unchanged]),
            (.BluetoothUnavailable(detail: "no link"), ["no link.", unchanged, "Menu 930"]),
            (.InvalidExpectedRadioSerial(detail: "empty"), ["empty.", unchanged]),
            (
                .BluetoothIdentityUnavailable(detail: "no paired device has it"),
                ["no paired device has it.", unchanged, "Menu 930"]
            ),
            (
                .RadioIdentityMismatch(expected: "SYN00001", actual: "SYN00002"),
                ["Bluetooth has serial number SYN00002", "USB-C SYN00001", unchanged]
            ),
            (
                .UnsupportedFirmware(
                    firmware: UnsupportedFirmware(actual: "1.04", required: "1.03.AZM")
                ),
                ["firmware 1.04", "works only with 1.03.AZM.", unchanged]
            ),
            (.NoSettingChanged(detail: "no answer"), ["no answer.", unchanged]),
            (
                .RadioOperation(detail: "a write failed"),
                ["a write failed.", "can have a new value", "Look at Menu 650"]
            ),
            (
                .OutcomeUncertain(detail: "a write failed"),
                ["a write failed.", "can have a new value", "Switch the radio off and on"]
            ),
            (
                .CompletedButReleaseFailed(outcome: .alreadyOffCatReady, detail: "busy"),
                ["was Off already", "could not be closed: busy."]
            ),
            (
                .OperationAndReleaseFailed(
                    operation: .outcomeUncertain(detail: "a write failed"),
                    releaseDetail: "busy"
                ),
                ["can have a new value", "could not be closed: busy."]
            ),
        ]
        for (failure, texts) in cases {
            let answers = IntegrationTestRadioAnswers([.dstarModem])
            let controller = try AzimuthLiveRadioController(
                transport: IntegrationTestTransport(),
                makeLinkCheck: { _ in answers.check() },
                recoverUSBMMDVM: { _, _ in
                    IntegrationTestImmediateCATRecoveryOperation { throw failure }
                },
                automaticCATRecoveryAvailable: true
            )
            do {
                try await controller.connect()
                XCTFail("The D-STAR modem takes no commands")
            } catch {
                XCTAssertEqual(error as? RadioControllerError, .usbMmdvmMode)
            }

            do {
                try await controller.restoreCATFromUSBMMDVM()
                XCTFail("The operation failed: \(failure)")
            } catch {
                let message = error.localizedDescription
                for text in texts {
                    XCTAssertTrue(message.contains(text), "\(text) is missing in: \(message)")
                }
                XCTAssertEqual(controller.currentState.connection, .failed(message: message))
            }
        }
    }

    func testAutomaticRecoveryIsRejectedAfterAnUnrelatedConnectionFailure() async throws {
        let transport = IntegrationTestTransport()
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.nothing) },
            recoverUSBMMDVM: { serialNumber, _ in recovery.operation(serialNumber) },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("An unresponsive USB connection must fail")
        } catch {
            XCTAssertFalse(error is CancellationError)
        }

        do {
            try await controller.restoreCATFromUSBMMDVM()
            XCTFail("An unrelated failure must not authorize a Menu 650 write")
        } catch let error as RadioControllerError {
            guard case .capabilityUnavailable(let reason) = error else {
                return XCTFail("Expected capabilityUnavailable, got \(error)")
            }
            XCTAssertTrue(reason.contains("only after the radio's D-STAR modem answered over USB-C"))
        }
        XCTAssertEqual(recovery.callCount, 0)
    }

    func testMMDVMRecoveryIsUnavailableWithoutAStableUSBSerialIdentity() async throws {
        let transport = IntegrationTestTransport(hardwareSerialNumber: nil)
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.dstarModem) },
            recoverUSBMMDVM: { serialNumber, _ in recovery.operation(serialNumber) },
            automaticCATRecoveryAvailable: true
        )

        do {
            try await controller.connect()
            XCTFail("MMDVM mode must stop ordinary CAT connection")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }
        XCTAssertFalse(controller.automaticCATRecoveryAvailable)

        do {
            try await controller.restoreCATFromUSBMMDVM()
            XCTFail("Recovery without a USB serial identity must fail closed")
        } catch let error as RadioControllerError {
            guard case .capabilityUnavailable(let reason) = error else {
                return XCTFail("Expected capabilityUnavailable, got \(error)")
            }
            XCTAssertTrue(reason.contains("the USB port gives the radio's serial number"))
        }
        XCTAssertEqual(recovery.callCount, 0)
    }

    func testRecoveryRejectsADifferentUSBRadioAfterBluetoothWork() async throws {
        let transport = IntegrationTestTransport()
        let connector = IntegrationTestCoreConnector(core: IntegrationTestCore())
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.dstarModem) },
            recoverUSBMMDVM: { _, _ in
                IntegrationTestImmediateCATRecoveryOperation {
                    transport.setHardwareSerialNumber("SYN00002")
                    return .changedRadioRebooting
                }
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .milliseconds(20),
            catRecoveryPollInterval: .milliseconds(1)
        )

        do {
            try await controller.connect()
            XCTFail("MMDVM mode must stop ordinary CAT connection")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }

        do {
            try await controller.restoreCATFromUSBMMDVM()
            XCTFail("A different USB radio must not be accepted after recovery")
        } catch {
            for text in [
                "Menu 650 (DV Gateway) is now Off",
                "Another radio is on USB-C now: its serial number is SYN00002, not SYN00001",
            ] {
                XCTAssertTrue(
                    error.localizedDescription.contains(text),
                    "\(text) is missing in: \(error.localizedDescription)"
                )
            }
        }
        XCTAssertEqual(connector.callCount, 0)
    }

    func testRecoveryFinalConnectRechecksIdentityAfterCDCReopen() async throws {
        let transport = IntegrationTestTransport()
        transport.setHardwareSerialNumber("SYN00002", onOpen: 4)
        let connector = IntegrationTestCoreConnector(
            core: IntegrationTestCore(radioSerialNumber: "SYN00002")
        )
        let answers = IntegrationTestRadioAnswers(
            [.dstarModem, .commands, .nothing, .commands]
        )
        let recovery = IntegrationTestCATRecovery()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            recoverUSBMMDVM: { serialNumber, _ in recovery.operation(serialNumber) },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )

        do {
            try await controller.connect()
            XCTFail("The first MMDVM observation must require user consent")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .usbMmdvmMode)
        }

        do {
            try await controller.restoreCATFromUSBMMDVM()
            XCTFail("A replacement radio on the CDC retry must not enter the core")
        } catch {
            for text in [
                "Menu 650 (DV Gateway) is now Off",
                "its serial number is SYN00002, not SYN00001",
            ] {
                XCTAssertTrue(
                    error.localizedDescription.contains(text),
                    "\(text) is missing in: \(error.localizedDescription)"
                )
            }
        }
        XCTAssertEqual(transport.openCallCount, 4)
        XCTAssertEqual(answers.forms, [.everything, .onlyTheModel, .everything, .everything])
        XCTAssertEqual(connector.callCount, 1)
    }

    func testUnresponsiveCDCSessionIsReopenedOnceBeforeCoreConnection() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(core: core)
        let answers = IntegrationTestRadioAnswers([.nothing, .commands])
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() }
        )

        try await controller.connect()

        XCTAssertEqual(answers.forms, [.everything, .everything])
        XCTAssertEqual(transport.openCallCount, 2)
        XCTAssertEqual(transport.closeCallCount, 1)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertTrue(controller.currentState.connection.isConnected)
        await controller.disconnect()
    }

    func testTwoUnresponsiveCDCSessionsNeverEnterCore() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(core: core)
        let answers = IntegrationTestRadioAnswers([.nothing, .nothing])
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() }
        )

        do {
            try await controller.connect()
            XCTFail("Two silent CDC sessions must not enter automation control")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("did not answer over USB-C"))
            XCTAssertTrue(error.localizedDescription.contains("Switch it off and on"))
            XCTAssertTrue(error.localizedDescription.contains("Menu 650"))
        }

        XCTAssertEqual(answers.forms, [.everything, .everything])
        XCTAssertEqual(transport.openCallCount, 2)
        XCTAssertEqual(transport.closeCallCount, 2)
        XCTAssertEqual(connector.callCount, 0)
    }

    /// Uses the check of the core.
    func testConnectionThatEndsDuringTheCheckIsReportedWithoutAReopen() async throws {
        // `read` returns no bytes, which means that the connection has ended.
        let transport = IntegrationTestTransport()
        let connector = IntegrationTestCoreConnector(core: IntegrationTestCore())
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            }
        )

        do {
            try await controller.connect()
            XCTFail("No session can begin on a connection that has ended")
        } catch {
            let message = error.localizedDescription
            XCTAssertTrue(message.hasPrefix("The connection to the radio failed: "), message)
            XCTAssertEqual(controller.currentState.connection, .failed(message: message))
        }

        XCTAssertEqual(transport.openCallCount, 1)
        XCTAssertEqual(transport.closeCallCount, 1)
        XCTAssertEqual(connector.callCount, 0)
    }

    func testCoreGetsTheWordsOfTheConnectionForAFailure() async throws {
        let closed = AzimuthUSBSerialTransport(
            link: AzimuthUnavailableUSBSerialLink(reason: "no port in this test")
        )

        do {
            try await AzimuthCoreByteTransport(radioTransport: closed).write(bytes: Data([0x0D]))
            XCTFail("A closed connection takes no bytes")
        } catch ByteTransportError.Platform(let message) {
            XCTAssertEqual(message, AzimuthRadioTransportError.notConnected.errorDescription)
        }

        // A read that waits ends like this when the app closes the connection.
        let cancelled = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await AzimuthCoreByteTransport(radioTransport: closed).read(maxLength: 8)
        }
        do {
            _ = try await cancelled.value
            XCTFail("A cancelled read returns no bytes")
        } catch ByteTransportError.Platform(let message) {
            XCTAssertEqual(message, "The connection was closed.")
        }
    }

    func testDisconnectCancelsAndAwaitsConnectionBeforeAReopen() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let connector = IntegrationTestCoreConnector(core: core)
        let firstCheck = IntegrationTestBlockingLinkCheck()
        let checks = IntegrationTestCallCounter()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in
                checks.record()
                guard checks.callCount > 1 else { return firstCheck }
                return IntegrationTestLinkCheck(.commands)
            }
        )
        let staleConnect = Task { try await controller.connect() }
        try await waitUntil { firstCheck.hasStarted }

        let disconnect = Task { await controller.disconnect() }
        try await waitUntil { firstCheck.cancellationObserved }

        XCTAssertFalse(firstCheck.hasFinished)
        XCTAssertEqual(transport.closeCallCount, 0)
        firstCheck.release()
        await disconnect.value

        do {
            try await staleConnect.value
            XCTFail("the disconnected connection attempt must report cancellation")
        } catch is CancellationError {
            // Disconnect invalidated and joined the complete connection task.
        } catch {
            XCTFail("unexpected stale-connection error: \(error)")
        }

        XCTAssertTrue(firstCheck.hasFinished)
        XCTAssertEqual(transport.openCallCount, 1)
        XCTAssertEqual(transport.closeCallCount, 1)
        XCTAssertEqual(connector.callCount, 0)
        XCTAssertEqual(controller.currentState.connection, .disconnected)

        try await controller.connect()

        XCTAssertEqual(checks.callCount, 2)
        XCTAssertEqual(transport.openCallCount, 2)
        XCTAssertEqual(transport.closeCallCount, 1)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertTrue(controller.currentState.connection.isConnected)
        await controller.disconnect()
    }

    func testAPRSOwnsSerialLinkUntilCoreConfirmsExactCATRestoration() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()

        var configuration = APRSSessionConfiguration.receiveOnly
        configuration.stationCallsign = "N0CALL-7"
        try await controller.startAPRS(configuration)

        XCTAssertEqual(controller.currentAPRSState.status.phase, .active)
        do {
            try await controller.performVFO(.read)
            XCTFail("VFO requests must wait for APRS restoration")
        } catch RadioControllerError.capabilityUnavailable {}
        XCTAssertTrue(core.vfoActions.isEmpty)
        XCTAssertEqual(
            controller.currentAPRSState.status.configuration?.stationCallsign,
            "N0CALL-7"
        )
        XCTAssertFalse(controller.currentState.capabilities.settingRead.isAvailable)
        XCTAssertFalse(controller.currentState.capabilities.screenStreaming.isAvailable)

        let settingsBeforeStop = core.settingReadCallCount
        do {
            try await controller.programMemories(nil)
            XCTFail("APRS must exclude memory programming")
        } catch RadioControllerError.capabilityUnavailable {}
        XCTAssertEqual(core.memoryCallCount, 0)
        let capturesBeforeStop = core.screenCaptureCallCount
        let stopTask = Task { try await controller.stopAPRS() }
        try await waitUntil { core.stopAprsCallCount == 1 }

        XCTAssertEqual(controller.currentAPRSState.status.phase, .restoring)
        XCTAssertEqual(core.settingReadCallCount, settingsBeforeStop)
        XCTAssertEqual(core.screenCaptureCallCount, capturesBeforeStop)
        XCTAssertFalse(controller.currentState.capabilities.settingRead.isAvailable)
        XCTAssertFalse(controller.currentState.capabilities.screenStreaming.isAvailable)

        core.completeAprsStop()
        try await stopTask.value

        XCTAssertEqual(controller.currentAPRSState.status.phase, .inactive)
        XCTAssertEqual(
            core.settingReadCallCount,
            settingsBeforeStop,
            "CAT restoration must not hide a full MCP settings read/reboot"
        )
        XCTAssertGreaterThan(core.screenCaptureCallCount, capturesBeforeStop)
        XCTAssertTrue(controller.currentState.capabilities.settingRead.isAvailable)
        XCTAssertTrue(controller.currentState.capabilities.screenStreaming.isAvailable)
        await controller.disconnect()
    }

    func testUSBAPRSStartsWhenMenu983RoutesKISSToUSB() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let core = IntegrationTestCore(kissInterfaceRawValue: 0)
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()

        try await controller.startAPRS(.receiveOnly)

        XCTAssertEqual(core.startAprsCallCount, 1)
        XCTAssertEqual(
            core.lastAprsStartAuthority,
            .settingsSnapshot(
                snapshotId: 41,
                expectedKissInterface: .usb
            )
        )
        XCTAssertEqual(controller.currentAPRSState.status.phase, .active)
        await controller.disconnect()
    }

    func testAPRSRejectsUnsupportedMenu506BeforeKISSEntry() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let core = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            tncDataBandRawValue: 2
        )
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()

        do {
            try await controller.startAPRS(.receiveOnly)
            XCTFail("An unsupported Menu 506 value must stop before KISS entry")
        } catch let error as RadioControllerError {
            guard case .capabilityUnavailable(let reason) = error else {
                return XCTFail("Expected a Menu 506 capability error, got \(error)")
            }
            XCTAssertTrue(reason.contains("Menu 506"), reason)
            XCTAssertTrue(reason.contains("has an unknown value"), reason)
        }

        XCTAssertEqual(core.startAprsCallCount, 0)
        XCTAssertEqual(controller.currentAPRSState.status.phase, .inactive)
        await controller.disconnect()
    }

    func testUSBAPRSRejectsMenu983BluetoothBeforeKISSEntry() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let core = IntegrationTestCore(kissInterfaceRawValue: 1)
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()

        do {
            try await controller.startAPRS(.receiveOnly)
            XCTFail("USB control must reject a Bluetooth-routed KISS session")
        } catch let error as RadioControllerError {
            guard case .capabilityUnavailable(let reason) = error else {
                return XCTFail("Expected a Menu 983 capability error, got \(error)")
            }
            XCTAssertTrue(
                reason.contains(
                    "Menu 983 (KISS interface) is Bluetooth, but Azimuth is connected over USB."
                ),
                reason
            )
            XCTAssertTrue(reason.contains("Set Menu 983 to USB,"), reason)
        }

        XCTAssertEqual(core.startAprsCallCount, 0)
        XCTAssertEqual(controller.currentAPRSState.status.phase, .inactive)
        XCTAssertTrue(controller.currentState.capabilities.settingRead.isAvailable)
        await controller.disconnect()
    }

    func testBluetoothAPRSStartsWhenMenu983RoutesKISSToBluetooth() async throws {
        let transport = IntegrationTestTransport(connectionKind: .bluetooth)
        let core = IntegrationTestCore(kissInterfaceRawValue: 1)
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()

        try await controller.startAPRS(.receiveOnly)

        XCTAssertEqual(core.startAprsCallCount, 1)
        XCTAssertEqual(
            core.lastAprsStartAuthority,
            .settingsSnapshot(
                snapshotId: 41,
                expectedKissInterface: .bluetooth
            )
        )
        XCTAssertEqual(controller.currentAPRSState.status.phase, .active)
        await controller.disconnect()
    }

    func testBluetoothAPRSRejectsMenu983USBBeforeKISSEntry() async throws {
        let transport = IntegrationTestTransport(connectionKind: .bluetooth)
        let core = IntegrationTestCore(kissInterfaceRawValue: 0)
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()

        do {
            try await controller.startAPRS(.receiveOnly)
            XCTFail("Bluetooth control must reject a USB-routed KISS session")
        } catch let error as RadioControllerError {
            guard case .capabilityUnavailable(let reason) = error else {
                return XCTFail("Expected a Menu 983 capability error, got \(error)")
            }
            XCTAssertTrue(
                reason.contains(
                    "Menu 983 (KISS interface) is USB, but Azimuth is connected over Bluetooth."
                ),
                reason
            )
            XCTAssertTrue(reason.contains("Set Menu 983 to Bluetooth"), reason)
        }

        XCTAssertEqual(core.startAprsCallCount, 0)
        XCTAssertEqual(controller.currentAPRSState.status.phase, .inactive)
        XCTAssertTrue(controller.currentState.capabilities.settingRead.isAvailable)
        await controller.disconnect()
    }

    func testAPRSCurrentModeRefusalRetainsOnlyOneExplicitRecoveryOffer() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let core = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(
                    detail: "current-mode refusal"
                ),
            ]
        )
        let recovery = IntegrationTestAPRSCurrentModeRecoveryOperation {
            XCTFail("Consent offer must not inspect or change the radio")
            return AprsCurrentModeRecoveryResult(
                outcome: .alreadyOffCatReady,
                radioSerialNumber: "SYN00001",
                kissInterfaceRawValue: 0,
                dataBand: .a
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { _ in core },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            recoverAPRSCurrentModeOverConnectedCAT: {
                core,
                serial,
                route in
                recovery.operation(
                    core: core,
                    expectedRadioSerialNumber: serial,
                    expectedKISSInterfaceRawValue: route
                )
            },
            automaticCATRecoveryAvailable: true
        )
        try await controller.connect()
        try await controller.refreshSettings()
        let capturesBeforeStart = core.screenCaptureCallCount

        do {
            try await controller.startAPRS(.receiveOnly)
            XCTFail("The aligned current-mode refusal must require explicit consent")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .aprsDVGatewayRecoveryRequired)
        }

        XCTAssertTrue(controller.automaticAPRSDVGatewayRecoveryAvailable)
        XCTAssertEqual(recovery.callCount, 0)
        XCTAssertEqual(core.closeCallCount, 0)
        XCTAssertEqual(
            core.screenCaptureCallCount,
            capturesBeforeStart,
            "An aligned in-session refusal must not delay consent behind another screen capture"
        )
        XCTAssertTrue(controller.currentState.connection.isConnected)
        XCTAssertTrue(controller.currentState.settingValues.isEmpty)
        XCTAssertEqual(controller.currentAPRSState.status.phase, .inactive)

        controller.discardAPRSDVGatewayRecovery()

        XCTAssertFalse(controller.automaticAPRSDVGatewayRecoveryAvailable)
        XCTAssertEqual(recovery.callCount, 0)
        XCTAssertEqual(core.closeCallCount, 0)
        await controller.disconnect()
    }

    func testAPRSCurrentModeRefusalDoesNotRetainOfferWhenAutomaticRecoveryIsUnavailable() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let core = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(
                    detail: "current-mode refusal"
                ),
            ]
        )
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { _ in core },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            automaticCATRecoveryAvailable: false
        )
        try await controller.connect()
        try await controller.refreshSettings()

        do {
            try await controller.startAPRS(.receiveOnly)
            XCTFail("Unsupported automatic recovery must not retain consent authority")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected a manual-recovery explanation, got \(error)")
            }
            XCTAssertTrue(detail.contains("No setting was changed"), detail)
            XCTAssertTrue(
                detail.contains("set Menu 650 (DV Gateway) to Off on it"),
                detail
            )
            XCTAssertFalse(detail.contains("TN"))
        }

        XCTAssertFalse(controller.automaticAPRSDVGatewayRecoveryAvailable)
        XCTAssertEqual(core.closeCallCount, 0)
        XCTAssertTrue(controller.currentState.connection.isConnected)
        await controller.disconnect()
    }

    func testApprovedAPRSRecoveryReprovesRouteAndSameEndpointThenRetriesExactConfigOnce() async throws {
        let originalUSBDevice = AzimuthRadioDevice(
            id: "tty:/dev/cu.usbmodem101",
            name: "Kenwood TH-D75",
            connectionKind: .usb,
            connection: "USB-C"
        )
        let reenumeratedUSBDevice = AzimuthRadioDevice(
            id: "tty:/dev/cu.usbmodem301",
            name: originalUSBDevice.name,
            connectionKind: .usb,
            connection: originalUSBDevice.connection
        )
        let transport = IntegrationTestTransport(
            connectionKind: .usb,
            device: originalUSBDevice
        )
        transport.setDeviceOnNextSameRadioUSBRefresh(reenumeratedUSBDevice)
        transport.setSameRadioUSBRefreshResults([false, true])
        let firstCore = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(
                    detail: "current-mode refusal"
                ),
            ]
        )
        let recoveredCore = IntegrationTestCore(kissInterfaceRawValue: 0)
        let connector = IntegrationTestCoreConnector(
            cores: [firstCore, recoveredCore]
        )
        let answers = IntegrationTestRadioAnswers([.commands, .nothing, .commands])
        let recovery = IntegrationTestAPRSCurrentModeRecoveryOperation {
            AprsCurrentModeRecoveryResult(
                outcome: .alreadyOffCatReady,
                radioSerialNumber: "SYN00001",
                kissInterfaceRawValue: 0,
                dataBand: .b
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in answers.check() },
            recoverAPRSCurrentModeOverConnectedCAT: {
                core,
                serial,
                route in
                recovery.operation(
                    core: core,
                    expectedRadioSerialNumber: serial,
                    expectedKISSInterfaceRawValue: route
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        var configuration = APRSSessionConfiguration.receiveOnly
        configuration.stationCallsign = "N0CALL-7"
        configuration.path = "WIDE1-1"
        try await controller.connect()
        try await controller.refreshSettings()
        do {
            try await controller.startAPRS(configuration)
            XCTFail("The first start must retain an approved-recovery offer")
        } catch let error as RadioControllerError {
            XCTAssertEqual(error, .aprsDVGatewayRecoveryRequired)
        }

        try await controller.recoverDVGatewayAndRetryAPRS()

        XCTAssertEqual(recovery.callCount, 1)
        XCTAssertEqual(recovery.lastExpectedRadioSerialNumber, "SYN00001")
        XCTAssertEqual(recovery.lastExpectedKISSInterfaceRawValue, 0)
        XCTAssertEqual(firstCore.startAprsCallCount, 1)
        XCTAssertEqual(firstCore.closeCallCount, 1)
        XCTAssertEqual(recoveredCore.startAprsCallCount, 1)
        XCTAssertEqual(
            recoveredCore.lastAprsStartAuthority,
            .currentModeRecovery(
                expectedRadioSerialNumber: "SYN00001",
                expectedDataBand: .b
            )
        )
        XCTAssertEqual(connector.callCount, 2)
        XCTAssertEqual(
            answers.forms,
            [.everything, .onlyTheModel, .onlyTheModel],
            "A radio that restarts gets only the question for its model"
        )
        XCTAssertEqual(transport.sameRadioUSBRefreshCallCount, 3)
        XCTAssertEqual(transport.device, reenumeratedUSBDevice)
        XCTAssertEqual(transport.openCallCount, 3)
        XCTAssertEqual(controller.currentAPRSState.status.phase, .active)
        XCTAssertEqual(
            controller.currentAPRSState.status.configuration?.stationCallsign,
            "N0CALL-7"
        )
        XCTAssertEqual(
            controller.currentAPRSState.status.configuration?.path,
            "WIDE1-1"
        )
        XCTAssertTrue(controller.currentState.settingValues.isEmpty)
        XCTAssertFalse(controller.automaticAPRSDVGatewayRecoveryAvailable)
        await controller.disconnect()
    }

    func testApprovedBluetoothAPRSRecoveryRebindsExactEndpointBeforeReconnect() async throws {
        let baseTransport = IntegrationTestTransport(connectionKind: .bluetooth)
        let transport = IntegrationSameRadioTransport(
            base: baseTransport,
            knownQualifiedAddress: "00-11-22-33-44-55"
        )
        let firstCore = IntegrationTestCore(
            kissInterfaceRawValue: 1,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(
                    detail: "current-mode refusal"
                ),
            ]
        )
        let recoveredCore = IntegrationTestCore(kissInterfaceRawValue: 1)
        let connector = IntegrationTestCoreConnector(
            cores: [firstCore, recoveredCore]
        )
        let recovery = IntegrationTestAPRSCurrentModeRecoveryOperation {
            AprsCurrentModeRecoveryResult(
                outcome: .changedRadioRebooting,
                radioSerialNumber: "SYN00001",
                kissInterfaceRawValue: 1,
                dataBand: .b
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { coreTransport in
                try await connector.connect(transport: coreTransport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            recoverAPRSCurrentModeOverConnectedCAT: {
                core,
                serial,
                route in
                recovery.operation(
                    core: core,
                    expectedRadioSerialNumber: serial,
                    expectedKISSInterfaceRawValue: route
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        try await controller.connect()
        try await controller.refreshSettings()
        _ = try? await controller.startAPRS(.receiveOnly)

        try await controller.recoverDVGatewayAndRetryAPRS()

        XCTAssertEqual(recovery.callCount, 1)
        XCTAssertEqual(recovery.lastExpectedKISSInterfaceRawValue, 1)
        XCTAssertEqual(transport.bluetoothReconnectQualificationCount, 1)
        XCTAssertEqual(
            transport.lastBluetoothReconnectSerialNumber,
            "SYN00001"
        )
        XCTAssertEqual(baseTransport.openCallCount, 2)
        XCTAssertEqual(firstCore.closeCallCount, 1)
        XCTAssertEqual(recoveredCore.startAprsCallCount, 1)
        XCTAssertEqual(
            recoveredCore.lastAprsStartAuthority,
            .currentModeRecovery(
                expectedRadioSerialNumber: "SYN00001",
                expectedDataBand: .b
            )
        )
        XCTAssertEqual(controller.currentRadioSerialNumber, "SYN00001")
        XCTAssertEqual(controller.currentAPRSState.status.phase, .active)
        await controller.disconnect()
    }

    func testApprovedAPRSRecoveryStopsBeforeMutationWhenLiveMenu983RouteChanged() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let core = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(
                    detail: "current-mode refusal"
                ),
            ]
        )
        let recovery = IntegrationTestAPRSCurrentModeRecoveryOperation {
            throw AprsCurrentModeRecoveryError.KissInterfaceMismatch(
                expected: 0,
                actual: 1
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { _ in core },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            recoverAPRSCurrentModeOverConnectedCAT: {
                core,
                serial,
                route in
                recovery.operation(
                    core: core,
                    expectedRadioSerialNumber: serial,
                    expectedKISSInterfaceRawValue: route
                )
            },
            automaticCATRecoveryAvailable: true
        )
        try await controller.connect()
        try await controller.refreshSettings()
        _ = try? await controller.startAPRS(.receiveOnly)

        do {
            try await controller.recoverDVGatewayAndRetryAPRS()
            XCTFail("A live Menu 983 mismatch must stop before Menu 650")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected a route-qualified failure, got \(error)")
            }
            XCTAssertTrue(
                detail.contains(
                    "Menu 983 (KISS interface) is Bluetooth, but Azimuth is connected over USB."
                ),
                detail
            )
            XCTAssertTrue(detail.contains("No setting was changed"), detail)
            XCTAssertFalse(detail.contains("TN"))
        }

        XCTAssertEqual(recovery.callCount, 1)
        XCTAssertEqual(core.closeCallCount, 1)
        XCTAssertEqual(transport.openCallCount, 1)
        XCTAssertFalse(controller.automaticAPRSDVGatewayRecoveryAvailable)
        await controller.disconnect()
    }

    func testApprovedAPRSRecoveryRejectsUnexpectedReturnedRouteBeforeReconnect() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let firstCore = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(
                    detail: "current-mode refusal"
                ),
            ]
        )
        let recoveredCore = IntegrationTestCore(kissInterfaceRawValue: 0)
        let connector = IntegrationTestCoreConnector(cores: [firstCore, recoveredCore])
        let recovery = IntegrationTestAPRSCurrentModeRecoveryOperation {
            AprsCurrentModeRecoveryResult(
                outcome: .alreadyOffCatReady,
                radioSerialNumber: "SYN00001",
                kissInterfaceRawValue: 1,
                dataBand: .b
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { coreTransport in
                try await connector.connect(transport: coreTransport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            recoverAPRSCurrentModeOverConnectedCAT: { core, serial, route in
                recovery.operation(
                    core: core,
                    expectedRadioSerialNumber: serial,
                    expectedKISSInterfaceRawValue: route
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        try await controller.connect()
        try await controller.refreshSettings()
        _ = try? await controller.startAPRS(.receiveOnly)

        do {
            try await controller.recoverDVGatewayAndRetryAPRS()
            XCTFail("A route-changing result must not authorize the retry")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected a route-qualified failure, got \(error)")
            }
            XCTAssertTrue(detail.contains("Menu 650 (DV Gateway) was Off already"), detail)
            XCTAssertTrue(
                detail.contains(
                    "Menu 983 (KISS interface) is Bluetooth, but Azimuth is connected over USB."
                ),
                detail
            )
        }

        XCTAssertEqual(recovery.callCount, 1)
        XCTAssertEqual(connector.callCount, 1)
        XCTAssertEqual(recoveredCore.startAprsCallCount, 0)
        XCTAssertFalse(controller.automaticAPRSDVGatewayRecoveryAvailable)
        await controller.disconnect()
    }

    func testApprovedAPRSRecoveryRejectsDifferentCATRadioBeforeRetry() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let firstCore = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(
                    detail: "current-mode refusal"
                ),
            ]
        )
        let recoveredCore = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            radioSerialNumber: "FFFFFFFF"
        )
        let connector = IntegrationTestCoreConnector(cores: [firstCore, recoveredCore])
        let recovery = IntegrationTestAPRSCurrentModeRecoveryOperation {
            AprsCurrentModeRecoveryResult(
                outcome: .alreadyOffCatReady,
                radioSerialNumber: "SYN00001",
                kissInterfaceRawValue: 0,
                dataBand: .a
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { coreTransport in
                try await connector.connect(transport: coreTransport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            recoverAPRSCurrentModeOverConnectedCAT: { core, serial, route in
                recovery.operation(
                    core: core,
                    expectedRadioSerialNumber: serial,
                    expectedKISSInterfaceRawValue: route
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        try await controller.connect()
        try await controller.refreshSettings()
        _ = try? await controller.startAPRS(.receiveOnly)

        do {
            try await controller.recoverDVGatewayAndRetryAPRS()
            XCTFail("A different CAT AE identity must not reach the APRS retry")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected an identity-qualified failure, got \(error)")
            }
            XCTAssertTrue(detail.contains("Menu 650 (DV Gateway) was Off already"), detail)
            XCTAssertTrue(
                detail.contains("its serial number is FFFFFFFF, not SYN00001"),
                detail
            )
        }

        XCTAssertEqual(recovery.callCount, 1)
        XCTAssertEqual(connector.callCount, 2)
        XCTAssertEqual(recoveredCore.startAprsCallCount, 0)
        XCTAssertFalse(controller.automaticAPRSDVGatewayRecoveryAvailable)
        await controller.disconnect()
    }

    func testApprovedAPRSRecoverySecondCurrentModeRefusalDoesNotLoopPrompt() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let firstCore = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(detail: "first refusal"),
            ]
        )
        let recoveredCore = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(detail: "second refusal"),
            ]
        )
        let connector = IntegrationTestCoreConnector(
            cores: [firstCore, recoveredCore]
        )
        let recovery = IntegrationTestAPRSCurrentModeRecoveryOperation {
            AprsCurrentModeRecoveryResult(
                outcome: .alreadyOffCatReady,
                radioSerialNumber: "SYN00001",
                kissInterfaceRawValue: 0,
                dataBand: .a
            )
        }
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { transport in
                try await connector.connect(transport: transport)
            },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            recoverAPRSCurrentModeOverConnectedCAT: {
                core,
                serial,
                route in
                recovery.operation(
                    core: core,
                    expectedRadioSerialNumber: serial,
                    expectedKISSInterfaceRawValue: route
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        try await controller.connect()
        try await controller.refreshSettings()
        _ = try? await controller.startAPRS(.receiveOnly)

        do {
            try await controller.recoverDVGatewayAndRetryAPRS()
            XCTFail("The single retry must surface its second refusal")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected a dismiss-only retry failure, got \(error)")
            }
            XCTAssertTrue(detail.contains("Menu 650 (DV Gateway) was Off already"), detail)
            XCTAssertTrue(detail.contains("The radio refused KISS again"), detail)
            XCTAssertFalse(detail.contains("TN command"))
            XCTAssertFalse(detail.contains("TN 2,"))
        }

        XCTAssertEqual(recovery.callCount, 1)
        XCTAssertEqual(firstCore.startAprsCallCount, 1)
        XCTAssertEqual(recoveredCore.startAprsCallCount, 1)
        XCTAssertFalse(controller.automaticAPRSDVGatewayRecoveryAvailable)
        XCTAssertTrue(controller.currentState.connection.isConnected)
        XCTAssertEqual(controller.currentAPRSState.status.phase, .inactive)
        await controller.disconnect()
    }

    func testApprovedAPRSRecoveryCancellationBeforeGateReturnsNoMutationOutcome() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let core = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(detail: "first refusal"),
            ]
        )
        let recovery = IntegrationTestCancellableAPRSCurrentModeRecoveryOperation()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { _ in core },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            recoverAPRSCurrentModeOverConnectedCAT: {
                actor,
                serial,
                route in
                recovery.operation(
                    core: actor,
                    expectedRadioSerialNumber: serial,
                    expectedKISSInterfaceRawValue: route
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        try await controller.connect()
        try await controller.refreshSettings()
        _ = try? await controller.startAPRS(.receiveOnly)

        let recoveryTask = Task {
            try await controller.recoverDVGatewayAndRetryAPRS()
        }
        try await waitUntil { recovery.hasStarted }
        recoveryTask.cancel()

        do {
            try await recoveryTask.value
            XCTFail("Pre-gate cancellation must stop approved recovery")
        } catch is CancellationError {
            // The typed native cancellation proves that no mutation outcome
            // crossed the persistent-setting gate.
        } catch {
            XCTFail("Expected cancellation before mutation, got \(error)")
        }

        XCTAssertTrue(recovery.cancellationObserved)
        XCTAssertEqual(core.closeCallCount, 1)
        XCTAssertEqual(transport.openCallCount, 1)
        XCTAssertFalse(controller.automaticAPRSDVGatewayRecoveryAvailable)
        await controller.disconnect()
    }

    func testLateCancellationWaitsForTruthfulApprovedAPRSRecoveryOutcome() async throws {
        let transport = IntegrationTestTransport(connectionKind: .usb)
        let core = IntegrationTestCore(
            kissInterfaceRawValue: 0,
            aprsStartErrors: [
                AutomationError.AprsCurrentModeUnavailable(detail: "first refusal"),
            ]
        )
        let recovery = IntegrationTestBlockingAPRSCurrentModeRecoveryOperation()
        let controller = try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { _ in core },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) },
            recoverAPRSCurrentModeOverConnectedCAT: {
                actor,
                serial,
                route in
                recovery.operation(
                    core: actor,
                    expectedRadioSerialNumber: serial,
                    expectedKISSInterfaceRawValue: route
                )
            },
            automaticCATRecoveryAvailable: true,
            catRecoveryWindow: .seconds(1),
            catRecoveryPollInterval: .milliseconds(1)
        )
        try await controller.connect()
        try await controller.refreshSettings()
        _ = try? await controller.startAPRS(.receiveOnly)

        let recoveryTask = Task {
            try await controller.recoverDVGatewayAndRetryAPRS()
        }
        try await waitUntil { recovery.hasStarted }
        recoveryTask.cancel()
        try await waitUntil { recovery.cancellationObserved }
        XCTAssertFalse(recovery.hasFinished)
        recovery.complete(outcome: .changedRadioRebooting)

        do {
            try await recoveryTask.value
            XCTFail("Late cancellation must preserve the completed outcome")
        } catch let error as RadioControllerError {
            guard case .operationFailed(let detail) = error else {
                return XCTFail("Expected a truthful completed outcome, got \(error)")
            }
            XCTAssertTrue(detail.contains("Menu 650 (DV Gateway) is now Off"), detail)
            XCTAssertTrue(detail.contains("You stopped before this was finished"), detail)
        }

        XCTAssertTrue(recovery.hasFinished)
        XCTAssertEqual(core.closeCallCount, 1)
        XCTAssertEqual(transport.openCallCount, 1)
        await controller.disconnect()
    }

    func testAPRSStopAutomationRestorationFailureDoesNotReadTerminatedCore() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()

        var configuration = APRSSessionConfiguration.receiveOnly
        configuration.stationCallsign = "N0CALL-7"
        try await controller.startAPRS(configuration)

        let settingsBeforeStop = core.settingReadCallCount
        let stopTask = Task { try await controller.stopAPRS() }
        try await waitUntil { core.stopAprsCallCount == 1 }
        core.failAprsStop(
            AutomationError.AutomationRestoration(
                operation: "the end of APRS",
                completed: false,
                detail: "the radio gave no answer"
            )
        )

        do {
            try await stopTask.value
            XCTFail("A failed automation restoration must fail APRS stop")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("the radio gave no answer"))
        }

        XCTAssertEqual(
            core.settingReadCallCount,
            settingsBeforeStop,
            "A terminal core restoration failure must not trigger a guaranteed-dead settings read"
        )
        guard case .failed(let message) = controller.currentState.connection else {
            return XCTFail("The failed-closed Rust actor must transition the connection to failed")
        }
        XCTAssertEqual(
            message,
            "After the end of APRS, Azimuth could not check the radio: the radio gave no answer. The connection has ended. Connect again."
        )
    }

    func testNonterminalAPRSStopFailureStillAttemptsCATWorkspaceRecovery() async throws {
        let transport = IntegrationTestTransport()
        let core = IntegrationTestCore()
        let controller = try makeController(transport: transport, core: core)
        try await controller.connect()
        try await controller.refreshSettings()

        try await controller.startAPRS(.receiveOnly)
        let settingsBeforeStop = core.settingReadCallCount
        let stopTask = Task { try await controller.stopAPRS() }
        try await waitUntil { core.stopAprsCallCount == 1 }
        core.failAprsStop(
            AutomationError.AprsOperation(detail: "The stop request was rejected")
        )

        do {
            try await stopTask.value
            XCTFail("The rejected APRS stop must remain visible")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("stop request was rejected"))
        }

        XCTAssertEqual(
            core.settingReadCallCount,
            settingsBeforeStop,
            "A nonterminal APRS error must restore the CAT workspace without a hidden MCP read"
        )
        XCTAssertTrue(controller.currentState.connection.isConnected)
        await controller.disconnect()
    }

    func testAPRSAdapterPreservesExactBytesAndMergesIncrementalRowsOnce() throws {
        let configuration = AprsSessionConfig(
            stationCallsign: "N0CALL-7",
            path: "WIDE1-1",
            dataRate: .bps1200,
            symbolTable: "/",
            symbolCode: ">",
            txDelay10ms: 50,
            persistence: 128,
            slotTime10ms: 10,
            txTail10ms: 3,
            fullDuplex: false
        )
        let firstRecord = IntegrationTestCore.aprsActivity(
            sequence: 41,
            rawAx25: Data([0x82, 0xA0, 0xA4, 0xA6, 0x40, 0x40, 0x60])
        )
        let status = AprsSessionStatus(
            phase: .active,
            sessionId: 9,
            startedAtUnixMs: 1_722_515_040_125,
            configuration: configuration,
            receivedPackets: 1,
            transmittedPackets: 0,
            decodeFailures: 0,
            droppedActivities: 0,
            lastError: nil
        )
        let first = AzimuthCoreAPRSAdapter.operationalState(
            AprsOperationalSnapshot(
                status: status,
                activities: [firstRecord],
                stations: [],
                latestSequence: 41,
                historyTruncated: false
            )
        )
        let merged = AzimuthCoreAPRSAdapter.operationalState(
            AprsOperationalSnapshot(
                status: status,
                activities: [
                    firstRecord,
                    IntegrationTestCore.aprsActivity(
                        sequence: 42,
                        rawAx25: Data([0x03, 0xF0, 0x21])
                    ),
                ],
                stations: [],
                latestSequence: 42,
                historyTruncated: false
            ),
            retaining: first
        )

        XCTAssertEqual(merged.activities.map(\.sequence), [41, 42])
        XCTAssertEqual(merged.activities.first?.rawAX25, firstRecord.rawAx25)
        let firstTimestamp = try XCTUnwrap(
            merged.activities.first?.timestamp.timeIntervalSince1970
        )
        XCTAssertEqual(
            firstTimestamp,
            1_722_515_040.125,
            accuracy: 0.000_1
        )
        XCTAssertEqual(merged.latestSequence, 42)
        var journal = merged
        journal.activities.append(AzimuthCoreAPRSAdapter.activity(
            IntegrationTestCore.aprsActivity(
                sequence: 43, rawAx25: Data(), direction: .system, kind: .session
            )
        ))
        XCTAssertEqual(journal.latestSessionPacket?.sequence, 42)
        let station = APRSStation(
            callsign: "N0CALL-7", lastHeard: Date(), packetCount: 2,
            latitude: nil, longitude: nil, speedKnots: nil, courseDegrees: nil, path: [], latestSummary: ""
        )
        journal.activities.append(AzimuthCoreAPRSAdapter.activity(
            IntegrationTestCore.aprsActivity(sequence: 44, rawAx25: Data(), direction: .tx)
        ))
        XCTAssertEqual(journal.positionHistory(for: station).map(\.sequence), [41, 42])
        journal.status.sessionID = 10
        XCTAssertNil(journal.latestSessionPacket)
    }

    private func makeController(
        transport: IntegrationTestTransport,
        core: IntegrationTestCore
    ) throws -> AzimuthLiveRadioController {
        try AzimuthLiveRadioController(
            transport: transport,
            connectCore: { _ in core },
            makeLinkCheck: { _ in IntegrationTestLinkCheck(.commands) }
        )
    }

    private func waitUntil(
        timeoutNanoseconds: UInt64 = 1_000_000_000,
        condition: @escaping @MainActor () -> Bool
    ) async throws {
        let started = ContinuousClock.now
        while !condition() {
            if ContinuousClock.now - started > .nanoseconds(Int64(timeoutNanoseconds)) {
                XCTFail("Timed out waiting for asynchronous controller state")
                return
            }
            try await Task.sleep(nanoseconds: 5_000_000)
        }
    }
}

private final class IntegrationTestCoreConnector: @unchecked Sendable {
    private let lock = NSLock()
    private var cores: [IntegrationTestCore]
    private var calls = 0

    init(core: IntegrationTestCore) {
        cores = [core]
    }

    init(cores: [IntegrationTestCore]) {
        precondition(!cores.isEmpty)
        self.cores = cores
    }

    var callCount: Int { lock.withLock { calls } }

    func connect(transport: ByteTransport) async throws -> any AutomationControllerProtocol {
        _ = transport
        return lock.withLock {
            calls += 1
            if cores.count == 1 { return cores[0] }
            return cores.removeFirst()
        }
    }
}

/// A check of the connection that finds what the test says.
final class IntegrationTestLinkCheck: RadioLinkCheckProtocol, @unchecked Sendable {
    /// What the controller asks the radio.
    enum Form: Equatable, Sendable {
        case everything
        case onlyTheModel
        case whichRadio
    }

    private let answer: @Sendable (Form) throws -> RadioAnswer
    private let identity: @Sendable () throws -> RadioIdentity

    init(_ answer: RadioAnswer) {
        self.answer = { _ in answer }
        identity = { throw RadioLinkCheckError.IdentityUnavailable(detail: "not expected") }
    }

    init(
        _ answer: @escaping @Sendable (Form) throws -> RadioAnswer,
        identity: @escaping @Sendable () throws -> RadioIdentity
    ) {
        self.answer = answer
        self.identity = identity
    }

    func cancel() {}
    func run() async throws -> RadioAnswer { try answer(.everything) }
    func takesCommands() async throws -> Bool { try answer(.onlyTheModel) == .commands }
    func identify() async throws -> RadioIdentity { try identity() }
}

/// What a radio says about itself. A firmware is one that Azimuth refuses.
private func radioIdentity(
    _ serialNumber: String,
    bluetoothOn: Bool = true,
    firmware: String? = nil
) -> RadioIdentity {
    RadioIdentity(
        serialNumber: serialNumber,
        bluetoothOn: bluetoothOn,
        unsupportedFirmware: firmware.map {
            UnsupportedFirmware(actual: $0, required: "1.03.AZM")
        }
    )
}

/// The answers of a radio, one for each check. At `nil`, and after the last
/// one, the connection fails. `identity` is the radio that takes commands.
private final class IntegrationTestRadioAnswers: @unchecked Sendable {
    private let lock = NSLock()
    private var remaining: [RadioAnswer?]
    private var asked: [IntegrationTestLinkCheck.Form] = []
    private let identity: RadioIdentity

    init(
        _ answers: [RadioAnswer?],
        identity: RadioIdentity = radioIdentity("SYN00001")
    ) {
        remaining = answers
        self.identity = identity
    }

    /// What the controller asked in each check.
    var forms: [IntegrationTestLinkCheck.Form] { lock.withLock { asked } }

    func check() -> IntegrationTestLinkCheck {
        IntegrationTestLinkCheck { [self] form in
            try lock.withLock {
                asked.append(form)
                guard !remaining.isEmpty, let answer = remaining.removeFirst() else {
                    throw RadioLinkCheckError.ConnectionFailed(detail: "the port is gone")
                }
                return answer
            }
        } identity: { [self] in
            lock.withLock {
                asked.append(.whichRadio)
                return identity
            }
        }
    }
}

/// A check that ends when the test releases it. After `cancel` it ends as the
/// one of the core does.
private final class IntegrationTestBlockingLinkCheck: RadioLinkCheckProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var started = false
    private var cancelled = false
    private var finished = false
    private var continuation: CheckedContinuation<Void, Never>?

    var hasStarted: Bool { lock.withLock { started } }
    var cancellationObserved: Bool { lock.withLock { cancelled } }
    var hasFinished: Bool { lock.withLock { finished } }

    func cancel() {
        lock.withLock { cancelled = true }
    }

    func run() async throws -> RadioAnswer {
        await withCheckedContinuation { continuation in
            lock.withLock {
                self.continuation = continuation
                started = true
            }
        }
        let wasCancelled = lock.withLock {
            finished = true
            return cancelled
        }
        if wasCancelled { throw RadioLinkCheckError.Cancelled }
        return .commands
    }

    func takesCommands() async throws -> Bool { try await run() == .commands }

    func identify() async throws -> RadioIdentity {
        _ = try await run()
        return radioIdentity("SYN00001")
    }

    func release() {
        let pending = lock.withLock {
            let pending = continuation
            continuation = nil
            return pending
        }
        pending?.resume()
    }
}

private final class IntegrationTestCATRecovery: AzimuthCATRecoveryOperation, @unchecked Sendable {
    private let lock = NSLock()
    private var calls = 0
    private var expectedSerialNumber: String?
    private var qualifiedBluetoothAddress: String?

    var callCount: Int { lock.withLock { calls } }
    var lastExpectedSerialNumber: String? { lock.withLock { expectedSerialNumber } }
    var lastQualifiedBluetoothAddress: String? {
        lock.withLock { qualifiedBluetoothAddress }
    }

    func operation(
        _ serialNumber: String,
        qualifiedBluetoothAddress: String? = nil
    ) -> any AzimuthCATRecoveryOperation {
        lock.withLock {
            expectedSerialNumber = serialNumber
            self.qualifiedBluetoothAddress = qualifiedBluetoothAddress
        }
        return self
    }

    func cancel() {}

    func run() async throws -> DvGatewayRecoveryOutcome {
        lock.withLock {
            calls += 1
        }
        return .changedRadioRebooting
    }
}

private final class IntegrationTestDvGatewayUsbRouting:
    AzimuthDvGatewayUsbRoutingOperation,
    @unchecked Sendable
{
    private let lock = NSLock()
    private let result: Result<DvGatewayUsbRoutingOutcome, DvGatewayUsbRoutingError>
    private var serialNumbers: [String] = []

    init(
        _ result: Result<DvGatewayUsbRoutingOutcome, DvGatewayUsbRoutingError> =
            .success(.changedRadioRebooting)
    ) {
        self.result = result
    }

    /// Serial number of the radio that each operation could change.
    var radios: [String] { lock.withLock { serialNumbers } }

    func operation(
        transport: ByteTransport,
        radioSerialNumber: String
    ) -> any AzimuthDvGatewayUsbRoutingOperation {
        _ = transport
        lock.withLock { serialNumbers.append(radioSerialNumber) }
        return self
    }

    func cancel() {}

    func run() async throws -> DvGatewayUsbRoutingOutcome { try result.get() }
}

private final class IntegrationTestCatDisableOperation:
    AzimuthDvGatewayCatDisableOperation,
    @unchecked Sendable
{
    private let lock = NSLock()
    private let body: @Sendable () throws -> DvGatewayCatDisableResult
    private var calls = 0
    private var expectedRadioSerialNumber: String?

    init(body: @escaping @Sendable () throws -> DvGatewayCatDisableResult) {
        self.body = body
    }

    var callCount: Int { lock.withLock { calls } }
    var lastExpectedRadioSerialNumber: String? {
        lock.withLock { expectedRadioSerialNumber }
    }

    func operation(
        core: any AutomationControllerProtocol,
        expectedRadioSerialNumber: String
    ) -> any AzimuthDvGatewayCatDisableOperation {
        _ = core
        lock.withLock {
            self.expectedRadioSerialNumber = expectedRadioSerialNumber
        }
        return self
    }

    func cancel() {}

    func run() async throws -> DvGatewayCatDisableResult {
        lock.withLock { calls += 1 }
        return try body()
    }
}

private final class IntegrationTestAPRSCurrentModeRecoveryOperation:
    AzimuthAPRSCurrentModeRecoveryOperation,
    @unchecked Sendable
{
    private let lock = NSLock()
    private let body: @Sendable () throws -> AprsCurrentModeRecoveryResult
    private var calls = 0
    private var expectedRadioSerialNumber: String?
    private var expectedKISSInterfaceRawValue: UInt8?

    init(
        body: @escaping @Sendable () throws -> AprsCurrentModeRecoveryResult
    ) {
        self.body = body
    }

    var callCount: Int { lock.withLock { calls } }
    var lastExpectedRadioSerialNumber: String? {
        lock.withLock { expectedRadioSerialNumber }
    }
    var lastExpectedKISSInterfaceRawValue: UInt8? {
        lock.withLock { expectedKISSInterfaceRawValue }
    }

    func operation(
        core: any AutomationControllerProtocol,
        expectedRadioSerialNumber: String,
        expectedKISSInterfaceRawValue: UInt8
    ) -> any AzimuthAPRSCurrentModeRecoveryOperation {
        _ = core
        lock.withLock {
            self.expectedRadioSerialNumber = expectedRadioSerialNumber
            self.expectedKISSInterfaceRawValue = expectedKISSInterfaceRawValue
        }
        return self
    }

    func cancel() {}

    func run() async throws -> AprsCurrentModeRecoveryResult {
        lock.withLock { calls += 1 }
        return try body()
    }
}

private final class IntegrationTestBlockingAPRSCurrentModeRecoveryOperation:
    AzimuthAPRSCurrentModeRecoveryOperation,
    @unchecked Sendable
{
    private let lock = NSLock()
    private var started = false
    private var cancelled = false
    private var finished = false
    private var continuation:
        CheckedContinuation<AprsCurrentModeRecoveryResult, Never>?

    var hasStarted: Bool { lock.withLock { started } }
    var cancellationObserved: Bool { lock.withLock { cancelled } }
    var hasFinished: Bool { lock.withLock { finished } }

    func operation(
        core: any AutomationControllerProtocol,
        expectedRadioSerialNumber: String,
        expectedKISSInterfaceRawValue: UInt8
    ) -> any AzimuthAPRSCurrentModeRecoveryOperation {
        _ = core
        _ = expectedRadioSerialNumber
        _ = expectedKISSInterfaceRawValue
        return self
    }

    func cancel() {
        lock.withLock { cancelled = true }
    }

    func run() async throws -> AprsCurrentModeRecoveryResult {
        let result = await withCheckedContinuation { continuation in
            lock.withLock {
                self.continuation = continuation
                started = true
            }
        }
        lock.withLock { finished = true }
        return result
    }

    func complete(
        outcome: DvGatewayRecoveryOutcome = .changedRadioRebooting
    ) {
        let pending = lock.withLock {
            let pending = continuation
            continuation = nil
            return pending
        }
        pending?.resume(
            returning: AprsCurrentModeRecoveryResult(
                outcome: outcome,
                radioSerialNumber: "SYN00001",
                kissInterfaceRawValue: 0,
                dataBand: .a
            )
        )
    }
}

private final class IntegrationTestCancellableAPRSCurrentModeRecoveryOperation:
    AzimuthAPRSCurrentModeRecoveryOperation,
    @unchecked Sendable
{
    private let lock = NSLock()
    private var started = false
    private var cancelled = false
    private var continuation:
        CheckedContinuation<AprsCurrentModeRecoveryResult, Error>?

    var hasStarted: Bool { lock.withLock { started } }
    var cancellationObserved: Bool { lock.withLock { cancelled } }

    func operation(
        core: any AutomationControllerProtocol,
        expectedRadioSerialNumber: String,
        expectedKISSInterfaceRawValue: UInt8
    ) -> any AzimuthAPRSCurrentModeRecoveryOperation {
        _ = core
        _ = expectedRadioSerialNumber
        _ = expectedKISSInterfaceRawValue
        return self
    }

    func cancel() {
        let pending = lock.withLock {
            cancelled = true
            let pending = continuation
            continuation = nil
            return pending
        }
        pending?.resume(throwing: AprsCurrentModeRecoveryError.Cancelled)
    }

    func run() async throws -> AprsCurrentModeRecoveryResult {
        try await withCheckedThrowingContinuation { continuation in
            lock.withLock {
                self.continuation = continuation
                started = true
            }
        }
    }
}

private final class IntegrationTestBlockingCatDisableOperation:
    AzimuthDvGatewayCatDisableOperation,
    @unchecked Sendable
{
    private let lock = NSLock()
    private var started = false
    private var cancelled = false
    private var finished = false
    private var expectedRadioSerialNumber: String?
    private var continuation: CheckedContinuation<DvGatewayCatDisableResult, Never>?

    var hasStarted: Bool { lock.withLock { started } }
    var cancellationObserved: Bool { lock.withLock { cancelled } }
    var hasFinished: Bool { lock.withLock { finished } }
    var lastExpectedRadioSerialNumber: String? {
        lock.withLock { expectedRadioSerialNumber }
    }

    func operation(
        core: any AutomationControllerProtocol,
        expectedRadioSerialNumber: String
    ) -> any AzimuthDvGatewayCatDisableOperation {
        _ = core
        lock.withLock {
            self.expectedRadioSerialNumber = expectedRadioSerialNumber
        }
        return self
    }

    func cancel() {
        lock.withLock { cancelled = true }
    }

    func run() async throws -> DvGatewayCatDisableResult {
        let result = await withCheckedContinuation { continuation in
            lock.withLock {
                self.continuation = continuation
                started = true
            }
        }
        lock.withLock { finished = true }
        return result
    }

    func complete() {
        let pending = lock.withLock {
            let pending = continuation
            continuation = nil
            return pending
        }
        pending?.resume(
            returning: DvGatewayCatDisableResult(
                outcome: .changedRadioRebooting,
                radioSerialNumber: "SYN00001"
            )
        )
    }
}

private final class IntegrationTestCallCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var calls = 0

    var callCount: Int { lock.withLock { calls } }

    func record() {
        lock.withLock { calls += 1 }
    }
}

private final class IntegrationTestBluetoothRecoveryAuthorization: @unchecked Sendable {
    enum Behavior: Sendable {
        case denied
        case blocked
    }

    let started: AsyncStream<Void>

    private let lock = NSLock()
    private let behavior: Behavior
    private let startedContinuation: AsyncStream<Void>.Continuation
    private var calls = 0

    init(_ behavior: Behavior) {
        self.behavior = behavior
        var continuation: AsyncStream<Void>.Continuation!
        started = AsyncStream { continuation = $0 }
        startedContinuation = continuation
    }

    var callCount: Int { lock.withLock { calls } }

    func authorize() async throws {
        lock.withLock { calls += 1 }
        startedContinuation.yield(())
        switch behavior {
        case .denied:
            throw AzimuthBluetoothAuthorizationError.denied
        case .blocked:
            try await Task.sleep(for: .seconds(60))
        }
    }
}

private final class IntegrationTestBlockingCATRecovery: AzimuthCATRecoveryOperation, @unchecked Sendable {
    private let lock = NSLock()
    private var started = false
    private var cancelled = false
    private var finished = false
    private var continuation: CheckedContinuation<DvGatewayRecoveryOutcome, Never>?

    var hasStarted: Bool { lock.withLock { started } }
    var cancellationObserved: Bool { lock.withLock { cancelled } }
    var hasFinished: Bool { lock.withLock { finished } }

    func operation(_ serialNumber: String) -> any AzimuthCATRecoveryOperation {
        _ = serialNumber
        return self
    }

    func cancel() {
        lock.withLock { cancelled = true }
    }

    func run() async throws -> DvGatewayRecoveryOutcome {
        let outcome = await withCheckedContinuation { continuation in
            lock.withLock {
                self.continuation = continuation
                started = true
            }
        }
        lock.withLock { finished = true }
        return outcome
    }

    func complete() {
        let pending = lock.withLock {
            let pending = continuation
            continuation = nil
            return pending
        }
        pending?.resume(returning: .changedRadioRebooting)
    }
}

private final class IntegrationTestImmediateCATRecoveryOperation:
    AzimuthCATRecoveryOperation,
    @unchecked Sendable
{
    private let body: @Sendable () throws -> DvGatewayRecoveryOutcome

    init(body: @escaping @Sendable () throws -> DvGatewayRecoveryOutcome) {
        self.body = body
    }

    func cancel() {}

    func run() async throws -> DvGatewayRecoveryOutcome {
        try body()
    }
}

final class IntegrationTestTransport:
    AzimuthRadioTransport,
    AzimuthSameRadioUSBRefreshing,
    @unchecked Sendable
{
    private let lock = NSLock()
    private var holdsNextStateRequest = false
    private var heldStateRequest: CheckedContinuation<AzimuthRadioTransportState, Never>?
    private var selectedDevice: AzimuthRadioDevice
    private var deviceOnNextSameRadioUSBRefresh: AzimuthRadioDevice?
    private var sameRadioUSBRefreshResults: [Bool] = []
    private var serialNumber: String?
    private var currentState: AzimuthRadioTransportState = .disconnected
    private var opens = 0
    private var closes = 0
    private var sameRadioUSBRefreshes = 0
    private var serialNumberByOpen: [Int: String] = [:]
    private var blockedOpenCall: Int?
    private var openIsBlocked = false
    private var shouldBlockNextClose = false
    private var blockedCloseContinuation: CheckedContinuation<Void, Never>?
    private var registryEntryID: UInt64?
    private var registryEntryIDByAccess: [Int: UInt64] = [:]
    private var registryEntryIDAccesses = 0

    init(
        hardwareSerialNumber: String? = "SYN00001",
        connectionKind: AzimuthRadioConnectionKind = .usb,
        device: AzimuthRadioDevice? = nil
    ) {
        if let device {
            selectedDevice = device
        } else {
            selectedDevice = switch connectionKind {
            case .usb: .thD75USBC
            case .bluetooth: AzimuthRadioDevice(
                id: "bluetooth:00-11-22-33-44-55",
                name: "Kenwood TH-D75",
                connectionKind: .bluetooth,
                connection: "Bluetooth"
            )
            }
        }
        serialNumber = hardwareSerialNumber
        registryEntryID = selectedDevice.connectionKind == .usb ? 0x1001 : nil
    }

    var device: AzimuthRadioDevice { lock.withLock { selectedDevice } }

    var hardwareSerialNumber: String? { lock.withLock { serialNumber } }

    var macOSUSBDeviceRegistryEntryID: UInt64? {
        get async {
            lock.withLock {
                registryEntryIDAccesses += 1
                if let scheduled = registryEntryIDByAccess.removeValue(
                    forKey: registryEntryIDAccesses
                ) {
                    registryEntryID = scheduled
                }
                return registryEntryID
            }
        }
    }

    func setMacOSUSBDeviceRegistryEntryID(
        _ value: UInt64,
        onAccess access: Int
    ) {
        lock.withLock { registryEntryIDByAccess[access] = value }
    }

    func setHardwareSerialNumber(_ value: String?) {
        lock.withLock { serialNumber = value }
    }

    func setHardwareSerialNumber(_ value: String, onOpen openCall: Int) {
        lock.withLock { serialNumberByOpen[openCall] = value }
    }

    func setDeviceOnNextSameRadioUSBRefresh(_ value: AzimuthRadioDevice) {
        lock.withLock { deviceOnNextSameRadioUSBRefresh = value }
    }

    func setSameRadioUSBRefreshResults(_ values: [Bool]) {
        lock.withLock { sameRadioUSBRefreshResults = values }
    }

    var openCallCount: Int { lock.withLock { opens } }
    var closeCallCount: Int { lock.withLock { closes } }
    var sameRadioUSBRefreshCallCount: Int {
        lock.withLock { sameRadioUSBRefreshes }
    }
    var hasBlockedClose: Bool { lock.withLock { blockedCloseContinuation != nil } }
    var hasBlockedOpen: Bool { lock.withLock { openIsBlocked } }

    func blockOpen(call: Int) {
        lock.withLock { blockedOpenCall = call }
    }

    func blockNextClose() {
        lock.withLock { shouldBlockNextClose = true }
    }

    func releaseBlockedClose() {
        let continuation = lock.withLock {
            let continuation = blockedCloseContinuation
            blockedCloseContinuation = nil
            return continuation
        }
        continuation?.resume()
    }

    var state: AzimuthRadioTransportState {
        get async {
            let shouldHold = lock.withLock {
                defer { holdsNextStateRequest = false }
                return holdsNextStateRequest
            }
            guard shouldHold else { return lock.withLock { currentState } }
            return await withCheckedContinuation { continuation in
                lock.withLock { heldStateRequest = continuation }
            }
        }
    }

    /// Let the next question for the state wait for `answerStateRequest`.
    func holdNextStateRequest() {
        lock.withLock { holdsNextStateRequest = true }
    }

    var isHoldingStateRequest: Bool { lock.withLock { heldStateRequest != nil } }

    func answerStateRequest(_ state: AzimuthRadioTransportState) {
        let request = lock.withLock {
            defer { heldStateRequest = nil }
            return heldStateRequest
        }
        request?.resume(returning: state)
    }

    var stateStream: AsyncStream<AzimuthRadioTransportState> {
        AsyncStream { continuation in
            continuation.yield(lock.withLock { currentState })
            continuation.finish()
        }
    }

    func open() async throws {
        let shouldBlock = lock.withLock { () -> Bool in
            opens += 1
            if let scheduledSerialNumber = serialNumberByOpen.removeValue(forKey: opens) {
                serialNumber = scheduledSerialNumber
            }
            let shouldBlock = blockedOpenCall == opens
            if shouldBlock {
                blockedOpenCall = nil
                openIsBlocked = true
                currentState = .connecting
            }
            return shouldBlock
        }
        if shouldBlock {
            defer { lock.withLock { openIsBlocked = false } }
            try await Task.sleep(for: .seconds(60))
        }
        lock.withLock { currentState = .connected }
    }

    func close() async {
        let shouldBlock = lock.withLock {
            closes += 1
            currentState = .disconnected
            let shouldBlock = shouldBlockNextClose
            shouldBlockNextClose = false
            return shouldBlock
        }
        if shouldBlock {
            await withCheckedContinuation { continuation in
                lock.withLock { blockedCloseContinuation = continuation }
            }
        }
    }

    func setBaudRate(baud: UInt32) throws {}
    func write(_ bytes: [UInt8]) async throws {}
    func read(maxBytes: Int) async throws -> [UInt8] { [] }

    func refreshSelectedUSBForSameRadioRecovery() async throws -> Bool {
        lock.withLock {
            sameRadioUSBRefreshes += 1
            if !sameRadioUSBRefreshResults.isEmpty,
               !sameRadioUSBRefreshResults.removeFirst() {
                return false
            }
            if let replacement = deviceOnNextSameRadioUSBRefresh {
                selectedDevice = replacement
                deviceOnNextSameRadioUSBRefresh = nil
            }
            return selectedDevice.connectionKind == .usb
        }
    }
}

private final class IntegrationIFDSPGatewayRecoveryTransport:
    AzimuthRadioTransport,
    AzimuthSameRadioBluetoothSelecting,
    AzimuthBluetoothMMDVMUSBSelecting,
    AzimuthIFDSPUSBSelecting,
    @unchecked Sendable
{
    private let lock = NSLock()
    private let base = IntegrationTestTransport(connectionKind: .bluetooth)
    private let soleUSBAvailable: Bool
    private let ifDSPUSBSerialNumber: String?
    private var selectedDevice = AzimuthRadioDevice(
        id: "bluetooth:00-11-22-33-44-55",
        name: "Kenwood TH-D75",
        connectionKind: .bluetooth,
        connection: "Bluetooth"
    )
    private var retainedIFDSPContext = false
    private var usbAvailabilityChecks = 0
    private var usbSelections = 0
    private var reconnectSerialNumber: String?
    private var blockNextIFDSPRetain = false
    private var ifDSPRetainStarted = false
    private var ifDSPRetainContinuation: CheckedContinuation<Void, Never>?

    init(
        soleUSBAvailable: Bool = true,
        ifDSPUSBSerialNumber: String? = "SYN00001"
    ) {
        self.soleUSBAvailable = soleUSBAvailable
        self.ifDSPUSBSerialNumber = ifDSPUSBSerialNumber
    }

    var usbAvailabilityCheckCount: Int {
        lock.withLock { usbAvailabilityChecks }
    }

    var lastReconnectSerialNumber: String? {
        lock.withLock { reconnectSerialNumber }
    }

    var usbSelectionCount: Int { lock.withLock { usbSelections } }
    var retainedIFDSPHandoff: Bool { lock.withLock { retainedIFDSPContext } }
    var hasBlockedIFDSPRetain: Bool { lock.withLock { ifDSPRetainStarted } }

    func blockNextIFDSPRetainCall() {
        lock.withLock { blockNextIFDSPRetain = true }
    }

    func releaseBlockedIFDSPRetainCall() {
        let pending = lock.withLock {
            let pending = ifDSPRetainContinuation
            ifDSPRetainContinuation = nil
            return pending
        }
        pending?.resume()
    }

    var device: AzimuthRadioDevice { lock.withLock { selectedDevice } }
    var state: AzimuthRadioTransportState { get async { await base.state } }
    var stateStream: AsyncStream<AzimuthRadioTransportState> { base.stateStream }
    var hardwareSerialNumber: String? {
        get async {
            lock.withLock {
                selectedDevice.connectionKind == .usb
                    ? ifDSPUSBSerialNumber
                    : base.hardwareSerialNumber
            }
        }
    }
    var macOSUSBDeviceRegistryEntryID: UInt64? {
        get async {
            lock.withLock {
                selectedDevice.connectionKind == .usb ? 0x2002 : nil
            }
        }
    }

    func open() async throws { try await base.open() }
    func close() async { await base.close() }
    func setBaudRate(baud: UInt32) throws { try base.setBaudRate(baud: baud) }
    func write(_ bytes: [UInt8]) async throws { try await base.write(bytes) }
    func read(maxBytes: Int) async throws -> [UInt8] {
        try await base.read(maxBytes: maxBytes)
    }

    func selectBluetoothForSameRadio(expectedSerialNumber: String) async throws {
        _ = expectedSerialNumber
    }

    func knownQualifiedBluetoothAddress(
        expectedSerialNumber: String
    ) async throws -> String? {
        _ = expectedSerialNumber
        return nil
    }

    func selectUSBForRecovery(expectedSerialNumber: String) async throws {
        _ = expectedSerialNumber
    }

    func qualifySelectedBluetoothForReconnect(
        expectedSerialNumber: String
    ) async throws {
        lock.withLock { reconnectSerialNumber = expectedSerialNumber }
    }

    func hasSoleVerifiedUSBEndpoint() async throws -> Bool {
        soleUSBAvailable
    }

    func retainSoleIFDSPUSBEndpoint() async throws -> Bool {
        let shouldBlock = lock.withLock { () -> Bool in
            usbAvailabilityChecks += 1
            let shouldBlock = blockNextIFDSPRetain
            blockNextIFDSPRetain = false
            return shouldBlock
        }
        if shouldBlock {
            await withCheckedContinuation { continuation in
                lock.withLock {
                    ifDSPRetainStarted = true
                    ifDSPRetainContinuation = continuation
                }
            }
        }
        return lock.withLock {
            retainedIFDSPContext = soleUSBAvailable
            return soleUSBAvailable
        }
    }

    func selectRetainedIFDSPUSBEndpoint() async throws -> Bool {
        lock.withLock {
            guard retainedIFDSPContext, soleUSBAvailable else { return false }
            selectedDevice = .thD75USBC
            usbSelections += 1
            return true
        }
    }

    func finishRetainedIFDSPUSBHandoff() async {
        lock.withLock { retainedIFDSPContext = false }
    }

    func selectSoleUSBForBluetoothMMDVM() async throws {}

    func selectOriginalBluetoothAfterUSBRouting(
        expectedSerialNumber: String
    ) async throws {
        _ = expectedSerialNumber
    }

    func restoreOriginalBluetooth() async throws {}
}

private final class IntegrationSameRadioTransport:
    AzimuthRadioTransport, AzimuthSameRadioBluetoothSelecting, @unchecked Sendable
{
    private let lock = NSLock()
    private let base: IntegrationTestTransport
    private let knownQualifiedAddress: String?
    private var knownAddressRequests = 0
    private var usbRecoverySelections = 0
    private var bluetoothReconnectQualifications = 0
    private var bluetoothReconnectSerialNumber: String?

    init(
        base: IntegrationTestTransport,
        knownQualifiedAddress: String?
    ) {
        self.base = base
        self.knownQualifiedAddress = knownQualifiedAddress
    }

    var knownAddressRequestCount: Int {
        lock.withLock { knownAddressRequests }
    }

    var usbRecoverySelectionCount: Int {
        lock.withLock { usbRecoverySelections }
    }
    var bluetoothReconnectQualificationCount: Int {
        lock.withLock { bluetoothReconnectQualifications }
    }
    var lastBluetoothReconnectSerialNumber: String? {
        lock.withLock { bluetoothReconnectSerialNumber }
    }

    var device: AzimuthRadioDevice { base.device }
    var state: AzimuthRadioTransportState { get async { await base.state } }
    var stateStream: AsyncStream<AzimuthRadioTransportState> { base.stateStream }
    var hardwareSerialNumber: String? { get async { base.hardwareSerialNumber } }

    func open() async throws { try await base.open() }
    func close() async { await base.close() }
    func setBaudRate(baud: UInt32) throws { try base.setBaudRate(baud: baud) }
    func write(_ bytes: [UInt8]) async throws { try await base.write(bytes) }
    func read(maxBytes: Int) async throws -> [UInt8] {
        try await base.read(maxBytes: maxBytes)
    }

    func selectBluetoothForSameRadio(expectedSerialNumber: String) async throws {
        _ = expectedSerialNumber
    }

    func knownQualifiedBluetoothAddress(
        expectedSerialNumber: String
    ) async throws -> String? {
        _ = expectedSerialNumber
        lock.withLock { knownAddressRequests += 1 }
        return knownQualifiedAddress
    }

    func selectUSBForRecovery(expectedSerialNumber: String) async throws {
        _ = expectedSerialNumber
        lock.withLock { usbRecoverySelections += 1 }
    }

    func qualifySelectedBluetoothForReconnect(
        expectedSerialNumber: String
    ) async throws {
        lock.withLock {
            bluetoothReconnectQualifications += 1
            bluetoothReconnectSerialNumber = expectedSerialNumber
        }
    }
}

private final class IntegrationBluetoothMMDVMUSBTransport:
    AzimuthRadioTransport, AzimuthBluetoothMMDVMUSBSelecting, @unchecked Sendable
{
    private let lock = NSLock()
    private let base = IntegrationTestTransport(connectionKind: .bluetooth)
    private var selectedDevice = AzimuthRadioDevice(
        id: "bluetooth:00-11-22-33-44-55",
        name: "Kenwood TH-D75",
        connectionKind: .bluetooth,
        connection: "Bluetooth"
    )
    private var usbSelections = 0
    private var bluetoothRestores = 0
    private var bluetoothExpectedSerial: String?

    var usbSelectionCount: Int { lock.withLock { usbSelections } }
    var bluetoothRestoreCount: Int { lock.withLock { bluetoothRestores } }
    var lastBluetoothExpectedSerial: String? {
        lock.withLock { bluetoothExpectedSerial }
    }
    var device: AzimuthRadioDevice { lock.withLock { selectedDevice } }
    var state: AzimuthRadioTransportState { get async { await base.state } }
    var stateStream: AsyncStream<AzimuthRadioTransportState> { base.stateStream }
    var hardwareSerialNumber: String? { get async { base.hardwareSerialNumber } }
    var hasBlockedOpen: Bool { base.hasBlockedOpen }

    func blockOpen(call: Int) { base.blockOpen(call: call) }
    func open() async throws { try await base.open() }
    func close() async { await base.close() }
    func setBaudRate(baud: UInt32) throws { try base.setBaudRate(baud: baud) }
    func write(_ bytes: [UInt8]) async throws { try await base.write(bytes) }
    func read(maxBytes: Int) async throws -> [UInt8] {
        try await base.read(maxBytes: maxBytes)
    }

    func hasSoleVerifiedUSBEndpoint() async throws -> Bool { true }

    func selectSoleUSBForBluetoothMMDVM() async throws {
        lock.withLock {
            selectedDevice = .thD75USBC
            usbSelections += 1
        }
    }

    func selectOriginalBluetoothAfterUSBRouting(
        expectedSerialNumber: String
    ) async throws {
        lock.withLock {
            selectedDevice = AzimuthRadioDevice(
                id: "bluetooth:00-11-22-33-44-55",
                name: "Kenwood TH-D75",
                connectionKind: .bluetooth,
                connection: "Bluetooth"
            )
            bluetoothRestores += 1
            bluetoothExpectedSerial = expectedSerialNumber
        }
    }

    func restoreOriginalBluetooth() async throws {
        lock.withLock {
            selectedDevice = AzimuthRadioDevice(
                id: "bluetooth:00-11-22-33-44-55",
                name: "Kenwood TH-D75",
                connectionKind: .bluetooth,
                connection: "Bluetooth"
            )
        }
    }
}

private final class IntegrationTestDashboard: DashboardSession, @unchecked Sendable {
    override func position() -> DashboardPosition? {
        DashboardPosition(
            latitude: 42.3601, longitude: -71.0589, speedKnots: nil, altitudeMeters: 50,
            courseDegrees: nil, satellites: 8, quality: 1, ageMs: 200
        )
    }
    private let lock = NSLock()
    private var stopped = false

    var stopRequested: Bool { lock.withLock { stopped } }

    override func stop() { lock.withLock { stopped = true } }

    override func snapshot() -> DashboardSnapshot? {
        DashboardSnapshot(
            bandA: DashboardBand(frequencyHz: 146_900_000, mode: "DV", squelch: 2, busy: nil, meter: nil),
            bandB: DashboardBand(frequencyHz: 145_240_000, mode: "FM", squelch: 3, busy: true, meter: "S7"),
            selected: .b, display: "Dual", battery: nil, gpsEnabled: true, gpsOutput: true, gpsReports: 5,
            positionSource: "GPS", packetMode: "Off", beacon: "Manual", temporaryAi: true,
            refreshes: 1, notifications: 3, exchanges: 42, errors: 1, timeouts: 1,
            reconnects: 1, restored: 1, missedNotifications: 2, lastLatencyUs: 250, maxLatencyUs: 450
        )
    }
}

private final class IntegrationTestMemoryBook: MemoryBook, @unchecked Sendable {
    private let lock = NSLock()
    private var batchValue: MemoryBatch?
    var lastBatch: MemoryBatch? { lock.withLock { batchValue } }
    override func previewBatch(batch: MemoryBatch) throws -> MemoryPreview {
        lock.withLock { batchValue = batch }
        return IntegrationTestMemoryPreview(noHandle: .init())
    }
    override func groupLabels() throws -> [GroupLabel] { [GroupLabel(group: 0, name: "Local")] }
    let source = IntegrationTestRepeaters(noHandle: .init())

    override func repeaters(csv: String) throws -> RepeaterDirectory { source }

    static let row = MemoryForm(
        number: 1, name: "Ridge", receiveMhz: "145.100000", transmitMhz: "0.600000",
        urCall: "CQCQCQ", rpt1: "", rpt2: "",
        selections: [MemorySelection(field: .mode, value: 0)]
    )

    override func memories() throws -> [MemoryForm] { [Self.row] }
    override func rollbackPreview() -> MemoryPreview? { nil }
    override func previewDelete(number: UInt16) throws -> MemoryPreview {
        IntegrationTestMemoryPreview(noHandle: .init())
    }
}

private final class IntegrationTestRepeaters: RepeaterDirectory, @unchecked Sendable {
    private let lock = NSLock()
    private var placements: [DirectoryPlacement] = []
    private var changes: [DirectoryCorrection] = []
    var assigned: [DirectoryPlacement] { lock.withLock { placements.sorted { $0.line < $1.line } } }
    var correctionsSent: [DirectoryCorrection] { lock.withLock { changes } }

    override func rows() -> [DirectoryRow] {
        [UInt64(3), 9].map {
            DirectoryRow(line: $0, call: "W1AW", place: "Hill", output: "145.100000",
                         input: "144.500000", tones: "100 / CSQ", modes: "FM", importable: true)
        }
    }

    override func corrections() throws -> [DirectoryDifference] {
        [DirectoryDifference(number: 1, line: 3, input: "144.600000", tones: "CSQ / CSQ",
                             inputDiffers: true, toneDiffers: true)]
    }

    override func previewImport(selected: [DirectoryPlacement]) throws -> MemoryPreview {
        lock.withLock { placements = selected }
        return IntegrationTestMemoryPreview(noHandle: .init())
    }

    override func previewCorrections(selected: [DirectoryCorrection]) throws -> MemoryPreview {
        lock.withLock { changes = selected }
        return IntegrationTestMemoryPreview(noHandle: .init())
    }
}

private final class IntegrationTestMemoryPreview: MemoryPreview, @unchecked Sendable {
    override func groupDifferences() -> [GroupLabelDifference] { [] }
    override func differences() throws -> [MemoryDifference] {
        [MemoryDifference(number: 1, before: IntegrationTestMemoryBook.row, after: nil)]
    }

    override func writeCount() -> UInt32 { 3 }
}

private final class IntegrationTestChange: PendingChange, @unchecked Sendable {
    override func details() -> ChangeDetails {
        ChangeDetails(serial: "SYN00001", kind: .tuning, pages: [7], ready: true, band: .b,
                      originalHz: 223_000_000, targetHz: 223_060_000)
    }
}

private final class IntegrationTestSettingsChange: PendingChange, @unchecked Sendable {
    override func details() -> ChangeDetails {
        ChangeDetails(serial: "SYN00001", kind: .settings, pages: [0x10], ready: true, band: nil,
                      originalHz: nil, targetHz: nil)
    }
}

final class IntegrationTestCore: AutomationControllerProtocol, @unchecked Sendable {
    private var changeTickets: [PendingChange] = []
    private var reviewed: [ChangeDecision] = []
    var decisions: [ChangeDecision] { lock.withLock { reviewed } }
    func addTuningChange() {
        lock.withLock { changeTickets.append(IntegrationTestChange(noHandle: .init())) }
    }
    func addSettingsChange() {
        lock.withLock { changeTickets.append(IntegrationTestSettingsChange(noHandle: .init())) }
    }
    func pendingChanges() throws -> [PendingChange] { lock.withLock { changeTickets } }
    func resolveChange(change: PendingChange, decision: ChangeDecision) async throws -> ChangeResult {
        try await pass(.recovery)
        return try lock.withLock {
            guard changeTickets.first === change else { throw AutomationError.Journal(detail: "No pending change") }
            reviewed.append(decision)
            if decision == .restore, change is IntegrationTestSettingsChange { beep = true }
            changeTickets.removeAll()
            return decision == .keep ? .kept : .restored
        }
    }
    private let lock = NSLock()
    private var lease: UInt64 = 0
    private var beep = true
    private var applyCalls = 0
    private var tapCalls = 0
    private var guardedLease: UInt64?
    private var leasePresentedToTap: UInt64?
    private var settingReadCalls = 0
    private var vfoCalls: [VfoAction] = []
    private var pendingDashboard: CheckedContinuation<Void, Error>?
    private var memoryCalls = 0
    private var screenCaptureCalls = 0
    private var aprsStopCalls = 0
    private var aprsStartCalls = 0
    private var aprsStartAuthorities: [AprsStartAuthority] = []
    private var aprsStartErrors: [any Error]
    private var ifDspPrepareCalls = 0
    private var closeCalls = 0
    private var ifDspState = IfDspRadioStatus(
        phase: .inactive, bandBFrequencyHz: nil, ifCenterHz: 12_000
    )
    private var held: Set<Call> = []
    private var waiting: [Call: CheckedContinuation<Void, Never>] = [:]
    private var failures: [Call: any Error] = [:]
    private var endEarlyCalls = 0
    private var changedPages: [Call: [UInt16]] = [:]
    private let kissInterfaceRawValue: UInt64
    private let tncDataBandRawValue: UInt64
    private let radioSerialNumber: String
    private var dvGatewayModeRawValue: UInt64
    private var aprsStatus = IntegrationTestCore.aprsStatus(
        phase: .inactive,
        configuration: nil
    )
    private var aprsRows: [AprsActivityRecord] = []
    private var pendingAprsStop: CheckedContinuation<AprsSessionStatus, Error>?

    init(
        kissInterfaceRawValue: UInt64 = 0,
        tncDataBandRawValue: UInt64 = 0,
        dvGatewayModeRawValue: UInt64 = 0,
        radioSerialNumber: String = "SYN00001",
        aprsStartErrors: [any Error] = []
    ) {
        self.kissInterfaceRawValue = kissInterfaceRawValue
        self.tncDataBandRawValue = tncDataBandRawValue
        self.dvGatewayModeRawValue = dvGatewayModeRawValue
        self.radioSerialNumber = radioSerialNumber
        self.aprsStartErrors = aprsStartErrors
    }

    var applyCallCount: Int { lock.withLock { applyCalls } }
    var guardedTapCallCount: Int { lock.withLock { tapCalls } }
    var lastGuardedLease: UInt64? { lock.withLock { guardedLease } }
    var lastLeasePresentedToTap: UInt64? { lock.withLock { leasePresentedToTap } }
    var settingReadCallCount: Int { lock.withLock { settingReadCalls } }
    var vfoActions: [VfoAction] { lock.withLock { vfoCalls } }
    var memoryCallCount: Int { lock.withLock { memoryCalls } }
    var dashboardIsRunning: Bool { lock.withLock { pendingDashboard != nil } }

    func monitorDashboard(session: DashboardSession) async throws {
        try await withCheckedThrowingContinuation { continuation in
            lock.withLock { pendingDashboard = continuation }
        }
    }

    func completeDashboard(error: Error? = nil) {
        let continuation = lock.withLock {
            defer { pendingDashboard = nil }
            return pendingDashboard
        }
        if let error {
            continuation?.resume(throwing: error)
        } else {
            continuation?.resume()
        }
    }

    func programMemories(preview: MemoryPreview?) async throws -> MemoryBook {
        lock.withLock { memoryCalls += 1 }
        try await pass(.memories)
        return IntegrationTestMemoryBook(noHandle: .init())
    }

    func vfo(action: VfoAction) async throws -> VfoReport {
        lock.withLock { vfoCalls.append(action) }
        try await pass(.vfo)
        return lock.withLock {
            let tuned = action == .tune(band: .b, mhz: "145.245")
            return VfoReport(
                band: .b, frequencyHz: tuned ? 145_245_000 : 145_240_000,
                restoreBand: tuned ? .b : nil, restoreHz: tuned ? 145_240_000 : nil,
                exchanges: 73, errors: 2, timeouts: 1, reconnects: 3, restored: 3,
                battery: action == .read ? "Full" : nil, missedNotifications: 4,
                lastLatencyUs: 100, maxLatencyUs: 250
            )
        }
    }

    var screenCaptureCallCount: Int { lock.withLock { screenCaptureCalls } }
    var stopAprsCallCount: Int { lock.withLock { aprsStopCalls } }
    var startAprsCallCount: Int { lock.withLock { aprsStartCalls } }
    var lastAprsStartAuthority: AprsStartAuthority? {
        lock.withLock { aprsStartAuthorities.last }
    }
    var prepareIfDspCallCount: Int { lock.withLock { ifDspPrepareCalls } }
    var closeCallCount: Int { lock.withLock { closeCalls } }
    var dvGatewayModeRawValueSnapshot: UInt64 {
        lock.withLock { dvGatewayModeRawValue }
    }

    /// A call that a test can hold, or let fail.
    enum Call: Hashable, Sendable {
        case settingRead, settingChanges, capture, key, vfo, memories, recovery, packet
        case ifDSPStart, ifDSPTuning, ifDSPEnd, ifDSPStatus, close
    }

    /// Let the next `call` wait until `letGo`.
    func hold(_ call: Call) {
        lock.withLock { _ = held.insert(call) }
    }

    func isHolding(_ call: Call) -> Bool {
        lock.withLock { waiting[call] != nil }
    }

    func letGo(_ call: Call) {
        lock.withLock { waiting.removeValue(forKey: call) }?.resume()
    }

    /// Let each `call` that ends from now on fail. With `nil` it succeeds again.
    func fail(_ call: Call, with error: (any Error)?) {
        lock.withLock { failures[call] = error }
    }

    var endEarlyCallCount: Int { lock.withLock { endEarlyCalls } }

    /// Let `endEarly` end `call`, after it has changed these pages.
    func setChangedPages(_ pages: [UInt16], in call: Call) {
        lock.withLock { changedPages[call] = pages }
    }

    func endEarly() {
        let calls = lock.withLock {
            endEarlyCalls += 1
            for (call, pages) in changedPages {
                failures[call] = AutomationError.EndedEarly(changedPages: pages)
            }
            return Array(changedPages.keys)
        }
        for call in calls { letGo(call) }
    }

    private func pass(_ call: Call) async throws {
        if lock.withLock({ held.remove(call) }) != nil {
            await withCheckedContinuation { continuation in
                lock.withLock { waiting[call] = continuation }
            }
        }
        if let error = lock.withLock({ failures[call] }) { throw error }
    }

    func setDVGatewayModeRawValue(_ value: UInt64) {
        lock.withLock { dvGatewayModeRawValue = value }
    }

    func abi() -> AutomationAbiRecord {
        AutomationAbiRecord(
            version: 3,
            features: 0x7F,
            maxKey: 24,
            maxPhase: 1,
            radioSerialNumber: radioSerialNumber,
            firmware: "1.03.TST"
        )
    }

    func applySettingChanges(changes: [SettingChange]) async throws -> SettingApplyReport {
        let result: (previous: UInt64, refreshed: SettingReadResult, changes: [SettingChangeResult]) = lock.withLock {
            applyCalls += 1
            let previous = changes.first?.snapshotId ?? 0
            if let desired = changes.first?.desiredValue,
               case .boolean(let value) = desired {
                beep = value
            }
            let read = SettingReadResult(
                snapshotId: previous + 1,
                values: [
                    SettingValueRecord(
                        settingId: "radio.Beep",
                        value: .boolean(value: beep)
                    ),
                    SettingValueRecord(
                        settingId: "radio.KissModeInterface",
                        value: .unsigned(value: kissInterfaceRawValue)
                    ),
                    SettingValueRecord(
                        settingId: "aprs.TncDataBand",
                        value: .unsigned(value: tncDataBandRawValue)
                    ),
                    SettingValueRecord(
                        settingId: "dv.DvGatewayModeDvGateway",
                        value: .unsigned(value: dvGatewayModeRawValue)
                    ),
                ]
            )
            let results = changes.map {
                SettingChangeResult(settingId: $0.settingId, outcome: .applied, value: $0.desiredValue)
            }
            return (previous, read, results)
        }
        // The radio has the new values, even if the call fails after that.
        try await pass(.settingChanges)
        return SettingApplyReport(
            previousSnapshotId: result.previous,
            pagesWritten: [0],
            changes: result.changes,
            refreshedValues: result.refreshed
        )
    }

    func captureScreen() async throws -> RemoteScreenFrame {
        try await pass(.capture)
        let nextLease = lock.withLock { () -> UInt64 in
            screenCaptureCalls += 1
            lease += 1
            return lease
        }
        return Self.frame(lease: nextLease)
    }

    func close() async throws {
        lock.withLock { closeCalls += 1 }
        // A call that has begun ends first, as in the core.
        while lock.withLock({ !waiting.isEmpty }) {
            try? await Task.sleep(for: .milliseconds(1))
        }
        try await pass(.close)
        _ = setIfDsp(.inactive, frequencyHz: nil)
    }

    func guardedTap(leaseId: UInt64, key: FrontPanelKey) async throws -> GuardedTapResult {
        try await pass(.key)
        let newLease = lock.withLock { () -> UInt64 in
            tapCalls += 1
            guardedLease = leaseId
            leasePresentedToTap = lease
            lease += 1
            return lease
        }
        return GuardedTapResult(disposition: .dispatched, screen: Self.frame(lease: newLease))
    }

    func readSettingValues(settingIds: [String]?) async throws -> SettingReadResult {
        try await pass(.settingRead)
        return lock.withLock { () -> SettingReadResult in
            settingReadCalls += 1
            return SettingReadResult(
                snapshotId: 41,
                values: [
                    SettingValueRecord(
                        settingId: "radio.Beep",
                        value: .boolean(value: beep)
                    ),
                    SettingValueRecord(
                        settingId: "radio.KissModeInterface",
                        value: .unsigned(value: kissInterfaceRawValue)
                    ),
                    SettingValueRecord(
                        settingId: "aprs.TncDataBand",
                        value: .unsigned(value: tncDataBandRawValue)
                    ),
                    SettingValueRecord(
                        settingId: "dv.DvGatewayModeDvGateway",
                        value: .unsigned(value: dvGatewayModeRawValue)
                    ),
                ]
            )
        }
    }

    func aprsSnapshot(afterSequence: UInt64?) -> AprsOperationalSnapshot {
        lock.withLock {
            let rows = aprsRows.filter { row in
                guard let afterSequence else { return true }
                return row.sequence > afterSequence
            }
            return AprsOperationalSnapshot(
                status: aprsStatus,
                activities: rows,
                stations: [],
                latestSequence: aprsRows.last?.sequence ?? 0,
                historyTruncated: false
            )
        }
    }

    func startAprs(
        config: AprsSessionConfig,
        authority: AprsStartAuthority
    ) async throws -> AprsSessionStatus {
        let startError: (any Error)? = lock.withLock {
            aprsStartCalls += 1
            aprsStartAuthorities.append(authority)
            guard !aprsStartErrors.isEmpty else { return nil }
            return aprsStartErrors.removeFirst()
        }
        if let startError { throw startError }
        return lock.withLock {
            aprsStatus = Self.aprsStatus(phase: .active, configuration: config)
            aprsRows.append(
                Self.aprsActivity(
                    sequence: UInt64(aprsRows.count + 1),
                    rawAx25: Data(),
                    direction: .system,
                    kind: .session,
                    summary: "APRS KISS active"
                )
            )
            return aprsStatus
        }
    }

    func stopAprs() async throws -> AprsSessionStatus {
        try await withCheckedThrowingContinuation {
            (continuation: CheckedContinuation<AprsSessionStatus, Error>) in
            lock.withLock {
                aprsStopCalls += 1
                pendingAprsStop = continuation
            }
        }
    }

    func completeAprsStop() {
        let completion: (CheckedContinuation<AprsSessionStatus, Error>, AprsSessionStatus)? =
            lock.withLock {
                guard let continuation = pendingAprsStop else { return nil }
                pendingAprsStop = nil
                aprsStatus = Self.aprsStatus(
                    phase: .inactive,
                    configuration: aprsStatus.configuration
                )
                aprsRows.append(
                    Self.aprsActivity(
                        sequence: UInt64(aprsRows.count + 1),
                        rawAx25: Data(),
                        direction: .system,
                        kind: .session,
                        summary: "Qualified automation CAT restored"
                    )
                )
                return (continuation, aprsStatus)
            }
        if let (continuation, status) = completion {
            continuation.resume(returning: status)
        }
    }

    func failAprsStop(_ error: Error) {
        let continuation = lock.withLock {
            let pending = pendingAprsStop
            pendingAprsStop = nil
            return pending
        }
        continuation?.resume(throwing: error)
    }

    func sendAprsMessage(
        addressee: String,
        text: String,
        messageId: String?
    ) async throws -> AprsActivityRecord {
        try await pass(.packet)
        return appendTransmit(summary: "Message to \(addressee): \(text)\(messageId ?? "")")
    }

    func sendAprsPosition(
        latitude: Double,
        longitude: Double,
        comment: String
    ) async throws -> AprsActivityRecord {
        try await pass(.packet)
        return appendTransmit(summary: "Position \(latitude), \(longitude): \(comment)")
    }

    /// End APRS, as the core does when the connection fails.
    func failAprs(_ reason: String) {
        lock.withLock {
            aprsStatus.phase = .failed
            aprsStatus.lastError = reason
        }
    }

    func prepareIfDsp() async throws -> IfDspRadioStatus {
        lock.withLock { ifDspPrepareCalls += 1 }
        try await pass(.ifDSPStart)
        return setIfDsp(.active, frequencyHz: 144_390_000)
    }

    func cancelDvGatewayDisable() {}

    func disableDvGateway(
        expectedRadioSerialNumber: String
    ) async throws -> DvGatewayCatDisableResult {
        throw DvGatewayCatDisableError.ControllerUnavailable(
            detail: "test core has no live Menu 650 actor operation for \(expectedRadioSerialNumber)"
        )
    }

    func cancelAprsCurrentModeRecovery() {}

    func recoverAprsCurrentMode(
        expectedRadioSerialNumber: String,
        expectedKissInterface: AprsKissInterface
    ) async throws -> AprsCurrentModeRecoveryResult {
        throw AprsCurrentModeRecoveryError.ControllerUnavailable(
            detail: "test core has no live APRS current-mode operation for \(expectedRadioSerialNumber) route \(expectedKissInterface)"
        )
    }

    func ifDspStatus() async throws -> IfDspRadioStatus {
        try await pass(.ifDSPStatus)
        return lock.withLock { ifDspState }
    }

    func restoreIfDsp() async throws -> IfDspRadioStatus {
        try await pass(.ifDSPEnd)
        return setIfDsp(.inactive, frequencyHz: nil)
    }

    func retuneIfDsp(frequencyHz: UInt32) async throws -> IfDspRadioStatus {
        try await pass(.ifDSPTuning)
        return setIfDsp(.active, frequencyHz: frequencyHz)
    }

    private func setIfDsp(_ phase: IfDspRadioPhase, frequencyHz: UInt32?) -> IfDspRadioStatus {
        lock.withLock {
            ifDspState.phase = phase
            ifDspState.bandBFrequencyHz = frequencyHz
            return ifDspState
        }
    }

    private func appendTransmit(summary: String) -> AprsActivityRecord {
        lock.withLock {
            let row = Self.aprsActivity(
                sequence: UInt64(aprsRows.count + 1),
                rawAx25: Data([0x03, 0xF0]),
                direction: .tx,
                kind: .message,
                summary: summary
            )
            aprsRows.append(row)
            return row
        }
    }

    fileprivate static func aprsActivity(
        sequence: UInt64,
        rawAx25: Data,
        direction: AprsActivityDirection = .rx,
        kind: AprsActivityKind = .position,
        summary: String = "Position packet"
    ) -> AprsActivityRecord {
        AprsActivityRecord(
            sequence: sequence,
            sessionId: 9,
            timestampUnixMs: 1_722_515_040_125,
            direction: direction,
            kind: kind,
            source: direction == .system ? nil : "N0CALL-7",
            destination: direction == .system ? nil : "APRS",
            path: direction == .system ? [] : ["WIDE1-1"],
            summary: summary,
            rawPacket: direction == .system ? summary : "N0CALL-7>APRS,WIDE1-1:!",
            rawAx25: rawAx25,
            latitude: kind == .position ? 42.3601 : nil,
            longitude: kind == .position ? -71.0589 : nil,
            speedKnots: nil,
            courseDegrees: nil
        )
    }

    private static func aprsStatus(
        phase: AprsSessionPhase,
        configuration: AprsSessionConfig?
    ) -> AprsSessionStatus {
        AprsSessionStatus(
            phase: phase,
            sessionId: phase == .inactive && configuration == nil ? 0 : 9,
            startedAtUnixMs: configuration == nil ? nil : 1_722_515_040_125,
            configuration: configuration,
            receivedPackets: 0,
            transmittedPackets: 0,
            decodeFailures: 0,
            droppedActivities: 0,
            lastError: nil
        )
    }

    private static func frame(lease: UInt64) -> RemoteScreenFrame {
        RemoteScreenFrame(
            leaseId: lease,
            width: 240,
            height: 180,
            rowBytes: 960,
            rgb565Le: Data(repeating: 0, count: 240 * 180 * 2),
            rgba8888: Data(repeating: 0, count: 240 * 180 * 4),
            generation: UInt32(truncatingIfNeeded: lease),
            crc32: 0,
            commandCount: UInt32(truncatingIfNeeded: lease),
            seqlock: 2
        )
    }
}
