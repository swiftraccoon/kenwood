// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation

enum RadioDashboardPhase: Equatable, Sendable {
    case inactive
    case starting
    case monitoring
    case restoring
}

struct RadioDashboardBand: Equatable, Sendable {
    enum Gate: Equatable, Sendable {
        case unknown
        case open(meter: String?)
        case closed

        var label: String {
            switch self {
            case .unknown: "Waiting for a squelch change"
            case .open: "Open"
            case .closed: "Closed"
            }
        }

        var signal: String? {
            switch self {
            case .unknown: nil
            case .open(let meter): meter
            case .closed: "S0"
            }
        }
    }

    let frequencyHz: UInt32?
    let mode: String?
    let squelch: UInt8?
    let gate: Gate

    var frequency: String { frequencyHz.map { radioMHz($0) + " MHz" } ?? "Unavailable" }
}

struct RadioDashboardReading: Equatable, Sendable {
    let bandA: RadioDashboardBand
    let bandB: RadioDashboardBand
    let selected: RadioBand?
    let display: String?
    let battery: String?
    let gpsEnabled: Bool?
    let gpsOutput: Bool?
    let gpsReports: UInt64
    let position: RadioPosition?
    let positionSource: String?
    let packetMode: String?
    let beacon: String?
    let temporaryAI: Bool
    let refreshes: UInt64
    let notifications: UInt64
    let exchanges: UInt64
    let errors: UInt64
    let timeouts: UInt64
    let reconnects: UInt64
    let restored: UInt64
    let missedNotifications: UInt64
    let lastLatencyUS: UInt64?
    let maxLatencyUS: UInt64?
    let receivedAt: Date
}

extension APRSOperationalState {
    /// Journal rows can outlive the session whose counters are shown.
    var latestSessionPacket: APRSActivity? {
        activities.last { $0.sessionID == status.sessionID && $0.direction != .system }
    }
}
