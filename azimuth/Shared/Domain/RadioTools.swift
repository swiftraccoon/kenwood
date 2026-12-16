// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation

enum RadioBand: String, Sendable {
    case a = "A"
    case b = "B"
}

enum RadioVFORequest: Equatable, Sendable {
    case read
    case tune(band: RadioBand, mhz: String)
    case tuneUSB223(mhz: String)
    case restoreUSB223
    case restore

    var requiresProgramming: Bool {
        switch self {
        case .tuneUSB223, .restoreUSB223: true
        default: false
        }
    }
}

struct RadioVFOPoint: Equatable, Sendable {
    let band: RadioBand
    let frequencyHz: UInt32

    var label: String { "\(band.rawValue) · \(radioMHz(frequencyHz)) MHz" }

    var needsUSB223: Bool {
        band == .b && (223_000_000...223_060_000).contains(frequencyHz)
    }

    /// Display only. The model checks the grid, mode and full VFO record.
    var tuningHint: String {
        switch (band, frequencyHz) {
        case (.a, 146_600_000..<147_000_000):
            "146.600 to below 147 MHz · DV simplex · 5 kHz steps · Reverse on"
        case (.a, 222_000_000..<223_920_000):
            "222 to below 223.920 MHz · FM or DV simplex · 20 kHz steps · Reverse off"
        case (.a, 445_000_000..<447_000_000):
            "445 to below 447 MHz · FM or DV simplex · RX 12.5 or 25 kHz · TX 25 kHz · Reverse off"
        case (.b, 145_100_000..<145_500_000):
            "145.100 to below 145.500 MHz · Minus shift · FM RX 5, 10 or 20 kHz · DV RX 5 or 10 kHz · TX 5 kHz · Reverse off"
        case (.b, 174_000_000..<216_000_000):
            "174 to below 216 MHz · FM simplex · RX 25 or 50 kHz · TX 50 kHz · Reverse off"
        case (.b, 223_000_000...223_060_000):
            "223.000 through 223.060 MHz · USB only · Single Band B · DV simplex · RX and TX 20 kHz · Reverse off"
        case (.b, 445_000_000..<447_000_000):
            "445 to below 447 MHz · FM or DV simplex · 5 kHz steps · Reverse off"
        case (.a, _):
            "Select a supported Band A VFO near 146.9, 222 or 446 MHz, then read again."
        case (.b, _):
            "Select a supported Band B VFO near 145.2, 180, 223 (USB) or 446 MHz, then read again."
        }
    }
}

/// The last explicit CAT check. Restore always repeats the radio-side checks.
struct RadioVFOReading: Equatable, Sendable {
    let selected: RadioVFOPoint
    let restore: RadioVFOPoint?
    let exchanges: UInt64
    let errors: UInt64
    let timeouts: UInt64
    let reconnects: UInt64
    let restored: UInt64
    let battery: String?
    let missedNotifications: UInt64
    let lastLatencyUS: UInt64?
    let maxLatencyUS: UInt64?
    let capturedAt: Date
}

struct RadioBackupChannel: Identifiable, Sendable {
    let id: UInt16
    let name: String
    let group: UInt8?
    let receiveHz: UInt32
    let mode: String
    let duplex: String
    let signaling: String
    let sharedFrequency: Bool

    var number: String { String(format: "%03d", Int(id)) }
    var mhz: String { radioMHz(receiveHz) }
}

struct RadioBackup: Sendable {
    let channels: [RadioBackupChannel]
    let repeaterCount: UInt16?
    let positionSource: String?
    let beaconMode: String?
    let packetRate: String?

    /// Shared pairs remain identified even when the search hides one member.
    func matching(_ search: String, sharedOnly: Bool) -> [RadioBackupChannel] {
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = channels.filter { channel in
            (!sharedOnly || channel.sharedFrequency) && (
                query.isEmpty || channel.name.localizedCaseInsensitiveContains(query)
                    || channel.number.contains(query) || channel.mhz.contains(query)
            )
        }
        guard sharedOnly else { return matches }
        return matches.sorted {
            ($0.receiveHz, $0.mode, $0.id) < ($1.receiveHz, $1.mode, $1.id)
        }
    }
}

/// Preserve hertz precision with a decimal point accepted by the CAT parser.
func radioMHz(_ hz: UInt32) -> String {
    let fraction = String(format: "%06d", Int(hz % 1_000_000))
    return "\(hz / 1_000_000).\(fraction)"
}
