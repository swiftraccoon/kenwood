// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import MapKit
import SwiftUI

struct RadioTrackOverlay: MapContent {
    let points: [RadioPosition]

    var body: some MapContent {
        if points.count > 1 {
            MapPolyline(coordinates: points.map {
                CLLocationCoordinate2D(latitude: $0.latitude, longitude: $0.longitude)
            })
            .stroke(.orange, lineWidth: 3)
        }
        if let point = points.last {
            Marker("TH-D75 · last fix", coordinate: CLLocationCoordinate2D(
                latitude: point.latitude, longitude: point.longitude
            ))
            .tint(.orange)
        }
    }
}

struct RadioPositionPanel: View {
    @Environment(AzimuthSceneModel.self) private var model
    @State private var showTrack = false

    var body: some View {
        let history = model.radioTrack.history
        VStack(alignment: .leading, spacing: 8) {
            Label("TH-D75 GPS", systemImage: "location").font(.headline)
            let reports = model.dashboardReading?.gpsReports ?? 0
            Text("\(reports) valid GGA or RMC reports, including reports without a fix")
                .font(.caption.monospacedDigit())
            TimelineView(.periodic(from: .now, by: 1)) { _ in
                if let fix = model.radioTrack.fresh {
                    position(fix)
                } else if reports > 0 {
                    Text("No current fix. Check satellite reception and PC output on the radio.")
                        .foregroundStyle(.secondary)
                } else {
                    Text("No current fix. Enable GPS and PC output on the radio. Match the PC output interface to this connection and select GGA or RMC.")
                        .foregroundStyle(.secondary)
                }
            }
            if !history.isEmpty {
                Toggle("Show my track on the map", isOn: $showTrack)
                if showTrack {
                    Map { RadioTrackOverlay(points: history) }
                        .frame(height: 280)
                        .clipShape(RoundedRectangle(cornerRadius: 12))
                }
                DisclosureGroup("Recent fixes (\(history.count))") {
                    ForEach(history.reversed(), id: \.instant) { point in
                        LabeledContent {
                            Text(point.coordinates)
                        } label: {
                            Text(point.received, style: .time)
                        }
                        .font(.caption.monospacedDigit())
                    }
                }
                Button("Clear track", role: .destructive) { model.clearRadioTrack() }
            }
        }
    }

    @ViewBuilder
    private func position(_ fix: RadioPosition) -> some View {
        Text(fix.coordinates)
            .font(.title3.monospacedDigit())
            .textSelection(.enabled)
        Text("Received \(fix.received, style: .relative) ago").font(.caption)
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 135), spacing: 12)], spacing: 12) {
            if let quality = fix.quality {
                AzimuthMetric(label: "GGA quality", value: String(quality))
            }
            if let satellites = fix.satellites {
                AzimuthMetric(label: "Satellites", value: String(satellites))
            }
            if let altitude = fix.altitudeMeters {
                AzimuthMetric(label: "Altitude", value: String(format: "%.1f m", altitude))
            }
            if let speed = fix.speedKnots {
                AzimuthMetric(label: "Speed", value: String(format: "%.1f kn", speed))
            }
            if let course = fix.courseDegrees {
                AzimuthMetric(label: "Course", value: String(format: "%.1f° true", course))
            }
        }
    }
}
