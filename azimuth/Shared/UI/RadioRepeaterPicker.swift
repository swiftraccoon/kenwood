// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import SwiftUI

struct RadioRepeaterPicker: View {
    let directory: RadioRepeaterImport
    let review: (Result<RadioMemoryReview, Error>) -> Void
    @State private var correcting = false
    @State private var search = ""
    @State private var start = "0"
    @State private var selected: Set<UInt64> = []
    @State private var corrections: [UInt16: RadioCorrection] = [:]

    var body: some View {
        VStack {
            Picker("CSV operation", selection: $correcting) {
                Text("Import new").tag(false)
                Text("Correct existing").tag(true)
            }
            .pickerStyle(.segmented)
            .padding(.horizontal)
            if correcting { correctionList } else { importList }
        }
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button("Review changes") {
                    review(Result {
                        if correcting { return try directory.reviewCorrections(corrections) }
                        guard let number = UInt16(start), number < 1000 else {
                            throw RadioControllerError.operationFailed("Choose a starting slot from 0 through 999.")
                        }
                        return try directory.reviewImport(selected, startingAt: number)
                    })
                }
                .disabled(correcting ? !corrections.values.contains { $0 != .skip } : selected.isEmpty)
            }
        }
    }

    private var importList: some View {
        let matches = directory.rows.filter {
            search.isEmpty || $0.call.localizedCaseInsensitiveContains(search)
                || $0.place.localizedCaseInsensitiveContains(search) || $0.output.contains(search)
        }
        return List {
            Section {
                HStack {
                    TextField("Starting memory", text: $start)
                        .textFieldStyle(.roundedBorder)
                        .frame(maxWidth: 140)
                    Spacer()
                    Button("Select visible FM") {
                        selected.formUnion(matches.filter(\.importable).map(\.line))
                    }
                    Button("Clear") { selected.removeAll() }
                }
                .buttonStyle(.bordered)
            } footer: {
                Text("Assign selected rows to empty memories in file order from the starting slot. Occupied memories are skipped.")
            }
            Section("\(selected.count) selected · \(directory.rows.count) source rows") {
                ForEach(matches, id: \.line) { row in
                    Toggle(isOn: Binding(
                        get: { selected.contains(row.line) },
                        set: {
                            if $0 { selected.insert(row.line) } else { selected.remove(row.line) }
                        }
                    )) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("\(row.call) · \(row.place)").fontWeight(.medium)
                            Text("\(row.modes) · Output \(row.output) MHz · Input \(row.input) MHz")
                            Text("Uplink / downlink \(row.tones)")
                                .foregroundStyle(.secondary)
                            if !row.importable {
                                Text("Unavailable for FM import").foregroundStyle(.secondary)
                            }
                        }
                    }
                    .disabled(!row.importable)
                }
            }
        }
        .searchable(text: $search, prompt: "Call, location or output MHz")
    }

    private var correctionList: some View {
        List {
            Section {
                Text("Only unique FM matches by call and output frequency with different input or signaling appear here. Blank tone cells preserve that direction.")
                Button("Clear selections") { corrections.removeAll() }
            }
            Section("\(directory.differences.count) matching memories with differences") {
                ForEach(directory.differences) { match in
                    VStack(alignment: .leading, spacing: 6) {
                        Text("\(match.id) · \(match.row.call) · \(match.row.output) MHz")
                            .font(.headline.monospacedDigit())
                        Text("Input MHz \(match.currentInput) → \(match.row.input)")
                        Text("Uplink / downlink \(match.currentTones) → \(match.row.tones)")
                        Picker("Change", selection: Binding(
                            get: { corrections[match.id] ?? .skip },
                            set: { corrections[match.id] = $0 }
                        )) {
                            ForEach(match.choices, id: \.self) { choice in
                                Text(choice.rawValue).tag(choice)
                            }
                        }
                        .pickerStyle(.segmented)
                    }
                    .padding(.vertical, 4)
                }
            }
        }
    }
}
