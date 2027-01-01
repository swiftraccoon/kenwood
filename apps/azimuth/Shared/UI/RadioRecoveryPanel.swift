// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import SwiftUI

struct RadioRecoveryPanel: View {
    @Environment(AzimuthSceneModel.self) private var model
    @State private var prompt: RadioPendingChange?
    @State private var decision = RadioChangeDecision.restore
    @State private var result: String?
    @State private var failure: String?

    var body: some View {
        if !model.radioState.pendingChanges.isEmpty || model.radioState.recoveryError != nil
            || result != nil || failure != nil {
            InstrumentPanel(padding: 16) {
                VStack(alignment: .leading, spacing: 10) {
                    Label("Change recovery", systemImage: "arrow.uturn.backward.circle")
                        .font(.headline)
                    if let failure = model.radioState.recoveryError ?? failure {
                        Text(failure).foregroundStyle(.red).textSelection(.enabled)
                    }
                    if let result {
                        HStack {
                            Text(result)
                            Spacer()
                            Button("Dismiss") { self.result = nil }
                        }
                    }
                    ForEach(model.radioState.pendingChanges) { item in
                        Divider()
                        Text(item.label).font(.headline.monospacedDigit())
                        Text("TH-D75 \(item.serial)")
                        if !item.ready {
                            Text("Preflight stopped before writing. Verify the current settings and remove the record to continue.")
                        }
                        if !item.pages.isEmpty {
                            DisclosureGroup("Guarded pages") {
                                Text(item.pages.map { String(format: "0x%04X", Int($0)) }.joined(separator: ", "))
                                    .font(.caption.monospaced()).textSelection(.enabled)
                            }
                            if item.ready {
                                Text(item.kind == .tuning
                                    ? "Restore with USB attached. The radio can restart during the saved-mode check."
                                    : "Restoration checks the live pages before reversing recognized changes. The radio can restart.")
                            }
                        }
                        HStack {
                            Button("Review restore…") { confirm(item, .restore) }
                                .disabled(!item.ready)
                            Button("Keep current settings…") { confirm(item, .keep) }
                        }
                        .buttonStyle(.bordered)
                        .disabled(!model.canOperateRadioTools)
                    }
                }
            }
            .confirmationDialog(
                decision == .keep ? "Remove this recovery record?" : "Restore the recorded settings?",
                isPresented: Binding(get: { prompt != nil }, set: { if !$0 { prompt = nil } }),
                titleVisibility: .visible, presenting: prompt
            ) { change in
                Button(decision == .keep ? "Keep and remove record" : "Verify and restore", role: .destructive) {
                    let chosen = decision
                    Task {
                        do { result = try await model.resolve(change, decision: chosen) }
                        catch { failure = error.localizedDescription }
                    }
                }
            } message: { change in
                Text(change.label + (decision == .keep
                    ? "\nCheck the live settings first. Removing the record loses this rollback even if a write was interrupted."
                    : "\nKeep the radio connected and its controls idle. A different radio or an unrecognized change stops restoration."))
            }
        }
    }

    private func confirm(_ change: RadioPendingChange, _ choice: RadioChangeDecision) {
        result = nil
        failure = nil
        decision = choice
        prompt = change
    }
}
