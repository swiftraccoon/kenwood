// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import XCTest
@testable import Azimuth

final class RadioNavigationTests: XCTestCase {
    func testAntimeridianAndUndefinedBearings() throws {
        let path = try XCTUnwrap(StationPath(from: (0, 179), to: (0, -179)))
        XCTAssertEqual(path.kilometres, 222.39, accuracy: 0.01)
        XCTAssertEqual(path.label, "222.4 km · 090° true")
        XCTAssertEqual(StationPath(from: (0, -179), to: (0, 179))?.degrees, 270)
        XCTAssertEqual(StationPath(from: (23, 90), to: (23, 90))?.label, "0 m")
        XCTAssertNil(StationPath(from: (90, 0), to: (90, 40))?.degrees)
        XCTAssertNil(StationPath(from: (0, 90), to: (0, -90))?.degrees)
        XCTAssertNil(StationPath(from: (.nan, 0), to: (40, 50)))
        XCTAssertNil(StationPath(from: (10, 20), to: (0, 181)))
    }

    private var sample: DashboardPosition {
        DashboardPosition(
            latitude: -30.25, longitude: 149.5, speedKnots: 5.5, altitudeMeters: 140,
            courseDegrees: 135, satellites: 8, quality: 1, ageMs: 250
        )
    }

    func testRadioReportExpiresDuringReviewAndRejectsLostOrReplacedFix() throws {
        let now = ContinuousClock.now
        var input = sample
        input.ageMs = 9_999
        let fix = try XCTUnwrap(RadioPosition(input, sampledAt: now))
        let position = try XCTUnwrap(APRSTransmitValidator.radioPosition(fix, current: fix, now: now))
        XCTAssertEqual(position.latitude, -30.25)
        XCTAssertEqual(position.longitude, 149.5)
        XCTAssertNil(APRSTransmitValidator.radioPosition(fix, current: fix, now: now.advanced(by: .milliseconds(1))))
        XCTAssertNil(APRSTransmitValidator.radioPosition(fix, current: nil, now: now))
        let replacement = try XCTUnwrap(RadioPosition(sample, sampledAt: now))
        XCTAssertNil(APRSTransmitValidator.radioPosition(fix, current: replacement, now: now))
        input.ageMs = 10_000
        XCTAssertNil(RadioPosition(input, sampledAt: now))
        input.ageMs = 1
        input.latitude = -91
        XCTAssertNil(RadioPosition(input, sampledAt: now))
    }

    func testTrackRetainsRecentFixesAndDropsReportCandidateOnLoss() throws {
        let now = ContinuousClock.now
        var track = RadioTrack()
        for index in 0...120 {
            let time = now.advanced(by: .seconds(index - 120))
            let fix = try XCTUnwrap(RadioPosition(sample, sampledAt: time))
            track.observe(fix)
            track.observe(fix)
        }
        XCTAssertEqual(track.history.count, 120)
        XCTAssertEqual(track.history.last?.instant, now.advanced(by: .milliseconds(-250)))
        XCTAssertEqual(track.candidate?.satellites, 8)
        XCTAssertEqual(track.candidate?.speedKnots, 5.5)
        track.observe(nil)
        XCTAssertNil(track.candidate)
        XCTAssertEqual(track.history.count, 120)
    }
}
