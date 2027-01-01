// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation

extension RadioDashboardBand {
    init(_ reading: DashboardBand) {
        frequencyHz = reading.frequencyHz
        mode = reading.mode
        squelch = reading.squelch
        switch reading.busy {
        case nil: gate = .unknown
        case true: gate = .open(meter: reading.meter)
        case false: gate = .closed
        }
    }
}

extension RadioDashboardReading {
    init(_ report: DashboardSnapshot, position: RadioPosition? = nil) {
        self.position = position
        bandA = RadioDashboardBand(report.bandA)
        bandB = RadioDashboardBand(report.bandB)
        selected = report.selected.map { $0 == .a ? .a : .b }
        display = report.display
        battery = report.battery
        gpsEnabled = report.gpsEnabled
        gpsOutput = report.gpsOutput
        gpsReports = report.gpsReports
        positionSource = report.positionSource
        packetMode = report.packetMode
        beacon = report.beacon
        temporaryAI = report.temporaryAi
        refreshes = report.refreshes
        notifications = report.notifications
        exchanges = report.exchanges
        errors = report.errors
        timeouts = report.timeouts
        reconnects = report.reconnects
        restored = report.restored
        missedNotifications = report.missedNotifications
        lastLatencyUS = report.lastLatencyUs
        maxLatencyUS = report.maxLatencyUs
        receivedAt = Date()
    }
}

extension RadioPosition {
    init?(_ fix: DashboardPosition, sampledAt: ContinuousClock.Instant) {
        guard fix.ageMs < 10_000, (-90...90).contains(fix.latitude), (-180...180).contains(fix.longitude) else {
            return nil
        }
        self.init(
            latitude: fix.latitude, longitude: fix.longitude, speedKnots: fix.speedKnots,
            courseDegrees: fix.courseDegrees, altitudeMeters: fix.altitudeMeters,
            satellites: fix.satellites, quality: fix.quality,
            received: Date().addingTimeInterval(-Double(fix.ageMs) / 1000),
            instant: sampledAt.advanced(by: .milliseconds(-Int(fix.ageMs)))
        )
    }
}

extension RadioVFORequest {
    var coreAction: VfoAction {
        switch self {
        case .read: .read
        case .tune(let band, let mhz): .tune(band: band == .a ? .a : .b, mhz: mhz)
        case .tuneUSB223(let mhz): .tuneUsb223(mhz: mhz)
        case .restoreUSB223: .restoreUsb223
        case .restore: .restore
        }
    }
}

enum RadioChangeDecision: Sendable {
    case keep
    case restore
}

struct RadioPendingChange: Identifiable, Equatable, Sendable {
    let id = UUID()
    let ticket: PendingChange
    let label: String
    let pages: [UInt16]
    let ready: Bool
    let kind: ChangeKind
    let serial: String

    init(_ ticket: PendingChange) {
        self.ticket = ticket
        let change = ticket.details()
        pages = change.pages
        ready = change.ready
        serial = change.serial
        kind = change.kind
        if let band = change.band, let original = change.originalHz, let target = change.targetHz {
            label = "Band \(band == .a ? "A" : "B") · \(radioMHz(original)) → \(radioMHz(target)) MHz"
        } else {
            let subject = change.kind == .settings ? "Settings" : "Memories"
            let noun = change.pages.count == 1 ? "page" : "pages"
            label = "\(subject) · \(change.pages.count) guarded \(noun)"
        }
    }

    static func == (lhs: Self, rhs: Self) -> Bool { lhs.id == rhs.id }
}

extension RadioVFOReading {
    init(_ report: VfoReport) {
        selected = RadioVFOPoint(
            band: report.band == .a ? .a : .b,
            frequencyHz: report.frequencyHz
        )
        if let band = report.restoreBand, let hz = report.restoreHz {
            restore = RadioVFOPoint(band: band == .a ? .a : .b, frequencyHz: hz)
        } else {
            restore = nil
        }
        exchanges = report.exchanges
        errors = report.errors
        timeouts = report.timeouts
        reconnects = report.reconnects
        restored = report.restored
        battery = report.battery
        missedNotifications = report.missedNotifications
        lastLatencyUS = report.lastLatencyUs
        maxLatencyUS = report.maxLatencyUs
        capturedAt = Date()
    }
}

enum RadioSelectedFile {
    /// Read one byte beyond the permitted length to detect trailing data.
    static func read(_ url: URL, maximum: Int) throws -> Data {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard url.isFileURL, try url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else {
            throw RadioControllerError.operationFailed("Choose a regular file.")
        }
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        let maximumRead = maximum + 1
        var data = Data()
        while data.count < maximumRead,
              let part = try file.read(upToCount: maximumRead - data.count), !part.isEmpty {
            data.append(part)
        }
        guard data.count <= maximum else {
            throw RadioControllerError.operationFailed("Choose a file of at most \(maximum) bytes.")
        }
        return data
    }
}

extension RadioBackup {
    static func open(_ url: URL) throws -> Self {
        let data = try RadioSelectedFile.read(url, maximum: 500_480 + 256)
        let report: BackupReview
        do {
            report = try inspectBackup(name: url.lastPathComponent, bytes: data)
        } catch BackupReviewError.Image(let detail), BackupReviewError.Channel(let detail) {
            throw RadioControllerError.operationFailed(detail)
        }
        return Self(
            channels: report.channels.map { row in
                RadioBackupChannel(
                    id: row.number, name: row.name, group: row.group, receiveHz: row.receiveHz,
                    mode: row.mode, duplex: row.duplex, signaling: row.signaling,
                    sharedFrequency: row.sharedFrequency
                )
            },
            repeaterCount: report.repeaterCount,
            positionSource: report.positionSource,
            beaconMode: report.beaconMode,
            packetRate: report.packetRate
        )
    }
}
