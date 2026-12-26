// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
@testable import Lodestar

/// Holds calls back until the test lets them go on.
@MainActor
final class Gate {
    private(set) var isOpen = true
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func close() { isOpen = false }

    func open() {
        isOpen = true
        waiting.forEach { $0.resume() }
        waiting = []
    }

    func pass() async {
        guard !isOpen else { return }
        await withCheckedContinuation { waiting.append($0) }
    }
}

/// A session with no network behind it. The test says what the reflector
/// sends, and reads what the app asked for.
@MainActor
final class FakeSession: ReflectorSessionProtocol {
    enum Call: Equatable {
        case header(Data, stream: UInt16)
        case voice(Data, stream: UInt16, seq: UInt8)
        case end(stream: UInt16, seq: UInt8)
        case disconnect
    }

    private(set) var calls: [Call] = []
    private(set) var isOver = false

    /// `disconnect()` returns before the events of the end have come.
    var reportsLate = false
    /// The confirmation of the reflector waits here.
    let unlinking = Gate()
    /// The end of a transmission of the radio waits here.
    let ending = Gate()

    let observer: any ReflectorObserver

    init(observer: any ReflectorObserver) {
        self.observer = observer
        observer.onEvent(event: .connected)
    }

    /// The reflector sends this.
    func receive(_ events: ReflectorEvent...) {
        for event in events { observer.onEvent(event: event) }
    }

    /// The link ends, as every link does: with a reason, and then for good.
    func end(_ reason: DisconnectCause) {
        guard !isOver else { return }
        isOver = true
        receive(.disconnected(reason: reason), .ended)
    }

    func disconnect() async throws {
        calls.append(.disconnect)
        await unlinking.pass()
        if !reportsLate { end(.unlinkAcked) }
    }

    func isConnected() async -> Bool { !isOver }

    func sendHeader(headerBytes: Data, streamId: VoiceStreamId) async throws {
        calls.append(.header(headerBytes, stream: streamId))
    }

    func sendVoice(streamId: VoiceStreamId, seq: VoiceSequence, voiceBytes: Data) async throws {
        calls.append(.voice(voiceBytes, stream: streamId, seq: seq))
    }

    func sendEot(streamId: VoiceStreamId, seq: VoiceSequence) async throws -> String? {
        await ending.pass()
        calls.append(.end(stream: streamId, seq: seq))
        return nil
    }
}

/// Says how each attempt to link ends.
@MainActor
final class FakeNetwork {
    struct Unreachable: LocalizedError {
        var errorDescription: String? { "no answer" }
    }

    /// Every session that a reflector accepted, the oldest first.
    private(set) var sessions: [FakeSession] = []
    private(set) var attempts = 0

    /// So many attempts fail, and all after them succeed.
    var failures = 0
    /// Runs at the start of every attempt.
    var onAttempt: @MainActor () -> Void = {}
    /// The answer of the reflector waits here. The session exists before.
    let handshake = Gate()

    func connect(
        _ configuration: ReflectorConnectionConfig, _ observer: any ReflectorObserver
    ) async throws -> any ReflectorSessionProtocol {
        attempts += 1
        onAttempt()
        guard failures == 0 else {
            failures -= 1
            throw Unreachable()
        }
        let session = FakeSession(observer: observer)
        sessions.append(session)
        await handshake.pass()
        return session
    }
}

/// Notes what the app asks of the sound. Opens no audio device.
@MainActor
final class FakeAudio: ReflectorAudioOutput {
    var isSuspended = false
    /// The engine runs, which keeps the app awake.
    private(set) var isRunning = false
    /// How often the engine was stopped.
    private(set) var stops = 0
    private(set) var samples = 0

    func beginKeepAlive() { isRunning = true }

    func endKeepAlive() {
        isRunning = false
        stops += 1
    }

    func enqueue(_ pcm: [Int16]) {
        guard !pcm.isEmpty else { return }
        isRunning = true
        samples += pcm.count
    }
}

/// Notes what the user would be told. Posts nothing.
@MainActor
final class FakeNotifier: UserNotifier {
    private(set) var told: [String] = []

    func reflectorDisconnected(reason: String) { told.append("disconnected: \(reason)") }
    func reflectorReconnected(name: String) { told.append("reconnected: \(name)") }
    func radioDisconnected() { told.append("radio disconnected") }
    func autoConnectFailed(what: String, reason: String) {
        told.append("\(what) failed: \(reason)")
    }
}

/// Notes the pauses between attempts. They are over at once, unless the
/// test closes the gate.
@MainActor
final class FakePauses {
    private(set) var asked: [Duration] = []
    let end = Gate()

    func wait(_ pause: Duration) async {
        asked.append(pause)
        await end.pass()
    }
}

/// A coordinator with stand-ins for everything outside of it.
@MainActor
final class Station {
    let network = FakeNetwork()
    let audio = FakeAudio()
    let notifier = FakeNotifier()
    let pauses = FakePauses()
    let coordinator: ReflectorCoordinator

    /// Settings that a `Station` changes.
    static let settings = ["lodestar.callsign", "lodestar.rememberedReflectorName"]

    init() {
        coordinator = ReflectorCoordinator(
            makeSession: network.connect,
            audio: audio,
            notifier: notifier,
            wait: pauses.wait
        )
        coordinator.callsign = "W1AW"
    }
}

extension Reflector {
    static let first = Reflector(
        name: "REF900", host: "first.invalid", port: 20001, protocol: .dPlus
    )
    static let second = Reflector(
        name: "XRF900", host: "second.invalid", port: 30001, protocol: .dExtra
    )
}

extension ReflectorEvent {
    static func start(of stream: UInt16, from callsign: String) -> ReflectorEvent {
        .voiceStart(
            streamId: stream, mycall: callsign, suffix: "", urcall: "CQCQCQ",
            rpt1: "", rpt2: "", headerBytes: Data(repeating: 0x20, count: 41)
        )
    }

    static func frame(of stream: UInt16, _ seq: UInt8 = 0) -> ReflectorEvent {
        .voiceFrame(streamId: stream, seq: seq, voiceBytes: Data(repeating: 0, count: 12))
    }

    static func end(of stream: UInt16) -> ReflectorEvent {
        .voiceEnd(streamId: stream, reason: .eot, text: nil, position: nil)
    }
}

/// Takes settings of the app away for a test, and puts them back after it.
/// The tests run inside the app, and share the settings of the developer.
struct SavedSettings {
    private let values: [String: Any?]

    init(_ keys: [String]) {
        let defaults = UserDefaults.standard
        var values: [String: Any?] = [:]
        for key in keys {
            values[key] = .some(defaults.object(forKey: key))
            defaults.removeObject(forKey: key)
        }
        self.values = values
    }

    func restore() {
        for (key, value) in values {
            if let value {
                UserDefaults.standard.set(value, forKey: key)
            } else {
                UserDefaults.standard.removeObject(forKey: key)
            }
        }
    }
}

/// Wait until something is so, for at most 2 seconds. Returns whether it is.
@MainActor
func becomesTrue(_ condition: @MainActor () async -> Bool) async -> Bool {
    let deadline = ContinuousClock.now.advanced(by: .seconds(2))
    while ContinuousClock.now < deadline {
        if await condition() { return true }
        try? await Task.sleep(for: .milliseconds(1))
    }
    return await condition()
}

/// Time for everything to happen that can happen without a new cause.
@MainActor
func settle() async {
    try? await Task.sleep(for: .milliseconds(50))
}
