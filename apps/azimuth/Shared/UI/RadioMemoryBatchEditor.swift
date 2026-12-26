// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import SwiftUI

struct RadioMemoryBatchEditor: View {
    let snapshot: RadioMemorySnapshot
    let review: (Result<RadioMemoryReview, Error>) -> Void

    @State private var action = RadioBatchAction.edit
    @State private var selection: Set<UInt16> = []
    @State private var search = ""
    @State private var duplicateOnly = false
    @State private var targets: [UInt16: String] = [:]
    @State private var start = ""
    @State private var keeper: UInt16?
    @State private var editedFields: Set<String> = []
    @State private var fields: [RadioMemoryPicker] = []
    @State private var labels: [UInt8: String] = [:]

    private var matches: [RadioMemoryDraft] {
        let counts = Dictionary(grouping: snapshot.channels) { [$0.receiveMHz, $0.mode] }
        return snapshot.channels.filter { row in
            let repeated = (counts[[row.receiveMHz, row.mode]]?.count ?? 0) > 1
            return (!duplicateOnly || repeated) && (search.isEmpty
                || row.name.localizedCaseInsensitiveContains(search)
                || row.receiveMHz.contains(search)
                || String(format: "%03d", Int(row.id)).contains(search))
        }
    }

    var body: some View {
        Form {
            Section {
                Picker("Operation", selection: $action) {
                    ForEach(RadioBatchAction.allCases, id: \.self) { option in
                        Text(option.rawValue).tag(option)
                    }
                }
            }
            if action == .rename {
                Section("Group names · Up to 16 printable ASCII characters") {
                    ForEach(snapshot.groups.keys.sorted(), id: \.self) { group in
                        TextField("Group \(group)", text: Binding(
                            get: { labels[group] ?? snapshot.groups[group] ?? "" },
                            set: { labels[group] = $0 }
                        ))
                    }
                }
            } else {
                selectionSection
                switch action {
                case .edit: editSection
                case .move: moveSection
                case .duplicates:
                    Section {
                        Picker("Keep", selection: $keeper) {
                            Text("Choose a memory").tag(UInt16?.none)
                            ForEach(selection.sorted(), id: \.self) { slot in
                                Text("Memory \(slot)").tag(Optional(slot))
                            }
                        }
                    } footer: {
                        Text("All selected slots must have the same receive frequency and mode. Review tone and offset differences before removing any channel.")
                    }
                case .frequency, .name, .group:
                    Text("Reorder only the selected slots. Unselected channels stay in place.")
                case .delete:
                    Text("Each selected slot will become empty.")
                case .rename: EmptyView()
                }
            }
        }
        .formStyle(.grouped)
        .onAppear { fields = snapshot.channels.first?.settings ?? [] }
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button("Review batch") {
                    review(Result {
                        try snapshot.batch(
                            action, slots: selection, destinations: targets,
                            settings: fields.filter { editedFields.contains($0.id) },
                            keeper: keeper, labels: labels
                        )
                    })
                }
                .disabled(action == .rename ? labels.isEmpty : selection.isEmpty)
            }
        }
    }

    private var selectionSection: some View {
        let visible = matches
        return Section {
            TextField("Name, slot or MHz", text: $search)
            Toggle("Shared frequency and mode only", isOn: $duplicateOnly)
            HStack {
                Button("Select matches") { selection.formUnion(visible.map(\.id)) }
                Button("Clear") { selection.removeAll() }
                Spacer()
                Text("\(selection.count) selected")
            }
            .buttonStyle(.bordered)
            ScrollView {
                LazyVStack(alignment: .leading) {
                    ForEach(visible) { row in
                        Toggle(isOn: Binding(
                            get: { selection.contains(row.id) },
                            set: { checked in
                                if checked { selection.insert(row.id) } else { selection.remove(row.id) }
                            }
                        )) {
                            Text("\(String(format: "%03d", Int(row.id)))   \(row.name) · \(row.receiveMHz) MHz · \(row.mode)")
                                .monospacedDigit()
                        }
                    }
                }
            }
            .frame(height: 210)
        } header: {
            Text("Programmed memories")
        } footer: {
            Text("Changing the filter keeps hidden selections. Clear to start over.")
        }
    }

    private var editSection: some View {
        Section {
            ForEach($fields) { $field in
                HStack {
                    Toggle(field.title, isOn: Binding(
                        get: { editedFields.contains(field.id) },
                        set: { enabled in
                            if enabled { editedFields.insert(field.id) } else { editedFields.remove(field.id) }
                        }
                    ))
                    if editedFields.contains(field.id) {
                        Picker(field.title, selection: $field.value) {
                            ForEach(field.choices, id: \.value) { choice in
                                Text(choice.title).tag(choice.value)
                            }
                        }
                        .labelsHidden()
                    }
                }
            }
        } header: {
            Text("Apply only the enabled fields to every selected memory")
        }
    }

    private var moveSection: some View {
        Section {
            HStack {
                TextField("First target", text: $start)
                Button("Number consecutively") {
                    guard let first = UInt16(start), first <= 999 else { return }
                    for (offset, slot) in selection.sorted().enumerated() {
                        targets[slot] = String(Int(first) + offset)
                    }
                }
                .disabled((Int(start) ?? -1) < 0 || (Int(start) ?? 1000) > 1000 - selection.count)
                Button("Reverse") {
                    for (slot, target) in zip(selection.sorted(), selection.sorted().reversed()) {
                        targets[slot] = String(target)
                    }
                }
            }
            .buttonStyle(.bordered)
            ForEach(selection.sorted(), id: \.self) { slot in
                TextField("Memory \(slot) to", text: Binding(
                    get: { targets[slot] ?? String(slot) },
                    set: { targets[slot] = $0 }
                ))
            }
        } footer: {
            Text("Assign each channel a different destination. Only selected slots can swap or rotate into occupied destinations.")
        }
    }
}
