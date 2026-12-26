// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import XCTest
@testable import Lodestar

final class StationActionsTests: XCTestCase {
    private func entry(
        text: String? = nil,
        position: GpsPosition? = nil
    ) -> ReflectorCoordinator.HeardEntry {
        ReflectorCoordinator.HeardEntry(
            mycall: "W1AW",
            suffix: "5100",
            urcall: "CQCQCQ",
            endedAt: Date(timeIntervalSince1970: 1_784_500_000),
            duration: 8,
            frames: 400,
            endReason: "EOT",
            text: text,
            position: position
        )
    }

    private func position() -> GpsPosition {
        GpsPosition(
            callsign: "W1AW",
            latitude: 44.25,
            longitude: -116.75,
            symbol: "/-",
            comment: nil
        )
    }

    // Minimal entry: only callsign-based actions.
    func testMinimalEntryOffersOnlyCallsignActions() {
        let ref = StationRef(entry: entry())
        XCTAssertEqual(ref.availableActions, [.lookUpQrz, .copyCallsign])
    }

    // TX message adds copy-message; no coordinate actions without GPS.
    func testTextAddsCopyMessage() {
        let ref = StationRef(entry: entry(text: "Test message"))
        XCTAssertEqual(ref.availableActions, [.lookUpQrz, .copyCallsign, .copyMessage])
    }

    // Empty-string TX message is treated as absent.
    func testEmptyTextDoesNotAddCopyMessage() {
        let ref = StationRef(entry: entry(text: ""))
        XCTAssertEqual(ref.availableActions, [.lookUpQrz, .copyCallsign])
    }

    // Full entry offers everything, in fixed display order.
    func testFullEntryOffersAllActions() {
        let ref = StationRef(entry: entry(text: "Test message", position: position()))
        XCTAssertEqual(
            ref.availableActions,
            [.lookUpQrz, .copyCallsign, .copyMessage, .copyCoordinates, .openInMaps]
        )
    }

    // Live stream converts with isLive and current slow-data fields.
    func testStreamSnapshotConversion() {
        let snap = ReflectorCoordinator.StreamSnapshot(
            id: 0x1234,
            mycall: "N0CALL",
            suffix: "",
            urcall: "CQCQCQ",
            rpt1: "N0CALL B",
            rpt2: "REF030 C",
            framesReceived: 1346,
            startedAt: Date(timeIntervalSince1970: 1_784_500_000),
            latestText: "Test message",
            latestPosition: position()
        )
        let ref = StationRef(stream: snap)
        XCTAssertTrue(ref.isLive)
        XCTAssertEqual(ref.mycall, "N0CALL")
        XCTAssertEqual(
            ref.availableActions,
            [.lookUpQrz, .copyCallsign, .copyMessage, .copyCoordinates, .openInMaps]
        )
    }

    // Display shows MYCALL/SUFFIX; bare MYCALL when the suffix is empty.
    func testDisplayCallsignJoinsSuffix() {
        let ref = StationRef(entry: entry())
        XCTAssertEqual(ref.displayCallsign, "W1AW/5100")
        let bare = StationRef(
            entry: ReflectorCoordinator.HeardEntry(
                mycall: "W1AW", suffix: "", urcall: "CQCQCQ",
                endedAt: Date(timeIntervalSince1970: 0), duration: 1,
                frames: 1, endReason: "EOT", text: nil, position: nil
            )
        )
        XCTAssertEqual(bare.displayCallsign, "W1AW")
    }
}
