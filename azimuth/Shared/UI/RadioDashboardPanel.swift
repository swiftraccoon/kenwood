// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import SwiftUI

struct RadioDashboardPanel: View {
    @Environment(AzimuthSceneModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        InstrumentPanel(padding: 16) {
            VStack(alignment: .leading, spacing: AzimuthLayout.cardSpacing) {
                HStack {
                    Label("Live dashboard", systemImage: "waveform.path.ecg")
                        .font(.headline)
                    Spacer()
                    switch model.dashboardPhase {
                    case .inactive:
                        Button("Start", systemImage: "play.fill") { model.startDashboard() }
                            .buttonStyle(.borderedProminent)
                            .disabled(!model.canOperateRadioTools || scenePhase != .active)
                            .accessibilityLabel("Start live dashboard")
                    case .starting, .monitoring:
                        Button("Stop", systemImage: "stop.fill") { model.stopDashboard() }
                            .buttonStyle(.bordered)
                            .accessibilityLabel("Stop live dashboard")
                    case .restoring:
                        ProgressView().controlSize(.small)
                    }
                }
                switch model.dashboardPhase {
                case .inactive:
                    if model.aprsState.status.phase.ownsSerialLink {
                        Text("Stop APRS KISS before monitoring the bands.")
                        aprs(model.aprsState)
                    } else if model.ifDSPModeState.reservesRadioState {
                        Text("Stop IF capture and restore the radio to start the dashboard.")
                    } else if model.radioState.connection.isConnected {
                        Text("Watch both bands, GPS settings and link health. Remote controls pause and Auto Information turns on temporarily if needed.")
                            .font(.callout)
                    } else {
                        Text("Connect the TH-D75 to monitor both bands and link health.")
                            .foregroundStyle(.secondary)
                    }
                case .starting:
                    ProgressView("Reading both bands and radio status…")
                case .monitoring:
                    if let reading = model.dashboardReading { observations(reading) }
                case .restoring:
                    Text("Restoring auto information and checking the connection. Keep the radio connected.")
                }
            }
        }
        .onChange(of: scenePhase) { if scenePhase != .active { model.stopDashboard() } }
        .accessibilityIdentifier("azimuth.radio.dashboard")
    }

    @ViewBuilder
    private func observations(_ reading: RadioDashboardReading) -> some View {
        HStack {
            Text(reading.display ?? "Display mode unavailable")
            if reading.selected == nil { Text("Selected band unavailable") }
            Spacer()
            Text("Updated \(reading.receivedAt, style: .time)")
        }
        .font(.callout.monospacedDigit())
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 265), spacing: 16)], spacing: 12) {
            band(.a, reading.bandA, selected: reading.selected)
            band(.b, reading.bandB, selected: reading.selected)
        }
        Text("Signal is sampled once when squelch opens and returns to S0 when it closes. The gate is unknown until the first change.")
            .font(.caption)
            .foregroundStyle(.secondary)
        Divider()
        Label("Radio status", systemImage: "antenna.radiowaves.left.and.right")
            .font(.headline)
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 155), spacing: 12)], spacing: 12) {
            AzimuthMetric(label: "Battery", value: reading.battery ?? "Unavailable")
            AzimuthMetric(label: "GPS receiver", value: state(reading.gpsEnabled))
            AzimuthMetric(label: "GPS PC output", value: state(reading.gpsOutput))
            AzimuthMetric(label: "Position source", value: reading.positionSource ?? "Unavailable")
            AzimuthMetric(label: "TNC", value: reading.packetMode ?? "Unavailable")
            AzimuthMetric(label: "Beacon mode", value: reading.beacon ?? "Unavailable")
        }
        Text("The dashboard checks these settings every 15 seconds.")
            .font(.caption)
            .foregroundStyle(.secondary)
        Divider()
        RadioPositionPanel()
        Divider()
        aprs(model.aprsState)
        Divider()
        health(reading)
    }

    private func band(_ id: RadioBand, _ band: RadioDashboardBand, selected: RadioBand?) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Band \(id.rawValue)").font(.headline)
                if id == selected {
                    Text("Selected").font(.caption).foregroundStyle(AzimuthPalette.signal)
                }
                Spacer()
                Text(band.mode ?? "Mode unavailable")
            }
            Text(band.frequency)
                .font(.title2.weight(.semibold).monospaced())
                .minimumScaleFactor(0.8)
            HStack {
                AzimuthMetric(label: "Squelch", value: band.squelch.map(String.init) ?? "Unavailable")
                AzimuthMetric(label: "Signal", value: band.gate.signal ?? "Unavailable")
            }
            Label(band.gate.label, systemImage: gateIcon(band.gate))
                .font(.callout)
        }
        .padding(14)
        .background(.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 12))
    }

    private func gateIcon(_ gate: RadioDashboardBand.Gate) -> String {
        switch gate {
        case .unknown: "questionmark.circle"
        case .closed: "speaker.slash"
        case .open: "waveform"
        }
    }

    private func state(_ value: Bool?) -> String {
        value.map { $0 ? "On" : "Off" } ?? "Unavailable"
    }

    @ViewBuilder
    private func aprs(_ state: APRSOperationalState) -> some View {
        let status = state.status
        Label("APRS activity", systemImage: "antenna.radiowaves.left.and.right")
            .font(.headline)
        if status.sessionID == 0 {
            Text("No KISS session recorded on this connection.")
        } else {
            Text(status.phase.isActive ? "Live KISS session" : "Last KISS session")
                .font(.subheadline.weight(.medium))
            Text("Received \(status.receivedPackets) · Sent \(status.transmittedPackets) · Decode errors \(status.decodeFailures) · Dropped \(status.droppedActivities)")
                .font(.callout.monospacedDigit())
            if let row = state.latestSessionPacket {
                Text("\(row.timestamp.formatted()) · \(row.direction.rawValue.uppercased()) · \(row.source ?? "Unknown source") · \(row.summary)")
                    .font(.callout)
                    .lineLimit(3)
            }
        }
        if !status.phase.ownsSerialLink {
            Text("CAT monitoring cannot receive KISS traffic. Stop the dashboard and open APRS to receive packets.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    @ViewBuilder
    private func health(_ reading: RadioDashboardReading) -> some View {
        Label("Connection health", systemImage: "cable.connector")
            .font(.headline)
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 155), spacing: 12)], spacing: 12) {
            AzimuthMetric(label: "CAT exchanges", value: "\(reading.exchanges)")
            AzimuthMetric(label: "Errors", value: "\(reading.errors)")
            AzimuthMetric(label: "Timeouts", value: "\(reading.timeouts)")
            AzimuthMetric(label: "Reconnects restored", value: "\(reading.restored) of \(reading.reconnects)")
            AzimuthMetric(label: "Last latency", value: latency(reading.lastLatencyUS))
            AzimuthMetric(label: "Peak latency", value: latency(reading.maxLatencyUS))
            AzimuthMetric(label: "Missed notifications", value: "\(reading.missedNotifications)")
        }
        Text("Dashboard · \(reading.refreshes) status reads · \(reading.notifications) notifications")
            .font(.callout.monospacedDigit())
        Text(reading.temporaryAI
            ? "Auto Information will turn off when monitoring stops."
            : "Auto Information was already on and will stay on.")
            .font(.caption)
            .foregroundStyle(.secondary)
    }

    private func latency(_ micros: UInt64?) -> String {
        micros.map { "\($0) µs" } ?? "Unavailable"
    }
}
