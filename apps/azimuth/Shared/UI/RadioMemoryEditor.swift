// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import SwiftUI
import UniformTypeIdentifiers

struct RadioMemoryEditor: View {
    @Environment(AzimuthSceneModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var draft: RadioMemoryDraft?
    @State private var batching = false
    @State private var directory: RadioRepeaterImport?
    @State private var review: RadioMemoryReview?
    @State private var pickingCSV = false
    @State private var working = false
    @State private var confirming = false
    @State private var message: String?
    @State private var error: String?
    @State private var search = ""
    @State private var destination = ""

    private var snapshot: RadioMemorySnapshot? { model.radioState.memories }
    private var editing: Bool { draft != nil || directory != nil || batching }

    var body: some View {
        NavigationStack {
            VStack(spacing: AzimuthLayout.cardSpacing) {
                if working {
                    ProgressView("Waiting for the radio or file…")
                        .padding()
                    #if os(iOS)
                    Text("Stay in Azimuth until this has ended. An iPad stops an app half a minute after you leave it, and a change then ends early.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal)
                    #endif
                }
                if let message {
                    Label(message, systemImage: "checkmark.circle")
                        .foregroundStyle(.secondary)
                }
                if let error {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red)
                        .padding(.horizontal)
                        .textSelection(.enabled)
                }
                content
            }
            .navigationTitle("Radio memories")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(editing ? "Back" : "Done") {
                        if editing { resetEditor() } else { dismiss() }
                    }
                    .disabled(working)
                }
                if !editing && snapshot != nil {
                    ToolbarItem(placement: .primaryAction) {
                        Button("Read memories", systemImage: "arrow.down.circle") {
                            confirming = true
                        }
                        .disabled(working || !model.canOperateRadioTools)
                    }
                }
            }
        }
        .interactiveDismissDisabled(working)
        .confirmationDialog("Read regular memories?", isPresented: $confirming, titleVisibility: .visible) {
            Button("Read memories") { transfer(nil) }
        } message: {
            Text("Programming restarts the radio. Keep the control link connected. Pending recovery records are retained.")
        }
        .fileImporter(isPresented: $pickingCSV, allowedContentTypes: [.commaSeparatedText, .plainText, .data]) { result in
            if let snapshot { openCSV(result, snapshot: snapshot) }
        }
        .sheet(item: $review) { change in
            RadioMemoryReviewView(review: change) {
                review = nil
                transfer(change)
            }
        }
        .onChange(of: snapshot?.id) {
            batching = false
            review = nil
            draft = nil
            directory = nil
            destination = snapshot?.vacant.first.map(String.init) ?? ""
        }
        #if os(macOS)
        .frame(minWidth: 660, minHeight: 560)
        #endif
    }

    @ViewBuilder
    private var content: some View {
        if let snapshot {
            if batching {
                RadioMemoryBatchEditor(snapshot: snapshot, review: show)
                    .disabled(working)
            } else if let draft = Binding($draft) {
                form(draft, snapshot: snapshot)
                    .disabled(working)
            } else if let directory {
                RadioRepeaterPicker(directory: directory) { result in
                    show(result)
                }
                .disabled(working)
            } else {
                memories(snapshot)
                    .disabled(working)
            }
        } else {
            ContentUnavailableView {
                Label("Read memories to begin", systemImage: "list.number")
            } description: {
                Text("Read the radio before creating channels or comparing a RepeaterBook CSV.")
            } actions: {
                Button("Read memories") { confirming = true }
                    .buttonStyle(.borderedProminent)
                    .disabled(working || !model.canOperateRadioTools)
            }
        }
    }

    private func memories(_ snapshot: RadioMemorySnapshot) -> some View {
        let matches = snapshot.channels.filter {
            search.isEmpty || $0.name.localizedCaseInsensitiveContains(search)
                || String(format: "%03d", Int($0.id)).contains(search)
                || $0.receiveMHz.contains(search)
        }
        return List {
            Section {
                HStack {
                    TextField("Empty slot", text: $destination)
                        .frame(maxWidth: 105)
                        .textFieldStyle(.roundedBorder)
                    Button("Create") {
                        do {
                            draft = try snapshot.newMemory(number: slot())
                            message = nil
                            error = nil
                        } catch { self.error = radioMemoryError(error) }
                    }
                    .disabled(snapshot.vacant.isEmpty)
                    Spacer()
                    Button("Batch…") { batching = true }
                    Button("RepeaterBook CSV…") { pickingCSV = true }
                }
                .buttonStyle(.bordered)
                if snapshot.hasRollback {
                    Button("Review rollback", systemImage: "arrow.uturn.backward") {
                        show(Result { try snapshot.rollback() })
                    }
                }
            } footer: {
                Text("Use an empty slot from 0 through 999. Keep or restore a pending change in Radio before applying another batch.")
            }
            Section("\(matches.count) of \(snapshot.channels.count) programmed channels") {
                ForEach(matches) { row in
                    Button {
                        draft = row
                        message = nil
                        error = nil
                    } label: {
                        HStack {
                            Text(String(format: "%03d", Int(row.id))).monospacedDigit()
                            Text(row.name).fontWeight(.medium)
                            Spacer()
                            Text(row.mode).foregroundStyle(.secondary)
                            Text("\(row.receiveMHz) MHz").monospacedDigit()
                            Image(systemName: "chevron.right").foregroundStyle(.secondary)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .searchable(text: $search, prompt: "Name, slot or MHz")
        .onAppear {
            if destination.isEmpty { destination = snapshot.vacant.first.map(String.init) ?? "" }
        }
    }

    private func form(_ draft: Binding<RadioMemoryDraft>, snapshot: RadioMemorySnapshot) -> some View {
        Form {
            Section("Memory \(draft.wrappedValue.id)") {
                TextField("Name", text: draft.name)
                TextField("Receive MHz", text: draft.receiveMHz)
                TextField(draft.wrappedValue.isSplit ? "Transmit MHz" : "Offset MHz", text: draft.transmitMHz)
            }
            Section("Tuning and signaling") {
                ForEach(draft.settings) { $setting in
                    Picker(setting.title, selection: $setting.value) {
                        ForEach(setting.choices, id: \.value) { choice in
                            Text(choice.title).tag(choice.value)
                        }
                    }
                }
            }
            Section("D-STAR") {
                TextField("Destination", text: draft.destination)
                TextField("Repeater 1", text: draft.firstRepeater)
                TextField("Repeater 2", text: draft.secondRepeater)
            }
            if !draft.wrappedValue.create {
                Section("Original channel") {
                    HStack {
                        TextField("Empty slot", text: $destination)
                            .frame(maxWidth: 120)
                        Button("Review copy") {
                            show(Result { try snapshot.copy(draft.wrappedValue.id, to: slot()) })
                        }
                        .disabled(snapshot.vacant.isEmpty)
                    }
                    Button("Review deletion", role: .destructive) {
                        show(Result { try snapshot.delete(draft.wrappedValue.id) })
                    }
                }
            }
        }
        .formStyle(.grouped)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button("Review changes") {
                    show(Result { try snapshot.review(draft.wrappedValue) })
                }
            }
        }
    }

    private func slot() throws -> UInt16 {
        guard let slot = UInt16(destination), slot <= 999 else {
            throw RadioControllerError.operationFailed("Enter a memory number from 0 through 999.")
        }
        return slot
    }

    private func show(_ result: Result<RadioMemoryReview, Error>) {
        error = nil
        message = nil
        do { review = try result.get() } catch { self.error = radioMemoryError(error) }
    }

    private func resetEditor() {
        batching = false
        draft = nil
        directory = nil
        error = nil
        message = nil
    }

    private func transfer(_ change: RadioMemoryReview?) {
        guard !working else { return }
        working = true
        resetEditor()
        Task {
            defer { working = false }
            do {
                try await model.programMemories(change)
                search = ""
                if let change {
                    message = "Verified \(change.writeCount) page writes for \(change.changes.count) memories and \(change.groupChanges.count) group labels."
                } else {
                    message = "Regular memories read from the radio."
                }
            } catch {
                self.error = radioMemoryError(error)
            }
        }
    }

    private func openCSV(_ result: Result<URL, Error>, snapshot: RadioMemorySnapshot) {
        working = true
        resetEditor()
        Task {
            defer { working = false }
            do {
                let url = try result.get()
                let parsed = try await Task.detached(priority: .userInitiated) {
                    try RadioRepeaterImport(url: url, snapshot: snapshot)
                }.value
                guard self.snapshot?.id == snapshot.id else { return }
                directory = parsed
            } catch {
                self.error = radioMemoryError(error)
            }
        }
    }
}

private struct RadioMemoryReviewView: View {
    @Environment(AzimuthSceneModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let review: RadioMemoryReview
    let approve: () -> Void
    @State private var confirming = false

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Text("\(review.changes.count) memories · \(review.groupChanges.count) group labels · \(review.writeCount) page writes")
                        .font(.headline.monospacedDigit())
                    Text("Azimuth checks all affected pages before writing and verifies each write. A change that is cut off can leave a part of it in the radio. Change recovery in Radio then shows the way back.")
                        .foregroundStyle(.secondary)
                    if !canApply {
                        Text("Close the editor and resolve the pending memory change in Radio first.")
                            .foregroundStyle(AzimuthPalette.caution)
                    }
                }
                ForEach(review.groupChanges) { group in
                    LabeledContent("Group \(group.id)") {
                        Text("\(group.before.isEmpty ? "Empty" : group.before) → \(group.after.isEmpty ? "Empty" : group.after)")
                    }
                }
                ForEach(review.changes) { change in
                    Section("\(change.action) memory \(change.id)") {
                        ForEach(change.fields) { field in
                            LabeledContent(field.id) {
                                Text("\(field.before) → \(field.after)")
                                    .monospacedDigit()
                                    .textSelection(.enabled)
                            }
                        }
                    }
                }
            }
            .navigationTitle(review.isRollback ? "Review rollback" : "Review changes")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .primaryAction) {
                    Button(review.isRollback ? "Roll back…" : "Apply…") { confirming = true }
                        .disabled(!canApply)
                }
            }
        }
        .confirmationDialog("Write these memories?", isPresented: $confirming, titleVisibility: .visible) {
            Button("Write to radio", role: .destructive, action: approve)
        } message: {
            Text("Keep the control link connected through the radio restart. A pending recovery record blocks another write until resolved.")
        }
        #if os(macOS)
        .frame(minWidth: 560, minHeight: 475)
        #endif
    }

    private var canApply: Bool {
        model.radioState.recoveryError == nil &&
            (review.isRollback || !model.radioState.pendingChanges.contains { $0.kind == .memories })
    }
}
