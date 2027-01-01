// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
@testable import Lodestar

/// A radio that takes its time with each write. As with Bluetooth, a
/// cancelled write breaks the link to it.
actor SlowRadio: RadioTransport {
    let line = MockRadioTransport()
    private(set) var wasCancelled = false
    private let writeTime: Duration
    private let opening: Gate?
    private let writing: Gate?
    private let closing: Gate?
    private let onClose: @MainActor @Sendable () -> Void

    /// The connection waits at the gate `opening`, each write at
    /// `writing`, and the end of the connection at `closing`. `onClose`
    /// runs when the app closes the connection.
    init(
        writeTime: Duration = .zero,
        opening: Gate? = nil,
        writing: Gate? = nil,
        closing: Gate? = nil,
        onClose: @escaping @MainActor @Sendable () -> Void = {}
    ) {
        self.writeTime = writeTime
        self.opening = opening
        self.writing = writing
        self.closing = closing
        self.onClose = onClose
    }

    nonisolated var device: BluetoothDevice { .mockTHD75 }
    nonisolated var pcOutputInterface: PcOutputInterface { line.pcOutputInterface }
    nonisolated var stateStream: AsyncStream<RadioTransportState> { line.stateStream }
    var state: RadioTransportState { get async { await line.state } }

    func open() async throws {
        await opening?.pass()
        try await line.open()
    }
    func read(maxBytes: Int) async throws -> [UInt8] { try await line.read(maxBytes: maxBytes) }

    func close() async {
        await onClose()
        await closing?.pass()
        await line.close()
    }

    func write(_ bytes: [UInt8]) async throws {
        do {
            try await Task.sleep(for: writeTime)
        } catch {
            wasCancelled = true
            throw error
        }
        await writing?.pass()
        try await line.write(bytes)
    }
}

/// A TH-D75 that keeps Menus 985 and 650 in a memory, and takes the commands
/// of programming mode as the radio does. A test can hold its answer to any
/// command, and ask afterwards whether the radio is whole.
///
/// It never needs the main actor, which `endUpdateNow()` of the coordinator
/// blocks. A connection reports no change of its state.
actor MenuRadio: RadioTransport {
    /// The commands of a set-up that changes both menus: the questions for
    /// model and firmware, the entry, both pages, each page written and read
    /// again, the exit. A page that is read takes two.
    static let commandsOfASetUp = 14
    /// The first command after which the radio is in programming mode.
    static let entryCommand = 3
    /// Those that change Menu 985 and Menu 650.
    static let writeCommands = [8, 11]

    /// The display shows PROG MCP, until the exit or until someone switches
    /// the radio off.
    private(set) var isProgramming = false
    private(set) var entries = 0
    private(set) var connections = 0
    /// Menu 985 and Menu 650: 0 as they come, 1 for Bluetooth and for
    /// Reflector TERM Mode.
    var menus: [UInt8?] { [memory[0x10]?[0x93], memory[0x1C]?[0xA0]] }
    /// The radio has got its last command, and has not answered it yet.
    var isHolding: Bool { heldAnswer != nil }

    private var memory: [UInt8: [UInt8]] = [
        0x10: [UInt8](repeating: 0, count: 256), 0x1C: [UInt8](repeating: 0, count: 256),
    ]
    private var line = MockRadioTransport()
    private var isInTerminalMode = false
    /// The radio has sent a page, and waits for the byte that confirms it.
    private var awaitsConfirmation = false
    /// It got something else in the middle of an exchange.
    private var isStuck = false

    private let restartsAtOnce: Bool
    private let confirmsExit: Bool
    private var commands = 0
    private var heldCommand: Int?
    private var heldAnswer: [UInt8]?

    /// Without `restartsAtOnce`, the radio still takes CAT commands after
    /// programming mode, until `restart()`. Without `confirmsExit`, it gives
    /// another answer to the exit, and stays in that mode.
    init(restartsAtOnce: Bool = true, confirmsExit: Bool = true) {
        self.restartsAtOnce = restartsAtOnce
        self.confirmsExit = confirmsExit
    }

    nonisolated var device: BluetoothDevice { .mockTHD75 }
    nonisolated var pcOutputInterface: PcOutputInterface { .bluetooth }
    nonisolated var stateStream: AsyncStream<RadioTransportState> { AsyncStream { $0.finish() } }
    var state: RadioTransportState { get async { await line.state } }

    /// Hold the answer to this command, counted from now on, until `goOn()`.
    func hold(at command: Int) { heldCommand = commands + command }

    func goOn() async {
        guard let answer = heldAnswer else { return }
        heldAnswer = nil
        await line.push(answer)
    }

    /// Come back with the settings of the two menus.
    func restart() { isInTerminalMode = menus == [1, 1] }

    func open() async throws {
        connections += 1
        line = MockRadioTransport()
        try await line.open()
    }

    func close() async { await line.close() }
    func read(maxBytes: Int) async throws -> [UInt8] { try await line.read(maxBytes: maxBytes) }

    func write(_ bytes: [UInt8]) async throws {
        guard await line.state == .connected else { throw RadioTransportError.notConnected }
        commands += 1
        let answer = isProgramming ? programmingAnswer(to: bytes) : catAnswer(to: bytes)
        if commands == heldCommand {
            heldAnswer = answer
        } else if let answer {
            await line.push(answer)
        }
    }

    private func catAnswer(to command: [UInt8]) -> [UInt8]? {
        switch command {
        case SlowRadio.versionQuestion where isInTerminalMode:
            return SlowRadio.version
        case SlowRadio.versionQuestion:
            return Array("?\r".utf8)
        case _ where isInTerminalMode:
            return nil
        case Array("ID\r".utf8):
            return Array("ID TH-D75\r".utf8)
        case Array("FV\r".utf8):
            return Array("FV 1.03\r".utf8)
        case Array("0M PROGRAM\r".utf8):
            return enter()
        default:
            return nil
        }
    }

    private func enter() -> [UInt8] {
        entries += 1
        isProgramming = true
        return Array("0M\r".utf8)
    }

    /// The answer to a command in programming mode. One that comes in the
    /// middle of an exchange leaves the radio there for good.
    private func programmingAnswer(to command: [UInt8]) -> [UInt8]? {
        guard !isStuck, awaitsConfirmation == (command == [0x06]) else {
            isStuck = true
            return nil
        }
        awaitsConfirmation = false
        switch command.first {
        case UInt8(ascii: "R"):
            awaitsConfirmation = true
            return [UInt8(ascii: "W")] + command.dropFirst() + (memory[command[2]] ?? [])
        case UInt8(ascii: "W"):
            memory[command[2]] = Array(command.dropFirst(5))
        case UInt8(ascii: "E"):
            guard confirmsExit else { return [0x15] }
            isProgramming = false
            if restartsAtOnce { restart() }
        default:
            break
        }
        return [0x06]
    }
}

/// A radio that cannot be reached.
struct FailingTransport: RadioTransport {
    let device: BluetoothDevice = .mockTHD75
    let pcOutputInterface: PcOutputInterface = .bluetooth
    var state: RadioTransportState { get async { .failed(message: "boom") } }
    var stateStream: AsyncStream<RadioTransportState> { AsyncStream { $0.finish() } }
    func open() async throws { throw RadioTransportError.openFailed(reason: "boom") }
    func close() async {}
    func write(_ bytes: [UInt8]) async throws { throw RadioTransportError.notConnected }
    func read(maxBytes: Int) async throws -> [UInt8] { throw RadioTransportError.notConnected }
}

extension SlowRadio {
    /// The question for the mode of the radio, and its answer in Terminal
    /// Mode.
    static let versionQuestion: [UInt8] = [0xE0, 0x03, 0x00]
    static let version: [UInt8] = [0xE0, 0x0E, 0x00, 0x01] + Array("MMDVM 2018".utf8)

    /// Answer the next question for the mode of the radio.
    func answerOnce() async {
        await line.script(response: Self.version, for: Self.versionQuestion)
    }
}

extension TransportCoordinator {
    /// A coordinator that has connected to `radio`, which is in Reflector
    /// Terminal Mode.
    static func connected(to radio: SlowRadio) async -> TransportCoordinator {
        let transport = TransportCoordinator(notifier: FakeNotifier())
        transport.transportFactory = { _ in radio }
        transport.select(.mockTHD75)
        await radio.answerOnce()
        await transport.connect()
        return transport
    }

    /// A coordinator that has connected to `radio`, which takes CAT commands.
    /// After a set-up it looks for the radio without a pause.
    static func connected(to radio: MenuRadio) async -> TransportCoordinator {
        let transport = TransportCoordinator(notifier: FakeNotifier())
        transport.transportFactory = { _ in radio }
        transport.terminalModePollDelayNs = 0
        transport.select(.mockTHD75)
        await transport.connect()
        return transport
    }
}

extension RadioTransport {
    /// Read `count` bytes. Those that do not come within `limit` are missing
    /// in the result, so a test fails on a lost byte and does not wait for it.
    func collect(_ count: Int, within limit: Duration = .seconds(2)) async throws -> [UInt8] {
        let deadline = ContinuousClock.now.advanced(by: limit)
        var bytes: [UInt8] = []
        while bytes.count < count,
              let chunk = try await read(maxBytes: count - bytes.count, until: deadline),
              !chunk.isEmpty {
            bytes += chunk
        }
        return bytes
    }
}
