// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation

/// Local receipt time drives expiry even if the wall clock changes.
struct RadioPosition: Equatable, Sendable {
    let latitude: Double
    let longitude: Double
    let speedKnots: Double?
    let courseDegrees: Double?
    let altitudeMeters: Double?
    let satellites: UInt8?
    let quality: UInt8?
    let received: Date
    let instant: ContinuousClock.Instant

    func isFresh(at now: ContinuousClock.Instant = .now) -> Bool {
        instant <= now && now < instant.advanced(by: .seconds(10))
    }

    var coordinates: String {
        String(format: "%.6f°, %.6f°", latitude, longitude)
    }

    func path(to station: APRSStation) -> StationPath? {
        guard let lat = station.latitude, let lon = station.longitude else { return nil }
        return StationPath(from: (latitude, longitude), to: (lat, lon))
    }
}

/// Great-circle distance and initial bearing clockwise from true north.
struct StationPath: Equatable, Sendable {
    let kilometres: Double
    let degrees: Double?

    init?(from start: (Double, Double), to end: (Double, Double)) {
        guard (-90...90).contains(start.0), (-180...180).contains(start.1),
              (-90...90).contains(end.0), (-180...180).contains(end.1) else { return nil }
        let radians = Double.pi / 180
        let latitude = start.0 * radians
        let target = end.0 * radians
        let delta = (end.1 - start.1) * radians
        let east = cos(target) * sin(delta)
        let north = cos(latitude) * sin(target) - sin(latitude) * cos(target) * cos(delta)
        let dot = sin(latitude) * sin(target) + cos(latitude) * cos(target) * cos(delta)
        let cross = hypot(east, north)
        kilometres = 6371.0088 * atan2(cross, dot)
        degrees = cross < 1e-12 || abs(start.0) == 90
            ? nil : (atan2(east, north) / radians + 360).truncatingRemainder(dividingBy: 360)
    }

    var label: String {
        let distance = kilometres < 1 ? String(format: "%.0f m", kilometres * 1000)
            : String(format: "%.1f km", kilometres)
        guard let degrees else { return distance }
        return distance + String(format: " · %03d° true", Int(degrees.rounded()) % 360)
    }
}

/// Retained only on the current connection. Loss of a fix immediately
/// removes the report candidate but preserves the previous track for review.
struct RadioTrack: Equatable, Sendable {
    private(set) var candidate: RadioPosition?
    private(set) var history: [RadioPosition] = []

    mutating func observe(_ fix: RadioPosition?) {
        candidate = fix
        guard let fix else { return }
        if let previous = history.last,
           previous.instant.advanced(by: .milliseconds(-100)) < fix.instant,
           fix.instant < previous.instant.advanced(by: .milliseconds(100)) {
            _ = history.removeLast()
        }
        history.append(fix)
        if history.count > 120 { history.removeFirst(history.count - 120) }
    }

    var fresh: RadioPosition? {
        candidate.flatMap { $0.isFresh() ? $0 : nil }
    }
}

extension APRSOperationalState {
    func positionHistory(for station: APRSStation) -> [APRSActivity] {
        activities.filter { event in
            guard event.direction == .rx, event.source == station.callsign,
                  let latitude = event.latitude, let longitude = event.longitude else { return false }
            return (-90...90).contains(latitude) && (-180...180).contains(longitude)
        }
    }
}
