// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import SwiftUI
import UniformTypeIdentifiers

struct RadioToolsPanel: View {
    @Environment(AzimuthSceneModel.self) private var model
    @State private var frequency = ""
    @State private var usbOperation: RadioVFORequest?
    @State private var editingMemories = false
    @State private var pickingBackup = false
    @State private var openingBackup = false
    @State private var backup: RadioBackup?
    @State private var importError: String?

    var body: some View {
        InstrumentPanel(padding: 16) {
            VStack(alignment: .leading, spacing: AzimuthLayout.cardSpacing) {
                HStack {
                    Label("Selected VFO", systemImage: "dial.medium")
                        .font(.headline)
                    Spacer()
                    Button("Read VFO", systemImage: "arrow.clockwise") {
                        Task { await model.performVFO(.read) }
                    }
                    .disabled(!model.canOperateRadioTools)
                }
                if let reading = model.radioState.vfo {
                    controls(reading)
                } else {
                    Text("Read the selected band and CAT counters before tuning.")
                        .foregroundStyle(.secondary)
                }
                Divider()
                HStack {
                    Button("Radio memories…", systemImage: "list.number") {
                        editingMemories = true
                    }
                    .disabled(!model.canOperateRadioTools)
                    Text("Read, edit or import regular channels. Review changes before writing.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                Divider()
                HStack {
                    Button("Open backup…", systemImage: "folder") {
                        importError = nil
                        pickingBackup = true
                    }
                    .disabled(openingBackup)
                    if openingBackup { ProgressView().controlSize(.small) }
                    Text("Review a .d75 configuration or raw memory image offline.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                if let importError {
                    Label(importError, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red)
                }
            }
        }
        .confirmationDialog("Use USB programming on Band B?", isPresented: Binding(
            get: { usbOperation != nil },
            set: { if !$0 { usbOperation = nil } }
        ), titleVisibility: .visible, presenting: usbOperation) { request in
            Button("Continue over USB", role: .destructive) {
                Task { await model.performVFO(request) }
            }
        } message: { request in
            Text(usbDescription(request) + " Keep a backup and leave the controls idle. Azimuth checks the battery, reads page 7 and can temporarily select DV, restore the saved mode and restart the radio.")
        }
        .sheet(isPresented: $editingMemories) {
            RadioMemoryEditor()
        }
        .onChange(of: model.radioState.vfo?.selected.band) { frequency = "" }
        .fileImporter(isPresented: $pickingBackup, allowedContentTypes: [.data]) { result in
            Task { await openBackup(result) }
        }
        .sheet(isPresented: Binding(
            get: { backup != nil },
            set: { if !$0 { backup = nil } }
        )) {
            if let backup { RadioBackupReview(backup: backup) }
        }
    }

    @ViewBuilder
    private func controls(_ reading: RadioVFOReading) -> some View {
        Text("Last read · \(reading.selected.label)")
            .font(.headline.monospacedDigit())
        HStack {
            if let battery = reading.battery {
                Text("Battery \(battery)")
            }
            Text(reading.capturedAt, style: .time)
            Spacer()
            Text("Missed notifications \(reading.missedNotifications)")
        }
        .font(.caption.monospacedDigit())
        if let last = reading.lastLatencyUS, let slowest = reading.maxLatencyUS {
            Text("CAT latency · Last \(last) µs · Peak \(slowest) µs")
                .font(.caption.monospacedDigit())
        }
        Text("CAT exchanges \(reading.exchanges) · Errors \(reading.errors) · Timeouts \(reading.timeouts) · Reconnects \(reading.restored) of \(reading.reconnects) successful")
            .font(.caption.monospacedDigit())
            .foregroundStyle(.secondary)
        HStack {
            TextField("Target in MHz", text: $frequency)
                .textFieldStyle(.roundedBorder)
                .frame(maxWidth: 170)
            Button("Tune \(reading.selected.band.rawValue)") {
                let target = frequency.trimmingCharacters(in: .whitespacesAndNewlines)
                if reading.selected.needsUSB223 {
                    usbOperation = .tuneUSB223(mhz: target)
                } else {
                    Task { await model.performVFO(.tune(band: reading.selected.band, mhz: target)) }
                }
            }
            .buttonStyle(.borderedProminent)
            .disabled(frequency.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                || model.radioState.pendingChanges.contains { $0.kind == .tuning }
                || model.radioState.recoveryError != nil)
        }
        .disabled(!model.canOperateRadioTools)
        Text(reading.selected.tuningHint)
            .font(.callout)
        if let previous = reading.restore {
            Button("Restore \(previous.label)", systemImage: "arrow.uturn.backward") {
                if previous.needsUSB223 {
                    usbOperation = .restoreUSB223
                } else {
                    Task { await model.performVFO(.restore) }
                }
            }
            .disabled(!model.canOperateRadioTools || previous.band != reading.selected.band)
        }
        Text("Keep or restore a pending tune before tuning again. Leave the band selected and its settings unchanged for restoration.")
            .font(.caption)
            .foregroundStyle(.secondary)
    }

    private func usbDescription(_ request: RadioVFORequest) -> String {
        if case .tuneUSB223(let mhz) = request { return "Tune Band B to \(mhz) MHz." }
        return "Restore the previous Band B frequency."
    }

    @MainActor
    private func openBackup(_ result: Result<URL, Error>) async {
        openingBackup = true
        defer { openingBackup = false }
        do {
            let url = try result.get()
            backup = try await Task.detached(priority: .userInitiated) {
                try RadioBackup.open(url)
            }.value
        } catch {
            importError = error.localizedDescription
        }
    }
}

private struct RadioBackupReview: View {
    @Environment(\.dismiss) private var dismiss
    let backup: RadioBackup
    @State private var search = ""
    @State private var sharedOnly = false

    var body: some View {
        let matches = backup.matching(search, sharedOnly: sharedOnly)
        NavigationStack {
            List {
                Section("Stored configuration") {
                    LabeledContent("D-STAR repeaters", value: backup.repeaterCount.map(String.init) ?? "Unknown")
                    LabeledContent("APRS position", value: backup.positionSource ?? "Unknown")
                    LabeledContent("Beacon mode", value: backup.beaconMode ?? "Unknown")
                    LabeledContent("Packet rate", value: backup.packetRate ?? "Unknown")
                }
                Section {
                    Toggle("Only channels sharing a frequency and mode", isOn: $sharedOnly)
                    if matches.isEmpty {
                        Text("No matching channels").foregroundStyle(.secondary)
                    }
                    ForEach(matches) { channel in
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text(channel.number).font(.body.monospacedDigit())
                                Text(channel.name).fontWeight(.semibold)
                                Spacer()
                                Text("\(channel.mhz) MHz").monospacedDigit()
                            }
                            HStack {
                                if let group = channel.group { Text("Group \(group)") }
                                Text(channel.mode)
                                Text(channel.duplex)
                                Text(channel.signaling)
                            }
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        }
                        .accessibilityElement(children: .combine)
                    }
                } header: {
                    Text("\(matches.count) of \(backup.channels.count) programmed channels")
                }
            }
            .searchable(text: $search, prompt: "Channel name, number or MHz")
            .navigationTitle("Backup review")
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        #if os(macOS)
        .frame(minWidth: 560, minHeight: 500)
        #endif
    }
}
