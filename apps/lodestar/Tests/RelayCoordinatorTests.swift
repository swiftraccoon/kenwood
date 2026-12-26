// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import XCTest
@testable import Lodestar

@MainActor
final class RelayCoordinatorTests: XCTestCase {
    private var settings = SavedSettings([])

    override func setUp() async throws {
        settings = SavedSettings(Station.settings + [
            "lodestar.rememberedRadioAddress", "lodestar.rememberedRadioName",
            "lodestar.persistRecentlyHeard", "lodestar.monitorAudio",
        ])
    }

    override func tearDown() async throws {
        settings.restore()
    }

    // The frames as the radio has them on the line, written out by hand.
    private static let header: [UInt8] = [0, 0, 0]
        + Array("DIRECT  DIRECT  CQCQCQ  W1AW    D75 ".utf8) + [0, 0]
    private static let voice = [UInt8](repeating: 0x55, count: 12)
    private let headerFrame: [UInt8] = [0xE0, 0x2C, 0x10] + header
    private let voiceFrame: [UInt8] = [0xE0, 0x0F, 0x11] + voice
    private let endFrame: [UInt8] = [0xE0, 0x03, 0x13]

    /// A radio in Reflector Terminal Mode, connected.
    private func connected(_ radio: SlowRadio) async -> TransportCoordinator {
        let transport = TransportCoordinator(notifier: FakeNotifier())
        transport.transportFactory = { _ in radio }
        transport.select(.mockTHD75)
        await radio.line.script(
            response: [0xE0, 0x0E, 0x00, 0x01] + Array("MMDVM 2018".utf8),
            for: [0xE0, 0x03, 0x00]
        )
        await transport.connect()
        XCTAssertEqual(transport.radioMode, .mmdvm)
        return transport
    }

    /// What the radio got after the question for its mode.
    private func heard(by radio: SlowRadio) async -> [[UInt8]] {
        Array(await radio.line.writtenBytes().dropFirst())
    }

    func testOutboundIndicesRepeatCompleteSuperframesAndResetForANewStream() {
        var sequence = RelayVoiceSequence()
        let expected = Array(UInt8(0)...20)
        for _ in 0..<2 {
            let actual = expected.map { _ in sequence.take() }
            XCTAssertEqual(actual, expected)
            XCTAssertEqual(sequence.current, 0)
        }
        XCTAssertEqual(sequence.take(), 0)
        XCTAssertEqual(sequence.current, 1)
        sequence = RelayVoiceSequence()
        XCTAssertEqual(sequence.current, 0)
    }

    func testWithoutALinkTheRelayDoesNotStart() async {
        let station = Station()
        let transport = await connected(SlowRadio())
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        guard case .failed = relay.state else {
            return XCTFail("expected failed start without session, got \(relay.state)")
        }
        XCTAssertNil(station.coordinator.relayHook)
    }

    func testTheReflectorHearsTheRadio() async throws {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        XCTAssertTrue(station.audio.isSuspended, "the voice comes from the radio now")

        await radio.line.push(headerFrame + voiceFrame + voiceFrame + endFrame)
        let session = station.network.sessions[0]
        let isDone = await becomesTrue { session.calls.count == 4 }
        XCTAssertTrue(isDone)
        guard case .header(let header, let stream) = session.calls.first else {
            return XCTFail("the header comes first, got \(session.calls)")
        }
        XCTAssertEqual(Array(header), Self.header)
        XCTAssertNotEqual(stream, 0)
        XCTAssertEqual(session.calls.dropFirst(), [
            .voice(Data(Self.voice), stream: stream, seq: 0),
            .voice(Data(Self.voice), stream: stream, seq: 1),
            .end(stream: stream, seq: 2),
        ])
        let isLogged = await becomesTrue { station.coordinator.recentlyHeard.count == 1 }
        XCTAssertTrue(isLogged)
        XCTAssertEqual(station.coordinator.recentlyHeard.first?.mycall, "W1AW")

        await relay.stop()
        XCTAssertFalse(station.audio.isSuspended)
        XCTAssertEqual(session.calls.count, 4, "a transmission has one end")
    }

    func testTheRadioHearsTheReflector() async {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()

        station.network.sessions[0].receive(
            .start(of: 1, from: "N0CALL"), .frame(of: 1), .frame(of: 1, 1), .end(of: 1)
        )
        let isDone = await becomesTrue { await self.heard(by: radio).count == 4 }
        XCTAssertTrue(isDone)
        await relay.stop()
        let written = await heard(by: radio)
        let silence: [UInt8] = [0xE0, 0x0F, 0x11] + [UInt8](repeating: 0, count: 12)
        XCTAssertEqual(written, [
            [0xE0, 0x2C, 0x10] + [UInt8](repeating: 0x20, count: 41),
            silence, silence, endFrame,
        ], "the stop adds no second end")
    }

    func testAStopEndsTheTransmissionOnTheRadio() async {
        let station = Station()
        let radio = SlowRadio(writeTime: .milliseconds(30))
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()

        station.network.sessions[0].receive(.start(of: 1, from: "N0CALL"), .frame(of: 1))
        let hasBegun = await becomesTrue { relay.framesFromReflector == 2 }
        XCTAssertTrue(hasBegun)
        // The voice frame is on its way now.
        await relay.stop()

        let written = await heard(by: radio)
        XCTAssertEqual(written.count, 3)
        XCTAssertEqual(written.last, endFrame)
        let wasCancelled = await radio.wasCancelled
        XCTAssertFalse(wasCancelled, "a cancelled write breaks the link to the radio")
        XCTAssertEqual(relay.state, .stopped)
    }

    func testTheNextRunWaitsForTheEndOfTheLastOne() async {
        let station = Station()
        let radio = SlowRadio(writeTime: .milliseconds(30))
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        let session = station.network.sessions[0]
        session.receive(.start(of: 1, from: "N0CALL"), .frame(of: 1))
        let hasBegun = await becomesTrue { relay.framesFromReflector == 2 }
        XCTAssertTrue(hasBegun)

        // The voice frame is on its way now, and the end comes after it.
        let stopping = Task { await relay.stop() }
        let hasStopped = await becomesTrue { relay.state == .stopped }
        XCTAssertTrue(hasStopped)
        await relay.start()
        XCTAssertEqual(relay.state, .running)
        session.receive(.start(of: 2, from: "W1AW"))
        let isDone = await becomesTrue { await self.heard(by: radio).count == 4 }
        XCTAssertTrue(isDone)
        let written = await heard(by: radio)
        XCTAssertEqual(written.firstIndex(of: endFrame), 2, "it comes before the next header")
        await stopping.value
        await relay.stop()
    }

    func testALostRadioStopsTheRelayAndItsTransmission() async {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let relay = RelayCoordinator(transport: transport, reflector: station.coordinator)
        await relay.start()
        await radio.line.push(headerFrame + voiceFrame)
        let session = station.network.sessions[0]
        let isHeard = await becomesTrue { session.calls.count == 2 }
        XCTAssertTrue(isHeard)

        // Let the reader park its `transport.read` BEFORE the close, so
        // the close resumes that parked read with an empty chunk (EOF),
        // the signal that ends the reader stream. A read that parks
        // *after* close would block forever.
        await settle()
        await radio.line.simulateUnexpectedClose()
        let hasStopped = await becomesTrue { relay.state == .stopped }
        XCTAssertTrue(hasStopped)
        XCTAssertNil(station.coordinator.relayHook,
                     "reader death must clear the reflector→radio hook")
        guard case .end(_, seq: 1) = session.calls.last else {
            return XCTFail("the reflector must get an end, got \(session.calls)")
        }
        XCTAssertEqual(station.coordinator.recentlyHeard.count, 1)
    }

    func testALinkMadeWhileTheRelayStopsGetsItsRelay() async {
        let station = Station()
        let radio = SlowRadio()
        let transport = await connected(radio)
        await station.coordinator.connect(to: .first)
        let coordinator = SessionCoordinator(transport: transport, reflector: station.coordinator)
        await coordinator.reconcileRelay()
        XCTAssertEqual(coordinator.relay.state, .running)

        // The radio transmits, and the end takes its time.
        await radio.line.push(headerFrame)
        let former = station.network.sessions[0]
        let isHeard = await becomesTrue { former.calls.count == 1 }
        XCTAssertTrue(isHeard)
        former.ending.close()
        await station.coordinator.disconnect()
        let stopping = Task { await coordinator.reconcileRelay() }
        await settle()
        await station.coordinator.connect(to: .second)
        former.ending.open()
        await stopping.value

        XCTAssertEqual(coordinator.relay.state, .running)
        await radio.line.push(headerFrame)
        let isRelayed = await becomesTrue { station.network.sessions[1].calls.count == 1 }
        XCTAssertTrue(isRelayed, "the radio must reach the new reflector")
        await coordinator.relay.stop()
    }
}

/// A radio that takes its time with each write. As with Bluetooth, a
/// cancelled write breaks the link to it.
private actor SlowRadio: RadioTransport {
    let line = MockRadioTransport()
    private(set) var wasCancelled = false
    private let writeTime: Duration

    init(writeTime: Duration = .zero) {
        self.writeTime = writeTime
    }

    nonisolated var device: BluetoothDevice { .mockTHD75 }
    nonisolated var pcOutputInterface: PcOutputInterface { line.pcOutputInterface }
    nonisolated var stateStream: AsyncStream<RadioTransportState> { line.stateStream }
    var state: RadioTransportState { get async { await line.state } }

    func open() async throws { try await line.open() }
    func close() async { await line.close() }
    func read(maxBytes: Int) async throws -> [UInt8] { try await line.read(maxBytes: maxBytes) }

    func write(_ bytes: [UInt8]) async throws {
        do {
            try await Task.sleep(for: writeTime)
        } catch {
            wasCancelled = true
            throw error
        }
        try await line.write(bytes)
    }
}
