// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation

struct RadioMemoryPicker: Identifiable, Sendable {
    fileprivate let field: MemoryField
    var value: UInt8
    var id: String { title }
    var title: String {
        switch field {
        case .band: "Band"
        case .group: "Group"
        case .lockout: "Skip on scan"
        case .mode: "Mode"
        case .receiveStep: "Receive step"
        case .transmitStep: "Transmit step"
        case .fine: "Fine tuning"
        case .fineStep: "Fine step"
        case .split: "Odd split"
        case .shift: "Shift"
        case .reverse: "Reverse"
        case .signaling: "Signaling"
        case .tone: "Transmit tone"
        case .ctcss: "CTCSS"
        case .dcs: "DCS"
        case .cross: "Cross tone"
        case .squelch: "Digital squelch"
        case .digitalCode: "Digital code"
        }
    }
    var choices: [MemoryChoice] { Self.catalog[field] ?? [] }
    var selected: String { choices.first { $0.value == value }?.title ?? "Unknown" }

    private static let catalog = Dictionary(uniqueKeysWithValues: [
        MemoryField.band, .group, .lockout, .mode, .receiveStep, .transmitStep,
        .fine, .fineStep, .split, .shift, .reverse, .signaling, .tone, .ctcss,
        .dcs, .cross, .squelch, .digitalCode
    ].map { ($0, memoryChoices(field: $0)) })
}

struct RadioMemoryDraft: Identifiable, Sendable {
    let id: UInt16
    let create: Bool
    var name: String
    var receiveMHz: String
    var transmitMHz: String
    var destination: String
    var firstRepeater: String
    var secondRepeater: String
    var settings: [RadioMemoryPicker]

    var mode: String { settings.first { $0.field == .mode }?.selected ?? "" }
    var isSplit: Bool { settings.first { $0.field == .split }?.value == 1 }

    init(_ form: MemoryForm, create: Bool = false) {
        id = form.number
        self.create = create
        name = form.name
        receiveMHz = form.receiveMhz
        transmitMHz = form.transmitMhz
        destination = form.urCall
        firstRepeater = form.rpt1
        secondRepeater = form.rpt2
        settings = form.selections.map { RadioMemoryPicker(field: $0.field, value: $0.value) }
    }

    fileprivate var candidate: MemoryForm {
        MemoryForm(
            number: id, name: name, receiveMhz: receiveMHz, transmitMhz: transmitMHz,
            urCall: destination, rpt1: firstRepeater, rpt2: secondRepeater,
            selections: settings.map { MemorySelection(field: $0.field, value: $0.value) }
        )
    }

    fileprivate var displayFields: [(String, String)] {
        [
            ("Name", "“\(name)”"), ("Receive MHz", receiveMHz), ("Offset / split MHz", transmitMHz),
            ("Destination", "“\(destination)”"), ("Repeater 1", "“\(firstRepeater)”"),
            ("Repeater 2", "“\(secondRepeater)”")
        ] + settings.map { ($0.title, $0.selected) }
    }
}

struct RadioMemoryDifference: Identifiable, Sendable {
    struct Field: Identifiable, Sendable {
        let id: String
        let before: String
        let after: String
    }

    let id: UInt16
    let action: String
    let fields: [Field]

    init(_ change: MemoryDifference) {
        id = change.number
        action = change.before == nil ? "Create" : change.after == nil ? "Delete" : "Edit"
        let before = change.before.map { RadioMemoryDraft($0).displayFields }
        let after = change.after.map { RadioMemoryDraft($0).displayFields }
        let original = Dictionary(uniqueKeysWithValues: before ?? [])
        let replacement = Dictionary(uniqueKeysWithValues: after ?? [])
        fields = (after ?? before ?? []).compactMap { key, _ in
            guard original[key] != replacement[key] else { return nil }
            return Field(id: key, before: original[key] ?? "–", after: replacement[key] ?? "–")
        }
    }
}

struct RadioMemoryReview: Identifiable, Sendable {
    let id = UUID()
    let snapshotID: UUID
    let plan: MemoryPreview
    let changes: [RadioMemoryDifference]
    let groupChanges: [RadioGroupChange]
    let writeCount: UInt32
    let isRollback: Bool

    init(snapshot: RadioMemorySnapshot, plan: MemoryPreview, rollback: Bool = false) throws {
        snapshotID = snapshot.id
        self.plan = plan
        changes = try plan.differences().map(RadioMemoryDifference.init)
        groupChanges = plan.groupDifferences().map {
            RadioGroupChange(id: $0.group, before: $0.before, after: $0.after)
        }
        writeCount = plan.writeCount()
        isRollback = rollback
    }
}

struct RadioGroupChange: Identifiable, Sendable {
    let id: UInt8
    let before: String
    let after: String
}

enum RadioBatchAction: String, CaseIterable {
    case edit = "Edit fields"
    case move = "Move or swap"
    case frequency = "Sort by frequency"
    case name = "Sort by name"
    case group = "Sort by group"
    case duplicates = "Keep one duplicate"
    case delete = "Delete selected"
    case rename = "Rename groups"
}

struct RadioMemorySnapshot: Equatable, Sendable {
    let id = UUID()
    fileprivate let book: MemoryBook
    let channels: [RadioMemoryDraft]
    let vacant: [UInt16]
    let hasRollback: Bool
    let groups: [UInt8: String]

    init(book: MemoryBook, allowRollback: Bool = true) throws {
        self.book = book
        channels = try book.memories().map { RadioMemoryDraft($0) }
        let used = Set(channels.map(\.id))
        vacant = (UInt16(0)...999).filter { !used.contains($0) }
        hasRollback = allowRollback && book.rollbackPreview() != nil
        groups = try Dictionary(uniqueKeysWithValues: book.groupLabels().map { ($0.group, $0.name) })
    }

    func withoutRollback() throws -> Self { try Self(book: book, allowRollback: false) }

    func batch(
        _ action: RadioBatchAction,
        slots: Set<UInt16>,
        destinations: [UInt16: String] = [:],
        settings: [RadioMemoryPicker] = [],
        keeper: UInt16? = nil,
        labels: [UInt8: String] = [:]
    ) throws -> RadioMemoryReview {
        let numbers = slots.sorted()
        let command: MemoryBatch
        switch action {
        case .edit:
            let entries = channels.filter { slots.contains($0.id) }.map { row in
                var changed = row
                for setting in settings {
                    if let index = changed.settings.firstIndex(where: { $0.field == setting.field }) {
                        changed.settings[index] = setting
                    }
                }
                return changed.candidate
            }
            guard entries.count == slots.count else {
                throw RadioControllerError.operationFailed("Select programmed memories.")
            }
            command = .edit(entries: entries)
        case .move:
            let moves = try numbers.map { source in
                guard let destination = UInt16(destinations[source] ?? String(source)), destination <= 999 else {
                    throw RadioControllerError.operationFailed("Enter a destination from 0 through 999 for memory \(source).")
                }
                return MemoryMove(source: source, destination: destination)
            }
            command = .move(moves: moves)
        case .frequency: command = .sort(slots: numbers, order: .frequency)
        case .name: command = .sort(slots: numbers, order: .name)
        case .group: command = .sort(slots: numbers, order: .group)
        case .duplicates:
            guard let keeper, slots.contains(keeper) else {
                throw RadioControllerError.operationFailed("Choose a selected memory to keep.")
            }
            command = .resolveDuplicates(keep: keeper, remove: numbers.filter { $0 != keeper })
        case .delete: command = .delete(slots: numbers)
        case .rename:
            command = .renameGroups(labels: labels.keys.sorted().compactMap { group in
                guard let name = labels[group], groups[group] != name else { return nil }
                return GroupLabel(group: group, name: name)
            })
        }
        return try RadioMemoryReview(snapshot: self, plan: book.previewBatch(batch: command))
    }

    static func == (lhs: Self, rhs: Self) -> Bool { lhs.id == rhs.id }

    func newMemory(number: UInt16) throws -> RadioMemoryDraft {
        try RadioMemoryDraft(book.newMemory(number: number), create: true)
    }

    func review(_ draft: RadioMemoryDraft) throws -> RadioMemoryReview {
        try RadioMemoryReview(
            snapshot: self, plan: book.previewMemory(candidate: draft.candidate, create: draft.create)
        )
    }

    func copy(_ source: UInt16, to destination: UInt16) throws -> RadioMemoryReview {
        try RadioMemoryReview(snapshot: self, plan: book.previewCopy(source: source, destination: destination))
    }

    func delete(_ number: UInt16) throws -> RadioMemoryReview {
        try RadioMemoryReview(snapshot: self, plan: book.previewDelete(number: number))
    }

    func rollback() throws -> RadioMemoryReview {
        guard hasRollback, let plan = book.rollbackPreview() else {
            throw RadioControllerError.operationFailed("No verified change is available to restore.")
        }
        return try RadioMemoryReview(snapshot: self, plan: plan, rollback: true)
    }
}

enum RadioCorrection: String, Sendable, CaseIterable {
    case skip = "Skip"
    case input = "Input"
    case tone = "Tone"
    case both = "Both"

    fileprivate var fields: DirectoryFields? {
        switch self {
        case .skip: nil
        case .input: .input
        case .tone: .tone
        case .both: .both
        }
    }
}

struct RadioRepeaterImport: Identifiable, Sendable {
    struct Difference: Identifiable, Sendable {
        let id: UInt16
        let row: DirectoryRow
        let currentInput: String
        let currentTones: String
        let choices: [RadioCorrection]
    }

    let id = UUID()
    let snapshot: RadioMemorySnapshot
    private let directory: RepeaterDirectory
    let rows: [DirectoryRow]
    let differences: [Difference]

    init(url: URL, snapshot: RadioMemorySnapshot) throws {
        let data = try RadioSelectedFile.read(url, maximum: 8 * 1024 * 1024)
        guard let text = String(data: data, encoding: .utf8) else {
            throw RadioControllerError.operationFailed("Choose a UTF-8 RepeaterBook CSV file.")
        }
        self.snapshot = snapshot
        directory = try snapshot.book.repeaters(csv: text)
        rows = directory.rows()
        let sources = Dictionary(uniqueKeysWithValues: rows.map { ($0.line, $0) })
        differences = try directory.corrections().compactMap { item in
            guard let row = sources[item.line] else { return nil }
            let choices: [RadioCorrection] = item.inputDiffers && item.toneDiffers
                ? [.skip, .input, .tone, .both] : [.skip, item.inputDiffers ? .input : .tone]
            return Difference(
                id: item.number, row: row, currentInput: item.input ?? "Unknown",
                currentTones: item.tones, choices: choices
            )
        }
    }

    func destinations(for lines: Set<UInt64>, startingAt start: UInt16) throws -> [UInt64: UInt16] {
        let free = snapshot.vacant.filter { $0 >= start }
        guard free.count >= lines.count else {
            throw RadioControllerError.operationFailed("Too few empty slots. Choose an earlier start or fewer rows.")
        }
        return Dictionary(uniqueKeysWithValues: zip(lines.sorted(), free))
    }

    func reviewImport(_ lines: Set<UInt64>, startingAt start: UInt16) throws -> RadioMemoryReview {
        let placements = try destinations(for: lines, startingAt: start)
        let selected = placements.map { DirectoryPlacement(line: $0.key, number: $0.value) }
        return try RadioMemoryReview(snapshot: snapshot, plan: directory.previewImport(selected: selected))
    }

    func reviewCorrections(_ fields: [UInt16: RadioCorrection]) throws -> RadioMemoryReview {
        let selected = fields.compactMap { number, choice in
            choice.fields.map { DirectoryCorrection(number: number, fields: $0) }
        }
        return try RadioMemoryReview(snapshot: snapshot, plan: directory.previewCorrections(selected: selected))
    }
}

func radioMemoryError(_ error: Error) -> String {
    if case AutomationError.ChannelOperation(let detail) = error { return detail }
    return error.localizedDescription
}
